mod placement;
mod shm;

pub(crate) use placement::*;
pub(crate) use shm::*;

use crate::*;

// ----- wl_compositor ------------------------------------------------------

static COMPOSITOR_IMPL: ffi::wl_compositor_interface_impl = ffi::wl_compositor_interface_impl {
    create_surface: compositor_create_surface,
    create_region: compositor_create_region,
    release: res_destroy,
};

pub(crate) unsafe extern "C" fn compositor_bind(
    client: *mut ffi::wl_client,
    data: *mut c_void,
    version: u32,
    id: u32,
) {
    unsafe {
        let state = data as *mut State;
        if state.is_null() {
            return;
        }
        (*state).ensure_client(client);
        let res =
            ffi::checked_bound_resource_create(client, &ffi::wl_compositor_interface, version, id);
        if res.is_null() {
            return;
        }
        ffi::wl_resource_set_implementation(
            res,
            &COMPOSITOR_IMPL as *const _ as *const c_void,
            data,
            None,
        );
    }
}

unsafe extern "C" fn compositor_create_surface(
    client: *mut ffi::wl_client,
    compositor: *mut ffi::wl_resource,
    id: u32,
) {
    unsafe {
        let state = ffi::wl_resource_get_user_data(compositor) as *mut State;
        let ver = ffi::wl_resource_get_version(compositor);
        let surface =
            ffi::checked_child_resource_create(client, compositor, &ffi::wl_surface_interface, id);
        if surface.is_null() {
            return;
        }
        let rec = Box::into_raw(Box::new(SurfaceRec::new(surface)));
        (*rec).state = state;
        (*rec).surface_version = ver;
        (*rec).client_id = (*state).ensure_client(client);
        (*rec).index = (*state).surfaces.len();
        ffi::wl_resource_set_implementation(
            surface,
            &SURFACE_IMPL as *const _ as *const c_void,
            rec as *mut c_void,
            Some(surface_resource_destroy),
        );
        (*state).surfaces.push(rec);
        send_surface_preferred_buffer_hints(rec);
    }
}

/// Emit `wl_surface.preferred_buffer_scale` and
/// `wl_surface.preferred_buffer_transform` (wl_surface v6+) when the surface's
/// preferred scale or transform changes.
pub(crate) unsafe fn send_surface_preferred_buffer_hints(rec: *mut SurfaceRec) {
    unsafe {
        if rec.is_null()
            || (*rec).resource.is_null()
            || (*rec).state.is_null()
            || (*rec).surface_version < 6
        {
            return;
        }
        let state = &*(*rec).state;
        let preferred_scale = extensions::session_lock_surface_preferred_scale_120(rec)
            .map(|s120| s120.div_ceil(120).max(1) as i32)
            .unwrap_or_else(|| (state.output_geometry.scale.0.ceil() as i32).max(1));
        if (*rec).last_preferred_scale != Some(preferred_scale) {
            (*rec).last_preferred_scale = Some(preferred_scale);
            ffi::wl_resource_post_event(
                (*rec).resource,
                ffi::WL_SURFACE_PREFERRED_BUFFER_SCALE,
                preferred_scale,
            );
        }
        let preferred_transform = match state.output_geometry.transform {
            tessera_primitives::Transform::Normal => 0u32,
            tessera_primitives::Transform::Rotate90 => 1,
            tessera_primitives::Transform::Rotate180 => 2,
            tessera_primitives::Transform::Rotate270 => 3,
            tessera_primitives::Transform::FlipHorizontal => 4,
            tessera_primitives::Transform::FlipRotate90 => 5,
            tessera_primitives::Transform::FlipRotate180 => 6,
            tessera_primitives::Transform::FlipRotate270 => 7,
        };
        if (*rec).last_preferred_transform != Some(preferred_transform) {
            (*rec).last_preferred_transform = Some(preferred_transform);
            ffi::wl_resource_post_event(
                (*rec).resource,
                ffi::WL_SURFACE_PREFERRED_BUFFER_TRANSFORM,
                preferred_transform,
            );
        }
    }
}

unsafe extern "C" fn compositor_create_region(
    client: *mut ffi::wl_client,
    compositor: *mut ffi::wl_resource,
    id: u32,
) {
    unsafe {
        let region =
            ffi::checked_child_resource_create(client, compositor, &ffi::wl_region_interface, id);
        if region.is_null() {
            return;
        }
        ffi::wl_resource_set_implementation(
            region,
            &REGION_IMPL as *const _ as *const c_void,
            Box::into_raw(Box::new(RegionRec::default())) as *mut c_void,
            Some(region_resource_destroy),
        );
    }
}

// ----- wl_surface ---------------------------------------------------------

static SURFACE_IMPL: ffi::wl_surface_interface_impl = ffi::wl_surface_interface_impl {
    destroy: surface_destroy,
    attach: surface_attach,
    damage: surface_damage,
    frame: surface_frame,
    set_opaque_region: surface_set_opaque_region,
    set_input_region: surface_set_input_region,
    commit: surface_commit,
    set_buffer_transform: surface_set_buffer_transform,
    set_buffer_scale: surface_set_buffer_scale,
    damage_buffer: surface_damage_buffer,
    offset: surface_offset,
    get_release: surface_get_release,
};

/// Maximum number of exact rectangles retained for one surface between
/// presentations. Wayland clients control the damage list, so the compositor
/// must put a hard bound on both memory and region-subtraction work. Crossing
/// the bound degrades conservatively to one bounding box; normal clients keep
/// their exact disjoint damage all the way to output/effect invalidation.
pub(crate) const MAX_COMMITTED_DAMAGE_RECTS: usize = 64;

fn normalise_damage_rect(rect: tessera_primitives::Rect) -> Option<tessera_primitives::Rect> {
    if rect.is_empty() {
        return None;
    }
    // Keep Rect's later `origin + size` arithmetic representable. Damage is
    // clipped to the actual surface before use, so coordinates beyond the i32
    // domain carry no additional information.
    let x0 = i64::from(rect.origin.x);
    let y0 = i64::from(rect.origin.y);
    let x1 = (x0 + i64::from(rect.size.w)).min(i64::from(i32::MAX));
    let y1 = (y0 + i64::from(rect.size.h)).min(i64::from(i32::MAX));
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some(tessera_primitives::Rect::new(
        rect.origin.x,
        rect.origin.y,
        (x1 - x0) as i32,
        (y1 - y0) as i32,
    ))
}

fn damage_bbox(rects: &[tessera_primitives::Rect]) -> Option<tessera_primitives::Rect> {
    let first = *rects.first()?;
    let mut x0 = i64::from(first.origin.x);
    let mut y0 = i64::from(first.origin.y);
    let mut x1 = x0 + i64::from(first.size.w);
    let mut y1 = y0 + i64::from(first.size.h);
    for rect in &rects[1..] {
        let rx0 = i64::from(rect.origin.x);
        let ry0 = i64::from(rect.origin.y);
        x0 = x0.min(rx0);
        y0 = y0.min(ry0);
        x1 = x1.max(rx0 + i64::from(rect.size.w));
        y1 = y1.max(ry0 + i64::from(rect.size.h));
    }
    let width = x1 - x0;
    let height = y1 - y0;
    if width <= 0 || height <= 0 || width > i64::from(i32::MAX) || height > i64::from(i32::MAX) {
        // A single Rect cannot conservatively represent this span. The caller
        // must promote the surface to unknown/full damage rather than silently
        // truncating one side of the region.
        return None;
    }
    Some(tessera_primitives::Rect::new(
        x0.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
        y0.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
        width as i32,
        height as i32,
    ))
}

/// Add `rect` to an exact, disjoint damage region. Subtracting existing
/// coverage from the new rectangle avoids both duplicate work and the false
/// dirty pixels introduced by a bounding-box union.
fn insert_damage_rect(
    region: &mut Vec<tessera_primitives::Rect>,
    rect: tessera_primitives::Rect,
) -> bool {
    let Some(rect) = normalise_damage_rect(rect) else {
        return false;
    };
    let mut fragments = vec![rect];
    for existing in region.iter().copied() {
        let mut next = Vec::new();
        for fragment in fragments {
            next.extend(fragment.subtract(existing));
        }
        fragments = next;
        if fragments.is_empty() {
            return false;
        }
    }
    region.extend(fragments);
    if region.len() > MAX_COMMITTED_DAMAGE_RECTS {
        let bbox = damage_bbox(region);
        region.clear();
        if let Some(bbox) = bbox {
            region.push(bbox);
        } else {
            return true;
        }
    }
    false
}

/// Merge one commit's damage into the not-yet-presented surface damage.
/// Rectangles remain exact and disjoint under the bounded region budget so a
/// small video update cannot invalidate unrelated backdrop/chrome pixels.
///
/// The exposed list is either a precise disjoint set or empty with
/// `committed_damage_full` set. An unlocalizable (or over-capacity) commit
/// latches the interval to full and **keeps the list empty**: consumers read
/// an empty list as "the whole surface changed", and a later precise commit
/// must not replace that verdict with a smaller one before the present
/// acknowledges the interval. The later commit's own rects still reach the
/// SHM snapshot copy through its per-commit slice; they are only withheld
/// from the frame-level list.
pub(crate) fn accumulate_committed_damage(
    rec: &mut SurfaceRec,
    pending: &[tessera_primitives::Rect],
    unknown_full: bool,
) {
    accumulate_damage(
        &mut rec.committed_damage,
        &mut rec.committed_damage_full,
        pending,
        unknown_full,
    );
}

fn accumulate_damage(
    rects: &mut Vec<tessera_primitives::Rect>,
    full: &mut bool,
    pending: &[tessera_primitives::Rect],
    unknown_full: bool,
) {
    if *full {
        return;
    }
    if unknown_full {
        rects.clear();
        *full = true;
        return;
    }
    for &rect in pending {
        if insert_damage_rect(rects, rect) {
            rects.clear();
            *full = true;
            break;
        }
    }
}

/// How one commit repairs the retained SHM snapshot.
///
/// This is deliberately not the frame-accumulated `committed_damage`: a later
/// commit in the same render interval attaches a different buffer, and the
/// earlier commit's rects in that buffer still hold pixels from an older
/// frame. Re-copying them rolls the surface snapshot backwards (visible as a
/// typing caret and text returning to a previous position).
#[derive(Clone, Copy)]
pub(crate) enum SnapshotRepair<'a> {
    /// The commit could not describe itself. The whole buffer is the only
    /// truthful source.
    Full,
    /// Copy exactly this commit's damage. `surface` is in surface-local
    /// logical coordinates; `buffer` is raw buffer coordinates and therefore
    /// also covers pixels hidden by a `wp_viewport.set_source` crop. Empty
    /// lists mean the commit is a visible no-op: copy nothing, never the whole
    /// buffer.
    Rects {
        surface: &'a [tessera_primitives::Rect],
        buffer: &'a [tessera_primitives::Rect],
    },
}

pub(crate) fn commit_snapshot_damage<'a>(
    surface_damage: &'a [tessera_primitives::Rect],
    buffer_damage: &'a [tessera_primitives::Rect],
    unknown_full: bool,
) -> SnapshotRepair<'a> {
    if unknown_full {
        SnapshotRepair::Full
    } else {
        SnapshotRepair::Rects {
            surface: surface_damage,
            buffer: buffer_damage,
        }
    }
}

pub(crate) fn reset_xdg_configure_state_after_unmap(rec: &mut SurfaceRec) {
    rec.xdg_configured = false;
    rec.xdg_configure_acked = false;
    rec.pending_xdg_configures.clear();
}

unsafe extern "C" fn surface_destroy(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
) {
    unsafe {
        ffi::wl_resource_destroy(resource);
    }
}

unsafe extern "C" fn surface_attach(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    buffer: *mut ffi::wl_resource,
    x: i32,
    y: i32,
) {
    unsafe {
        if ffi::wl_resource_get_version(resource) >= 5 && (x != 0 || y != 0) {
            ffi::wl_resource_post_error(
                resource,
                ffi::WL_SURFACE_ERROR_INVALID_OFFSET,
                c"wl_surface.attach x and y must be 0 in version >= 5; use wl_surface.offset"
                    .as_ptr(),
            );
            return;
        }
        let rec = ffi::wl_resource_get_user_data(resource) as *mut SurfaceRec;
        (*rec).pending_buffer = buffer;
        (*rec).pending_buffer_set = true;
        if ffi::wl_resource_get_version(resource) < 5 {
            (*rec).pending_attach_offset = tessera_primitives::Point { x, y };
        }
    }
}

unsafe extern "C" fn surface_offset(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    x: i32,
    y: i32,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut SurfaceRec;
        if !rec.is_null() {
            (*rec).pending_attach_offset = tessera_primitives::Point { x, y };
        }
    }
}

unsafe extern "C" fn surface_get_release(
    client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    callback_id: u32,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut SurfaceRec;
        if rec.is_null() {
            return;
        }
        let cb =
            ffi::checked_fixed_v1_resource_create(client, &ffi::wl_callback_interface, callback_id);
        if cb.is_null() {
            return;
        }
        ffi::wl_resource_set_implementation(
            cb,
            std::ptr::null(),
            rec as *mut c_void,
            Some(release_callback_resource_destroy),
        );
        (*rec).pending_release_callbacks.push(cb);
    }
}

unsafe extern "C" fn release_callback_resource_destroy(resource: *mut ffi::wl_resource) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut SurfaceRec;
        if rec.is_null() {
            return;
        }
        (*rec).forget_buffer_release_callback(resource);
        if !(*rec).state.is_null() {
            for retired in &mut (*(*rec).state).retired_buffer_releases {
                retired.release_callbacks.retain(|&cb| cb != resource);
            }
        }
    }
}

/// Whether a superseded `wl_buffer` must be released immediately or deferred
/// to the next presentation epoch. `[INV-ARCH-70]`: only a buffer already
/// sampled by a presented frame (or retained by a closing transition) may be
/// deferred; an unpresented buffer must be released now so uncapped / mailbox
/// clients never exhaust their swapchain waiting for vblank.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BufferRetirement {
    ReleaseNow,
    Defer,
}

pub(crate) fn buffer_retirement(presented: bool) -> BufferRetirement {
    if presented {
        BufferRetirement::Defer
    } else {
        BufferRetirement::ReleaseNow
    }
}

const WL_EVENT_READABLE: u32 = 0x01;

type WlEventLoopFdFunc = unsafe extern "C" fn(fd: c_int, mask: u32, data: *mut c_void) -> c_int;

unsafe extern "C" {
    fn wl_event_loop_add_fd(
        loop_: *mut ffi::wl_event_loop,
        fd: c_int,
        mask: u32,
        func: WlEventLoopFdFunc,
        data: *mut c_void,
    ) -> *mut c_void;
    fn wl_event_source_remove(source: *mut c_void) -> c_int;
}

unsafe extern "C" fn staged_dmabuf_fence_ready_cb(
    _fd: c_int,
    _mask: u32,
    data: *mut c_void,
) -> c_int {
    let rec = data as *mut SurfaceRec;
    unsafe {
        let _ = promote_staged_dmabuf(rec, crate::monotonic_ns());
    }
    0
}

/// Register a Wayland epoll watch on a staged dma-buf's materialized `sync_file`
/// fd so the compositor wakes in microseconds when the GPU fence signals without
/// any polling (ADR-0302 `[INV-ARCH-103]`).
pub(crate) unsafe fn arm_staged_dmabuf_fence_watch(rec: *mut SurfaceRec) {
    unsafe {
        if rec.is_null() || (*rec).display.is_null() {
            return;
        }
        let Some(staged) = (*rec).staged_dmabuf.as_mut() else {
            return;
        };
        if !staged.fence_event_source.is_null() {
            return;
        }
        let fd = staged.dmabuf.resolved_acquire_fence();
        if fd < 0 {
            return;
        }
        let loop_ = ffi::wl_display_get_event_loop((*rec).display);
        if loop_.is_null() {
            return;
        }
        staged.fence_event_source = wl_event_loop_add_fd(
            loop_,
            fd,
            WL_EVENT_READABLE,
            staged_dmabuf_fence_ready_cb,
            rec as *mut c_void,
        );
    }
}

/// Target slot where `apply_committed_buffer` placed a newly committed dma-buf
/// whose acquire fence is still unsignaled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StagedDmabufTarget {
    None,
    Front,
    Queued,
}

/// Immediately retire one staged (never-presented) dma-buf commit on `rec`,
/// removing its epoll watch first, then releasing its `wl_buffer`, signaling
/// release callbacks/syncobj, discarding its presentation feedback, and
/// preserving its frame callbacks so the client is never starved.
///
/// When `syncobj_release` is present and the superseded commit still carries an
/// unsignaled acquire fence, transfer that fence to the release timeline so the
/// client waits for its own in-flight GPU write before reusing the buffer
/// (preventing tight spin-submits from starving the GPU queue).
unsafe fn retire_staged_commit(
    rec: *mut SurfaceRec,
    mut staged: StagedDmabufCommit,
    slot: &'static str,
) -> StagedCommitDamage {
    unsafe {
        if !staged.fence_event_source.is_null() {
            wl_event_source_remove(staged.fence_event_source);
            staged.fence_event_source = std::ptr::null_mut();
        }
        if !staged.buffer.is_null() {
            ffi::wl_resource_post_event(staged.buffer, ffi::WL_BUFFER_RELEASE);
        }
        for cb in staged.release_callbacks.drain(..) {
            if !cb.is_null() {
                ffi::wl_resource_post_event(cb, ffi::WL_CALLBACK_DONE, 0u32);
                ffi::wl_resource_destroy(cb);
            }
        }
        let mut fence_transferred = false;
        if let Some(ref mut release) = staged.syncobj_release {
            let acquire_fd = staged.dmabuf.resolved_acquire_fence();
            if acquire_fd >= 0 && !extensions::sync_file_is_signaled(acquire_fd) {
                if release.try_signal(Some(acquire_fd)) {
                    fence_transferred = true;
                } else {
                    release.signal_completed();
                }
            } else {
                release.signal_completed();
            }
        }
        if log::log_enabled!(target: crate::app_frame::TARGET, log::Level::Trace) {
            crate::app_frame::superseded(rec, crate::monotonic_ns(), slot, fence_transferred);
        }
        // A superseded staged frame will never be presented: discard its
        // presentation feedback and forward its frame callbacks so the client
        // keeps its pacing signal.
        extensions::discard_feedback(rec, staged.presentation_feedback);
        (*rec).frame_callbacks.append(&mut staged.frame_callbacks);
        staged.damage
    }
}

/// Immediately retire only the back (`queued_staged_dmabuf`) slot on `rec`,
/// leaving the front (`staged_dmabuf`) commit advancing on its GPU fence.
unsafe fn retire_queued_staged_dmabuf(rec: *mut SurfaceRec) -> StagedCommitDamage {
    unsafe {
        if rec.is_null() {
            return StagedCommitDamage::default();
        }
        let Some(staged) = (*rec).queued_staged_dmabuf.take() else {
            return StagedCommitDamage::default();
        };
        retire_staged_commit(rec, staged, "queued")
    }
}

/// Immediately retire all staged (never-presented) dma-buf commits on `rec`
/// (both front and queued back slots), carrying forward their combined damage
/// (ADR-0302 `[INV-ARCH-103]`).
unsafe fn retire_staged_dmabuf(rec: *mut SurfaceRec) -> StagedCommitDamage {
    unsafe {
        if rec.is_null() {
            return StagedCommitDamage::default();
        }
        let mut combined = match (*rec).staged_dmabuf.take() {
            Some(staged) => retire_staged_commit(rec, staged, "front"),
            None => StagedCommitDamage::default(),
        };
        if let Some(queued) = (*rec).queued_staged_dmabuf.take() {
            let queued_damage = retire_staged_commit(rec, queued, "queued");
            accumulate_damage(
                &mut combined.rects,
                &mut combined.full,
                &queued_damage.rects,
                queued_damage.full,
            );
        }
        combined
    }
}

/// Latch one staged dma-buf commit into `rec`'s live buffer state.
unsafe fn latch_staged_commit(
    rec: *mut SurfaceRec,
    mut staged: StagedDmabufCommit,
    panel: bool,
    now_ns: u64,
    acquire_ready: bool,
) {
    unsafe {
        let held_ns = now_ns.saturating_sub(staged.staged_at_ns);
        if !staged.fence_event_source.is_null() {
            wl_event_source_remove(staged.fence_event_source);
            staged.fence_event_source = std::ptr::null_mut();
        }
        let first_panel = panel && !(*rec).mapped;
        retire_surface_buffer(rec);
        let extent_changed =
            ((*rec).width, (*rec).height) != (staged.dmabuf.width, staged.dmabuf.height);
        (*rec).width = staged.dmabuf.width;
        (*rec).height = staged.dmabuf.height;
        (*rec).dmabuf = Some(staged.dmabuf);
        (*rec).pixels.clear();
        (*rec).content_is_dmabuf = true;
        (*rec).generation = (*rec).generation.wrapping_add(1);
        (*rec).mapped = true;
        (*rec).current_buffer = staged.buffer;
        extensions::shell_panel_buffer_promoted(rec);
        if first_panel {
            update_surface_enter_leave_events(rec, false);
            schedule_pointer_rehit((*rec).state, None);
        }
        (*rec).current_release_callbacks = staged.release_callbacks;
        (*rec).current_syncobj_release = staged.syncobj_release;
        (*rec).frame_callbacks.append(&mut staged.frame_callbacks);
        (*rec)
            .presentation_feedback
            .append(&mut staged.presentation_feedback);
        (*rec).current_buffer_presented_outputs.clear();
        (*rec).current_buffer_presented_all = false;
        accumulate_committed_damage(
            &mut *rec,
            &staged.damage.rects,
            staged.damage.full || extent_changed,
        );
        if log::log_enabled!(target: crate::app_frame::TARGET, log::Level::Trace) {
            crate::app_frame::promoted(rec, now_ns, held_ns, acquire_ready);
        }
        if tessera_telemetry::is_enabled(tessera_telemetry::Facet::APP_FRAME) {
            let surface_id = if (*rec).resource.is_null() {
                0
            } else {
                ffi::wl_resource_get_id((*rec).resource)
            };
            tessera_telemetry::record(tessera_telemetry::FlightEvent::app_promote(
                now_ns / 1_000,
                held_ns,
                0,
                surface_id,
                acquire_ready,
            ));
        }
    }
}

/// Promote a staged dma-buf commit into `rec`'s live buffer once its explicit
/// acquire fence signals (or the bounded hold-back deadline expires).
///
/// When a back commit is queued in `queued_staged_dmabuf`, it slides into the
/// front slot immediately after the front commit promotes, arms its epoll
/// watch, and also promotes right away if its own fence has already signaled.
/// Returns `true` if at least one promotion occurred.
pub(crate) unsafe fn promote_staged_dmabuf(rec: *mut SurfaceRec, now_ns: u64) -> bool {
    unsafe {
        if rec.is_null() {
            return false;
        }
        let panel = !(*rec).shell_panel.is_null();
        let mut promoted = false;
        while let Some(staged) = (*rec).staged_dmabuf.as_ref() {
            let acquire_ready = staged.dmabuf.is_acquire_ready();
            let held_ns = now_ns.saturating_sub(staged.staged_at_ns);
            // A stalled producer in the supervised shell cannot hold the output
            // queue hostage. Until it signals the rest of the desktop stays usable.
            if !acquire_ready && (panel || held_ns < STAGED_DMABUF_HOLD_DEADLINE_NS) {
                // If a deferred syncobj point just materialized into a sync_file,
                // attach the zero-polling epoll watch now.
                arm_staged_dmabuf_fence_watch(rec);
                break;
            }
            let Some(staged) = (*rec).staged_dmabuf.take() else {
                break;
            };
            latch_staged_commit(rec, staged, panel, now_ns, acquire_ready);
            promoted = true;
            if let Some(next) = (*rec).queued_staged_dmabuf.take() {
                (*rec).staged_dmabuf = Some(next);
                // Continue: if the newly slid commit is already ready (or past its
                // deadline), promote it immediately; otherwise arm its epoll watch.
                continue;
            }
            break;
        }
        promoted
    }
}

unsafe fn retire_surface_buffer(rec: *mut SurfaceRec) {
    unsafe {
        if rec.is_null() || (*rec).state.is_null() {
            return;
        }
        // A replacement cannot present the old content. SHM and single-pixel
        // buffers may already have received wl_buffer.release at this point.
        let superseded = std::mem::take(&mut (*rec).presentation_feedback);
        extensions::discard_feedback(rec, superseded);
        let buffer = std::mem::replace(&mut (*rec).current_buffer, std::ptr::null_mut());
        let mut release_callbacks = std::mem::take(&mut (*rec).current_release_callbacks);
        let mut syncobj_release = (*rec).current_syncobj_release.take();
        let presented_outputs = std::mem::take(&mut (*rec).current_buffer_presented_outputs);
        let presented_all = std::mem::replace(&mut (*rec).current_buffer_presented_all, false);
        if buffer.is_null() && release_callbacks.is_empty() && syncobj_release.is_none() {
            return;
        }
        let presented = presented_all || !presented_outputs.is_empty();
        match buffer_retirement(presented) {
            BufferRetirement::Defer => {
                let pending_outputs = if presented_all {
                    PendingReleaseOutputs::All
                } else {
                    PendingReleaseOutputs::Outputs(presented_outputs)
                };
                (*(*rec).state)
                    .retired_buffer_releases
                    .push(RetiredBufferRelease {
                        buffer,
                        release_callbacks,
                        syncobj_release,
                        pending_outputs,
                        read_completions: Vec::new(),
                    });
            }
            BufferRetirement::ReleaseNow => {
                // The buffer was superseded before any presentation
                // transaction sampled or scanned it out. Release it
                // immediately so uncapped / mailbox clients never exhaust
                // their swapchain waiting for vblank.
                if !buffer.is_null() {
                    ffi::wl_resource_post_event(buffer, ffi::WL_BUFFER_RELEASE);
                }
                for cb in release_callbacks.drain(..) {
                    if !cb.is_null() {
                        ffi::wl_resource_post_event(cb, ffi::WL_CALLBACK_DONE, 0u32);
                        ffi::wl_resource_destroy(cb);
                    }
                }
                if let Some(ref mut release) = syncobj_release {
                    release.signal_completed();
                }
            }
        }
    }
}

pub(crate) unsafe extern "C" fn surface_commit(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut SurfaceRec;
        if !(*rec).parent.is_null() && (*rec).subsurface_sync && !(*rec).subsurface_applying_cached
        {
            (*rec).subsurface_cached_commit = true;
            return;
        }
        (*rec).subsurface_cached_commit = false;
        // Damage rectangles are surface-local. A commit that changes the
        // surface-local extent moves that coordinate space; rectangles already
        // accumulated earlier in this render interval can no longer be
        // reinterpreted in the new one. Capture the old extent now, before the
        // pending state is latched. A change in viewport sampling or buffer
        // transform also invalidates the old rectangles at the same extent.
        let old_surface_extent = tessera_primitives::SurfaceGeometry {
            transform: (*rec).buffer_transform,
            buffer_scale: (*rec).buffer_scale,
            viewport_src: (*rec).viewport_src,
            viewport_dst: (*rec).viewport_dst,
            ..Default::default()
        }
        .surface_extent((*rec).width, (*rec).height);
        let viewport_src_changed = (*rec)
            .pending_viewport_src
            .is_some_and(|next| next != (*rec).viewport_src);
        let viewport_dst_changed = (*rec)
            .pending_viewport_dst
            .is_some_and(|next| next != (*rec).viewport_dst);
        let geometry_revision_changed = viewport_src_changed
            || viewport_dst_changed
            || (*rec).pending_transform != (*rec).buffer_transform
            || (*rec).pending_scale != (*rec).buffer_scale;
        let alpha_changed =
            ((*rec).alpha_multiplier - (*rec).pending_alpha_multiplier).abs() > f32::EPSILON;
        let color_repr_changed = (*rec).color_representation != (*rec).pending_color_representation;
        let image_description_changed = (*rec)
            .pending_image_description
            .as_ref()
            .is_some_and(|next| next != &(*rec).image_description);
        let appearance_changed = alpha_changed || color_repr_changed || image_description_changed;
        let window_geometry_changed = (*rec)
            .pending_window_geometry
            .is_some_and(|next| (*rec).window_geometry != Some(next));
        let visual_metadata_changed = window_geometry_changed
            || geometry_revision_changed
            || (*rec).pending_opaque_region.is_some()
            || appearance_changed
            || (*rec).pending_damage_reported;
        if alpha_changed {
            (*rec).alpha_multiplier = (*rec).pending_alpha_multiplier;
        }
        if color_repr_changed {
            (*rec).color_representation = (*rec).pending_color_representation;
        }
        let wait_barrier = std::mem::take(&mut (*rec).pending_fifo_wait_barrier);
        let set_barrier = std::mem::take(&mut (*rec).pending_fifo_set_barrier);
        (*rec).fifo_wait_blocked = wait_barrier && (*rec).fifo_barrier_pending;
        if set_barrier {
            (*rec).fifo_barrier_pending = true;
        }
        (*rec).commit_timestamp_ns = (*rec).pending_commit_timestamp_ns.take();
        let old_window_size = (*rec).window.size;
        let mut input_region_changed = false;
        let mut geometry_state_changed = false;
        if let Some(region) = (*rec).pending_input_region.take()
            && (*rec).input_region != region
        {
            (*rec).input_region = region;
            input_region_changed = true;
            geometry_state_changed = true;
        }
        if let Some(region) = (*rec).pending_opaque_region.take() {
            (*rec).opaque_region = region;
        }
        if let Some(geometry) = (*rec).pending_window_geometry.take() {
            if (*rec).window_geometry != Some(geometry) {
                geometry_state_changed = true;
            }
            (*rec).window_geometry = Some(geometry);
        }
        if let Some(source) = (*rec).pending_viewport_src.take() {
            if (*rec).viewport_src != source {
                geometry_state_changed = true;
            }
            (*rec).viewport_src = source;
        }
        if let Some(destination) = (*rec).pending_viewport_dst.take() {
            if (*rec).viewport_dst != destination {
                geometry_state_changed = true;
            }
            (*rec).viewport_dst = destination;
        }
        // wp_color_management_v1: the tag applies at commit like every
        // other double-buffered surface property.
        if let Some(description) = (*rec).pending_image_description.take() {
            (*rec).image_description = description;
        }
        // wp_tearing_control_v1: presentation hint applies at commit (double-buffered).
        (*rec).presentation_hint = (*rec).pending_presentation_hint;
        // wp_content_type_v1: double-buffered like every surface property.
        (*rec).content_type = (*rec).pending_content_type;
        if (*rec).buffer_transform != (*rec).pending_transform {
            geometry_state_changed = true;
        }
        (*rec).buffer_transform = (*rec).pending_transform;
        if (*rec).buffer_scale != (*rec).pending_scale {
            geometry_state_changed = true;
        }
        (*rec).buffer_scale = (*rec).pending_scale;
        if geometry_state_changed {
            (*rec).state_generation = (*rec).state_generation.wrapping_add(1);
        }

        // xdg-shell initial configure: on the first commit of a surface that has an
        // xdg role, send a configure and wait for the client to ack and attach a
        // buffer. The initial commit carries no buffer, so mapping happens on a
        // later commit.
        if !(*rec).xdg_surface.is_null() && !(*rec).xdg_configured {
            if !(*rec).xdg_toplevel.is_null() {
                if (*rec).window.state.maximized || (*rec).window.state.fullscreen {
                    reconfigure_with_state(rec);
                } else {
                    let initial_size = initial_toplevel_size(rec);
                    if let Some(size) = initial_size {
                        (*rec).window.size = size;
                    }
                    let mut states = ffi::wl_array::empty();
                    ffi::wl_resource_post_event(
                        (*rec).xdg_toplevel,
                        ffi::XDG_TOPLEVEL_CONFIGURE,
                        initial_size.map(|size| size.w).unwrap_or(0),
                        initial_size.map(|size| size.h).unwrap_or(0),
                        &mut states as *mut ffi::wl_array,
                    );
                    send_xdg_surface_configure(rec);
                }
            } else {
                send_xdg_surface_configure(rec);
            }
            (*rec).xdg_configured = true;
        }

        let was_mapped = (*rec).mapped;
        let buffer = (*rec).pending_buffer;
        let buffer_set = std::mem::take(&mut (*rec).pending_buffer_set);
        let scene_changed = buffer_set || visual_metadata_changed;
        if !(*rec).pending_release_callbacks.is_empty() && (!buffer_set || buffer.is_null()) {
            ffi::wl_resource_post_error(
                resource,
                ffi::WL_SURFACE_ERROR_NO_BUFFER,
                c"wl_surface.get_release requires a non-null buffer attached in the same commit"
                    .as_ptr(),
            );
            return;
        }
        if !extensions::drm_syncobj_surface_committed(rec, buffer_set, buffer) {
            return;
        }
        if buffer_set
            && !buffer.is_null()
            && !(*rec).xdg_surface.is_null()
            && !(*rec).xdg_configure_acked
        {
            ffi::wl_resource_post_error(
                (*rec).xdg_surface,
                3,
                c"buffer committed before the initial xdg_surface.configure was acknowledged"
                    .as_ptr(),
            );
            return;
        }
        if buffer_set {
            (*rec).attach_offset = (*rec).pending_attach_offset;
        }
        // The pending transform and scale are surfaced to the renderer via
        // `SurfaceGeometry` (see toplevel_*_frames below); the renderer applies
        // them at composite time.
        // Accumulate until a compositor frame is actually presented. The
        // event loop can dispatch several commits before rendering once; only
        // retaining the newest commit's damage would leave earlier pixels
        // stale in the retained shm snapshot/GPU texture and under-report the
        // KMS damage hint. Empty damage on a new buffer carries no usable
        // information and therefore poisons the aggregate to full.
        let surface_damage = std::mem::take(&mut (*rec).pending_damage);
        let pending_buffer_damage = std::mem::take(&mut (*rec).pending_buffer_damage);
        let damage_reported = std::mem::take(&mut (*rec).pending_damage_reported);
        let mut frame_damage = surface_damage.clone();
        // `wl_surface.damage_buffer` is in raw buffer pixels. The geometry
        // conversion owns the entire pipeline — buffer transform, buffer
        // scale, viewport source crop and destination stretch — and returns
        // surface-local logical coordinates. Keeping the transform here as
        // well would apply it twice (and dropping the viewport origin copied
        // the wrong buffer region). The only unmappable case left is a buffer
        // whose dimensions are not locally known.
        let buffer_dims = if !buffer.is_null() {
            pending_buffer_dimensions(buffer)
        } else {
            None
        };
        let buffer_damage_unmappable = !pending_buffer_damage.is_empty() && buffer_dims.is_none();
        if !buffer_damage_unmappable {
            let (bw, bh) = buffer_dims.unwrap_or(((*rec).width, (*rec).height));
            let geometry = tessera_primitives::SurfaceGeometry {
                transform: (*rec).buffer_transform,
                buffer_scale: (*rec).buffer_scale,
                viewport_src: (*rec).viewport_src,
                viewport_dst: (*rec).viewport_dst,
                ..Default::default()
            };
            frame_damage.extend(
                pending_buffer_damage
                    .iter()
                    .map(|damage| geometry.buffer_rect_to_logical(*damage, bw, bh))
                    .filter(|damage| !damage.is_empty()),
            );
        }
        // A new buffer with no damage request means the whole surface changed.
        // A buffer whose damage was reported but clipped away is a visible
        // no-op; treating it as "no information" would copy a whole
        // alternating buffer over pixels contributed by an earlier commit.
        // A geometry revision changes which buffer pixels the surface samples,
        // so the new buffer becomes the authority for the whole snapshot.
        let unknown_full = buffer_damage_unmappable
            || (buffer_set && !buffer.is_null() && (!damage_reported || geometry_revision_changed));
        let current_geometry = tessera_primitives::SurfaceGeometry {
            transform: (*rec).buffer_transform,
            buffer_scale: (*rec).buffer_scale,
            viewport_src: (*rec).viewport_src,
            viewport_dst: (*rec).viewport_dst,
            ..Default::default()
        };
        let target_dims = if buffer_set {
            buffer_dims.unwrap_or(((*rec).width, (*rec).height))
        } else {
            ((*rec).width, (*rec).height)
        };
        let new_surface_extent = current_geometry.surface_extent(target_dims.0, target_dims.1);
        let geometry_changed = geometry_revision_changed || window_geometry_changed;
        let damage_space_changed = geometry_changed
            || new_surface_extent != old_surface_extent
            || target_dims != ((*rec).width, (*rec).height)
            || (*rec).width <= 0
            || (*rec).height <= 0
            || (buffer_set && !buffer.is_null() && buffer_dims.is_none());
        if log::log_enabled!(target: crate::app_frame::TARGET, log::Level::Trace) {
            crate::app_frame::commit(rec, buffer_set, buffer);
        }
        let staged_target = apply_committed_buffer(
            rec,
            buffer,
            buffer_set,
            was_mapped,
            &surface_damage,
            &pending_buffer_damage,
            unknown_full,
            damage_reported,
            geometry_revision_changed,
        );
        let staged_dmabuf = staged_target != StagedDmabufTarget::None;
        let full_damage = damage_space_changed || unknown_full || appearance_changed;
        match staged_target {
            StagedDmabufTarget::Front => {
                if let Some(staged) = (*rec).staged_dmabuf.as_mut() {
                    accumulate_damage(
                        &mut staged.damage.rects,
                        &mut staged.damage.full,
                        &frame_damage,
                        full_damage,
                    );
                }
            }
            StagedDmabufTarget::Queued => {
                if let Some(queued) = (*rec).queued_staged_dmabuf.as_mut() {
                    accumulate_damage(
                        &mut queued.damage.rects,
                        &mut queued.damage.full,
                        &frame_damage,
                        full_damage,
                    );
                }
                if full_damage && let Some(front) = (*rec).staged_dmabuf.as_mut() {
                    accumulate_damage(&mut front.damage.rects, &mut front.damage.full, &[], true);
                }
            }
            StagedDmabufTarget::None => {
                if !buffer_set || full_damage {
                    if let Some(staged) = (*rec).staged_dmabuf.as_mut() {
                        accumulate_damage(
                            &mut staged.damage.rects,
                            &mut staged.damage.full,
                            &frame_damage,
                            full_damage,
                        );
                    }
                    if let Some(queued) = (*rec).queued_staged_dmabuf.as_mut() {
                        accumulate_damage(
                            &mut queued.damage.rects,
                            &mut queued.damage.full,
                            &frame_damage,
                            full_damage,
                        );
                    }
                }
            }
        }
        if !staged_dmabuf {
            accumulate_committed_damage(&mut *rec, &frame_damage, full_damage);
            // wl_surface.frame & wp_presentation.feedback: applied on commit
            // when the buffer actually latches (staged commits carry their own
            // callbacks/feedback until fence promotion).
            (*rec)
                .frame_callbacks
                .append(&mut (*rec).pending_frame_callbacks);
            (*rec)
                .presentation_feedback
                .append(&mut (*rec).pending_presentation_feedback);
        } else if geometry_changed || appearance_changed {
            // Metadata is already applied to the live surface. Repaint its
            // retained buffer with the new metadata while waiting for the fence.
            accumulate_committed_damage(&mut *rec, &[], true);
            (*rec).generation = (*rec).generation.wrapping_add(1);
        }

        if log::log_enabled!(target: "tessera.damage.commit", log::Level::Trace) {
            log::trace!(
                target: "tessera.damage.commit",
                "commit damage decision metric=commit.decision count=1 surface={} window={:?} generation={} buffer_set={} damage_reported={} geometry_revision={} damage_space_changed={} unknown_full={} buffer_extent={:?} frame_damage={:?} surface_damage={:?} buffer_damage={:?} committed_damage={:?} committed_full={}",
                (*rec).resource as usize,
                (*rec).window.id,
                (*rec).generation,
                buffer_set,
                damage_reported,
                geometry_revision_changed,
                damage_space_changed,
                unknown_full,
                buffer_dims,
                frame_damage,
                surface_damage,
                pending_buffer_damage,
                (*rec).committed_damage,
                (*rec).committed_damage_full,
            );
        }

        // Buffer transform/scale/viewport/window-geometry commits alter the
        // composed pixels even when no new wl_buffer is attached. Give the
        // render/damage generation tracker an edge to observe; its geometry
        // guard conservatively promotes these cases to full damage.
        if visual_metadata_changed && !buffer_set {
            (*rec).generation = (*rec).generation.wrapping_add(1);
        }

        handle_toplevel_mapping(rec, was_mapped);
        if !(*rec).state.is_null() && !(*rec).xdg_toplevel.is_null() {
            let window = (*rec).window.id;
            if was_mapped != (*rec).mapped || old_window_size != (*rec).window.size {
                (*(*rec).state).queue_interaction_domain_layouts_for_window(window);
            }
        }
        if !(*rec).mapped && was_mapped && !(*rec).xdg_toplevel.is_null() {
            defer_keyboard_focus_after_toplevel_unmap(rec);
        }
        if !(*rec).mapped && was_mapped && !(*rec).xdg_popup.is_null() && (*rec).popup_grabbed {
            let mut focus_after_dismissal = popup_keyboard_focus_after_dismissal(rec);
            if let Some(seat) = (*rec).popup_grab_seat.take()
                && !(*rec).state.is_null()
            {
                if focus_after_dismissal.is_null() {
                    focus_after_dismissal =
                        keyboard_focus_fallback(&*(*rec).state, seat, (*rec).resource);
                }
                (*(*rec).state).pending_keyboard_focus.insert(
                    seat,
                    DeferredKeyboardFocus {
                        target: focus_after_dismissal,
                        restoring_from: (*rec).resource,
                    },
                );
            }
            (*rec).popup_grabbed = false;
        }
        if (*rec).mapped
            && !was_mapped
            && !(*rec).xdg_popup.is_null()
            && (*rec).popup_grabbed
            && let Some(seat) = (*rec).popup_grab_seat
            && !(*rec).state.is_null()
        {
            // The xdg-shell grab contract requires the topmost grabbing popup
            // to hold keyboard focus. Defer out of this libwayland callback so
            // no second mutable `Server` aliases `State`.
            (*(*rec).state).pending_keyboard_focus.insert(
                seat,
                DeferredKeyboardFocus {
                    target: (*rec).resource,
                    restoring_from: std::ptr::null_mut(),
                },
            );
        }
        update_surface_enter_leave_events(rec, was_mapped);
        // A surface appearing, disappearing, or changing its input region while
        // mapped changes what is under a stationary cursor. Defer a pointer
        // re-hit to dispatch (protocol callbacks cannot re-enter the Server
        // here): without it a popup or expanding shell panel (e.g. an autohide
        // dock sliding out under a resting pointer) never receives
        // wl_pointer.enter until the next motion. Cursor and drag-icon surfaces
        // track the pointer by design and are excluded.
        if (was_mapped != (*rec).mapped || (input_region_changed && (*rec).mapped))
            && !(*rec).cursor_role
            && !(*rec).drag_icon_role
            && !(*rec).state.is_null()
        {
            schedule_pointer_rehit((*rec).state, None);
        }
        let children = (*rec).children.clone();
        for child in children {
            if child.is_null() || !(*child).subsurface_cached_commit {
                continue;
            }
            (*child).subsurface_applying_cached = true;
            surface_commit(std::ptr::null_mut(), (*child).resource);
            (*child).subsurface_applying_cached = false;
        }
        if !(*rec).state.is_null() && ((*rec).cursor_role || (*rec).drag_icon_role) {
            update_overlay_positions((*rec).state);
        }
        extensions::input_popup_surface_committed(rec);
        if scene_changed && (was_mapped || (*rec).mapped) && !(*rec).state.is_null() {
            let root = surface_root_toplevel(rec);
            if !root.is_null() && (*root).window.id.0 != 0 {
                (*(*rec).state).damaged_windows.insert((*root).window.id);
            }
        }
        extensions::session_lock_surface_committed(rec);
        extensions::shell_panel_surface_committed(rec);
    }
}

unsafe extern "C" fn surface_frame(
    client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    callback_id: u32,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut SurfaceRec;
        let cb =
            ffi::checked_fixed_v1_resource_create(client, &ffi::wl_callback_interface, callback_id);
        if cb.is_null() {
            return;
        }
        if rec.is_null() {
            ffi::wl_resource_destroy(cb);
            return;
        }
        ffi::wl_resource_set_implementation(
            cb,
            std::ptr::null(),
            rec as *mut c_void,
            Some(frame_resource_destroy),
        );
        (*rec).pending_frame_callbacks.push(cb);
    }
}

/// Unlink a destroyed frame callback resource from the surface that queued it.
unsafe extern "C" fn frame_resource_destroy(resource: *mut ffi::wl_resource) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut SurfaceRec;
        if rec.is_null() {
            return;
        }
        (*rec).frame_callbacks.retain(|&f| f != resource);
        (*rec).pending_frame_callbacks.retain(|&f| f != resource);
        if let Some(staged) = (*rec).staged_dmabuf.as_mut() {
            staged.frame_callbacks.retain(|&f| f != resource);
        }
        if let Some(staged) = (*rec).queued_staged_dmabuf.as_mut() {
            staged.frame_callbacks.retain(|&f| f != resource);
        }
    }
}

/// Destroy all outstanding frame callbacks queued on `rec` without emitting
/// events (e.g. when the surface is destroyed before presenting).
pub(crate) unsafe fn discard_surface_frame_callbacks(rec: *mut SurfaceRec) {
    if rec.is_null() {
        return;
    }
    unsafe {
        let callbacks = std::mem::take(&mut (*rec).frame_callbacks);
        let pending = std::mem::take(&mut (*rec).pending_frame_callbacks);
        for cb in callbacks.into_iter().chain(pending) {
            if cb.is_null() {
                continue;
            }
            ffi::wl_resource_set_implementation(cb, std::ptr::null(), std::ptr::null_mut(), None);
            ffi::wl_resource_destroy(cb);
        }
    }
}

unsafe extern "C" fn surface_set_opaque_region(
    _client: *mut ffi::wl_client,
    surface: *mut ffi::wl_resource,
    region: *mut ffi::wl_resource,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(surface) as *mut SurfaceRec;
        if rec.is_null() {
            return;
        }
        let value = if region.is_null() {
            None
        } else {
            let region = ffi::wl_resource_get_user_data(region) as *mut RegionRec;
            if region.is_null() {
                Some(Vec::new())
            } else {
                Some((*region).rects.clone())
            }
        };
        (*rec).pending_opaque_region = Some(value);
    }
}

unsafe extern "C" fn surface_set_input_region(
    _client: *mut ffi::wl_client,
    surface: *mut ffi::wl_resource,
    region: *mut ffi::wl_resource,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(surface) as *mut SurfaceRec;
        if rec.is_null() {
            return;
        }
        let value = if region.is_null() {
            None
        } else {
            let region = ffi::wl_resource_get_user_data(region) as *mut RegionRec;
            if region.is_null() {
                Some(Vec::new())
            } else {
                Some((*region).rects.clone())
            }
        };
        (*rec).pending_input_region = Some(value);
    }
}

/// `wl_surface.set_buffer_transform` (v2+): records how the client has
/// pre-rotated the buffer. The renderer applies the inverse at composite
/// time via CPU staging (tessera-composite) — a GPU-side transform in gfx's image
/// shader is the long-term path.
unsafe extern "C" fn surface_set_buffer_transform(
    _c: *mut ffi::wl_client,
    r: *mut ffi::wl_resource,
    value: i32,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(r) as *mut SurfaceRec;
        if rec.is_null() {
            return;
        }
        let transform = match value as u32 {
            0 => tessera_primitives::Transform::Normal,
            1 => tessera_primitives::Transform::Rotate90,
            2 => tessera_primitives::Transform::Rotate180,
            3 => tessera_primitives::Transform::Rotate270,
            4 => tessera_primitives::Transform::FlipHorizontal,
            5 => tessera_primitives::Transform::FlipRotate90,
            6 => tessera_primitives::Transform::FlipRotate180,
            7 => tessera_primitives::Transform::FlipRotate270,
            _ => {
                ffi::wl_resource_post_error(r, 1, c"invalid wl_output.transform value".as_ptr());
                return;
            }
        };
        (*rec).pending_transform = transform;
    }
}

/// `wl_surface.set_buffer_scale` (v2+): records the HiDPI scale.
unsafe extern "C" fn surface_set_buffer_scale(
    _c: *mut ffi::wl_client,
    r: *mut ffi::wl_resource,
    value: i32,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(r) as *mut SurfaceRec;
        if rec.is_null() {
            return;
        }
        if value < 1 {
            ffi::wl_resource_post_error(r, 0, c"buffer scale must be positive".as_ptr());
            return;
        }
        (*rec).pending_scale = value;
    }
}
/// Ceiling on rectangles accumulated between commits. `wl_surface.damage`
/// can be called arbitrarily many times before a commit, and the committed
/// path only drains the list at commit — without a bound, a client (or a
/// buggy toolkit) streaming damage without committing grows the Vec without
/// limit for as long as it likes. Crossing the bound collapses to the
/// bounding box, which is conservative (it covers every declared rect).
pub(crate) const MAX_PENDING_DAMAGE_RECTS: usize = 1024;

/// Append a damage rectangle to a between-commits accumulator, collapsing to
/// the bounding box once the rectangle budget is exhausted.
pub(crate) fn push_pending_damage(
    list: &mut Vec<tessera_primitives::Rect>,
    rect: tessera_primitives::Rect,
) {
    if list.len() < MAX_PENDING_DAMAGE_RECTS {
        list.push(rect);
        return;
    }
    // Budget exhausted: fold the whole list into its bounding box plus the
    // new rect, keeping the list at one conservative entry instead of
    // growing per request.
    let mut bbox = damage_bbox(list).unwrap_or(rect);
    if let Some(merged) = damage_bbox(&[bbox, rect]) {
        bbox = merged;
    } else {
        // The span cannot be represented as one Rect; degrade to full
        // surface damage semantics by clearing — the commit path treats an
        // empty list with a committed buffer as unknown/full damage.
        list.clear();
        return;
    }
    list.clear();
    list.push(bbox);
}

/// `wl_surface.damage` (v1): damage in surface-local logical coordinates —
/// the post-viewport extent, exactly the space `SurfacePixels::damage`
/// exposes. The geometry conversion at the producer/consumer boundary owns the
/// surface→buffer inverse; no consumer re-derives a scale factor here.
unsafe extern "C" fn surface_damage(
    _c: *mut ffi::wl_client,
    r: *mut ffi::wl_resource,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(r) as *mut SurfaceRec;
        if rec.is_null() || w <= 0 || h <= 0 {
            return;
        }
        (*rec).pending_damage_reported = true;
        push_pending_damage(
            &mut (*rec).pending_damage,
            tessera_primitives::Rect::new(x, y, w, h),
        );
    }
}

/// `wl_surface.damage_buffer` (v4): damage in buffer coordinates. Keep it
/// separate from surface damage until commit, when the final pending
/// scale/transform/viewport state is known.
///
/// Query the pixel dimensions of a pending `wl_buffer` so buffer-coordinate
/// damage can be geometrically transformed at commit. Returns `None` for buffer
/// types whose dimensions are not locally known (e.g. an EGL/legacy buffer the
/// compositor does not recognise), in which case damage is conservatively
/// treated as unmappable. SHM buffers expose width/height via libwayland; dma-buf
/// buffers carry them on the `DmabufBuffer` user-data.
unsafe fn pending_buffer_dimensions(buffer: *mut ffi::wl_resource) -> Option<(i32, i32)> {
    unsafe {
        let shm = ffi::wl_shm_buffer_get(buffer);
        if !shm.is_null() {
            let w = ffi::wl_shm_buffer_get_width(shm);
            let h = ffi::wl_shm_buffer_get_height(shm);
            return Some((w, h));
        }
        let is_dmabuf = ffi::wl_resource_instance_of(
            buffer,
            &ffi::wl_buffer_interface,
            &WL_BUFFER_IMPL as *const _ as *const c_void,
        ) != 0;
        if is_dmabuf {
            let db = ffi::wl_resource_get_user_data(buffer) as *const DmabufBuffer;
            if !db.is_null() && (*db).have_plane {
                return Some(((*db).width, (*db).height));
            }
        }
        None
    }
}

unsafe extern "C" fn surface_damage_buffer(
    _c: *mut ffi::wl_client,
    r: *mut ffi::wl_resource,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(r) as *mut SurfaceRec;
        if rec.is_null() || w <= 0 || h <= 0 {
            return;
        }
        (*rec).pending_damage_reported = true;
        push_pending_damage(
            &mut (*rec).pending_buffer_damage,
            tessera_primitives::Rect::new(x, y, w, h),
        );
    }
}

unsafe extern "C" fn surface_resource_destroy(resource: *mut ffi::wl_resource) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut SurfaceRec;
        if rec.is_null() {
            return;
        }
        if !(*rec).xdg_toplevel.is_null() {
            defer_keyboard_focus_after_toplevel_unmap(rec);
            // ADR-0029 close transition: the wl_surface is being destroyed
            // while still mapped (no null-buffer unmap happened first).
            // Snapshot before `retire_surface_buffer` clears the contents.
            if !(*rec).state.is_null() {
                (*(*rec).state).note_close_transition(rec);
            }
        }
        if !(*rec).viewport_resource.is_null() {
            let viewport =
                ffi::wl_resource_get_user_data((*rec).viewport_resource) as *mut ViewportRec;
            if !viewport.is_null() {
                (*viewport).surface = std::ptr::null_mut();
            }
            (*rec).viewport_resource = std::ptr::null_mut();
        }
        extensions::fractional_scale_surface_destroyed(rec);
        extensions::tearing_control_surface_destroyed(rec);
        extensions::content_type_surface_destroyed(rec);
        extensions::color_management_surface_destroyed(rec);
        extensions::alpha_modifier_surface_destroyed(rec);
        extensions::color_representation_surface_destroyed(rec);
        extensions::fifo_surface_destroyed(rec);
        extensions::commit_timing_surface_destroyed(rec);
        extensions::xdg_dialog_surface_destroyed(rec);
        extensions::session_lock_surface_destroyed(rec);
        extensions::shell_panel_surface_destroyed(rec);
        extensions::idle_inhibit_surface_destroyed(rec);
        extensions::drm_syncobj_surface_destroyed(rec);
        extensions::input_popup_surface_destroyed(rec);
        extensions::xdg_foreign_surface_destroyed(rec, (*rec).state);
        // Retire any staged dma-buf BEFORE discarding surface feedback and frame
        // callbacks so callbacks forwarded out of `staged_dmabuf` are also
        // detached cleanly before `rec` is freed (prevents UAF on client disconnect).
        retire_staged_dmabuf(rec);
        // No frame can carry this surface any more; finish its outstanding
        // presentation feedback as discarded (ADR-0122).
        extensions::discard_surface_feedback(rec);
        for (_, batch) in std::mem::take(&mut (*rec).submitted_feedback) {
            extensions::discard_feedback(rec, batch.resources);
        }
        discard_surface_frame_callbacks(rec);
        for cb in std::mem::take(&mut (*rec).pending_release_callbacks) {
            if !cb.is_null() {
                ffi::wl_resource_set_user_data(cb, std::ptr::null_mut());
                ffi::wl_resource_destroy(cb);
            }
        }
        retire_surface_buffer(rec);
        if (*rec).committed_acquire_fence >= 0 {
            libc_close((*rec).committed_acquire_fence);
            (*rec).committed_acquire_fence = -1;
        }
        (*rec).committed_syncobj_acquire = None;
        if let Some(mut release) = (*rec).committed_syncobj_release.take() {
            release.signal_completed();
        }
        // Drop the toplevel from its workspace (ADR-0025). Idempotent: a no-op
        // for surfaces that never mapped or had no toplevel role. Run before the
        // slot is nulled so the resource address is still readable.
        if !(*rec).state.is_null() {
            let state = &mut *(*rec).state;
            if (*rec).window.parent.is_none()
                && let Some(app_id) = (*rec).window.app_id.as_deref()
                && !app_id.is_empty()
                && let Some(rect) = persistable_floating_rect(&*rec)
            {
                let ws_idx = state.workspace_number_for_window((*rec).window.id);

                state.persist_app_geometry(app_id, rect, ws_idx, Some((*rec).window.layout_role));
            }
            let seats = state.seat_ids();
            for seat in seats {
                let Some(_guard) = ActiveSeatGuard::enter_existing(state, seat) else {
                    continue;
                };
                extensions::keyboard_shortcuts_surface_destroyed(state, resource);
                if state.pointer_focus == resource {
                    extensions::pointer_constraint_focus_changed(
                        state,
                        resource,
                        std::ptr::null_mut(),
                    );
                }
                if state.keyboard_focus == resource {
                    keyboard_focus_dependencies_changed(state, resource, std::ptr::null_mut());
                }
            }
            for (_, runtime) in state.iter_seats_mut() {
                if runtime.cursor_surface == resource {
                    runtime.cursor_surface = std::ptr::null_mut();
                    runtime.cursor_hidden = false;
                    runtime.cursor_shape = 1;
                }
                if let Some(drag) = runtime.drag.as_mut()
                    && drag.icon == resource
                {
                    drag.icon = std::ptr::null_mut();
                }
                if runtime.implicit_grab_surface == resource {
                    runtime.implicit_grab_surface = std::ptr::null_mut();
                    runtime.implicit_grab_active = false;
                    runtime.client_pressed_buttons.clear();
                }
                if runtime.pointer_focus == resource {
                    runtime.pointer_focus = std::ptr::null_mut();
                }
                if runtime.keyboard_focus == resource {
                    runtime.keyboard_focus = std::ptr::null_mut();
                }
                if runtime.tablet_focus == resource {
                    runtime.tablet_focus = std::ptr::null_mut();
                }
            }
            let id = (*rec).window.id;
            state.unregister_window(id);
            if state
                .pending_activation
                .is_some_and(|(_, pending)| pending == resource)
            {
                state.pending_activation = None;
            }
            // Session-lock focus keeps non-owning resource pointers across
            // dispatch batches. Revoke them at the surface's single reclaim
            // point so neither pre-lock restoration nor a pending lock-focus
            // transition can dereference a destroyed wl_resource.
            revoke_session_lock_focus(state, resource);
            state
                .pending_keyboard_focus
                .retain(|_, pending| pending.target != resource);
            state.workspaces.remove_toplevel(id);
            // Notify foreign-toplevel listeners the window is gone.
            if !(*rec).xdg_toplevel.is_null() {
                extensions::foreign_toplevel_removed(id.0, state);
            }
            for child in state.live_surfaces() {
                if (*child).popup_parent == rec {
                    (*child).popup_parent = std::ptr::null_mut();
                }
            }
        }
        (*rec).dmabuf = None;
        // Detach from the parent's children list and orphan any children of this
        // surface so they do not keep a dangling parent pointer. Children stay in
        // the surfaces Vec and remain mapped (the client may re-parent them).
        detach_from_parent(rec);
        for child in std::mem::take(&mut (*rec).children) {
            (*child).parent = std::ptr::null_mut();
        }
        // Detach from the surfaces list so iterators stop visiting this rec, then
        // reclaim the allocation. Removal is order-preserving because the Vec
        // order is the stacking order (see raise_toplevel), and the shifted tail
        // is renumbered so every live record's destroy-slot `index` keeps
        // matching its position. A long session churns surfaces (popups,
        // tooltips, drag icons); leaving a tombstone here made every frame's
        // scene walks grow with cumulative churn instead of the live count.
        if !(*rec).state.is_null() {
            let surfaces = &mut (*(*rec).state).surfaces;
            let idx = (*rec).index;
            let pos = if idx < surfaces.len() && surfaces[idx] == rec {
                Some(idx)
            } else {
                surfaces.iter().position(|p| *p == rec)
            };
            if let Some(pos) = pos {
                surfaces.remove(pos);
                for (offset, ptr) in surfaces[pos..].iter().copied().enumerate() {
                    (*ptr).index = pos + offset;
                }
            }
        }
        drop(Box::from_raw(rec));
    }
}

pub(crate) fn revoke_session_lock_focus(state: &mut State, resource: *mut ffi::wl_resource) {
    if state.pre_lock_keyboard_focus == resource {
        state.pre_lock_keyboard_focus = std::ptr::null_mut();
    }
    if state.pending_lock_focus == resource {
        state.pending_lock_focus = std::ptr::null_mut();
        state.lock_focus_dirty = true;
    }
}

// ----- wl_region ----------------------------------------------------------

static REGION_IMPL: ffi::wl_region_interface_impl = ffi::wl_region_interface_impl {
    destroy: region_destroy,
    add: region_add,
    subtract: region_subtract,
};

unsafe extern "C" fn region_destroy(_client: *mut ffi::wl_client, resource: *mut ffi::wl_resource) {
    unsafe {
        ffi::wl_resource_destroy(resource);
    }
}

unsafe extern "C" fn region_add(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) {
    unsafe {
        let region = ffi::wl_resource_get_user_data(resource) as *mut RegionRec;
        if !region.is_null() && width > 0 && height > 0 {
            push_region_rect(
                &mut (*region).rects,
                tessera_primitives::Rect::new(x, y, width, height),
            );
        }
    }
}

/// Ceiling on rectangles retained by one `wl_region`. Regions are entirely
/// client-controlled and live until the resource is destroyed; without a
/// bound a client can push unlimited rects into one region and keep it
/// alive, and those rects are later cloned into surface state and walked by
/// the per-frame occlusion pass. Crossing the bound collapses to the
/// bounding box — conservative (it covers every declared rect) and bounded.
pub(crate) const MAX_REGION_RECTS: usize = 1024;

/// Append a rectangle to a `wl_region`, collapsing to the bounding box once
/// the rectangle budget is exhausted.
pub(crate) fn push_region_rect(
    rects: &mut Vec<tessera_primitives::Rect>,
    rect: tessera_primitives::Rect,
) {
    if rects.len() < MAX_REGION_RECTS {
        rects.push(rect);
        return;
    }
    let mut bbox = damage_bbox(rects).unwrap_or(rect);
    if let Some(merged) = damage_bbox(&[bbox, rect]) {
        bbox = merged;
    }
    rects.clear();
    rects.push(bbox);
}

pub(crate) fn subtract_rect(
    source: tessera_primitives::Rect,
    cut: tessera_primitives::Rect,
) -> Vec<tessera_primitives::Rect> {
    let sx1 = source.origin.x;
    let sy1 = source.origin.y;
    let sx2 = sx1.saturating_add(source.size.w);
    let sy2 = sy1.saturating_add(source.size.h);
    let cx1 = cut.origin.x.max(sx1);
    let cy1 = cut.origin.y.max(sy1);
    let cx2 = cut.origin.x.saturating_add(cut.size.w).min(sx2);
    let cy2 = cut.origin.y.saturating_add(cut.size.h).min(sy2);
    if cx1 >= cx2 || cy1 >= cy2 {
        return vec![source];
    }
    let candidates = [
        tessera_primitives::Rect::new(sx1, sy1, source.size.w, cy1 - sy1),
        tessera_primitives::Rect::new(sx1, cy2, source.size.w, sy2 - cy2),
        tessera_primitives::Rect::new(sx1, cy1, cx1 - sx1, cy2 - cy1),
        tessera_primitives::Rect::new(cx2, cy1, sx2 - cx2, cy2 - cy1),
    ];
    candidates
        .into_iter()
        .filter(|rect| rect.size.w > 0 && rect.size.h > 0)
        .collect()
}

unsafe extern "C" fn region_subtract(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) {
    unsafe {
        let region = ffi::wl_resource_get_user_data(resource) as *mut RegionRec;
        if region.is_null() || width <= 0 || height <= 0 {
            return;
        }
        let cut = tessera_primitives::Rect::new(x, y, width, height);
        (*region).rects = std::mem::take(&mut (*region).rects)
            .into_iter()
            .flat_map(|rect| subtract_rect(rect, cut))
            .collect();
    }
}

unsafe extern "C" fn region_resource_destroy(resource: *mut ffi::wl_resource) {
    unsafe {
        let region = ffi::wl_resource_get_user_data(resource) as *mut RegionRec;
        if !region.is_null() {
            drop(Box::from_raw(region));
        }
    }
}

#[cfg(test)]
mod staged_dmabuf_tests {
    use super::*;

    fn make_test_dmabuf(width: i32, height: i32, fence_fd: i32) -> DmabufBuffer {
        let mut db = DmabufBuffer::empty(std::ptr::null_mut());
        db.width = width;
        db.height = height;
        db.drm_format = 0x3432_5258;
        db.have_plane = true;
        db.acquire_fence.set(fence_fd);
        db
    }

    #[test]
    fn staged_dmabuf_promotion_keeps_damage_since_the_last_present() {
        use tessera_primitives::Rect;

        let mut surface = Box::new(SurfaceRec::new(std::ptr::null_mut()));
        surface.mapped = true;
        surface.width = 640;
        surface.height = 480;
        surface.dmabuf = Some(make_test_dmabuf(640, 480, -1));
        let live = Rect::new(4, 8, 16, 12);
        let superseded = Rect::new(192, 96, 8, 10);
        let newest = Rect::new(48, 64, 32, 7);
        accumulate_committed_damage(&mut surface, &[live], false);

        let staged = |damage| StagedDmabufCommit {
            dmabuf: make_test_dmabuf(640, 480, -1),
            buffer: std::ptr::null_mut(),
            release_callbacks: Vec::new(),
            syncobj_release: None,
            frame_callbacks: Vec::new(),
            presentation_feedback: Vec::new(),
            damage,
            fence_event_source: std::ptr::null_mut(),
            staged_at_ns: 1,
        };
        surface.staged_dmabuf = Some(staged(StagedCommitDamage {
            rects: vec![superseded],
            full: false,
        }));
        let rec: *mut SurfaceRec = surface.as_mut();
        let mut damage = unsafe { retire_staged_dmabuf(rec) };
        accumulate_damage(&mut damage.rects, &mut damage.full, &[newest], false);
        surface.staged_dmabuf = Some(staged(damage));
        assert_eq!(surface.committed_damage, [live]);

        assert!(unsafe { promote_staged_dmabuf(rec, 2) });
        assert!(!surface.committed_damage_full);
        assert_eq!(surface.committed_damage.len(), 3);
        for rect in [live, superseded, newest] {
            assert!(surface.committed_damage.contains(&rect));
        }
    }

    #[test]
    fn destroyed_protocol_resources_unlink_from_pending_staged_and_current_buffers() {
        let mut surface = SurfaceRec::new(std::ptr::null_mut());
        let mut resources = [0u8; 3];
        let buffer = (&mut resources[0] as *mut u8).cast();
        let release = (&mut resources[1] as *mut u8).cast();
        let other_release = (&mut resources[2] as *mut u8).cast();
        surface.pending_buffer = buffer;
        surface.pending_buffer_set = true;
        surface.current_buffer = buffer;
        surface.pending_release_callbacks = vec![release];
        surface.current_release_callbacks = vec![release];
        surface.staged_dmabuf = Some(StagedDmabufCommit {
            dmabuf: make_test_dmabuf(640, 480, -1),
            buffer,
            release_callbacks: vec![release, other_release],
            syncobj_release: None,
            frame_callbacks: Vec::new(),
            presentation_feedback: Vec::new(),
            damage: StagedCommitDamage::default(),
            fence_event_source: std::ptr::null_mut(),
            staged_at_ns: 1,
        });
        surface.queued_staged_dmabuf = Some(StagedDmabufCommit {
            dmabuf: make_test_dmabuf(640, 480, -1),
            buffer,
            release_callbacks: vec![release, other_release],
            syncobj_release: None,
            frame_callbacks: Vec::new(),
            presentation_feedback: Vec::new(),
            damage: StagedCommitDamage::default(),
            fence_event_source: std::ptr::null_mut(),
            staged_at_ns: 2,
        });

        surface.forget_dmabuf_resource(buffer);
        surface.forget_buffer_release_callback(release);
        assert!(surface.pending_buffer.is_null());
        assert!(!surface.pending_buffer_set);
        assert!(surface.current_buffer.is_null());
        assert!(surface.pending_release_callbacks.is_empty());
        assert!(surface.current_release_callbacks.is_empty());
        let staged = surface
            .staged_dmabuf
            .as_ref()
            .expect("still holds the front DMA-BUF");
        assert!(staged.buffer.is_null());
        assert_eq!(staged.release_callbacks, [other_release]);
        let queued = surface
            .queued_staged_dmabuf
            .as_ref()
            .expect("still holds the queued DMA-BUF");
        assert!(queued.buffer.is_null());
        assert_eq!(queued.release_callbacks, [other_release]);
    }

    #[test]
    fn appearance_only_commit_invalidates_live_and_staged_damage() {
        use std::os::{fd::IntoRawFd, unix::net::UnixStream};

        let mut server = Server::new_without_listener().expect("Wayland server");
        let (_peer, socket) = UnixStream::pair().expect("Wayland client socket");
        // SAFETY: the server stays live and libwayland owns the transferred fd.
        unsafe {
            let client = ffi::wl_client_create(server.state.display, socket.into_raw_fd());
            assert!(!client.is_null());
            compositor_bind(client, (&mut *server.state as *mut State).cast(), 1, 2);
            let compositor = ffi::wl_client_get_object(client, 2);
            assert!(!compositor.is_null());
            compositor_create_surface(client, compositor, 3);
            let resource = ffi::wl_client_get_object(client, 3);
            assert!(!resource.is_null());
            let rec = ffi::wl_resource_get_user_data(resource).cast::<SurfaceRec>();
            assert!(!rec.is_null());
            let surface = &mut *rec;
            surface.mapped = true;
            surface.width = 640;
            surface.height = 480;
            surface.dmabuf = Some(make_test_dmabuf(640, 480, -1));
            surface.staged_dmabuf = Some(StagedDmabufCommit {
                dmabuf: make_test_dmabuf(640, 480, -1),
                buffer: std::ptr::null_mut(),
                release_callbacks: Vec::new(),
                syncobj_release: None,
                frame_callbacks: Vec::new(),
                presentation_feedback: Vec::new(),
                damage: StagedCommitDamage::default(),
                fence_event_source: std::ptr::null_mut(),
                staged_at_ns: 1,
            });
            surface.queued_staged_dmabuf = Some(StagedDmabufCommit {
                dmabuf: make_test_dmabuf(640, 480, -1),
                buffer: std::ptr::null_mut(),
                release_callbacks: Vec::new(),
                syncobj_release: None,
                frame_callbacks: Vec::new(),
                presentation_feedback: Vec::new(),
                damage: StagedCommitDamage::default(),
                fence_event_source: std::ptr::null_mut(),
                staged_at_ns: 2,
            });
            surface.pending_alpha_multiplier = 0.5;
            surface_commit(client, resource);

            let surface = &*rec;
            assert_eq!(surface.alpha_multiplier, 0.5);
            assert_eq!(surface.generation, 1);
            assert!(surface.committed_damage_full);
            assert!(
                surface
                    .staged_dmabuf
                    .as_ref()
                    .is_some_and(|s| s.damage.full)
            );
            assert!(
                surface
                    .queued_staged_dmabuf
                    .as_ref()
                    .is_some_and(|s| s.damage.full)
            );
            ffi::wl_resource_destroy(resource);
        }
    }

    #[test]
    fn staged_dmabuf_holds_until_fence_signals_then_promotes_atomically() {
        let mut surface = Box::new(SurfaceRec::new(std::ptr::null_mut()));
        surface.mapped = true;
        surface.width = 640;
        surface.height = 480;
        surface.generation = 7;
        surface.dmabuf = Some(make_test_dmabuf(640, 480, -1));

        let efd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
        assert!(efd >= 0);
        surface.staged_dmabuf = Some(StagedDmabufCommit {
            dmabuf: make_test_dmabuf(1280, 720, efd),
            buffer: std::ptr::null_mut(),
            release_callbacks: Vec::new(),
            syncobj_release: None,
            frame_callbacks: Vec::new(),
            presentation_feedback: Vec::new(),
            damage: StagedCommitDamage::default(),
            fence_event_source: std::ptr::null_mut(),
            staged_at_ns: 1_000_000,
        });

        let rec: *mut SurfaceRec = surface.as_mut();
        // Fence unsignaled & within deadline -> must keep old buffer live.
        assert!(!unsafe { promote_staged_dmabuf(rec, 1_000_000 + 50_000_000) });
        assert_eq!(surface.width, 640);
        assert_eq!(surface.height, 480);
        assert_eq!(surface.generation, 7);
        assert!(surface.staged_dmabuf.is_some());

        // Signal the fence -> must promote immediately and bump generation + full damage.
        let val: u64 = 1;
        let written = unsafe {
            libc::write(
                efd,
                (&val as *const u64).cast::<c_void>(),
                std::mem::size_of::<u64>(),
            )
        };
        assert_eq!(written, 8);
        assert!(unsafe { promote_staged_dmabuf(rec, 1_000_000 + 51_000_000) });
        assert_eq!(surface.width, 1280);
        assert_eq!(surface.height, 720);
        assert_eq!(surface.generation, 8);
        assert!(surface.committed_damage_full);
        assert!(surface.staged_dmabuf.is_none());
    }

    #[test]
    fn staged_dmabuf_forces_promotion_after_bounded_deadline() {
        let mut surface = Box::new(SurfaceRec::new(std::ptr::null_mut()));
        surface.mapped = true;
        surface.width = 800;
        surface.height = 600;
        surface.generation = 3;
        surface.dmabuf = Some(make_test_dmabuf(800, 600, -1));

        let efd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
        assert!(efd >= 0);
        surface.staged_dmabuf = Some(StagedDmabufCommit {
            dmabuf: make_test_dmabuf(1920, 1080, efd),
            buffer: std::ptr::null_mut(),
            release_callbacks: Vec::new(),
            syncobj_release: None,
            frame_callbacks: Vec::new(),
            presentation_feedback: Vec::new(),
            damage: StagedCommitDamage::default(),
            fence_event_source: std::ptr::null_mut(),
            staged_at_ns: 10_000,
        });

        let rec: *mut SurfaceRec = surface.as_mut();
        assert!(unsafe { promote_staged_dmabuf(rec, 10_000 + STAGED_DMABUF_HOLD_DEADLINE_NS) });
        assert_eq!(surface.width, 1920);
        assert_eq!(surface.height, 1080);
        assert_eq!(surface.generation, 4);
        assert!(surface.staged_dmabuf.is_none());
    }

    #[test]
    fn queued_staged_dmabuf_prevents_livelock_and_slides_forward_on_promotion() {
        use tessera_primitives::Rect;

        let mut surface = Box::new(SurfaceRec::new(std::ptr::null_mut()));
        surface.mapped = true;
        surface.width = 640;
        surface.height = 480;
        surface.generation = 1;
        surface.dmabuf = Some(make_test_dmabuf(640, 480, -1));

        let front_efd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
        let queued_efd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
        assert!(front_efd >= 0 && queued_efd >= 0);

        let front_damage = Rect::new(0, 0, 100, 100);
        let queued_damage = Rect::new(100, 100, 200, 200);
        surface.staged_dmabuf = Some(StagedDmabufCommit {
            dmabuf: make_test_dmabuf(1280, 720, front_efd),
            buffer: std::ptr::null_mut(),
            release_callbacks: Vec::new(),
            syncobj_release: None,
            frame_callbacks: Vec::new(),
            presentation_feedback: Vec::new(),
            damage: StagedCommitDamage {
                rects: vec![front_damage],
                full: false,
            },
            fence_event_source: std::ptr::null_mut(),
            staged_at_ns: 1_000_000,
        });
        surface.queued_staged_dmabuf = Some(StagedDmabufCommit {
            dmabuf: make_test_dmabuf(1920, 1080, queued_efd),
            buffer: std::ptr::null_mut(),
            release_callbacks: Vec::new(),
            syncobj_release: None,
            frame_callbacks: Vec::new(),
            presentation_feedback: Vec::new(),
            damage: StagedCommitDamage {
                rects: vec![queued_damage],
                full: false,
            },
            fence_event_source: std::ptr::null_mut(),
            staged_at_ns: 9_000_000,
        });

        let rec: *mut SurfaceRec = surface.as_mut();
        // Neither fence signaled yet: front stays intact and nothing promotes.
        assert!(!unsafe { promote_staged_dmabuf(rec, 20_000_000) });
        assert_eq!(surface.width, 640);
        assert!(surface.staged_dmabuf.is_some());
        assert!(surface.queued_staged_dmabuf.is_some());

        // Signal front fence only: front promotes, queued slides into front slot.
        let one: u64 = 1;
        assert_eq!(
            unsafe {
                libc::write(
                    front_efd,
                    (&one as *const u64).cast::<c_void>(),
                    std::mem::size_of::<u64>(),
                )
            },
            8
        );
        assert!(unsafe { promote_staged_dmabuf(rec, 25_000_000) });
        assert_eq!(surface.width, 1280);
        assert_eq!(surface.height, 720);
        assert_eq!(surface.generation, 2);
        assert!(surface.staged_dmabuf.is_some());
        assert!(surface.queued_staged_dmabuf.is_none());
        assert_eq!(surface.staged_dmabuf.as_ref().unwrap().dmabuf.width, 1920);

        // Signal the newly slid front fence: promotes cleanly and empties queue.
        assert_eq!(
            unsafe {
                libc::write(
                    queued_efd,
                    (&one as *const u64).cast::<c_void>(),
                    std::mem::size_of::<u64>(),
                )
            },
            8
        );
        assert!(unsafe { promote_staged_dmabuf(rec, 35_000_000) });
        assert_eq!(surface.width, 1920);
        assert_eq!(surface.height, 1080);
        assert_eq!(surface.generation, 3);
        assert!(surface.staged_dmabuf.is_none());
        assert!(surface.queued_staged_dmabuf.is_none());
    }

    #[test]
    fn promote_advances_through_both_slots_when_queued_commit_is_already_ready() {
        let mut surface = Box::new(SurfaceRec::new(std::ptr::null_mut()));
        surface.mapped = true;
        surface.width = 640;
        surface.height = 480;
        surface.generation = 1;
        surface.dmabuf = Some(make_test_dmabuf(640, 480, -1));

        surface.staged_dmabuf = Some(StagedDmabufCommit {
            dmabuf: make_test_dmabuf(1280, 720, -1),
            buffer: std::ptr::null_mut(),
            release_callbacks: Vec::new(),
            syncobj_release: None,
            frame_callbacks: Vec::new(),
            presentation_feedback: Vec::new(),
            damage: StagedCommitDamage::default(),
            fence_event_source: std::ptr::null_mut(),
            staged_at_ns: 1_000,
        });
        surface.queued_staged_dmabuf = Some(StagedDmabufCommit {
            dmabuf: make_test_dmabuf(1920, 1080, -1),
            buffer: std::ptr::null_mut(),
            release_callbacks: Vec::new(),
            syncobj_release: None,
            frame_callbacks: Vec::new(),
            presentation_feedback: Vec::new(),
            damage: StagedCommitDamage::default(),
            fence_event_source: std::ptr::null_mut(),
            staged_at_ns: 2_000,
        });

        let rec: *mut SurfaceRec = surface.as_mut();
        assert!(unsafe { promote_staged_dmabuf(rec, 3_000) });
        assert_eq!(surface.width, 1920);
        assert_eq!(surface.height, 1080);
        assert_eq!(surface.generation, 3);
        assert!(surface.staged_dmabuf.is_none());
        assert!(surface.queued_staged_dmabuf.is_none());
    }

    #[test]
    fn retire_queued_preserves_front_slot_and_retire_all_merges_both_slots_damage() {
        use tessera_primitives::Rect;

        let mut surface = Box::new(SurfaceRec::new(std::ptr::null_mut()));
        let front_rect = Rect::new(0, 0, 50, 50);
        let queued_rect = Rect::new(60, 60, 40, 40);
        let replacement_rect = Rect::new(120, 120, 30, 30);

        let make_staged = |rect, staged_at_ns| StagedDmabufCommit {
            dmabuf: make_test_dmabuf(640, 480, -1),
            buffer: std::ptr::null_mut(),
            release_callbacks: Vec::new(),
            syncobj_release: None,
            frame_callbacks: Vec::new(),
            presentation_feedback: Vec::new(),
            damage: StagedCommitDamage {
                rects: vec![rect],
                full: false,
            },
            fence_event_source: std::ptr::null_mut(),
            staged_at_ns,
        };

        surface.staged_dmabuf = Some(make_staged(front_rect, 10_000));
        surface.queued_staged_dmabuf = Some(make_staged(queued_rect, 20_000));

        let rec: *mut SurfaceRec = surface.as_mut();
        // Retiring only the queued back slot keeps the front slot and its
        // original deadline timestamp completely untouched.
        let mut carried = unsafe { retire_queued_staged_dmabuf(rec) };
        assert_eq!(carried.rects, [queued_rect]);
        assert!(surface.queued_staged_dmabuf.is_none());
        assert_eq!(surface.staged_dmabuf.as_ref().unwrap().staged_at_ns, 10_000);

        // Install a newer back slot carrying forward superseded damage.
        accumulate_damage(
            &mut carried.rects,
            &mut carried.full,
            &[replacement_rect],
            false,
        );
        surface.queued_staged_dmabuf = Some(StagedDmabufCommit {
            damage: carried,
            ..make_staged(replacement_rect, 30_000)
        });

        // Full retirement merges damage from both front and back slots.
        let combined = unsafe { retire_staged_dmabuf(rec) };
        assert!(surface.staged_dmabuf.is_none());
        assert!(surface.queued_staged_dmabuf.is_none());
        assert!(!combined.full);
        for rect in [front_rect, queued_rect, replacement_rect] {
            assert!(combined.rects.contains(&rect));
        }
    }
}
