use super::*;

#[inline(always)]
fn copy_xrgb(dst: &mut [u8], src: &[u8]) {
    // Copy and normalize in one pass, without assuming aligned SHM.
    for (pixel, input) in dst
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(src.as_chunks::<4>().0)
    {
        *pixel = (u32::from_le_bytes(*input) | 0xff00_0000).to_le_bytes();
    }
}

// Keep the pixel operation identical across CPU targets. Allow LLVM to
// vectorize a whole packed image, including unaligned client buffers.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn copy_xrgb_avx2(dst: &mut [u8], src: &[u8]) {
    copy_xrgb(dst, src);
}

/// Copy one row range between a raw shm buffer and the tightly packed snapshot.
pub(super) fn copy_shm_rows(
    snapshot: &mut [u8],
    source: &[u8],
    tight: usize,
    stride: usize,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    xrgb: bool,
) {
    let row_bytes = width * 4;
    for row in 0..height {
        let src_start = (y + row) * stride + x * 4;
        let dst_start = (y + row) * tight + x * 4;
        let Some(src_end) = src_start.checked_add(row_bytes) else {
            return;
        };
        let Some(dst_end) = dst_start.checked_add(row_bytes) else {
            return;
        };
        if src_end > source.len() || dst_end > snapshot.len() {
            return;
        }
        let dst = &mut snapshot[dst_start..dst_end];
        let src = &source[src_start..src_end];
        if xrgb {
            copy_xrgb(dst, src);
        } else {
            for (d, s) in dst.iter_mut().zip(src) {
                *d = *s;
            }
        }
    }
}

impl SnapshotRepair<'_> {
    /// A single rectangle covering the entire buffer makes all other
    /// repairs redundant. Check surface damage after viewport mapping.
    pub(crate) fn coalesce_full(
        self,
        geometry: &tessera_primitives::SurfaceGeometry,
        w: i32,
        h: i32,
    ) -> Self {
        let Self::Rects { surface, buffer } = self else {
            return self;
        };
        let extent = tessera_primitives::Rect::new(0, 0, w, h);
        if buffer.iter().any(|r| r.intersect(extent) == Some(extent))
            || surface
                .iter()
                .any(|&r| geometry.surface_rect_to_buffer(r, w, h) == Some(extent))
        {
            Self::Full
        } else {
            self
        }
    }
}

/// Apply one commit's repair to the retained shm snapshot.
///
/// This is the single place that turns a [`SnapshotRepair`] and a
/// [`tessera_primitives::SurfaceGeometry`] into bytes. Surface-coordinate
/// damage is mapped through the viewport; raw buffer damage is copied directly,
/// which keeps `wp_viewport.set_source`-hidden pixels updateable without a
/// whole-buffer copy. Keeping it safe and data-oriented makes the
/// alternating-buffer and viewport-crop regressions testable without a live
/// wl_shm buffer.
pub(crate) fn copy_shm_snapshot(
    snapshot: &mut [u8],
    source: &[u8],
    width: i32,
    height: i32,
    stride: usize,
    geometry: &tessera_primitives::SurfaceGeometry,
    repair: SnapshotRepair<'_>,
    xrgb: bool,
) {
    if width <= 0 || height <= 0 {
        return;
    }
    let width = width as usize;
    let height = height as usize;
    let tight = width.saturating_mul(4);
    if stride < tight
        || snapshot.len() < tight.saturating_mul(height)
        || source.len() < stride.saturating_mul(height)
    {
        return;
    }
    match repair {
        SnapshotRepair::Full => {
            #[cfg(target_arch = "x86_64")]
            if xrgb && stride == tight && std::is_x86_feature_detected!("avx2") {
                let len = tight * height;
                // SAFETY: the runtime check above establishes AVX2 support.
                unsafe { copy_xrgb_avx2(&mut snapshot[..len], &source[..len]) };
                return;
            }
            copy_shm_rows(snapshot, source, tight, stride, 0, 0, width, height, xrgb);
        }
        SnapshotRepair::Rects { surface, buffer } => {
            let buffer_extent = tessera_primitives::Rect::new(0, 0, width as i32, height as i32);
            for rect in surface {
                let Some(rect) =
                    geometry.surface_rect_to_buffer(*rect, width as i32, height as i32)
                else {
                    continue;
                };
                copy_shm_rows(
                    snapshot,
                    source,
                    tight,
                    stride,
                    rect.origin.x as usize,
                    rect.origin.y as usize,
                    rect.size.w as usize,
                    rect.size.h as usize,
                    xrgb,
                );
            }
            for rect in buffer {
                let Some(rect) = rect.intersect(buffer_extent) else {
                    continue;
                };
                copy_shm_rows(
                    snapshot,
                    source,
                    tight,
                    stride,
                    rect.origin.x as usize,
                    rect.origin.y as usize,
                    rect.size.w as usize,
                    rect.size.h as usize,
                    xrgb,
                );
            }
        }
    }
}

pub(super) unsafe fn apply_committed_buffer(
    rec: *mut SurfaceRec,
    buffer: *mut ffi::wl_resource,
    buffer_set: bool,
    was_mapped: bool,
    surface_damage: &[tessera_primitives::Rect],
    buffer_damage: &[tessera_primitives::Rect],
    unknown_full: bool,
    damage_reported: bool,
    geometry_revision_changed: bool,
) -> StagedDmabufTarget {
    let mut staged = StagedDmabufTarget::None;
    unsafe {
        if buffer_set && buffer.is_null() {
            // ADR-0029 close transition: snapshot the last frame before the
            // shm pixels are cleared so the ghost can keep rendering it.
            if was_mapped && !(*rec).xdg_toplevel.is_null() && !(*rec).state.is_null() {
                (*(*rec).state).note_close_transition(rec);
            }
            retire_staged_dmabuf(rec);
            retire_surface_buffer(rec);
            (*rec).dmabuf = None;
            (*rec).mapped = false;
            // A surface that just unmapped has no frame left to present its
            // queued `wp_presentation_feedback`, so report them as discarded
            // rather than leaving them waiting on an object that is going away
            // (ADR-0122).
            extensions::discard_surface_feedback(rec);
            if was_mapped && !(*rec).xdg_surface.is_null() {
                reset_xdg_configure_state_after_unmap(&mut *rec);
            }
            (*rec).pixels.clear();
            (*rec).content_is_dmabuf = false;
            (*rec).shm_opaque = false;
            (*rec).generation = (*rec).generation.wrapping_add(1);
        } else if !buffer.is_null() {
            let is_dmabuf = ffi::wl_resource_instance_of(
                buffer,
                &ffi::wl_buffer_interface,
                &WL_BUFFER_IMPL as *const _ as *const c_void,
            ) != 0;

            if is_dmabuf {
                // Duplicate the dma-buf fd into compositor ownership before
                // releasing the client wl_buffer. Clients are then free to destroy
                // that protocol object without invalidating the surface contents.
                let db = ffi::wl_resource_get_user_data(buffer) as *const DmabufBuffer;
                if !db.is_null()
                    && (*db).have_plane
                    && let Some(owned) = (*db).duplicate()
                {
                    let owned = owned;
                    if (*rec).committed_acquire_fence >= 0 {
                        let prev = owned
                            .acquire_fence
                            .replace(std::mem::replace(&mut (*rec).committed_acquire_fence, -1));
                        if prev >= 0 {
                            libc_close(prev);
                        }
                    }
                    *owned.pending_syncobj_acquire.borrow_mut() =
                        (*rec).committed_syncobj_acquire.take();
                    // Implicit-sync clients (older OpenGL/EGL/XWayland without
                    // `wp_linux_drm_syncobj_v1`): snapshot their kernel dma-buf
                    // writer fence via `DMA_BUF_IOCTL_EXPORT_SYNC_FILE` (Linux >= 6.0).
                    // Only attach it if still unsignaled so already-finished frames
                    // incur zero extra fd overhead.
                    // An independently supervised panel may still be rendering its
                    // first buffer while application windows are already updating.
                    let can_stage =
                        !(*rec).shell_panel.is_null() || ((*rec).mapped && (*rec).dmabuf.is_some());
                    if can_stage
                        && owned.acquire_fence.get() < 0
                        && owned.pending_syncobj_acquire.borrow().is_none()
                        && let Some(sync_file) = extensions::export_dmabuf_read_sync_file(owned.fd)
                        && !extensions::sync_file_is_signaled(std::os::fd::AsRawFd::as_raw_fd(
                            &sync_file,
                        ))
                    {
                        owned
                            .acquire_fence
                            .set(std::os::fd::IntoRawFd::into_raw_fd(sync_file));
                    }
                    let release_callbacks = std::mem::take(&mut (*rec).pending_release_callbacks);
                    let syncobj_release = (*rec).committed_syncobj_release.take();
                    let hold = can_stage && !owned.is_acquire_ready();
                    let is_panel = !(*rec).shell_panel.is_null();
                    if is_panel {
                        log::trace!(target: "tessera::shell_frame",
                            "kind=state stage=panel_buffer mono_ns={} generation={} width={} height={} first={} held={hold}",
                            crate::monotonic_ns(), (*rec).generation, owned.width, owned.height, !(*rec).mapped);
                    }
                    if hold {
                        if !is_panel && (*rec).staged_dmabuf.is_some() {
                            // If the front staged commit's fence already signaled
                            // earlier in this dispatch batch, promote it now so
                            // the new commit takes the front slot immediately.
                            let _ = promote_staged_dmabuf(rec, crate::monotonic_ns());
                        }
                        if !is_panel && (*rec).staged_dmabuf.is_some() {
                            // Keep the front advancing commit intact on its GPU fence
                            // (never reset its deadline or evict it mid-render); only
                            // supersede the back latest-wins slot.
                            let damage = retire_queued_staged_dmabuf(rec);
                            let now_ns = crate::monotonic_ns();
                            (*rec).queued_staged_dmabuf = Some(StagedDmabufCommit {
                                dmabuf: owned,
                                buffer,
                                release_callbacks,
                                syncobj_release,
                                frame_callbacks: std::mem::take(
                                    &mut (*rec).pending_frame_callbacks,
                                ),
                                presentation_feedback: std::mem::take(
                                    &mut (*rec).pending_presentation_feedback,
                                ),
                                damage,
                                fence_event_source: std::ptr::null_mut(),
                                staged_at_ns: now_ns,
                            });
                            if log::log_enabled!(target: crate::app_frame::TARGET, log::Level::Trace)
                            {
                                crate::app_frame::staged(rec, now_ns, "queued");
                            }
                            staged = StagedDmabufTarget::Queued;
                        } else {
                            let damage = retire_staged_dmabuf(rec);
                            let now_ns = crate::monotonic_ns();
                            (*rec).staged_dmabuf = Some(StagedDmabufCommit {
                                dmabuf: owned,
                                buffer,
                                release_callbacks,
                                syncobj_release,
                                frame_callbacks: std::mem::take(
                                    &mut (*rec).pending_frame_callbacks,
                                ),
                                presentation_feedback: std::mem::take(
                                    &mut (*rec).pending_presentation_feedback,
                                ),
                                damage,
                                fence_event_source: std::ptr::null_mut(),
                                staged_at_ns: now_ns,
                            });
                            arm_staged_dmabuf_fence_watch(rec);
                            if log::log_enabled!(target: crate::app_frame::TARGET, log::Level::Trace)
                            {
                                crate::app_frame::staged(rec, now_ns, "front");
                            }
                            staged = StagedDmabufTarget::Front;
                        }
                    } else {
                        let damage = retire_staged_dmabuf(rec);
                        retire_surface_buffer(rec);
                        accumulate_committed_damage(&mut *rec, &damage.rects, damage.full);
                        (*rec).width = owned.width;
                        (*rec).height = owned.height;
                        (*rec).dmabuf = Some(owned);
                        // Invalidate the shm snapshot: if a later commit returns
                        // to shm, its incremental-copy size check must fail so
                        // the new frame is copied in full rather than blended
                        // into these stale pixels.
                        (*rec).pixels.clear();
                        (*rec).content_is_dmabuf = true;
                        (*rec).generation = (*rec).generation.wrapping_add(1);
                        (*rec).mapped = true;
                        (*rec).current_buffer = buffer;
                        (*rec).current_release_callbacks = release_callbacks;
                        (*rec).current_syncobj_release = syncobj_release;
                        (*rec).current_buffer_presented_outputs.clear();
                        (*rec).current_buffer_presented_all = false;
                    }
                }
                (*rec).pending_buffer = std::ptr::null_mut();
            } else if let Some(spb) = extensions::single_pixel_buffer_get(buffer) {
                let (bgra, opaque) = spb.to_bgra8();
                let damage = retire_staged_dmabuf(rec);
                retire_surface_buffer(rec);
                accumulate_committed_damage(&mut *rec, &damage.rects, damage.full);
                (*rec).dmabuf = None;
                (*rec).content_is_dmabuf = false;
                (*rec).shm_opaque = opaque;
                (*rec).width = 1;
                (*rec).height = 1;
                (*rec).pixels = bgra.to_vec().into();
                (*rec).generation = (*rec).generation.wrapping_add(1);
                (*rec).mapped = true;
                ffi::wl_resource_post_event(buffer, ffi::WL_BUFFER_RELEASE);
                for cb in std::mem::take(&mut (*rec).pending_release_callbacks) {
                    if !cb.is_null() {
                        ffi::wl_resource_post_event(cb, ffi::WL_CALLBACK_DONE, 0u32);
                        ffi::wl_resource_destroy(cb);
                    }
                }
                (*rec).pending_buffer = std::ptr::null_mut();
            } else {
                // shm: copy the contents out into our own tightly packed BGRA store
                // and release the buffer immediately so the client can reuse it.
                //
                // The copy is damage-driven: for a same-size frame with usable
                // damage the protocol guarantees the new buffer differs from the
                // previous frame only inside the damaged region, so copying the
                // damaged rows onto the retained snapshot yields the new frame
                // without a full-buffer copy when the snapshot is writable.
                // A pending GPU read may require private replacement storage.
                // A new buffer with no damage request carries no information and
                // forces a full copy; a commit that reported damage outside the
                // visible surface copies nothing. Surface-local damage maps to
                // raw buffer pixels through the full transform/scale/viewport
                // inverse, so a rotated buffer or a source crop no longer forces
                // a whole-buffer copy either.
                let shm = ffi::wl_shm_buffer_get(buffer);
                if !shm.is_null() {
                    let w = ffi::wl_shm_buffer_get_width(shm);
                    let h = ffi::wl_shm_buffer_get_height(shm);
                    let stride_i32 = ffi::wl_shm_buffer_get_stride(shm);
                    let format = ffi::wl_shm_buffer_get_format(shm);
                    let src = ffi::wl_shm_buffer_get_data(shm) as *const u8;
                    if !src.is_null() && w > 0 && h > 0 && stride_i32 > 0 {
                        let stride = stride_i32 as usize;
                        let tight = (w as usize) * 4;
                        let needed = tight * h as usize;
                        // This copy runs for *this commit's* buffer. Only this
                        // commit's damage may be taken from it: the
                        // accumulated `committed_damage` also names rects
                        // written by earlier commits in the same render
                        // interval, and those live in a *different* buffer
                        // whose pixels at those rects are older. Re-applying
                        // them here rolls the snapshot back to that buffer's
                        // previous contents — the visible "typing/cursor
                        // returns to an earlier frame, then continues"
                        // loop. `surface_damage` is already mapped to
                        // surface-local logical coordinates; `buffer_damage`
                        // stays in raw buffer coordinates so a source crop
                        // cannot hide a declared change.
                        //
                        // Damage rects are surface-local logical coordinates.
                        // The geometry conversion is the exact inverse of the
                        // renderer's sampling pipeline: viewport origin/extent,
                        // buffer scale, and the 8-way buffer transform. A bare
                        // scale factor silently copied the wrong buffer rows
                        // whenever a viewport source crop was active.
                        let geometry = tessera_primitives::SurfaceGeometry {
                            transform: (*rec).buffer_transform,
                            buffer_scale: (*rec).buffer_scale,
                            viewport_src: (*rec).viewport_src,
                            viewport_dst: (*rec).viewport_dst,
                            ..Default::default()
                        };
                        let repair =
                            commit_snapshot_damage(surface_damage, buffer_damage, unknown_full);
                        let incremental = (*rec).width == w
                            && (*rec).height == h
                            && (*rec).pixels.len() == needed
                            && matches!(repair, SnapshotRepair::Rects { .. });
                        let repair = if incremental {
                            repair
                        } else {
                            SnapshotRepair::Full
                        };
                        let snapshot_start = std::time::Instant::now();
                        let copy = repair.coalesce_full(&geometry, w, h);
                        let full = matches!(copy, SnapshotRepair::Full);
                        let allocator = (*rec)
                            .state
                            .as_ref()
                            .and_then(|s| s.snapshot_allocator.as_ref());
                        (*rec).pixels.repair(needed, full, allocator, |dst| {
                            ffi::wl_shm_buffer_begin_access(shm);
                            if let Some(source_len) = stride.checked_mul(h as usize) {
                                let source = std::slice::from_raw_parts(src, source_len);
                                copy_shm_snapshot(
                                    dst,
                                    source,
                                    w,
                                    h,
                                    stride,
                                    &geometry,
                                    copy,
                                    tessera_primitives::dmabuf::is_wl_shm_format_xrgb(format),
                                );
                            }
                            ffi::wl_shm_buffer_end_access(shm);
                        });
                        let snapshot_elapsed = snapshot_start.elapsed();
                        if snapshot_elapsed >= std::time::Duration::from_millis(16) {
                            use std::sync::atomic::{AtomicU64, Ordering};
                            static LAST_WARN_MS: AtomicU64 = AtomicU64::new(0);
                            static SUPPRESSED: AtomicU64 = AtomicU64::new(0);
                            let now_ms = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map_or(0, |d| d.as_millis() as u64);
                            let prev_ms = LAST_WARN_MS.load(Ordering::Relaxed);
                            if now_ms.saturating_sub(prev_ms) >= 5_000
                                && LAST_WARN_MS
                                    .compare_exchange(
                                        prev_ms,
                                        now_ms,
                                        Ordering::Relaxed,
                                        Ordering::Relaxed,
                                    )
                                    .is_ok()
                            {
                                let suppressed = SUPPRESSED.swap(0, Ordering::Relaxed);
                                log::warn!(
                                    "wayland: slow SHM snapshot repair took {:?} for {}x{} (full={full}, surface={:#x}, suppressed={suppressed})",
                                    snapshot_elapsed,
                                    w,
                                    h,
                                    (*rec).resource as usize,
                                );
                            } else {
                                SUPPRESSED.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                        let damage = retire_staged_dmabuf(rec);
                        retire_surface_buffer(rec);
                        accumulate_committed_damage(&mut *rec, &damage.rects, damage.full);
                        (*rec).dmabuf = None;
                        (*rec).content_is_dmabuf = false;
                        (*rec).shm_opaque =
                            tessera_primitives::dmabuf::is_wl_shm_format_xrgb(format);
                        (*rec).width = w;
                        (*rec).height = h;
                        (*rec).generation = (*rec).generation.wrapping_add(1);
                        (*rec).mapped = true;

                        if log::log_enabled!(target: "tessera.damage.shm", log::Level::Trace) {
                            let (surface_rects, buffer_rects) = match repair {
                                SnapshotRepair::Rects { surface, buffer } => (surface, buffer),
                                SnapshotRepair::Full => (&[][..], &[][..]),
                            };
                            let mapped: Vec<tessera_primitives::Rect> = surface_rects
                                .iter()
                                .filter_map(|damage| geometry.surface_rect_to_buffer(*damage, w, h))
                                .collect();
                            let (surface_width, surface_height) = geometry.surface_extent(w, h);
                            let reason = if unknown_full {
                                "unknown_full"
                            } else if !incremental {
                                "snapshot_mismatch"
                            } else if surface_rects.is_empty() && buffer_rects.is_empty() {
                                "reported_empty"
                            } else {
                                "incremental"
                            };
                            log::trace!(
                                target: "tessera.damage.shm",
                                "shm snapshot repair metric=shm.snapshot count=1 surface={} window={:?} generation={} width={} height={} transform={:?} buffer_scale={} viewport_src={:?} viewport_dst={:?} surface_extent={:?} damage_reported={} unknown_full={} geometry_revision={} reason={} surface_commit_rects={:?} buffer_commit_rects={:?} mapped={:?} elapsed_us={}",
                                (*rec).resource as usize,
                                (*rec).window.id,
                                (*rec).generation,
                                w,
                                h,
                                (*rec).buffer_transform,
                                (*rec).buffer_scale,
                                (*rec).viewport_src,
                                (*rec).viewport_dst,
                                (surface_width, surface_height),
                                damage_reported,
                                unknown_full,
                                geometry_revision_changed,
                                reason,
                                surface_rects,
                                buffer_rects,
                                mapped,
                                snapshot_elapsed.as_micros(),
                            );
                        }
                    }
                }
                ffi::wl_resource_post_event(buffer, ffi::WL_BUFFER_RELEASE);
                for cb in std::mem::take(&mut (*rec).pending_release_callbacks) {
                    if !cb.is_null() {
                        ffi::wl_resource_post_event(cb, ffi::WL_CALLBACK_DONE, 0u32);
                        ffi::wl_resource_destroy(cb);
                    }
                }
                (*rec).pending_buffer = std::ptr::null_mut();
            }
        }
    }
    staged
}

pub(super) unsafe fn handle_toplevel_mapping(rec: *mut SurfaceRec, was_mapped: bool) {
    unsafe {
        if (*rec).mapped && !was_mapped && !(*rec).xdg_toplevel.is_null() {
            let app_id = (*rec).window.app_id.clone();
            let title = (*rec).window.title.clone();
            let rule = if !(*rec).state.is_null() {
                let st = &mut *(*rec).state;
                st.window_rules
                    .iter()
                    .find(|r| r.matches(app_id.as_deref(), title.as_deref()))
                    .cloned()
            } else {
                None
            };

            let rule_pos = rule.as_ref().and_then(|r| r.position);
            let rule_size = rule.as_ref().and_then(|r| r.size);
            let rule_remember = rule.as_ref().and_then(|r| r.remember);
            let is_transient = (*rec).window.parent.is_some();

            let allow_remember = !is_transient
                && rule_remember.unwrap_or(true)
                && if !(*rec).state.is_null() {
                    (*(*rec).state).remember_window_positions
                } else {
                    true
                };

            let remembered_store_entry = if allow_remember && !(*rec).state.is_null() {
                app_id
                    .as_deref()
                    .and_then(|id| (*(*rec).state).window_state_store.get(id).cloned())
            } else {
                None
            };
            let last_app_rect = if allow_remember {
                app_id.as_deref().and_then(|id| {
                    if !(*rec).state.is_null() {
                        (*(*rec).state).last_app_geometries.get(id).copied()
                    } else {
                        None
                    }
                })
            } else {
                None
            };
            let parent_rect = transient_parent_rect(rec);
            // The live, mapped transient parent, if any. Computed here, before
            // `st` is borrowed below, because the guard re-dereferences state.
            let transient_parent_id = live_transient_parent(rec).map(|parent| (*parent).window.id);

            // Resolve the placement origin (ADR-0131): rule position or
            // remembered position, then the session's last geometry for this
            // app, then the fallback diagonal cascade. Whatever origin this
            // chain produces is the *base*; if it exactly collides with a
            // live window's origin, nudge diagonally to a free origin. The
            // nudge is session-scoped and never persisted (see
            // `placement_nudge`).
            let output = if !(*rec).state.is_null() {
                (*(*rec).state).output_geometry.logical_rect()
            } else {
                tessera_primitives::Rect::new(0, 0, 1920, 1080)
            };
            let target_pos =
                rule_pos.or_else(|| remembered_store_entry.as_ref().and_then(|s| s.position));
            let base_pos = if let Some(pos) = target_pos {
                let max_x = output
                    .origin
                    .x
                    .saturating_add(output.size.w)
                    .saturating_sub(100)
                    .max(output.origin.x);
                let max_y = output
                    .origin
                    .y
                    .saturating_add(output.size.h)
                    .saturating_sub(100)
                    .max(output.origin.y);
                tessera_primitives::Point {
                    x: pos.x.clamp(output.origin.x, max_x),
                    y: pos.y.clamp(output.origin.y, max_y),
                }
            } else if let Some(rect) = last_app_rect {
                rect.origin
            } else if parent_rect.is_none() {
                let count = if (*rec).state.is_null() {
                    0
                } else {
                    (*(*rec).state)
                        .live_surfaces()
                        .filter(|p| !(**p).xdg_toplevel.is_null() && (**p).mapped)
                        .count()
                };
                let idx = count.min(8) as i32;
                tessera_primitives::Point {
                    x: 60 + idx * 32,
                    y: 60 + idx * 32,
                }
            } else {
                // Transients keep their eventual centered position; the
                // parent-centering pass below owns them.
                (*rec).position
            };
            let target_size =
                rule_size.or_else(|| remembered_store_entry.as_ref().and_then(|s| s.size));
            let mapped_size = (*rec)
                .window_geometry
                .map(|geometry| geometry.size)
                .unwrap_or_else(|| surface_logical_size(&*rec));
            let pre_map_layout_state =
                (*rec).window.state.maximized || (*rec).window.state.fullscreen;
            if pre_map_layout_state {
                // The client requested maximized/fullscreen before its first
                // buffer mapped. Keep the live work-area/output geometry intact
                // and seed `saved_floating_rect` with the remembered/rule
                // floating rect so unmaximizing restores the floating size.
                if (*rec).saved_floating_rect.is_none()
                    && let Some(size) = target_size.and_then(valid_policy_size)
                {
                    (*rec).saved_floating_rect = Some(tessera_primitives::Rect {
                        origin: base_pos,
                        size,
                    });
                }
                if !(*rec).state.is_null() {
                    let layout_rect = if (*rec).window.state.fullscreen {
                        (*(*rec).state).output_rect_for_window((*rec).window.id)
                    } else {
                        (*(*rec).state).work_area_for_window((*rec).window.id)
                    };
                    (*rec).position = layout_rect.origin;
                    (*rec).window.position = layout_rect.origin;
                    (*rec).window.size = layout_rect.size;
                    (*rec).layout_target = Some(layout_rect);
                }
            } else {
                (*rec).position = base_pos;
                (*rec).window.position = base_pos;
                if parent_rect.is_none() {
                    let occupied = if (*rec).state.is_null() {
                        Vec::new()
                    } else {
                        (*(*rec).state)
                            .live_surfaces()
                            .filter(|p| {
                                *p != rec
                                    && !(**p).xdg_toplevel.is_null()
                                    && (**p).mapped
                                    && (**p).window.parent.is_none()
                            })
                            .map(|p| (*p).position)
                            .collect::<Vec<_>>()
                    };
                    if let Some(nudged) = nudged_origin_if_colliding(base_pos, &occupied, output) {
                        (*rec).placement_nudge = Some(PlacementNudge {
                            base: base_pos,
                            nudged,
                        });
                        (*rec).position = nudged;
                        (*rec).window.position = nudged;
                    }
                }

                if let Some(size) = target_size.and_then(valid_policy_size) {
                    (*rec).window.size = size;
                    // Normally this was already advertised in the initial
                    // configure. Only correct a client that mapped a different
                    // size; do not send the redundant post-map configure that
                    // made windows visibly "open, then shrink".
                    if mapped_size != size {
                        reconfigure_with_size(rec, size.w, size.h);
                    }
                } else {
                    (*rec).window.size = mapped_size;
                }
            }

            if rule_pos.is_none()
                && let Some(parent) = parent_rect
            {
                let output = if !(*rec).state.is_null() {
                    (*(*rec).state).output_geometry.logical_rect()
                } else {
                    tessera_primitives::Rect::new(0, 0, 1920, 1080)
                };
                let centered = centered_transient_position(parent, (*rec).window.size, output);
                (*rec).position = centered;
                (*rec).window.position = centered;
            }

            log::info!(
                "[server] surface mapped at {:?}: {}x{}",
                (*rec).position,
                (*rec).width,
                (*rec).height
            );

            // ADR-0029 open transition: fade-and-scale in from a slightly
            // inset rect. Recorded after placement settles so the flight
            // starts at the final mapped rect.
            if !(*rec).state.is_null() {
                (*(*rec).state).note_open_transition(rec);
            }

            if !(*rec).state.is_null() {
                let id = (*rec).window.id;
                let st = &mut *(*rec).state;
                let domain_placed = st.place_domain_mirror(id);
                if !domain_placed && let Some(wid) = st.workspaces.current_workspace(st.output) {
                    st.workspaces.place_toplevel(wid, id);
                }
                // A dialog must never open on a different workspace than its
                // parent: previously a moved or re-targeted parent's dialogs
                // opened on the user's current workspace.
                if let Some(parent_ws) =
                    transient_parent_id.and_then(|parent| st.workspaces.workspace_of(parent))
                {
                    st.workspaces.move_toplevel(id, parent_ws);
                }
                // An explicit launch placement (ADR-0118) beats the
                // rule/store workspace override below.
                // Transients follow their parent instead, so only root
                // toplevels consume a pending entry.
                let launch_placement_applied = if domain_placed {
                    true
                } else if is_transient {
                    false
                } else {
                    let pid = {
                        let mut pid = 0;
                        let mut uid = 0;
                        let mut gid = 0;
                        ffi::wl_client_get_credentials(
                            ffi::wl_resource_get_client((*rec).resource),
                            &mut pid,
                            &mut uid,
                            &mut gid,
                        );
                        // pid 0 means the credentials lookup failed.
                        u32::try_from(pid).ok().filter(|pid| *pid != 0)
                    };
                    match server::take_pending_launch_placement(
                        &mut st.pending_launch_placements,
                        app_id.as_deref(),
                        pid,
                        std::time::Instant::now(),
                    ) {
                        Some(tessera_desktop::workspace::LaunchPlacement::Workspace { id: target })
                            // The target may be gone by map time; fall through
                            // to the rule/store override then.
                            if st.workspaces.workspace(target).is_some() =>
                        {
                            st.workspaces.move_toplevel(id, target);
                            true
                        }
                        Some(tessera_desktop::workspace::LaunchPlacement::FreshWorkspace {
                            label,
                        }) => st
                            .workspaces
                            // `None` (unknown output) likewise falls through.
                            .place_toplevel_on_fresh_workspace(st.output, id, label)
                            .is_some(),
                        _ => false,
                    }
                };
                if !launch_placement_applied {
                    let target_workspace = rule.as_ref().and_then(|r| r.workspace).or_else(|| {
                        if allow_remember {
                            remembered_store_entry.as_ref().and_then(|s| s.workspace)
                        } else {
                            None
                        }
                    });
                    if let Some(ws_idx1) = target_workspace {
                        let idx = (ws_idx1 as usize).saturating_sub(1);
                        if let Some(o) = st.workspaces.output(st.output)
                            && let Some(&target) = o.workspaces.get(idx)
                        {
                            st.workspaces.move_toplevel(id, target);
                        }
                    }
                }

                let rule_role = rule.as_ref().and_then(|r| r.role).or_else(|| {
                    if allow_remember {
                        remembered_store_entry.as_ref().and_then(|s| s.layout_role)
                    } else {
                        None
                    }
                });

                let workspace_tiled = st
                    .workspaces
                    .workspace_of(id)
                    .and_then(|wid| st.workspaces.workspace(wid))
                    .map(|ws| ws.tiled)
                    .unwrap_or(false);
                (*rec).window.layout_role =
                    resolve_layout_role(workspace_tiled, (*rec).window.parent.is_some(), rule_role);

                let is_user_launch = launch_placement_applied && !domain_placed;
                let client = ffi::wl_resource_get_client((*rec).resource);
                let is_focused_client = !st.keyboard_focus.is_null()
                    && ffi::wl_resource_get_client(st.keyboard_focus) == client;
                // Re-resolve the live parent here: `transient_parent_id` was
                // captured before the `st` borrow and can go stale within
                // this dispatch batch.
                let is_dialog = toplevel_has_live_parent(rec);
                let is_first_app_window = is_first_toplevel_of_app(rec);
                let target_ws = st.workspaces.workspace_of(id);
                let is_empty_workspace = target_ws.is_some_and(|ws| {
                    !st.surfaces.iter().any(|&p| {
                        !p.is_null()
                            && (*p).mapped
                            && !(*p).xdg_toplevel.is_null()
                            && (*p).window.id != id
                            && st.workspaces.workspace_of((*p).window.id) == Some(ws)
                    })
                });
                let has_pending_activation = st
                    .pending_activation
                    .is_some_and(|(_, pending)| pending == (*rec).resource);

                let visible = st.workspaces.visible_toplevels().contains(&id);
                let human_controls = st.authority.seat_controls_window(HUMAN_SEAT, id);

                let should_focus = should_focus_mapped_toplevel(MappedToplevelFocusInputs {
                    visible,
                    human_controls,
                    minimized: (*rec).window.minimized,
                    is_user_launch,
                    is_focused_client,
                    is_dialog,
                    is_first_app_window,
                    is_empty_workspace,
                    has_pending_activation,
                });

                if should_focus && st.pending_activation.is_none() {
                    st.pending_activation = Some((HUMAN_SEAT, (*rec).resource));
                }
                // FSP rejection keeps the window out of `pending_activation`
                // (no focus steal) but leaves its stacking alone: the map path
                // above already appended it on top of its workspace, and a
                // deliberate demotion-to-bottom proved too aggressive — it
                // buried dialogs and freshly launched apps behind every
                // existing window (see ADR-0133).
            }
            // Live-update the foreign-toplevel list so taskbars see the new window.
            if !(*rec).state.is_null() {
                extensions::foreign_toplevel_added(rec, (*rec).state);
            }
        } else if (*rec).mapped && !(*rec).xdg_toplevel.is_null() {
            apply_committed_window_size(rec);
        }
    }
}

pub(super) unsafe fn update_surface_enter_leave_events(rec: *mut SurfaceRec, was_mapped: bool) {
    unsafe {
        if (*rec).mapped && !was_mapped && !(*rec).state.is_null() {
            let root = surface_root_toplevel(rec);
            if !root.is_null() {
                let state = &*(*rec).state;
                for interaction_domain in
                    output_interaction_domains_for_window(state, (*root).window.id)
                {
                    post_surface_output_event(
                        state,
                        (*rec).resource,
                        interaction_domain,
                        ffi::WL_SURFACE_ENTER,
                    );
                }
            }
        } else if !(*rec).mapped && was_mapped && !(*rec).state.is_null() {
            let root = surface_root_toplevel(rec);
            if !root.is_null() {
                let state = &*(*rec).state;
                for interaction_domain in
                    output_interaction_domains_for_window(state, (*root).window.id)
                {
                    post_surface_output_event(
                        state,
                        (*rec).resource,
                        interaction_domain,
                        ffi::WL_SURFACE_LEAVE,
                    );
                }
            }
        }
    }
}
