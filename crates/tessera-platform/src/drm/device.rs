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

    /// First re-probe delay after a cursor-plane commit rejection. Each
    /// consecutive failure doubles it, capped at
    /// `HARDWARE_CURSOR_RETRY_MAX`.
    const HARDWARE_CURSOR_RETRY_BASE: Duration = Duration::from_secs(5);
    const HARDWARE_CURSOR_RETRY_MAX: Duration = Duration::from_secs(300);

    pub fn hardware_cursor_supported(&self) -> bool {
        !self.hardware_cursor_failed
            && !self.displays.outputs.is_empty()
            && self
                .displays
                .outputs
                .iter()
                .all(|output| output.planes.cursor.is_some())
    }

    /// Maximum `(width, height)` in physical pixels accepted by the active KMS
    /// cursor plane, or `None` when hardware cursors are unavailable.
    pub fn hardware_cursor_extent(&self) -> Option<(u32, u32)> {
        self.hardware_cursor_supported()
            .then_some(self.cursor_extent)
    }

    pub fn disable_hardware_cursor(&mut self) {
        self.cursor_state = None;
        self.hardware_cursor_failed = true;
        let backoff = Self::HARDWARE_CURSOR_RETRY_BASE
            .saturating_mul(1 << self.hardware_cursor_failures.min(10))
            .min(Self::HARDWARE_CURSOR_RETRY_MAX);
        self.hardware_cursor_failures = self.hardware_cursor_failures.saturating_add(1);
        self.hardware_cursor_retry_at = Some(std::time::Instant::now() + backoff);
        log::info!("drm: hardware cursor disabled; probing again in {backoff:?}");
    }

    /// Re-arm the cursor plane once its failure backoff has elapsed. Returns
    /// true on the re-arm edge only. The probe is the next ordinary cursor
    /// commit: a renewed rejection disables the plane again with a longer
    /// backoff, and a successful cursor-active commit resets the count.
    pub fn poll_hardware_cursor_retry(&mut self) -> bool {
        if !self.hardware_cursor_failed {
            return false;
        }
        let due = self
            .hardware_cursor_retry_at
            .is_some_and(|at| std::time::Instant::now() >= at);
        if !due {
            return false;
        }
        self.hardware_cursor_failed = false;
        self.hardware_cursor_retry_at = None;
        log::info!("drm: probing hardware cursor again after backoff");
        true
    }

    /// Reclaim scanout ownership after the runtime's watchdog declared the
    /// page-flip completion event lost. `retiring` is deliberately NOT
    /// released: with the event gone, KMS may still be scanning out that
    /// buffer, and freeing it would corrupt the displayed frame. The next
    /// commit replaces `retiring` wholesale, so at most one framebuffer
    /// leaks per lost event — the safe trade against freeing live scanout
    /// memory.
    pub fn recover_lost_presentation(&mut self) {
        if self.pending_flips.is_empty() {
            return;
        }
        log::error!(
            "drm: reclaiming scanout ownership for {} CRTC(s) after a lost page-flip event",
            self.pending_flips.len()
        );
        self.pending_flips.clear();
        for slot in &mut self.slots {
            slot.pending = false;
            slot.source = None;
        }
    }

    /// Upload or promote one already-oriented BGRA8 cursor sprite into the
    /// bounded dumb-buffer LRU cache, returning its framebuffer handle.
    fn ensure_cursor_buffer(
        &mut self,
        size: (u32, u32),
        pixels: &[u8],
    ) -> Result<control::framebuffer::Handle, DrmError> {
        let (width, height) = size;
        if width > self.cursor_extent.0 || height > self.cursor_extent.1 {
            return Err(DrmError::CursorUnsupported(
                "sprite exceeds the DRM cursor-size capability",
            ));
        }
        // Move-to-front LRU: the hot sprite sits at index 0, so the common
        // case (cursor position changes every motion event while the sprite
        // stays identical) hits on the first comparison instead of scanning
        // the whole history. `matches` pre-filters on size and length before
        // the pixel comparison, so misses stay cheap.
        if let Some(index) = self
            .cursor_buffers
            .iter()
            .position(|buffer| buffer.matches(size, pixels))
        {
            if index != 0 {
                let entry = self.cursor_buffers.remove(index);
                self.cursor_buffers.insert(0, entry);
            }
            return Ok(self.cursor_buffers[0].framebuffer);
        }

        let card = self.card();
        let mut dumb = card.create_dumb_buffer(self.cursor_extent, DrmFourcc::Argb8888, 32)?;
        let pitch = dumb.pitch() as usize;
        {
            let mut mapping = card.map_dumb_buffer(&mut dumb)?;
            mapping.fill(0);
            let row_bytes = width as usize * 4;
            for row in 0..height as usize {
                let source = &pixels[row * row_bytes..(row + 1) * row_bytes];
                let destination = &mut mapping[row * pitch..row * pitch + row_bytes];
                destination.copy_from_slice(source);
            }
        }
        let imported = ImportedBuffer {
            size: self.cursor_extent,
            stride: dumb.pitch(),
            modifier: DrmModifier::Invalid,
            format: DrmFourcc::Argb8888,
            offset: 0,
            gem: dumb.handle(),
            extra_planes: [None; 3],
        };
        let framebuffer = match card.add_planar_framebuffer(&imported, FbCmd2Flags::empty()) {
            Ok(framebuffer) => framebuffer,
            Err(error) => {
                let _ = card.destroy_dumb_buffer(dumb);
                return Err(error.into());
            }
        };
        self.cursor_buffers.insert(
            0,
            CursorBuffer {
                framebuffer,
                dumb,
                pixels: pixels.to_vec(),
                content_size: size,
                len: pixels.len(),
            },
        );
        // Evict least-recently-used (tail) entries beyond the bound.
        while self.cursor_buffers.len() > MAX_CURSOR_BUFFERS {
            let Some(evicted) = self.cursor_buffers.pop() else {
                break;
            };
            let card = self.card();
            if let Err(error) = card.destroy_framebuffer(evicted.framebuffer) {
                log::warn!("DRM: failed to destroy evicted cursor framebuffer: {error}");
            }
            if let Err(error) = card.destroy_dumb_buffer(evicted.dumb) {
                log::warn!("DRM: failed to destroy evicted cursor buffer: {error}");
            }
        }
        Ok(framebuffer)
    }

    pub fn set_hardware_cursor(
        &mut self,
        cursor: Option<crate::host::HardwareCursor<'_>>,
    ) -> Result<(), DrmError> {
        if !self.hardware_cursor_supported() {
            return Err(DrmError::CursorUnsupported(
                "not every output has a compatible ARGB8888 cursor plane",
            ));
        }
        let Some(cursor) = cursor else {
            self.cursor_state = None;
            return Ok(());
        };
        let (width, height) = cursor.size;
        let expected = width
            .checked_mul(height)
            .and_then(|pixels| pixels.checked_mul(4))
            .map(|bytes| bytes as usize)
            .ok_or(DrmError::CursorUnsupported("sprite size overflows"))?;
        if width == 0 || height == 0 || cursor.pixels.len() != expected {
            return Err(DrmError::CursorUnsupported(
                "sprite must be non-empty tightly packed BGRA8",
            ));
        }
        if cursor.hotspot.0 >= width || cursor.hotspot.1 >= height {
            return Err(DrmError::CursorUnsupported(
                "hotspot lies outside the sprite",
            ));
        }

        if cursor.placements.is_empty() {
            let fb = self.ensure_cursor_buffer(cursor.size, cursor.pixels)?;
            let buffer = self
                .cursor_buffers
                .iter()
                .position(|entry| entry.framebuffer == fb)
                .unwrap_or(0);
            self.cursor_state = Some(CursorState {
                buffer,
                position: cursor.position,
                hotspot: cursor.hotspot,
                per_output: Vec::new(),
            });
            return Ok(());
        }

        // Upload/promote one rotated dumb buffer per distinct output transform
        // (at most 8, well inside MAX_CURSOR_BUFFERS), then resolve every
        // placement's live buffer index after the LRU stops moving.
        let mut by_transform: Vec<(
            tessera_primitives::Transform,
            control::framebuffer::Handle,
            (u32, u32),
        )> = Vec::new();
        for placement in cursor.placements {
            if by_transform
                .iter()
                .any(|(transform, _, _)| *transform == placement.transform)
            {
                continue;
            }
            let rotated = rotate_cursor_sprite(
                cursor.pixels,
                cursor.size,
                cursor.hotspot,
                placement.transform,
            );
            let fb = self.ensure_cursor_buffer(rotated.size, &rotated.pixels)?;
            by_transform.push((placement.transform, fb, rotated.hotspot));
        }
        let mut per_output = Vec::with_capacity(cursor.placements.len());
        for placement in cursor.placements {
            let Some(&(_, fb, rotated_hotspot)) = by_transform
                .iter()
                .find(|(transform, _, _)| *transform == placement.transform)
            else {
                continue;
            };
            let Some(buffer) = self
                .cursor_buffers
                .iter()
                .position(|entry| entry.framebuffer == fb)
            else {
                continue;
            };
            per_output.push(OutputCursorPlacement {
                connector: placement.connector.clone(),
                buffer,
                position: placement.position,
                hotspot: rotated_hotspot,
            });
        }
        let fallback_buffer = per_output.first().map_or(0, |entry| entry.buffer);
        self.cursor_state = Some(CursorState {
            buffer: fallback_buffer,
            position: cursor.position,
            hotspot: cursor.hotspot,
            per_output,
        });
        Ok(())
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

    /// Request a connector `content type` for one output (ADR-0271). The new
    /// value is proven with a connector-only `TEST_ONLY` that does not allow a
    /// modeset; if the driver accepts it, the next commit carries it.
    /// Otherwise it waits for the next modeset that happens for another
    /// reason: switching a TV into game mode must never blank the screen.
    pub fn set_output_content_type(
        &mut self,
        output: &str,
        content_type: tessera_primitives::ContentType,
    ) {
        let Some(index) = self
            .displays
            .outputs
            .iter()
            .position(|candidate| candidate.name == output)
        else {
            return;
        };
        let Some(property) = self.displays.outputs[index].props.connector_content_type else {
            return;
        };
        let value = property.value_for(content_type);
        let connector = self.displays.outputs[index].connector;
        let state = &mut self.displays.outputs[index].content_type;
        state.wanted = value;
        if state.written == value
            || !self.active
            || !self.slots.get(index).is_some_and(|slot| slot.modeset_done)
        {
            return;
        }
        let mut request = atomic::AtomicModeReq::new();
        request.add_property(
            connector,
            property.handle,
            property::Value::UnsignedRange(value),
        );
        match self
            .card()
            .atomic_commit(AtomicCommitFlags::TEST_ONLY, request)
        {
            Ok(()) => {
                self.displays.outputs[index].content_type.written = value;
                log::info!("drm: {output} content type -> {content_type:?}");
            }
            Err(error) => log::info!(
                "drm: {output} content type {content_type:?} needs a modeset ({error}); deferred to the next modeset"
            ),
        }
    }

    /// Record the transform the compositor applies to each output
    /// (ADR-0273). Outputs absent from `transforms` keep `Normal`.
    pub fn set_output_transforms(
        &mut self,
        transforms: &std::collections::HashMap<String, tessera_primitives::Transform>,
    ) {
        for output in &mut self.displays.outputs {
            output.transform = transforms
                .get(&output.name)
                .copied()
                .unwrap_or(tessera_primitives::Transform::Normal);
        }
    }

    /// Request adaptive sync on or off for one output (ADR-0272). A change is
    /// proven with a CRTC-only `TEST_ONLY` before any commit carries it; a
    /// refusal leaves the accepted value in place. Returns whether VRR is
    /// now accepted as enabled.
    pub fn set_output_vrr(&mut self, output: &str, enabled: bool) -> bool {
        let Some(index) = self
            .displays
            .outputs
            .iter()
            .position(|candidate| candidate.name == output)
        else {
            return false;
        };
        let Some(vrr_enabled) = self.displays.outputs[index].props.crtc_vrr_enabled else {
            return false;
        };
        let crtc = self.displays.outputs[index].crtc;
        if !self.displays.outputs[index].vrr.request(enabled) || !self.active {
            return self.displays.outputs[index].vrr.written;
        }
        let mut request = atomic::AtomicModeReq::new();
        request.add_property(
            crtc,
            vrr_enabled,
            property::Value::UnsignedRange(u64::from(enabled)),
        );
        match self
            .card()
            .atomic_commit(AtomicCommitFlags::TEST_ONLY, request)
        {
            Ok(()) => {
                self.displays.outputs[index].vrr.written = enabled;
                log::info!(
                    "drm: {output} adaptive sync {}",
                    if enabled { "enabled" } else { "disabled" }
                );
            }
            Err(error) => {
                log::warn!("drm: {output} refused adaptive sync change to {enabled}: {error}");
            }
        }
        self.displays.outputs[index].vrr.written
    }

    /// Validate one overlay output layer against the complete current plane
    /// set with a single atomic `TEST_ONLY` request. No pixels change and no
    /// page flip is armed; the imported client buffer is released before
    /// returning.
    pub fn probe_overlay(&mut self, layer: &crate::host::OverlayLayer<'_>) -> Result<(), DrmError> {
        if !self.active || !self.render_ready || !self.outputs_powered {
            return Err(DrmError::Inactive);
        }
        if self.pending_resize.is_some() {
            return Err(DrmError::Reconfigured);
        }
        if !self.slots.iter().all(|slot| {
            matches!(slot.source, Some(PrimaryPlaneSource::Composited)) && slot.current.is_some()
        }) {
            return Err(DrmError::ScanoutUnsupported);
        }
        let format = DrmFourcc::try_from(layer.surface.drm_format)
            .map_err(|_| DrmError::ScanoutUnsupported)?;
        let modifier = DrmModifier::from(layer.surface.modifier);
        let output_index = self
            .displays
            .outputs
            .iter()
            .position(|output| output.name == layer.output)
            .ok_or(DrmError::ScanoutUnsupported)?;
        let (width, height) = self.displays.outputs[output_index].mode.size();
        let (sw, sh) = (layer.surface.width, layer.surface.height);
        if sw <= 0
            || sh <= 0
            || layer.target.size.w <= 0
            || layer.target.size.h <= 0
            || layer.target.origin.x < 0
            || layer.target.origin.y < 0
            || layer.target.origin.x.saturating_add(layer.target.size.w) > width as i32
            || layer.target.origin.y.saturating_add(layer.target.size.h) > height as i32
        {
            return Err(DrmError::ScanoutUnsupported);
        }
        // The plane samples this buffer rectangle onto `target`, scaling when
        // their sizes differ (ADR-0270). An inexpressible mapping is refused
        // before any import.
        let source = layer
            .surface
            .geometry
            .scanout_source(sw, sh)
            .ok_or(DrmError::ScanoutUnsupported)?;
        let plane_index = self.displays.outputs[output_index]
            .planes
            .overlay
            .discovered
            .iter()
            .position(|plane| {
                plane.supports(layer.surface.drm_format, layer.surface.modifier)
                    && plane.supports_zpos(layer.zpos)
                    && (layer.surface.acquire_fence < 0 || plane.props.in_fence_fd.is_some())
            })
            .ok_or(DrmError::ScanoutUnsupported)?;
        if layer.surface.fd < 0 {
            return Err(DrmError::ScanoutUnsupported);
        }
        let borrowed_fd = unsafe { BorrowedFd::borrow_raw(layer.surface.fd) };
        let dup_fence = if layer.surface.acquire_fence >= 0 {
            unsafe { BorrowedFd::borrow_raw(layer.surface.acquire_fence) }
                .try_clone_to_owned()
                .map(Some)
                .map_err(|_| DrmError::ScanoutUnsupported)?
        } else {
            None
        };
        let scanout = self.import_scanout_client(
            borrowed_fd,
            ClientScanoutDesc {
                width: sw as u32,
                height: sh as u32,
                stride: layer.surface.stride,
                offset: layer.surface.offset,
                extra_planes: layer.surface.extra_planes,
                format,
                modifier,
            },
            dup_fence,
        )?;
        let result = (|| {
            let output = &self.displays.outputs[output_index];
            let primary = &output.planes.primary;
            let current = self.slots[output_index]
                .current
                .as_ref()
                .ok_or(DrmError::ScanoutUnsupported)?;
            let plane = &output.planes.overlay.discovered[plane_index];
            let mut request = atomic::AtomicModeReq::new();
            add_cursor_plane_to_commit(
                &mut request,
                output,
                self.cursor_state.as_ref(),
                &self.cursor_buffers,
            );
            request.add_property(
                primary.handle,
                primary.props.fb_id,
                property::Value::Framebuffer(Some(current.framebuffer)),
            );
            request.add_property(
                primary.handle,
                primary.props.crtc_id,
                property::Value::CRTC(Some(output.crtc)),
            );
            let PrimaryPlaneGeometry {
                src: (source_x, source_y, source_width, source_height),
                dst: (destination_x, destination_y, destination_width, destination_height),
            } = primary_plane_geometry(
                (u32::from(width), u32::from(height)),
                (output.x, output.y),
                output.source_size,
                output.destination,
                self.slots[output_index].geometry,
            );
            request.add_property(
                primary.handle,
                primary.props.src_x,
                property::Value::UnsignedRange((source_x as u64) << 16),
            );
            request.add_property(
                primary.handle,
                primary.props.src_y,
                property::Value::UnsignedRange((source_y as u64) << 16),
            );
            request.add_property(
                primary.handle,
                primary.props.src_w,
                property::Value::UnsignedRange((source_width as u64) << 16),
            );
            request.add_property(
                primary.handle,
                primary.props.src_h,
                property::Value::UnsignedRange((source_height as u64) << 16),
            );
            request.add_property(
                primary.handle,
                primary.props.crtc_x,
                property::Value::SignedRange(i64::from(destination_x)),
            );
            request.add_property(
                primary.handle,
                primary.props.crtc_y,
                property::Value::SignedRange(i64::from(destination_y)),
            );
            request.add_property(
                primary.handle,
                primary.props.crtc_w,
                property::Value::UnsignedRange(u64::from(destination_width)),
            );
            request.add_property(
                primary.handle,
                primary.props.crtc_h,
                property::Value::UnsignedRange(u64::from(destination_height)),
            );
            if let Some(clips) = primary.props.fb_damage_clips {
                request.add_property(primary.handle, clips, property::Value::Blob(0));
            }
            add_overlay_plane_to_commit(
                &mut request,
                output,
                plane,
                scanout.framebuffer,
                scanout.acquire_fence.as_ref(),
                source,
                layer.target,
                layer.zpos,
            );
            let mut flags = AtomicCommitFlags::TEST_ONLY;
            if !self.slots[output_index].modeset_done {
                flags |= AtomicCommitFlags::ALLOW_MODESET;
            }
            self.card()
                .atomic_commit(flags, request)
                .map_err(commit_error)
        })();
        self.release_scanout(scanout);
        result
    }

    fn import_overlay_scanout(
        &mut self,
        layer: &crate::host::OverlayLayer<'_>,
    ) -> Result<OverlayScanout, DrmError> {
        if self
            .displays
            .outputs
            .iter()
            .any(|output| output.role.is_mirror())
        {
            // Overlay content bypasses the shared composite, so a mirror
            // would not contain it. Mirrors disable overlay offload.
            return Err(DrmError::ScanoutUnsupported);
        }
        let format = DrmFourcc::try_from(layer.surface.drm_format)
            .map_err(|_| DrmError::ScanoutUnsupported)?;
        let modifier = DrmModifier::from(layer.surface.modifier);
        let output_index = self
            .displays
            .outputs
            .iter()
            .position(|output| output.name == layer.output)
            .ok_or(DrmError::ScanoutUnsupported)?;
        // The two bypasses are gated separately (ADR-0286): an overlay goes
        // *above* Primary and changes what the desktop looks like, so it stays
        // behind the hardware-validation policy; an underlay goes *below*
        // Primary behind a hole and leaves every composited pixel intact, so it
        // is admitted by its own policy. Checking only the overlay policy here
        // made an enabled underlay policy unreachable — the planner would offer
        // a hole-punched plane and every commit would be refused.
        if !self.displays.outputs[output_index]
            .planes
            .overlay
            .admits(layer.underlay)
        {
            return Err(DrmError::ScanoutUnsupported);
        }
        let (width, height) = self.displays.outputs[output_index].mode.size();
        let (sw, sh) = (layer.surface.width, layer.surface.height);
        if sw <= 0
            || sh <= 0
            || layer.target.size.w <= 0
            || layer.target.size.h <= 0
            || layer.target.origin.x < 0
            || layer.target.origin.y < 0
            || layer.target.origin.x.saturating_add(layer.target.size.w) > width as i32
            || layer.target.origin.y.saturating_add(layer.target.size.h) > height as i32
        {
            return Err(DrmError::ScanoutUnsupported);
        }
        // The plane samples this buffer rectangle onto `target`, scaling when
        // their sizes differ (ADR-0270). An inexpressible mapping is refused
        // before any import.
        let source = layer
            .surface
            .geometry
            .scanout_source(sw, sh)
            .ok_or(DrmError::ScanoutUnsupported)?;
        if layer.underlay && layer.zpos.is_none() {
            return Err(DrmError::ScanoutUnsupported);
        }
        let plane = self.displays.outputs[output_index]
            .planes
            .overlay
            .discovered
            .iter()
            .find(|plane| {
                plane.supports(layer.surface.drm_format, layer.surface.modifier)
                    && plane.supports_zpos(layer.zpos)
                    && (layer.surface.acquire_fence < 0 || plane.props.in_fence_fd.is_some())
            })
            .ok_or(DrmError::ScanoutUnsupported)?;
        if layer.surface.fd < 0 {
            return Err(DrmError::ScanoutUnsupported);
        }
        let plane_handle = plane.handle;
        let borrowed_fd = unsafe { BorrowedFd::borrow_raw(layer.surface.fd) };
        let dup_fence = if layer.surface.acquire_fence >= 0 {
            unsafe { BorrowedFd::borrow_raw(layer.surface.acquire_fence) }
                .try_clone_to_owned()
                .map(Some)
                .map_err(|_| DrmError::ScanoutUnsupported)?
        } else {
            None
        };
        let scanout = self.import_scanout_client(
            borrowed_fd,
            ClientScanoutDesc {
                width: sw as u32,
                height: sh as u32,
                stride: layer.surface.stride,
                offset: layer.surface.offset,
                extra_planes: layer.surface.extra_planes,
                format,
                modifier,
            },
            dup_fence,
        )?;
        Ok(OverlayScanout {
            framebuffer: scanout.framebuffer,
            gem: scanout.gem,
            extra_gems: scanout.extra_gems,
            acquire_fence: scanout.acquire_fence,
            ownership: scanout.ownership,
            output: layer.output.to_owned(),
            plane: plane_handle,
            source,
            target: layer.target,
            zpos: layer.zpos,
            underlay: layer.underlay,
            primary_zpos: layer.primary_zpos,
        })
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
        let mut merged_fences: Vec<OwnedFd> = Vec::new();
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
            fence.append_to(&mut merged_fences);
        }
        if local_targets.is_empty() {
            return Ok(crate::sync::merge_live_sync_fences(merged_fences));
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
        for (&index, target) in indices.iter().zip(targets) {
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
        local_fence.append_to(&mut merged_fences);
        Ok(crate::sync::merge_live_sync_fences(merged_fences))
    }

    /// Zero-GPU-composite steady-state overlay update (ADR-0268).
    ///
    /// Replaces the framebuffer on an already-active KMS overlay plane without
    /// acquiring a Vulkan frame or rewriting the Primary plane. Activation,
    /// deactivation, geometry/plane changes, and Primary-damaged frames must
    /// continue to flow through [`Self::present_render_targets_with_overlay`]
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

        self.cursor_plane_active = self.cursor_state.is_some();
        if self.cursor_plane_active {
            self.hardware_cursor_failures = 0;
        }
        overlay_scanout.acquire_fence = None;
        let slot = &mut self.slots[output_index];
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
        self.wait_for_flip(Duration::from_secs(1))?;
        Ok(CompletionFence::Signaled)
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
        // already guarantees that `CompletionFence::Signaled` is only returned
        // after the flip has landed (e.g. via `wait_for_flip` on drivers
        // lacking `OUT_FENCE_PTR`).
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

    /// Wait until the most recently queued atomic commit has generated a
    /// page-flip event for every active CRTC. Session-lock uses this barrier
    /// before telling the locker that the secure frame is visible.
    pub fn wait_presented(&mut self) -> Result<(), DrmError> {
        if self.pending_flips.is_empty() {
            return Ok(());
        }
        self.wait_for_flip(Duration::from_secs(1))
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

    pub(super) fn import_scanout(
        &mut self,
        dmabuf: optics_gfx::SurfaceDmabuf,
    ) -> Result<PrimaryScanout, DrmError> {
        self.import_scanout_with_epoch(dmabuf, self.composite_fb_epoch)
    }

    /// Import a composited scanout image under an explicit cache epoch.
    ///
    /// Composer-owned mirror targets are separate gfx rings whose slot
    /// numbers overlap the union surface's slots. A distinct epoch keeps
    /// their framebuffer cache entries from invalidating the union image.
    fn import_scanout_with_epoch(
        &mut self,
        dmabuf: optics_gfx::SurfaceDmabuf,
        epoch: u64,
    ) -> Result<PrimaryScanout, DrmError> {
        self.import_scanout_with_epoch_and_format(dmabuf, epoch, None)
    }

    fn import_scanout_with_epoch_and_format(
        &mut self,
        dmabuf: optics_gfx::SurfaceDmabuf,
        epoch: u64,
        format_override: Option<DrmFourcc>,
    ) -> Result<PrimaryScanout, DrmError> {
        let modifier = DrmModifier::from(dmabuf.modifier);
        let format = format_override.unwrap_or(self.displays.format);
        let identity = match dmabuf_identity(dmabuf.fd.as_fd()) {
            Ok(identity) => Some(identity),
            Err(error) => {
                // Identity is an optimization prerequisite, not a presentation
                // prerequisite. Fall back to one-shot ownership instead of
                // rejecting an otherwise valid frame.
                log::warn!(
                    "drm: cannot identify compositor dma-buf; disabling framebuffer reuse for this frame: {error}"
                );
                None
            }
        };

        let key = identity.map(|identity| CompositeFbKey {
            epoch,
            slot: dmabuf.slot,
            identity,
            width: dmabuf.width,
            height: dmabuf.height,
            stride: dmabuf.stride,
            fourcc: format as u32,
            modifier: dmabuf.modifier,
        });

        if let Some(key) = key {
            // A slot is expected to keep one backing object for the life of a
            // gfx surface. If it changes, retire the former entry rather than
            // trusting slot alone; current/retiring references defer cleanup.
            for (cached_key, entry) in &mut self.composite_fb_cache {
                if composite_fb_slot_conflicts(*cached_key, key) {
                    entry.reusable = false;
                }
            }
            self.reap_composite_fb_cache();

            if let Some(entry) = self.composite_fb_cache.get_mut(&key) {
                entry.reusable = true;
                entry.users = entry
                    .users
                    .checked_add(1)
                    .expect("scanout cache user overflow");
                return Ok(PrimaryScanout {
                    framebuffer: entry.framebuffer,
                    gem: entry.gem,
                    extra_gems: [None; 3],
                    slot: dmabuf.slot,
                    acquire_fence: dmabuf.acquire_fence,
                    ownership: PrimaryScanoutOwnership::Cached(key),
                    lease: None,
                });
            }

            let (framebuffer, gem) = self.import_composite_framebuffer(
                dmabuf.fd.as_fd(),
                dmabuf.width,
                dmabuf.height,
                dmabuf.stride,
                modifier,
                format,
            )?;
            self.composite_fb_cache.insert(
                key,
                CachedCompositeFb {
                    framebuffer,
                    gem,
                    users: 1,
                    reusable: true,
                },
            );
            Ok(PrimaryScanout {
                framebuffer,
                gem,
                extra_gems: [None; 3],
                slot: dmabuf.slot,
                acquire_fence: dmabuf.acquire_fence,
                ownership: PrimaryScanoutOwnership::Cached(key),
                lease: None,
            })
        } else {
            let (framebuffer, gem) = self.import_composite_framebuffer(
                dmabuf.fd.as_fd(),
                dmabuf.width,
                dmabuf.height,
                dmabuf.stride,
                modifier,
                format,
            )?;
            Ok(PrimaryScanout {
                framebuffer,
                gem,
                extra_gems: [None; 3],
                slot: dmabuf.slot,
                acquire_fence: dmabuf.acquire_fence,
                ownership: PrimaryScanoutOwnership::TransientCompositor,
                lease: None,
            })
        }
    }

    /// CTA-861.3 static metadata type 1 for an HDR BT.2020 PQ output, as
    /// `struct hdr_output_metadata` (linux/hdmi.h): metadata_type 1, EOTF
    /// ST 2084, BT.2020 primaries, D65 white, and per-output mastering/CLL/FALL
    /// luminances derived from the panel's EDID capabilities and configured
    /// `sdr_white_nits` (falling back to 1000 / 0.005 / 400 cd/m²).
    pub(super) fn hdr_output_metadata_bytes(
        color_caps: &tessera_primitives::edid::EdidColorCapabilities,
        sdr_white_nits: Option<f32>,
    ) -> [u8; 32] {
        hdr_output_metadata_bytes_for(color_caps, sdr_white_nits)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn commit_scanout(
        &mut self,
        scanouts: &mut [Option<PrimaryScanout>],
        targets: &[usize],
        damage: Option<&[tessera_primitives::Rect]>,
        source: PrimaryPlaneSource,
        geometry: PrimaryScanoutGeometry,
        allow_async: bool,
        overlays: &[crate::host::OverlayLayer<'_>],
    ) -> Result<CompletionFence, DrmError> {
        let mut overlay_indices = Vec::with_capacity(overlays.len());
        for layer in overlays {
            let Some(index) = self.slot_index_for_connector(layer.output) else {
                self.release_scanout_options(scanouts);
                return Err(DrmError::ScanoutUnsupported);
            };
            overlay_indices.push(index);
        }
        if !overlays_commit_allowed(source, &overlay_indices, targets) {
            self.release_scanout_options(scanouts);
            return Err(DrmError::ScanoutUnsupported);
        }
        let all_planes_support_in_fence = targets.iter().all(|&index| {
            self.displays.outputs[index]
                .planes
                .primary
                .props
                .in_fence_fd
                .is_some()
        });
        for &index in targets {
            let Some(scanout) = scanouts[index].as_ref() else {
                self.release_scanout_options(scanouts);
                return Err(DrmError::ScanoutUnsupported);
            };
            if !scanout.ownership.matches_source(source) {
                // Source and lifetime are one contract. Reject a mismatched
                // future caller before it can request client release fences for
                // a compositor image or omit them for a client buffer.
                self.release_scanout_options(scanouts);
                return Err(DrmError::ScanoutUnsupported);
            }
            if !scanout_acquire_fence_supported(
                scanout.acquire_fence.is_some(),
                all_planes_support_in_fence,
            ) {
                self.release_scanout_options(scanouts);
                return Err(DrmError::ScanoutUnsupported);
            }
        }
        let mut overlay_scanouts: Vec<Option<OverlayScanout>> =
            (0..self.displays.outputs.len()).map(|_| None).collect();
        for (&index, layer) in overlay_indices.iter().zip(overlays) {
            match self.import_overlay_scanout(layer) {
                Ok(imported) => {
                    overlay_scanouts[index] = Some(imported);
                }
                Err(error) => {
                    for imported in overlay_scanouts.into_iter().flatten() {
                        self.release_overlay_scanout(imported);
                    }
                    self.release_scanout_options(scanouts);
                    return Err(error);
                }
            }
        }
        let overlay_transition = targets.iter().any(|&index| {
            overlay_scanouts[index].is_some() || self.slots[index].current_overlay.is_some()
        });
        let mut request = atomic::AtomicModeReq::new();
        // Per-commit FB_DAMAGE_CLIPS blobs, destroyed once the commit ioctl
        // has run (the kernel references the blob, it does not borrow ours).
        let mut damage_blobs: Vec<u64> = Vec::new();
        let leaving_direct_client = targets.iter().any(|&index| {
            self.slots[index].current.as_ref().is_some_and(|scanout| {
                scanout
                    .ownership
                    .matches_source(PrimaryPlaneSource::DirectClient)
            })
        });
        let needs_kms_fence =
            source.needs_kms_completion_fence() || overlay_transition || leaving_direct_client;
        let out_fence_targets: Vec<(usize, crtc::Handle, property::Handle)> = if needs_kms_fence {
            targets
                .iter()
                .map(|&index| {
                    let output = &self.displays.outputs[index];
                    output
                        .props
                        .crtc_out_fence_ptr
                        .map(|prop| (index, output.crtc, prop))
                })
                .collect::<Option<Vec<_>>>()
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let use_out_fences = !out_fence_targets.is_empty();
        let mut out_fence_fds = vec![-1_i32; self.displays.outputs.len()];
        for &output_index in targets {
            let output = &self.displays.outputs[output_index];
            let Some(scanout) = scanouts[output_index].as_ref() else {
                self.release_scanout_options(scanouts);
                return Err(DrmError::ScanoutUnsupported);
            };
            let acquire_fd = scanout
                .acquire_fence
                .as_ref()
                .map(AsRawFd::as_raw_fd)
                .unwrap_or(-1);
            let props = output.props;
            let primary = &output.planes.primary;
            let plane_props = primary.props;
            let (mode_w, mode_h) = output.mode.size();
            let PrimaryPlaneGeometry {
                src: (source_x, source_y, source_width, source_height),
                dst: (destination_x, destination_y, destination_width, destination_height),
            } = primary_plane_geometry(
                (u32::from(mode_w), u32::from(mode_h)),
                (output.x, output.y),
                output.source_size,
                output.destination,
                geometry,
            );
            add_cursor_plane_to_commit(
                &mut request,
                output,
                self.cursor_state.as_ref(),
                &self.cursor_buffers,
            );
            request.add_property(
                output.connector,
                props.connector_crtc_id,
                property::Value::CRTC(Some(output.crtc)),
            );
            if !self.slots[output_index].modeset_done
                && let Some(link_status) = props.connector_link_status
            {
                // DRM_MODE_LINK_STATUS_GOOD (0): required on the modeset
                // commit that retrains a connector after a `Bad` link uevent.
                request.add_property(
                    output.connector,
                    link_status,
                    property::Value::UnsignedRange(0),
                );
            }
            request.add_property(output.crtc, props.crtc_mode_id, output.mode_blob);
            request.add_property(
                output.crtc,
                props.crtc_active,
                property::Value::Boolean(true),
            );
            // Color pipeline signaling. These connector properties are
            // sticky, so every commit sets them explicitly: an SDR commit
            // after HDR must reset Colorspace and clear the HDR metadata.
            // A mode-sized target, or a direct client buffer (which the
            // planner admits only in its output's encoding), carries the
            // output's own pipeline; the union framebuffer carries the
            // session floor (ADR-0274).
            let signaled_mode = if geometry == PrimaryScanoutGeometry::ModeSizedTarget
                || source == PrimaryPlaneSource::DirectClient
            {
                output.color_mode
            } else {
                self.displays.color_mode
            };
            if let Some((colorspace, default_value, bt2020_value)) =
                output.props.connector_colorspace
            {
                let value = match signaled_mode {
                    DisplayColorMode::Hdr => bt2020_value,
                    DisplayColorMode::Sdr | DisplayColorMode::SdrDeepColor => default_value,
                };
                // The harvested enum value travels as a raw u64; the kernel
                // compares values, not the drm-rs variant.
                request.add_property(
                    output.connector,
                    colorspace,
                    property::Value::UnsignedRange(value),
                );
            }
            if let Some(hdr_metadata) = output.props.connector_hdr_metadata {
                let value = match signaled_mode {
                    DisplayColorMode::Hdr => output
                        .hdr_metadata_blob
                        .as_ref()
                        .map(|(value, _)| *value)
                        .unwrap_or(property::Value::Blob(0)),
                    DisplayColorMode::Sdr | DisplayColorMode::SdrDeepColor => {
                        property::Value::Blob(0)
                    }
                };
                request.add_property(output.connector, hdr_metadata, value);
            }
            if let Some(content_type) = output.props.connector_content_type {
                // Restate the accepted value; only a modeset commit may carry
                // a value no TEST_ONLY has proven (ADR-0271).
                request.add_property(
                    output.connector,
                    content_type.handle,
                    property::Value::UnsignedRange(
                        output
                            .content_type
                            .commit_value(targets_need_modeset(&self.slots, targets)),
                    ),
                );
            }
            if let Some(vrr_enabled) = output.props.crtc_vrr_enabled {
                // Only a TEST_ONLY-proven value is ever committed (ADR-0272).
                request.add_property(
                    output.crtc,
                    vrr_enabled,
                    property::Value::UnsignedRange(output.vrr.commit_value()),
                );
            }
            if let Some(max_bpc) = output.props.connector_max_bpc {
                let bpc = match signaled_mode {
                    DisplayColorMode::Sdr => 8,
                    DisplayColorMode::SdrDeepColor | DisplayColorMode::Hdr => 10,
                };
                request.add_property(
                    output.connector,
                    max_bpc,
                    property::Value::UnsignedRange(bpc),
                );
            }
            request.add_property(
                primary.handle,
                plane_props.fb_id,
                property::Value::Framebuffer(Some(scanout.framebuffer)),
            );
            request.add_property(
                primary.handle,
                plane_props.crtc_id,
                property::Value::CRTC(Some(output.crtc)),
            );
            request.add_property(
                primary.handle,
                plane_props.src_x,
                property::Value::UnsignedRange((source_x as u64) << 16),
            );
            request.add_property(
                primary.handle,
                plane_props.src_y,
                property::Value::UnsignedRange((source_y as u64) << 16),
            );
            request.add_property(
                primary.handle,
                plane_props.src_w,
                property::Value::UnsignedRange((source_width as u64) << 16),
            );
            request.add_property(
                primary.handle,
                plane_props.src_h,
                property::Value::UnsignedRange((source_height as u64) << 16),
            );
            request.add_property(
                primary.handle,
                plane_props.crtc_x,
                property::Value::SignedRange(i64::from(destination_x)),
            );
            request.add_property(
                primary.handle,
                plane_props.crtc_y,
                property::Value::SignedRange(i64::from(destination_y)),
            );
            request.add_property(
                primary.handle,
                plane_props.crtc_w,
                property::Value::UnsignedRange(u64::from(destination_width)),
            );
            request.add_property(
                primary.handle,
                plane_props.crtc_h,
                property::Value::UnsignedRange(u64::from(destination_height)),
            );
            if let Some(in_fence) = plane_props.in_fence_fd {
                request.add_property(
                    primary.handle,
                    in_fence,
                    property::Value::SignedRange(acquire_fd as i64),
                );
            }
            let output_underlay = overlay_scanouts[output_index]
                .as_ref()
                .filter(|overlay| overlay.underlay);
            if let Some((blend_prop, premultiplied, none)) = plane_props.pixel_blend_mode {
                // Enable premultiplied alpha blending on Primary only while a
                // proven underlay sits beneath it; otherwise restore opaque
                // ("None") blending (ADR-0277, `[INV-ARCH-172]`).
                let value = if output_underlay.is_some() {
                    premultiplied
                } else {
                    none
                };
                request.add_property(
                    primary.handle,
                    blend_prop,
                    property::Value::UnsignedRange(value),
                );
            }
            if let Some(zpos_prop) = plane_props.zpos {
                let target_zpos = output_underlay
                    .and_then(|overlay| overlay.primary_zpos.map(u64::from))
                    .or(primary.default_zpos);
                if let Some(zpos) = target_zpos {
                    request.add_property(
                        primary.handle,
                        zpos_prop,
                        property::Value::UnsignedRange(zpos),
                    );
                }
            }
            // Damage hint for PSR-style scanout: every commit sets the
            // property explicitly so no stale clip can linger regardless of
            // kernel stickiness. An untouched output gets blob 0 (NULL: "no
            // damage information", which drivers must read as full damage),
            // never an empty clip list.
            if let Some(clips_prop) = plane_props.fb_damage_clips {
                let (w32, h32) = (source_width, source_height);
                let clips = damage_clip_for_output(damage, source_x, source_y, w32, h32);
                let full = [
                    source_x as i32,
                    source_y as i32,
                    (source_x + w32) as i32,
                    (source_y + h32) as i32,
                ];
                let full_blob = primary.full_damage_blob.as_ref().map(|(value, _)| *value);
                // An empty clip list means the output is untouched: a NULL
                // (zero) hint, which KMS reads as "no damage information".
                // A single clip equal to the whole output reuses the
                // pre-allocated full-damage blob. Otherwise build a blob from
                // every clip so disjoint regions stay separate for PSR2.
                let value = if clips.is_empty() {
                    property::Value::Blob(0)
                } else if clips.len() == 1
                    && clips[0] == full
                    && let Some(value) = full_blob
                {
                    value
                } else {
                    match self.card().create_property_blob(&clips[..]) {
                        Ok(value @ property::Value::Blob(id)) => {
                            damage_blobs.push(id);
                            value
                        }
                        // Fall back to "no damage information"
                        // (conservative full) if the blob cannot be
                        // allocated: a missing or NULL hint is always
                        // safe, a wrong one is not.
                        _ => full_blob.unwrap_or(property::Value::Blob(0)),
                    }
                };
                request.add_property(primary.handle, clips_prop, value);
            }
            let slot_has_overlay = self.slots[output_index].current_overlay.is_some();
            let slot_gets_overlay = overlay_scanouts[output_index].is_some();
            if slot_has_overlay || slot_gets_overlay {
                for overlay_plane in &output.planes.overlay.discovered {
                    let overlay = overlay_scanouts[output_index]
                        .as_ref()
                        .filter(|overlay| overlay.plane == overlay_plane.handle);
                    if let Some(overlay) = overlay {
                        add_overlay_plane_to_commit(
                            &mut request,
                            output,
                            overlay_plane,
                            overlay.framebuffer,
                            overlay.acquire_fence.as_ref(),
                            overlay.source,
                            overlay.target,
                            overlay.zpos,
                        );
                    } else {
                        request.add_property(
                            overlay_plane.handle,
                            overlay_plane.props.fb_id,
                            property::Value::Framebuffer(None),
                        );
                        request.add_property(
                            overlay_plane.handle,
                            overlay_plane.props.crtc_id,
                            property::Value::CRTC(None),
                        );
                    }
                }
            }
        }
        let needs_modeset = targets_need_modeset(&self.slots, targets);
        let mut flags = AtomicCommitFlags::NONBLOCK | AtomicCommitFlags::PAGE_FLIP_EVENT;
        if needs_modeset {
            flags |= AtomicCommitFlags::ALLOW_MODESET;
        }
        if needs_modeset || overlay_transition {
            // The kernel rejects TEST_ONLY | PAGE_FLIP_EVENT with EINVAL, so
            // this preflight cannot be merged with the real commit below.
            let mut test_flags = AtomicCommitFlags::TEST_ONLY;
            if needs_modeset {
                test_flags |= AtomicCommitFlags::ALLOW_MODESET;
            }
            if let Err(error) = self.card().atomic_commit(test_flags, request.clone()) {
                close_raw_fences(&mut out_fence_fds);
                for blob in damage_blobs {
                    let _ = self.card().destroy_property_blob(blob);
                }
                for overlay in overlay_scanouts.into_iter().flatten() {
                    self.release_overlay_scanout(overlay);
                }
                let cursor_rejected = !commit_error_is_transient(&error)
                    && (self.cursor_state.is_some() || self.cursor_plane_active);
                if cursor_rejected {
                    log::warn!(
                        "drm: cursor-plane TEST_ONLY commit rejected ({error}); disabling hardware cursor"
                    );
                    self.disable_hardware_cursor();
                    self.release_scanout_options(scanouts);
                    return Err(DrmError::CursorFallback);
                }
                self.release_scanout_options(scanouts);
                return Err(self.commit_error(error));
            }
        }
        // OUT_FENCE_PTR is an execution result, not part of mode validation.
        // Add it only after TEST_ONLY so the preflight never allocates or
        // mutates sync-file storage.
        for &(output_index, crtc_handle, prop_handle) in &out_fence_targets {
            let pointer = (&mut out_fence_fds[output_index] as *mut i32) as usize as u64;
            request.add_property(
                crtc_handle,
                prop_handle,
                property::Value::UnsignedRange(pointer),
            );
        }
        let can_async = allow_async && self.atomic_async_page_flip && !needs_modeset;
        let commit_result = if can_async {
            let async_flags = flags | AtomicCommitFlags::PAGE_FLIP_ASYNC;
            match self.card().atomic_commit(async_flags, request.clone()) {
                Ok(()) => Ok(()),
                Err(error) => {
                    log::warn!(
                        "drm: atomic async page flip rejected ({error}); falling back to synchronized flip"
                    );
                    self.card().atomic_commit(flags, request)
                }
            }
        } else {
            self.card().atomic_commit(flags, request)
        };
        if let Err(error) = commit_result {
            close_raw_fences(&mut out_fence_fds);
            for blob in damage_blobs {
                let _ = self.card().destroy_property_blob(blob);
            }
            for overlay in overlay_scanouts.into_iter().flatten() {
                self.release_overlay_scanout(overlay);
            }
            let cursor_rejected = !commit_error_is_transient(&error)
                && (self.cursor_state.is_some() || self.cursor_plane_active);
            if cursor_rejected {
                log::warn!(
                    "drm: cursor-plane atomic commit rejected ({error}); disabling hardware cursor"
                );
                self.disable_hardware_cursor();
                self.release_scanout_options(scanouts);
                return Err(DrmError::CursorFallback);
            }
            self.release_scanout_options(scanouts);
            return Err(self.commit_error(error));
        }
        for blob in damage_blobs {
            let _ = self.card().destroy_property_blob(blob);
        }
        self.cursor_plane_active = self.cursor_state.is_some();
        if self.cursor_plane_active {
            // A cursor-active commit landed: the plane is healthy again.
            self.hardware_cursor_failures = 0;
        }

        // The ioctl imported the sync_file; userspace retains and closes its
        // descriptor immediately after atomic_commit returns.
        for &index in targets {
            if let Some(scanout) = scanouts[index].as_mut() {
                scanout.acquire_fence = None;
            }
        }
        for &index in targets {
            let Some(scanout) = scanouts[index].take() else {
                continue;
            };
            let slot = &mut self.slots[index];
            if let Some(unretired) = slot.retiring.take() {
                // Only reachable after recover_lost_presentation: the buffer
                // may still be scanned out, so its handles are deliberately
                // leaked rather than freed under live scanout.
                log::warn!(
                    "drm: leaking scanout slot {} framebuffer; its page-flip event was lost",
                    unretired.slot
                );
            }
            slot.retiring = slot.current.take();
            slot.current = Some(scanout);
            slot.source = Some(source);
            slot.geometry = geometry;
            slot.pending = true;
        }
        for &index in targets {
            let mut next_overlay = overlay_scanouts[index].take();
            if let Some(overlay) = next_overlay.as_mut() {
                overlay.acquire_fence = None;
            }
            let slot = &mut self.slots[index];
            if slot.current_overlay.is_some() || next_overlay.is_some() {
                if let Some(unretired) = slot.retiring_overlay.take() {
                    // Mirror the primary-scanout rule: a lost page-flip event leaves
                    // the buffer possibly on screen, so leak it rather than freeing
                    // memory KMS may still scan.
                    log::warn!(
                        "drm: leaking retired overlay scanout on {} (plane {:?}) after a lost page-flip event",
                        unretired.output,
                        unretired.plane
                    );
                }
                slot.retiring_overlay = slot.current_overlay.take();
                slot.current_overlay = next_overlay;
            }
        }
        self.pending_flips.extend(
            targets
                .iter()
                .map(|&index| self.displays.outputs[index].crtc),
        );
        let committed_modeset = targets_need_modeset(&self.slots, targets);
        for &index in targets {
            self.slots[index].modeset_done = true;
            self.displays.outputs[index].link_bad = false;
            if committed_modeset {
                let state = &mut self.displays.outputs[index].content_type;
                state.written = state.wanted;
            }
        }
        let fences = out_fence_fds
            .into_iter()
            .filter(|fd| *fd >= 0)
            // SAFETY: OUT_FENCE_PTR writes fresh owned sync_file descriptors.
            .map(|fd| unsafe { OwnedFd::from_raw_fd(fd) })
            .collect::<Vec<_>>();
        if out_fences_complete(use_out_fences, fences.len(), targets.len()) {
            return Ok(merge_sync_fences(fences));
        }
        if use_out_fences {
            log::warn!(
                "drm: expected {} KMS out-fence(s) for commit targets, kernel returned {}; falling back to flip wait",
                targets.len(),
                fences.len()
            );
        }
        drop(fences);
        if needs_kms_fence {
            // Older KMS drivers lack CRTC OUT_FENCE_PTR (or a driver returned
            // an incomplete fence set). Preserve correct client wl_buffer
            // release semantics by waiting for the page flip before reporting
            // completion (ADR-0250, ADR-0264, `[INV-ARCH-159]`).
            self.wait_for_flip(Duration::from_secs(1))?;
        }
        Ok(CompletionFence::Signaled)
    }

    pub(super) fn wait_for_flip(&mut self, timeout: Duration) -> Result<(), DrmError> {
        let alive = self.pump(Some(timeout), true);
        if !alive {
            return Err(DrmError::FlipTimeout);
        }
        if !self.pending_flips.is_empty() {
            return Err(DrmError::FlipTimeout);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(epoch: u64, slot: u32, inode: u64) -> CompositeFbKey {
        CompositeFbKey {
            epoch,
            slot,
            identity: DmabufIdentity { device: 7, inode },
            width: 3072,
            height: 1920,
            stride: 12_288,
            fourcc: DrmFourcc::Xrgb8888 as u32,
            modifier: u64::from(DrmModifier::Linear),
        }
    }

    #[test]
    fn dmabuf_identity_is_stable_across_duplicated_fds() {
        let first = std::fs::File::open("/dev/null").unwrap();
        let duplicate = first.try_clone().unwrap();
        assert_eq!(
            dmabuf_identity(first.as_fd()).unwrap(),
            dmabuf_identity(duplicate.as_fd()).unwrap()
        );
    }

    /// [INV-ARCH-70]: the shared framebuffer cache (compositor and client)
    /// must evict into a bounded working set. An entry is only reapable once it
    /// is both unreferenced and unreusable, which is what keeps a swapchain
    /// rotation a cache hit while an evicted entry is still in flight.
    #[test]
    fn test_inv_arch_70_scanout_cache_reaps_only_unreferenced_unreusable_entries() {
        assert!(
            !composite_fb_reapable(true, 0),
            "reusable entries must persist"
        );
        assert!(
            !composite_fb_reapable(false, 1),
            "an in-flight reference must pin the entry"
        );
        assert!(!composite_fb_reapable(true, 3));
        assert!(composite_fb_reapable(false, 0));
    }

    /// A client direct-scanout cache key must distinguish any two frames whose
    /// backing layout differs; a partial key would alias two distinct buffers
    /// onto one KMS framebuffer.
    #[test]
    fn client_fb_key_discriminates_layout() {
        let base = ClientFbKey {
            identity: DmabufIdentity {
                device: 7,
                inode: 3,
            },
            width: 1920,
            height: 1080,
            stride: 7680,
            offset: 0,
            extra_layout: [(0, 0); 3],
            fourcc: DrmFourcc::Argb8888 as u32,
            modifier: u64::from(DrmModifier::Linear),
        };
        assert_ne!(base, ClientFbKey { offset: 64, ..base });
        assert_ne!(
            base,
            ClientFbKey {
                stride: 4096,
                ..base
            }
        );
        assert_ne!(
            base,
            ClientFbKey {
                identity: DmabufIdentity {
                    device: 7,
                    inode: 4
                },
                ..base
            }
        );
    }

    #[test]
    fn cache_key_rejects_same_slot_with_new_storage() {
        let original = key(4, 1, 100);
        assert!(!composite_fb_slot_conflicts(original, original));
        assert!(composite_fb_slot_conflicts(original, key(4, 1, 101)));
        assert!(!composite_fb_slot_conflicts(original, key(4, 2, 101)));
        // Epoch invalidation handles old-surface entries globally; a key from
        // another epoch must not evict the candidate slot in the new epoch.
        assert!(!composite_fb_slot_conflicts(original, key(5, 1, 101)));
    }

    #[test]
    fn test_inv_arch_172_opaque_and_alpha_fourcc_of_one_dmabuf_coexist() {
        // Toggling Primary between `XRGB`/`ARGB` for underlay hole-punching must
        // reuse one imported dma-buf with two cached framebuffers instead of
        // reallocating or evicting the other (ADR-0277, `[INV-ARCH-172]`).
        let opaque = key(4, 1, 100);
        let mut alpha = opaque;
        alpha.fourcc = DrmFourcc::Argb8888 as u32;
        assert_ne!(opaque, alpha, "the alpha twin is a distinct cache entry");
        assert!(
            !composite_fb_slot_conflicts(opaque, alpha),
            "XRGB and ARGB of one dma-buf must coexist in the framebuffer cache"
        );
        // A genuinely different slot or storage still conflicts.
        assert!(composite_fb_slot_conflicts(opaque, key(4, 1, 101)));
    }

    #[test]
    fn invalidated_cache_entry_waits_for_last_scanout_reference() {
        assert!(!composite_fb_reapable(true, 0));
        assert!(!composite_fb_reapable(false, 1));
        assert!(composite_fb_reapable(false, 0));
    }

    #[test]
    fn scanout_requires_in_fence_support_only_for_explicit_acquire_fences() {
        // An implicit-sync buffer does not need the optional plane property.
        assert!(scanout_acquire_fence_supported(false, false));
        // An explicit producer fence is safe only when every selected primary
        // plane can import it into the same atomic commit.
        assert!(scanout_acquire_fence_supported(true, true));
        assert!(!scanout_acquire_fence_supported(true, false));
    }
}

const DEFAULT_SDR_WHITE_NITS: f32 = 203.0;
const DEFAULT_HDR_MAX_LUMINANCE_NITS: u16 = 1000;
const DEFAULT_HDR_MIN_LUMINANCE_0001_NITS: u16 = 50; // 0.005 cd/m²
const DEFAULT_HDR_MAX_FALL_NITS: u16 = 400;

/// Resolve target SDR white luminance (cd/m²) for an HDR surface (ADR-0274).
///
/// Named output targets resolve only their own `[[output]]` entry so one
/// display's calibration never leaks onto another; the shared union surface
/// (`output == None`) falls back to the first configured entry.
pub(super) fn sdr_white_nits_for_output(
    configured_color: &HashMap<String, ColorPolicy>,
    output: Option<&str>,
) -> f32 {
    let explicit = match output {
        Some(name) => configured_color
            .get(name)
            .and_then(|policy| policy.sdr_white_nits),
        None => configured_color
            .values()
            .find_map(|policy| policy.sdr_white_nits),
    };
    explicit
        .filter(|nits| nits.is_finite() && *nits > 0.0)
        .unwrap_or(DEFAULT_SDR_WHITE_NITS)
}

/// Build the 32-byte `struct hdr_output_metadata` (CTA-861.3 static metadata
/// type 1, ST 2084 PQ, BT.2020 primaries, D65 white) for a single HDR output
/// from its EDID luminance capabilities and optional `sdr_white_nits`.
pub(super) fn hdr_output_metadata_bytes_for(
    color_caps: &tessera_primitives::edid::EdidColorCapabilities,
    sdr_white_nits: Option<f32>,
) -> [u8; 32] {
    #[repr(C)]
    struct HdrMetadataInfoframe {
        eotf: u8,
        metadata_type: u8,
        display_primaries: [[u16; 2]; 3],
        white_point: [u16; 2],
        max_display_mastering_luminance: u16,
        min_display_mastering_luminance: u16,
        max_cll: u16,
        max_fall: u16,
    }
    #[repr(C)]
    struct HdrOutputMetadata {
        metadata_type: u32,
        hdmi_metadata_type1: HdrMetadataInfoframe,
        _pad: [u8; 2],
    }
    const _: () = assert!(std::mem::size_of::<HdrOutputMetadata>() == 32);
    const fn xy(v_millionths: u32) -> u16 {
        // 0.00002 units => divide millionths by 20 with rounding.
        ((v_millionths + 10) / 20) as u16
    }

    let max_lum = color_caps
        .max_luminance_nits
        .filter(|&nits| nits > 0)
        .unwrap_or(DEFAULT_HDR_MAX_LUMINANCE_NITS);
    let min_lum = color_caps
        .min_luminance_0001_nits
        .unwrap_or(DEFAULT_HDR_MIN_LUMINANCE_0001_NITS);
    let base_fall = color_caps
        .max_fall_nits
        .filter(|&nits| nits > 0)
        .unwrap_or(DEFAULT_HDR_MAX_FALL_NITS)
        .min(max_lum);
    let sdr_white_u16 = sdr_white_nits
        .filter(|nits| nits.is_finite() && *nits > 0.0)
        .map(|nits| nits.round().clamp(1.0, f32::from(u16::MAX)) as u16)
        .unwrap_or(0);
    let max_fall = base_fall.max(sdr_white_u16).min(max_lum);

    let metadata = HdrOutputMetadata {
        metadata_type: 1, // HDMI static metadata type 1
        hdmi_metadata_type1: HdrMetadataInfoframe {
            eotf: 2,          // ST 2084 (PQ)
            metadata_type: 0, // static metadata type 1
            display_primaries: [
                [xy(708_000), xy(292_000)], // BT.2020 R
                [xy(170_000), xy(797_000)], // BT.2020 G
                [xy(131_000), xy(46_000)],  // BT.2020 B
            ],
            white_point: [xy(312_700), xy(329_000)], // D65
            max_display_mastering_luminance: max_lum,
            min_display_mastering_luminance: min_lum,
            max_cll: max_lum,
            max_fall,
        },
        _pad: [0; 2],
    };
    // SAFETY: `HdrOutputMetadata` is `#[repr(C)]`, 32 bytes, all fields
    // initialized (no uninitialized padding: u32 at 0..4, u8+u8 at 4..6,
    // twelve u16 at 6..30, [u8; 2] at 30..32).
    unsafe { std::mem::transmute::<HdrOutputMetadata, [u8; 32]>(metadata) }
}

#[cfg(test)]
mod target_cache_tests {
    use super::target_composite_epoch;

    #[test]
    fn mirror_targets_use_distinct_cache_epochs() {
        assert!(target_composite_epoch("HDMI-A-1") & (1 << 63) != 0);
        assert_ne!(
            target_composite_epoch("HDMI-A-1"),
            target_composite_epoch("DP-1")
        );
        assert_ne!(
            target_composite_epoch("HDMI-A-1"),
            target_composite_epoch("HDMI-A-2")
        );
    }
}
