//! Multi-GPU discovery, deterministic render-device selection, per-output
//! scanout devices, and explicit fenced cross-device presentation (ADR-0276,
//! `[INV-ARCH-173]`).
//!
//! One *render device* composes every scene; every KMS card with connected
//! displays becomes a *scanout device* owning its own DRM fd, planes, atomic
//! commits, and `PresentationGroup` boundary. Buffers reach a foreign scanout
//! device either by proven direct peer import or by an explicit fenced copy
//! into scanout-side linear memory (posted write, never uncached cross-PCIe
//! scanout reads).

use std::collections::{HashMap, HashSet};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::time::Instant;

use drm::Device as _;
use drm::buffer::{Buffer as _, DrmFourcc, DrmModifier};
use drm::control::{
    self, AtomicCommitFlags, Device as _, FbCmd2Flags, atomic, crtc, framebuffer, property,
};

use crate::sync::CompletionFence;

use super::device::{PrimaryScanoutGeometry, targets_need_modeset};
use super::output::{plane_modifiers, select_outputs};
use super::*;

/// Hardware facts gathered for one candidate `/dev/dri/card*` during startup
/// discovery (ADR-0276).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CardDescriptor {
    pub(crate) path: PathBuf,
    pub(crate) dev_id: u64,
    pub(crate) has_active_outputs: bool,
    pub(crate) has_internal_panel: bool,
    pub(crate) boot_vga: bool,
    pub(crate) is_integrated: bool,
}

/// Deterministically select the compositor's single render device (ADR-0276):
///
/// 1. Explicit override (`TESSERA_RENDER_DEVICE` / `TESSERA_DRM_DEVICE`) when
///    present and matching a discovered card.
/// 2. Restrict to cards driving at least one connected output (so a desktop
///    whose monitors are all wired to the dGPU never renders on an unused
///    iGPU).
/// 3. Among active-output cards, prefer the card driving an `Internal` panel,
///    then `boot_vga`, then an integrated GPU, then stable path order —
///    preserving discrete-GPU RTD3 power management on hybrid laptops.
pub(crate) fn select_render_device(
    cards: &[CardDescriptor],
    explicit_override: Option<&Path>,
) -> Option<usize> {
    if cards.is_empty() {
        return None;
    }
    if let Some(override_path) = explicit_override
        && let Some(index) = cards.iter().position(|card| card.path == override_path)
    {
        return Some(index);
    }
    let any_active = cards.iter().any(|card| card.has_active_outputs);
    cards
        .iter()
        .enumerate()
        .filter(|(_, card)| !any_active || card.has_active_outputs)
        .min_by(|(_, a), (_, b)| {
            b.has_internal_panel
                .cmp(&a.has_internal_panel)
                .then_with(|| b.boot_vga.cmp(&a.boot_vga))
                .then_with(|| b.is_integrated.cmp(&a.is_integrated))
                .then_with(|| a.path.cmp(&b.path))
        })
        .map(|(index, _)| index)
}

/// First-iteration foreign-output capability boundaries (ADR-0276).
pub(crate) struct ForeignOutputPolicy;

#[allow(dead_code)]
impl ForeignOutputPolicy {
    /// Direct primary scanout on a foreign output is allowed when the client
    /// buffer imports cleanly on that foreign scanout card under `TEST_ONLY`.
    pub(crate) const fn allows_direct_scanout(_foreign: bool) -> bool {
        true
    }

    /// Overlay and underlay offload stay disabled on foreign outputs in the
    /// first iteration so dual-plane commits never coordinate cross-GPU fences.
    pub(crate) const fn allows_overlay_or_underlay(foreign: bool) -> bool {
        !foreign
    }

    /// A foreign output may be a mirror destination (reusing its cross-device
    /// presentation path).
    pub(crate) const fn allows_mirror_destination(_foreign: bool) -> bool {
        true
    }

    /// A foreign output may not act as a mirror source in the first iteration.
    pub(crate) const fn allows_mirror_source(foreign: bool) -> bool {
        !foreign
    }
}

/// Explicit cross-device buffer transport chosen for a foreign scanout output
/// (ADR-0276).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CrossDeviceTransferMode {
    /// Target dma-buf imported directly on the foreign scanout card with a
    /// mutually supported modifier (typically `LINEAR`).
    DirectPeerImport { modifier: u64 },
    /// Render target copied via an explicit fenced posted write into a linear
    /// staging buffer owned by the foreign scanout card.
    LinearStagingCopy { modifier: u64 },
}

/// Choose the cross-device transport mode for a foreign output (ADR-0276).
///
/// Prefers `DirectPeerImport` when the peer card can import a mutually
/// supported modifier (choosing `LINEAR` first among shared modifiers for
/// cross-vendor compatibility), and otherwise falls back to a fenced
/// `LinearStagingCopy` when the foreign primary plane supports `LINEAR`.
#[allow(dead_code)]
pub(crate) fn select_cross_device_transfer(
    peer_import_ok: bool,
    shared_modifiers: &[u64],
    foreign_supports_linear: bool,
) -> Option<CrossDeviceTransferMode> {
    let linear = u64::from(DrmModifier::Linear);
    if peer_import_ok && !shared_modifiers.is_empty() {
        let modifier = if shared_modifiers.contains(&linear) {
            linear
        } else {
            shared_modifiers[0]
        };
        return Some(CrossDeviceTransferMode::DirectPeerImport { modifier });
    }
    if foreign_supports_linear {
        return Some(CrossDeviceTransferMode::LinearStagingCopy { modifier: linear });
    }
    None
}

/// Read `/sys/class/drm/<card>/device/boot_vga` (`"1"` => boot VGA device).
pub(crate) fn card_is_boot_vga(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let sysfs = PathBuf::from("/sys/class/drm")
        .join(name)
        .join("device/boot_vga");
    std::fs::read_to_string(sysfs)
        .map(|text| text.trim() == "1")
        .unwrap_or(false)
}

/// Best-effort integrated-GPU classification from sysfs vendor/boot_vga facts.
/// Intel (`0x8086`) integrated GPUs and boot-VGA devices rank ahead of
/// secondary discrete GPUs on hybrid laptops.
pub(crate) fn card_is_integrated(path: &Path, boot_vga: bool) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return boot_vga;
    };
    let vendor_path = PathBuf::from("/sys/class/drm")
        .join(name)
        .join("device/vendor");
    let vendor = std::fs::read_to_string(vendor_path)
        .ok()
        .map(|s| s.trim().to_ascii_lowercase());
    // Intel iGPUs and boot-VGA integrated APUs prefer being the compositor's
    // render device when an external dGPU is also present.
    boot_vga || matches!(vendor.as_deref(), Some("0x8086"))
}

/// Read the Linux `dev_t` (`st_rdev`) of an open DRM card fd.
pub(crate) fn card_dev_id(card: &Card) -> u64 {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: valid open fd and aligned output buffer.
    let rc = unsafe { libc::fstat(card.as_fd().as_raw_fd(), stat.as_mut_ptr()) };
    if rc == 0 {
        // SAFETY: `fstat` succeeded and initialized `stat`.
        let st = unsafe { stat.assume_init() };
        st.st_rdev
    } else {
        0
    }
}

/// One linear staging slot owned by a foreign scanout card for posted-write
/// cross-device copies (ADR-0276).
struct StagingSlot {
    dumb: control::dumbbuffer::DumbBuffer,
    framebuffer: framebuffer::Handle,
    size: (u32, u32),
    pitch: u32,
}

/// Bounded ring of scanout-owned linear staging buffers for one foreign output.
pub(crate) struct CrossDeviceStagingRing {
    slots: Vec<StagingSlot>,
    next: usize,
    last_copy_us: u64,
}

impl CrossDeviceStagingRing {
    const RING_LEN: usize = 3;

    fn new() -> Self {
        Self {
            slots: Vec::new(),
            next: 0,
            last_copy_us: 0,
        }
    }

    /// Last measured cross-device copy duration in microseconds for
    /// observability (ADR-0276).
    pub(crate) fn last_copy_us(&self) -> u64 {
        self.last_copy_us
    }

    fn destroy(&mut self, card: &Card) {
        for slot in self.slots.drain(..) {
            let _ = card.destroy_framebuffer(slot.framebuffer);
            let _ = card.destroy_dumb_buffer(slot.dumb);
        }
        self.next = 0;
    }

    fn ensure_ring(
        &mut self,
        card: &Card,
        width: u32,
        height: u32,
        format: DrmFourcc,
    ) -> Result<(), DrmError> {
        if self.slots.len() == Self::RING_LEN && self.slots[0].size == (width, height) {
            return Ok(());
        }
        self.destroy(card);
        for _ in 0..Self::RING_LEN {
            let dumb = card.create_dumb_buffer((width, height), format, 32)?;
            let pitch = dumb.pitch();
            let imported = ImportedBuffer {
                size: (width, height),
                stride: pitch,
                modifier: DrmModifier::Linear,
                format,
                offset: 0,
                gem: dumb.handle(),
                extra_planes: [None; 3],
            };
            let framebuffer = match card.add_planar_framebuffer(&imported, FbCmd2Flags::empty()) {
                Ok(fb) => fb,
                Err(error) => {
                    let _ = card.destroy_dumb_buffer(dumb);
                    self.destroy(card);
                    return Err(error.into());
                }
            };
            self.slots.push(StagingSlot {
                dumb,
                framebuffer,
                size: (width, height),
                pitch,
            });
        }
        Ok(())
    }

    /// Wait on the render export's acquire fence and copy its linear pixels
    /// into the next scanout-owned staging slot via a posted write.
    fn copy_from_linear_dmabuf(
        &mut self,
        card: &Card,
        dmabuf: &optics_gfx::SurfaceDmabuf,
        format: DrmFourcc,
    ) -> Result<framebuffer::Handle, DrmError> {
        if dmabuf.modifier != u64::from(DrmModifier::Linear) {
            return Err(DrmError::ScanoutUnsupported);
        }
        self.ensure_ring(card, dmabuf.width, dmabuf.height, format)?;
        if let Some(fence) = dmabuf
            .acquire_fence
            .as_ref()
            .and_then(|f| f.try_clone().ok())
        {
            let _ = CompletionFence::from_option(Some(fence))
                .wait_all(std::time::Duration::from_millis(500));
        }
        let start = Instant::now();
        let slot_idx = self.next % self.slots.len();
        self.next = self.next.wrapping_add(1);
        let slot = &mut self.slots[slot_idx];
        let src_stride = dmabuf.stride as usize;
        let src_len = src_stride
            .checked_mul(dmabuf.height as usize)
            .ok_or(DrmError::ScanoutUnsupported)?;
        let row_bytes = (dmabuf.width as usize)
            .checked_mul(4)
            .ok_or(DrmError::ScanoutUnsupported)?;
        if row_bytes > src_stride || row_bytes > slot.pitch as usize {
            return Err(DrmError::ScanoutUnsupported);
        }
        // SAFETY: `mmap` maps the exported linear dma-buf read-only for the
        // duration of this copy and is unmapped immediately below.
        let src_ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                src_len,
                libc::PROT_READ,
                libc::MAP_SHARED,
                dmabuf.fd.as_raw_fd(),
                0,
            )
        };
        if src_ptr == libc::MAP_FAILED {
            return Err(DrmError::Io(std::io::Error::last_os_error()));
        }
        let copy_result = (|| -> Result<(), DrmError> {
            let mut dst_map = card.map_dumb_buffer(&mut slot.dumb)?;
            // SAFETY: `src_ptr` is a valid read-only mapping of `src_len` bytes.
            let src_slice = unsafe { std::slice::from_raw_parts(src_ptr.cast::<u8>(), src_len) };
            let dst_pitch = slot.pitch as usize;
            for row in 0..dmabuf.height as usize {
                let src_row = &src_slice[row * src_stride..row * src_stride + row_bytes];
                let dst_row = &mut dst_map[row * dst_pitch..row * dst_pitch + row_bytes];
                for (dst_px, src_px) in dst_row.iter_mut().zip(src_row.iter()) {
                    *dst_px = *src_px;
                }
            }
            Ok(())
        })();
        // SAFETY: `src_ptr` and `src_len` came from the matching `mmap` above.
        unsafe { libc::munmap(src_ptr, src_len) };
        copy_result?;
        self.last_copy_us = start.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
        Ok(slot.framebuffer)
    }
}

/// One secondary KMS scanout card (distinct from the compositor's single
/// render device, ADR-0276). Owns its own DRM fd, planes, atomic state,
/// page-flip tracking, and cross-device transfer state.
pub(crate) struct SecondaryScanoutCard {
    pub(crate) card: Card,
    pub(crate) dev_id: u64,
    pub(crate) displays: DisplaySet,
    pub(crate) slots: Vec<PlaneSlot>,
    pub(crate) pending_flips: HashSet<crtc::Handle>,
    pub(crate) transfer_modes: HashMap<String, CrossDeviceTransferMode>,
    pub(crate) staging_rings: HashMap<String, CrossDeviceStagingRing>,
    pub(crate) cursor_buffers: Vec<CursorBuffer>,
    pub(crate) cursor_state: Option<CursorState>,
}

impl SecondaryScanoutCard {
    pub(crate) fn new(
        card: Card,
        dev_id: u64,
        mut displays: DisplaySet,
        existing_connectors: &HashSet<String>,
    ) -> Self {
        let card_prefix = card
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("gpu")
            .to_owned();
        for output in &mut displays.outputs {
            if existing_connectors.contains(&output.name) {
                output.name = format!("{card_prefix}-{}", output.name);
            }
            output.scanout_dev_id = dev_id;
            output.foreign = true;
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
                geometry: PrimaryScanoutGeometry::ModeSizedTarget,
                pending: false,
                modeset_done: false,
            })
            .collect();
        Self {
            card,
            dev_id,
            displays,
            slots,
            pending_flips: HashSet::new(),
            transfer_modes: HashMap::new(),
            staging_rings: HashMap::new(),
            cursor_buffers: Vec::new(),
            cursor_state: None,
        }
    }

    pub(crate) fn slot_index_for(&self, connector: &str) -> Option<usize> {
        self.displays
            .outputs
            .iter()
            .position(|output| output.name == connector)
    }

    pub(crate) fn output_pending(&self, connector: &str) -> bool {
        self.slot_index_for(connector)
            .and_then(|idx| self.slots.get(idx))
            .is_some_and(|slot| slot.pending)
    }

    pub(crate) fn any_pending(&self) -> bool {
        self.slots.iter().any(|slot| slot.pending)
    }

    pub(crate) fn drain_page_flips(&mut self) {
        let Ok(events) = self.card.receive_events() else {
            return;
        };
        for event in events {
            if let control::Event::PageFlip(flip) = event {
                self.pending_flips.remove(&flip.crtc);
                if let Some(slot) = self.slots.iter_mut().find(|slot| slot.crtc == flip.crtc) {
                    slot.pending = false;
                    if let Some(retiring) = slot.retiring.take() {
                        Self::release_one_shot(&self.card, retiring);
                    }
                }
            }
        }
    }

    fn release_one_shot(card: &Card, scanout: PrimaryScanout) {
        if matches!(
            scanout.ownership,
            PrimaryScanoutOwnership::TransientCompositor | PrimaryScanoutOwnership::TransientClient
        ) {
            let _ = card.destroy_framebuffer(scanout.framebuffer);
            let _ = card.close_buffer(scanout.gem);
            for extra_gem in scanout.extra_gems.into_iter().flatten() {
                let _ = card.close_buffer(extra_gem);
            }
        }
    }

    /// Return `(dev_id, primary_plane_formats)` for `connector` so per-surface
    /// `linux-dmabuf` v4 feedback can advertise a `SCANOUT` tranche targeting
    /// this foreign GPU (ADR-0276).
    pub(crate) fn output_scanout_formats(
        &self,
        connector: &str,
    ) -> Option<(u64, Vec<tessera_primitives::dmabuf::DmabufFormat>)> {
        let output = self
            .displays
            .outputs
            .iter()
            .find(|output| output.name == connector)?;
        let formats = [
            DrmFourcc::Xrgb8888,
            DrmFourcc::Argb8888,
            DrmFourcc::Xbgr8888,
            DrmFourcc::Abgr8888,
            DrmFourcc::Xbgr2101010,
            DrmFourcc::Abgr2101010,
        ]
        .into_iter()
        .filter_map(|fourcc| {
            let modifiers =
                plane_modifiers(&self.card, output.planes.primary.handle, fourcc).ok()?;
            (!modifiers.is_empty()).then_some(tessera_primitives::dmabuf::DmabufFormat {
                fourcc: fourcc as u32,
                modifiers,
            })
        })
        .collect::<Vec<_>>();
        Some((self.dev_id, formats))
    }

    /// Modifiers usable for a render target that will be presented on this
    /// foreign output (prefers `LINEAR` so peer import or linear copy always
    /// works cleanly across GPUs).
    pub(crate) fn foreign_target_modifiers(&self) -> Vec<u64> {
        let linear = u64::from(DrmModifier::Linear);
        if self.displays.modifiers.contains(&linear) {
            vec![linear]
        } else {
            self.displays.modifiers.clone()
        }
    }

    /// Present one render target on a foreign output: tries direct peer import
    /// first (`DirectPeerImport`), and falls back to an explicit fenced linear
    /// staging copy (`LinearStagingCopy`) if the foreign card rejects the peer
    /// buffer (ADR-0276, `[INV-ARCH-173]`).
    pub(crate) fn present_foreign_target(
        &mut self,
        target: crate::host::RenderTargetCommit,
    ) -> Result<CompletionFence, DrmError> {
        let Some(index) = self.slot_index_for(&target.connector) else {
            return Err(DrmError::ScanoutUnsupported);
        };
        if self.slots[index].pending {
            return Err(DrmError::Busy);
        }
        let format = self.displays.format;
        let force_staging = matches!(
            self.transfer_modes.get(&target.connector),
            Some(CrossDeviceTransferMode::LinearStagingCopy { .. })
        );

        // Path 1: Direct peer import of the render target's dma-buf on this card.
        if !force_staging {
            if let Ok(gem) = self.card.prime_fd_to_buffer(target.dmabuf.fd.as_fd()) {
                let imported = ImportedBuffer {
                    size: (target.dmabuf.width, target.dmabuf.height),
                    stride: target.dmabuf.stride,
                    modifier: DrmModifier::from(target.dmabuf.modifier),
                    format,
                    offset: 0,
                    gem,
                    extra_planes: [None; 3],
                };
                let fb_flags = if target.dmabuf.modifier == u64::from(DrmModifier::Invalid) {
                    FbCmd2Flags::empty()
                } else {
                    FbCmd2Flags::MODIFIERS
                };
                if let Ok(framebuffer) = self.card.add_planar_framebuffer(&imported, fb_flags) {
                    let scanout = PrimaryScanout {
                        framebuffer,
                        gem,
                        extra_gems: [None; 3],
                        slot: target.dmabuf.slot,
                        acquire_fence: target
                            .dmabuf
                            .acquire_fence
                            .as_ref()
                            .and_then(|f| f.try_clone().ok()),
                        ownership: PrimaryScanoutOwnership::TransientCompositor,
                        lease: Some(target.lease),
                    };
                    match self.commit_single_output(index, scanout) {
                        Ok(fence) => {
                            let mode = CrossDeviceTransferMode::DirectPeerImport {
                                modifier: target.dmabuf.modifier,
                            };
                            if self.transfer_modes.insert(target.connector.clone(), mode)
                                != Some(mode)
                            {
                                log::info!(
                                    "drm: foreign output {} using DirectPeerImport (modifier {:#x})",
                                    target.connector,
                                    target.dmabuf.modifier
                                );
                            }
                            return Ok(fence);
                        }
                        Err(DrmError::Busy | DrmError::Inactive) => {
                            return Err(DrmError::Busy);
                        }
                        Err(error) => {
                            log::info!(
                                "drm: foreign output {} peer import rejected ({error}); switching to fenced LinearStagingCopy",
                                target.connector
                            );
                            // Fall through to staging copy below (note: `target.lease`
                            // was consumed into the failed scanout; retry next frame
                            // with LinearStagingCopy latched).
                            self.transfer_modes.insert(
                                target.connector,
                                CrossDeviceTransferMode::LinearStagingCopy {
                                    modifier: u64::from(DrmModifier::Linear),
                                },
                            );
                            return Err(DrmError::ScanoutUnsupported);
                        }
                    }
                } else {
                    let _ = self.card.close_buffer(gem);
                }
            }
            self.transfer_modes.insert(
                target.connector.clone(),
                CrossDeviceTransferMode::LinearStagingCopy {
                    modifier: u64::from(DrmModifier::Linear),
                },
            );
            log::info!(
                "drm: foreign output {} peer import unavailable; using fenced LinearStagingCopy",
                target.connector
            );
        }

        // Path 2: Explicit fenced posted-write copy into a scanout-owned linear
        // staging buffer.
        let ring = self
            .staging_rings
            .entry(target.connector.clone())
            .or_insert_with(CrossDeviceStagingRing::new);
        let framebuffer = ring.copy_from_linear_dmabuf(&self.card, &target.dmabuf, format)?;
        let copy_us = ring.last_copy_us();
        if copy_us > 4_000 {
            log::debug!(
                "drm: foreign output {} LinearStagingCopy took {copy_us}us",
                target.connector
            );
        }
        // Staging ring owns the framebuffer/dumb buffer lifetime; PrimaryScanout
        // carries a non-owning marker (OneShot would destroy the ring slot).
        let dummy_gem = self
            .staging_rings
            .get(&target.connector)
            .and_then(|r| r.slots.first())
            .map(|s| s.dumb.handle())
            .ok_or(DrmError::ScanoutUnsupported)?;
        let scanout = PrimaryScanout {
            framebuffer,
            gem: dummy_gem,
            extra_gems: [None; 3],
            slot: target.dmabuf.slot,
            acquire_fence: None,
            ownership: PrimaryScanoutOwnership::Cached(CompositeFbKey::staging_sentinel()),
            lease: Some(target.lease),
        };
        self.commit_single_output(index, scanout)
    }

    /// Direct client primary scanout on a foreign output (zero-copy dGPU game
    /// on a dGPU-wired external monitor, ADR-0276).
    pub(crate) fn present_direct_scanout(
        &mut self,
        connector: &str,
        surface: &tessera_primitives::SurfaceDmabuf,
    ) -> Result<CompletionFence, DrmError> {
        let Some(index) = self.slot_index_for(connector) else {
            return Err(DrmError::ScanoutUnsupported);
        };
        if self.slots[index].pending || surface.fd < 0 {
            return Err(DrmError::Busy);
        }
        let format =
            DrmFourcc::try_from(surface.drm_format).map_err(|_| DrmError::ScanoutUnsupported)?;
        let modifier = DrmModifier::from(surface.modifier);
        // SAFETY: `surface.fd` is a live borrowed dma-buf fd from the server.
        let borrowed = unsafe { BorrowedFd::borrow_raw(surface.fd) };
        let gem = self
            .card
            .prime_fd_to_buffer(borrowed)
            .map_err(|_| DrmError::ScanoutUnsupported)?;
        let mut extra_planes: [Option<(BufferHandle, u32, u32)>; 3] = [None; 3];
        let mut extra_gems: [Option<BufferHandle>; 3] = [None; 3];
        for (i, plane) in surface.extra_planes.iter().enumerate() {
            if let Some(p) = plane {
                let plane_fd = unsafe { BorrowedFd::borrow_raw(p.fd) };
                let plane_gem = match self.card.prime_fd_to_buffer(plane_fd) {
                    Ok(h) => h,
                    Err(_) => {
                        let _ = self.card.close_buffer(gem);
                        for h in extra_gems.into_iter().flatten() {
                            let _ = self.card.close_buffer(h);
                        }
                        return Err(DrmError::ScanoutUnsupported);
                    }
                };
                extra_planes[i] = Some((plane_gem, p.stride, p.offset));
                let already_tracked = plane_gem == gem
                    || extra_gems.iter().take(i).flatten().any(|&h| h == plane_gem);
                if !already_tracked {
                    extra_gems[i] = Some(plane_gem);
                }
            }
        }
        let imported = ImportedBuffer {
            size: (surface.width.max(1) as u32, surface.height.max(1) as u32),
            stride: surface.stride,
            modifier,
            format,
            offset: surface.offset,
            gem,
            extra_planes,
        };
        let fb_flags = if modifier == DrmModifier::Invalid {
            FbCmd2Flags::empty()
        } else {
            FbCmd2Flags::MODIFIERS
        };
        let framebuffer = match self.card.add_planar_framebuffer(&imported, fb_flags) {
            Ok(fb) => fb,
            Err(_) => {
                let _ = self.card.close_buffer(gem);
                for h in extra_gems.into_iter().flatten() {
                    let _ = self.card.close_buffer(h);
                }
                return Err(DrmError::ScanoutUnsupported);
            }
        };
        let acquire_fence = if surface.acquire_fence >= 0 {
            // SAFETY: live borrowed sync_file fd.
            unsafe { BorrowedFd::borrow_raw(surface.acquire_fence) }
                .try_clone_to_owned()
                .ok()
        } else {
            None
        };
        let scanout = PrimaryScanout {
            framebuffer,
            gem,
            extra_gems,
            slot: 0,
            acquire_fence,
            ownership: PrimaryScanoutOwnership::TransientClient,
            lease: None,
        };
        self.commit_single_output(index, scanout)
    }

    fn commit_single_output(
        &mut self,
        index: usize,
        scanout: PrimaryScanout,
    ) -> Result<CompletionFence, DrmError> {
        let output = &self.displays.outputs[index];
        let (mode_w, mode_h) = output.mode.size();
        let mut request = atomic::AtomicModeReq::new();
        let props = &output.props;
        let primary = &output.planes.primary;
        let plane_props = &primary.props;
        request.add_property(
            output.connector,
            props.connector_crtc_id,
            property::Value::CRTC(Some(output.crtc)),
        );
        request.add_property(output.crtc, props.crtc_mode_id, output.mode_blob);
        request.add_property(
            output.crtc,
            props.crtc_active,
            property::Value::Boolean(true),
        );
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
            property::Value::UnsignedRange(0),
        );
        request.add_property(
            primary.handle,
            plane_props.src_y,
            property::Value::UnsignedRange(0),
        );
        request.add_property(
            primary.handle,
            plane_props.src_w,
            property::Value::UnsignedRange(u64::from(mode_w) << 16),
        );
        request.add_property(
            primary.handle,
            plane_props.src_h,
            property::Value::UnsignedRange(u64::from(mode_h) << 16),
        );
        request.add_property(
            primary.handle,
            plane_props.crtc_x,
            property::Value::SignedRange(0),
        );
        request.add_property(
            primary.handle,
            plane_props.crtc_y,
            property::Value::SignedRange(0),
        );
        request.add_property(
            primary.handle,
            plane_props.crtc_w,
            property::Value::UnsignedRange(u64::from(mode_w)),
        );
        request.add_property(
            primary.handle,
            plane_props.crtc_h,
            property::Value::UnsignedRange(u64::from(mode_h)),
        );
        if let Some(in_fence) = plane_props.in_fence_fd {
            let fd = scanout
                .acquire_fence
                .as_ref()
                .map_or(-1_i64, |f| i64::from(f.as_raw_fd()));
            request.add_property(primary.handle, in_fence, property::Value::SignedRange(fd));
        }
        add_cursor_plane_to_commit(
            &mut request,
            output,
            self.cursor_state.as_ref(),
            &self.cursor_buffers,
        );

        let needs_modeset = targets_need_modeset(&self.slots, &[index]);
        let mut test_flags = AtomicCommitFlags::TEST_ONLY;
        if needs_modeset {
            test_flags |= AtomicCommitFlags::ALLOW_MODESET;
        }
        if let Err(error) = self.card.atomic_commit(test_flags, request.clone()) {
            Self::release_one_shot(&self.card, scanout);
            // A secondary card owns no session state of its own: the backend
            // that drives it records the master loss and suspends on its next
            // commit, so classification stays pure here (ADR-0281).
            return Err(commit_error(error));
        }

        let mut out_fence_fd: i32 = -1;
        if let Some(out_prop) = props.crtc_out_fence_ptr {
            let ptr = std::ptr::addr_of_mut!(out_fence_fd) as u64;
            request.add_property(output.crtc, out_prop, property::Value::UnsignedRange(ptr));
        }
        let mut flags = AtomicCommitFlags::NONBLOCK | AtomicCommitFlags::PAGE_FLIP_EVENT;
        if needs_modeset {
            flags |= AtomicCommitFlags::ALLOW_MODESET;
        }
        if let Err(error) = self.card.atomic_commit(flags, request) {
            if out_fence_fd >= 0 {
                // SAFETY: kernel-allocated sync_file fd not owned elsewhere.
                unsafe { libc::close(out_fence_fd) };
            }
            Self::release_one_shot(&self.card, scanout);
            return Err(commit_error(error));
        }

        let prev = self.slots[index].current.replace(scanout);
        if let Some(old_retiring) = self.slots[index].retiring.take() {
            Self::release_one_shot(&self.card, old_retiring);
        }
        self.slots[index].retiring = prev;
        self.slots[index].pending = true;
        self.slots[index].modeset_done = true;
        self.pending_flips.insert(output.crtc);

        if out_fence_fd >= 0 {
            // SAFETY: fresh sync_file fd returned by the kernel `OUT_FENCE_PTR`.
            Ok(CompletionFence::from_option(Some(unsafe {
                OwnedFd::from_raw_fd(out_fence_fd)
            })))
        } else {
            Ok(CompletionFence::Signaled)
        }
    }

    pub(crate) fn cleanup_blobs(&mut self) {
        for ring in self.staging_rings.values_mut() {
            ring.destroy(&self.card);
        }
        self.staging_rings.clear();
        for slot in &mut self.slots {
            if let Some(s) = slot.current.take() {
                Self::release_one_shot(&self.card, s);
            }
            if let Some(s) = slot.retiring.take() {
                Self::release_one_shot(&self.card, s);
            }
        }
        for buf in self.cursor_buffers.drain(..) {
            let _ = self.card.destroy_framebuffer(buf.framebuffer);
            let _ = self.card.destroy_dumb_buffer(buf.dumb);
        }
        for output in &self.displays.outputs {
            super::output::destroy_output_blobs(&self.card, output);
        }
    }
}

/// Probe every candidate `/dev/dri/card*`, select the single render device
/// deterministically (ADR-0276), and return the render card + any secondary
/// scanout cards that currently drive connected displays.
#[allow(clippy::type_complexity)]
pub(crate) fn open_all_cards_and_outputs(
    seat: &Rc<RefCell<libseat::Seat>>,
    configured_modes: &HashMap<String, ModeSpec>,
    configured_color: &HashMap<String, ColorPolicy>,
    configured_icc: &HashMap<String, String>,
    configured_topology: tessera_desktop::output::DisplayTopology,
    configured_policies: &HashMap<String, tessera_desktop::output::OutputPolicy>,
) -> Result<(Card, u64, DisplaySet, Vec<SecondaryScanoutCard>), DrmError> {
    let candidates = super::output::candidate_cards();
    let tried = candidates
        .iter()
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");

    let explicit_override = std::env::var_os("TESSERA_RENDER_DEVICE")
        .or_else(|| std::env::var_os("TESSERA_DRM_DEVICE"))
        .map(PathBuf::from);

    let mut opened: Vec<(Card, CardDescriptor, DisplaySet)> = Vec::new();
    for path in candidates {
        match seat.borrow_mut().open_device(&path) {
            Ok(device) => {
                let card = Card {
                    device,
                    path: path.clone(),
                };
                let result = card
                    .set_client_capability(drm::ClientCapability::UniversalPlanes, true)
                    .and_then(|()| card.set_client_capability(drm::ClientCapability::Atomic, true))
                    .map_err(DrmError::from)
                    .and_then(|()| {
                        select_outputs(
                            &card,
                            configured_modes,
                            configured_color,
                            configured_icc,
                            configured_topology,
                            configured_policies,
                            &HashMap::new(),
                        )
                    });
                match result {
                    Ok(displays) => {
                        let dev_id = card_dev_id(&card);
                        let boot_vga = card_is_boot_vga(&path);
                        let is_integrated = card_is_integrated(&path, boot_vga);
                        let has_internal_panel = displays
                            .outputs
                            .iter()
                            .any(|o| o.kind == OutputKind::Internal);
                        let desc = CardDescriptor {
                            path,
                            dev_id,
                            has_active_outputs: !displays.outputs.is_empty(),
                            has_internal_panel,
                            boot_vga,
                            is_integrated,
                        };
                        opened.push((card, desc, displays));
                    }
                    Err(error) => {
                        log::debug!(
                            "drm: skipping unusable card {}: {error}",
                            card.path.display()
                        );
                        if let Err(close_error) = seat.borrow_mut().close_device(card.device) {
                            log::warn!(
                                "libseat: failed to close skipped card {}: {close_error:?}",
                                card.path.display()
                            );
                        }
                    }
                }
            }
            Err(error) => log::warn!("libseat: cannot open {}: {error:?}", path.display()),
        }
    }

    if opened.is_empty() {
        return Err(DrmError::NoCard(if tried.is_empty() {
            "/dev/dri/card[0-15] (none exist)".to_owned()
        } else {
            tried
        }));
    }

    let descriptors: Vec<CardDescriptor> = opened.iter().map(|(_, d, _)| d.clone()).collect();
    let render_idx = select_render_device(&descriptors, explicit_override.as_deref()).unwrap_or(0);
    let (render_card, render_desc, mut render_displays) = opened.remove(render_idx);
    let render_dev_id = render_desc.dev_id;
    let mut known_connectors: HashSet<String> = HashSet::new();
    for output in &mut render_displays.outputs {
        output.scanout_dev_id = render_dev_id;
        output.foreign = false;
        known_connectors.insert(output.name.clone());
    }

    let mut secondary_cards = Vec::new();
    for (card, desc, displays) in opened {
        let secondary = SecondaryScanoutCard::new(card, desc.dev_id, displays, &known_connectors);
        for output in &secondary.displays.outputs {
            known_connectors.insert(output.name.clone());
        }
        log::info!(
            "drm: multi-GPU secondary scanout card {} (dev_id={:#x}) driving {} output(s)",
            secondary.card.path.display(),
            secondary.dev_id,
            secondary.displays.outputs.len(),
        );
        secondary_cards.push(secondary);
    }

    Ok((render_card, render_dev_id, render_displays, secondary_cards))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(
        path: &str,
        dev_id: u64,
        active: bool,
        internal: bool,
        boot_vga: bool,
        integrated: bool,
    ) -> CardDescriptor {
        CardDescriptor {
            path: PathBuf::from(path),
            dev_id,
            has_active_outputs: active,
            has_internal_panel: internal,
            boot_vga,
            is_integrated: integrated,
        }
    }

    #[test]
    fn test_inv_arch_173_render_device_selection_prefers_active_internal_boot_vga() {
        // Hybrid laptop: dGPU is card0 (external HDMI), iGPU is card1 (internal eDP, boot_vga).
        // Must pick iGPU (index 1) so dGPU can sleep in RTD3 on the desktop.
        let hybrid = vec![
            card("/dev/dri/card0", 1, true, false, false, false),
            card("/dev/dri/card1", 2, true, true, true, true),
        ];
        assert_eq!(select_render_device(&hybrid, None), Some(1));

        // Explicit override wins over automatic topology rules.
        assert_eq!(
            select_render_device(&hybrid, Some(Path::new("/dev/dri/card0"))),
            Some(0)
        );

        // Desktop with all monitors plugged into dGPU (card1) and unused motherboard iGPU (card0):
        // Must pick active dGPU (index 1), never unused iGPU!
        let desktop_dgpu_only = vec![
            card("/dev/dri/card0", 1, false, false, true, true),
            card("/dev/dri/card1", 2, true, false, false, false),
        ];
        assert_eq!(select_render_device(&desktop_dgpu_only, None), Some(1));

        // Two external-only active cards: boot_vga/integrated wins deterministically.
        let dual_external = vec![
            card("/dev/dri/card0", 1, true, false, false, false),
            card("/dev/dri/card1", 2, true, false, true, true),
        ];
        assert_eq!(select_render_device(&dual_external, None), Some(1));
    }

    #[test]
    fn test_inv_arch_173_foreign_output_policy_allows_direct_scanout_and_mirror_dst_only() {
        assert!(ForeignOutputPolicy::allows_direct_scanout(false));
        assert!(ForeignOutputPolicy::allows_direct_scanout(true));
        assert!(ForeignOutputPolicy::allows_overlay_or_underlay(false));
        assert!(!ForeignOutputPolicy::allows_overlay_or_underlay(true));
        assert!(ForeignOutputPolicy::allows_mirror_destination(false));
        assert!(ForeignOutputPolicy::allows_mirror_destination(true));
        assert!(ForeignOutputPolicy::allows_mirror_source(false));
        assert!(!ForeignOutputPolicy::allows_mirror_source(true));
    }

    #[test]
    fn test_inv_arch_173_cross_device_transfer_selects_peer_or_fenced_staging() {
        let linear = u64::from(DrmModifier::Linear);
        // Peer import with shared LINEAR chooses DirectPeerImport(LINEAR).
        assert_eq!(
            select_cross_device_transfer(true, &[0x1234, linear], true),
            Some(CrossDeviceTransferMode::DirectPeerImport { modifier: linear })
        );
        // Peer import without LINEAR chooses first shared modifier.
        assert_eq!(
            select_cross_device_transfer(true, &[0x1234], true),
            Some(CrossDeviceTransferMode::DirectPeerImport { modifier: 0x1234 })
        );
        // Failed peer import falls back to LinearStagingCopy when foreign supports LINEAR.
        assert_eq!(
            select_cross_device_transfer(false, &[0x1234], true),
            Some(CrossDeviceTransferMode::LinearStagingCopy { modifier: linear })
        );
        // No shared modifier and no LINEAR support yields None (never silent/unfenced copy).
        assert_eq!(select_cross_device_transfer(false, &[], false), None);
    }
}
