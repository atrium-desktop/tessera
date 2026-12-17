mod commit;
mod cursor;
mod overlay;
#[cfg(test)]
mod tests;

#[cfg(test)]
pub(super) use commit::hdr_output_metadata_bytes_for;
pub(super) use commit::sdr_white_nits_for_output;

use super::*;
use crate::sync::{CompletionFence, merge_completions, merge_sync_fences};

/// Whether a KMS atomic commit returned an `OUT_FENCE_PTR` descriptor for every
/// CRTC included in `targets` (ADR-0264).
///
/// Subset commits (`present_scanout`, single-group `present_render_targets`,
/// `present_to`) only attach `OUT_FENCE_PTR` to `targets`, so completeness is
/// checked against `targets.len()`, never against the display set's total
/// output count.
pub(super) fn out_fences_complete(
    use_out_fences: bool,
    collected_fences: usize,
    target_count: usize,
) -> bool {
    use_out_fences && target_count > 0 && collected_fences == target_count
}

/// Whether `commit_scanout` may attach the requested per-output overlay/underlay
/// planes (`overlay_targets`) given the commit's `source` and `targets` slice
/// (ADR-0268, ADR-0291).
///
/// Rules:
/// - Any overlay/underlay requires `PrimaryPlaneSource::Composited` (ADR-0237).
/// - Every overlay target output must be part of `targets`.
/// - At most one overlay/underlay plane may be attached per output in one commit.
pub(super) fn overlays_commit_allowed(
    source: PrimaryPlaneSource,
    overlay_targets: &[usize],
    targets: &[usize],
) -> bool {
    if overlay_targets.is_empty() {
        return true;
    }
    if !overlay_source_supported(source) {
        return false;
    }
    for (pos, &index) in overlay_targets.iter().enumerate() {
        if !targets.contains(&index) || overlay_targets[..pos].contains(&index) {
            return false;
        }
    }
    true
}

pub(super) fn scanout_formats_support(
    formats: &HashMap<u32, Vec<u64>>,
    fourcc: u32,
    modifier: u64,
) -> bool {
    formats
        .get(&fourcc)
        .is_some_and(|modifiers| modifiers.contains(&modifier))
}

fn close_raw_fences(fences: &mut [i32]) {
    for fence in fences {
        if *fence >= 0 {
            unsafe { libc::close(*fence) };
            *fence = -1;
        }
    }
}

/// Whether a scanout carrying a producer acquire fence may be committed to
/// the selected primary planes without violating explicit-sync semantics.
///
/// An absent fence uses the dma-buf's implicit synchronization. A present
/// sync_file, however, must be passed to every primary plane through
/// \`IN_FENCE_FD\`; silently dropping it can expose a buffer while Firefox is
/// still rendering into it and produce a partially updated/"split" frame.
fn scanout_acquire_fence_supported(has_acquire_fence: bool, all_planes_support: bool) -> bool {
    !has_acquire_fence || all_planes_support
}

fn dmabuf_identity(fd: BorrowedFd<'_>) -> std::io::Result<DmabufIdentity> {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: `fd` is live for the call and fstat initializes the complete
    // `libc::stat` object on success.
    if unsafe { libc::fstat(fd.as_raw_fd(), stat.as_mut_ptr()) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let stat = unsafe { stat.assume_init() };
    Ok(DmabufIdentity {
        device: stat.st_dev,
        inode: stat.st_ino,
    })
}

fn composite_fb_reapable(reusable: bool, users: u32) -> bool {
    !reusable && users == 0
}

fn composite_fb_slot_conflicts(existing: CompositeFbKey, candidate: CompositeFbKey) -> bool {
    // Allow an opaque (`XRGB`) and alpha (`ARGB`) framebuffer handle for the
    // exact same dma-buf backing to coexist in the cache so toggling Primary
    // for underlay hole-punching (ADR-0277) requires zero reallocation or
    // cache churn.
    existing.epoch == candidate.epoch
        && existing.slot == candidate.slot
        && (existing.identity != candidate.identity
            || existing.width != candidate.width
            || existing.height != candidate.height
            || existing.stride != candidate.stride
            || existing.modifier != candidate.modifier)
}

/// Whether any target CRTC in this commit still requires `ALLOW_MODESET`.
pub(super) fn targets_need_modeset(slots: &[PlaneSlot], targets: &[usize]) -> bool {
    targets
        .iter()
        .any(|&index| slots.get(index).is_some_and(|slot| !slot.modeset_done))
}

/// Primary-plane source/destination mapping for an atomic commit.
///
/// Keeping target-local scanout separate from `output.x` / `output.y` lets
/// `present_render_targets` scan mode-sized surfaces 1:1 without clobbering
/// the output's desktop origin that `add_cursor_plane_to_commit` needs to
/// place the hardware cursor on secondary extended outputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PrimaryScanoutGeometry {
    UnionLayout,
    ModeSizedTarget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PrimaryPlaneGeometry {
    pub(super) src: (u32, u32, u32, u32),
    pub(super) dst: (i32, i32, u32, u32),
}

pub(super) fn primary_plane_geometry(
    mode: (u32, u32),
    output_origin: (u32, u32),
    source_size: (u32, u32),
    destination: (i32, i32, u32, u32),
    geometry: PrimaryScanoutGeometry,
) -> PrimaryPlaneGeometry {
    match geometry {
        PrimaryScanoutGeometry::UnionLayout => PrimaryPlaneGeometry {
            src: (
                output_origin.0,
                output_origin.1,
                source_size.0,
                source_size.1,
            ),
            dst: destination,
        },
        PrimaryScanoutGeometry::ModeSizedTarget => PrimaryPlaneGeometry {
            src: (0, 0, mode.0, mode.1),
            dst: (0, 0, mode.0, mode.1),
        },
    }
}

/// Cache epoch for a compositor-owned mirror target. The high bit separates
/// target rings from the union surface's epoch, and the connector hash keeps
/// two mirror targets with overlapping slot 0 from invalidating each other.
fn target_composite_epoch(connector: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in connector.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    0x8000_0000_0000_0000 | (hash & 0x7fff_ffff_ffff_ffff)
}

/// The retained dma-buf descriptor of the currently scanned-out composited
/// frame (see [`DrmBackend::presented_dmabuf`]).
pub(super) struct PresentedComposite {
    fd: OwnedFd,
    width: u32,
    height: u32,
    stride: u32,
    modifier: u64,
    fourcc: u32,
    color_pipeline: tessera_desktop::output::ColorPipeline,
    acquire_fence: Option<OwnedFd>,
    lease: std::rc::Rc<optics_gfx::DmabufLease>,
}

impl DrmBackend {
    /// Duplicate the dma-buf descriptor of the composited frame most recently
    /// presented to scanout, for the zero-copy stream fan-out (IPC protocol
    /// 25). `None` when no composited frame is on screen (startup, direct
    /// client scanout) or the descriptor cannot be duplicated.
    pub fn presented_dmabuf(&self) -> Option<crate::host::PresentedDmabuf> {
        let presented = self.presented_composite.as_ref()?;
        let fd = presented.fd.try_clone().ok()?;
        Some(crate::host::PresentedDmabuf {
            fd,
            width: presented.width,
            height: presented.height,
            stride: presented.stride,
            modifier: presented.modifier,
            fourcc: presented.fourcc,
            color_pipeline: presented.color_pipeline,
            acquire_fence: presented
                .acquire_fence
                .as_ref()
                .and_then(|fence| fence.try_clone().ok()),
            lease: std::rc::Rc::clone(&presented.lease),
        })
    }

    /// Start a new gfx surface/storage epoch. Existing cache entries stay
    /// alive while `current` or `retiring` references them, then are reaped.
    pub(super) fn invalidate_composite_fb_cache(&mut self) {
        self.composite_fb_epoch = self.composite_fb_epoch.wrapping_add(1);
        for entry in self.composite_fb_cache.values_mut() {
            entry.reusable = false;
        }
        self.reap_composite_fb_cache();
    }

    /// Forget cache records after libseat revoked and closed the old DRM fd.
    /// The kernel already destroyed those framebuffer/GEM handles, so issuing
    /// cleanup ioctls against the replacement fd would be both wrong and
    /// potentially destructive if handle numbers were reused.
    pub(super) fn forget_composite_fb_cache(&mut self) {
        self.composite_fb_cache.clear();
        self.composite_fb_reap.clear();
        self.client_fb_cache.clear();
        self.client_fb_reap.clear();
        self.composite_fb_epoch = self.composite_fb_epoch.wrapping_add(1);
    }

    /// Destroy all cache-owned resources while the originating DRM fd is live.
    pub(super) fn destroy_composite_fb_cache(&mut self) {
        self.composite_fb_reap.clear();
        self.composite_fb_reap
            .extend(self.composite_fb_cache.keys().copied());
        let keys = std::mem::take(&mut self.composite_fb_reap);
        for key in &keys {
            if let Some(entry) = self.composite_fb_cache.remove(key) {
                debug_assert_eq!(entry.users, 0, "destroying a referenced cache entry");
                let card = self.card();
                if let Err(error) = card.destroy_framebuffer(entry.framebuffer) {
                    log::warn!("DRM: failed to destroy cached framebuffer: {error}");
                }
                if let Err(error) = card.close_buffer(entry.gem) {
                    log::warn!("DRM: failed to close cached GEM handle: {error}");
                }
            }
        }
        self.composite_fb_reap = keys;

        self.client_fb_reap.clear();
        self.client_fb_reap
            .extend(self.client_fb_cache.keys().copied());
        let client_keys = std::mem::take(&mut self.client_fb_reap);
        for key in &client_keys {
            if let Some(entry) = self.client_fb_cache.remove(key) {
                debug_assert_eq!(entry.users, 0, "destroying a referenced client cache entry");
                let card = self.card();
                if let Err(error) = card.destroy_framebuffer(entry.framebuffer) {
                    log::warn!("DRM: failed to destroy cached client framebuffer: {error}");
                }
                if let Err(error) = card.close_buffer(entry.gem) {
                    log::warn!("DRM: failed to close cached client GEM handle: {error}");
                }
            }
        }
        self.client_fb_reap = client_keys;
    }

    pub(super) fn reap_composite_fb_cache(&mut self) {
        self.composite_fb_reap.clear();
        self.composite_fb_reap
            .extend(self.composite_fb_cache.iter().filter_map(|(key, entry)| {
                composite_fb_reapable(entry.reusable, entry.users).then_some(*key)
            }));
        let keys = std::mem::take(&mut self.composite_fb_reap);
        for key in &keys {
            if let Some(entry) = self.composite_fb_cache.remove(key) {
                let card = self.card();
                if let Err(error) = card.destroy_framebuffer(entry.framebuffer) {
                    log::warn!("DRM: failed to destroy stale cached framebuffer: {error}");
                }
                if let Err(error) = card.close_buffer(entry.gem) {
                    log::warn!("DRM: failed to close stale cached GEM handle: {error}");
                }
            }
        }
        self.composite_fb_reap = keys;
    }

    pub(super) fn reap_client_fb_cache(&mut self) {
        self.client_fb_reap.clear();
        self.client_fb_reap
            .extend(self.client_fb_cache.iter().filter_map(|(key, entry)| {
                composite_fb_reapable(entry.reusable, entry.users).then_some(*key)
            }));
        let keys = std::mem::take(&mut self.client_fb_reap);
        for key in &keys {
            if let Some(entry) = self.client_fb_cache.remove(key) {
                let card = self.card();
                if let Err(error) = card.destroy_framebuffer(entry.framebuffer) {
                    log::warn!("DRM: failed to destroy stale cached client framebuffer: {error}");
                }
                if let Err(error) = card.close_buffer(entry.gem) {
                    log::warn!("DRM: failed to close stale cached client GEM handle: {error}");
                }
                for extra_gem in entry.extra_gems.into_iter().flatten() {
                    if let Err(error) = card.close_buffer(extra_gem) {
                        log::warn!(
                            "DRM: failed to close stale cached client auxiliary GEM handle: {error}"
                        );
                    }
                }
            }
        }
        self.client_fb_reap = keys;
    }

    fn import_composite_framebuffer(
        &self,
        fd: BorrowedFd<'_>,
        width: u32,
        height: u32,
        stride: u32,
        modifier: DrmModifier,
        format: DrmFourcc,
    ) -> Result<(control::framebuffer::Handle, BufferHandle), DrmError> {
        let card = self.card();
        let gem = card.prime_fd_to_buffer(fd)?;
        let buffer = ImportedBuffer {
            size: (width, height),
            stride,
            modifier,
            format,
            offset: 0,
            gem,
            extra_planes: [None; 3],
        };
        let flags = if modifier == DrmModifier::Invalid {
            FbCmd2Flags::empty()
        } else {
            FbCmd2Flags::MODIFIERS
        };
        match card.add_planar_framebuffer(&buffer, flags) {
            Ok(framebuffer) => Ok((framebuffer, gem)),
            Err(error) => {
                let _ = card.close_buffer(gem);
                Err(error.into())
            }
        }
    }

    /// Acquire the seat, choose a connected DRM card/output, enable atomic
    /// modesetting, and attach libinput to the same seat. `configured_modes`
    /// carries the config's per-connector `mode` requests (ADR-0028) so the
    /// very first modeset already honors them; `configured_color` carries the
    /// per-connector `hdr` / `deep_color` policy and `configured_icc` the
    /// per-connector ICC profile paths, likewise.
    pub fn open(
        configured_modes: HashMap<String, ModeSpec>,
        configured_color: HashMap<String, ColorPolicy>,
        configured_icc: HashMap<String, String>,
        configured_topology: tessera_desktop::output::DisplayTopology,
        configured_policies: HashMap<String, tessera_desktop::output::OutputPolicy>,
    ) -> Result<Self, DrmError> {
        // libseat's logind backend calls `SetType("wayland")` on the session
        // only when XDG_SESSION_TYPE says wayland (the wlroots precedent):
        // greetd/agreety sessions are created with type "tty", and logind
        // refuses `LockSession()`/`SetLockedHint()` — and reports
        // `CanLock=false` — for non-graphical sessions. Setting the variable
        // before the seat opens upgrades the session type, which is what
        // makes the freedesktop session-lock boundary (ADR-0141) reachable
        // at all on a greetd login. Safe here: this runs before any thread
        // that could hold a borrowed environment string is spawned.
        // SAFETY: no other threads exist at this point in startup.
        unsafe { std::env::set_var("XDG_SESSION_TYPE", "wayland") };
        let pending = Rc::new(Cell::new(None));
        let callback_pending = Rc::clone(&pending);
        let seat = libseat::Seat::open(move |_seat, event| {
            callback_pending.set(Some(match event {
                libseat::SeatEvent::Enable => PendingSeatEvent::Enable,
                libseat::SeatEvent::Disable => PendingSeatEvent::Disable,
            }));
        })
        .map_err(|error| DrmError::Seat(format!("open failed: {error:?}")))?;
        let seat = Rc::new(RefCell::new(seat));

        // libseat delivers the initial enable asynchronously on some backends.
        // Do not touch device nodes until it has granted the session.
        log::info!("libseat: waiting for seat to become active; switch VT if this hangs");
        while !matches!(pending.take(), Some(PendingSeatEvent::Enable)) {
            seat.borrow_mut()
                .dispatch(-1)
                .map_err(|error| DrmError::Seat(format!("initial dispatch: {error:?}")))?;
        }

        let (card, render_dev_id, mut displays, secondary_cards) =
            multi_gpu::open_all_cards_and_outputs(
                &seat,
                &configured_modes,
                &configured_color,
                &configured_icc,
                configured_topology,
                &configured_policies,
            )?;
        let size = displays.size;
        let cursor_extent = (
            card.get_driver_capability(DriverCapability::CursorWidth)
                .unwrap_or(64)
                .clamp(1, u64::from(u32::MAX)) as u32,
            card.get_driver_capability(DriverCapability::CursorHeight)
                .unwrap_or(64)
                .clamp(1, u64::from(u32::MAX)) as u32,
        );
        let atomic_async_page_flip = card
            .get_driver_capability(DriverCapability::AtomicASyncPageFlip)
            .map(|v| v != 0)
            .unwrap_or(false);
        log::info!("drm: atomic async page flip (tearing) supported: {atomic_async_page_flip}");

        let input_devices = Rc::new(RefCell::new(HashMap::new()));
        let interface = SeatInputInterface {
            seat: Rc::clone(&seat),
            devices: Rc::clone(&input_devices),
        };
        let mut input = Libinput::new_with_udev(interface);
        let seat_name = seat.borrow_mut().name().to_owned();
        input
            .udev_assign_seat(&seat_name)
            .map_err(|()| DrmError::InputSeat(seat_name.clone()))?;
        input.dispatch()?;
        let hotplug = match udev::MonitorBuilder::new()
            .and_then(|monitor| monitor.match_subsystem("drm"))
            .and_then(udev::MonitorBuilder::listen)
        {
            Ok(monitor) => Some(monitor),
            Err(error) => {
                log::warn!("drm: hotplug monitoring unavailable: {error}");
                None
            }
        };

        log::info!(
            "drm: {} output(s) on {} using {} (desktop {}x{}, {:?}, {} shared modifier(s))",
            displays.outputs.len(),
            card.path.display(),
            seat_name,
            size.0,
            size.1,
            displays.format,
            displays.modifiers.len()
        );
        for output in &displays.outputs {
            let mode = output.mode.size();
            log::info!(
                "drm: {} at {},{}: {}x{} @ {} Hz, {:?}, auto scale {:.2}",
                output.name,
                output.x,
                output.y,
                mode.0,
                mode.1,
                output.mode.vrefresh(),
                output.kind,
                output.scale.as_f32()
            );
            match (output.physical_size_mm, output.ppi) {
                (Some((width, height)), Some(ppi)) => log::info!(
                    "drm: {} physical size {}x{} mm, {:.1} PPI",
                    output.name,
                    width,
                    height,
                    ppi
                ),
                (Some((width, height)), None) => log::warn!(
                    "drm: {} reported implausible physical size {}x{} mm; using scale 1.00",
                    output.name,
                    width,
                    height
                ),
                (None, None) => log::info!(
                    "drm: {} has no physical-size metadata; using scale 1.00",
                    output.name
                ),
                (None, Some(_)) => unreachable!("PPI requires physical dimensions"),
            }
        }
        let cursor_planes = displays
            .outputs
            .iter()
            .filter(|output| output.planes.cursor.is_some())
            .count();
        let overlay_planes = displays
            .outputs
            .iter()
            .flat_map(|output| {
                output
                    .planes
                    .overlay
                    .discovered
                    .iter()
                    .map(|plane| plane.handle)
            })
            .collect::<HashSet<_>>()
            .len();
        log::info!(
            "drm: plane allocation: {} primary assigned, {} cursor assigned, {} overlay available",
            displays.outputs.len(),
            cursor_planes,
            overlay_planes,
        );
        if cursor_planes == displays.outputs.len() {
            log::info!(
                "drm: hardware cursor enabled on every output (maximum {}x{})",
                cursor_extent.0,
                cursor_extent.1
            );
        } else {
            log::warn!(
                "drm: hardware cursor unavailable on {}/{} output(s); using composited cursor",
                displays.outputs.len().saturating_sub(cursor_planes),
                displays.outputs.len()
            );
        }

        let slots = displays
            .outputs
            .iter()
            .map(|output| PlaneSlot {
                crtc: output.crtc,
                current: None,
                retiring: None,
                current_overlay: None,
                retiring_overlay: None,
                source: None,
                geometry: PrimaryScanoutGeometry::UnionLayout,
                pending: false,
                flip_timing: Default::default(),
                flip_completion: None,
                flip_identity: Rc::new(()),
                submission_serial: 0,
                modeset_done: false,
            })
            .collect();
        let presentation_policy = tessera_primitives::PresentationPolicy::Auto;
        apply_plane_policy(&mut displays, presentation_policy);
        let mut backend = Self {
            seat,
            seat_event: pending,
            input_devices,
            input: Some(input),
            hotplug,
            card: Some(card),
            render_dev_id,
            secondary_cards,
            displays,
            active: true,
            master: MasterOwnership::default(),
            failed: false,
            pending_flips: HashSet::new(),
            slots,
            presentation_policy,
            composite_fb_cache: HashMap::new(),
            composite_fb_epoch: 0,
            composite_fb_reap: Vec::new(),
            client_fb_cache: HashMap::new(),
            client_fb_reap: Vec::new(),
            client_fb_clock: 0,
            cursor_buffers: Vec::new(),
            cursor_state: None,
            cursor_plane_active: false,
            cursor_extent,
            hardware_cursor_failed: false,
            hardware_cursor_retry_at: None,
            hardware_cursor_failures: 0,
            input_events: Vec::new(),
            gesture_events: Vec::new(),
            pointer: (size.0 as f32 * 0.5, size.1 as f32 * 0.5),
            explicit_sync: false,
            sync_capable: false,
            atomic_async_page_flip,
            render_ready: true,
            outputs_powered: true,
            presented_composite: None,
            hotplug_pending: false,
            poll_fds: Vec::with_capacity(8),
            pending_resize: None,
            surface_modifiers: Vec::new(),
            surface_color_mode: DisplayColorMode::Sdr,
            surface_icc: None,
            gamma_blob: None,
            surface_stale: false,
            configured_modes,
            configured_topology,
            configured_policies,
            configured_color,
            configured_icc,
            touchpads: HashMap::new(),
            touchpad_config: TouchpadConfig::default(),
            mice: HashMap::new(),
            mouse_config: MouseConfig::default(),
            input_mappings: Vec::new(),
            wakeup_fd: None,
        };
        // udev_assign_seat + dispatch queues the initial DeviceAdded events
        // even before the fd becomes pollable. Drain them now so Settings can
        // report devices without waiting for the user's first touch.
        backend.drain_input_queue();
        Ok(backend)
    }

    /// Create gfx's exportable offscreen target at the selected display mode.
    /// Load the configured ICC profile's parametric color space (ADR-0069
    /// two-tier extraction covers matrix+TRC profiles). `None` — the sRGB
    /// default — when unset, unreadable, or LUT-only.
    fn configured_icc_space(&self) -> Option<optics_gfx::ColorSpace> {
        let path = self.displays.icc_profile.as_deref()?;
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) => {
                log::warn!("drm: cannot read ICC profile {path}: {error}");
                return None;
            }
        };
        match optics_gfx::IccProfile::new(&bytes) {
            Ok(profile) => match profile.color_space() {
                Some(space) => {
                    log::info!("drm: framebuffer color space from ICC profile {path}");
                    Some(space)
                }
                None => {
                    log::warn!("drm: ICC profile {path} is not matrix+TRC; framebuffer stays sRGB");
                    None
                }
            },
            Err(error) => {
                log::warn!("drm: cannot parse ICC profile {path}: {error}");
                None
            }
        }
    }

    /// Target SDR white luminance in nits for HDR mode (default 203.0).
    ///
    /// When `output` is named, resolves that output's own configured
    /// `sdr_white_nits` (ADR-0274) and defaults to 203.0 cd/m² rather than
    /// leaking another output's value. When `output` is `None` (the shared
    /// union framebuffer), uses the first configured value across active
    /// outputs.
    fn configured_sdr_white_nits(&self, output: Option<&str>) -> f32 {
        sdr_white_nits_for_output(&self.configured_color, output)
    }

    /// Build an exportable surface with the session's color format, modifier
    /// intersection, and ICC/HDR content space. Shared by the union surface
    /// and by compositor-owned mirror targets so a target cannot silently use
    /// a different pixel encoding from the image it samples.
    fn create_exportable_surface(
        &self,
        device: &optics_gfx::Device,
        width: u32,
        height: u32,
        output: Option<&str>,
    ) -> Result<(optics_gfx::Surface, DisplayColorMode), DrmError> {
        let modifiers = self.displays.modifiers.clone();
        self.create_exportable_surface_as(
            device,
            width,
            height,
            self.displays.color_mode,
            &modifiers,
            output,
        )
    }

    /// Build an exportable surface in an explicit pipeline and modifier set:
    /// the session's for the union and mirrors, or one output's own when it
    /// runs above the session floor (ADR-0274).
    fn create_exportable_surface_as(
        &self,
        device: &optics_gfx::Device,
        width: u32,
        height: u32,
        color_mode: DisplayColorMode,
        modifiers: &[u64],
        output: Option<&str>,
    ) -> Result<(optics_gfx::Surface, DisplayColorMode), DrmError> {
        let icc_space = match color_mode {
            DisplayColorMode::Sdr | DisplayColorMode::SdrDeepColor => self.configured_icc_space(),
            DisplayColorMode::Hdr => None,
        };
        let surface = match (color_mode, icc_space) {
            (DisplayColorMode::Sdr, None) => {
                optics_gfx::Surface::offscreen_dmabuf(device, width, height, modifiers)?
            }
            (DisplayColorMode::Sdr, Some(space)) => {
                optics_gfx::Surface::offscreen_dmabuf_with_color_options(
                    device,
                    width,
                    height,
                    modifiers,
                    optics_gfx::SurfaceColorOptions {
                        color_spaces: &[space],
                        ..Default::default()
                    },
                )?
            }
            (DisplayColorMode::SdrDeepColor, icc) => {
                // An ICC profile takes precedence over the sRGB default.
                // Optics v0.0.99 keeps the translated offscreen-format list
                // alive through the C call, so SdrDeepColor can request
                // RGB10A2 directly.
                let spaces = match icc {
                    Some(space) => vec![space],
                    None => vec![optics_gfx::ColorSpace::SRGB],
                };
                optics_gfx::Surface::offscreen_dmabuf_with_color_options(
                    device,
                    width,
                    height,
                    modifiers,
                    optics_gfx::SurfaceColorOptions {
                        color_spaces: &spaces,
                        offscreen_formats: &[optics_gfx::Format::Rgb10a2Unorm],
                        ..Default::default()
                    },
                )?
            }
            (DisplayColorMode::Hdr, _) => {
                let sdr_white = self.configured_sdr_white_nits(output);
                // Omit `offscreen_formats` here: `optics-gfx` picks RGB10A2
                // first by default for PQ, so the explicit list is unnecessary.
                optics_gfx::Surface::offscreen_dmabuf_with_color_options(
                    device,
                    width,
                    height,
                    modifiers,
                    optics_gfx::SurfaceColorOptions {
                        color_spaces: &[optics_gfx::ColorSpace::BT2020_PQ],
                        hdr: Some(optics_gfx::SurfaceHdr {
                            sdr_white_nits: sdr_white,
                            metadata: None,
                        }),
                        ..Default::default()
                    },
                )?
            }
        };
        if !surface.is_exportable() {
            return Err(DrmError::DmabufUnsupported);
        }
        Ok((surface, color_mode))
    }

    pub fn create_surface(
        &mut self,
        device: &optics_gfx::Device,
    ) -> Result<optics_gfx::Surface, DrmError> {
        // A recreated gfx surface reuses slot numbers for different VkImages.
        // Advance the epoch before allocating it so an equal-size recreation
        // can never hit a framebuffer imported from the previous surface.
        self.invalidate_composite_fb_cache();
        // The retained presented descriptor belongs to the previous surface's
        // images; a recreated surface never reuses them.
        self.presented_composite = None;
        let (width, height) = self.physical_size();
        let (surface, color_mode) = self.create_exportable_surface(device, width, height, None)?;
        let info = surface.info();
        log::info!(
            "drm: compositor output {color_mode:?}: {}x{} {:?} content {:?}",
            info.width,
            info.height,
            info.format,
            info.content_space,
        );
        if let Some(modifier) = surface.dmabuf_modifier() {
            log::info!(
                "drm: compositor output modifier {modifier:#018x}{}",
                if modifier == u64::from(DrmModifier::Linear) {
                    " (LINEAR fallback)"
                } else {
                    " (device-native tiled)"
                }
            );
        }
        // Remember which intersection the surface was built with; a hotplug
        // that changes it flags the surface stale until it is recreated here.
        self.surface_modifiers = self.displays.modifiers.clone();
        self.surface_color_mode = color_mode;
        self.surface_icc = self.displays.icc_profile.clone();
        self.surface_stale = false;
        self.sync_capable = optics_gfx::dmabuf_sync_supported(device);
        self.explicit_sync = self
            .displays
            .outputs
            .iter()
            .all(|output| output.planes.primary.props.in_fence_fd.is_some())
            && self.sync_capable;
        log::info!(
            "drm: explicit synchronization {}",
            if self.explicit_sync {
                "enabled"
            } else {
                "unavailable; using GPU fence wait"
            }
        );
        Ok(surface)
    }

    /// Whether compositor exports should use explicit dma-buf sync fences
    /// (`IN_FENCE_FD` + Vulkan `SYNC_FD`) rather than CPU fence waits.
    pub fn explicit_sync(&self) -> bool {
        self.explicit_sync
    }

    /// Complete a gfx frame, export it, and queue it on the primary plane.
    /// The next backend dispatch waits for its page-flip event before another
    /// frame may be rendered.
    ///
    /// `damage` is the conservative bounding box of this frame's changes in
    /// physical desktop (framebuffer) pixels, forwarded to KMS as
    /// `FB_DAMAGE_CLIPS` where the plane supports it. `None` means "unknown",
    /// which commits a full-output clip — always safe for the driver.
    /// Whether a client dma-buf with this `(fourcc, modifier)` could be scanned
    /// out directly on the selected primary planes. Direct scanout is only
    /// taken when every active output's primary plane accepts the exact pair;
    /// otherwise the compositor falls back to rendering. The check reuses the
    /// selected primary planes' real per-format modifier intersection. The
    /// client format need not equal the compositor render-target format (for
    /// example, an ARGB game can scan out while the desktop uses XRGB).
    pub fn supports_scanout(&self, fourcc: u32, modifier: u64) -> bool {
        scanout_formats_support(&self.displays.scanout_formats, fourcc, modifier)
    }

    /// Import a client dma-buf as a DRM framebuffer for direct scanout, reusing
    /// a bounded LRU cache keyed by `(DmabufIdentity, ClientScanoutDesc)` so
    /// steady-state swapchain rotations avoid per-frame `PRIME_FD_TO_HANDLE` +
    /// `ADDFB2` + `RMFB` + `GEM_CLOSE` ioctl churn.
    fn import_scanout_client(
        &mut self,
        fd: std::os::fd::BorrowedFd,
        desc: ClientScanoutDesc,
        acquire_fence: Option<OwnedFd>,
    ) -> Result<PrimaryScanout, DrmError> {
        self.client_fb_clock = self.client_fb_clock.wrapping_add(1);
        let clock = self.client_fb_clock;
        let extra_layout = [
            desc.extra_planes[0].map_or((0, 0), |p| (p.stride, p.offset)),
            desc.extra_planes[1].map_or((0, 0), |p| (p.stride, p.offset)),
            desc.extra_planes[2].map_or((0, 0), |p| (p.stride, p.offset)),
        ];
        let key = dmabuf_identity(fd).ok().map(|identity| ClientFbKey {
            identity,
            width: desc.width,
            height: desc.height,
            stride: desc.stride,
            offset: desc.offset,
            extra_layout,
            fourcc: desc.format as u32,
            modifier: u64::from(desc.modifier),
        });

        if let Some(key) = key
            && let Some(entry) = self.client_fb_cache.get_mut(&key)
        {
            entry.reusable = true;
            // `users` counts live `PrimaryScanout` references; the in-flight frame
            // bound keeps it far below saturation, so saturating is a
            // belt-and-braces guard rather than a policy.
            entry.users = entry.users.saturating_add(1);
            entry.last_used = clock;
            return Ok(PrimaryScanout {
                framebuffer: entry.framebuffer,
                gem: entry.gem,
                extra_gems: entry.extra_gems,
                slot: 0,
                acquire_fence,
                ownership: PrimaryScanoutOwnership::CachedClient(key),
                lease: None,
            });
        }

        let card = self.card();
        let gem = card.prime_fd_to_buffer(fd)?;
        let mut extra_planes: [Option<(BufferHandle, u32, u32)>; 3] = [None; 3];
        let mut extra_gems: [Option<BufferHandle>; 3] = [None; 3];
        for (i, plane) in desc.extra_planes.iter().enumerate() {
            if let Some(p) = plane {
                let plane_fd = unsafe { BorrowedFd::borrow_raw(p.fd) };
                let plane_gem = match card.prime_fd_to_buffer(plane_fd) {
                    Ok(h) => h,
                    Err(error) => {
                        let _ = card.close_buffer(gem);
                        for h in extra_gems.into_iter().flatten() {
                            let _ = card.close_buffer(h);
                        }
                        return Err(error.into());
                    }
                };
                extra_planes[i] = Some((plane_gem, p.stride, p.offset));
                // Only track distinct GEM handles for closing: planes sharing
                // one BO return the same GEM handle and must be closed once.
                let already_tracked = plane_gem == gem
                    || extra_gems.iter().take(i).flatten().any(|&h| h == plane_gem);
                if !already_tracked {
                    extra_gems[i] = Some(plane_gem);
                }
            }
        }
        let buffer = ImportedBuffer {
            size: (desc.width, desc.height),
            stride: desc.stride,
            modifier: desc.modifier,
            format: desc.format,
            offset: desc.offset,
            gem,
            extra_planes,
        };
        let flags = if desc.modifier == DrmModifier::Invalid {
            FbCmd2Flags::empty()
        } else {
            FbCmd2Flags::MODIFIERS
        };
        match card.add_planar_framebuffer(&buffer, flags) {
            Ok(framebuffer) => {
                if let Some(key) = key {
                    if self.client_fb_cache.len() >= MAX_CLIENT_SCANOUT_FBS {
                        if let Some(evict_key) = self
                            .client_fb_cache
                            .iter()
                            .filter(|(_, entry)| entry.users == 0 && entry.reusable)
                            .min_by_key(|(_, entry)| entry.last_used)
                            .map(|(candidate, _)| *candidate)
                            && let Some(entry) = self.client_fb_cache.get_mut(&evict_key)
                        {
                            entry.reusable = false;
                        }
                        self.reap_client_fb_cache();
                    }
                    if self.client_fb_cache.len() < MAX_CLIENT_SCANOUT_FBS {
                        self.client_fb_cache.insert(
                            key,
                            CachedClientFb {
                                framebuffer,
                                gem,
                                extra_gems,
                                users: 1,
                                reusable: true,
                                last_used: clock,
                            },
                        );
                        return Ok(PrimaryScanout {
                            framebuffer,
                            gem,
                            extra_gems,
                            slot: 0,
                            acquire_fence,
                            ownership: PrimaryScanoutOwnership::CachedClient(key),
                            lease: None,
                        });
                    }
                }
                Ok(PrimaryScanout {
                    framebuffer,
                    gem,
                    extra_gems,
                    slot: 0,
                    acquire_fence,
                    ownership: PrimaryScanoutOwnership::TransientClient,
                    lease: None,
                })
            }
            Err(error) => {
                let _ = card.close_buffer(gem);
                for h in extra_gems.into_iter().flatten() {
                    let _ = card.close_buffer(h);
                }
                Err(error.into())
            }
        }
    }

    pub fn present(
        &mut self,
        surface: &optics_gfx::Surface,
        frame: optics_gfx::SubmittedFrame<'_>,
        damage: Option<&[tessera_primitives::Rect]>,
    ) -> Result<CompletionFence, DrmError> {
        let targets = (0..self.displays.outputs.len()).collect::<Vec<_>>();
        self.present_inner(surface, frame, damage, &targets, None)
    }

    /// Submit a composed frame and retain its exported descriptor without a
    /// KMS commit. Capture/stream consumers sample this image while the
    /// per-output targets present their own mode-sized surfaces.
    pub fn compose_only(
        &mut self,
        surface: &optics_gfx::Surface,
        frame: optics_gfx::SubmittedFrame<'_>,
    ) -> Result<CompletionFence, DrmError> {
        if !self.active || !self.render_ready || !self.outputs_powered {
            return Err(DrmError::Inactive);
        }
        let exported = if self.explicit_sync {
            surface.export_dmabuf_explicit()?
        } else {
            surface.export_dmabuf()?
        };
        let dmabuf = exported.dmabuf;
        let lease = std::rc::Rc::new(exported.lease);
        let completion_fence = dmabuf
            .acquire_fence
            .as_ref()
            .map(OwnedFd::try_clone)
            .transpose()?;
        let presented_composite = match dmabuf.fd.try_clone() {
            Ok(fd) => Some(PresentedComposite {
                fd,
                width: dmabuf.width,
                height: dmabuf.height,
                stride: dmabuf.stride,
                modifier: dmabuf.modifier,
                fourcc: self.displays.format as u32,
                color_pipeline: match self.displays.color_mode {
                    DisplayColorMode::Sdr => tessera_desktop::output::ColorPipeline::Sdr,
                    DisplayColorMode::SdrDeepColor => {
                        tessera_desktop::output::ColorPipeline::SdrDeepColor
                    }
                    DisplayColorMode::Hdr => tessera_desktop::output::ColorPipeline::Hdr,
                },
                acquire_fence: dmabuf
                    .acquire_fence
                    .as_ref()
                    .and_then(|fence| fence.try_clone().ok()),
                lease: std::rc::Rc::clone(&lease),
            }),
            Err(error) => {
                log::warn!("drm: cannot retain composed dma-buf for capture: {error}");
                None
            }
        };
        frame.present()?;
        self.presented_composite = presented_composite;
        Ok(CompletionFence::from_option(completion_fence))
    }

    /// Present the composite to an explicit subset of outputs. Outputs not
    /// named keep their current primary-plane contents and their own pending
    /// flip state (ADR-0185).
    pub fn present_to(
        &mut self,
        surface: &optics_gfx::Surface,
        frame: optics_gfx::SubmittedFrame<'_>,
        damage: Option<&[tessera_primitives::Rect]>,
        targets: &[&str],
    ) -> Result<CompletionFence, DrmError> {
        let mut indices = Vec::with_capacity(targets.len());
        for target in targets {
            indices.push(
                self.slot_index_for_connector(target)
                    .ok_or(DrmError::ScanoutUnsupported)?,
            );
        }
        self.present_inner(surface, frame, damage, &indices, None)
    }

    /// Present the compositor framebuffer and one overlay client buffer in the
    /// same atomic commit. The overlay buffer is imported through the client
    /// scanout cache and retires with the page flip, exactly like a direct
    /// primary scanout.
    pub fn present_with_overlay(
        &mut self,
        surface: &optics_gfx::Surface,
        frame: optics_gfx::SubmittedFrame<'_>,
        damage: Option<&[tessera_primitives::Rect]>,
        overlay: crate::host::OverlayLayer<'_>,
    ) -> Result<CompletionFence, DrmError> {
        let targets = (0..self.displays.outputs.len()).collect::<Vec<_>>();
        self.present_inner(surface, frame, damage, &targets, Some(overlay))
    }

    fn present_inner(
        &mut self,
        surface: &optics_gfx::Surface,
        frame: optics_gfx::SubmittedFrame<'_>,
        damage: Option<&[tessera_primitives::Rect]>,
        targets: &[usize],
        overlay: Option<crate::host::OverlayLayer<'_>>,
    ) -> Result<CompletionFence, DrmError> {
        if !self.active || !self.render_ready || !self.outputs_powered {
            return Err(DrmError::Inactive);
        }
        if targets.is_empty() {
            return Err(DrmError::ScanoutUnsupported);
        }
        if targets.iter().any(|&index| self.slots[index].pending) {
            return Err(DrmError::Busy);
        }
        if self.pending_resize.is_some() {
            return Err(DrmError::Reconfigured);
        }
        let exported = if self.explicit_sync {
            surface.export_dmabuf_explicit()?
        } else {
            surface.export_dmabuf()?
        };
        let dmabuf = exported.dmabuf;
        let lease = std::rc::Rc::new(exported.lease);
        let presented_composite = match dmabuf.fd.try_clone() {
            Ok(fd) => Some(PresentedComposite {
                fd,
                width: dmabuf.width,
                height: dmabuf.height,
                stride: dmabuf.stride,
                modifier: dmabuf.modifier,
                fourcc: self.displays.format as u32,
                color_pipeline: match self.displays.color_mode {
                    DisplayColorMode::Sdr => tessera_desktop::output::ColorPipeline::Sdr,
                    DisplayColorMode::SdrDeepColor => {
                        tessera_desktop::output::ColorPipeline::SdrDeepColor
                    }
                    DisplayColorMode::Hdr => tessera_desktop::output::ColorPipeline::Hdr,
                },
                acquire_fence: dmabuf
                    .acquire_fence
                    .as_ref()
                    .and_then(|fence| fence.try_clone().ok()),
                lease: std::rc::Rc::clone(&lease),
            }),
            Err(error) => {
                log::warn!("drm: cannot retain presented dma-buf for streaming: {error}");
                None
            }
        };
        let completion_fence = dmabuf
            .acquire_fence
            .as_ref()
            .map(OwnedFd::try_clone)
            .transpose()?;
        let mut scanouts = (0..self.displays.outputs.len())
            .map(|_| None)
            .collect::<Vec<_>>();
        for &index in targets {
            let clone = match Self::clone_dmabuf(&dmabuf) {
                Ok(clone) => clone,
                Err(error) => {
                    self.release_scanout_options(&mut scanouts);
                    return Err(error);
                }
            };
            match self.import_scanout(clone) {
                Ok(mut scanout) => {
                    scanout.lease = Some(std::rc::Rc::clone(&lease));
                    scanouts[index] = Some(scanout);
                }
                Err(error) => {
                    self.release_scanout_options(&mut scanouts);
                    return Err(error);
                }
            }
        }
        let overlay_slice = overlay.as_slice();
        let kms_fence = self.commit_scanout(
            &mut scanouts,
            targets,
            damage,
            PrimaryPlaneSource::Composited,
            PrimaryScanoutGeometry::UnionLayout,
            false,
            overlay_slice,
        )?;
        // Advance the offscreen ring slot only after KMS accepts the atomic flip;
        // if commit_scanout returns EBUSY or fails, SubmittedFrame::drop abandons
        // the frame without advancing current_frame so the next retry reuses this
        // free backbuffer slot instead of rotating into the live scanout buffer.
        frame.present()?;
        self.presented_composite = presented_composite;
        Ok(merge_completions([
            CompletionFence::from_option(completion_fence),
            kms_fence,
        ]))
    }

    /// Create an exportable compositor-owned surface at a mirror's native
    /// mode. The target is blitted from the shared composite, so KMS never
    /// has to scale the union framebuffer for this output.
    pub fn create_render_target(
        &self,
        device: &optics_gfx::Device,
        width: u32,
        height: u32,
        output: &str,
    ) -> Result<optics_gfx::Surface, DrmError> {
        if width == 0 || height == 0 || self.displays.modifiers.is_empty() {
            return Err(DrmError::DmabufUnsupported);
        }
        // A foreign output on a secondary scanout card gets a LINEAR (or
        // peer-compatible) exportable target from the single render device
        // (ADR-0276, `[INV-ARCH-173]`).
        if let Some(secondary) = self
            .secondary_cards
            .iter()
            .find(|card| card.slot_index_for(output).is_some())
        {
            let modifiers = secondary.foreign_target_modifiers();
            let (surface, _) = self.create_exportable_surface_as(
                device,
                width,
                height,
                DisplayColorMode::Sdr,
                &modifiers,
                Some(output),
            )?;
            return Ok(surface);
        }
        // An output above the session floor gets a target in its own
        // pipeline, with the modifiers its plane scans in that format.
        if let Some(own) = self.displays.outputs.iter().find(|candidate| {
            candidate.name == output
                && candidate.color_mode != self.displays.color_mode
                && !candidate.target_modifiers.is_empty()
        }) {
            let (surface, _) = self.create_exportable_surface_as(
                device,
                width,
                height,
                own.color_mode,
                &own.target_modifiers,
                Some(output),
            )?;
            return Ok(surface);
        }
        let (surface, _) = self.create_exportable_surface(device, width, height, Some(output))?;
        Ok(surface)
    }

    /// The pipeline an output's own target runs (ADR-0274): the session
    /// floor, or the output's higher pipeline when its plane carries it.
    pub fn output_color_pipeline(&self, output: &str) -> tessera_desktop::output::ColorPipeline {
        self.displays
            .outputs
            .iter()
            .find(|candidate| candidate.name == output)
            .map_or(self.displays.color_mode, |candidate| candidate.color_mode)
            .pipeline()
    }

    /// Present a mode-sized compositor target with a 1:1 source rectangle.
    ///
    /// The mirror target already contains the fitted letterbox, so the KMS
    /// primary plane performs no scaling. The union framebuffer's source
    /// rectangle is restored after the commit, keeping the next composite
    /// path unchanged.
    pub fn present_render_target(
        &mut self,
        exported: optics_gfx::ExportedDmabuf,
        target: &str,
    ) -> Result<CompletionFence, DrmError> {
        self.present_render_targets(vec![crate::host::RenderTargetCommit::from_exported(
            target.to_owned(),
            exported,
        )])
    }

    /// Present a coherent output group in one atomic commit.
    ///
    /// Every target is imported with its own target cache epoch, the output's
    /// source/destination is temporarily replaced with the target's full mode,
    /// and the complete group is committed once. KMS therefore flips the group
    /// at one atomic boundary without reintroducing a union framebuffer.
    /// Returns the merged KMS `OUT_FENCE_PTR` when reclaiming a direct-scanned
    /// client plane so retired client buffers can be released accurately
    /// (ADR-0250, ADR-0264, `[INV-ARCH-159]`).
    pub fn present_render_targets(
        &mut self,
        targets: Vec<crate::host::RenderTargetCommit>,
    ) -> Result<CompletionFence, DrmError> {
        self.present_render_targets_with_overlays(targets, &[])
    }

    /// Present a coherent output group in one atomic commit, optionally
    /// attaching independent KMS overlay/underlay planes on one or more
    /// committed outputs (ADR-0268, ADR-0291).
    pub fn present_render_targets_with_overlays(
        &mut self,
        targets: Vec<crate::host::RenderTargetCommit>,
        overlays: &[crate::host::OverlayLayer<'_>],
    ) -> Result<CompletionFence, DrmError> {
        if targets.is_empty() {
            return Err(DrmError::ScanoutUnsupported);
        }
        if !self.active || !self.render_ready || !self.outputs_powered {
            return Err(DrmError::Inactive);
        }
        if self.pending_resize.is_some() {
            return Err(DrmError::Reconfigured);
        }
        // Partition targets between the single render card and any secondary
        // scanout cards (ADR-0276, `[INV-ARCH-173]`: atomic commits never span
        // two DRM cards).
        let mut local_targets = Vec::with_capacity(targets.len());
        let mut foreign_targets = Vec::new();
        for target in targets {
            if self.slot_index_for_connector(&target.connector).is_some() {
                local_targets.push(target);
            } else {
                foreign_targets.push(target);
            }
        }
        let mut merged_fences: Vec<CompletionFence> = Vec::new();
        for target in foreign_targets {
            let connector = target.connector.clone();
            let Some(secondary) = self
                .secondary_cards
                .iter_mut()
                .find(|card| card.slot_index_for(&connector).is_some())
            else {
                return Err(DrmError::ScanoutUnsupported);
            };
            let fence = secondary.present_foreign_target(target)?;
            merged_fences.push(fence);
        }
        if local_targets.is_empty() {
            return Ok(crate::sync::merge_completions(merged_fences));
        }
        let targets = local_targets;
        let mut indices = Vec::with_capacity(targets.len());
        for target in &targets {
            let index = self
                .slot_index_for_connector(&target.connector)
                .ok_or(DrmError::ScanoutUnsupported)?;
            if indices.contains(&index) {
                return Err(DrmError::ScanoutUnsupported);
            }
            if self.slots[index].pending {
                return Err(DrmError::Busy);
            }
            indices.push(index);
        }
        let mut scanouts = (0..self.displays.outputs.len())
            .map(|_| None)
            .collect::<Vec<_>>();
        let mut gpu_samples = Vec::new();
        for (&index, target) in indices.iter().zip(targets) {
            if let Some(sample) = target.gpu_sample {
                gpu_samples.push((index, sample));
            }
            let epoch = target_composite_epoch(&target.connector);
            let output_underlay = overlays
                .iter()
                .any(|layer| layer.underlay && layer.output == target.connector);
            let format_override = if output_underlay {
                let output = &self.displays.outputs[index];
                let base_format = match output.color_mode {
                    DisplayColorMode::Sdr => self.displays.format,
                    DisplayColorMode::SdrDeepColor | DisplayColorMode::Hdr => {
                        DrmFourcc::Xbgr2101010
                    }
                };
                let Some(alpha_fourcc) = planes::alpha_twin_fourcc(base_format) else {
                    self.release_scanout_options(&mut scanouts);
                    return Err(DrmError::ScanoutUnsupported);
                };
                if !output
                    .planes
                    .primary
                    .supports_alpha(alpha_fourcc as u32, target.dmabuf.modifier)
                {
                    self.release_scanout_options(&mut scanouts);
                    return Err(DrmError::ScanoutUnsupported);
                }
                Some(alpha_fourcc)
            } else {
                None
            };
            match self.import_scanout_with_epoch_and_format(target.dmabuf, epoch, format_override) {
                Ok(mut scanout) => {
                    scanout.lease = Some(target.lease);
                    scanouts[index] = Some(scanout);
                }
                Err(error) => {
                    self.release_scanout_options(&mut scanouts);
                    return Err(error);
                }
            }
        }
        let local_fence = self.commit_scanout(
            &mut scanouts,
            &indices,
            Some(&[]),
            PrimaryPlaneSource::Composited,
            PrimaryScanoutGeometry::ModeSizedTarget,
            false,
            overlays,
        )?;
        for (index, sample) in gpu_samples {
            self.slots[index].flip_timing.gpu_sample = Some(sample);
        }
        merged_fences.push(local_fence);
        Ok(crate::sync::merge_completions(merged_fences))
    }

    /// Zero-GPU-composite steady-state overlay update (ADR-0268).
    ///
    /// Replaces the framebuffer on an already-active KMS overlay plane without
    /// acquiring a Vulkan frame or rewriting the Primary plane. Activation,
    /// deactivation, geometry/plane changes, and Primary-damaged frames must
    /// continue to flow through [`Self::present_render_targets_with_overlays`]
    /// or [`Self::present_with_overlay`].
    pub fn present_overlay_only(
        &mut self,
        layer: crate::host::OverlayLayer<'_>,
    ) -> Result<CompletionFence, DrmError> {
        if !self.active || !self.render_ready || !self.outputs_powered {
            return Err(DrmError::Inactive);
        }
        if self.pending_resize.is_some() {
            return Err(DrmError::Reconfigured);
        }
        let output_index = self
            .slot_index_for_connector(layer.output)
            .ok_or(DrmError::ScanoutUnsupported)?;
        if self.slots[output_index].pending {
            return Err(DrmError::Busy);
        }
        if !self.slots[output_index].modeset_done
            || self.slots[output_index].source != Some(PrimaryPlaneSource::Composited)
            || self.slots[output_index].current.is_none()
        {
            return Err(DrmError::ScanoutUnsupported);
        }
        let current_matches_output = self.slots[output_index]
            .current_overlay
            .as_ref()
            .is_some_and(|cur| cur.output == layer.output);
        if !current_matches_output {
            return Err(DrmError::ScanoutUnsupported);
        }

        let mut overlay_scanout = self.import_overlay_scanout(&layer)?;
        let steady_state_same_placement = self.slots[output_index]
            .current_overlay
            .as_ref()
            .is_some_and(|cur| {
                cur.output == overlay_scanout.output
                    && cur.plane == overlay_scanout.plane
                    && cur.target == overlay_scanout.target
                    && cur.zpos == overlay_scanout.zpos
                    && cur.underlay == overlay_scanout.underlay
                    && cur.primary_zpos == overlay_scanout.primary_zpos
            });
        if !steady_state_same_placement {
            self.release_overlay_scanout(overlay_scanout);
            return Err(DrmError::ScanoutUnsupported);
        }

        let output = &self.displays.outputs[output_index];
        let Some(overlay_plane) = output
            .planes
            .overlay
            .discovered
            .iter()
            .find(|plane| plane.handle == overlay_scanout.plane)
        else {
            self.release_overlay_scanout(overlay_scanout);
            return Err(DrmError::ScanoutUnsupported);
        };

        let mut request = atomic::AtomicModeReq::new();
        add_cursor_plane_to_commit(
            &mut request,
            output,
            self.cursor_state.as_ref(),
            &self.cursor_buffers,
        );
        add_overlay_plane_to_commit(
            &mut request,
            output,
            overlay_plane,
            overlay_scanout.framebuffer,
            overlay_scanout.acquire_fence.as_ref(),
            overlay_scanout.source,
            overlay_scanout.target,
            overlay_scanout.zpos,
        );

        let output_crtc = output.crtc;
        let out_fence_prop = output.props.crtc_out_fence_ptr;

        // Complete-plane preflight (`[INV-ARCH-125]`): reject before touching
        // live scanout state if the driver declines the overlay swap.
        if let Err(error) = self
            .card()
            .atomic_commit(AtomicCommitFlags::TEST_ONLY, request.clone())
        {
            self.release_overlay_scanout(overlay_scanout);
            let mapped = self.commit_error(error);
            return Err(match mapped {
                DrmError::Busy | DrmError::Inactive | DrmError::FlipTimeout => mapped,
                _ => DrmError::ScanoutUnsupported,
            });
        }

        let mut out_fence_fd: i32 = -1;
        if let Some(prop) = out_fence_prop {
            let pointer = (&mut out_fence_fd as *mut i32) as usize as u64;
            request.add_property(output_crtc, prop, property::Value::UnsignedRange(pointer));
        }

        let flags = AtomicCommitFlags::NONBLOCK | AtomicCommitFlags::PAGE_FLIP_EVENT;
        let commit_started = self.card().commit_timestamp();
        if let Err(error) = self.card().atomic_commit(flags, request) {
            if out_fence_fd >= 0 {
                unsafe { libc::close(out_fence_fd) };
            }
            self.release_overlay_scanout(overlay_scanout);
            let cursor_rejected = !commit_error_is_transient(&error)
                && (self.cursor_state.is_some() || self.cursor_plane_active);
            if cursor_rejected {
                log::warn!(
                    "drm: overlay-only commit cursor rejected ({error}); disabling hardware cursor"
                );
                self.disable_hardware_cursor();
                return Err(DrmError::CursorFallback);
            }
            return Err(self.commit_error(error));
        }

        let commit_returned = crate::drm::FlipTiming::trace_return();
        self.cursor_plane_active = self.cursor_state.is_some();
        if self.cursor_plane_active {
            self.hardware_cursor_failures = 0;
        }
        let slot = &mut self.slots[output_index];
        slot.flip_timing.submitted(
            commit_started,
            commit_returned,
            None,
            overlay_scanout.acquire_fence.take(),
        );
        if let Some(unretired) = slot.retiring_overlay.take() {
            log::warn!(
                "drm: leaking retired overlay scanout on {} (plane {:?}) after a lost page-flip event",
                unretired.output,
                unretired.plane
            );
        }
        slot.retiring_overlay = slot.current_overlay.take();
        slot.current_overlay = Some(overlay_scanout);
        slot.pending = true;
        slot.submission_serial = slot.submission_serial.wrapping_add(1);
        self.pending_flips
            .insert(self.displays.outputs[output_index].crtc);

        if out_fence_prop.is_some() && out_fence_fd >= 0 {
            // SAFETY: OUT_FENCE_PTR writes a fresh owned sync_file descriptor.
            return Ok(CompletionFence::Live(unsafe {
                OwnedFd::from_raw_fd(out_fence_fd)
            }));
        }
        if out_fence_fd >= 0 {
            unsafe { libc::close(out_fence_fd) };
        }
        Ok(CompletionFence::Display {
            flips: vec![self.slots[output_index].track_pending_flip()],
            fences: Vec::new(),
        })
    }

    /// Source rectangle of one output inside the shared composite framebuffer.
    pub fn output_source_rect(&self, connector: &str) -> Option<tessera_primitives::Rect> {
        let output = self
            .displays
            .outputs
            .iter()
            .find(|output| output.name == connector)?;
        Some(tessera_primitives::Rect::new(
            output.x as i32,
            output.y as i32,
            output.source_size.0 as i32,
            output.source_size.1 as i32,
        ))
    }

    /// Page-flip a single client dma-buf directly onto the primary plane,
    /// bypassing the Vulkan composite entirely. This is the full-output client
    /// fast path: an unoccluded, opaque surface whose actual buffer geometry
    /// covers the output and whose `(fourcc, modifier)` the plane accepts is
    /// imported and committed as-is. XDG fullscreen/maximized state is not a
    /// KMS eligibility criterion.
    /// No gfx frame is involved, so this is called instead of (not alongside)
    /// [`Self::present`]. Any kernel import/commit failure is reported as an error
    /// so the runtime falls back to compositing the next frame.
    pub fn present_scanout(
        &mut self,
        client: &tessera_primitives::SurfaceDmabuf,
        target: &str,
        damage: Option<&[tessera_primitives::Rect]>,
    ) -> Result<CompletionFence, DrmError> {
        if !self.active || !self.render_ready || !self.outputs_powered {
            return Err(DrmError::Inactive);
        }
        if self
            .displays
            .outputs
            .iter()
            .any(|output| output.role.is_mirror())
        {
            // A direct-scanned client exists on the source CRTC only; the
            // mirror would keep showing the composite. The runtime already
            // rejects this plan, but the backend is the final boundary.
            return Err(DrmError::ScanoutUnsupported);
        }
        if let Some(target_index) = self.slot_index_for_connector(target)
            && self.slots[target_index].current_overlay.is_some()
        {
            // Let the runtime composite once on this CRTC to clear its active
            // overlay plane cleanly before entering direct primary scanout.
            return Err(DrmError::ScanoutUnsupported);
        }
        // Direct client scanout on a foreign output imports directly on that
        // secondary scanout card (zero-copy dGPU game on dGPU external monitor,
        // ADR-0276).
        if self.slot_index_for_connector(target).is_none() {
            let Some(secondary) = self
                .secondary_cards
                .iter_mut()
                .find(|card| card.slot_index_for(target).is_some())
            else {
                return Err(DrmError::ScanoutUnsupported);
            };
            return secondary.present_direct_scanout(target, client);
        }
        let target_index = self
            .slot_index_for_connector(target)
            .ok_or(DrmError::ScanoutUnsupported)?;
        if self.slots[target_index].pending {
            return Err(DrmError::Busy);
        }
        if self.pending_resize.is_some() {
            return Err(DrmError::Reconfigured);
        }
        let format =
            DrmFourcc::try_from(client.drm_format).map_err(|_| DrmError::ScanoutUnsupported)?;
        let modifier = DrmModifier::from(client.modifier);
        let all_planes_support_in_fence = self.displays.outputs[target_index]
            .planes
            .primary
            .props
            .in_fence_fd
            .is_some();
        if !scanout_acquire_fence_supported(client.acquire_fence >= 0, all_planes_support_in_fence)
        {
            // Never guess that implicit synchronization also covers an
            // explicitly supplied producer fence. The runtime will composite
            // this frame instead; gfx imports and waits on the same fence.
            return Err(DrmError::ScanoutUnsupported);
        }
        if client.fd < 0 {
            return Err(DrmError::ScanoutUnsupported);
        }
        let borrowed_fd = unsafe { BorrowedFd::borrow_raw(client.fd) };
        let dup_fence = if client.acquire_fence >= 0 {
            // The duplicate is consumed by KMS through IN_FENCE_FD. Failure to
            // duplicate is a direct-scanout rejection, never permission to
            // drop the client's synchronization contract.
            unsafe { BorrowedFd::borrow_raw(client.acquire_fence) }
                .try_clone_to_owned()
                .map(Some)
                .map_err(|_| DrmError::ScanoutUnsupported)?
        } else {
            None
        };
        let scanout = self.import_scanout_client(
            borrowed_fd,
            ClientScanoutDesc {
                width: client.width as u32,
                height: client.height as u32,
                stride: client.stride,
                offset: client.offset,
                extra_planes: client.extra_planes,
                format,
                modifier,
            },
            dup_fence,
        )?;
        let allow_async = client.presentation_hint.is_async();
        let mut scanouts = (0..self.displays.outputs.len())
            .map(|_| None)
            .collect::<Vec<_>>();
        scanouts[target_index] = Some(scanout);
        let completion_fence = self.commit_scanout(
            &mut scanouts,
            &[target_index],
            damage,
            PrimaryPlaneSource::DirectClient,
            PrimaryScanoutGeometry::UnionLayout,
            allow_async,
            &[],
        )?;
        // A client buffer now owns the primary plane; the retained composited
        // descriptor no longer describes what is on screen. `commit_scanout`
        // supplies an out-fence or a receipt for the actual page-flip event.
        self.presented_composite = None;
        Ok(completion_fence)
    }

    /// Commit only KMS cursor-plane state while retaining the currently
    /// scanned-out primary framebuffer. This is the pointer-motion fast
    /// path: no Vulkan frame, dma-buf export, GEM import, or primary-plane
    /// flip.
    ///
    /// A cursor commit is deliberately *not* synchronized with an in-flight
    /// primary-plane flip: the cursor plane has no dependency on which
    /// framebuffer the primary plane scans out, so waiting for the previous
    /// batch's vblank would serialize pointer updates to the composite
    /// frame rate precisely when the compositor is busiest (animations,
    /// streams, continuously updating clients) — the exact condition under
    /// which cursor lag is most visible. KMS applies cursor-only property
    /// deltas asynchronously on drivers that support it (i915 among them)
    /// and at the next vblank elsewhere; either way the pointer never waits
    /// behind a primary flip.
    ///
    /// Why overlapping commits are safe without a completion signal:
    /// - The request restates the *complete* cursor-plane state (FB,
    ///   position, hotspot) rather than a delta, so re-submitting or
    ///   superseding an earlier commit is idempotent; last submission wins.
    /// - The DRM core executes commits from one file description strictly
    ///   in submission order, so a commit issued while an earlier
    ///   cursor-only commit is still pending queues behind it rather than
    ///   racing it.
    /// - No `PAGE_FLIP_EVENT` is requested. The commit owns no primary
    ///   plane, so a flip event would either be ambiguous or would push
    ///   this CRTC into `pending_flips` and re-introduce the serialization
    ///   this path exists to avoid. Failure is reported synchronously by
    ///   errno; a transient `EBUSY` surfaces as `DrmError::Busy` and the
    ///   runtime's existing retry pacing applies.
    /// - Call rate is bounded by the event loop itself: one commit per
    ///   iteration, and iterations are woken by input readability.
    pub fn present_cursor(&mut self) -> Result<(), DrmError> {
        if !self.active || !self.render_ready || !self.outputs_powered {
            return Err(DrmError::Inactive);
        }
        if self.pending_resize.is_some() {
            return Err(DrmError::Reconfigured);
        }
        // A cursor-only commit needs a live primary framebuffer only as a
        // precondition that scanout exists at all; the request below never
        // touches the primary plane, so the handle itself is not restated.
        if self.slots.iter().all(|slot| slot.current.is_none()) {
            return Err(DrmError::ScanoutUnsupported);
        }
        let mut request = atomic::AtomicModeReq::new();
        for output in &self.displays.outputs {
            // Do NOT restate primary-plane FB/CRTC here. Restating them is
            // what made this commit participate in primary-plane
            // bookkeeping (and, on drivers that latch cursor updates at
            // vblank only when the primary plane is touched, forced it to
            // wait for the in-flight flip). The cursor plane is updated
            // independently of the primary plane's framebuffer.
            add_cursor_plane_to_commit(
                &mut request,
                output,
                self.cursor_state.as_ref(),
                &self.cursor_buffers,
            );
        }
        if let Err(error) = self
            .card()
            .atomic_commit(AtomicCommitFlags::NONBLOCK, request)
        {
            let cursor_rejected = !commit_error_is_transient(&error)
                && (self.cursor_state.is_some() || self.cursor_plane_active);
            if cursor_rejected {
                log::warn!(
                    "drm: cursor-only atomic commit rejected ({error}); disabling hardware cursor"
                );
                self.disable_hardware_cursor();
                return Err(DrmError::CursorFallback);
            }
            return Err(self.commit_error(error));
        }
        self.cursor_plane_active = self.cursor_state.is_some();
        if self.cursor_plane_active {
            // A cursor-active commit landed: the plane is healthy again.
            self.hardware_cursor_failures = 0;
        }
        Ok(())
    }

    /// Whether the backend currently owns an active, *committable* session.
    ///
    /// A session can be `active` in libseat's view while the kernel already
    /// revoked master (VT switch in flight), so a rejected commit demotes the
    /// backend until the seat re-enables it (ADR-0281). Presentation suspends
    /// on this predicate, which is what stops the retry spin.
    pub fn is_active(&self) -> bool {
        self.active && self.render_ready && !self.master.is_lost()
    }

    /// Record that the kernel refused this session's device access.
    ///
    /// A rejected commit and an unreadable event fd are the same observation:
    /// master is gone before libseat says so. Both paths are edge-triggered
    /// here, because the DRM fd's `POLLERR` is level-triggered and would
    /// otherwise log on every poll iteration (ADR-0281).
    pub(super) fn note_master_lost(&self) {
        if self.master.rejected() {
            log::warn!(
                "drm: the kernel no longer allows this session to drive the display \
                 (DRM master was revoked); suspending presentation until the seat \
                 re-enables the session"
            );
        }
    }

    /// Classify an atomic-commit failure and demote the backend when the kernel
    /// reports that this session no longer owns master (ADR-0281).
    ///
    /// `EACCES`/`EPERM` cannot be fixed by retrying: the seat has not yet
    /// announced the switch, and it is the only thing that can give master
    /// back. Recording the loss here turns an unbounded retry loop into one
    /// suspended frame plus a single warning, and `apply_seat_event` clears it
    /// when the re-open succeeds.
    pub(super) fn commit_error(&self, error: std::io::Error) -> DrmError {
        let mapped = commit_error(error);
        if matches!(mapped, DrmError::Inactive) {
            self.note_master_lost();
        }
        mapped
    }

    pub(super) fn card(&self) -> &Card {
        self.card.as_ref().expect("DRM card exists until drop")
    }

    fn clone_dmabuf(
        dmabuf: &optics_gfx::SurfaceDmabuf,
    ) -> Result<optics_gfx::SurfaceDmabuf, DrmError> {
        Ok(optics_gfx::SurfaceDmabuf {
            fd: dmabuf.fd.try_clone()?,
            acquire_fence: dmabuf
                .acquire_fence
                .as_ref()
                .map(OwnedFd::try_clone)
                .transpose()?,
            width: dmabuf.width,
            height: dmabuf.height,
            stride: dmabuf.stride,
            modifier: dmabuf.modifier,
            slot: dmabuf.slot,
        })
    }
}
