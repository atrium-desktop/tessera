//! Direct-display backend built on atomic DRM/KMS, libseat, and libinput.
//!
//! gfx renders into exportable offscreen Vulkan images. Each completed image
//! is imported as a DRM framebuffer and attached to the primary plane with an
//! atomic commit. The device runs three in-flight frame slots (see
//! `host::FRAMES_IN_FLIGHT`), so the slot a new frame renders into was retired
//! from scanout one flip earlier — rendering never aliases the image the CRTC
//! is still scanning. `pending_flips` exposes that ownership boundary to the
//! runtime presentation state machine: event/input dispatch remains live, but
//! a second atomic batch cannot start until every CRTC retires the first one.
//!
//! KMS planes are *output layers*, not scene layers (ADR-0234). The background
//! and always-on-top are compositor z-order semantics; only primary, cursor,
//! and a policy-enabled, `TEST_ONLY`-proven overlay may allocate a plane
//! (ADR-0235). Plane discovery and allocation live in `planes`.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ops::RangeBounds;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, IntoRawFd, OwnedFd, RawFd};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

mod content_type;
mod plane_commit;
pub(crate) use plane_commit::rotate_cursor_sprite;
use plane_commit::*;
mod device;
mod events;
mod multi_gpu;
mod output;
mod planes;
mod sampled_pixels;
mod vrr;

pub use sampled_pixels::LinearImageAllocator;

use device::PresentedComposite;
use output::*;
use planes::*;

use drm::buffer::{Buffer, DrmFourcc, DrmModifier, Handle as BufferHandle, PlanarBuffer};
use drm::control::{
    self, AtomicCommitFlags, Device as ControlDevice, FbCmd2Flags, Mode, ModeTypeFlags,
    ResourceHandle, atomic, connector, crtc, plane, property,
};
use drm::{Device as BasicDevice, DriverCapability};
use input::event::EventTrait;
use input::event::device::DeviceEvent;
use input::event::gesture::{
    GestureEndEvent, GestureEvent, GestureEventCoordinates, GestureEventTrait, GestureHoldEvent,
    GesturePinchEvent, GesturePinchEventTrait, GestureSwipeEvent,
};
use input::event::keyboard::{KeyboardEvent, KeyboardEventTrait};
use input::event::pointer::{
    Axis, PointerEvent, PointerEventTrait, PointerScrollEvent, PointerScrollWheelEvent,
};
use input::event::tablet_tool::{
    ProximityState, TabletToolButtonEvent, TabletToolEvent, TabletToolEventTrait, TabletToolType,
    TipState,
};
use input::event::touch::{TouchEvent, TouchEventPosition, TouchEventSlot};
use input::{
    Device, DeviceCapability, DeviceConfigResult, DragLockState, Event, Libinput,
    LibinputInterface, ScrollMethod,
};
use tessera_desktop::output::ColorPolicy;
use tessera_desktop::output::ModeSpec;
use tessera_desktop::output::OutputKind;
use tessera_desktop::output::OutputMode;
use tessera_desktop::output::Scale;
use tessera_desktop::output::automatic_scale;
use tessera_desktop::output::physical_ppi;
use tessera_primitives::Size;
use tessera_primitives::completion::{FlipReceipt, FlipSignal, FlipStamp, FlipState};
use tessera_primitives::input::ButtonState;
use tessera_primitives::input::InputEvent;
use tessera_primitives::input::InputStatus;
use tessera_primitives::input::MouseCapabilities;
use tessera_primitives::input::MouseConfig;
use tessera_primitives::input::MouseStatus;
use tessera_primitives::input::PointerAxis;
use tessera_primitives::input::PointerAxisFrame;
use tessera_primitives::input::PointerAxisRelativeDirection;
use tessera_primitives::input::PointerAxisSource;
use tessera_primitives::input::PointerGestureEvent;
use tessera_primitives::input::TabletEvent;
use tessera_primitives::input::TabletToolInfo;
use tessera_primitives::input::TouchpadCapabilities;
use tessera_primitives::input::TouchpadConfig;
use tessera_primitives::input::TouchpadScrollMethod;
use tessera_primitives::input::TouchpadStatus;

use crate::Backend;

/// Errors that prevent direct-display operation.
#[derive(Debug)]
pub enum DrmError {
    Seat(String),
    NoCard(String),
    Io(std::io::Error),
    NoConnector,
    NoCrtc,
    NoPlane,
    MalformedFormats(&'static str),
    DesktopTooLarge(u32, u32),
    MissingProperty(&'static str),
    InputSeat(String),
    Gfx(optics_gfx::Error),
    DmabufUnsupported,
    Inactive,
    Busy,
    FlipTimeout,
    Reconfigured,
    ScanoutUnsupported,
    CursorUnsupported(&'static str),
    CursorFallback,
}

impl std::fmt::Display for DrmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Seat(msg) => write!(f, "libseat: {msg}"),
            Self::NoCard(tried) => write!(f, "no usable DRM card was found (tried {tried})"),
            Self::Io(err) => write!(f, "DRM/KMS: {err}"),
            Self::NoConnector => f.write_str("no connected DRM connector with a display mode"),
            Self::NoCrtc => f.write_str("connector has no compatible CRTC"),
            Self::NoPlane => f.write_str(
                "CRTC has no compatible primary plane supporting XRGB8888/ARGB8888 dma-buf scanout",
            ),
            Self::MalformedFormats(msg) => write!(f, "DRM IN_FORMATS blob is malformed: {msg}"),
            Self::DesktopTooLarge(w, h) => {
                write!(f, "combined output framebuffer {w}x{h} exceeds DRM limits")
            }
            Self::MissingProperty(prop) => {
                write!(f, "DRM object is missing required atomic property {prop}")
            }
            Self::InputSeat(seat) => write!(f, "libinput could not bind seat {seat}"),
            Self::Gfx(err) => write!(f, "gfx: {err}"),
            Self::DmabufUnsupported => {
                f.write_str("gfx could not create exportable dma-buf render targets")
            }
            Self::Inactive => f.write_str("DRM session is inactive"),
            Self::Busy => f.write_str("previous DRM atomic commit is still being cleaned up"),
            Self::FlipTimeout => f.write_str("timed out waiting for a KMS page flip"),
            Self::Reconfigured => {
                f.write_str("display set changed during presentation; frame skipped")
            }
            Self::ScanoutUnsupported => f.write_str("client buffer cannot be scanned out directly"),
            Self::CursorUnsupported(msg) => write!(f, "hardware cursor unsupported: {msg}"),
            Self::CursorFallback => f.write_str(
                "hardware cursor atomic commit was rejected; retry with software composition",
            ),
        }
    }
}

impl std::error::Error for DrmError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            Self::Gfx(err) => Some(err),
            _ => None,
        }
    }
}

impl From<std::io::Error> for DrmError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<optics_gfx::Error> for DrmError {
    fn from(err: optics_gfx::Error) -> Self {
        Self::Gfx(err)
    }
}

/// Map an atomic-commit failure to a backend error. EBUSY is an allowed result
/// for a non-blocking atomic update while an earlier update is still pending;
/// a page-flip event marks `flip_done`, which can precede the kernel's terminal
/// `cleanup_done`. EACCES/EPERM means the session lost DRM master to a VT
/// switch whose seat Disable event has not been dispatched yet. All three are
/// transient frame-skip conditions and must never kill the compositor.
///
/// The classification is pure: recording what a rejection means for session
/// ownership belongs to [`MasterOwnership`], because only the backend can
/// demote itself and only the seat can restore it.
fn commit_error(error: std::io::Error) -> DrmError {
    match error.raw_os_error() {
        Some(libc::EBUSY) => DrmError::Busy,
        Some(libc::EACCES) | Some(libc::EPERM) => DrmError::Inactive,
        _ => DrmError::Io(error),
    }
}

fn commit_error_is_transient(error: &std::io::Error) -> bool {
    matches!(
        error.raw_os_error(),
        Some(libc::EBUSY | libc::EACCES | libc::EPERM)
    )
}

/// Clip desktop-wide damage rectangles (physical framebuffer pixels) to one
/// output's scanout rectangle, yielding the `drm_mode_rect` fields
/// `(x1, y1, x2, y2)` for each `FB_DAMAGE_CLIPS` entry. `None` damage means
/// "unknown" and covers the whole output; an empty result slice means the
/// output is untouched by this frame's damage. Each input rect is clipped
/// independently so disjoint dirty regions (e.g. a video window plus a clock
/// tick) survive as separate clips instead of being unioned into one spanning
/// rect — which would defeat PSR2 / panel self-refresh.
fn damage_clip_for_output(
    damage: Option<&[tessera_primitives::Rect]>,
    output_x: u32,
    output_y: u32,
    width: u32,
    height: u32,
) -> Vec<[i32; 4]> {
    let (ox, oy) = (output_x as i32, output_y as i32);
    let full = [ox, oy, ox + width as i32, oy + height as i32];
    let Some(rects) = damage else {
        return vec![full];
    };
    let mut out = Vec::with_capacity(rects.len());
    for damage in rects {
        let x1 = damage.origin.x.max(ox);
        let y1 = damage.origin.y.max(oy);
        let x2 = (damage.origin.x.saturating_add(damage.size.w)).min(full[2]);
        let y2 = (damage.origin.y.saturating_add(damage.size.h)).min(full[3]);
        if x2 > x1 && y2 > y1 {
            out.push([x1, y1, x2, y2]);
        }
    }
    out
}

#[derive(Debug)]
struct Card {
    device: libseat::Device,
    path: PathBuf,
    monotonic_flip_timestamps: bool,
}

impl Card {
    fn commit_timestamp(&self) -> Option<std::time::Duration> {
        if !self.monotonic_flip_timestamps {
            return None;
        }
        crate::monotonic_time()
    }
}

impl AsFd for Card {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.device.as_fd()
    }
}

impl DrmBackend {
    /// Resolve the receipt synchronously after accepting this output, before
    /// dispatch can retire its flip. A foreign staging job owns its own signal.
    pub fn pending_flip_receipt(&mut self, connector: &str) -> Option<FlipReceipt> {
        for card in &self.secondary_cards {
            if let Some(receipt) = card.staging_receipt(connector) {
                return Some(receipt);
            }
        }
        let primary = self.displays.outputs.iter().zip(&mut self.slots);
        let secondary = self
            .secondary_cards
            .iter_mut()
            .flat_map(|card| card.displays.outputs.iter().zip(&mut card.slots));
        primary
            .chain(secondary)
            .find(|(output, slot)| output.name == connector && slot.pending)
            .map(|(_, slot)| slot.track_pending_flip())
    }

    /// Last hardware presentation in CLOCK_MONOTONIC units, without collecting statistics.
    pub fn last_flip_mono_us(&self, connector: &str) -> Option<u64> {
        self.output_flip_slots()
            .find(|(name, _)| *name == connector)?
            .1
            .flip_timing
            .latest?
            .flip_mono_us
    }

    /// Snapshot the latest completed hardware flip on each output.
    pub fn flip_samples(
        &self,
    ) -> impl Iterator<Item = (&str, DrmFlipSample, FlipWindowStats, FlipWindowStats)> {
        self.output_flip_slots().filter_map(|(connector, slot)| {
            let timing = &slot.flip_timing;
            timing.latest.map(|sample| {
                (
                    connector,
                    sample,
                    timing.commit_to_flip.stats(),
                    timing.intervals.stats(),
                )
            })
        })
    }

    /// Snapshot accepted commit serials for active physical outputs.
    pub fn flip_submission_baseline(&self) -> std::collections::BTreeMap<String, u64> {
        self.output_flip_slots()
            .map(|(connector, slot)| (connector.to_owned(), slot.submission_serial))
            .collect()
    }

    fn output_flip_slots(&self) -> impl Iterator<Item = (&str, &PlaneSlot)> {
        let primary = self.displays.outputs.iter().zip(&self.slots);
        let secondary = self
            .secondary_cards
            .iter()
            .flat_map(|card| card.displays.outputs.iter().zip(&card.slots));
        primary
            .chain(secondary)
            .map(|(output, slot)| (output.name.as_str(), slot))
    }

    pub fn track_flips_since(
        &mut self,
        baseline: &std::collections::BTreeMap<String, u64>,
        tracked: &mut std::collections::BTreeMap<String, SecureFlip>,
    ) {
        let primary = self.displays.outputs.iter().zip(&mut self.slots);
        let secondary = self
            .secondary_cards
            .iter_mut()
            .flat_map(|card| card.displays.outputs.iter().zip(&mut card.slots));
        for (output, slot) in primary.chain(secondary) {
            if slot.pending
                && baseline
                    .get(&output.name)
                    .is_some_and(|serial| *serial != slot.submission_serial)
            {
                if tracked
                    .get(&output.name)
                    .is_some_and(|record| record.presented_on(slot))
                {
                    continue;
                }
                tracked.insert(
                    output.name.clone(),
                    SecureFlip {
                        slot: Rc::clone(&slot.flip_identity),
                        receipt: slot.track_pending_flip(),
                    },
                );
            }
        }
    }

    /// Check the actual active CRTCs against the submitted lock receipts.
    pub fn secure_flips_presented(
        &self,
        tracked: &std::collections::BTreeMap<String, SecureFlip>,
    ) -> bool {
        let mut slots = self.output_flip_slots().peekable();
        slots.peek().is_some()
            && slots.all(|(connector, slot)| {
                tracked
                    .get(connector)
                    .is_some_and(|record| record.presented_on(slot))
            })
    }
}

impl BasicDevice for Card {}
impl ControlDevice for Card {}

#[derive(Debug, Clone, Copy)]
struct OutputAtomicProperties {
    connector_crtc_id: property::Handle,
    crtc_mode_id: property::Handle,
    crtc_active: property::Handle,
    /// Connector `Colorspace` property plus the harvested enum values for
    /// `Default` and `BT2020_RGB` (None when the driver exposes neither the
    /// property nor those values). Set on every commit — the property is
    /// sticky, so an SDR commit after HDR must reset it explicitly.
    connector_colorspace: Option<(property::Handle, u64, u64)>,
    /// Connector `HDR_OUTPUT_METADATA` blob property (CTA-861.3 static
    /// metadata type 1). Set for HDR commits, cleared (blob 0) for SDR.
    connector_hdr_metadata: Option<property::Handle>,
    /// Connector `max bpc` range property. Driven to 10 for deep-color/HDR
    /// modes, 8 for SDR — drivers otherwise clamp it on their own.
    connector_max_bpc: Option<property::Handle>,
    /// Connector `content type` enum (HDMI/DP content-type signaling),
    /// usually HDMI-only. Restated on every commit (ADR-0271).
    connector_content_type: Option<content_type::ConnectorContentTypeProperty>,
    /// CRTC `VRR_ENABLED`, present only when the connector's `vrr_capable`
    /// reads 1 (ADR-0272). Restated on every commit.
    crtc_vrr_enabled: Option<property::Handle>,
    /// CRTC `GAMMA_LUT` blob property and the driver's table size
    /// (`GAMMA_LUT_SIZE`, typically 256 or 1024 entries). Night light
    /// programs a per-channel gain ramp here; absent on legacy drivers.
    crtc_gamma_lut: Option<(property::Handle, u32)>,
    /// Connector `link-status` enum property (0 = Good, 1 = Bad). When the
    /// kernel signals link degradation via hotplug + `Bad`, userspace must
    /// write `0` (Good) on the retraining `ALLOW_MODESET` commit.
    connector_link_status: Option<property::Handle>,
}

#[derive(Debug)]
struct Output {
    connector: connector::Handle,
    name: String,
    crtc: crtc::Handle,
    /// Output-layer plane allocation for this CRTC. The primary plane carries
    /// either a compositor output or one eligible client dma-buf; cursor is
    /// optional; overlay is allocated only when its policy is enabled and the
    /// complete set passes `TEST_ONLY` (ADR-0234, ADR-0235).
    planes: OutputPlanes,
    mode: Mode,
    /// Rectangle of the shared framebuffer this output scans. For an extended
    /// output this is its own mode; for a mirror it is the source output's
    /// rectangle, scaled by the plane to this output's destination rectangle.
    source_size: (u32, u32),
    /// Plane destination in CRTC coordinates `(x, y, w, h)`. Extended outputs
    /// fill the mode; a mirror preserves the source aspect ratio and leaves
    /// black bars when the two aspects differ.
    destination: (i32, i32, u32, u32),
    /// Extended output or presentation alias (ADR-0243).
    role: tessera_desktop::output::OutputRole,
    /// Whether `role` came from explicit configuration or the session policy.
    role_source: tessera_desktop::output::OutputRoleSource,
    mode_blob: property::Value<'static>,
    mode_blob_id: u64,
    x: u32,
    y: u32,
    /// Physical display dimensions reported by the DRM connector/EDID.
    physical_size_mm: Option<(u32, u32)>,
    /// Validated diagonal density for diagnostics. `None` means the physical
    /// dimensions were absent or failed the plausibility checks.
    ppi: Option<f32>,
    kind: OutputKind,
    /// Hardware-derived default. A `[[output]] scale` policy can still
    /// override this after the backend snapshot reaches the compositor.
    scale: Scale,
    props: OutputAtomicProperties,
    /// The connector's advertised modes at selection time (deduplicated,
    /// highest resolution first), surfaced through `output_infos`.
    available_modes: Vec<OutputMode>,
    /// HDR/wide-gamut capabilities parsed from the connector's EDID.
    color_caps: tessera_primitives::edid::EdidColorCapabilities,
    /// True when the kernel reported `link-status != Good` during probe and
    /// this connector requires a retraining modeset.
    link_bad: bool,
    /// Wanted and last-written connector `content type` values.
    content_type: content_type::ContentTypeState,
    /// Wanted and last-accepted `VRR_ENABLED`.
    vrr: vrr::VrrState,
    /// The transform the compositor applies to this output (ADR-0273), as
    /// pushed from the server's geometry. Absolute input rotates through it.
    transform: tessera_primitives::Transform,
    /// The color pipeline this output's own render target runs (ADR-0274).
    /// Equal to the session floor unless the output's policy asks for more
    /// and its assigned primary plane scans the needed 10-bit format.
    color_mode: DisplayColorMode,
    /// Modifiers for this output's own target surface when `color_mode`
    /// differs from the session's. Empty means the session intersection.
    target_modifiers: Vec<u64>,
    /// Per-output CTA-861.3 `HDR_OUTPUT_METADATA` property blob (ADR-0274),
    /// populated when `color_mode == DisplayColorMode::Hdr` and destroyed with
    /// the output's other blobs.
    hdr_metadata_blob: Option<(property::Value<'static>, u64)>,
    /// Payload bytes baked into `hdr_metadata_blob`, used on hotplug to preserve
    /// unchanged blobs without forcing a spurious property update.
    hdr_metadata_bytes: Option<[u8; 32]>,
    /// Linux DRM `dev_t` of the KMS card owning this output's CRTC (ADR-0276).
    scanout_dev_id: u64,
    /// True when this output's scanout card differs from the render device.
    foreign: bool,
}

/// The session-wide color pipeline mode. The compositor renders one shared
/// framebuffer for every output, so the pixel encoding is uniform: HDR
/// engages only when all active outputs allow and support it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DisplayColorMode {
    /// 8-bit sRGB (the default).
    Sdr,
    /// 10-bit sRGB in an RGB10A2-class container — deep color for banding.
    SdrDeepColor,
    /// BT.2020 PQ (HDR10-class) in an RGB10A2-class container.
    Hdr,
}

impl DisplayColorMode {
    /// Ordering by bit depth and range: SDR < deep color < HDR.
    fn rank(self) -> u8 {
        match self {
            DisplayColorMode::Sdr => 0,
            DisplayColorMode::SdrDeepColor => 1,
            DisplayColorMode::Hdr => 2,
        }
    }

    fn from_pipeline(pipeline: tessera_desktop::output::ColorPipeline) -> Self {
        match pipeline {
            tessera_desktop::output::ColorPipeline::Sdr => DisplayColorMode::Sdr,
            tessera_desktop::output::ColorPipeline::SdrDeepColor => DisplayColorMode::SdrDeepColor,
            tessera_desktop::output::ColorPipeline::Hdr => DisplayColorMode::Hdr,
        }
    }

    fn pipeline(self) -> tessera_desktop::output::ColorPipeline {
        match self {
            DisplayColorMode::Sdr => tessera_desktop::output::ColorPipeline::Sdr,
            DisplayColorMode::SdrDeepColor => tessera_desktop::output::ColorPipeline::SdrDeepColor,
            DisplayColorMode::Hdr => tessera_desktop::output::ColorPipeline::Hdr,
        }
    }

    /// The framebuffer fourcc candidates in preference order.
    fn fb_candidates(self) -> &'static [DrmFourcc] {
        match self {
            DisplayColorMode::Sdr => &[DrmFourcc::Xrgb8888, DrmFourcc::Argb8888],
            DisplayColorMode::SdrDeepColor | DisplayColorMode::Hdr => &[
                DrmFourcc::Xbgr2101010,
                DrmFourcc::Abgr2101010,
                DrmFourcc::Xrgb8888,
                DrmFourcc::Argb8888,
            ],
        }
    }
}

#[derive(Debug)]
struct DisplaySet {
    outputs: Vec<Output>,
    size: (u32, u32),
    format: DrmFourcc,
    modifiers: Vec<u64>,
    /// Exact format/modifier intersections accepted by every selected
    /// primary plane. This is broader than the compositor render-target
    /// format above and governs client direct scanout.
    scanout_formats: HashMap<u32, Vec<u64>>,
    /// The negotiated session color pipeline. Derived from `format` and the
    /// requested policy: an 8-bit format means SDR regardless of intent.
    color_mode: DisplayColorMode,
    /// The ICC profile driving the framebuffer's content space (SDR modes
    /// only): the first connected connector with an `icc_profile` config
    /// entry, in connector order.
    icc_profile: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
struct OutputSignature {
    name: String,
    width: u32,
    height: u32,
    refresh: u32,
    scale_bits: u32,
    x: u32,
    y: u32,
    cursor: bool,
    mirror: bool,
    role_source: tessera_desktop::output::OutputRoleSource,
    source_width: u32,
    source_height: u32,
    destination: (i32, i32, u32, u32),
    overlay: AuxPlaneAllocation,
}
type DisplaySignature = (
    DrmFourcc,
    Vec<u64>,
    Vec<(u32, Vec<u64>)>,
    DisplayColorMode,
    Option<String>,
    Vec<OutputSignature>,
);

#[derive(Debug)]
struct PrimaryScanout {
    framebuffer: control::framebuffer::Handle,
    gem: BufferHandle,
    /// Distinct auxiliary GEM handles imported for multi-plane client buffers
    /// (planes 1..=3 whose BO differs from plane 0). Empty for single-plane
    /// and shared-BO multi-plane buffers.
    extra_gems: [Option<BufferHandle>; 3],
    slot: u32,
    /// Framebuffer format, modifier, and pixel extent. Linux DRM's
    /// `DRM_MODE_PAGE_FLIP_ASYNC` requires an identical layout to the
    /// currently scanned-out framebuffer; comparing this prevents a one-time
    /// format/modifier transition from falsely poisoning `async_flip_unsupported`.
    layout: (DrmFourcc, DrmModifier, (u32, u32)),
    acquire_fence: Option<OwnedFd>,
    ownership: PrimaryScanoutOwnership,
    /// gfx image lease shared by every CRTC scanning this composited frame.
    /// The ring slot becomes reusable only when the last slot referencing the
    /// image retires and drops its lease (ADR-0185).
    lease: Option<std::rc::Rc<optics_gfx::DmabufLease>>,
    /// Raw KMS `(COLOR_ENCODING, COLOR_RANGE)` enum values to program for a
    /// YUV client buffer (`wp_color_representation_v1`, ADR-0275).
    yuv_color: Option<(u64, u64)>,
}

/// Sticky CRTC/connector properties last accepted by KMS on one output slot.
///
/// Re-submitting unchanged connector/CRTC properties on every steady-state
/// vblank is redundant and interferes with `i915` PSR2 / atomic async flip
/// checks. Tracking the committed snapshot lets `commit_scanout` emit these
/// properties only on modeset or actual state transitions (ADR-0271, ADR-0272,
/// ADR-0274).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CommittedOutputProps {
    signaled_mode: DisplayColorMode,
    content_type: u64,
    vrr_enabled: u64,
}

#[derive(Debug)]
struct PlaneSlot {
    crtc: crtc::Handle,
    /// Framebuffer currently programmed on this CRTC's primary plane.
    current: Option<PrimaryScanout>,
    /// Previous primary framebuffer whose page-flip event has not arrived.
    retiring: Option<PrimaryScanout>,
    /// Overlay/underlay client buffer currently programmed on this CRTC (ADR-0291).
    current_overlay: Option<OverlayScanout>,
    /// Previous overlay/underlay buffer on this CRTC awaiting page-flip retirement.
    retiring_overlay: Option<OverlayScanout>,
    /// Semantic source of `current`.
    source: Option<PrimaryPlaneSource>,
    /// Primary-plane geometry (`UnionLayout` vs `ModeSizedTarget`) programmed
    /// for `current`, so `probe_overlay` validates against the real active
    /// primary framebuffer geometry on secondary extended outputs (ADR-0268).
    geometry: device::PrimaryScanoutGeometry,
    /// A flip is committed and its page-flip event has not arrived.
    pending: bool,
    flip_timing: FlipTiming,
    flip_completion: Option<(FlipSignal, FlipReceipt)>,
    flip_identity: Rc<()>,
    submission_serial: u64,
    /// This CRTC/connector has completed its initial modeset since the last
    /// power-on, hotplug, or VT resume.
    modeset_done: bool,
    /// Sticky connector/CRTC properties committed on this output since the last
    /// modeset. `None` forces a full property write on the next commit.
    committed_props: Option<CommittedOutputProps>,
    /// Set once the kernel rejects a minimal `DRM_MODE_PAGE_FLIP_ASYNC` commit
    /// on this output with a permanent error (e.g. `EINVAL` on eDP PSR2), so
    /// subsequent frames skip the futile async attempt until the next modeset.
    async_flip_unsupported: bool,
}

/// A secure presentation receipt scoped to one output allocation.
pub struct SecureFlip {
    slot: Rc<()>,
    receipt: FlipReceipt,
}

impl SecureFlip {
    fn presented_on(&self, slot: &PlaneSlot) -> bool {
        Rc::ptr_eq(&self.slot, &slot.flip_identity)
            && matches!(self.receipt.state(), FlipState::Presented(_))
    }
}

impl PlaneSlot {
    fn track_pending_flip(&mut self) -> FlipReceipt {
        self.flip_completion
            .get_or_insert_with(FlipSignal::pending)
            .1
            .clone()
    }

    fn mark_flip_presented(
        &mut self,
        event: &control::PageFlipEvent,
        connector: &str,
        monotonic: bool,
    ) -> Option<FlipStamp> {
        if !self.pending {
            return None;
        }
        self.pending = false;
        let mut stamp = self.flip_timing.complete(event, connector, monotonic);
        stamp.variable_refresh = self
            .committed_props
            .as_ref()
            .is_some_and(|p| p.vrr_enabled != 0);
        if let Some((signal, _)) = self.flip_completion.take() {
            signal.presented(stamp);
        }
        Some(stamp)
    }

    fn mark_scanout_disabled(&mut self) {
        self.flip_identity = Rc::new(());
        self.flip_timing = FlipTiming::default();
        if let Some((signal, _)) = self.flip_completion.take() {
            signal.retired();
        }
    }

    /// Reclaim scanout ownership after a lost page-flip event without falsely
    /// confirming presentation: rotates `flip_identity`, retires any pending
    /// flip receipt (`FlipState::Retired` unblocks retired client buffers while
    /// keeping `SecureFlip::presented_on == false`), and clears `pending`.
    fn recover_lost_flip(&mut self) {
        self.flip_identity = Rc::new(());
        if let Some((signal, _)) = self.flip_completion.take() {
            signal.retired();
        }
        if self.pending {
            self.flip_timing = FlipTiming::default();
        }
        self.pending = false;
        self.source = None;
    }
}

#[derive(Debug, Default)]
struct FlipTiming {
    sequence: u64,
    asynchronous: bool,
    commit_started: Option<std::time::Duration>,
    commit_returned: Option<std::time::Duration>,
    gpu_sample: Option<std::num::NonZeroU64>,
    render_fence: Option<OwnedFd>,
    previous_flip: Option<std::time::Duration>,
    latest: Option<DrmFlipSample>,
    commit_to_flip: FlipWindow,
    intervals: FlipWindow,
}

const FLIP_WINDOW: usize = 128;

#[derive(Debug)]
struct FlipWindow {
    values: [u64; FLIP_WINDOW],
    next: usize,
    len: usize,
}

impl Default for FlipWindow {
    fn default() -> Self {
        Self {
            values: [0; FLIP_WINDOW],
            next: 0,
            len: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct FlipWindowStats {
    pub samples: u32,
    pub p99_us: u64,
    pub max_us: u64,
}

impl FlipWindow {
    fn record(&mut self, value: Option<u64>) {
        if let Some(value) = value {
            self.values[self.next] = value;
            self.next = (self.next + 1) % FLIP_WINDOW;
            self.len = (self.len + 1).min(FLIP_WINDOW);
        }
    }

    fn stats(&self) -> FlipWindowStats {
        if self.len == 0 {
            return FlipWindowStats::default();
        }
        let mut sorted = self.values;
        sorted[..self.len].sort_unstable();
        FlipWindowStats {
            samples: self.len as u32,
            p99_us: sorted[(self.len * 99).div_ceil(100) - 1],
            max_us: sorted[self.len - 1],
        }
    }
}

/// The last completed atomic presentation on one CRTC.
#[derive(Debug, Clone, Copy)]
pub struct DrmFlipSample {
    pub crtc: u32,
    pub sequence: u32,
    pub commit_to_flip_us: Option<u64>,
    pub interval_us: Option<u64>,
    pub flip_mono_us: Option<u64>,
    pub last_vblank_gap: Option<DrmVblankGap>,
}

/// Most recent pair of flips separated by multiple vblanks, including idle time.
#[derive(Debug, Clone, Copy)]
pub struct DrmVblankGap {
    pub sequence: u32,
    pub vblanks: u32,
    pub interval_us: u64,
    pub flip_mono_us: Option<u64>,
}

impl FlipTiming {
    /// Sample immediately after the successful ioctl, before blob cleanup.
    /// A nonblocking return does not establish hardware latch time.
    fn trace_return() -> Option<std::time::Duration> {
        if log::log_enabled!(target: "tessera::scanout", log::Level::Trace)
            || log::log_enabled!(target: "tessera::gpu_frame", log::Level::Trace)
        {
            crate::monotonic_time()
        } else {
            None
        }
    }

    /// KMS imported the input fence on success. Tracing can keep that same
    /// descriptor until the flip event, where its signal time is available.
    fn submitted(
        &mut self,
        started: Option<std::time::Duration>,
        returned: Option<std::time::Duration>,
        frame: Option<std::num::NonZeroU64>,
        input_fence: Option<OwnedFd>,
    ) {
        self.commit_started = started;
        self.commit_returned = returned;
        self.gpu_sample = frame;
        self.render_fence = input_fence.filter(|_| {
            log::log_enabled!(target: "tessera::scanout", log::Level::Trace)
                || log::log_enabled!(target: "tessera::gpu_frame", log::Level::Trace)
        });
    }

    fn complete(
        &mut self,
        flip: &control::PageFlipEvent,
        connector: &str,
        monotonic: bool,
    ) -> FlipStamp {
        // Extend the kernel MSC within this CRTC epoch, including u32 wrap.
        self.sequence = match self.latest {
            Some(previous) if previous.crtc == u32::from(flip.crtc) => self
                .sequence
                .wrapping_add(u64::from(flip.frame.wrapping_sub(previous.sequence))),
            _ => u64::from(flip.frame),
        };
        let hardware_clock = monotonic && !flip.duration.is_zero();
        let time = if hardware_clock {
            flip.duration
        } else {
            crate::monotonic_time().unwrap_or_default()
        };
        let stamp = FlipStamp {
            monotonic_ns: time.as_nanos().min(u128::from(u64::MAX)) as u64,
            sequence: self.sequence,
            hardware_clock,
            vsync: !std::mem::take(&mut self.asynchronous),
            variable_refresh: false,
        };
        let elapsed_us = |start| {
            flip.duration
                .checked_sub(start)
                .map(|elapsed| elapsed.as_micros().min(u64::MAX as u128) as u64)
        };
        let commit_started = self.commit_started.take();
        let commit_return_mono_us = self.commit_returned.take().map(|stamp| stamp.as_micros());
        let crtc = flip.crtc.into();
        let flip_mono_us =
            monotonic.then(|| flip.duration.as_micros().min(u64::MAX as u128) as u64);
        // Accept natural u32 wrap, but never mix different CRTC timelines
        // or clock domains in one latency window.
        let previous_time = self.previous_flip.replace(flip.duration);
        let continuity = self.latest.and_then(|previous| {
            let cycles = flip.frame.wrapping_sub(previous.sequence);
            let elapsed = elapsed_us(previous_time?)?;
            (previous.crtc == crtc
                && previous.flip_mono_us.is_some() == monotonic
                && (1..=i32::MAX as u32).contains(&cycles)
                && elapsed > 0)
                .then_some((previous, cycles, elapsed))
        });
        let (interval_us, gap, last_vblank_gap) =
            if let Some((previous, cycles, elapsed)) = continuity {
                let gap = (cycles > 1).then_some(DrmVblankGap {
                    sequence: flip.frame,
                    vblanks: cycles,
                    interval_us: elapsed,
                    flip_mono_us,
                });
                (Some(elapsed), gap, gap.or(previous.last_vblank_gap))
            } else {
                if self.latest.is_some() {
                    self.intervals = FlipWindow::default();
                    self.commit_to_flip = FlipWindow::default();
                }
                (None, None, None)
            };
        let sample = DrmFlipSample {
            crtc,
            sequence: flip.frame,
            commit_to_flip_us: commit_started.and_then(elapsed_us),
            interval_us,
            flip_mono_us,
            last_vblank_gap,
        };
        self.commit_to_flip.record(sample.commit_to_flip_us);
        self.intervals.record(sample.interval_us);
        self.latest = Some(sample);
        if let Some(gap_record) = gap
            && tessera_telemetry::is_enabled(tessera_telemetry::Facet::SCANOUT)
        {
            let now_us = crate::monotonic_time()
                .map(|t| t.as_micros() as u64)
                .or(gap_record.flip_mono_us)
                .unwrap_or(0);
            tessera_telemetry::record(tessera_telemetry::FlightEvent::vblank_gap(
                now_us,
                gap_record.interval_us,
                u64::from(gap_record.sequence),
                sample.commit_to_flip_us.unwrap_or(0),
                gap_record.vblanks,
            ));
        }
        let render_fence = self.render_fence.take();
        let frame = self.gpu_sample.take();
        let frame_id = frame.map_or(0, |id| id.get());
        let scanout_trace = log::log_enabled!(target: "tessera::scanout", log::Level::Trace);
        let gap = gap.filter(|_| scanout_trace);
        let clock = if monotonic { "monotonic" } else { "unverified" };
        // Other surfaces can update on time while the window under study misses a refresh.
        // Direct and auxiliary-only submissions have no renderer sample.
        // Their KMS timestamps still belong to this exact CRTC and sequence.
        let detailed_scanout = scanout_trace
            && (log::log_enabled!(target: "tessera::app_frame", log::Level::Trace)
                || log::log_enabled!(target: "tessera::flip_detail", log::Level::Trace));
        let gpu_trace =
            frame.is_some() && log::log_enabled!(target: "tessera::gpu_frame", log::Level::Trace);
        let dispatch_mono_us = (scanout_trace || gpu_trace)
            .then(crate::monotonic_time)
            .flatten()
            .map(|time| time.as_micros());
        if !detailed_scanout {
            log::trace!(target: "tessera::scanout", "crtc={} flip_sequence={} flip_time_us={} frame={frame_id} interval_us={interval_us:?} connector={connector} clock={clock} dispatch_mono_us={dispatch_mono_us:?}",
                sample.crtc, sample.sequence, flip.duration.as_micros());
        }
        if gap.is_none() && !gpu_trace && !detailed_scanout {
            return stamp;
        }
        let commit_mono_us = commit_started.map(|stamp| stamp.as_micros());
        let render_ready =
            tessera_telemetry::fence::sync_file_signal_time(render_fence.as_ref().map(AsFd::as_fd));
        let render_ready_mono_us = render_ready.micros();
        if detailed_scanout {
            log::trace!(target: "tessera::scanout",
                "crtc={} flip_sequence={} flip_time_us={} frame={frame_id} interval_us={interval_us:?} commit_mono_us={commit_mono_us:?} commit_return_mono_us={commit_return_mono_us:?} render_ready_mono_us={render_ready_mono_us:?} render_ready_status={render_ready} connector={connector} clock={clock} dispatch_mono_us={dispatch_mono_us:?}",
                sample.crtc, sample.sequence, flip.duration.as_micros());
        }
        if let Some(gap) = gap {
            log::trace!(target: "tessera::scanout",
                "gap frame={frame_id} crtc={} flip_sequence={} vblanks={} commit_mono_us={commit_mono_us:?} commit_return_mono_us={commit_return_mono_us:?} render_ready_mono_us={render_ready_mono_us:?} render_ready_status={render_ready} connector={connector} clock={clock} dispatch_mono_us={dispatch_mono_us:?}",
                sample.crtc, sample.sequence, gap.vblanks);
        }
        if gpu_trace {
            let commit_to_flip_us = sample.commit_to_flip_us;
            log::trace!(
                target: "tessera::gpu_frame",
                "frame={frame_id} crtc={} flip_sequence={} flip_time_us={} interval_us={interval_us:?} commit_to_flip_us={commit_to_flip_us:?} render_ready_mono_us={render_ready_mono_us:?} commit_mono_us={commit_mono_us:?} commit_return_mono_us={commit_return_mono_us:?} render_ready_status={render_ready} connector={connector} clock={clock} dispatch_mono_us={dispatch_mono_us:?}",
                sample.crtc,
                sample.sequence,
                flip.duration.as_micros(),
            );
        }
        stamp
    }
}

/// A client buffer scanned out by one overlay plane. The buffer shares the
/// same import cache and retirement rules as a direct-scanout primary buffer,
/// but it never owns Primary.
#[derive(Debug)]
struct OverlayScanout {
    framebuffer: control::framebuffer::Handle,
    gem: BufferHandle,
    extra_gems: [Option<BufferHandle>; 3],
    acquire_fence: Option<OwnedFd>,
    ownership: PrimaryScanoutOwnership,
    output: String,
    plane: plane::Handle,
    /// Raw buffer rectangle the plane samples (16.16), derived from the
    /// surface's viewport and buffer scale (ADR-0270).
    source: tessera_primitives::ScanoutSource,
    target: tessera_primitives::Rect,
    zpos: Option<u32>,
    /// True when this plane sits below an alpha-enabled hole-punched Primary
    /// (ADR-0277).
    underlay: bool,
    primary_zpos: Option<u32>,
    /// Resolved raw KMS `(COLOR_ENCODING, COLOR_RANGE)` enum values for YUV
    /// overlay/underlay buffers (ADR-0275, ADR-0277).
    yuv_color: Option<(u64, u64)>,
}

/// Semantic source selected for the primary plane in this atomic commit.
/// Keeping this explicit prevents a boolean parameter from silently mixing
/// compositor framebuffer lifetime with client `wl_buffer` release rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PrimaryPlaneSource {
    Composited,
    DirectClient,
}

impl PrimaryPlaneSource {
    fn needs_kms_completion_fence(self) -> bool {
        matches!(self, Self::DirectClient)
    }
}

/// An overlay layer is only legal above the compositor framebuffer. A direct
/// client owns the complete output and leaves no Primary pixels underneath an
/// overlay (ADR-0237).
fn overlay_source_supported(source: PrimaryPlaneSource) -> bool {
    source == PrimaryPlaneSource::Composited
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PrimaryScanoutOwnership {
    /// An uncacheable compositor output import. It is destroyed when the
    /// scanout retires but does not use client `wl_buffer` release semantics.
    TransientCompositor,
    /// An uncacheable client direct-scanout import (when `fstat` identity is
    /// unavailable). Destroyed when the scanout retires or its commit fails.
    TransientClient,
    /// A compositor-output import is owned by the backend cache. PrimaryScanout
    /// retirement only drops this reference; the cache destroys the DRM
    /// framebuffer and GEM handle after invalidation and the last reference.
    Cached(CompositeFbKey),
    /// A client direct-scanout import owned by the bounded client scanout
    /// cache, avoiding per-frame `PRIME_FD_TO_HANDLE` + `ADDFB2` + `RMFB` +
    /// `GEM_CLOSE` ioctl churn across swapchain rotations.
    CachedClient(ClientFbKey),
}

impl PrimaryScanoutOwnership {
    fn matches_source(self, source: PrimaryPlaneSource) -> bool {
        matches!(
            (self, source),
            (
                Self::TransientCompositor | Self::Cached(_),
                PrimaryPlaneSource::Composited
            ) | (
                Self::TransientClient | Self::CachedClient(_),
                PrimaryPlaneSource::DirectClient
            )
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct DmabufIdentity {
    device: u64,
    inode: u64,
}

/// Complete identity of one gfx compositor-output swapchain image.
///
/// A slot number alone is insufficient: resize or surface recreation reuses
/// slot numbers for new dma-buf objects. The inode identity distinguishes the
/// backing object, while the layout fields prevent reuse after a format or
/// modifier reconfigure. `epoch` makes invalidation explicit even on drivers
/// whose dma-buf inode identity is unexpectedly recycled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct CompositeFbKey {
    epoch: u64,
    slot: u32,
    identity: DmabufIdentity,
    width: u32,
    height: u32,
    stride: u32,
    fourcc: u32,
    modifier: u64,
}

impl CompositeFbKey {
    /// Non-owning cache key sentinel used when a foreign scanout card's
    /// [`multi_gpu::CrossDeviceStagingRing`] owns the framebuffer lifetime.
    pub(super) fn staging_sentinel() -> Self {
        Self {
            epoch: u64::MAX,
            slot: u32::MAX,
            identity: DmabufIdentity {
                device: 0,
                inode: 0,
            },
            width: 0,
            height: 0,
            stride: 0,
            fourcc: 0,
            modifier: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct ClientFbKey {
    identity: DmabufIdentity,
    width: u32,
    height: u32,
    stride: u32,
    offset: u32,
    extra_layout: [(u32, u32); 3],
    fourcc: u32,
    modifier: u64,
}

#[derive(Debug)]
struct CachedCompositeFb {
    framebuffer: control::framebuffer::Handle,
    gem: BufferHandle,
    /// Number of submitted/imported `PrimaryScanout` values that still reference
    /// this entry. This includes failed commits until their error path releases
    /// the scanout, current scanout, and page-flip-retiring scanout.
    users: u32,
    /// False once another dma-buf replaces the same slot or the surface epoch
    /// is invalidated. Non-reusable entries are destroyed at users == 0.
    reusable: bool,
}

#[derive(Debug)]
struct CachedClientFb {
    framebuffer: control::framebuffer::Handle,
    gem: BufferHandle,
    extra_gems: [Option<BufferHandle>; 3],
    users: u32,
    reusable: bool,
    last_used: u64,
}

const MAX_CLIENT_SCANOUT_FBS: usize = 16;

#[derive(Debug)]
struct CursorBuffer {
    framebuffer: control::framebuffer::Handle,
    dumb: control::dumbbuffer::DumbBuffer,
    pixels: Vec<u8>,
    /// Size of the actual cursor art inside the fixed-size transparent KMS
    /// buffer. Plane programming uses the full driver-advertised dumb-buffer
    /// extent, while this value keeps cache lookup exact.
    content_size: (u32, u32),
    /// Cheap pre-filter for the pixel comparison below: sprites with
    /// different lengths or sizes are rejected without touching memory.
    len: usize,
}

impl CursorBuffer {
    fn matches(&self, size: (u32, u32), pixels: &[u8]) -> bool {
        self.content_size == size && self.len == pixels.len() && self.pixels.as_slice() == pixels
    }
}

/// Upper bound on distinct cursor sprites retained as KMS dumb buffers.
/// The set of distinct (shape, quantized-scale) pairs is bounded by the
/// theme (~tens) times active scales; entries beyond this bound are evicted
/// oldest-first so the cache cannot drift upward over a long session.
const MAX_CURSOR_BUFFERS: usize = 64;

#[derive(Debug, Clone)]
struct OutputCursorPlacement {
    connector: String,
    buffer: usize,
    /// CRTC-local physical hotspot position (`OutputGeometry::logical_point_to_physical`).
    position: (i32, i32),
    hotspot: (u32, u32),
}

#[derive(Debug, Clone)]
struct CursorState {
    buffer: usize,
    position: (i32, i32),
    hotspot: (u32, u32),
    /// Per-output CRTC-local placements (ADR-0273). Empty falls back to the
    /// global `position` against each output's union origin.
    per_output: Vec<OutputCursorPlacement>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CursorPlaneRect {
    src: (u32, u32, u32, u32),
    dst: (i32, i32, u32, u32),
}

#[derive(Debug)]
struct ImportedBuffer {
    size: (u32, u32),
    stride: u32,
    modifier: DrmModifier,
    format: DrmFourcc,
    /// Byte offset of the first pixel within the dma-buf object. Zero for the
    /// compositor's own export; a directly-scanned-out client buffer may carry
    /// a non-zero plane offset.
    offset: u32,
    gem: BufferHandle,
    /// Auxiliary planes (indices 1..=3): `(handle, stride, offset)`.
    extra_planes: [Option<(BufferHandle, u32, u32)>; 3],
}

/// Layout descriptor for a directly-scanned-out client dma-buf. Groups the
/// fields `import_scanout_client` needs beyond the duplicated fd, so the
/// import call stays readable.
struct ClientScanoutDesc {
    width: u32,
    height: u32,
    stride: u32,
    offset: u32,
    extra_planes: [Option<tessera_primitives::dmabuf::DmabufPlane>; 3],
    format: DrmFourcc,
    modifier: DrmModifier,
}

/// Import a planar client dma-buf into `card`, deduplicating shared GEM handles
/// so each kernel object is closed exactly once on rollback or release.
fn import_planar_dmabuf(
    card: &Card,
    fd: std::os::fd::BorrowedFd<'_>,
    desc: &ClientScanoutDesc,
) -> std::io::Result<(
    control::framebuffer::Handle,
    BufferHandle,
    [Option<BufferHandle>; 3],
)> {
    let gem = card.prime_fd_to_buffer(fd)?;
    let mut extra_planes: [Option<(BufferHandle, u32, u32)>; 3] = [None; 3];
    let mut extra_gems: [Option<BufferHandle>; 3] = [None; 3];
    for (i, plane) in desc.extra_planes.iter().enumerate() {
        if let Some(p) = plane {
            // SAFETY: callers pass live borrowed dma-buf fds from the server.
            let plane_fd = unsafe { std::os::fd::BorrowedFd::borrow_raw(p.fd) };
            let plane_gem = match card.prime_fd_to_buffer(plane_fd) {
                Ok(h) => h,
                Err(error) => {
                    let _ = card.close_buffer(gem);
                    for h in extra_gems.into_iter().flatten() {
                        let _ = card.close_buffer(h);
                    }
                    return Err(error);
                }
            };
            extra_planes[i] = Some((plane_gem, p.stride, p.offset));
            let already_tracked =
                plane_gem == gem || extra_gems.iter().take(i).flatten().any(|&h| h == plane_gem);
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
        Ok(framebuffer) => Ok((framebuffer, gem, extra_gems)),
        Err(error) => {
            let _ = card.close_buffer(gem);
            for h in extra_gems.into_iter().flatten() {
                let _ = card.close_buffer(h);
            }
            Err(error)
        }
    }
}

impl PlanarBuffer for ImportedBuffer {
    fn size(&self) -> (u32, u32) {
        self.size
    }

    fn format(&self) -> DrmFourcc {
        // VK_FORMAT_B8G8R8A8_UNORM has X/ARGB8888 byte layout on little-endian
        // Linux systems. The selected plane format decides whether alpha is
        // ignored or interpreted.
        self.format
    }

    fn modifier(&self) -> Option<DrmModifier> {
        (self.modifier != DrmModifier::Invalid).then_some(self.modifier)
    }

    fn pitches(&self) -> [u32; 4] {
        [
            self.stride,
            self.extra_planes[0].map_or(0, |(_, s, _)| s),
            self.extra_planes[1].map_or(0, |(_, s, _)| s),
            self.extra_planes[2].map_or(0, |(_, s, _)| s),
        ]
    }

    fn handles(&self) -> [Option<BufferHandle>; 4] {
        [
            Some(self.gem),
            self.extra_planes[0].map(|(h, _, _)| h),
            self.extra_planes[1].map(|(h, _, _)| h),
            self.extra_planes[2].map(|(h, _, _)| h),
        ]
    }

    fn offsets(&self) -> [u32; 4] {
        [
            self.offset,
            self.extra_planes[0].map_or(0, |(_, _, o)| o),
            self.extra_planes[1].map_or(0, |(_, _, o)| o),
            self.extra_planes[2].map_or(0, |(_, _, o)| o),
        ]
    }
}

#[derive(Debug, Clone, Copy)]
enum PendingSeatEvent {
    Enable,
    Disable,
}

/// Whether this session still owns DRM master, as *observed by the commit
/// path* rather than announced by libseat (ADR-0281).
///
/// A VT switch revokes master before logind delivers the seat `Disable` event,
/// so a commit fails with `EACCES`/`EPERM` while the backend still believes it
/// is active. Nothing the compositor can do will succeed until the seat grants
/// the session again, so retrying at frame cadence is a busy loop that burns
/// exactly the CPU the wake path needs: one VT round-trip in the field produced
/// ~1 900 rejected commits and 3 768 warning lines in a single minute.
///
/// The kernel's refusal is authoritative, so it demotes the backend at once —
/// `is_active()` turns false, presentation suspends, and the loop goes back to
/// sleeping on backend events until the seat re-enables the session, which is
/// the only event that can restore master. Both edges are reported once, not
/// once per frame.
#[derive(Debug, Default)]
pub(crate) struct MasterOwnership {
    lost: Cell<bool>,
}

impl MasterOwnership {
    /// Record a rejected commit. Returns `true` only on the losing edge.
    pub(crate) fn rejected(&self) -> bool {
        !self.lost.replace(true)
    }

    /// Record that the seat granted the session again (the re-open succeeded).
    /// Returns `true` only on the recovering edge.
    pub(crate) fn granted(&self) -> bool {
        self.lost.replace(false)
    }

    /// Whether presentation must stay suspended until the seat answers.
    pub(crate) fn is_lost(&self) -> bool {
        self.lost.get()
    }
}

#[derive(Clone)]
struct SeatInputInterface {
    seat: Rc<RefCell<libseat::Seat>>,
    devices: Rc<RefCell<HashMap<RawFd, libseat::Device>>>,
}

impl LibinputInterface for SeatInputInterface {
    fn open_restricted(&mut self, path: &Path, _flags: i32) -> Result<OwnedFd, i32> {
        let device = self
            .seat
            .borrow_mut()
            .open_device(&path)
            .map_err(|error| error.0)?;
        let raw = device.as_fd().as_raw_fd();
        self.devices.borrow_mut().insert(raw, device);
        // SAFETY: libinput immediately consumes this OwnedFd into its C
        // context. The matching close callback removes the libseat device and
        // hands closure back to libseat without allowing Rust to close it too.
        Ok(unsafe { OwnedFd::from_raw_fd(raw) })
    }

    fn close_restricted(&mut self, fd: OwnedFd) {
        let raw = fd.into_raw_fd();
        if let Some(device) = self.devices.borrow_mut().remove(&raw) {
            if let Err(error) = self.seat.borrow_mut().close_device(device) {
                log::warn!("libseat: failed to close input device fd {raw}: {error:?}");
            }
        } else {
            // Defensive fallback for a descriptor not created by this
            // interface. Ownership arrived through OwnedFd and must be closed.
            unsafe { libc::close(raw) };
        }
    }
}

/// Atomic KMS presentation and libinput event source for all connected outputs
/// on one DRM card. Extended outputs scan disjoint source rectangles of a
/// shared dma-buf framebuffer; mirrored outputs scan the same rectangle as
/// their source, scaled by the plane to their native CRTC mode. Every CRTC is
/// committed in one atomic batch, so a frame is visually coherent across
/// outputs.
pub struct DrmBackend {
    seat: Rc<RefCell<libseat::Seat>>,
    seat_event: Rc<Cell<Option<PendingSeatEvent>>>,
    input_devices: Rc<RefCell<HashMap<RawFd, libseat::Device>>>,
    input: Option<Libinput>,
    hotplug: Option<udev::MonitorSocket>,
    card: Option<Card>,
    /// Linux DRM `dev_t` of the single render card (ADR-0276).
    render_dev_id: u64,
    /// Secondary KMS scanout cards driving foreign outputs (ADR-0276). Empty
    /// on single-GPU systems.
    secondary_cards: Vec<multi_gpu::SecondaryScanoutCard>,
    displays: DisplaySet,
    active: bool,
    /// What the commit path has learned about master ownership (ADR-0281).
    /// Distinct from `active`: libseat announces a VT switch *after* master is
    /// already gone, so a rejected commit is the earliest signal and the only
    /// one that arrives while the seat stays silent.
    master: MasterOwnership,
    failed: bool,
    pending_flips: HashSet<crtc::Handle>,
    /// One primary-plane slot per output. A slot owns the framebuffer it is
    /// scanning until its own page-flip event retires it, so a partially
    /// committed batch can release one CRTC without invalidating another
    /// CRTC's scanout (ADR-0185, ADR-0291: owns both Primary and Overlay/Underlay
    /// buffer lifetimes per CRTC).
    slots: Vec<PlaneSlot>,
    /// Unified hardware presentation bypass policy (ADR-0291). Reapplied after
    /// every hotplug reprobe so a selected topology cannot silently reset it.
    presentation_policy: tessera_primitives::PresentationPolicy,
    /// KMS framebuffer imports for gfx compositor-output swapchain images.
    composite_fb_cache: HashMap<CompositeFbKey, CachedCompositeFb>,
    /// Generation of the live gfx surface/storage. Resize and recreation
    /// advance it before the next exported frame can be imported.
    composite_fb_epoch: u64,
    /// Reused scratch storage for cache reaping; invalidation is rare, but it
    /// should not require a fresh allocation every time.
    composite_fb_reap: Vec<CompositeFbKey>,
    /// Bounded LRU cache of KMS framebuffer imports for directly scanned-out
    /// client dma-bufs.
    client_fb_cache: HashMap<ClientFbKey, CachedClientFb>,
    client_fb_reap: Vec<ClientFbKey>,
    client_fb_clock: u64,
    cursor_buffers: Vec<CursorBuffer>,
    cursor_state: Option<CursorState>,
    /// Whether the last successful atomic commit left any cursor plane
    /// enabled. This intentionally survives a software-fallback decision
    /// until a later commit has actually disabled the kernel plane.
    cursor_plane_active: bool,
    /// True whenever `cursor_state` changed since the last successful atomic
    /// commit that included cursor-plane properties. Suppresses minimal
    /// `PAGE_FLIP_ASYNC` commits (which touch only Primary `FB_ID`) so a
    /// pending cursor move or hide is never dropped.
    cursor_dirty: bool,
    cursor_extent: (u32, u32),
    hardware_cursor_failed: bool,
    /// When a disabled cursor plane may be probed again. Cursor commit
    /// rejections are usually transient (a modeset or hotplug in flight), so
    /// the software fallback is not terminal: each consecutive failure
    /// doubles the backoff, and the first successful cursor-active commit
    /// resets the count.
    hardware_cursor_retry_at: Option<std::time::Instant>,
    hardware_cursor_failures: u32,
    input_events: Vec<InputEvent>,
    seat_keys: crate::seat_keys::SeatKeys<Device>,
    gesture_events: Vec<PointerGestureEvent>,
    pointer: (f32, f32),
    explicit_sync: bool,
    sync_capable: bool,
    /// Whether the DRM driver supports atomic asynchronous page flips (`DRM_CAP_ATOMIC_ASYNC_PAGE_FLIP`).
    atomic_async_page_flip: bool,
    render_ready: bool,
    /// KMS scanout power requested by the session idle policy. Input and
    /// Wayland dispatch remain active while this is false.
    outputs_powered: bool,
    /// Descriptor duplicate of the most recently presented composited
    /// frame, retained so zero-copy stream consumers (IPC protocol 25) can
    /// import exactly what is on screen. Cleared when a direct client
    /// scanout owns the primary plane and on surface recreation.
    presented_composite: Option<PresentedComposite>,
    hotplug_pending: bool,
    /// Reusable pollfd scratch vector for `poll_round()` so event-loop waits
    /// perform zero heap allocations.
    poll_fds: Vec<libc::pollfd>,
    pending_resize: Option<Size>,
    /// Modifier intersection the live gfx surface was created with.
    surface_modifiers: Vec<u64>,
    /// Color pipeline mode the live gfx surface was created with.
    surface_color_mode: DisplayColorMode,
    /// ICC profile path the live gfx surface's content space came from.
    surface_icc: Option<String>,
    /// Live `GAMMA_LUT` blob id (night light). Replaced on each new table;
    /// destroyed when neutral restores the driver default ramp.
    gamma_blob: Option<u64>,
    /// Set when a hotplug changed that intersection; the surface must be
    /// recreated (resize alone cannot change a surface's modifier).
    surface_stale: bool,
    /// Per-connector display-mode requests from the config's `[[output]]`
    /// entries (ADR-0028). Consulted on every output (re)selection: startup,
    /// hotplug, and session resume.
    configured_modes: HashMap<String, ModeSpec>,
    /// Session topology policy for connectors without an explicit role
    /// (ADR-0243).
    configured_topology: tessera_desktop::output::DisplayTopology,
    /// Per-connector output policies from `[[output]]` (ADR-0243): explicit
    /// role and primary flag participate in topology resolution.
    configured_policies: HashMap<String, tessera_desktop::output::OutputPolicy>,
    /// Per-connector color policy (`hdr` / `deep_color`) from the config's
    /// `[[output]]` entries. Same consultation cadence as `configured_modes`.
    configured_color: HashMap<String, ColorPolicy>,
    /// Per-connector ICC profile paths from the config's `[[output]]`
    /// entries. The chosen profile drives the framebuffer's content space
    /// in SDR modes.
    configured_icc: HashMap<String, String>,
    /// Retained libinput handles for touchpads currently on the seat.
    touchpads: HashMap<String, Device>,
    touchpad_config: TouchpadConfig,
    /// Retained libinput handles for plain mice (non-touchpad pointers).
    mice: HashMap<String, Device>,
    mouse_config: MouseConfig,
    /// Absolute input-device bindings from `[[input.mapping]]`. Resolved
    /// against the live DisplaySet on every event, so a topology change
    /// cannot leave a stale rectangle behind.
    input_mappings: Vec<tessera_primitives::input::InputMapping>,
    /// The compositor's Wayland server event-loop fd, registered via
    /// `Backend::set_wakeup_fd`. Polled for readability only — the main loop
    /// dispatches the server itself once the wait wakes.
    wakeup_fd: Option<RawFd>,
}

impl DrmBackend {
    /// Initialize the relative motion accumulator in backend coordinates at startup.
    pub fn seed_pointer_position(&mut self, position: (f32, f32)) {
        self.pointer = position;
    }

    /// Set the unified hardware presentation bypass policy (ADR-0291).
    ///
    /// Enabling bypass tiers allocates nothing by itself: every plane commit
    /// still proves the complete plane set with atomic `TEST_ONLY`.
    pub fn set_presentation_policy(&mut self, policy: tessera_primitives::PresentationPolicy) {
        self.presentation_policy = policy;
        apply_plane_policy(&mut self.displays, policy);
        log::info!("drm: presentation policy={policy:?} (complete-set TEST_ONLY still required)",);
    }

    /// Auxiliary planes (`DRM_PLANE_TYPE_OVERLAY`, ADR-0314) discovered on
    /// every active output, with the format/modifier and zpos facts the
    /// compositor's plane planner needs. Allocation remains governed by the
    /// presentation policy.
    pub fn aux_planes(&self) -> impl Iterator<Item = crate::host::AuxPlaneInfo<'_>> {
        self.displays
            .outputs
            .iter()
            .filter(|output| {
                multi_gpu::ForeignOutputPolicy::allows_overlay_or_underlay(output.foreign)
                    && (output.planes.overlay.allows_allocation()
                        || output.planes.overlay.allows_underlay())
            })
            .flat_map(|output| {
                let underlay_enabled = output.planes.overlay.allows_underlay();
                output.planes.overlay.discovered.iter().map(move |plane| {
                    let underlay = underlay_enabled
                        .then(|| {
                            planes::resolve_underlay_zpos(
                                output.planes.primary.zpos_range,
                                output.planes.primary.default_zpos,
                                output.planes.primary.zpos_mutable,
                                plane.zpos,
                            )
                        })
                        .flatten();
                    crate::host::AuxPlaneInfo {
                        output: &output.name,
                        formats: &plane.formats,
                        zpos: plane.zpos,
                        alpha: plane.alpha,
                        in_fence_fd: plane.in_fence_fd,
                        fb_damage_clips: plane.fb_damage_clips,
                        underlay_zpos: underlay.map(|(z, _)| z),
                        primary_zpos_for_underlay: underlay.and_then(|(_, p)| p),
                        primary_alpha_formats: &output.planes.primary.alpha_formats,
                        yuv_color_encodings: plane
                            .yuv_color
                            .as_ref()
                            .map_or(&[], |yuv| yuv.encodings.as_slice()),
                        yuv_color_ranges: plane
                            .yuv_color
                            .as_ref()
                            .map_or(&[], |yuv| yuv.ranges.as_slice()),
                    }
                })
            })
    }

    /// Per-output `(scanout_dev_id, primary_plane_formats)` across every
    /// active KMS card (render card + secondary scanout cards), feeding
    /// per-surface `linux-dmabuf` v4 feedback `target_device` tranches
    /// (ADR-0276). Each output advertises its own primary plane's real
    /// format/modifier set rather than the cross-output intersection.
    pub fn output_dmabuf_scanout(
        &self,
    ) -> HashMap<String, (u64, Vec<tessera_primitives::dmabuf::DmabufFormat>)> {
        let mut map = HashMap::new();
        for output in &self.displays.outputs {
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
            map.insert(output.name.clone(), (self.render_dev_id, formats));
        }
        for secondary in &self.secondary_cards {
            for output in &secondary.displays.outputs {
                if let Some(entry) = secondary.output_scanout_formats(&output.name) {
                    map.insert(output.name.clone(), entry);
                }
            }
        }
        map
    }

    /// Format/modifier pairs accepted by every active primary plane.
    ///
    /// This is the conservative set suitable for linux-dmabuf feedback
    /// SCANOUT tranche: a client choosing one of these pairs can still be
    /// scanned out when the desktop spans more than one selected output.
    pub fn dmabuf_scanout_formats(&self) -> Vec<tessera_primitives::dmabuf::DmabufFormat> {
        let mut formats = self
            .displays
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
        formats
    }

    /// Path and character-device identity of the libseat-owned KMS node.
    ///
    /// The identity comes from the live descriptor rather than a second path
    /// lookup, so Vulkan selection is bound to the exact device libseat
    /// granted even if `/dev/dri` changes concurrently.
    pub fn kms_device(&self) -> Result<(PathBuf, optics_gfx::DrmNode), DrmError> {
        let card = self.card.as_ref().ok_or(DrmError::Inactive)?;
        let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
        if unsafe { libc::fstat(card.as_fd().as_raw_fd(), stat.as_mut_ptr()) } < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let stat = unsafe { stat.assume_init() };
        if stat.st_mode & libc::S_IFMT != libc::S_IFCHR {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("{} is not a character device", card.path.display()),
            )
            .into());
        }
        Ok((
            card.path.clone(),
            optics_gfx::DrmNode {
                major: libc::major(stat.st_rdev),
                minor: libc::minor(stat.st_rdev),
            },
        ))
    }

    /// Linux `dev_t` for the DRM node that owns the active KMS resources.
    ///
    /// linux-dmabuf feedback accepts either a primary or render node. The
    /// primary node is the strongest identity available from this backend and
    /// is sufficient for Mesa to resolve the matching render node. Returning
    /// `None` keeps the compositor on the legacy v3 protocol rather than
    /// sending an invalid device identity.
    pub fn dmabuf_feedback_device(&self) -> Option<u64> {
        let path = &self.card.as_ref()?.path;
        match self.kms_device() {
            Ok((_, node)) => Some(libc::makedev(node.major, node.minor)),
            Err(error) => {
                log::warn!(
                    "drm: cannot identify live KMS device {} for linux-dmabuf feedback: {error}",
                    path.display()
                );
                None
            }
        }
    }
}

/// Scale one high-resolution wheel axis value (`value120`) by a scroll
/// multiplier, keeping the three representations consistent: the continuous
/// value (10 surface units per detent), whole steps for legacy v5–7 clients,
/// and the original 120ths for high-resolution clients.
///
/// `discrete` reports only whole scaled detents — high-resolution wheels
/// legitimately emit fractions of a detent per frame and legacy clients must
/// not see a full click for each — except a click slowed below one detent,
/// which still steps once so a slowed wheel never feels dead to a legacy
/// client. A scale that rounds the frame to zero 120ths suppresses it.
fn scaled_wheel_value(value120: i32, factor: f32) -> PointerAxis {
    let scaled = value120 as f32 * factor;
    let scaled120 = scaled.round() as i32;
    if scaled120 == 0 {
        return PointerAxis::default();
    }
    let whole_detents = scaled120 / 120;
    let discrete = if whole_detents == 0 && value120.abs() >= 120 {
        // One deliberate click, slowed below one detent: step once.
        Some(scaled120.signum())
    } else {
        (whole_detents != 0).then_some(whole_detents)
    };
    PointerAxis {
        value: Some(scaled / 12.0),
        discrete,
        value120: Some(scaled120),
        ..PointerAxis::default()
    }
}

fn wheel_axis(event: &PointerScrollWheelEvent, axis: Axis, factor: f32) -> PointerAxis {
    if !event.has_axis(axis) {
        return PointerAxis::default();
    }
    let value120 = event.scroll_value_v120(axis).round() as i32;
    if value120 == 0 {
        return PointerAxis::default();
    }
    scaled_wheel_value(value120, factor)
}

fn sequence_axis<T: PointerScrollEvent>(
    event: &T,
    axis: Axis,
    inverted: bool,
    factor: f32,
) -> PointerAxis {
    if !event.has_axis(axis) {
        return PointerAxis::default();
    }
    let value = event.scroll_value(axis) as f32 * factor;
    PointerAxis {
        value: (value != 0.0).then_some(value),
        stop: event.scroll_value(axis) == 0.0,
        relative_direction: (value != 0.0).then_some(if inverted {
            PointerAxisRelativeDirection::Inverted
        } else {
            PointerAxisRelativeDirection::Identical
        }),
        ..PointerAxis::default()
    }
}

impl Backend for DrmBackend {
    fn size(&self) -> Size {
        let (width, height) = self.displays.size;
        Size {
            w: width as i32,
            h: height as i32,
        }
    }

    fn output_infos(&self) -> Vec<tessera_desktop::output::OutputInfo> {
        self.displays
            .outputs
            .iter()
            .map(|output| {
                let (width, height) = output.mode.size();
                tessera_desktop::output::OutputInfo {
                    connector: output.name.clone(),
                    geometry: tessera_desktop::output::OutputGeometry {
                        mode: tessera_desktop::output::OutputMode {
                            width: width as i32,
                            height: height as i32,
                            refresh_mhz: output.mode.vrefresh().saturating_mul(1_000),
                        },
                        scale: output.scale,
                        transform: tessera_primitives::Transform::Normal,
                        logical_origin: tessera_primitives::Point {
                            x: output.x as i32,
                            y: output.y as i32,
                        },
                        logical_size_override: None,
                    },
                    kind: output.kind,
                    available_modes: output.available_modes.clone(),
                    color_caps: output.color_caps,
                    role: output.role.clone(),
                    role_source: output.role_source,
                    vrr: tessera_desktop::output::OutputVrr {
                        capable: output.props.crtc_vrr_enabled.is_some(),
                    },
                    scanout_device: tessera_desktop::output::OutputScanoutDevice {
                        dev_id: output.scanout_dev_id,
                        foreign: output.foreign,
                    },
                }
            })
            .chain({
                let mut cursor_x = self.displays.size.0 as i32;
                let mut foreign_infos = Vec::new();
                for secondary in &self.secondary_cards {
                    for output in &secondary.displays.outputs {
                        let (w, h) = output.mode.size();
                        let width = i32::from(w);
                        let height = i32::from(h);
                        let origin_x = cursor_x;
                        cursor_x = cursor_x.saturating_add(width);
                        foreign_infos.push(tessera_desktop::output::OutputInfo {
                            connector: output.name.clone(),
                            geometry: tessera_desktop::output::OutputGeometry {
                                mode: tessera_desktop::output::OutputMode {
                                    width,
                                    height,
                                    refresh_mhz: output.mode.vrefresh().saturating_mul(1_000),
                                },
                                scale: output.scale,
                                transform: output.transform,
                                logical_origin: tessera_primitives::Point { x: origin_x, y: 0 },
                                logical_size_override: None,
                            },
                            kind: output.kind,
                            available_modes: output.available_modes.clone(),
                            color_caps: output.color_caps,
                            role: output.role.clone(),
                            role_source: output.role_source,
                            vrr: tessera_desktop::output::OutputVrr {
                                capable: output.props.crtc_vrr_enabled.is_some(),
                            },
                            scanout_device: tessera_desktop::output::OutputScanoutDevice {
                                dev_id: output.scanout_dev_id,
                                foreign: true,
                            },
                        });
                    }
                }
                foreign_infos
            })
            .collect()
    }

    fn set_input_config(&mut self, config: tessera_primitives::input::InputConfig) -> InputStatus {
        self.touchpad_config = config.touchpad;
        for device in self.touchpads.values_mut() {
            Self::apply_touchpad_profile(device, config.touchpad);
        }
        self.mouse_config = config.mouse;
        for device in self.mice.values_mut() {
            Self::apply_mouse_profile(device, config.mouse);
        }
        self.input_mappings = config.mappings;
        let mut status = self.current_input_status();
        status.keyboard = config.keyboard;
        status
    }

    fn input_status(&self) -> InputStatus {
        self.current_input_status()
    }

    fn set_configured_topology(
        &mut self,
        topology: tessera_desktop::output::DisplayTopology,
        policies: HashMap<String, tessera_desktop::output::OutputPolicy>,
    ) {
        if self.configured_topology == topology && self.configured_policies == policies {
            return;
        }
        self.configured_topology = topology;
        self.configured_policies = policies;
        // A topology change is a scanout-layout change: re-probe through the
        // hotplug path so the union framebuffer and the plane source rects
        // move only after every in-flight page flip retires.
        self.hotplug_pending = true;
    }

    fn set_configured_modes(&mut self, modes: HashMap<String, ModeSpec>) {
        if self.configured_modes == modes {
            return;
        }
        self.configured_modes = modes;
        // Re-use the hotplug reconciliation path: it waits until every
        // in-flight page flip has retired, probes only advertised modes, and
        // hands a size/modifier change back to the main loop before another
        // frame is acquired. This makes a System Settings mode edit live
        // without racing scanout ownership.
        self.hotplug_pending = true;
    }

    fn set_configured_color_policies(&mut self, policies: HashMap<String, ColorPolicy>) {
        if self.configured_color == policies {
            return;
        }
        self.configured_color = policies;
        // Same reconciliation path as mode changes: re-selection re-runs the
        // color-mode negotiation, and a framebuffer format change flags the
        // gfx surface stale for recreation.
        self.hotplug_pending = true;
    }

    fn color_pipeline(&self) -> tessera_desktop::output::ColorPipeline {
        match self.displays.color_mode {
            DisplayColorMode::Sdr => tessera_desktop::output::ColorPipeline::Sdr,
            DisplayColorMode::SdrDeepColor => tessera_desktop::output::ColorPipeline::SdrDeepColor,
            DisplayColorMode::Hdr => tessera_desktop::output::ColorPipeline::Hdr,
        }
    }

    fn set_configured_icc_profiles(&mut self, profiles: HashMap<String, String>) {
        if self.configured_icc == profiles {
            return;
        }
        self.configured_icc = profiles;
        // A content-space change needs a surface rebuild, same as a
        // color-mode change.
        self.hotplug_pending = true;
    }

    fn set_gamma_gains(&mut self, gains: Option<[f32; 3]>) {
        let mut request = atomic::AtomicModeReq::new();
        let mut touched = false;
        for output in &self.displays.outputs {
            let Some((prop, size)) = output.props.crtc_gamma_lut else {
                continue;
            };
            let value = match gains {
                Some([red, green, blue]) => {
                    // drm_color_lut { red, green, blue, __reserved } per
                    // entry, linear ramp scaled by the channel gains.
                    let entries = size.max(2) as usize;
                    let mut lut = Vec::with_capacity(entries * 8);
                    for index in 0..entries {
                        let base = index as f32 / (entries - 1) as f32;
                        for gain in [red, green, blue] {
                            let scaled = (base * gain.clamp(0.0, 1.0) * 65535.0).round() as u16;
                            lut.extend_from_slice(&scaled.to_ne_bytes());
                        }
                        lut.extend_from_slice(&0u16.to_ne_bytes());
                    }
                    let Some(card) = self.card.as_ref() else {
                        return;
                    };
                    match card.create_property_blob(&lut[..]) {
                        Ok(value @ property::Value::Blob(id)) => {
                            if let Some(previous) = self.gamma_blob.replace(id) {
                                let _ = card.destroy_property_blob(previous);
                            }
                            value
                        }
                        other => {
                            log::warn!("drm: GAMMA_LUT blob allocation failed: {other:?}");
                            continue;
                        }
                    }
                }
                // NULL blob restores the driver's default (linear) ramp.
                None => property::Value::Blob(0),
            };
            request.add_property(output.crtc, prop, value);
            touched = true;
        }
        if !touched {
            return;
        }
        let Some(card) = self.card.as_ref() else {
            return;
        };
        // Property-only commit: no modeset, no page-flip event.
        if let Err(error) = card.atomic_commit(AtomicCommitFlags::empty(), request) {
            log::warn!("drm: GAMMA_LUT commit failed: {error}");
        }
        if gains.is_none()
            && let Some(previous) = self.gamma_blob.take()
        {
            let _ = card.destroy_property_blob(previous);
        }
    }

    fn dispatch(&mut self) -> bool {
        // Presentation ownership is exposed through `presentation_pending`.
        // Ordinary dispatch returns for *any* event so input and client
        // commits remain responsive while a page flip is in flight.
        self.pump(None, false)
    }

    fn dispatch_nonblocking(&mut self) -> bool {
        self.pump(Some(Duration::ZERO), false)
    }

    fn dispatch_timeout(&mut self, timeout: Duration) -> bool {
        self.pump(Some(timeout), false)
    }

    fn set_wakeup_fd(&mut self, fd: RawFd) {
        self.wakeup_fd = Some(fd);
    }

    fn take_input(&mut self) -> Vec<InputEvent> {
        self.seat_keys
            .take_active(self.is_active(), &mut self.input_events)
    }

    fn take_resize(&mut self) -> Option<Size> {
        let resize = self.pending_resize.take();
        if resize.is_some() {
            // Runtime will resize or recreate the gfx surface immediately
            // after consuming this event. Prevent same-slot reuse across that
            // storage boundary while retaining any still-scanned framebuffer.
            self.invalidate_composite_fb_cache();
        }
        resize
    }

    fn take_pointer_gestures(&mut self) -> Vec<PointerGestureEvent> {
        std::mem::take(&mut self.gesture_events)
    }

    fn is_active(&self) -> bool {
        DrmBackend::is_active(self)
    }

    fn outputs_powered(&self) -> bool {
        self.outputs_powered
    }

    fn presentation_target_ready(&self) -> bool {
        self.render_ready
    }

    fn set_outputs_powered(&mut self, powered: bool) -> Result<(), String> {
        self.set_outputs_powered(powered)
            .map_err(|error| error.to_string())
    }

    fn output_presentation_pending(&self, connector: &str) -> bool {
        if let Some(index) = self.slot_index_for_connector(connector) {
            return self.slots[index].pending;
        }
        self.secondary_cards
            .iter()
            .any(|secondary| secondary.output_pending(connector))
    }

    fn presentation_pending(&self) -> bool {
        let mut any_composite = false;
        let mut any_ready = false;
        for slot in &self.slots {
            if matches!(slot.source, Some(PrimaryPlaneSource::Composited)) {
                any_composite = true;
                any_ready |= !slot.pending;
            }
        }
        for secondary in &self.secondary_cards {
            if !secondary.slots.is_empty() {
                any_composite = true;
                any_ready |= !secondary.any_pending();
            }
        }
        any_composite && !any_ready
    }

    fn switch_vt(&mut self, vt: i32) {
        // libseat asks the session manager (logind/seatd) to activate the
        // target VT; our own Disable/Enable cycle follows on the seat fd.
        if let Err(error) = self.seat.borrow_mut().switch_session(vt) {
            log::warn!("drm: VT switch to {vt} failed: {error}");
        }
    }

    fn surface_needs_recreate(&self) -> bool {
        self.surface_stale
    }
}

impl Drop for DrmBackend {
    fn drop(&mut self) {
        if self.active
            && !self.pending_flips.is_empty()
            && let Err(error) = self.wait_for_flip(Duration::from_secs(1))
        {
            log::warn!("drm: page flip did not settle during shutdown: {error}");
        }
        if self.active
            && self.any_modeset_done()
            && let Err(error) = self.disable_outputs()
        {
            log::warn!("drm: failed to disable output during shutdown: {error}");
        }

        // Dropping/suspending libinput invokes close_restricted; the seat must
        // still exist while those libseat device IDs are returned.
        if let Some(input) = self.input.take() {
            input.suspend();
            drop(input);
        }
        debug_assert!(self.input_devices.borrow().is_empty());

        if self.active {
            self.clear_plane_slots(true);
            // Cache owns compositor-output framebuffer/GEM resources; release
            // all of them exactly once while the originating card fd is live.
            if self.card.is_some() {
                self.destroy_composite_fb_cache();
            }
        } else {
            // libseat has revoked this fd. Kernel resources died with it, and
            // cleanup ioctls must not be sent to a future/reused handle.
            self.clear_plane_slots(false);
            self.forget_composite_fb_cache();
        }
        if self.active
            && let Some(card) = self.card.as_ref()
        {
            for cursor in self.cursor_buffers.drain(..) {
                if let Err(error) = card.destroy_framebuffer(cursor.framebuffer) {
                    log::warn!("DRM: failed to destroy cursor framebuffer: {error}");
                }
                if let Err(error) = card.destroy_dumb_buffer(cursor.dumb) {
                    log::warn!("DRM: failed to destroy cursor buffer: {error}");
                }
            }
        } else {
            // Revoked card: the kernel destroyed these records with the fd.
            self.cursor_buffers.clear();
        }
        if let Some(card) = self.card.take() {
            if self.active {
                for output in &self.displays.outputs {
                    let _ = card.destroy_property_blob(output.mode_blob_id);
                    if let Some((_, blob_id)) = output.planes.primary.full_damage_blob.as_ref() {
                        let _ = card.destroy_property_blob(*blob_id);
                    }
                }
            }
            if let Err(error) = self.seat.borrow_mut().close_device(card.device) {
                log::warn!(
                    "libseat: failed to close {}: {error:?}",
                    card.path.display()
                );
            }
        }
    }
}

#[cfg(test)]
mod tests;
