//! Hand-rolled Wayland server for tessera.
//!
//! Drives libwayland-server directly over FFI: it creates the display and
//! socket, advertises the core globals, and owns protocol object lifecycle. The
//! shm implementation and the core `wl_*` interface tables come from
//! libwayland-server; tessera implements the request handlers.
//!
//! libwayland callbacks receive the stable boxed `State` as a raw pointer.
//! Accessing human-seat fields through `State`'s `Deref<SeatRuntime>` creates
//! the same short-lived references that direct fields previously created.
//! The callback lifetime invariant is documented on `State`.
#![allow(dangerous_implicit_autorefs)]

mod app_frame;
mod extensions;
mod ffi;
mod keyboard;
mod protocol;
mod server;

#[cfg(test)]
mod tests;

pub use extensions::SecurityContextMetadata;
pub use extensions::{
    ShellBackdropBody, ShellCommand, ShellDock, ShellDockEdge, ShellHotZoneSlot, ShellLiveness,
    ShellOsd, ShellOsdKind, ShellPresentMode, ShellRequest, ShellReservation, ShellSessionAction,
    ShellSurface,
};
pub(crate) use protocol::*;
pub use server::{
    ClientCursorSurface, ClipboardError, Derived, DesktopFrameSets, KeyboardAccessibilityFilter,
    PresentedSurfaces, Signature, StickyState,
};

use std::ffi::{CStr, CString, c_void};
use std::ops::{Deref, DerefMut};
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd};
use std::os::raw::{c_int, c_ulong};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use tessera_primitives::completion::ReadCompletion;

use tessera_authority::interaction_domain::AuthorityTransfer;
use tessera_authority::interaction_domain::HUMAN_INTERACTION_DOMAIN;
use tessera_authority::interaction_domain::HUMAN_PRINCIPAL;
use tessera_authority::interaction_domain::HUMAN_SEAT;
use tessera_authority::interaction_domain::InteractionDomainBundle;
use tessera_authority::interaction_domain::InteractionDomainError;
use tessera_authority::interaction_domain::InteractionDomainId;
use tessera_authority::interaction_domain::InteractionDomainModel;
use tessera_authority::interaction_domain::InteractionDomainMutation;
use tessera_authority::interaction_domain::InteractionDomainMutationResult;
use tessera_authority::interaction_domain::InteractionDomainRevocation;
use tessera_authority::interaction_domain::InteractionDomainSnapshot;
use tessera_authority::interaction_domain::InteractionDomainTransactionReceipt;
use tessera_authority::interaction_domain::InteractionPrincipalId;
use tessera_authority::interaction_domain::PresentationTarget;
use tessera_authority::interaction_domain::SeatCapabilities;
use tessera_authority::interaction_domain::SeatId;
use tessera_authority::interaction_domain::TransferOptions;
use tessera_authority::interaction_domain::VirtualOutput;
use tessera_primitives::SurfaceDmabuf;
use tessera_primitives::SurfacePixels;

/// Security-visible phase of the ext-session-lock protocol.
///
/// Request acceptance hides normal content immediately. `Securing` persists
/// until a newly secure frame reaches every active output; only then may the
/// compositor emit `locked` and enter `Locked`. Keeping the presentation
/// receipt in the phase prevents impossible combinations such as "confirmed
/// but still waiting for the first frame".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionLockPhase {
    Unlocked,
    Securing {
        requested_at: std::time::Instant,
        frame_pending: bool,
    },
    Locked {
        frame_pending: bool,
    },
}

impl SessionLockPhase {
    fn begin(&mut self, now: std::time::Instant) {
        debug_assert_eq!(*self, Self::Unlocked);
        *self = Self::Securing {
            requested_at: now,
            frame_pending: false,
        };
    }

    pub(crate) fn is_active(self) -> bool {
        !matches!(self, Self::Unlocked)
    }

    pub(crate) fn is_confirmed(self) -> bool {
        matches!(self, Self::Locked { .. })
    }

    pub(crate) fn frame_pending(self) -> bool {
        matches!(
            self,
            Self::Securing {
                frame_pending: true,
                ..
            } | Self::Locked {
                frame_pending: true
            }
        )
    }

    pub(crate) fn request_secure_frame(&mut self) {
        match self {
            Self::Unlocked => {}
            Self::Securing { frame_pending, .. } | Self::Locked { frame_pending } => {
                *frame_pending = true;
            }
        }
    }

    pub(crate) fn expire_surface_grace(
        &mut self,
        now: std::time::Instant,
        grace: std::time::Duration,
    ) {
        if let Self::Securing {
            requested_at,
            frame_pending,
        } = self
            && now.duration_since(*requested_at) >= grace
        {
            *frame_pending = true;
        }
    }

    /// Record presentation of the requested secure frame.
    ///
    /// Returns `true` only for the first receipt, when the protocol's
    /// `locked` event becomes legal. Later receipts merely retire replacement
    /// or fallback-frame work while the session remains locked.
    pub(crate) fn secure_frame_presented(&mut self) -> bool {
        match *self {
            Self::Securing {
                frame_pending: true,
                ..
            } => {
                *self = Self::Locked {
                    frame_pending: false,
                };
                true
            }
            Self::Locked {
                frame_pending: true,
            } => {
                *self = Self::Locked {
                    frame_pending: false,
                };
                false
            }
            Self::Unlocked
            | Self::Securing {
                frame_pending: false,
                ..
            }
            | Self::Locked {
                frame_pending: false,
            } => false,
        }
    }

    pub(crate) fn unlock(&mut self) {
        *self = Self::Unlocked;
    }
}

/// Multi-plane (1..=4) dma-buf parameters backing a `wl_buffer`, or
/// accumulating in a `zwp_linux_buffer_params_v1`. Owns the imported file
/// descriptors for all planes.
struct DmabufBuffer {
    /// Monotonic identity independent of the `wl_resource` address. Wayland
    /// may recycle resource addresses after destruction, while renderer
    /// caches can legitimately outlive several in-flight frames.
    buffer_id: u64,
    fd: i32,
    width: i32,
    height: i32,
    drm_format: u32,
    modifier: u64,
    offset: u32,
    stride: u32,
    /// Auxiliary planes (plane indices 1..=3) for NV12/P010 or multi-plane RGB modifiers.
    extra_planes: [Option<tessera_primitives::dmabuf::DmabufPlane>; 3],
    /// Set once plane 0 has been added (`add`), so `create` can validate.
    have_plane: bool,
    /// Set if any two planes were added with disagreeing DRM modifiers.
    modifier_mismatch: bool,
    /// Set once any plane has recorded a modifier.
    have_modifier: bool,
    acquire_fence: std::cell::Cell<i32>,
    /// Deferred `wp_linux_drm_syncobj_v1` acquire point when the client
    /// committed before its GPU command materialized a fence (ADR-0266).
    /// Materialized lazily at first sample time.
    pending_syncobj_acquire:
        std::cell::RefCell<Option<(std::rc::Rc<extensions::SyncobjTimeline>, u64)>>,
    resource: *mut ffi::wl_resource,
    state: *mut State,
}

static NEXT_DMABUF_BUFFER_ID: AtomicU64 = AtomicU64::new(1);

fn next_dmabuf_buffer_id() -> u64 {
    let id = NEXT_DMABUF_BUFFER_ID.fetch_add(1, Ordering::Relaxed);
    if id == 0 {
        NEXT_DMABUF_BUFFER_ID.fetch_add(1, Ordering::Relaxed)
    } else {
        id
    }
}

impl DmabufBuffer {
    fn empty(state: *mut State) -> DmabufBuffer {
        DmabufBuffer {
            buffer_id: next_dmabuf_buffer_id(),
            fd: -1,
            width: 0,
            height: 0,
            drm_format: 0,
            modifier: 0,
            offset: 0,
            stride: 0,
            extra_planes: [None; 3],
            have_plane: false,
            modifier_mismatch: false,
            have_modifier: false,
            acquire_fence: std::cell::Cell::new(-1),
            pending_syncobj_acquire: std::cell::RefCell::new(None),
            resource: std::ptr::null_mut(),
            state,
        }
    }

    /// Return the materialized `sync_file` acquire fence fd, lazily and
    /// non-blockingly exporting any deferred `wp_linux_drm_syncobj_v1` acquire
    /// point (ADR-0302 `[INV-ARCH-102]`). If the client's future point has not
    /// materialized yet, `pending_syncobj_acquire` is retained for retry on the
    /// next non-blocking probe.
    fn resolved_acquire_fence(&self) -> i32 {
        let current = self.acquire_fence.get();
        if current >= 0 {
            return current;
        }
        let deferred = self.pending_syncobj_acquire.borrow().clone();
        if let Some((timeline, point)) = deferred
            && let Some(sync_file) = timeline.try_export_point_sync_file(point)
        {
            self.pending_syncobj_acquire.borrow_mut().take();
            let fd = std::os::fd::IntoRawFd::into_raw_fd(sync_file);
            self.acquire_fence.set(fd);
            return fd;
        }
        -1
    }

    /// Non-blocking readiness check for this dma-buf's explicit acquire fence
    /// (ADR-0302 `[INV-ARCH-103]`). Returns `true` when no explicit acquire
    /// fence is attached or the fence has already signaled.
    pub(crate) fn is_acquire_ready(&self) -> bool {
        let fd = self.resolved_acquire_fence();
        if fd >= 0 {
            return extensions::sync_file_is_signaled(fd);
        }
        self.pending_syncobj_acquire.borrow().is_none()
    }

    fn duplicate(&self) -> Option<DmabufBuffer> {
        let fd = unsafe { dup(self.fd) };
        let src_fence = self.acquire_fence.get();
        let acquire_fence = if src_fence >= 0 {
            unsafe { dup(src_fence) }
        } else {
            -1
        };
        if fd < 0 || (src_fence >= 0 && acquire_fence < 0) {
            if fd >= 0 {
                unsafe { libc_close(fd) };
            }
            return None;
        }
        let mut extra_planes: [Option<tessera_primitives::dmabuf::DmabufPlane>; 3] = [None; 3];
        for (i, plane) in self.extra_planes.iter().enumerate() {
            if let Some(p) = plane {
                let dup_fd = unsafe { dup(p.fd) };
                if dup_fd < 0 {
                    if fd >= 0 {
                        unsafe { libc_close(fd) };
                    }
                    if acquire_fence >= 0 {
                        unsafe { libc_close(acquire_fence) };
                    }
                    for prev in extra_planes.iter().take(i).flatten() {
                        if prev.fd >= 0 {
                            unsafe { libc_close(prev.fd) };
                        }
                    }
                    return None;
                }
                extra_planes[i] = Some(tessera_primitives::dmabuf::DmabufPlane {
                    fd: dup_fd,
                    offset: p.offset,
                    stride: p.stride,
                });
            }
        }
        let pending = self.pending_syncobj_acquire.borrow().clone();
        Some(DmabufBuffer {
            buffer_id: self.buffer_id,
            fd,
            width: self.width,
            height: self.height,
            drm_format: self.drm_format,
            modifier: self.modifier,
            offset: self.offset,
            stride: self.stride,
            extra_planes,
            have_plane: self.have_plane,
            modifier_mismatch: self.modifier_mismatch,
            have_modifier: self.have_modifier,
            acquire_fence: std::cell::Cell::new(acquire_fence),
            pending_syncobj_acquire: std::cell::RefCell::new(pending),
            resource: self.resource,
            state: self.state,
        })
    }
}

impl Drop for DmabufBuffer {
    fn drop(&mut self) {
        if self.fd >= 0 {
            unsafe { libc_close(self.fd) };
        }
        for plane in self.extra_planes.into_iter().flatten() {
            if plane.fd >= 0 {
                unsafe { libc_close(plane.fd) };
            }
        }
        let fence = self.acquire_fence.get();
        if fence >= 0 {
            unsafe { libc_close(fence) };
        }
    }
}

/// Upper bound for holding back an unsignaled dma-buf commit before forcing
/// promotion (250 ms, ADR-0302 `[INV-ARCH-103]`). Prevents permanent starvation
/// if a buggy driver or client never signals its acquire fence.
pub(crate) const STAGED_DMABUF_HOLD_DEADLINE_NS: u64 = 250_000_000;

#[derive(Default)]
struct StagedCommitDamage {
    rects: Vec<tessera_primitives::Rect>,
    full: bool,
}

/// Single-slot latest-wins dma-buf commit held back until its explicit acquire
/// fence signals so a slow GPU client never stalls the compositor's 120 Hz
/// render pass (ADR-0302 `[INV-ARCH-103]`).
pub(crate) struct StagedDmabufCommit {
    pub(crate) dmabuf: DmabufBuffer,
    pub(crate) buffer: *mut ffi::wl_resource,
    pub(crate) release_callbacks: Vec<*mut ffi::wl_resource>,
    pub(crate) syncobj_release: Option<extensions::SyncobjRelease>,
    pub(crate) frame_callbacks: Vec<*mut ffi::wl_resource>,
    pub(crate) presentation_feedback: Vec<*mut ffi::wl_resource>,
    /// Damage since the last live buffer, including superseded staged commits.
    damage: StagedCommitDamage,
    /// `wl_event_source` registered on the Wayland epoll loop watching the
    /// materialized `sync_file` fd for `WL_EVENT_READABLE` (zero-polling wakeup).
    pub(crate) fence_event_source: *mut c_void,
    pub(crate) staged_at_ns: u64,
}

/// Which outputs still hold a read or scanout reference to a retired client
/// buffer (ADR-0265).
pub(crate) enum PendingReleaseOutputs {
    /// Presented across an unscoped/all-output pass when no output list was
    /// available.
    All,
    /// Presented on a concrete non-empty set of output connectors.
    Outputs(std::collections::BTreeSet<String>),
    /// All output contributions are known, but a completion fence is live.
    Completion,
}

struct RetiredBufferRelease {
    buffer: *mut ffi::wl_resource,
    release_callbacks: Vec<*mut ffi::wl_resource>,
    syncobj_release: Option<extensions::SyncobjRelease>,
    pending_outputs: PendingReleaseOutputs,
    /// Shared ownership avoids losing a completion dependency on fd exhaustion.
    read_completions: Vec<ReadCompletion>,
}

/// Which protocol interface the selection's `source` resource belongs to.
/// The two clipboard families define *different* event opcodes for the same
/// logical operations (`send`/`cancelled`), so every event posted to a
/// selection source must be marshalled for the interface the client actually
/// bound — posting a `wl_data_source` opcode to an
/// `ext_data_control_source_v1` (or vice versa) desynchronises the client's
/// protocol stream. Selections may be created by either family and read by
/// either family; the kind travels with the selection and with every offer
/// built from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum SelectionSourceKind {
    /// `wl_data_source` — events: target=0, send=1, cancelled=2.
    #[default]
    WlDataSource,
    /// `ext_data_control_source_v1` — events: send=0, cancelled=1.
    DataControl,
}

/// The active clipboard selection and its advertised MIME types. A selection
/// is owned either by a client's `wl_data_source` / data-control source, or
/// by immutable compositor payloads, and is advertised to the focused client
/// through `wl_data_offer` and to clipboard managers through
/// `ext_data_control_offer_v1`.
struct Selection {
    source: *mut ffi::wl_resource,
    /// Interface family of `source`; decides event opcodes. `WlDataSource`
    /// is the default so a null-source (compositor-owned) selection needs no
    /// special casing — nothing is ever posted to a null source.
    source_kind: SelectionSourceKind,
    mime_types: Vec<String>,
    /// Immutable compositor-owned payloads. Client-owned selections leave
    /// this unset and transfer through the source's `send` instead.
    owned: Option<OwnedSelection>,
}

impl Selection {
    /// Post `cancelled` to the owning source, marshalled for its actual
    /// interface. No-op for compositor-owned selections. Send marshalling
    /// lives with the offers (each carries its own `source_kind` copy),
    /// because an offer can outlive the selection it was built from.
    pub(crate) unsafe fn post_cancelled(&self) {
        unsafe {
            if self.source.is_null() {
                return;
            }
            let opcode = match self.source_kind {
                SelectionSourceKind::WlDataSource => ffi::WL_DATA_SOURCE_CANCELLED,
                SelectionSourceKind::DataControl => ffi::EXT_DATA_CONTROL_SOURCE_V1_CANCELLED,
            };
            ffi::wl_resource_post_event(self.source, opcode);
        }
    }
}

/// One immutable snapshot of compositor-owned clipboard data. Offers retain
/// this snapshot independently, so replacing the current selection cannot
/// invalidate an already-issued capability.
#[derive(Clone)]
struct OwnedSelection {
    payloads: std::sync::Arc<Vec<(String, std::sync::Arc<[u8]>)>>,
}

impl OwnedSelection {
    fn payload(&self, mime_type: &str) -> Option<std::sync::Arc<[u8]>> {
        self.payloads
            .iter()
            .find_map(|(mime, bytes)| (mime == mime_type).then(|| std::sync::Arc::clone(bytes)))
    }
}

/// Server-owned state attached to each `wl_data_source`. Keeping the back
/// pointer here lets the destroy callback invalidate clipboard/drag state
/// before freeing the MIME list.
pub(crate) struct DataSourceRec {
    pub(crate) state: *mut State,
    pub(crate) mime_types: Vec<String>,
    pub(crate) actions: u32,
    pub(crate) actions_set: bool,
    pub(crate) used_for_drag: bool,
    pub(crate) toplevel_drag: *mut ffi::wl_resource,
}

/// One offer introduced to a destination data device. Selection offers and
/// drag offers share the transfer path, while `is_drag` gates target feedback.
struct DataOfferRec {
    state: *mut State,
    version: u32,
    source: *mut ffi::wl_resource,
    /// Interface family of `source` — see [`SelectionSourceKind`]. The offer
    /// outlives the selection it was built from, so the kind is copied here
    /// at creation; a `receive` after the source is destroyed sees a null
    /// `source` and fails closed regardless of kind.
    source_kind: SelectionSourceKind,
    owned: Option<OwnedSelection>,
    is_drag: bool,
    accepted: bool,
    destination_actions: u32,
    preferred_action: u32,
    selected_action: u32,
    dropped: bool,
    finished: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DragOriginDevice {
    Pointer,
    Touch { id: i32 },
}

/// Active drag-and-drop implicit grab.
#[derive(Clone, Copy)]
pub(crate) struct DragState {
    pub(crate) source: *mut ffi::wl_resource,
    pub(crate) origin: *mut ffi::wl_resource,
    pub(crate) focus: *mut ffi::wl_resource,
    pub(crate) target_device: *mut ffi::wl_resource,
    pub(crate) offer: *mut ffi::wl_resource,
    pub(crate) icon: *mut ffi::wl_resource,
    pub(crate) origin_device: DragOriginDevice,
    pub(crate) attached_toplevel: *mut ffi::wl_resource,
    pub(crate) toplevel_offset: (i32, i32),
}

/// Accumulated `xdg_positioner` state used to compute a popup's placement
/// relative to its parent surface. Only the fields real-world clients set
/// (size, anchor rect, offset) are tracked; anchor edge and gravity default to
/// the common "top-left" so menus and tooltips place predictably.
#[derive(Default)]
struct PositionerState {
    size: Option<tessera_primitives::Size>,
    anchor_rect: Option<tessera_primitives::Rect>,
    anchor: u32,
    gravity: u32,
    constraint_adjustment: u32,
    offset: tessera_primitives::Point,
    reactive: bool,
    parent_size: Option<tessera_primitives::Size>,
    parent_configure: Option<u32>,
}

#[derive(Default)]
struct RegionRec {
    rects: Vec<tessera_primitives::Rect>,
}

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: i16,
    revents: i16,
}

const POLLIN: i16 = 0x0001;

// Minimal close()/poll() without pulling the libc crate.
unsafe extern "C" {
    fn close(fd: std::os::raw::c_int) -> std::os::raw::c_int;
    fn dup(fd: std::os::raw::c_int) -> std::os::raw::c_int;
    fn malloc(size: usize) -> *mut c_void;
    fn free(ptr: *mut c_void);
    fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
    fn poll(fds: *mut PollFd, nfds: c_ulong, timeout: c_int) -> c_int;
}
pub(crate) unsafe fn libc_close(fd: i32) {
    unsafe {
        close(fd);
    }
}

/// Non-blocking check whether a Linux `sync_file` has already signaled.
pub(crate) fn sync_file_is_signaled(fd: i32) -> bool {
    if fd < 0 {
        return false;
    }
    let mut pfd = PollFd {
        fd,
        events: POLLIN,
        revents: 0,
    };
    let rc = unsafe { poll(&mut pfd, 1, 0) };
    rc > 0 && (pfd.revents & POLLIN) != 0
}

/// `struct timespec` as `clock_gettime` writes it. `tv_sec`/`tv_nsec` are
/// `c_long`, which is 64-bit on every supported Linux target.
#[repr(C)]
struct Timespec {
    tv_sec: std::os::raw::c_long,
    tv_nsec: std::os::raw::c_long,
}

unsafe extern "C" {
    fn clock_gettime(clock_id: std::os::raw::c_int, tp: *mut Timespec) -> std::os::raw::c_int;
}

/// `CLOCK_MONOTONIC`, the clock `wp_presentation` advertises to clients.
const CLOCK_MONOTONIC: std::os::raw::c_int = 1;

/// The compositor's real presentation clock, in nanoseconds on
/// `CLOCK_MONOTONIC` — the clock id the `wp_presentation.clock` event
/// announces. `wp_presentation_feedback.presented` timestamps are published on
/// this clock so a client can derive presentation latency by subtracting its
/// own `CLOCK_MONOTONIC` reading (ADR-0122, `[INV-PACE-02]`). Returns 0 when
/// the clock cannot be read; a 0 timestamp is the protocol's "unknown" value.
pub fn monotonic_ns() -> u64 {
    let mut ts = Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    let rc = unsafe { clock_gettime(CLOCK_MONOTONIC, &mut ts) };
    if rc != 0 {
        return 0;
    }
    (ts.tv_sec as u64)
        .saturating_mul(1_000_000_000)
        .saturating_add(ts.tv_nsec as u64)
}

/// Monotonic clock timestamp in milliseconds (`CLOCK_MONOTONIC`).
///
/// Shared across `wl_surface.frame` and `wp_presentation` so that presentation
/// and client frame pacing operate on the same time base.
pub fn monotonic_ms() -> u32 {
    (monotonic_ns() / 1_000_000) as u32
}

/// A compositor-invented placement offset (ADR-0131). Recorded when a newly
/// mapped toplevel's resolved origin exactly collides with a live window's
/// origin and the window was shifted diagonally to a free origin instead.
/// Session-scoped by construction: never serialized, and folded back before
/// any geometry is persisted, so the nudge cannot drift across sessions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlacementNudge {
    /// The origin the placement policy resolved before nudging. This is the
    /// position persistence remembers.
    pub base: tessera_primitives::Point,
    /// The shifted origin actually assigned at map. Persistence folds back to
    /// `base` only while the window still rests exactly here.
    pub nudged: tessera_primitives::Point,
}

/// A client surface: its pending buffer, the last committed contents copied out
/// of shm, and its xdg role.
pub struct SurfaceRec {
    pub resource: *mut ffi::wl_resource,
    client_id: tessera_authority::interaction_domain::ClientId,
    pending_buffer: *mut ffi::wl_resource,
    pending_buffer_set: bool,
    pending_attach_offset: tessera_primitives::Point,
    attach_offset: tessera_primitives::Point,
    pub mapped: bool,
    pub width: i32,
    pub height: i32,
    /// Logical position of the window rect's top-left corner in compositor
    /// space. For surfaces without a client-declared window geometry this is
    /// also the buffer's draw origin; for CSD surfaces that exclude shadows
    /// via `set_window_geometry` the buffer is drawn up-left of this point
    /// (see `surface_draw_origin`). Assigned at map by the inline placement
    /// policy: rule/remembered/session geometry, a fallback diagonal cascade,
    /// and a collision nudge when the resolved origin is already taken
    /// (ADR-0131).
    pub position: tessera_primitives::Point,
    /// Last committed contents, tightly packed BGRA8, copied out of the client
    /// shm buffer at commit so the buffer can be released immediately.
    pixels: snapshot::Snapshot,
    /// Bumped on every commit that updates content (shm or dma-buf).
    generation: u64,
    /// Bumped on every commit that changes input_region, window_geometry,
    /// viewport, buffer_transform, buffer_scale, or subsurface offset (ADR-0300).
    state_generation: u64,
    /// True when the committed content is a dma-buf (`dmabuf` holds it),
    /// false when it is the CPU-copied `pixels` from shm.
    content_is_dmabuf: bool,
    /// Whether the committed shm buffer was an XRGB format, whose padding byte
    /// is forced opaque at ingest. shm pixels are stored as BGRA8 without a
    /// format tag, so this is the only record that the content cannot show
    /// anything through (ADR-0183).
    shm_opaque: bool,
    /// Compositor-owned duplicate of the committed dma-buf metadata and fd.
    /// The client wl_buffer is released immediately after this duplicate is
    /// made, so its later destruction cannot leave a dangling resource ptr.
    dmabuf: Option<DmabufBuffer>,
    current_buffer: *mut ffi::wl_resource,
    surface_version: i32,
    xdg_toplevel_version: i32,
    xdg_suspended: bool,
    alpha_modifier: *mut ffi::wl_resource,
    pending_alpha_multiplier: f32,
    alpha_multiplier: f32,
    color_representation_res: *mut ffi::wl_resource,
    pending_color_representation: tessera_primitives::color::ColorRepresentation,
    color_representation: tessera_primitives::color::ColorRepresentation,
    fifo_res: *mut ffi::wl_resource,
    pending_fifo_set_barrier: bool,
    pending_fifo_wait_barrier: bool,
    fifo_barrier_pending: bool,
    fifo_wait_blocked: bool,
    commit_timer_res: *mut ffi::wl_resource,
    pending_commit_timestamp_ns: Option<u64>,
    commit_timestamp_ns: Option<u64>,
    xdg_dialog_res: *mut ffi::wl_resource,
    current_release_callbacks: Vec<*mut ffi::wl_resource>,
    pending_release_callbacks: Vec<*mut ffi::wl_resource>,
    last_preferred_scale: Option<i32>,
    last_preferred_transform: Option<u32>,
    current_syncobj_release: Option<extensions::SyncobjRelease>,
    /// Output connectors that have sampled or scanned out `current_buffer` in
    /// the current buffer lifetime (ADR-0265). An unpresented buffer (empty
    /// set and `current_buffer_presented_all == false`) superseded in the same
    /// vblank interval is released immediately (`[INV-ARCH-70]`).
    current_buffer_presented_outputs: std::collections::BTreeSet<String>,
    current_buffer_presented_all: bool,
    drm_syncobj: *mut c_void,
    committed_acquire_fence: i32,
    committed_syncobj_acquire: Option<(std::rc::Rc<extensions::SyncobjTimeline>, u64)>,
    committed_syncobj_release: Option<extensions::SyncobjRelease>,
    /// Latest committed dma-buf held back while its explicit acquire fence is
    /// still unsignaled (ADR-0302 `[INV-ARCH-103]`).
    /// Front advancing dma-buf commit held back until its explicit acquire fence
    /// signals so a slow GPU client never stalls the compositor's 120 Hz render
    /// pass (ADR-0302 `[INV-ARCH-103]`). Never evicted by a newer unsignaled
    /// commit on client surfaces, preventing livelock under `IMMEDIATE` /
    /// `MAILBOX` presentation when GPU render time exceeds CPU submit interval.
    staged_dmabuf: Option<StagedDmabufCommit>,
    /// Back latest-wins dma-buf commit queued behind `staged_dmabuf` while the
    /// front commit's acquire fence is still in flight. Slides into
    /// `staged_dmabuf` as soon as the front commit promotes.
    queued_staged_dmabuf: Option<StagedDmabufCommit>,
    pub(crate) frame_callbacks: Vec<*mut ffi::wl_resource>,
    pub(crate) pending_frame_callbacks: Vec<*mut ffi::wl_resource>,
    /// `wp_presentation_feedback` objects awaiting the frame that carries the
    /// surface's next commit. They are completed with a real presentation
    /// timestamp once that frame reaches the display, or discarded if the
    /// surface goes away first (ADR-0122, `[INV-PACE-02]`). The list is drained
    /// on completion and unlinked by `feedback_resource_destroy` when a client
    /// or a teardown frees the object, so no entry outlives its resource.
    pub(crate) presentation_feedback: Vec<*mut ffi::wl_resource>,
    pub(crate) pending_presentation_feedback: Vec<*mut ffi::wl_resource>,
    /// Accepted submissions are independent of subsequent surface commits.
    submitted_feedback: Vec<(tessera_primitives::completion::FlipReceipt, FeedbackBatch)>,
    // xdg-shell role state.
    xdg_surface: *mut ffi::wl_resource,
    xdg_toplevel: *mut ffi::wl_resource,
    xdg_decoration: *mut ffi::wl_resource,
    xdg_popup: *mut ffi::wl_resource,
    popup_parent: *mut SurfaceRec,
    popup_grabbed: bool,
    /// Routed seat that owns this popup's explicit grab. A grabbing popup is
    /// the keyboard-focus target for this seat from map until dismissal.
    popup_grab_seat: Option<SeatId>,
    cursor_role: bool,
    drag_icon_role: bool,
    /// The permanent input-popup role. The protocol object may be destroyed,
    /// but a Wayland surface role remains assigned for the surface lifetime.
    input_popup_role: bool,
    /// Active `InputPopupRec`, owned by its protocol resource.
    input_popup_surface: *mut c_void,
    /// ext-session-lock role record, owned by the protocol resource.
    session_lock_surface: *mut c_void,
    /// `tessera_shell_panel_v1` role record (ADR-0297), owned by the
    /// protocol resource.
    shell_panel: *mut c_void,
    xdg_configured: bool,
    xdg_configure_acked: bool,
    pending_xdg_configures: Vec<u32>,
    display: *mut ffi::wl_display,
    /// Back-pointer to the server State. Lets `surface_resource_destroy`
    /// detach this rec from `state.surfaces` and reclaim the box without
    /// holding a borrow across libwayland callbacks.
    state: *mut State,
    /// Slot index in `state.surfaces`. Used to null the entry in O(1) on
    /// destroy. Focus-driven raises update this index when they move a live
    /// pointer to the end of the stacking vector.
    index: usize,
    // ----- subsurface state -----
    /// Parent surface if this is a subsurface, null otherwise. A subsurface
    /// does not get an xdg role; its parent must be a mapped toplevel (or a
    /// subsurface of one) for it to appear on screen.
    parent: *mut SurfaceRec,
    /// Children that are subsurfaces of this surface. Order within the list is
    /// the stacking order protocol requests dictate via `place_above` /
    /// `place_below`; M2 approximates this with an "above_parent" flag per
    /// child rather than a true z-sorted tree.
    children: Vec<*mut SurfaceRec>,
    /// Offset relative to the parent's top-left, set by
    /// `wl_subsurface.set_position`. Defaults to (0, 0).
    subsurface_offset: tessera_primitives::Point,
    /// Whether this subsurface renders above (true) or below (false) its
    /// parent. Defaults to above; `place_below` flips it.
    subsurface_above_parent: bool,
    subsurface_sync: bool,
    subsurface_cached_commit: bool,
    subsurface_applying_cached: bool,
    // ----- toplevel window state -----
    /// Per-toplevel metadata. Populated when the toplevel role is acquired
    /// (`xdg_surface.get_toplevel`) and updated by `set_title`,
    /// `set_app_id`, `set_min_size`, `set_max_size`, `set_parent`, and the
    /// maximized/fullscreen transitions. Sent back to the client in the
    /// states array of subsequent `xdg_toplevel.configure` events.
    pub window: tessera_desktop::window::Window,
    /// Imported xdg-foreign object that most recently established
    /// `window.parent`; null for xdg_toplevel.set_parent and unparented
    /// windows. This makes relationship revocation precise.
    foreign_parent_owner: *mut ffi::wl_resource,
    /// Tiling target (ADR-0024): the layout rect the tiling policy last
    /// configured this surface to, or `None` when not under active tiling.
    /// The apply path reconfigures only when the target moves.
    pub layout_target: Option<tessera_primitives::Rect>,
    /// Saved floating position and size prior to maximizing or full-screening,
    /// restored when unmaximized/unfullscreened. Always `None` while floating
    /// and never stores a zero-sized rectangle.
    pub saved_floating_rect: Option<tessera_primitives::Rect>,
    /// Saved pre-minimize position and size while `window.minimized` is true.
    /// Kept strictly separate from `saved_floating_rect` so minimize/unminimize
    /// never clobbers or leaks maximize/fullscreen floating geometry.
    pub saved_minimize_rect: Option<tessera_primitives::Rect>,
    /// Size the compositor handed out with the most recent maximize/fullscreen
    /// restore configure. While set, a client commit that still carries a
    /// different size is a pre-resize stale buffer (clients acknowledge the
    /// configure long before they resize), not a legitimate resize: commit
    /// must keep the compositor-owned size instead of latching the stale one,
    /// or a later focus/decoration `reconfigure_with_state` would replay the
    /// maximized geometry back and the window would never shrink. Cleared when
    /// the client commits the restored size, when the window re-enters a
    /// state, or when an explicit size configure supersedes the restore.
    pub restore_pending_size: Option<tessera_primitives::Size>,
    /// The maximized/fullscreen size we are restoring *from* while
    /// `restore_pending_size` is armed. A commit that still carries this stale
    /// layout size is ignored as a pre-resize buffer, whereas a commit that has
    /// already resized away from it (including cell-snapped terminals or
    /// min-size-clamped clients that do not match `restore_pending_size`
    /// pixel-for-pixel) is accepted and retires the restore guard.
    pub restore_stale_size: Option<tessera_primitives::Size>,
    /// A size `xdg_toplevel.configure` an interactive resize still owes the
    /// client, coalesced to at most one per `State::dispatch` pass.
    ///
    /// A pointer delivers several motion events per refresh interval; posting a
    /// configure for each made the client rebuild its buffer several times for
    /// one displayed frame, and the intermediate sizes were never composited.
    /// The compositor's own model keeps every size (it is what the scene draws);
    /// only the wire message is deduplicated. `None` means no configure is owed.
    pub pending_configure_size: Option<tessera_primitives::Size>,
    /// Session-scoped placement nudge (ADR-0131): the window was placed with a
    /// compositor-invented diagonal offset because its resolved origin collided
    /// with a live window's origin, and `(base, nudged)` is the fold-back pair.
    /// The offset is never persisted: both persistence sites fold the origin
    /// back to `base` while the window still rests at `nudged`. A user- or
    /// agent-driven reposition (interactive move/resize, `set-geometry`)
    /// consumes it, because from then on the user owns the position. Policy
    /// moves (tiling, maximize/fullscreen, minimize) leave it set; the
    /// fold-back's exact-origin guard keeps a stale record inert.
    pub placement_nudge: Option<PlacementNudge>,
    // ----- wp_viewport state -----
    /// Source rectangle in surface pixel coords, or None for "whole buffer".
    /// Set by `wp_viewport.set_source`. Coordinates arrive as 24.8
    /// fixed-point; we store them as f32.
    pub viewport_src: Option<tessera_primitives::Rect>,
    pending_viewport_src: Option<Option<tessera_primitives::Rect>>,
    /// Destination size in logical pixels, or None for "source size".
    /// Set by `wp_viewport.set_destination`.
    pub viewport_dst: Option<tessera_primitives::Size>,
    pending_viewport_dst: Option<Option<tessera_primitives::Size>>,
    viewport_resource: *mut ffi::wl_resource,
    // ----- wp_fractional_scale_v1 state -----
    /// The `wp_fractional_scale_v1` resource bound for this surface, if any.
    /// The server posts `preferred_scale` here when the output's scale changes.
    pub fractional_scale: *mut ffi::wl_resource,
    // ----- wp_color_management_v1 state -----
    /// The `wp_color_management_surface_v1` resource bound for this surface,
    /// if any.
    pub color_management: *mut ffi::wl_resource,
    /// The `wp_color_management_surface_feedback_v1` resource, if any.
    pub color_feedback: *mut ffi::wl_resource,
    /// Pending image description from `set_image_description`, applied at
    /// commit. `None` pending means no change; the inner `None` means the
    /// client unset the tag (back to the sRGB default).
    pending_image_description: Option<Option<tessera_primitives::color::ContentColor>>,
    /// Committed image description; `None` is the protocol-default sRGB.
    image_description: Option<tessera_primitives::color::ContentColor>,
    // ----- wp_tearing_control_v1 state -----
    /// The `wp_tearing_control_v1` resource bound for this surface, if any.
    pub tearing_control: *mut ffi::wl_resource,
    /// Pending presentation hint from `wp_tearing_control_v1.set_presentation_hint`, applied at commit.
    pub(crate) pending_presentation_hint: tessera_primitives::PresentationHint,
    /// Committed presentation hint (vsync by default, or async for tearing).
    pub(crate) presentation_hint: tessera_primitives::PresentationHint,
    // ----- wp_content_type_v1 state -----
    /// The `wp_content_type_v1` resource bound for this surface, if any.
    pub(crate) content_type_object: *mut ffi::wl_resource,
    /// Pending content type from `set_content_type` (or `destroy`), applied
    /// at commit.
    pub(crate) pending_content_type: tessera_primitives::ContentType,
    /// Committed content type.
    pub(crate) content_type: tessera_primitives::ContentType,
    /// Committed xdg-shell window geometry (excluding client shadows). Its
    /// size is the window rect's size; its origin is the frame inset by
    /// which the buffer sits up-left of the window rect (see
    /// `surface_draw_origin`).
    window_geometry: Option<tessera_primitives::Rect>,
    pending_window_geometry: Option<tessera_primitives::Rect>,
    /// `None` means the whole surface accepts input; `Some` is the union of
    /// rectangles copied from the last committed `wl_region`.
    input_region: Option<Vec<tessera_primitives::Rect>>,
    pending_input_region: Option<Option<Vec<tessera_primitives::Rect>>>,
    /// `None` means no opacity guarantee; `Some` is the union of rectangles
    /// copied from the last committed `wl_region`, in surface-local logical
    /// coordinates. Unlike the input-region default, a null opaque region is
    /// deliberately empty.
    opaque_region: Option<Vec<tessera_primitives::Rect>>,
    pending_opaque_region: Option<Option<Vec<tessera_primitives::Rect>>>,
    // ----- pending buffer transform / scale -----
    /// Pending buffer transform from `wl_surface.set_buffer_transform`,
    /// applied on the next commit.
    pending_transform: tessera_primitives::Transform,
    buffer_transform: tessera_primitives::Transform,
    /// Pending buffer scale from `wl_surface.set_buffer_scale`.
    pending_scale: i32,
    buffer_scale: i32,
    // ----- damage tracking -----
    /// Damage rectangles accumulated by `wl_surface.damage` since the last
    /// commit, in surface-local logical coordinates. Empty means no usable
    /// rectangle survived; [`Self::pending_damage_reported`] distinguishes
    /// "the client reported nothing" from "everything it reported clipped
    /// away".
    pending_damage: Vec<tessera_primitives::Rect>,
    /// Raw buffer-coordinate rectangles accumulated by
    /// `wl_surface.damage_buffer`. Kept separate until commit because buffer
    /// scale/transform requests may be interleaved with damage requests.
    pending_buffer_damage: Vec<tessera_primitives::Rect>,
    /// Whether the client issued any damage request since the last commit.
    /// This distinguishes "no damage information" — a new buffer means the
    /// whole surface changed and must be copied in full — from "damage was
    /// reported but every rectangle clipped away" — a no-op for the visible
    /// surface, not a licence to copy a whole alternating buffer over it.
    pending_damage_reported: bool,
    /// Damage accumulated across every commit since the last successfully
    /// presented compositor frame, surfaced via `Server::toplevel_frames`.
    /// Multiple client commits can be dispatched before one render, so
    /// replacing this at each commit would make both texture upload and KMS
    /// damage miss earlier changed pixels.
    committed_damage: Vec<tessera_primitives::Rect>,
    /// Empty `committed_damage` normally means no outstanding damage. This
    /// flag distinguishes the conservative "damage is unknown/full" state.
    committed_damage_full: bool,
}

impl SurfaceRec {
    fn forget_dmabuf_resource(&mut self, resource: *mut ffi::wl_resource) {
        if self.pending_buffer == resource {
            self.pending_buffer = std::ptr::null_mut();
            self.pending_buffer_set = false;
        }
        if self.current_buffer == resource {
            self.current_buffer = std::ptr::null_mut();
        }
        if let Some(staged) = &mut self.staged_dmabuf
            && staged.buffer == resource
        {
            staged.buffer = std::ptr::null_mut();
        }
        if let Some(staged) = &mut self.queued_staged_dmabuf
            && staged.buffer == resource
        {
            staged.buffer = std::ptr::null_mut();
        }
    }

    fn forget_buffer_release_callback(&mut self, resource: *mut ffi::wl_resource) {
        self.pending_release_callbacks.retain(|&cb| cb != resource);
        self.current_release_callbacks.retain(|&cb| cb != resource);
        if let Some(staged) = &mut self.staged_dmabuf {
            staged.release_callbacks.retain(|&cb| cb != resource);
        }
        if let Some(staged) = &mut self.queued_staged_dmabuf {
            staged.release_callbacks.retain(|&cb| cb != resource);
        }
    }

    fn new(resource: *mut ffi::wl_resource) -> SurfaceRec {
        SurfaceRec {
            resource,
            client_id: tessera_authority::interaction_domain::ClientId::default(),
            pending_buffer: std::ptr::null_mut(),
            pending_buffer_set: false,
            pending_attach_offset: tessera_primitives::Point::default(),
            attach_offset: tessera_primitives::Point::default(),
            mapped: false,
            width: 0,
            height: 0,
            position: tessera_primitives::Point::default(),
            pixels: snapshot::Snapshot::default(),
            generation: 0,
            state_generation: 0,
            content_is_dmabuf: false,
            shm_opaque: false,
            dmabuf: None,
            current_buffer: std::ptr::null_mut(),
            surface_version: 0,
            xdg_toplevel_version: 0,
            xdg_suspended: false,
            alpha_modifier: std::ptr::null_mut(),
            pending_alpha_multiplier: 1.0,
            alpha_multiplier: 1.0,
            color_representation_res: std::ptr::null_mut(),
            pending_color_representation: tessera_primitives::color::ColorRepresentation::default(),
            color_representation: tessera_primitives::color::ColorRepresentation::default(),
            fifo_res: std::ptr::null_mut(),
            pending_fifo_set_barrier: false,
            pending_fifo_wait_barrier: false,
            fifo_barrier_pending: false,
            fifo_wait_blocked: false,
            commit_timer_res: std::ptr::null_mut(),
            pending_commit_timestamp_ns: None,
            commit_timestamp_ns: None,
            xdg_dialog_res: std::ptr::null_mut(),
            current_release_callbacks: Vec::new(),
            pending_release_callbacks: Vec::new(),
            last_preferred_scale: None,
            last_preferred_transform: None,
            current_syncobj_release: None,
            current_buffer_presented_outputs: std::collections::BTreeSet::new(),
            current_buffer_presented_all: false,
            drm_syncobj: std::ptr::null_mut(),
            committed_acquire_fence: -1,
            committed_syncobj_acquire: None,
            committed_syncobj_release: None,
            staged_dmabuf: None,
            queued_staged_dmabuf: None,
            frame_callbacks: Vec::new(),
            pending_frame_callbacks: Vec::new(),
            presentation_feedback: Vec::new(),
            pending_presentation_feedback: Vec::new(),
            submitted_feedback: Vec::new(),
            xdg_surface: std::ptr::null_mut(),
            xdg_toplevel: std::ptr::null_mut(),
            xdg_decoration: std::ptr::null_mut(),
            xdg_popup: std::ptr::null_mut(),
            popup_parent: std::ptr::null_mut(),
            popup_grabbed: false,
            popup_grab_seat: None,
            cursor_role: false,
            drag_icon_role: false,
            input_popup_role: false,
            input_popup_surface: std::ptr::null_mut(),
            session_lock_surface: std::ptr::null_mut(),
            shell_panel: std::ptr::null_mut(),
            xdg_configured: false,
            xdg_configure_acked: false,
            pending_xdg_configures: Vec::new(),
            display: std::ptr::null_mut(),
            state: std::ptr::null_mut(),
            index: 0,
            parent: std::ptr::null_mut(),
            children: Vec::new(),
            subsurface_offset: tessera_primitives::Point::default(),
            subsurface_above_parent: true,
            subsurface_sync: true,
            subsurface_cached_commit: false,
            subsurface_applying_cached: false,
            window: tessera_desktop::window::Window::default(),
            foreign_parent_owner: std::ptr::null_mut(),
            viewport_src: None,
            pending_viewport_src: None,
            viewport_dst: None,
            pending_viewport_dst: None,
            viewport_resource: std::ptr::null_mut(),
            fractional_scale: std::ptr::null_mut(),
            color_management: std::ptr::null_mut(),
            color_feedback: std::ptr::null_mut(),
            pending_image_description: None,
            image_description: None,
            tearing_control: std::ptr::null_mut(),
            pending_presentation_hint: tessera_primitives::PresentationHint::Vsync,
            presentation_hint: tessera_primitives::PresentationHint::Vsync,
            content_type_object: std::ptr::null_mut(),
            pending_content_type: tessera_primitives::ContentType::None,
            content_type: tessera_primitives::ContentType::None,
            window_geometry: None,
            pending_window_geometry: None,
            input_region: None,
            pending_input_region: None,
            opaque_region: None,
            pending_opaque_region: None,
            pending_transform: tessera_primitives::Transform::Normal,
            buffer_transform: tessera_primitives::Transform::Normal,
            pending_scale: 1,
            buffer_scale: 1,
            pending_damage: Vec::new(),
            pending_buffer_damage: Vec::new(),
            pending_damage_reported: false,
            committed_damage: Vec::new(),
            committed_damage_full: false,
            // Tiling (ADR-0024): the last layout rect we configured this
            // surface to. `None` until applied; the apply path reconfigures
            // only when the target moves, so steady state sends no configures.
            layout_target: None,
            saved_floating_rect: None,
            saved_minimize_rect: None,
            restore_pending_size: None,
            restore_stale_size: None,
            pending_configure_size: None,
            placement_nudge: None,
        }
    }
}

/// The committed presentation declaration of one surface (ADR-0183).
///
/// The single server-side construction site for
/// [`tessera_desktop::presentation::SurfacePresentation`]; every extent query,
/// hit test, occlusion test, and the ownership scan read the rules from that
/// type instead of re-deriving them from `SurfaceRec` fields.
pub(crate) fn surface_presentation(
    surface: &SurfaceRec,
) -> tessera_desktop::presentation::SurfacePresentation<'_> {
    tessera_desktop::presentation::SurfacePresentation {
        position: surface_draw_origin(surface),
        buffer: tessera_primitives::Size {
            w: surface.width,
            h: surface.height,
        },
        buffer_scale: surface.buffer_scale,
        transform: surface.buffer_transform,
        viewport_src: surface.viewport_src,
        viewport_dst: surface.viewport_dst,
        // A dma-buf vouches through its DRM format; an XRGB shm commit is
        // opaque because the compositor forced every padding byte to 0xff at
        // ingest, and any other shm format genuinely carries alpha.
        format_opaque: if surface.content_is_dmabuf {
            surface.dmabuf.as_ref().is_some_and(|dmabuf| {
                tessera_primitives::dmabuf::is_format_opaque(dmabuf.drm_format)
            })
        } else {
            surface.shm_opaque
        },
        opaque_region: surface.opaque_region.as_deref(),
    }
}

fn surface_logical_size(surface: &SurfaceRec) -> tessera_primitives::Size {
    let (w, h) = surface_presentation(surface).logical_extent();
    tessera_primitives::Size { w, h }
}

fn intersect_rect(
    a: tessera_primitives::Rect,
    b: tessera_primitives::Rect,
) -> Option<tessera_primitives::Rect> {
    let ax1 = i64::from(a.origin.x) + i64::from(a.size.w.max(0));
    let ay1 = i64::from(a.origin.y) + i64::from(a.size.h.max(0));
    let bx1 = i64::from(b.origin.x) + i64::from(b.size.w.max(0));
    let by1 = i64::from(b.origin.y) + i64::from(b.size.h.max(0));
    let x0 = i64::from(a.origin.x).max(i64::from(b.origin.x));
    let y0 = i64::from(a.origin.y).max(i64::from(b.origin.y));
    let x1 = ax1.min(bx1);
    let y1 = ay1.min(by1);
    (x1 > x0 && y1 > y0).then(|| {
        tessera_primitives::Rect::new(x0 as i32, y0 as i32, (x1 - x0) as i32, (y1 - y0) as i32)
    })
}

/// Clip, deduplicate and bound one Interaction Domain's damage metadata. The compositor
/// never exposes unchecked client coordinates through IPC.
fn normalize_interaction_domain_damage(
    rects: &mut Vec<tessera_primitives::Rect>,
    output: tessera_primitives::Rect,
) {
    *rects = rects
        .drain(..)
        .filter_map(|rect| intersect_rect(rect, output))
        .collect();
    rects.sort_by_key(|rect| (rect.origin.x, rect.origin.y, rect.size.w, rect.size.h));
    rects.dedup();
    const MAX_DAMAGE_RECTS: usize = 64;
    if rects.len() <= MAX_DAMAGE_RECTS {
        return;
    }
    let x0 = rects.iter().map(|rect| rect.origin.x).min().unwrap_or(0);
    let y0 = rects.iter().map(|rect| rect.origin.y).min().unwrap_or(0);
    let x1 = rects
        .iter()
        .map(|rect| i64::from(rect.origin.x) + i64::from(rect.size.w))
        .max()
        .unwrap_or(i64::from(x0));
    let y1 = rects
        .iter()
        .map(|rect| i64::from(rect.origin.y) + i64::from(rect.size.h))
        .max()
        .unwrap_or(i64::from(y0));
    rects.clear();
    rects.push(tessera_primitives::Rect::new(
        x0,
        y0,
        (x1 - i64::from(x0)) as i32,
        (y1 - i64::from(y0)) as i32,
    ));
}

/// Draw origin of the surface's buffer in compositor space. For surfaces
/// with a client-declared window geometry (xdg-shell `set_window_geometry`,
/// used by client-side-decorated windows to exclude shadows), the buffer is
/// drawn up-left of the window rect by the geometry's insets. A subsurface
/// is anchored in its parent's buffer space, so its origin resolves through
/// the parent chain — this is what makes nested subsurfaces (a subsurface
/// with its own subsurfaces) land at the right compositor position.
pub(crate) fn surface_draw_origin(surface: &SurfaceRec) -> tessera_primitives::Point {
    surface_draw_origin_depth(surface, 0)
}

fn surface_draw_origin_depth(surface: &SurfaceRec, depth: u32) -> tessera_primitives::Point {
    // The depth cap only breaks reference cycles defensively; the destroy
    // path orphans children, so a live parent pointer is always valid.
    if !surface.parent.is_null() && depth < 32 {
        let parent = unsafe { &*surface.parent };
        let origin = surface_draw_origin_depth(parent, depth + 1);
        return tessera_primitives::Point {
            x: origin.x + surface.subsurface_offset.x,
            y: origin.y + surface.subsurface_offset.y,
        };
    }
    match surface.window_geometry {
        Some(geometry) => tessera_primitives::Point {
            x: surface.position.x - geometry.origin.x,
            y: surface.position.y - geometry.origin.y,
        },
        None => surface.position,
    }
}

/// Whether the surface's committed content alone presents `output`: it must
/// cover that output completely and must not let anything behind it show
/// through (ADR-0183). Delegates the extent and opacity rules to
/// [`tessera_desktop::presentation::SurfacePresentation`] so the server and the
/// compositor cannot drift.
pub(crate) fn surface_owns_an_output(
    surface: &SurfaceRec,
    output: tessera_primitives::Rect,
) -> bool {
    surface_presentation(surface).owns(output)
}

/// Whether compositor-space `(x, y)` lands on the surface: inside its rect
/// and accepted by its input region. An xdg-role surface presents its
/// declared window geometry at `position` (the window-rect origin, so CSD
/// shadows neither paint nor take input); a subsurface presents its buffer
/// at its draw origin. The input region is always buffer-local, anchored at
/// the draw origin.
fn surface_accepts_point(s: &SurfaceRec, x: f32, y: f32) -> bool {
    surface_accepts_point_in(s, x, y, None)
}

fn surface_accepts_point_in(
    s: &SurfaceRec,
    x: f32,
    y: f32,
    role_extent: Option<tessera_primitives::Size>,
) -> bool {
    let draw_origin = surface_draw_origin(s);
    let (sx, sy, logical) = if !s.xdg_toplevel.is_null() || !s.xdg_popup.is_null() {
        (
            s.position.x as f32,
            s.position.y as f32,
            s.window_geometry
                .map(|geometry| geometry.size)
                .unwrap_or_else(|| surface_logical_size(s)),
        )
    } else {
        (
            draw_origin.x as f32,
            draw_origin.y as f32,
            role_extent.unwrap_or_else(|| surface_logical_size(s)),
        )
    };
    if x < sx || y < sy || x >= sx + logical.w as f32 || y >= sy + logical.h as f32 {
        return false;
    }
    let local_x = x - draw_origin.x as f32;
    let local_y = y - draw_origin.y as f32;
    s.input_region.as_ref().is_none_or(|rects| {
        rects.iter().any(|rect| {
            rect.contains(tessera_primitives::Point {
                x: local_x.floor() as i32,
                y: local_y.floor() as i32,
            })
        })
    })
}

/// `wp_cursor_shape_device_v1.shape` value for one xdg-shell resize edge set.
fn resize_cursor_shape(edges: tessera_desktop::window::ResizeEdges) -> u32 {
    use tessera_desktop::window::ResizeEdges;
    match (
        edges.has_top(),
        edges.has_bottom(),
        edges.has_left(),
        edges.has_right(),
    ) {
        (true, false, true, false) => 21,  // nw_resize
        (true, false, false, true) => 20,  // ne_resize
        (false, true, true, false) => 24,  // sw_resize
        (false, true, false, true) => 23,  // se_resize
        (true, false, false, false) => 19, // n_resize
        (false, true, false, false) => 22, // s_resize
        (false, false, true, false) => 25, // w_resize
        (false, false, false, true) => 18, // e_resize
        _ if edges == ResizeEdges::NONE => 1,
        _ => 1,
    }
}

fn surface_has_role(surface: &SurfaceRec) -> bool {
    !surface.xdg_surface.is_null()
        || !surface.parent.is_null()
        || surface.cursor_role
        || surface.drag_icon_role
        || surface.input_popup_role
        || !surface.session_lock_surface.is_null()
        || !surface.shell_panel.is_null()
}

/// Resolve a newly mapped toplevel's layout role: an explicit window
/// rule wins; a transient (dialog) always floats (ADR-0024 floating
/// exception); otherwise the workspace's tiled flag decides.
fn resolve_layout_role(
    _workspace_tiled: bool,
    _is_transient: bool,
    rule_role: Option<tessera_desktop::layout::LayoutRole>,
) -> tessera_desktop::layout::LayoutRole {
    rule_role.unwrap_or(tessera_desktop::layout::LayoutRole::Floating)
}

unsafe fn update_overlay_positions(state: *mut State) {
    unsafe {
        update_overlay_positions_for_seat(state, (*state).active_seat);
    }
}

/// Flag seats for a pointer re-hit once `dispatch` regains the main-loop
/// context; see `State::pending_pointer_rehit`. `None` flags every live seat,
/// the common case for scene changes (surface map/unmap) whose coordinates
/// any seat's cursor could be over.
unsafe fn schedule_pointer_rehit(state: *mut State, seat: Option<SeatId>) {
    unsafe {
        if state.is_null() {
            return;
        }
        match seat {
            Some(seat) => {
                (*state).pending_pointer_rehit.insert(seat);
            }
            None => {
                let seats = (*state).seat_ids();
                for seat in seats {
                    (*state).pending_pointer_rehit.insert(seat);
                }
            }
        }
    }
}

unsafe fn update_overlay_positions_for_seat(state: *mut State, seat: SeatId) {
    unsafe {
        let Some(runtime) = (*state).seat_runtime(seat) else {
            return;
        };
        let cursor_surface = runtime.cursor_surface;
        let pointer_x = runtime.pointer_x;
        let pointer_y = runtime.pointer_y;
        let cursor_hotspot = runtime.cursor_hotspot;
        let drag = runtime.drag;

        if !cursor_surface.is_null() {
            let rec = ffi::wl_resource_get_user_data(cursor_surface) as *mut SurfaceRec;
            if !rec.is_null() {
                (*rec).position = tessera_primitives::Point {
                    x: pointer_x.round() as i32 - cursor_hotspot.x + (*rec).attach_offset.x,
                    y: pointer_y.round() as i32 - cursor_hotspot.y + (*rec).attach_offset.y,
                };
            }
        }
        if let Some(drag) = drag
            && !drag.icon.is_null()
        {
            let (target_x, target_y) = match drag.origin_device {
                DragOriginDevice::Pointer => (pointer_x, pointer_y),
                DragOriginDevice::Touch { .. } => (runtime.touch_grab_x, runtime.touch_grab_y),
            };
            let rec = ffi::wl_resource_get_user_data(drag.icon) as *mut SurfaceRec;
            if !rec.is_null() {
                (*rec).position = tessera_primitives::Point {
                    x: target_x.round() as i32 + (*rec).attach_offset.x,
                    y: target_y.round() as i32 + (*rec).attach_offset.y,
                };
            }
        }
    }
}

unsafe fn send_xdg_surface_configure(rec: *mut SurfaceRec) -> Option<u32> {
    unsafe {
        if rec.is_null() || (*rec).xdg_surface.is_null() || (*rec).display.is_null() {
            return None;
        }
        let serial = ffi::wl_display_next_serial((*rec).display);
        (*rec).pending_xdg_configures.push(serial);
        ffi::wl_resource_post_event((*rec).xdg_surface, ffi::XDG_SURFACE_CONFIGURE, serial);
        Some(serial)
    }
}

unsafe fn surface_root_toplevel(mut surface: *mut SurfaceRec) -> *mut SurfaceRec {
    unsafe {
        for _ in 0..32 {
            if surface.is_null() || !(*surface).xdg_toplevel.is_null() {
                return surface;
            }
            surface = if !(*surface).popup_parent.is_null() {
                (*surface).popup_parent
            } else {
                (*surface).parent
            };
        }
        std::ptr::null_mut()
    }
}

/// Keep every protocol whose target follows keyboard focus on the same
/// transition. Call this only after the corresponding `wl_keyboard` events and
/// authoritative `SeatRuntime::keyboard_focus` update.
pub(crate) unsafe fn keyboard_focus_dependencies_changed(
    state: *mut State,
    old_focus: *mut ffi::wl_resource,
    new_focus: *mut ffi::wl_resource,
) {
    unsafe {
        extensions::text_input_focus_changed(state, old_focus, new_focus);
        data_device_focus_changed(state, old_focus, new_focus);
        extensions::keyboard_shortcuts_focus_changed(state, new_focus);
    }
}

/// One dynamically advertised wl_output global. Boxes remain allocated after
/// hot-unplug until server teardown because clients may retain resources whose
/// user-data points here even after the registry global is removed.
pub(crate) struct OutputGlobal {
    state: *mut State,
    info: tessera_desktop::output::OutputInfo,
    /// `None` for a physical backend output; directed virtual outputs belong
    /// to exactly one Interaction Domain.
    interaction_domain: Option<InteractionDomainId>,
    global: *mut ffi::wl_global,
    active: bool,
}

struct FeedbackBatch {
    resources: Vec<*mut ffi::wl_resource>,
    connector: Option<String>,
    refresh_ns: u32,
    frame: u64,
}

#[derive(Clone, Copy)]
struct TopBorderClick {
    window_id: tessera_desktop::window::WindowId,
    released_at_ms: u64,
    position: (f32, f32),
}

#[derive(Clone, Copy)]
struct PendingTopBorderDoubleClick {
    window_id: tessera_desktop::window::WindowId,
    press_position: (f32, f32),
}

/// Runtime protocol and input state for one logical `wl_seat`.
///
/// The authority model in `tessera-authority` owns durable identities and policy.
/// This structure owns the libwayland resources and ephemeral protocol state
/// for exactly one seat. Keeping these records separate is what prevents
/// agent input, focus, grabs, clipboard, and cursor state from contending
/// with the physical user's state.
pub(crate) struct SeatRuntime {
    id: SeatId,
    interaction_domain: InteractionDomainId,
    principal: InteractionPrincipalId,
    capabilities: SeatCapabilities,
    seat_resources: Vec<*mut ffi::wl_resource>,
    pointer_resources: Vec<*mut ffi::wl_resource>,
    keyboard_resources: Vec<*mut ffi::wl_resource>,
    touch_resources: Vec<*mut ffi::wl_resource>,
    data_devices: Vec<*mut ffi::wl_resource>,
    data_offers: Vec<*mut ffi::wl_resource>,
    /// `ext_data_control_device_v1` resources bound to this seat. Kept
    /// alongside `data_devices` so selection changes reach both clipboard
    /// protocol families symmetrically.
    pub(crate) data_control_devices: Vec<*mut ffi::wl_resource>,
    /// Live `ext_data_control_offer_v1` resources issued by this seat's
    /// devices; cleaned up on resource destroy.
    pub(crate) data_control_offers: Vec<*mut ffi::wl_resource>,
    selection: Option<Selection>,
    drag: Option<DragState>,
    relative_pointers: Vec<*mut ffi::wl_resource>,
    pointer_constraints: Vec<*mut ffi::wl_resource>,
    pointer_gesture_swipes: Vec<*mut ffi::wl_resource>,
    pointer_gesture_pinches: Vec<*mut ffi::wl_resource>,
    pointer_gesture_holds: Vec<*mut ffi::wl_resource>,
    cursor_shape_devices: Vec<*mut ffi::wl_resource>,
    swipe_gesture_client: *mut ffi::wl_client,
    pinch_gesture_client: *mut ffi::wl_client,
    hold_gesture_client: *mut ffi::wl_client,
    keyboard_shortcut_inhibitors: Vec<*mut ffi::wl_resource>,
    pub(crate) tablet_seats: Vec<*mut ffi::wl_resource>,
    pub(crate) tablet_devices: Vec<*mut ffi::wl_resource>,
    pub(crate) tablet_tools: Vec<*mut ffi::wl_resource>,
    pub(crate) tablet_device_seen: bool,
    pub(crate) tablet_focus: *mut ffi::wl_resource,
    text_inputs: Vec<*mut ffi::wl_resource>,
    pending_text_input_states: Vec<tessera_primitives::input::TextInputState>,
    input_methods: Vec<*mut ffi::wl_resource>,
    virtual_keyboards: Vec<*mut ffi::wl_resource>,
    cursor_shape: u32,
    cursor_surface: *mut ffi::wl_resource,
    cursor_hotspot: tessera_primitives::Point,
    cursor_hidden: bool,
    last_pointer_enter_serial: u32,
    pointer_focus: *mut ffi::wl_resource,
    keyboard_focus: *mut ffi::wl_resource,
    pointer_x: f32,
    pointer_y: f32,
    raw_pointer_x: f32,
    raw_pointer_y: f32,
    last_button_serial: u32,
    implicit_grab_active: bool,
    implicit_grab_surface: *mut ffi::wl_resource,
    last_touch_serial: u32,
    touch_grab_active: bool,
    touch_grab_surface: *mut ffi::wl_resource,
    touch_grab_id: i32,
    touch_grab_x: f32,
    touch_grab_y: f32,
    client_pressed_buttons: std::collections::BTreeSet<u32>,
    depressed_mods: tessera_primitives::input::Mods,
    /// Presses consumed by compositor shortcuts. Their matching releases are
    /// consumed too so a newly focused client never receives a release for a
    /// key press it did not receive.
    suppressed_shortcut_keys: std::collections::HashSet<u32>,
    /// Keys currently down in the client-facing logical keyboard stream.
    ///
    /// This is deliberately distinct from xkb's physical state: input-method
    /// grabs and compositor shortcuts may consume physical keys. Focus enter
    /// snapshots and virtual-keyboard forwarding must describe only keys
    /// whose presses entered the client stream, so their later releases are
    /// never orphaned.
    client_pressed_keys: std::collections::BTreeMap<u32, keyboard::KeySource>,
    keyboard: Option<keyboard::Keyboard>,
    interactive: Option<tessera_desktop::window::Interactive>,
    compositor_pointer_grab: bool,
    last_top_border_click: Option<TopBorderClick>,
    pending_top_border_double_click: Option<PendingTopBorderDoubleClick>,
    /// Window-local automation pins hit-testing to one authorized root for
    /// the duration of an atomic input batch. This prevents overlapping
    /// surfaces in another workspace (or another virtual placement) from
    /// stealing agent pointer focus while coordinates are translated through
    /// the client's compositor-global surface position.
    synthetic_target: Option<tessera_desktop::window::WindowId>,
}

impl SeatRuntime {
    fn new(
        id: SeatId,
        interaction_domain: InteractionDomainId,
        principal: InteractionPrincipalId,
        capabilities: SeatCapabilities,
    ) -> Self {
        Self {
            id,
            interaction_domain,
            principal,
            capabilities,
            seat_resources: Vec::new(),
            pointer_resources: Vec::new(),
            keyboard_resources: Vec::new(),
            touch_resources: Vec::new(),
            data_devices: Vec::new(),
            data_offers: Vec::new(),
            data_control_devices: Vec::new(),
            data_control_offers: Vec::new(),
            selection: None,
            drag: None,
            relative_pointers: Vec::new(),
            pointer_constraints: Vec::new(),
            pointer_gesture_swipes: Vec::new(),
            pointer_gesture_pinches: Vec::new(),
            pointer_gesture_holds: Vec::new(),
            cursor_shape_devices: Vec::new(),
            swipe_gesture_client: std::ptr::null_mut(),
            pinch_gesture_client: std::ptr::null_mut(),
            hold_gesture_client: std::ptr::null_mut(),
            keyboard_shortcut_inhibitors: Vec::new(),
            tablet_seats: Vec::new(),
            tablet_devices: Vec::new(),
            tablet_tools: Vec::new(),
            tablet_device_seen: false,
            tablet_focus: std::ptr::null_mut(),
            text_inputs: Vec::new(),
            pending_text_input_states: Vec::new(),
            input_methods: Vec::new(),
            virtual_keyboards: Vec::new(),
            cursor_shape: 0,
            cursor_surface: std::ptr::null_mut(),
            cursor_hotspot: tessera_primitives::Point::default(),
            cursor_hidden: false,
            last_pointer_enter_serial: 0,
            pointer_focus: std::ptr::null_mut(),
            keyboard_focus: std::ptr::null_mut(),
            pointer_x: 0.0,
            pointer_y: 0.0,
            raw_pointer_x: 0.0,
            raw_pointer_y: 0.0,
            last_button_serial: 0,
            implicit_grab_active: false,
            implicit_grab_surface: std::ptr::null_mut(),
            last_touch_serial: 0,
            touch_grab_active: false,
            touch_grab_surface: std::ptr::null_mut(),
            touch_grab_id: 0,
            touch_grab_x: 0.0,
            touch_grab_y: 0.0,
            client_pressed_buttons: std::collections::BTreeSet::new(),
            depressed_mods: tessera_primitives::input::Mods::NONE,
            suppressed_shortcut_keys: std::collections::HashSet::new(),
            client_pressed_keys: std::collections::BTreeMap::new(),
            keyboard: None,
            interactive: None,
            compositor_pointer_grab: false,
            last_top_border_click: None,
            pending_top_border_double_click: None,
            synthetic_target: None,
        }
    }
}

/// Stable callback data for one dynamically advertised `wl_seat` global.
/// Boxes are retained after revocation because already-bound resources can
/// outlive the registry global.
struct SeatGlobal {
    state: *mut State,
    seat: SeatId,
    global: *mut ffi::wl_global,
    active: bool,
}

/// `wl_client` destroy listener. `listener` must remain the first field so the
/// libwayland callback can recover the allocation with a direct pointer cast.
#[repr(C)]
struct ClientDestroyRecord {
    listener: ffi::wl_listener,
    state: *mut State,
    client: *mut ffi::wl_client,
    id: tessera_authority::interaction_domain::ClientId,
}

/// Frozen MRU order while the physical user holds Super for window cycling.
/// Selection is compositor-local until the session is committed, so browsing
/// never raises windows or transfers keyboard focus underneath the overlay.
struct ReelSession {
    order: Vec<tessera_desktop::window::WindowId>,
    selected: usize,
    last_forward: bool,
}

const WORKSPACE_SLIDE_DURATION_MS: u64 = 280;

#[derive(Debug, Clone, Copy)]
struct WorkspaceSlideLayer {
    workspace: tessera_desktop::workspace::WorkspaceId,
    from_x: f32,
    to_x: f32,
}

/// Render-only horizontal motion for a committed workspace switch. Input,
/// focus, IPC, and the workspace model all move to the destination
/// immediately; this record keeps the source surfaces paintable just long
/// enough for both desktops to cross the output edge.
#[derive(Debug)]
struct WorkspaceSlide {
    output: tessera_primitives::Rect,
    layers: Vec<WorkspaceSlideLayer>,
    started_ms: u64,
    duration_ms: u64,
}

/// One independently composited workspace page during a horizontal switch.
#[derive(Debug, Clone)]
pub struct WorkspaceSlideLayerPresentation {
    pub windows: Vec<tessera_desktop::window::WindowId>,
    pub offset_x: f32,
}

/// Render-time workspace strip. Each layer must be clipped and drawn
/// independently so windows from separate workspaces never share one Z-order.
#[derive(Debug, Clone)]
pub struct WorkspaceSlidePresentation {
    pub output: tessera_primitives::Rect,
    pub layers: Vec<WorkspaceSlideLayerPresentation>,
}

impl WorkspaceSlide {
    fn is_active_at(&self, now_ms: u64) -> bool {
        self.duration_ms > 0 && now_ms.saturating_sub(self.started_ms) < self.duration_ms
    }

    fn offset_at(
        &self,
        workspace: tessera_desktop::workspace::WorkspaceId,
        now_ms: u64,
    ) -> Option<f32> {
        if !self.is_active_at(now_ms) {
            return None;
        }
        let layer = self
            .layers
            .iter()
            .find(|layer| layer.workspace == workspace)?;
        let elapsed = now_ms.saturating_sub(self.started_ms);
        let progress =
            tessera_desktop::transition::ease_out_quint(elapsed as f32 / self.duration_ms as f32);
        Some(layer.from_x + (layer.to_x - layer.from_x) * progress)
    }
}

/// Upper bound on simultaneously retained close-transition ghost frames. A
/// burst of window destructions must not grow compositor memory; the oldest
/// entry is dropped first (its animation simply ends early).
pub(crate) const MAX_CLOSING_FRAMES: usize = 8;

/// The rectangles of ghosts that settled since the last damage assessment.
///
/// A close transition's last painted frame is `smoothstep`-faded to (almost)
/// nothing, but the pixels are still there: retiring the ghost without
/// repainting its rect would leave its final frame on the output until
/// something unrelated dirtied the same area. Recording the rects at settle and
/// draining them into the next frame's damage closes the animation on the
/// desktop beneath it instead of on a snapshot of the vanished window
/// (ADR-0220).
///
/// These rects are also why [`Server::transitions_pending`] stays true for
/// exactly one more frame after the last in-flight one: without it the loop
/// could sleep before the hand-off frame was ever composed.
#[derive(Default)]
pub(crate) struct RetiredGhostDamage {
    rects: Vec<tessera_primitives::Rect>,
}

impl RetiredGhostDamage {
    /// Record the rects of ghosts that stopped being active this tick.
    fn record(&mut self, rects: &[tessera_primitives::Rect]) {
        self.rects.extend_from_slice(rects);
    }

    /// Whether a hand-off frame is still owed.
    pub(crate) fn pending(&self) -> bool {
        !self.rects.is_empty()
    }

    /// Take the pending rects, leaving the hand-off satisfied.
    pub(crate) fn take(&mut self) -> Vec<tessera_primitives::Rect> {
        std::mem::take(&mut self.rects)
    }
}

/// One closing window's retained last frame (ADR-0029 close transition).
///
/// The window is gone from the model the moment the client unmaps or destroys
/// it, so the close animation cannot read the (already cleared or freed)
/// `SurfaceRec`. Instead the unmap path snapshots what it needs — the root
/// rect, the draw origin, and either the CPU pixel copy or a duplicated
/// dma-buf — into this record. The scene presents it as a plain fading
/// rectangle until the transition settles, then `settle_finished_transitions`
/// drops it.
pub(crate) struct ClosingFrame {
    /// Presentation identity for the ghost: a fresh surface id the renderer
    /// caches the uploaded ghost texture under. Never reused.
    pub id: usize,
    /// Root window rect at the moment of the close: the full-size start of
    /// the fade-out flight.
    pub rect: tessera_primitives::Rect,
    /// Snapshot of the last committed contents: the CPU-copied BGRA8 pixels
    /// (shm clients), or a compositor-owned duplicate of the dma-buf.
    pub pixels: Vec<u8>,
    pub dmabuf: Option<DmabufBuffer>,
    pub buffer_width: i32,
    pub buffer_height: i32,
    /// The surface's committed image description at close time
    /// (`wp_color_management_v1` tag), so the ghost renders like the live
    /// surface did.
    pub color: Option<tessera_primitives::color::ContentColor>,
    /// Preserve video matrix and quantization through the close animation.
    pub yuv_color: Option<(
        tessera_primitives::color::YuvCoefficients,
        tessera_primitives::color::ColorRange,
    )>,
    /// The in-flight close transition (fade + slight shrink).
    pub transition: tessera_desktop::transition::WindowTransition,
}

impl ClosingFrame {
    /// The rect the ghost renders at `now_ms`: interpolated between the
    /// window's final rect and a slightly inset target while the transition
    /// runs, `None` once settled.
    pub fn rect_at(&self, now_ms: u64) -> Option<tessera_primitives::Rect> {
        let target = inset_rect(self.rect, self.rect.size.w / 16, self.rect.size.h / 16);
        self.transition.rect_at(target, now_ms)
    }

    /// The fading opacity at `now_ms`, `None` once settled.
    pub fn opacity_at(&self, now_ms: u64) -> Option<f32> {
        self.transition.opacity_at(now_ms)
    }
}

/// Shrink `rect` by `dx`/`dy` on every side, keeping a minimum 2×2 extent so
/// the interpolation always has a visible target.
pub(crate) fn inset_rect(
    rect: tessera_primitives::Rect,
    dx: i32,
    dy: i32,
) -> tessera_primitives::Rect {
    let w = (rect.size.w - dx * 2).max(2);
    let h = (rect.size.h - dy * 2).max(2);
    let lost_w = rect.size.w.saturating_sub(w);
    let lost_h = rect.size.h.saturating_sub(h);
    tessera_primitives::Rect {
        origin: tessera_primitives::Point {
            x: rect.origin.x + lost_w / 2,
            y: rect.origin.y + lost_h / 2,
        },
        size: tessera_primitives::Size { w, h },
    }
}

static NEXT_CLOSING_FRAME_ID: AtomicUsize = AtomicUsize::new(1);

/// Fresh presentation id for one close-transition ghost frame. Ids are never
/// reused, so the renderer's per-surface texture cache cannot collide with a
/// previous ghost.
pub(crate) fn next_closing_frame_id() -> usize {
    let mut id = NEXT_CLOSING_FRAME_ID.fetch_add(1, Ordering::Relaxed);
    if id == 0 {
        id = NEXT_CLOSING_FRAME_ID.fetch_add(1, Ordering::Relaxed);
    }
    id
}

/// A deferred per-seat keyboard-focus transition requested from inside a
/// protocol callback. Callbacks cannot construct a second mutable `Server`,
/// so `Server::dispatch` applies the newest entry for each seat after they
/// return.
///
/// `restoring_from` distinguishes restoration entries — focus returning after
/// a dismissed popup or a closed/minimized toplevel — from grabs and explicit
/// focus requests (null). A restoration is dropped at apply time when the
/// seat's focus has meanwhile moved to a different mapped toplevel, such as a
/// dialog mapped in the same dispatch batch or an explicit window switch, so
/// it never steals focus from a newer window.
#[derive(Clone, Copy)]
pub(crate) struct DeferredKeyboardFocus {
    pub target: *mut ffi::wl_resource,
    pub restoring_from: *mut ffi::wl_resource,
}

/// Server-wide state. Its address is handed to the C bind callbacks, so it is
/// boxed and never moved out.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct VirtualOutputRecord {
    pub(crate) owner_conn_id: Option<u64>,
    pub(crate) explicit_origin: Option<tessera_primitives::Point>,
    pub(crate) info: tessera_desktop::output::OutputInfo,
}

/// Per-window corner assignment for macOS-style Show Desktop.
///
/// Stores only the assigned quadrant so corner displacement adapts live if the
/// window resizes or moves while Show Desktop is active.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ShowDesktopWindow {
    pub(crate) id: tessera_desktop::window::WindowId,
    pub(crate) quadrant: tessera_desktop::transition::CornerQuadrant,
}

/// Presentation-only state for macOS-style Show Desktop (Reveal Desktop):
/// windows remain un-minimized in the model and glide outward toward the four
/// screen corners on an analytic critically-damped spring while fading out.
#[derive(Debug, Clone)]
pub(crate) struct ShowDesktopState {
    pub(crate) windows: Vec<ShowDesktopWindow>,
    pub(crate) focused: Option<tessera_desktop::window::WindowId>,
    /// `true` while revealing / holding windows at the corners; `false` while
    /// smoothly returning them to their normal positions.
    pub(crate) active: bool,
    /// Closed-form critically damped spring (`0.0` = normal desktop, `1.0` =
    /// corners), giving C¹ velocity-continuous reversal when interrupted
    /// mid-flight.
    pub(crate) spring: tessera_desktop::transition::AnalyticSpring,
    /// Whether the terminal hand-off repaint has been queued once the spring
    /// settled (preventing stale near-final pixels on idle desktops).
    pub(crate) settled_notified: bool,
}

impl ShowDesktopState {
    fn sample(&self, now_ms: u64) -> (f32, f32) {
        self.spring.sample_bounded(
            now_ms,
            tessera_desktop::transition::SHOW_DESKTOP_DURATION_MS,
        )
    }

    /// Current reveal progress in `0.0..=1.0` at `now_ms`.
    pub(crate) fn progress_at(&self, now_ms: u64) -> f32 {
        self.sample(now_ms).0.clamp(0.0, 1.0)
    }

    pub(crate) fn is_animating_at(&self, now_ms: u64) -> bool {
        let (value, velocity) = self.sample(now_ms);
        value != self.spring.target || velocity != 0.0
    }

    /// Reverse from the displayed position and velocity, including the envelope.
    pub(crate) fn retarget(&mut self, active: bool, now_ms: u64, reduced_motion: bool) {
        let (value, velocity) = self.sample(now_ms);
        self.active = active;
        self.settled_notified = false;
        self.spring = tessera_desktop::transition::AnalyticSpring::new(
            value,
            velocity,
            if active { 1.0 } else { 0.0 },
            tessera_desktop::transition::SHOW_DESKTOP_SPRING_STIFFNESS,
            now_ms,
            reduced_motion,
        );
    }

    /// Presentation-only translation delta `(dx, dy)` for `id` at `now_ms`,
    /// computed live from its current geometry and owning output.
    pub(crate) fn offset_for(
        &self,
        id: tessera_desktop::window::WindowId,
        win_rect: tessera_primitives::Rect,
        output_rect: tessera_primitives::Rect,
        now_ms: u64,
    ) -> Option<(i32, i32)> {
        let entry = self.windows.iter().find(|w| w.id == id)?;
        let p = self.progress_at(now_ms);
        if p <= 0.0 {
            return None;
        }
        let corner = tessera_desktop::transition::show_desktop_corner_target_for_quadrant(
            win_rect,
            output_rect,
            entry.quadrant,
        );
        let dx = corner.x - win_rect.origin.x;
        let dy = corner.y - win_rect.origin.y;
        Some((
            (dx as f32 * p).round() as i32,
            (dy as f32 * p).round() as i32,
        ))
    }

    /// Presentation-only opacity multiplier for `id` at `now_ms`.
    pub(crate) fn opacity_for(
        &self,
        id: tessera_desktop::window::WindowId,
        now_ms: u64,
    ) -> Option<f32> {
        if !self.windows.iter().any(|w| w.id == id) {
            return None;
        }
        let p = self.progress_at(now_ms);
        // Keep overlapping windows solid until they have separated. Fade
        // the last part of the flight as the output clips their edges.
        const FADE_START: f32 = 0.45;
        if p <= FADE_START {
            return None;
        }
        Some(tessera_desktop::transition::smoothstep(
            (1.0 - p) / (1.0 - FADE_START),
        ))
    }

    /// Whether `id` is currently participating in Show Desktop displacement.
    pub(crate) fn contains(&self, id: tessera_desktop::window::WindowId, now_ms: u64) -> bool {
        self.progress_at(now_ms) > 0.0 && self.windows.iter().any(|w| w.id == id)
    }
}

pub(crate) struct State {
    snapshot_allocator: Option<tessera_primitives::SnapshotAllocator>,
    pub(crate) display: *mut ffi::wl_display,
    authority: InteractionDomainModel,
    /// Physical human seat runtime, always present by construction so `Deref`
    /// never fails or requires a map lookup on the physical-input hot path.
    human_seat: Box<SeatRuntime>,
    /// Dynamic non-human seats (for example agent interaction-domain seats).
    extra_seats: std::collections::BTreeMap<SeatId, Box<SeatRuntime>>,
    /// Seat whose event/request path is currently executing. The server main
    /// loop is single-threaded; an RAII guard changes this only for the bounded
    /// duration of one routed input batch or seat-owned protocol callback.
    active_seat: SeatId,
    #[allow(clippy::vec_box)]
    seat_globals: Vec<Box<SeatGlobal>>,
    /// Registry globals that are physical-session authority and must never be
    /// advertised to clients launched through an Interaction Domain portal or
    /// a `wp_security_context_v1` sandbox listener.
    interaction_domain_hidden_globals: std::collections::HashSet<usize>,
    /// Unified PDP capability mapping for every privileged Wayland global.
    /// Any global present here is hidden by default unless the client's
    /// authenticated `Principal` is permitted by `policy_engine`.
    privileged_globals: std::collections::HashMap<
        usize,
        (
            tessera_authority::authority::Action,
            tessera_authority::authority::Resource,
        ),
    >,
    /// Unified Policy Decision Point governing privileged Wayland globals.
    policy_engine: tessera_authority::authority::PolicyEngine,
    /// Authenticated principal bound to each Wayland client (populated via
    /// pre-authenticated fd, `wp_security_context_v1`, or peer credential).
    client_principals: std::collections::HashMap<
        tessera_authority::interaction_domain::ClientId,
        tessera_authority::authority::Principal,
    >,
    /// Verified sandbox metadata attached to clients connected through
    /// `wp_security_context_v1`.
    security_contexts: std::collections::HashMap<
        tessera_authority::interaction_domain::ClientId,
        extensions::SecurityContextMetadata,
    >,
    /// Active `wp_security_context_v1` listeners owned by this server.
    security_context_listeners: Vec<usize>,
    /// Reverse lookup for every seat-owned protocol resource. Entries remain
    /// until the resource destroy callback, so stale protocol objects fail
    /// closed after an interaction domain is revoked.
    seat_resource_owners: std::collections::HashMap<usize, SeatId>,
    /// Client-facing seat from which a routed child resource was created.
    /// Compatibility routing may change its runtime owner; native multi-seat
    /// rebinding restores the resource to this advertised origin.
    seat_resource_origins: std::collections::HashMap<usize, SeatId>,
    clients: std::collections::HashMap<usize, tessera_authority::interaction_domain::ClientId>,
    /// Kernel-authenticated process id captured while a Wayland client is
    /// live. This is exposed only through the trusted accessibility binding
    /// seam, never through the general window snapshot.
    client_process_ids:
        std::collections::HashMap<tessera_authority::interaction_domain::ClientId, u32>,
    /// Trusted launch-portal origin for clients accepted on a private Interaction Domain
    /// listener.
    /// Human/default-socket clients are omitted.
    client_initial_interaction_domains: std::collections::HashMap<
        tessera_authority::interaction_domain::ClientId,
        InteractionDomainId,
    >,
    client_bound_seats: std::collections::HashMap<usize, std::collections::BTreeSet<SeatId>>,
    interaction_domain_placements: std::collections::BTreeMap<
        (InteractionDomainId, tessera_desktop::window::WindowId),
        tessera_primitives::Rect,
    >,
    /// Interaction Domain layouts are recomputed after the current Wayland dispatch batch.
    /// Deferring keeps role creation and surface commits atomic from the
    /// client's perspective while ensuring newly mapped Interaction Domain windows receive
    /// a virtual-output placement before observers are notified.
    pending_interaction_domain_layouts: std::collections::BTreeSet<InteractionDomainId>,
    /// Windows whose committed scene content changed during this dispatch
    /// batch. `Server::take_interaction_domain_damage` maps these durable ids into each
    /// observing Interaction Domain's virtual-output coordinate space after layouts settle.
    damaged_windows: std::collections::BTreeSet<tessera_desktop::window::WindowId>,
    /// Conservative damage queued for topology changes where an old placement
    /// may no longer be recoverable (remove, transfer, output reconfigure).
    pending_interaction_domain_damage:
        std::collections::BTreeMap<InteractionDomainId, Vec<tessera_primitives::Rect>>,
    /// Surface pointers in stacking order (bottom to top). Entries are
    /// removed (order-preserving, with the shifted tail renumbered) when a
    /// surface's destroy notify fires; focusing a toplevel moves its pointer
    /// to the end and updates affected live records' slot indices.
    surfaces: Vec<*mut SurfaceRec>,
    /// Monotonic millisecond timestamp of the last compatibility frame
    /// callback sent to surfaces that were not visible on the physical
    /// output.  Hidden clients get a low-rate heartbeat instead of being
    /// driven at the output refresh rate (which otherwise lets a covered
    /// browser/video keep producing buffers and waking the compositor).
    last_background_frame_callback_ms: u32,
    reel: Option<ReelSession>,
    workspace_slide: Option<WorkspaceSlide>,
    /// Monotonic millisecond timestamps when an attention pulse was triggered for a window.
    pub(crate) attention_pulses: std::collections::HashMap<tessera_desktop::window::WindowId, u64>,
    /// Closing-window ghost frames (ADR-0029 open/close transitions). When a
    /// mapped toplevel unmaps or its client destroys it while close
    /// transitions are enabled, the last committed contents are snapshotted
    /// here and rendered with a fading close transition until it settles.
    /// Bounded by [`MAX_CLOSING_FRAMES`]; `settle_finished_transitions`
    /// reclaims settled entries.
    pub(crate) closing_frames: Vec<ClosingFrame>,
    /// Ghost rects awaiting the one hand-off repaint that follows their fade
    /// (ADR-0220). Drained by `transition_damage_rects`.
    pub(crate) retired_ghost_damage: RetiredGhostDamage,
    /// Every `wl_output` resource clients have bound. Resent in full when the
    /// output geometry (mode/scale/transform) changes so bound clients update.
    pub(crate) output_resources: Vec<*mut ffi::wl_resource>,
    // Each address is wl_global callback data and must survive Vec growth.
    #[allow(clippy::vec_box)]
    output_globals: Vec<Box<OutputGlobal>>,
    /// Every `xdg_output` resource clients have bound (zxdg-output v1). Resent
    /// together with the wl_output reconfigure path.
    pub(crate) xdg_output_resources: Vec<*mut ffi::wl_resource>,
    pub(crate) xdg_output_links: std::collections::HashMap<usize, *mut ffi::wl_resource>,
    /// Live linux-dmabuf v4 feedback objects. Unlike one-shot globals, a
    /// feedback object stays subscribed: whenever the active KMS plane
    /// capabilities change the compositor sends another complete feedback
    /// batch and the client atomically adopts it at `done`.
    pub(crate) dmabuf_feedback_resources: Vec<DmabufFeedbackResource>,
    /// Live ext-idle-notify and idle-inhibit protocol resources. Per-object
    /// timer/role state is owned by resource user data in `extensions.rs`.
    pub(crate) idle_notifications: Vec<*mut ffi::wl_resource>,
    pub(crate) idle_inhibitors: Vec<*mut ffi::wl_resource>,
    /// Effective surfaceless global idle inhibitor held by scoped IPC
    /// connections. Unlike the per-surface protocol inhibitors above it has
    /// no visibility rules. The compositor clears each contribution when its
    /// IPC connection dies.
    pub(crate) ipc_idle_inhibit: bool,
    /// Whether the current IPC idle inhibitor is honored. Mirrors per-surface
    /// `IdleInhibitorRec::honored`: an inhibitor acquired after the session is
    /// already idle takes effect only after new user activity.
    pub(crate) ipc_idle_inhibit_honored: bool,
    /// Whether idle notifications were effectively inhibited on the previous
    /// evaluation. Used to reset inhibitable timers when inhibition ends.
    pub(crate) idle_inhibited: bool,
    /// Physical tablet tools seen so far, with their announced info. A tool
    /// is announced to every seat the first time it enters proximity.
    pub(crate) known_tools: Vec<(u64, tessera_primitives::input::TabletToolInfo)>,
    /// Open DRM render node backing `wp_linux_drm_syncobj_v1` (ADR-0266).
    /// `None` when no render node supports `DRM_CAP_SYNCOBJ_TIMELINE`.
    pub(crate) syncobj_device: Option<std::rc::Rc<extensions::SyncobjDevice>>,
    retired_buffer_releases: Vec<RetiredBufferRelease>,
    retirement_poll: Option<OwnedFd>,
    /// Bound `ext_foreign_toplevel_list_v1` resources. New toplevels, title
    /// changes, and removals are pushed to each.
    foreign_toplevel_lists: Vec<*mut ffi::wl_resource>,
    /// Per-toplevel foreign handle resources, keyed by window id. Lets the
    /// server push title/app_id/closed updates to the right handle.
    foreign_handles: std::collections::HashMap<u64, Vec<*mut ffi::wl_resource>>,
    /// xdg-foreign-v2 capability handles and imports. The resource callbacks
    /// own their records; these indexes support lookup and surface teardown.
    xdg_foreign_exports: std::collections::HashMap<String, *mut ffi::wl_resource>,
    xdg_foreign_imports: Vec<*mut ffi::wl_resource>,
    /// Committed xdg-activation-v1 tokens awaiting `activate`. The value
    /// carries the seat plus the commit's wall-clock ms. Tokens are
    /// single-use (removed on activate) but a client that commits tokens
    /// and never activates — then disconnects — would otherwise leave
    /// entries forever: `expire_activation_tokens` drops entries older
    /// than [`ACTIVATION_TOKEN_TTL_MS`] and enforces a count ceiling so
    /// the map cannot grow without bound.
    activation_tokens: std::collections::HashMap<String, (SeatId, u64)>,
    pending_activation: Option<(SeatId, *mut ffi::wl_resource)>,
    /// Agent domains that requested background mirrors. Allocate a workspace
    /// lazily at first map so failed launches never leave empty workspaces.
    domain_workspaces: std::collections::BTreeMap<
        InteractionDomainId,
        Option<tessera_desktop::workspace::WorkspaceId>,
    >,
    /// First-map workspace placements registered by `Command::LaunchApp`.
    /// Each entry places exactly one root toplevel: the first map whose
    /// client pid or app_id matches consumes it (FIFO), so a user's later
    /// manual launch of the same app can only steal a stale entry within
    /// the TTL.
    pub(crate) pending_launch_placements: Vec<server::PendingLaunchPlacement>,
    /// Keyboard-focus transitions requested from protocol callbacks, applied
    /// by `dispatch` after the callbacks return. This covers popup grabs and
    /// focus returning from a dismissed popup or closed toplevel; see
    /// [`DeferredKeyboardFocus`] for the restoration semantics.
    pending_keyboard_focus: std::collections::BTreeMap<SeatId, DeferredKeyboardFocus>,
    /// Seats whose pointer focus must be re-hit-tested by `dispatch` after
    /// protocol callbacks return. A surface mapping or unmapping changes what
    /// is under a stationary cursor; without the re-hit a freshly mapped
    /// popup (a Qt menu, a Chrome bubble) never receives `wl_pointer.enter`,
    /// so the client's pointer tracking stays on the owning toplevel and the
    /// first click activates nothing.
    pending_pointer_rehit: std::collections::BTreeSet<SeatId>,
    /// Active ext-session-lock object and fail-closed visibility phase.
    ///
    /// The object pointer may be null in `Locked` after its client dies. A
    /// replacement first-party locker can then assume responsibility without
    /// exposing the session between clients.
    /// Connection attached for the current shell generation (ADR-0297).
    pub(crate) shell_client: *mut ffi::wl_client,
    pub(crate) shell_global: *mut ffi::wl_global,
    pub(crate) shell_generation: u64,
    /// The current generation's panel role record, if bound.
    pub(crate) shell_panel: *mut c_void,
    /// Compositor-owned exclusive or modal chrome hides the panel.
    pub(crate) shell_suppressed: bool,
    pub(crate) shell_revision: u64,
    /// Requests from the current shell generation awaiting the runtime.
    pub(crate) shell_requests: std::collections::VecDeque<extensions::ShellRequest>,
    /// Pre-authenticated supervised Wayland input-method connection (ADR-0307).
    pub(crate) input_method_client: *mut ffi::wl_client,
    pub(crate) input_method_generation: u64,
    pub(crate) session_lock: *mut c_void,
    pub(crate) session_lock_phase: SessionLockPhase,
    pub(crate) session_lock_epoch: u64,
    pub(crate) lock_focus_dirty: bool,
    pub(crate) pending_lock_focus: *mut ffi::wl_resource,
    pub(crate) pre_lock_keyboard_focus: *mut ffi::wl_resource,
    /// Pending console VT switch requested by a Ctrl+Alt+Fn key press
    /// (XF86Switch_VT_N). The kernel never sees these keys once libinput owns
    /// evdev, so the compositor performs the session switch through libseat.
    /// Drained by the main loop via [`Server::take_vt_switch`].
    pending_vt_switch: Option<i32>,
    /// Accessibility reduced-motion policy (ADR-0029): when true, window
    /// transitions resolve in one frame and none are recorded.
    reduced_motion: bool,
    /// Physical keyboard accessibility filters (Sticky, Slow, Bounce Keys per ADR-0166).
    pub(crate) keyboard_accessibility: server::input::accessibility::KeyboardAccessibilityFilter,
    /// Keyboard repeat policy advertised as `wl_keyboard.repeat_info`
    /// (`[input.keyboard]`). Clients repeat locally from these values; the
    /// compositor itself does not repeat keys (ADR-0010).
    pub(crate) keyboard_repeat: tessera_primitives::input::KeyboardConfig,
    /// The configured minimize flight style (`[dock] minimize_animation`).
    pub(crate) minimize_animation: tessera_desktop::dock::MinimizeAnimationStyle,
    /// Resting dock-icon rectangles per window, pushed by the shell every
    /// frame: the minimize flight targets. While empty (startup, no dock),
    /// minimize falls back to a screen-edge stub target.
    pub(crate) minimize_targets:
        std::collections::HashMap<tessera_desktop::window::WindowId, tessera_primitives::Rect>,
    /// Effective decoration ownership announced to xdg-decoration clients.
    /// Borderless is compositor-owned: clients omit CSDs while window
    /// controls remain available through gestures and shell surfaces.
    decoration_policy: tessera_desktop::window::DecorationPolicy,
    /// Config-driven window rules (ADR-0026). Evaluated on first map; the
    /// first match prescribes a workspace move and/or a forced layout role.
    window_rules: Vec<tessera_desktop::window_rule::WindowRule>,
    /// The focused output's geometry (ADR-0028): the tiling work-area is its
    /// logical rect. Updated by the backend on resize; defaults to identity.
    pub(crate) output_geometry: tessera_desktop::output::OutputGeometry,
    /// Physical outputs last reported by the display backend (`set_outputs`).
    pub(crate) physical_outputs: Vec<tessera_desktop::output::OutputInfo>,
    /// Dynamic human-domain virtual extend outputs (`VIRTUAL-*`, ADR-0186).
    pub(crate) virtual_outputs: Vec<VirtualOutputRecord>,
    /// Effective human-domain connector geometry in global logical
    /// coordinates (`physical_outputs` followed by `virtual_outputs`).
    /// The first entry is the primary/focused output (`[INV-ARCH-74]`).
    output_infos: Vec<tessera_desktop::output::OutputInfo>,
    /// Bumped on every `output_infos` mutation so the frame loop can skip
    /// re-cloning the list while it is unchanged.
    outputs_revision: u64,
    /// Per-connector output policies from `[[output]]` config entries
    /// (ADR-0028). Applied to every backend-reported output set in
    /// `set_outputs`.
    output_policies: std::collections::HashMap<String, tessera_desktop::output::OutputPolicy>,
    /// Whether the presentation backend composes transformed outputs
    /// (ADR-0273). Only then does `[[output]] transform` reach geometry.
    output_transforms_supported: bool,
    /// Session policy for connectors without an explicit role (ADR-0243).
    display_topology: tessera_desktop::output::DisplayTopology,
    /// The session color pipeline actually in effect (reported by the
    /// backend through `Server::set_color_pipeline`). The output image
    /// description advertised over `wp_color_management_v1` derives from it.
    pub(crate) color_pipeline: tessera_desktop::output::ColorPipeline,
    /// Live `wp_color_management_output_v1` resources, for
    /// `image_description_changed` broadcasts on pipeline changes.
    pub(crate) color_management_outputs: Vec<*mut ffi::wl_resource>,
    /// The connector each `wp_color_management_output_v1` describes
    /// (ADR-0274), keyed by resource.
    pub(crate) color_output_connectors: std::collections::HashMap<*mut ffi::wl_resource, String>,
    /// Per-output color pipelines reported by the backend (ADR-0274).
    /// Connectors absent here use `color_pipeline`, the session floor.
    pub(crate) output_color_pipelines:
        std::collections::HashMap<String, tessera_desktop::output::ColorPipeline>,
    /// Description identities for pipelines other than the session's, one
    /// per variant (a description is a pure function of its pipeline).
    pub(crate) color_variant_identities: [u32; 3],
    /// Next `wp_image_description_v1` identity to hand out (non-zero, never
    /// recycled within the session per the protocol).
    pub(crate) color_identity_next: u32,
    /// The identity of the current pipeline output description record;
    /// refreshed on every `set_color_pipeline` so `preferred_changed` can
    /// name it instead of the reserved invalid id 0.
    pub(crate) color_pipeline_identity: u32,
    /// Dynamic per-output workspaces (ADR-0025). Toplevels are placed on the
    /// current workspace at first map; rendering and input see only the
    /// visible set (`visible_toplevels`).
    workspaces: tessera_desktop::workspace::WorkspaceModel,
    /// Presentation-only reveal and focus snapshot for Show Desktop.
    pub(crate) show_desktop: Option<ShowDesktopState>,
    /// Focused output for new surfaces and workspace commands.
    output: tessera_desktop::workspace::OutputId,
    /// Monotonic counter for durable window identifiers (ADR-0032). Starts
    /// at 1 so `WindowId(0)` remains reserved for the `Window::default()`
    /// that non-toplevel surfaces carry.
    /// Cached chrome-aware work area bounds for maximized windows.
    pub(crate) last_work_area: tessera_primitives::Rect,
    pub(crate) epoch: std::time::Instant,
    /// Frame sequence published with `wp_presentation_feedback.presented`
    /// (ADR-0122). Monotonic per presented frame: every feedback object
    /// completed for one presented frame shares its sequence number, letting a
    /// client correlate the timestamp with a specific flip.
    pub(crate) presentation_seq: u64,
    feedback_in_flight: bool,
    /// Last remembered floating window position and size per application ID.
    /// Bounded to [`MAX_APP_GEOMETRY_ENTRIES`] (mirroring the persisted
    /// store's own ceiling) because `app_id` is client-supplied.
    pub(crate) last_app_geometries: std::collections::HashMap<String, tessera_primitives::Rect>,
    /// Persistent window state store across restarts.
    pub(crate) window_state_store: window_state::WindowStateStore,
    /// Path to persistent window state file.
    pub(crate) window_state_path: std::path::PathBuf,
    /// Global toggle for remembering window positions across restarts.
    pub(crate) remember_window_positions: bool,
    /// Format/modifier table advertised over `zwp_linux_dmabuf_v1`. Built by
    /// the renderer from the Vulkan device's real capabilities so clients
    /// allocate GPU-optimal (tiled/compressed) buffers instead of LINEAR.
    /// Drives the format/modifier events in `dmabuf_bind`.
    pub(crate) dmabuf_formats: Vec<tessera_primitives::dmabuf::DmabufFormat>,
    /// Format/modifier pairs that every active primary plane accepts for
    /// direct scanout. Feedback intersects this with the renderer table before
    /// advertising the preferred SCANOUT tranche.
    pub(crate) dmabuf_scanout_formats: Vec<tessera_primitives::dmabuf::DmabufFormat>,
    /// Linux `dev_t` of the renderer's preferred DRM node. When present the
    /// linux-dmabuf global is advertised at v4 and feedback objects use this
    /// as `main_device` and the renderer fallback tranche target. Without
    /// this, Mesa cannot reliably select the compositor's GPU and may fall
    /// back to llvmpipe.
    pub(crate) dmabuf_main_device: Option<u64>,
    /// Linux `dev_t` of the KMS node targeted by the SCANOUT tranche.
    pub(crate) dmabuf_scanout_device: Option<u64>,
    /// Per-output `(scanout_dev_id, primary_plane_formats)` for multi-GPU
    /// per-surface `linux-dmabuf` v4 feedback `target_device` tranches
    /// (ADR-0276, `[INV-ARCH-173]`).
    pub(crate) dmabuf_output_scanout:
        std::collections::HashMap<String, (u64, Vec<tessera_primitives::dmabuf::DmabufFormat>)>,
    next_window_id: u64,
}

mod snapshot;
mod state;
mod window_state;

/// Existing compositor paths are the physical human-seat path. Dereferencing
/// `State` to that runtime keeps those paths source-compatible while the
/// generic seat-aware entry points use `seat_runtime(_mut)` explicitly.
impl Deref for State {
    type Target = SeatRuntime;

    fn deref(&self) -> &Self::Target {
        if self.active_seat == HUMAN_SEAT {
            &self.human_seat
        } else {
            self.extra_seats
                .get(&self.active_seat)
                .map_or(&self.human_seat, Box::as_ref)
        }
    }
}

impl DerefMut for State {
    fn deref_mut(&mut self) -> &mut Self::Target {
        if self.active_seat == HUMAN_SEAT {
            &mut self.human_seat
        } else {
            self.extra_seats
                .get_mut(&self.active_seat)
                .map_or(&mut self.human_seat, Box::as_mut)
        }
    }
}

unsafe extern "C" fn client_destroyed(listener: *mut ffi::wl_listener, _data: *mut c_void) {
    unsafe {
        let record = listener as *mut ClientDestroyRecord;
        if record.is_null() {
            return;
        }
        let record = Box::from_raw(record);
        if !record.state.is_null() {
            let state = &mut *record.state;
            if state.clients.get(&(record.client as usize)) == Some(&record.id) {
                state.clients.remove(&(record.client as usize));
            }
            state.client_bound_seats.remove(&(record.client as usize));
            if std::ptr::eq(state.shell_client, record.client) {
                state.shell_client = std::ptr::null_mut();
                state.shell_revision = state.shell_revision.wrapping_add(1);
                log::info!(
                    "[server] shell generation {} disconnected",
                    state.shell_generation
                );
            }
            if std::ptr::eq(state.input_method_client, record.client) {
                state.input_method_client = std::ptr::null_mut();
                log::info!(
                    "[server] input method generation {} disconnected",
                    state.input_method_generation
                );
            }
            state.client_initial_interaction_domains.remove(&record.id);
            state.security_contexts.remove(&record.id);
            state.client_principals.remove(&record.id);
            state.client_process_ids.remove(&record.id);
            let _ = state.authority.disconnect_client(record.id);
        }
    }
}

/// Resolve the authenticated [`tessera_authority::authority::Principal`] of a
/// Wayland client for unified PDP evaluation.
///
/// Priority:
/// 1. Explicit principal bound to this client id (pre-authenticated fd or policy override).
/// 2. Verified `wp_security_context_v1` sandbox identity -> `Principal::App`.
/// 3. Supervised shell connection -> `Principal::Component("tessera-shell")`.
/// 4. Kernel-verified `wl_client_get_credentials` + `/proc/<pid>/exe` matching
///    trusted first-party component binaries (e.g. `tessera-lock`).
/// 5. Otherwise `Principal::Anonymous` (zero default privileges).
unsafe fn resolve_wayland_client_principal(
    state: *const State,
    client: *const ffi::wl_client,
    client_id: Option<tessera_authority::interaction_domain::ClientId>,
) -> tessera_authority::authority::Principal {
    use tessera_authority::authority::{AppIdentity, Principal};
    unsafe {
        if let Some(id) = client_id {
            if let Some(principal) = (*state).client_principals.get(&id) {
                return principal.clone();
            }
            if let Some(meta) = (*state).security_contexts.get(&id)
                && let Some(app_id) = meta.app_id.as_ref()
                && let Ok(mut identity) = AppIdentity::new(app_id.clone())
            {
                identity.sandbox_engine = meta.sandbox_engine.clone();
                identity.instance_id = meta.instance_id.clone();
                return Principal::App { identity };
            }
        }
        if extensions::is_shell_client(state, client)
            && let Ok(shell) = Principal::component("tessera-shell")
        {
            return shell;
        }
        // Only query libwayland credentials when backed by a real wl_display
        // (unit tests may invoke the filter with synthetic client pointers).
        if !(*state).display.is_null() {
            let mut pid: libc::pid_t = 0;
            let mut uid: libc::uid_t = 0;
            let mut gid: libc::gid_t = 0;
            ffi::wl_client_get_credentials(
                client as *mut ffi::wl_client,
                &mut pid,
                &mut uid,
                &mut gid,
            );
            if pid > 0
                && let Ok(exe) = std::fs::read_link(format!("/proc/{pid}/exe"))
            {
                let text = exe.to_string_lossy();
                let cleaned = text.strip_suffix(" (deleted)").unwrap_or(&text);
                let path = std::path::Path::new(cleaned);
                let is_trusted_lock = matches!(
                    path.to_str(),
                    Some(
                        "/usr/bin/tessera-lock"
                            | "/usr/libexec/tessera-lock"
                            | "/usr/local/bin/tessera-lock"
                    )
                ) || (cfg!(debug_assertions)
                    && path.file_name().and_then(|n| n.to_str()) == Some("tessera-lock"));
                if is_trusted_lock && let Ok(lock) = Principal::component("tessera-lock") {
                    return lock;
                }
            }
        }
        Principal::Anonymous
    }
}

/// One-shot Interaction Domain launch connections are a trusted client-identity portal.
/// Such clients see only their own `wl_seat` global, so a sandboxed app cannot
/// bind the physical user's seat even if it deliberately enumerates every
/// registry object. Ordinary desktop clients remain unrestricted for
/// compatibility with native multi-seat software.
unsafe extern "C" fn interaction_domain_global_filter(
    client: *const ffi::wl_client,
    global: *const ffi::wl_global,
    data: *mut c_void,
) -> bool {
    unsafe {
        let state = data as *mut State;
        if state.is_null() || client.is_null() || global.is_null() {
            return true;
        }
        if std::ptr::eq(global, (*state).shell_global) {
            return extensions::is_shell_client(state, client);
        }
        let client_id = (*state).clients.get(&(client as usize)).copied();
        let interaction_domain = client_id
            .and_then(|id| (*state).client_initial_interaction_domains.get(&id))
            .copied();
        let is_security_context_sandboxed =
            client_id.is_some_and(|id| (*state).security_contexts.contains_key(&id));
        if (interaction_domain.is_some() || is_security_context_sandboxed)
            && (*state)
                .interaction_domain_hidden_globals
                .contains(&(global as usize))
        {
            return false;
        }
        // Unified PDP gate for all privileged Wayland globals: ordinary
        // unauthenticated Wayland clients (`Principal::Anonymous`) are denied
        // by default and never see privileged protocols (virtual keyboard,
        // input method, foreign toplevel list, session lock, idle inhibit,
        // data control, security context manager).
        if let Some((action, resource)) = (*state).privileged_globals.get(&(global as usize)) {
            let principal = resolve_wayland_client_principal(state, client, client_id);
            let ctx = tessera_authority::authority::AuthorizationContext {
                locked: (*state).session_lock_phase.is_active(),
                vt_active: true,
                ..tessera_authority::authority::AuthorizationContext::default()
            };
            if !(*state)
                .policy_engine
                .authorize(&principal, *action, resource, &ctx)
                .is_permitted()
            {
                return false;
            }
        }
        if let Some(output) = (*state)
            .output_globals
            .iter()
            .find(|output| std::ptr::eq(output.global as *const ffi::wl_global, global))
        {
            return match interaction_domain {
                Some(interaction_domain) => output.interaction_domain == Some(interaction_domain),
                // Ordinary host clients need virtual outputs announced just like
                // hot-plugged monitors: an already-running surface can transfer
                // there and must receive correct enter/leave and scale state.
                // Portal clients remain confined to their own directed output.
                None => true,
            };
        }
        if let Some(seat) = (*state)
            .seat_globals
            .iter()
            .find(|seat| std::ptr::eq(seat.global as *const ffi::wl_global, global))
        {
            return interaction_domain.is_none_or(|interaction_domain| {
                (*state)
                    .authority
                    .seat(seat.seat)
                    .is_some_and(|seat| seat.interaction_domain == interaction_domain)
            });
        }
        true
    }
}

struct ActiveSeatGuard {
    state: *mut State,
    previous: SeatId,
}

impl ActiveSeatGuard {
    fn enter(state: &mut State, seat: SeatId) -> Option<Self> {
        if !state
            .authority
            .seat(seat)
            .is_some_and(|model| model.enabled)
            || !state.has_seat(seat)
        {
            return None;
        }
        let previous = state.active_seat;
        state.active_seat = seat;
        Some(Self {
            state: state as *mut State,
            previous,
        })
    }

    fn enter_existing(state: &mut State, seat: SeatId) -> Option<Self> {
        if !state.has_seat(seat) {
            return None;
        }
        let previous = state.active_seat;
        state.active_seat = seat;
        Some(Self {
            state: state as *mut State,
            previous,
        })
    }

    unsafe fn for_resource(
        state: *mut State,
        resource: *mut ffi::wl_resource,
        require_enabled: bool,
    ) -> Option<Self> {
        unsafe {
            if state.is_null() {
                return None;
            }
            let seat = (*state).seat_for_resource(resource)?;
            if require_enabled {
                Self::enter(&mut *state, seat)
            } else {
                Self::enter_existing(&mut *state, seat)
            }
        }
    }

    unsafe fn for_client_seat_resource(
        state: *mut State,
        client: *mut ffi::wl_client,
        seat_resource: *mut ffi::wl_resource,
        require_enabled: bool,
    ) -> Option<Self> {
        unsafe {
            if state.is_null() {
                return None;
            }
            let advertised = (*state).seat_for_resource(seat_resource)?;
            let routed = (*state).client_routed_seat(client, advertised);
            if require_enabled {
                Self::enter(&mut *state, routed)
            } else {
                Self::enter_existing(&mut *state, routed)
            }
        }
    }
}

impl Drop for ActiveSeatGuard {
    fn drop(&mut self) {
        unsafe {
            (*self.state).active_seat = self.previous;
        }
    }
}

unsafe fn create_seat_global(state: &mut State, seat: SeatId) -> *mut ffi::wl_global {
    unsafe {
        let mut record = Box::new(SeatGlobal {
            state: state as *mut State,
            seat,
            global: std::ptr::null_mut(),
            active: true,
        });
        let data = record.as_mut() as *mut SeatGlobal as *mut c_void;
        record.global =
            ffi::checked_global_create(state.display, &ffi::wl_seat_interface, 10, data, seat_bind);
        if record.global.is_null() {
            return std::ptr::null_mut();
        }
        let global = record.global;
        state.seat_globals.push(record);
        global
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum PointerAxisWireEvent {
    Source(u32),
    Discrete { axis: u32, value: i32 },
    Value120 { axis: u32, value: i32 },
    RelativeDirection { axis: u32, direction: u32 },
    Axis { time: u32, axis: u32, value: f32 },
    Stop { time: u32, axis: u32 },
    Frame,
}

fn pointer_axis_wire_events(
    version: i32,
    frame: tessera_primitives::input::PointerAxisFrame,
) -> Vec<PointerAxisWireEvent> {
    use tessera_primitives::input::PointerAxisRelativeDirection as Direction;
    use tessera_primitives::input::PointerAxisSource as Source;

    let mut events = Vec::with_capacity(10);
    if version >= 5 {
        let source = frame.source.map(|source| match source {
            Source::Wheel => ffi::WL_POINTER_AXIS_SOURCE_WHEEL,
            Source::Finger => ffi::WL_POINTER_AXIS_SOURCE_FINGER,
            Source::Continuous => ffi::WL_POINTER_AXIS_SOURCE_CONTINUOUS,
            Source::WheelTilt => ffi::WL_POINTER_AXIS_SOURCE_WHEEL_TILT,
        });
        if let Some(source) = source {
            events.push(PointerAxisWireEvent::Source(source));
        }
    }

    for (axis_id, axis) in [
        (ffi::WL_POINTER_AXIS_HORIZONTAL_SCROLL, frame.horizontal),
        (ffi::WL_POINTER_AXIS_VERTICAL_SCROLL, frame.vertical),
    ] {
        let value = axis
            .value
            .filter(|value| *value != 0.0)
            .or_else(|| {
                axis.value120
                    .filter(|value| *value != 0)
                    .map(|value| value as f32 / 12.0)
            })
            .or_else(|| {
                axis.discrete
                    .filter(|value| *value != 0)
                    .map(|value| value as f32 * 10.0)
            });

        if let Some(value) = value {
            if version >= 8 {
                let value120 = axis
                    .value120
                    .or_else(|| axis.discrete.map(|value| value.saturating_mul(120)))
                    .filter(|value| *value != 0);
                if let Some(value120) = value120 {
                    events.push(PointerAxisWireEvent::Value120 {
                        axis: axis_id,
                        value: value120,
                    });
                }
            } else if version >= 5 {
                let discrete = axis
                    .discrete
                    .or_else(|| {
                        axis.value120
                            .filter(|value| *value % 120 == 0)
                            .map(|value| value / 120)
                    })
                    .filter(|value| *value != 0);
                if let Some(discrete) = discrete {
                    // The protocol requires discrete/value120 metadata before
                    // its corresponding continuous axis event.
                    events.push(PointerAxisWireEvent::Discrete {
                        axis: axis_id,
                        value: discrete,
                    });
                }
            }
            if version >= 9 {
                let direction = axis.relative_direction.map(|direction| match direction {
                    Direction::Identical => ffi::WL_POINTER_AXIS_RELATIVE_DIRECTION_IDENTICAL,
                    Direction::Inverted => ffi::WL_POINTER_AXIS_RELATIVE_DIRECTION_INVERTED,
                });
                if let Some(direction) = direction {
                    events.push(PointerAxisWireEvent::RelativeDirection {
                        axis: axis_id,
                        direction,
                    });
                }
            }
            events.push(PointerAxisWireEvent::Axis {
                time: frame.time,
                axis: axis_id,
                value,
            });
        }

        if version >= 5 && axis.stop {
            events.push(PointerAxisWireEvent::Stop {
                time: frame.time,
                axis: axis_id,
            });
        }
    }

    if version >= 5
        && events
            .iter()
            .any(|event| !matches!(event, PointerAxisWireEvent::Source(_)))
    {
        events.push(PointerAxisWireEvent::Frame);
    }
    events
}

unsafe fn post_pointer_axis_wire_event(
    pointer: *mut ffi::wl_resource,
    event: PointerAxisWireEvent,
) {
    unsafe {
        match event {
            PointerAxisWireEvent::Source(source) => {
                ffi::wl_resource_post_event(pointer, ffi::WL_POINTER_AXIS_SOURCE, source);
            }
            PointerAxisWireEvent::Discrete { axis, value } => {
                ffi::wl_resource_post_event(pointer, ffi::WL_POINTER_AXIS_DISCRETE, axis, value);
            }
            PointerAxisWireEvent::Value120 { axis, value } => {
                ffi::wl_resource_post_event(pointer, ffi::WL_POINTER_AXIS_VALUE120, axis, value);
            }
            PointerAxisWireEvent::RelativeDirection { axis, direction } => {
                ffi::wl_resource_post_event(
                    pointer,
                    ffi::WL_POINTER_AXIS_RELATIVE_DIRECTION,
                    axis,
                    direction,
                );
            }
            PointerAxisWireEvent::Axis { time, axis, value } => {
                ffi::wl_resource_post_event(
                    pointer,
                    ffi::WL_POINTER_AXIS,
                    time,
                    axis,
                    ffi::wl_fixed_from_f32(value),
                );
            }
            PointerAxisWireEvent::Stop { time, axis } => {
                ffi::wl_resource_post_event(pointer, ffi::WL_POINTER_AXIS_STOP, time, axis);
            }
            PointerAxisWireEvent::Frame => {
                ffi::wl_resource_post_event(pointer, ffi::WL_POINTER_FRAME);
            }
        }
    }
}

/// The Wayland server: socket, globals, and object lifecycle.
pub struct Server {
    state: Box<State>,
    socket: String,
    /// The validated XDG runtime directory, injected by the composition
    /// root (ADR-0147 Decision 2: environment resolution is an entry-
    /// point concern; core never reads the environment). Portal socket
    /// trees are derived from it via the IPC contract's naming.
    runtime_dir: Option<PathBuf>,
    interaction_domain_portals: Vec<InteractionDomainPortal>,
    /// Monotonic epoch for pointer buttons, touch, relative motion, and
    /// synthetic events that do not carry a backend timestamp. Axis frames
    /// retain their DRM/libinput or nested-host timestamps end to end.
    epoch: std::time::Instant,
}

/// One physical keyboard edge after it has advanced the seat's XKB state.
///
/// The runtime prepares every hardware key in arrival order before deciding
/// whether compositor chrome or the focused client owns that sequence. The
/// opaque snapshot prevents either route from advancing XKB a second time or
/// reordering modifier transitions when one backend batch crosses a routing
/// boundary.
#[derive(Debug, Clone, Copy)]
pub struct PreparedKeyboardEvent {
    evdev_code: u32,
    state: tessera_primitives::input::ButtonState,
    outcome: keyboard::KeyOutcome,
    consumed_by_vt_switch: bool,
}

impl PreparedKeyboardEvent {
    /// Character view used by compositor chrome for a prepared press.
    ///
    /// VT-switch keysyms are compositor control events rather than text and
    /// therefore intentionally have no character view.
    pub fn key_char(self) -> Option<tessera_primitives::input::KeyChar> {
        (!self.consumed_by_vt_switch).then_some(tessera_primitives::input::KeyChar {
            keysym: self.outcome.keysym,
            ch: self.outcome.utf8,
            mods: tessera_primitives::input::Mods(self.outcome.depressed),
        })
    }
}

/// Prepared capability endpoint for one sandboxed application instance.
///
/// Before activation the socket has a short-lived randomized host pathname so
/// bubblewrap can bind-mount the socket inode. The launcher must unlink that
/// pathname and close all connections queued before the sandbox gate opens.
/// Once activated, only the bind mount inside that sandbox can reach it.
pub struct InteractionDomainPortal {
    interaction_domain: InteractionDomainId,
    path: PathBuf,
    listener: UnixListener,
}

impl InteractionDomainPortal {
    pub fn interaction_domain(&self) -> InteractionDomainId {
        self.interaction_domain
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn try_clone_listener(&self) -> std::io::Result<UnixListener> {
        self.listener.try_clone()
    }
}

impl Drop for InteractionDomainPortal {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        if let Some(parent) = self.path.parent() {
            let _ = std::fs::remove_dir(parent);
        }
    }
}

fn random_portal_token() -> std::io::Result<String> {
    let mut bytes = [0u8; 16];
    let mut random = std::fs::File::open("/dev/urandom")?;
    std::io::Read::read_exact(&mut random, &mut bytes)?;
    let mut token = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut token, "{byte:02x}");
    }
    Ok(token)
}

/// Errors bringing up the server.
#[derive(Debug)]
pub enum ServerError {
    DisplayCreate,
    Socket,
    Shm,
    SeatGlobal,
}

impl std::fmt::Display for ServerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::DisplayCreate => f.write_str("wl_display_create failed"),
            Self::Socket => f.write_str("wl_display_add_socket_auto failed"),
            Self::Shm => f.write_str("wl_display_init_shm failed"),
            Self::SeatGlobal => f.write_str("wl_global_create failed for the bootstrap seat"),
        }
    }
}

impl std::error::Error for ServerError {}

/// Errors changing live interaction domain/seat topology after server startup.
#[derive(Debug)]
pub enum InteractionDomainRuntimeError {
    Model(InteractionDomainError),
    Keyboard(String),
    SeatGlobal,
    OutputGlobal,
    SeatUnavailable(SeatId),
    InteractionDomainHasNoSeat(InteractionDomainId),
    AccessibilityObservationTooLarge { limit: usize },
    Portal(String),
}

impl std::fmt::Display for InteractionDomainRuntimeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Model(err) => write!(f, "{err}"),
            Self::Keyboard(msg) => write!(f, "failed to initialize independent XKB state: {msg}"),
            Self::SeatGlobal => f.write_str("wl_global_create failed for the agent seat"),
            Self::OutputGlobal => {
                f.write_str("wl_global_create failed for the InteractionDomain virtual output")
            }
            Self::SeatUnavailable(seat) => {
                write!(f, "seat {} is unknown, paused, or revoked", seat.0)
            }
            Self::InteractionDomainHasNoSeat(id) => {
                write!(f, "interaction_domain {} has no logical seat", id.0)
            }
            Self::AccessibilityObservationTooLarge { limit } => write!(
                f,
                "InteractionDomain accessibility observation exceeds the {limit}-object safety bound"
            ),
            Self::Portal(msg) => {
                write!(f, "failed to create InteractionDomain launch portal: {msg}")
            }
        }
    }
}

impl std::error::Error for InteractionDomainRuntimeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Model(err) => Some(err),
            _ => None,
        }
    }
}

impl From<InteractionDomainError> for InteractionDomainRuntimeError {
    fn from(err: InteractionDomainError) -> Self {
        Self::Model(err)
    }
}
