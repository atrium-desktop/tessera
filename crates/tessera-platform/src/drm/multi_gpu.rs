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
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use drm::Device as _;
use drm::buffer::{Buffer as _, DrmFourcc, DrmModifier};
use drm::control::{
    self, AtomicCommitFlags, Device as _, FbCmd2Flags, atomic, crtc, framebuffer, property,
};
use tessera_primitives::completion::FlipSignal;

use crate::sync::CompletionFence;

use super::device::{PrimaryScanoutGeometry, targets_need_modeset};
use super::output::select_outputs;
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

impl ForeignOutputPolicy {
    /// Direct primary scanout on a foreign output is allowed when the client
    /// buffer imports cleanly on that foreign scanout card under `TEST_ONLY`.
    #[cfg(test)]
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
    #[cfg(test)]
    pub(crate) const fn allows_mirror_destination(_foreign: bool) -> bool {
        true
    }

    /// A foreign output may not act as a mirror source in the first iteration.
    #[cfg(test)]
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
#[cfg(test)]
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

/// Linux `DRM_IOCTL_MODE_MAP_DUMB` (`_IOWR('d', 0xB3, struct drm_mode_map_dumb)`).
const DRM_IOCTL_MODE_MAP_DUMB: libc::c_ulong = 0xC010_64B3;

/// Default timeout waiting for the render GPU's acquire fence on the
/// background linear staging worker before refusing the copy.
const STAGING_FENCE_TIMEOUT: Duration = Duration::from_millis(500);

/// Maximum number of queued staging jobs on one secondary scanout card's
/// background worker.
const STAGING_WORKER_QUEUE_DEPTH: usize = 8;

#[repr(C)]
struct DrmModeMapDumb {
    handle: u32,
    pad: u32,
    offset: u64,
}

/// Exclusively owned writable mmap of a linear staging destination buffer.
///
/// Moving this value into [`StagingJob`] and returning it in [`StagingResult`]
/// guarantees at compile time that the frame thread never aliases a staging
/// slot while the background copy worker writes to it.
#[derive(Debug)]
struct StagingBufferMapping {
    ptr: NonNull<u8>,
    len: usize,
}

// SAFETY: `StagingBufferMapping` owns exclusive write access to its `MAP_SHARED`
// region while held by either the frame thread or the staging worker thread.
unsafe impl Send for StagingBufferMapping {}

impl StagingBufferMapping {
    fn map_dumb_buffer(
        card: &Card,
        dumb: &control::dumbbuffer::DumbBuffer,
    ) -> Result<Self, DrmError> {
        let (_width, height) = dumb.size();
        let len = (dumb.pitch() as usize)
            .checked_mul(height as usize)
            .ok_or(DrmError::ScanoutUnsupported)?;
        if len == 0 {
            return Err(DrmError::ScanoutUnsupported);
        }
        let mut req = DrmModeMapDumb {
            handle: u32::from(dumb.handle()),
            pad: 0,
            offset: 0,
        };
        // SAFETY: `card` is a valid DRM fd and `req` matches `struct drm_mode_map_dumb`.
        let rc = unsafe {
            libc::ioctl(
                card.as_fd().as_raw_fd(),
                DRM_IOCTL_MODE_MAP_DUMB as _,
                &mut req,
            )
        };
        if rc != 0 {
            return Err(DrmError::Io(std::io::Error::last_os_error()));
        }
        Self::mmap_rw(card.as_fd().as_raw_fd(), req.offset as libc::off_t, len)
    }

    fn mmap_rw(fd: RawFd, offset: libc::off_t, len: usize) -> Result<Self, DrmError> {
        // SAFETY: `fd` is a valid open file descriptor and `len > 0`.
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd,
                offset,
            )
        };
        if ptr == libc::MAP_FAILED {
            return Err(DrmError::Io(std::io::Error::last_os_error()));
        }
        let Some(ptr) = NonNull::new(ptr.cast::<u8>()) else {
            return Err(DrmError::ScanoutUnsupported);
        };
        Ok(Self { ptr, len })
    }

    fn as_mut_slice(&mut self) -> &mut [u8] {
        // SAFETY: `self.ptr` is a valid writable mapping of `self.len` bytes.
        unsafe { std::slice::from_raw_parts_mut(self.ptr.as_ptr(), self.len) }
    }
}

impl Drop for StagingBufferMapping {
    fn drop(&mut self) {
        // SAFETY: `self.ptr` and `self.len` were produced by `libc::mmap`.
        unsafe {
            libc::munmap(self.ptr.as_ptr().cast(), self.len);
        }
    }
}

#[derive(Debug)]
struct StagingJob {
    connector: String,
    slot_idx: usize,
    generation: u64,
    src_fd: OwnedFd,
    acquire_fence: Option<OwnedFd>,
    width: u32,
    height: u32,
    src_stride: u32,
    dst_pitch: u32,
    dst_mapping: StagingBufferMapping,
    fence_timeout: Duration,
}

struct StagingResult {
    connector: String,
    slot_idx: usize,
    generation: u64,
    dst_mapping: StagingBufferMapping,
    copy_us: u64,
    result: Result<(), DrmError>,
}

fn execute_staging_copy(job: &mut StagingJob) -> Result<u64, DrmError> {
    if let Some(fence) = &job.acquire_fence
        && !crate::sync::wait_raw_fences(&[fence.as_raw_fd()], job.fence_timeout)
    {
        return Err(DrmError::FlipTimeout);
    }
    let start = Instant::now();
    let src_stride = job.src_stride as usize;
    let dst_pitch = job.dst_pitch as usize;
    let height = job.height as usize;
    let src_len = src_stride
        .checked_mul(height)
        .ok_or(DrmError::ScanoutUnsupported)?;
    let row_bytes = (job.width as usize)
        .checked_mul(4)
        .ok_or(DrmError::ScanoutUnsupported)?;
    let dst_required = dst_pitch
        .checked_mul(height)
        .ok_or(DrmError::ScanoutUnsupported)?;
    if row_bytes > src_stride
        || row_bytes > dst_pitch
        || dst_required > job.dst_mapping.len
        || src_len == 0
    {
        return Err(DrmError::ScanoutUnsupported);
    }
    // SAFETY: `src_fd` is an owned linear dma-buf (or memfd in tests) mapped
    // read-only for the duration of this copy and unmapped immediately below.
    let src_ptr = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            src_len,
            libc::PROT_READ,
            libc::MAP_SHARED,
            job.src_fd.as_raw_fd(),
            0,
        )
    };
    if src_ptr == libc::MAP_FAILED {
        return Err(DrmError::Io(std::io::Error::last_os_error()));
    }
    // SAFETY: `src_ptr` is a valid read-only mapping of `src_len` bytes.
    let src_slice = unsafe { std::slice::from_raw_parts(src_ptr.cast::<u8>(), src_len) };
    let dst_slice = job.dst_mapping.as_mut_slice();
    for row in 0..height {
        let src_row = &src_slice[row * src_stride..row * src_stride + row_bytes];
        let dst_row = &mut dst_slice[row * dst_pitch..row * dst_pitch + row_bytes];
        for (dst, src) in dst_row.iter_mut().zip(src_row) {
            *dst = *src;
        }
    }
    // SAFETY: `src_ptr` and `src_len` came from the matching `mmap` above.
    unsafe { libc::munmap(src_ptr, src_len) };
    Ok(start.elapsed().as_micros().min(u128::from(u64::MAX)) as u64)
}

fn new_nonblocking_eventfd() -> Result<OwnedFd, DrmError> {
    // SAFETY: `eventfd` returns a fresh owned fd or -1 on error.
    let fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
    if fd < 0 {
        return Err(DrmError::Io(std::io::Error::last_os_error()));
    }
    // SAFETY: `fd >= 0` is a freshly created eventfd.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn signal_eventfd(fd: RawFd) {
    let one: u64 = 1;
    // SAFETY: `fd` is an open eventfd and `one` is an 8-byte buffer.
    let _ = unsafe {
        libc::write(
            fd,
            std::ptr::addr_of!(one).cast(),
            std::mem::size_of::<u64>(),
        )
    };
}

fn drain_eventfd(fd: RawFd) {
    let mut counter: u64 = 0;
    loop {
        // SAFETY: `fd` is a non-blocking eventfd and `counter` is an 8-byte buffer.
        let n = unsafe {
            libc::read(
                fd,
                std::ptr::addr_of_mut!(counter).cast(),
                std::mem::size_of::<u64>(),
            )
        };
        if n <= 0 {
            break;
        }
    }
}

/// Persistent single-threaded worker that performs fenced cross-device linear
/// staging copies off the compositor frame thread and wakes the DRM poll loop
/// via an `eventfd`.
struct AsyncStagingWorker {
    tx: Option<mpsc::SyncSender<StagingJob>>,
    rx: mpsc::Receiver<StagingResult>,
    wake_fd: OwnedFd,
    thread: Option<thread::JoinHandle<()>>,
}

impl AsyncStagingWorker {
    fn spawn() -> Result<Self, DrmError> {
        let wake_fd = new_nonblocking_eventfd()?;
        let worker_wake_fd = wake_fd.try_clone().map_err(DrmError::Io)?;
        let (job_tx, job_rx) = mpsc::sync_channel::<StagingJob>(STAGING_WORKER_QUEUE_DEPTH);
        let (result_tx, result_rx) = mpsc::channel::<StagingResult>();
        let thread = thread::Builder::new()
            .name("tessera-mgpu-stage".to_owned())
            .spawn(move || {
                // Threads spawned from a SCHED_FIFO frame loop inherit RT
                // priority on Linux; demote the background staging copy worker
                // back to normal SCHED_OTHER with a mild positive nice value
                // so it never preempts presentation.
                let param = libc::sched_param { sched_priority: 0 };
                // SAFETY: `sched_setscheduler` and `setpriority` on tid 0
                // affect only this worker thread.
                unsafe {
                    let _ = libc::sched_setscheduler(0, libc::SCHED_OTHER, &param);
                    let _ = libc::setpriority(libc::PRIO_PROCESS, 0, 5);
                }
                while let Ok(mut job) = job_rx.recv() {
                    let (copy_us, result) = match execute_staging_copy(&mut job) {
                        Ok(us) => (us, Ok(())),
                        Err(err) => (0, Err(err)),
                    };
                    let completed = StagingResult {
                        connector: job.connector,
                        slot_idx: job.slot_idx,
                        generation: job.generation,
                        dst_mapping: job.dst_mapping,
                        copy_us,
                        result,
                    };
                    if result_tx.send(completed).is_err() {
                        break;
                    }
                    signal_eventfd(worker_wake_fd.as_raw_fd());
                }
            })
            .map_err(DrmError::Io)?;
        Ok(Self {
            tx: Some(job_tx),
            rx: result_rx,
            wake_fd,
            thread: Some(thread),
        })
    }

    fn wake_fd(&self) -> RawFd {
        self.wake_fd.as_raw_fd()
    }

    fn try_submit(&self, job: StagingJob) -> Result<(), StagingJob> {
        let Some(tx) = self.tx.as_ref() else {
            return Err(job);
        };
        tx.try_send(job).map_err(|err| match err {
            mpsc::TrySendError::Full(job) | mpsc::TrySendError::Disconnected(job) => job,
        })
    }

    fn drain_results(&self) -> Vec<StagingResult> {
        drain_eventfd(self.wake_fd.as_raw_fd());
        let mut results = Vec::new();
        while let Ok(item) = self.rx.try_recv() {
            results.push(item);
        }
        results
    }
}

impl Drop for AsyncStagingWorker {
    fn drop(&mut self) {
        // Close the submission channel first so the worker exits its recv loop
        // and drops any in-flight `StagingBufferMapping` before the caller
        // destroys dumb buffers.
        self.tx.take();
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

/// One linear staging slot owned by a foreign scanout card for posted-write
/// cross-device copies (ADR-0276).
struct StagingSlot {
    dumb: control::dumbbuffer::DumbBuffer,
    framebuffer: framebuffer::Handle,
    size: (u32, u32),
    pitch: u32,
    /// `Some` when available or being scanned out; `None` while exclusively
    /// owned by the background staging worker for an in-flight copy.
    mapping: Option<StagingBufferMapping>,
}

struct InFlightStaging {
    slot_idx: usize,
    generation: u64,
    render_slot: u32,
    gpu_sample: Option<std::num::NonZeroU64>,
    /// Keeps the exported render target alive until the worker finishes
    /// reading from it.
    _lease: std::rc::Rc<optics_gfx::DmabufLease>,
    completion_signal: FlipSignal,
}

struct ReadyStagedFrame {
    slot_idx: usize,
    framebuffer: framebuffer::Handle,
    gem: BufferHandle,
    render_slot: u32,
    gpu_sample: Option<std::num::NonZeroU64>,
    completion_signal: FlipSignal,
}

/// Bounded ring of scanout-owned linear staging buffers for one foreign output.
pub(crate) struct CrossDeviceStagingRing {
    slots: Vec<StagingSlot>,
    next: usize,
    generation: u64,
    in_flight: Option<InFlightStaging>,
    ready: Option<ReadyStagedFrame>,
    last_copy_us: u64,
}

fn select_free_staging_slot(
    next: usize,
    total: usize,
    is_occupied: impl Fn(usize) -> bool,
) -> Option<usize> {
    if total == 0 {
        return None;
    }
    for offset in 0..total {
        let idx = (next + offset) % total;
        if !is_occupied(idx) {
            return Some(idx);
        }
    }
    None
}

impl CrossDeviceStagingRing {
    /// Four slots accommodate `current`, `retiring`, `ready`, and `in_flight`
    /// concurrently without ever stalling or aliasing a scanned-out slot.
    const RING_LEN: usize = 4;

    fn new() -> Self {
        Self {
            slots: Vec::new(),
            next: 0,
            generation: 0,
            in_flight: None,
            ready: None,
            last_copy_us: 0,
        }
    }

    /// Last measured cross-device copy duration in microseconds for
    /// observability (ADR-0276).
    pub(crate) fn last_copy_us(&self) -> u64 {
        self.last_copy_us
    }

    fn destroy(&mut self, card: &Card) {
        self.generation = self.generation.wrapping_add(1);
        if let Some(in_flight) = self.in_flight.take() {
            in_flight.completion_signal.retired();
        }
        if let Some(ready) = self.ready.take() {
            ready.completion_signal.retired();
        }
        for slot in self.slots.drain(..) {
            drop(slot.mapping);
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
        if self.in_flight.is_some() {
            return Err(DrmError::Busy);
        }
        self.destroy(card);
        for _ in 0..Self::RING_LEN {
            let dumb = card.create_dumb_buffer((width, height), format, 32)?;
            let pitch = dumb.pitch();
            let mapping = match StagingBufferMapping::map_dumb_buffer(card, &dumb) {
                Ok(mapping) => mapping,
                Err(error) => {
                    let _ = card.destroy_dumb_buffer(dumb);
                    self.destroy(card);
                    return Err(error);
                }
            };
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
                    drop(mapping);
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
                mapping: Some(mapping),
            });
        }
        Ok(())
    }

    fn acquire_free_slot(
        &mut self,
        current_fb: Option<framebuffer::Handle>,
        retiring_fb: Option<framebuffer::Handle>,
    ) -> Option<(usize, u32, StagingBufferMapping)> {
        let len = self.slots.len();
        let ready_idx = self.ready.as_ref().map(|r| r.slot_idx);
        let idx = select_free_staging_slot(self.next, len, |idx| {
            let slot = &self.slots[idx];
            Some(slot.framebuffer) == current_fb
                || Some(slot.framebuffer) == retiring_fb
                || Some(idx) == ready_idx
                || slot.mapping.is_none()
        })?;
        let pitch = self.slots[idx].pitch;
        let mapping = self.slots[idx].mapping.take()?;
        self.next = (idx + 1) % len;
        Some((idx, pitch, mapping))
    }

    fn return_mapping(&mut self, slot_idx: usize, generation: u64, mapping: StagingBufferMapping) {
        if generation == self.generation
            && let Some(slot) = self.slots.get_mut(slot_idx)
        {
            slot.mapping = Some(mapping);
        }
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
    staging_worker: Option<AsyncStagingWorker>,
    pending_staging_signals: Vec<Option<FlipSignal>>,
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
        let slots: Vec<PlaneSlot> = displays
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
                flip_timing: Default::default(),
                flip_completion: None,
                flip_identity: Rc::new(()),
                submission_serial: 0,
                modeset_done: false,
                committed_props: None,
                async_flip_unsupported: false,
            })
            .collect();
        let pending_staging_signals = (0..slots.len()).map(|_| None).collect();
        Self {
            card,
            dev_id,
            displays,
            slots,
            pending_flips: HashSet::new(),
            transfer_modes: HashMap::new(),
            staging_rings: HashMap::new(),
            staging_worker: None,
            pending_staging_signals,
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

    pub(crate) fn staging_wake_fd(&self) -> Option<RawFd> {
        self.staging_worker
            .as_ref()
            .map(AsyncStagingWorker::wake_fd)
    }

    fn has_in_flight_staging(&self, connector: &str) -> bool {
        self.staging_rings
            .get(connector)
            .is_some_and(|ring| ring.in_flight.is_some())
    }

    pub(crate) fn output_pending(&self, connector: &str) -> bool {
        let flip_pending = self
            .slot_index_for(connector)
            .and_then(|idx| self.slots.get(idx))
            .is_some_and(|slot| slot.pending);
        flip_pending || self.has_in_flight_staging(connector)
    }

    pub(crate) fn any_pending(&self) -> bool {
        self.slots.iter().any(|slot| slot.pending)
            || self
                .staging_rings
                .values()
                .any(|ring| ring.in_flight.is_some())
    }

    pub(crate) fn drain_page_flips(&mut self) {
        let Ok(events) = self.card.receive_events() else {
            return;
        };
        let mut flipped_indices = Vec::new();
        for event in events {
            if let control::Event::PageFlip(flip) = event {
                self.pending_flips.remove(&flip.crtc);
                if let Some((index, slot)) = self
                    .slots
                    .iter_mut()
                    .enumerate()
                    .find(|(_, slot)| slot.crtc == flip.crtc)
                {
                    slot.mark_flip_presented(
                        &flip,
                        &self.displays.outputs[index].name,
                        self.card.monotonic_flip_timestamps,
                    );
                    if let Some(retiring) = slot.retiring.take() {
                        Self::release_one_shot(&self.card, retiring);
                    }
                    if let Some(signal) = self.pending_staging_signals[index].take() {
                        signal.presented();
                    }
                    flipped_indices.push(index);
                }
            }
        }
        for index in flipped_indices {
            let connector = self.displays.outputs[index].name.clone();
            if let Some(frame) = self
                .staging_rings
                .get_mut(&connector)
                .and_then(|ring| ring.ready.take())
            {
                self.commit_ready_staged(index, frame);
            }
        }
    }

    pub(crate) fn drain_staged_copies(&mut self, active: bool) {
        let Some(worker) = self.staging_worker.as_ref() else {
            return;
        };
        let completed = worker.drain_results();
        for item in completed {
            let output_index = self.slot_index_for(&item.connector);
            let output_pending = output_index.is_some_and(|index| self.slots[index].pending);
            let mut commit_now: Option<(usize, ReadyStagedFrame)> = None;
            {
                let Some(ring) = self.staging_rings.get_mut(&item.connector) else {
                    continue;
                };
                ring.return_mapping(item.slot_idx, item.generation, item.dst_mapping);
                let Some(in_flight) = ring.in_flight.take() else {
                    continue;
                };
                if in_flight.generation != item.generation || in_flight.slot_idx != item.slot_idx {
                    in_flight.completion_signal.retired();
                    continue;
                }
                match item.result {
                    Ok(()) if active => {
                        ring.last_copy_us = item.copy_us;
                        let copy_us = ring.last_copy_us();
                        if copy_us > 4_000 {
                            log::debug!(
                                "drm: foreign output {} async LinearStagingCopy took {copy_us}us",
                                item.connector,
                            );
                        }
                        let Some(slot) = ring.slots.get(item.slot_idx) else {
                            in_flight.completion_signal.retired();
                            continue;
                        };
                        let frame = ReadyStagedFrame {
                            slot_idx: item.slot_idx,
                            framebuffer: slot.framebuffer,
                            gem: slot.dumb.handle(),
                            render_slot: in_flight.render_slot,
                            gpu_sample: in_flight.gpu_sample,
                            completion_signal: in_flight.completion_signal,
                        };
                        if let Some(index) = output_index {
                            if output_pending {
                                if let Some(previous) = ring.ready.replace(frame) {
                                    previous.completion_signal.retired();
                                }
                            } else {
                                commit_now = Some((index, frame));
                            }
                        } else {
                            frame.completion_signal.retired();
                        }
                    }
                    Ok(()) => {
                        in_flight.completion_signal.retired();
                    }
                    Err(error) => {
                        log::warn!(
                            "drm: foreign output {} async LinearStagingCopy refused/failed ({error})",
                            item.connector
                        );
                        in_flight.completion_signal.retired();
                    }
                }
            }
            if let Some((index, frame)) = commit_now {
                self.commit_ready_staged(index, frame);
            }
        }
    }

    fn discard_ready_staged(&mut self, connector: &str) {
        if let Some(ready) = self
            .staging_rings
            .get_mut(connector)
            .and_then(|ring| ring.ready.take())
        {
            ready.completion_signal.retired();
        }
    }

    fn commit_ready_staged(&mut self, index: usize, frame: ReadyStagedFrame) {
        let (mode_w, mode_h) = self.displays.outputs[index].mode.size();
        let scanout = PrimaryScanout {
            framebuffer: frame.framebuffer,
            gem: frame.gem,
            extra_gems: [None; 3],
            slot: frame.render_slot,
            layout: (
                self.displays.format,
                DrmModifier::Linear,
                (u32::from(mode_w), u32::from(mode_h)),
            ),
            acquire_fence: None,
            ownership: PrimaryScanoutOwnership::Cached(CompositeFbKey::staging_sentinel()),
            lease: None,
            yuv_color: None,
        };
        match self.commit_single_output(index, scanout, frame.gpu_sample) {
            Ok(_fence) => {
                if let Some(previous) =
                    self.pending_staging_signals[index].replace(frame.completion_signal)
                {
                    previous.retired();
                }
            }
            Err(error) => {
                log::warn!(
                    "drm: foreign output {} staged commit failed ({error})",
                    self.displays.outputs[index].name
                );
                frame.completion_signal.retired();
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
        let mut formats = output
            .planes
            .primary
            .scanout_formats
            .iter()
            .map(
                |(&fourcc, modifiers)| tessera_primitives::dmabuf::DmabufFormat {
                    fourcc,
                    modifiers: modifiers.clone(),
                },
            )
            .collect::<Vec<_>>();
        formats.sort_by_key(|format| format.fourcc);
        Some((self.dev_id, formats))
    }

    /// Whether a foreign output's own primary plane supports `(fourcc, modifier, yuv_color)`,
    /// including exact `COLOR_ENCODING` / `COLOR_RANGE` values for YUV buffers.
    pub(crate) fn output_supports_scanout(
        &self,
        connector: &str,
        fourcc: u32,
        modifier: u64,
        yuv_color: Option<(
            tessera_primitives::color::YuvCoefficients,
            tessera_primitives::color::ColorRange,
        )>,
    ) -> bool {
        let Some(output) = self
            .displays
            .outputs
            .iter()
            .find(|output| output.name == connector)
        else {
            return false;
        };
        if !output.planes.primary.supports_scanout(fourcc, modifier) {
            return false;
        }
        if tessera_primitives::dmabuf::is_yuv_fourcc(fourcc) {
            let Some((coeff, range)) = yuv_color else {
                return false;
            };
            return output
                .planes
                .primary
                .yuv_color
                .as_ref()
                .is_some_and(|yuv| yuv.supports(coeff, range));
        }
        true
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
        mut target: crate::host::RenderTargetCommit,
    ) -> Result<CompletionFence, DrmError> {
        let Some(index) = self.slot_index_for(&target.connector) else {
            return Err(DrmError::ScanoutUnsupported);
        };
        if self.slots[index].pending || self.has_in_flight_staging(&target.connector) {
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
                        layout: (
                            format,
                            DrmModifier::from(target.dmabuf.modifier),
                            (target.dmabuf.width, target.dmabuf.height),
                        ),
                        acquire_fence: target.dmabuf.acquire_fence.take(),
                        ownership: PrimaryScanoutOwnership::TransientCompositor,
                        lease: Some(target.lease),
                        yuv_color: None,
                    };
                    match self.commit_single_output(index, scanout, target.gpu_sample) {
                        Ok(fence) => {
                            self.discard_ready_staged(&target.connector);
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
        // staging buffer on a background worker thread (never waits on fences or
        // copies pixels on the compositor frame thread).
        if target.dmabuf.modifier != u64::from(DrmModifier::Linear)
            || target.dmabuf.width == 0
            || target.dmabuf.height == 0
        {
            return Err(DrmError::ScanoutUnsupported);
        }
        let row_bytes = (target.dmabuf.width as usize)
            .checked_mul(4)
            .ok_or(DrmError::ScanoutUnsupported)?;
        let src_stride = target.dmabuf.stride as usize;
        let src_len = src_stride
            .checked_mul(target.dmabuf.height as usize)
            .ok_or(DrmError::ScanoutUnsupported)?;
        if row_bytes > src_stride || src_len == 0 {
            return Err(DrmError::ScanoutUnsupported);
        }
        let current_fb = self.slots[index].current.as_ref().map(|s| s.framebuffer);
        let retiring_fb = self.slots[index].retiring.as_ref().map(|s| s.framebuffer);
        let ring = self
            .staging_rings
            .entry(target.connector.clone())
            .or_insert_with(CrossDeviceStagingRing::new);
        if ring.in_flight.is_some() {
            return Err(DrmError::Busy);
        }
        ring.ensure_ring(
            &self.card,
            target.dmabuf.width,
            target.dmabuf.height,
            format,
        )?;
        let Some((slot_idx, dst_pitch, dst_mapping)) =
            ring.acquire_free_slot(current_fb, retiring_fb)
        else {
            return Err(DrmError::Busy);
        };
        let generation = ring.generation;
        if row_bytes > dst_pitch as usize {
            ring.return_mapping(slot_idx, generation, dst_mapping);
            return Err(DrmError::ScanoutUnsupported);
        }
        if self.staging_worker.is_none() {
            match AsyncStagingWorker::spawn() {
                Ok(worker) => self.staging_worker = Some(worker),
                Err(error) => {
                    if let Some(ring) = self.staging_rings.get_mut(&target.connector) {
                        ring.return_mapping(slot_idx, generation, dst_mapping);
                    }
                    return Err(error);
                }
            }
        }
        let job = StagingJob {
            connector: target.connector.clone(),
            slot_idx,
            generation,
            src_fd: target.dmabuf.fd,
            acquire_fence: target.dmabuf.acquire_fence,
            width: target.dmabuf.width,
            height: target.dmabuf.height,
            src_stride: target.dmabuf.stride,
            dst_pitch,
            dst_mapping,
            fence_timeout: STAGING_FENCE_TIMEOUT,
        };
        let worker = self
            .staging_worker
            .as_ref()
            .ok_or(DrmError::ScanoutUnsupported)?;
        if let Err(returned_job) = worker.try_submit(job) {
            if let Some(ring) = self.staging_rings.get_mut(&target.connector) {
                ring.return_mapping(slot_idx, generation, returned_job.dst_mapping);
            }
            return Err(DrmError::Busy);
        }
        let (completion_signal, receipt) = FlipSignal::pending();
        if let Some(ring) = self.staging_rings.get_mut(&target.connector) {
            ring.in_flight = Some(InFlightStaging {
                slot_idx,
                generation,
                render_slot: target.dmabuf.slot,
                gpu_sample: target.gpu_sample,
                _lease: target.lease,
                completion_signal,
            });
        }
        Ok(CompletionFence::Display {
            flips: vec![receipt],
            fences: Vec::new(),
        })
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
        if self.slots[index].pending {
            return Err(DrmError::Busy);
        }
        if surface.fd < 0 {
            return Err(DrmError::ScanoutUnsupported);
        }
        // Match primary `present_scanout`: never pass an unsignaled client
        // acquire fence into `atomic_commit(NONBLOCK)`; omit `IN_FENCE_FD`
        // once already signaled.
        if surface.acquire_fence >= 0 && !crate::sync::sync_file_is_signaled(surface.acquire_fence)
        {
            log::debug!(
                "drm(secondary): direct scanout on {connector} skipped (unsignaled client acquire fence)"
            );
            return Err(DrmError::ScanoutUnsupported);
        }
        let format =
            DrmFourcc::try_from(surface.drm_format).map_err(|_| DrmError::ScanoutUnsupported)?;
        let yuv_color = if tessera_primitives::dmabuf::is_yuv_fourcc(surface.drm_format) {
            let Some((coeff, range)) = surface.yuv_color else {
                log::debug!(
                    "drm(secondary): direct scanout on {connector} rejected: YUV {format:?} missing color metadata"
                );
                return Err(DrmError::ScanoutUnsupported);
            };
            let Some(yuv_props) = self.displays.outputs[index]
                .planes
                .primary
                .yuv_color
                .as_ref()
            else {
                log::debug!(
                    "drm(secondary): direct scanout on {connector} rejected: primary plane lacks YUV color props for {format:?}"
                );
                return Err(DrmError::ScanoutUnsupported);
            };
            let Some(values) = yuv_props.values_for(coeff, range) else {
                log::debug!(
                    "drm(secondary): direct scanout on {connector} rejected: primary plane cannot represent {coeff:?}/{range:?}"
                );
                return Err(DrmError::ScanoutUnsupported);
            };
            Some(values)
        } else {
            None
        };
        let acquire_fence = None;
        let modifier = DrmModifier::from(surface.modifier);
        let desc = ClientScanoutDesc {
            width: surface.width.max(1) as u32,
            height: surface.height.max(1) as u32,
            stride: surface.stride,
            offset: surface.offset,
            extra_planes: surface.extra_planes,
            format,
            modifier,
        };
        // SAFETY: `surface.fd` is a live borrowed dma-buf fd from the server.
        let borrowed = unsafe { BorrowedFd::borrow_raw(surface.fd) };
        let (framebuffer, gem, extra_gems) =
            import_planar_dmabuf(&self.card, borrowed, &desc).map_err(|error| {
                log::debug!(
                    "drm(secondary): direct scanout import on {connector} failed for {format:?}/{modifier:?}: {error}"
                );
                DrmError::ScanoutUnsupported
            })?;
        let scanout = PrimaryScanout {
            framebuffer,
            gem,
            extra_gems,
            slot: 0,
            layout: (format, modifier, (desc.width, desc.height)),
            acquire_fence,
            ownership: PrimaryScanoutOwnership::TransientClient,
            lease: None,
            yuv_color,
        };
        let fence = self.commit_single_output(index, scanout, None)?;
        self.discard_ready_staged(connector);
        Ok(fence)
    }

    fn commit_single_output(
        &mut self,
        index: usize,
        mut scanout: PrimaryScanout,
        gpu_sample: Option<std::num::NonZeroU64>,
    ) -> Result<CompletionFence, DrmError> {
        let output = &self.displays.outputs[index];
        let (mode_w, mode_h) = output.mode.size();
        let mut request = atomic::AtomicModeReq::new();
        let props = &output.props;
        let primary = &output.planes.primary;
        let plane_props = &primary.props;
        if plane_props.in_fence_fd.is_none()
            && scanout
                .acquire_fence
                .as_ref()
                .is_some_and(|fd| !crate::sync::sync_file_is_signaled(fd.as_raw_fd()))
        {
            Self::release_one_shot(&self.card, scanout);
            return Err(DrmError::ScanoutUnsupported);
        }

        let needs_modeset = targets_need_modeset(&self.slots, &[index]);
        if needs_modeset {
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
        if let (Some((enc_val, rng_val)), Some(yuv)) =
            (scanout.yuv_color, primary.yuv_color.as_ref())
        {
            if let Some(encoding_handle) = yuv.encoding_handle {
                request.add_property(
                    primary.handle,
                    encoding_handle,
                    property::Value::UnsignedRange(enc_val),
                );
            }
            if let Some(range_handle) = yuv.range_handle {
                request.add_property(
                    primary.handle,
                    range_handle,
                    property::Value::UnsignedRange(rng_val),
                );
            }
        }
        add_cursor_plane_to_commit(
            &mut request,
            output,
            self.cursor_state.as_ref(),
            &self.cursor_buffers,
        );

        let yuv_transition = scanout.yuv_color.is_some()
            && self.slots[index]
                .current
                .as_ref()
                .is_none_or(|cur| cur.yuv_color != scanout.yuv_color);
        if needs_modeset || yuv_transition {
            let mut test_flags = AtomicCommitFlags::TEST_ONLY;
            if needs_modeset {
                test_flags |= AtomicCommitFlags::ALLOW_MODESET;
            }
            if let Err(error) = self.card.atomic_commit(test_flags, request.clone()) {
                log::debug!(
                    "drm(secondary): TEST_ONLY commit rejected on {} (modeset={needs_modeset}, yuv_transition={yuv_transition}): {error}",
                    self.displays.outputs[index].name
                );
                Self::release_one_shot(&self.card, scanout);
                // A secondary card owns no session state of its own: the backend
                // that drives it records the master loss and suspends on its next
                // commit, so classification stays pure here (ADR-0281).
                let mapped = commit_error(error);
                return Err(
                    if yuv_transition
                        && !needs_modeset
                        && !matches!(
                            mapped,
                            DrmError::Busy | DrmError::Inactive | DrmError::FlipTimeout
                        )
                    {
                        DrmError::ScanoutUnsupported
                    } else {
                        mapped
                    },
                );
            }
        }

        let mut flags = AtomicCommitFlags::NONBLOCK | AtomicCommitFlags::PAGE_FLIP_EVENT;
        if needs_modeset {
            flags |= AtomicCommitFlags::ALLOW_MODESET;
        }
        let commit_started = self.card.commit_timestamp();
        if let Err(error) = self.card.atomic_commit(flags, request) {
            Self::release_one_shot(&self.card, scanout);
            return Err(commit_error(error));
        }

        let commit_returned = crate::drm::FlipTiming::trace_return();
        self.slots[index].flip_timing.submitted(
            commit_started,
            commit_returned,
            gpu_sample,
            scanout.acquire_fence.take(),
        );
        let prev = self.slots[index].current.replace(scanout);
        if let Some(old_retiring) = self.slots[index].retiring.take() {
            Self::release_one_shot(&self.card, old_retiring);
        }
        self.slots[index].retiring = prev;
        self.slots[index].pending = true;
        self.slots[index].submission_serial = self.slots[index].submission_serial.wrapping_add(1);
        self.slots[index].modeset_done = true;
        self.pending_flips.insert(output.crtc);

        Ok(CompletionFence::Display {
            flips: vec![self.slots[index].track_pending_flip()],
            fences: Vec::new(),
        })
    }

    pub(crate) fn cleanup_blobs(&mut self) {
        // Stop and join the staging worker before destroying any mapped dumb
        // buffers so no background copy can touch unmapped memory.
        self.staging_worker.take();
        for signal in &mut self.pending_staging_signals {
            if let Some(signal) = signal.take() {
                signal.retired();
            }
        }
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
                let mut card = Card {
                    device,
                    path: path.clone(),
                    monotonic_flip_timestamps: false,
                };
                card.monotonic_flip_timestamps = card
                    .get_driver_capability(DriverCapability::MonotonicTimestamp)
                    .is_ok_and(|value| value != 0);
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

    fn make_memfd(name: &std::ffi::CStr, size: usize) -> OwnedFd {
        // SAFETY: valid C string name and standard flags.
        let fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
        assert!(fd >= 0, "memfd_create failed");
        // SAFETY: `fd` is freshly created.
        let owned = unsafe { OwnedFd::from_raw_fd(fd) };
        // SAFETY: `ftruncate` sets backing length on our memfd.
        let rc = unsafe { libc::ftruncate(owned.as_raw_fd(), size as libc::off_t) };
        assert_eq!(rc, 0, "ftruncate failed");
        owned
    }

    fn poll_readable(fd: RawFd, timeout_ms: i32) -> bool {
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: valid single pollfd entry.
        let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
        rc > 0 && (pfd.revents & libc::POLLIN) != 0
    }

    #[test]
    fn test_async_staging_worker_waits_for_fence_copies_rows_and_wakes_eventfd() {
        let worker = AsyncStagingWorker::spawn().expect("spawn staging worker");
        let width = 4u32;
        let height = 3u32;
        let src_stride = 24u32; // 16 active bytes + 8 bytes padding
        let dst_pitch = 32u32; // 16 active bytes + 16 bytes padding
        let src_len = (src_stride * height) as usize;
        let dst_len = (dst_pitch * height) as usize;

        let src_fd = make_memfd(c"tessera-stage-src", src_len);
        let dst_fd = make_memfd(c"tessera-stage-dst", dst_len);

        // Populate source rows with deterministic pixel patterns and sentinel padding.
        {
            let mut src_map =
                StagingBufferMapping::mmap_rw(src_fd.as_raw_fd(), 0, src_len).expect("map src");
            let buf = src_map.as_mut_slice();
            buf.fill(0xAA);
            for row in 0..height as usize {
                for col in 0..(width as usize * 4) {
                    buf[row * src_stride as usize + col] = ((row * 31 + col + 1) & 0xff) as u8;
                }
            }
        }
        let dst_mapping =
            StagingBufferMapping::mmap_rw(dst_fd.as_raw_fd(), 0, dst_len).expect("map dst");

        let fence = new_nonblocking_eventfd().expect("fence eventfd");
        let fence_for_worker = fence.try_clone().expect("clone fence");

        let submit_start = Instant::now();
        worker
            .try_submit(StagingJob {
                connector: "HDMI-A-1".to_owned(),
                slot_idx: 2,
                generation: 7,
                src_fd,
                acquire_fence: Some(fence_for_worker),
                width,
                height,
                src_stride,
                dst_pitch,
                dst_mapping,
                fence_timeout: Duration::from_secs(2),
            })
            .expect("non-blocking submit");
        assert!(
            submit_start.elapsed() < Duration::from_millis(20),
            "submit must never block waiting on acquire fence"
        );

        // Before the acquire fence signals, the worker must not complete or wake.
        assert!(
            !poll_readable(worker.wake_fd(), 25),
            "worker woke before acquire fence signaled"
        );

        // Signal the fence and wait for the eventfd wakeup.
        signal_eventfd(fence.as_raw_fd());
        assert!(
            poll_readable(worker.wake_fd(), 1000),
            "worker did not wake eventfd after fence signaled"
        );

        let mut results = worker.drain_results();
        assert_eq!(results.len(), 1);
        let mut item = results.pop().unwrap();
        assert_eq!(item.connector, "HDMI-A-1");
        assert_eq!(item.slot_idx, 2);
        assert_eq!(item.generation, 7);
        assert!(item.result.is_ok(), "copy failed: {:?}", item.result);

        let dst = item.dst_mapping.as_mut_slice();
        for row in 0..height as usize {
            for col in 0..(width as usize * 4) {
                assert_eq!(
                    dst[row * dst_pitch as usize + col],
                    ((row * 31 + col + 1) & 0xff) as u8
                );
            }
            for pad in (width as usize * 4)..dst_pitch as usize {
                assert_eq!(dst[row * dst_pitch as usize + pad], 0);
            }
        }
    }

    #[test]
    fn test_async_staging_worker_refuses_copy_on_fence_timeout() {
        let worker = AsyncStagingWorker::spawn().expect("spawn staging worker");
        let src_fd = make_memfd(c"tessera-stage-timeout-src", 64);
        let dst_fd = make_memfd(c"tessera-stage-timeout-dst", 64);
        {
            let mut src_map =
                StagingBufferMapping::mmap_rw(src_fd.as_raw_fd(), 0, 64).expect("map src");
            src_map.as_mut_slice().fill(0x55);
        }
        let dst_mapping =
            StagingBufferMapping::mmap_rw(dst_fd.as_raw_fd(), 0, 64).expect("map dst");
        let unsignaled_fence = new_nonblocking_eventfd().expect("unsignaled fence");

        worker
            .try_submit(StagingJob {
                connector: "DP-1".to_owned(),
                slot_idx: 0,
                generation: 1,
                src_fd,
                acquire_fence: Some(unsignaled_fence),
                width: 4,
                height: 4,
                src_stride: 16,
                dst_pitch: 16,
                dst_mapping,
                fence_timeout: Duration::from_millis(25),
            })
            .expect("submit");

        assert!(
            poll_readable(worker.wake_fd(), 1000),
            "worker did not wake after fence timeout"
        );
        let mut results = worker.drain_results();
        assert_eq!(results.len(), 1);
        let mut item = results.pop().unwrap();
        assert!(
            matches!(item.result, Err(DrmError::FlipTimeout)),
            "expected FlipTimeout, got {:?}",
            item.result
        );
        assert!(
            item.dst_mapping.as_mut_slice().iter().all(|&b| b == 0),
            "destination buffer must remain untouched when acquire fence times out"
        );
    }

    #[test]
    fn test_async_staging_worker_bounded_queue_backpressure() {
        let worker = AsyncStagingWorker::spawn().expect("spawn staging worker");
        let blocker_fence = new_nonblocking_eventfd().expect("blocker fence");

        let make_job = |slot_idx: usize, fence: OwnedFd| {
            let src_fd = make_memfd(c"tessera-stage-bp-src", 64);
            let dst_fd = make_memfd(c"tessera-stage-bp-dst", 64);
            let dst_mapping =
                StagingBufferMapping::mmap_rw(dst_fd.as_raw_fd(), 0, 64).expect("map dst");
            StagingJob {
                connector: "DP-2".to_owned(),
                slot_idx,
                generation: 1,
                src_fd,
                acquire_fence: Some(fence),
                width: 4,
                height: 4,
                src_stride: 16,
                dst_pitch: 16,
                dst_mapping,
                fence_timeout: Duration::from_millis(40),
            }
        };

        // Fill the worker (1 running + STAGING_WORKER_QUEUE_DEPTH queued); an
        // extra submission must fail immediately without blocking.
        let mut rejected = false;
        for idx in 0..(STAGING_WORKER_QUEUE_DEPTH + 4) {
            let fence = blocker_fence.try_clone().expect("clone fence");
            if worker.try_submit(make_job(idx, fence)).is_err() {
                rejected = true;
                break;
            }
        }
        assert!(rejected, "bounded staging queue must apply backpressure");
        signal_eventfd(blocker_fence.as_raw_fd());
        drop(worker);
    }

    #[test]
    fn test_select_free_staging_slot_never_aliases_occupied_slots() {
        // 4-slot ring where slots 0 (current), 1 (retiring), and 2 (ready) are
        // occupied; only slot 3 is safe for an in-flight copy.
        assert_eq!(
            select_free_staging_slot(0, 4, |idx| matches!(idx, 0..=2)),
            Some(3)
        );
        // Wraps around from `next = 3` when slot 3 is occupied and slot 1 is free.
        assert_eq!(
            select_free_staging_slot(3, 4, |idx| matches!(idx, 0 | 2 | 3)),
            Some(1)
        );
        // All 4 slots occupied yields None so caller applies Busy backpressure.
        assert_eq!(select_free_staging_slot(0, 4, |_| true), None);
        // Empty ring yields None.
        assert_eq!(select_free_staging_slot(0, 0, |_| false), None);
    }
}
