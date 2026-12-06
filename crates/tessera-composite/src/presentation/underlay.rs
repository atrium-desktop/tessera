//! Subsurface video underlay candidate policy and dual-channel engagement
//! tracker (ADR-0277, `[INV-ARCH-172]`).
//!
//! This module is a **pure evaluation**. It decides whether one opaque dma-buf
//! subsurface qualifies to sit on a KMS plane *below* Primary while Primary
//! punches a transparent `(0, 0, 0, 0)` hole at the subsurface's exact z-order
//! and composites controls, subtitles, chrome, and overlapping windows above
//! it. The backend still owns Primary alpha-format selection, `zpos`
//! programming, and the complete-set `TEST_ONLY` proof.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use tessera_desktop::output::ColorPipeline;
use tessera_desktop::window::WindowId;
use tessera_primitives::{ContentType, Rect, ScanoutSource, SurfaceDmabuf};

use super::overlay::OverlayPlacement;
use super::scanout::scanout_color_matches;

/// Sustained in-place cadence window for untagged RGB subsurfaces (ADR-0277).
const HYSTERESIS_WINDOW: Duration = Duration::from_millis(500);
/// Minimum in-place buffer updates inside `HYSTERESIS_WINDOW` (~15 fps).
const HYSTERESIS_MIN_UPDATES: usize = 8;
/// Idle timeout before an untagged RGB underlay disengages and returns Primary
/// to opaque (`XRGB`) scanning.
const HYSTERESIS_IDLE_TIMEOUT: Duration = Duration::from_millis(1_500);

/// Whether a DRM fourcc is a YUV video format (ADR-0275, ADR-0277 fast path).
pub fn is_yuv_fourcc(fourcc: u32) -> bool {
    // Little-endian DRM fourcc codes: NV12, NV21, NV16, P010, P012, P016,
    // YUYV, UYVY, YUV420, YVU420, YUV422, YUV444, XYUV8888.
    matches!(
        fourcc,
        0x3231_564E // NV12
            | 0x3132_564E // NV21
            | 0x3631_564E // NV16
            | 0x3031_3050 // P010
            | 0x3231_3050 // P012
            | 0x3631_3050 // P016
            | 0x5659_5559 // YUYV
            | 0x5956_5955 // UYVY
            | 0x3231_5559 // YU12 / YUV420
            | 0x3231_5659 // YV12 / YVU420
            | 0x3631_5559 // YU16 / YUV422
            | 0x3432_5559 // YU24 / YUV444
            | 0x5655_5958 // XVYU / XYUV8888
    )
}

#[derive(Debug, Clone)]
struct SurfaceActivityEntry {
    last_generation: u64,
    last_rect: Rect,
    last_source: Option<ScanoutSource>,
    last_update_at: Instant,
    recent_updates: VecDeque<Instant>,
    engaged: bool,
}

/// Pure dual-channel engagement tracker for video underlay candidates
/// (ADR-0277):
///
/// - **Fast path (immediate):** `ContentType::Video` or a YUV fourcc engages
///   immediately without waiting for hysteresis.
/// - **Hysteresis path (untagged RGB subsurface):** engages once the
///   subsurface sustains in-place buffer updates (`>= 15 fps` for `>= 500 ms`)
///   with unchanged target geometry and source crop, and disengages after
///   `1500 ms` without an update or on any geometry/crop change.
#[derive(Debug, Default)]
pub struct UnderlayActivityTracker {
    entries: HashMap<usize, SurfaceActivityEntry>,
}

impl UnderlayActivityTracker {
    /// Observe one candidate subsurface at `now` and return whether it is
    /// currently eligible for underlay engagement.
    pub fn observe(
        &mut self,
        surface_id: usize,
        generation: u64,
        rect: Rect,
        source: Option<ScanoutSource>,
        drm_format: u32,
        content_type: ContentType,
        now: Instant,
    ) -> bool {
        if content_type == ContentType::Video || is_yuv_fourcc(drm_format) {
            return true;
        }
        let entry = self
            .entries
            .entry(surface_id)
            .or_insert_with(|| SurfaceActivityEntry {
                last_generation: generation,
                last_rect: rect,
                last_source: source,
                last_update_at: now,
                recent_updates: VecDeque::new(),
                engaged: false,
            });
        // Any geometry or crop instability resets hysteresis so resizing or
        // dragging a subsurface never churns Primary alpha mode.
        if entry.last_rect != rect || entry.last_source != source {
            entry.last_rect = rect;
            entry.last_source = source;
            entry.last_generation = generation;
            entry.last_update_at = now;
            entry.recent_updates.clear();
            entry.engaged = false;
            return false;
        }
        if generation != entry.last_generation {
            entry.last_generation = generation;
            entry.last_update_at = now;
            entry.recent_updates.push_back(now);
            while let Some(&oldest) = entry.recent_updates.front() {
                if now.saturating_duration_since(oldest) > HYSTERESIS_WINDOW {
                    entry.recent_updates.pop_front();
                } else {
                    break;
                }
            }
            if !entry.engaged
                && entry.recent_updates.len() >= HYSTERESIS_MIN_UPDATES
                && let Some(&oldest) = entry.recent_updates.front()
                && now.saturating_duration_since(oldest) >= HYSTERESIS_WINDOW / 2
            {
                entry.engaged = true;
            }
        } else if entry.engaged
            && now.saturating_duration_since(entry.last_update_at) >= HYSTERESIS_IDLE_TIMEOUT
        {
            entry.recent_updates.clear();
            entry.engaged = false;
        }
        entry.engaged
    }

    /// Drop entries for surfaces no longer visible on screen.
    pub fn retain_surfaces(&mut self, live_surface_ids: &[usize]) {
        self.entries.retain(|id, _| live_surface_ids.contains(id));
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

/// Stable rejection vocabulary for video underlay audit telemetry (ADR-0277).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum UnderlayRejectReason {
    SessionLocked,
    CapturePending,
    ScreenshotFreeze,
    SurfaceTransition,
    Overview,
    WindowSwitcher,
    MirrorPresent,
    OutputTransformed,
    NoCandidate,
    CandidateMismatch,
    NotOpaque,
    UnsupportedMapping,
    ColorMismatch,
    BackdropOverlap,
    NotVideoActive,
    OutsideOutput,
    NoUnderlayPlane,
    PrimaryAlphaUnsupported,
    PlaneFormat,
    KmsRejected,
}

impl UnderlayRejectReason {
    pub fn label(self) -> &'static str {
        match self {
            Self::SessionLocked => "session-locked",
            Self::CapturePending => "capture-pending",
            Self::ScreenshotFreeze => "screenshot-freeze",
            Self::SurfaceTransition => "surface-transition",
            Self::Overview => "overview",
            Self::WindowSwitcher => "window-switcher",
            Self::MirrorPresent => "mirror-present",
            Self::OutputTransformed => "output-transformed",
            Self::NoCandidate => "no-candidate",
            Self::CandidateMismatch => "candidate-mismatch",
            Self::NotOpaque => "not-opaque",
            Self::UnsupportedMapping => "unsupported-mapping",
            Self::ColorMismatch => "color-mismatch",
            Self::BackdropOverlap => "backdrop-overlap",
            Self::NotVideoActive => "not-video-active",
            Self::OutsideOutput => "outside-output",
            Self::NoUnderlayPlane => "no-underlay-plane",
            Self::PrimaryAlphaUnsupported => "primary-alpha-unsupported",
            Self::PlaneFormat => "plane-format",
            Self::KmsRejected => "kms-rejected",
        }
    }
}

impl std::fmt::Display for UnderlayRejectReason {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.label())
    }
}

/// Scene-level facts for evaluating a subsurface underlay candidate.
#[derive(Debug, Clone, Copy, Default)]
pub struct UnderlaySceneFacts {
    pub session_locked: bool,
    pub capture_pending: bool,
    pub screenshot_freeze: bool,
    pub transition_pending: bool,
    pub overview_active: bool,
    pub window_switcher_active: bool,
    pub mirror_present: bool,
    pub output_transformed: bool,
    /// True when any backdrop-blur / glass region overlaps the candidate's
    /// composited rectangle (ADR-0277: glass sampling a transparent hole would
    /// blur black instead of video).
    pub backdrop_overlaps_candidate: bool,
    /// Logical output rectangle in compositor space.
    pub output: Rect,
    /// Color pipeline active on this output (ADR-0274).
    pub output_pipeline: ColorPipeline,
}

/// Surface-level facts for one opaque dma-buf subsurface candidate.
#[derive(Debug, Clone, Copy)]
pub struct UnderlayCandidateFacts {
    pub window: WindowId,
    /// Composited logical rectangle of the subsurface.
    pub target: Rect,
    pub opaque: bool,
    pub source: Option<ScanoutSource>,
    /// True when `UnderlayActivityTracker` approved engagement (either fast
    /// path `ContentType::Video` / YUV or sustained in-place updates).
    pub video_active: bool,
}

/// Backend plane capabilities required for an underlay commit.
#[derive(Debug, Clone, Copy, Default)]
pub struct UnderlayPlaneFacts {
    /// Underlay `zpos` strictly below Primary when hardware supports it.
    pub underlay_zpos: Option<u32>,
    /// Optional Primary `zpos` override paired with `underlay_zpos`.
    pub primary_zpos: Option<u32>,
    /// Primary plane accepts the alpha twin fourcc + modifier for this output.
    pub primary_alpha_supported: bool,
    /// Underlay plane accepts the candidate surface's fourcc + modifier.
    pub format_supported: bool,
    pub modifier_supported: bool,
    /// Kernel previously rejected this exact configuration (ADR-0270).
    pub kms_rejected: bool,
}

/// Pure underlay plan for one frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnderlayPlan {
    candidate_surface: Option<usize>,
    window: Option<WindowId>,
    target: Option<Rect>,
    zpos: Option<u32>,
    primary_zpos: Option<u32>,
    rejection: Option<UnderlayRejectReason>,
}

impl UnderlayPlan {
    fn rejected(reason: UnderlayRejectReason) -> Self {
        Self {
            candidate_surface: None,
            window: None,
            target: None,
            zpos: None,
            primary_zpos: None,
            rejection: Some(reason),
        }
    }

    pub fn is_accepted(&self) -> bool {
        self.rejection.is_none() && self.candidate_surface.is_some()
    }

    pub fn candidate_surface_id(&self) -> Option<usize> {
        self.candidate_surface
    }

    pub fn window(&self) -> Option<WindowId> {
        self.window
    }

    pub fn target(&self) -> Option<Rect> {
        self.target
    }

    pub fn zpos(&self) -> Option<u32> {
        self.zpos
    }

    pub fn primary_zpos(&self) -> Option<u32> {
        self.primary_zpos
    }

    pub fn rejection(&self) -> Option<UnderlayRejectReason> {
        self.rejection
    }

    /// Convert an accepted underlay plan into a unified [`OverlayPlacement`].
    pub fn placement(&self, output: String, physical_target: Rect) -> Option<OverlayPlacement> {
        if self.rejection.is_some() {
            return None;
        }
        Some(OverlayPlacement {
            window: self.window?,
            surface_id: self.candidate_surface?,
            output,
            target: physical_target,
            zpos: self.zpos,
            underlay: true,
            primary_zpos: self.primary_zpos,
        })
    }
}

fn rect_within(rect: Rect, output: Rect) -> bool {
    rect.size.w > 0
        && rect.size.h > 0
        && rect.origin.x >= output.origin.x
        && rect.origin.y >= output.origin.y
        && rect.origin.x.saturating_add(rect.size.w)
            <= output.origin.x.saturating_add(output.size.w)
        && rect.origin.y.saturating_add(rect.size.h)
            <= output.origin.y.saturating_add(output.size.h)
}

/// Evaluate whether one opaque dma-buf subsurface qualifies for KMS underlay
/// offload with Primary hole-punching (ADR-0277, `[INV-ARCH-172]`).
pub fn plan_underlay(
    scene: UnderlaySceneFacts,
    candidate_facts: Option<UnderlayCandidateFacts>,
    candidate: Option<&SurfaceDmabuf>,
    plane: UnderlayPlaneFacts,
) -> UnderlayPlan {
    if scene.session_locked {
        return UnderlayPlan::rejected(UnderlayRejectReason::SessionLocked);
    }
    if scene.capture_pending {
        return UnderlayPlan::rejected(UnderlayRejectReason::CapturePending);
    }
    if scene.screenshot_freeze {
        return UnderlayPlan::rejected(UnderlayRejectReason::ScreenshotFreeze);
    }
    if scene.transition_pending {
        return UnderlayPlan::rejected(UnderlayRejectReason::SurfaceTransition);
    }
    if scene.overview_active {
        return UnderlayPlan::rejected(UnderlayRejectReason::Overview);
    }
    if scene.window_switcher_active {
        return UnderlayPlan::rejected(UnderlayRejectReason::WindowSwitcher);
    }
    if scene.mirror_present {
        return UnderlayPlan::rejected(UnderlayRejectReason::MirrorPresent);
    }
    if scene.output_transformed {
        return UnderlayPlan::rejected(UnderlayRejectReason::OutputTransformed);
    }
    let Some(facts) = candidate_facts else {
        return UnderlayPlan::rejected(UnderlayRejectReason::NoCandidate);
    };
    let Some(surface) = candidate else {
        return UnderlayPlan::rejected(UnderlayRejectReason::NoCandidate);
    };
    if surface.window != Some(facts.window) {
        return UnderlayPlan::rejected(UnderlayRejectReason::CandidateMismatch);
    }
    if !facts.opaque {
        return UnderlayPlan::rejected(UnderlayRejectReason::NotOpaque);
    }
    if facts.source.is_none() {
        return UnderlayPlan::rejected(UnderlayRejectReason::UnsupportedMapping);
    }
    if !scanout_color_matches(surface.color.as_ref(), scene.output_pipeline) {
        return UnderlayPlan::rejected(UnderlayRejectReason::ColorMismatch);
    }
    if scene.backdrop_overlaps_candidate {
        return UnderlayPlan::rejected(UnderlayRejectReason::BackdropOverlap);
    }
    if !facts.video_active {
        return UnderlayPlan::rejected(UnderlayRejectReason::NotVideoActive);
    }
    if !rect_within(facts.target, scene.output) {
        return UnderlayPlan::rejected(UnderlayRejectReason::OutsideOutput);
    }
    let Some(underlay_zpos) = plane.underlay_zpos else {
        return UnderlayPlan::rejected(UnderlayRejectReason::NoUnderlayPlane);
    };
    if !plane.primary_alpha_supported {
        return UnderlayPlan::rejected(UnderlayRejectReason::PrimaryAlphaUnsupported);
    }
    if !plane.format_supported || !plane.modifier_supported {
        return UnderlayPlan::rejected(UnderlayRejectReason::PlaneFormat);
    }
    if plane.kms_rejected {
        return UnderlayPlan::rejected(UnderlayRejectReason::KmsRejected);
    }
    UnderlayPlan {
        candidate_surface: Some(surface.id),
        window: Some(facts.window),
        target: Some(facts.target),
        zpos: Some(underlay_zpos),
        primary_zpos: plane.primary_zpos,
        rejection: None,
    }
}

/// Interval between aggregated underlay rejection reports.
const UNDERLAY_TELEMETRY_INTERVAL: Duration = Duration::from_secs(10);

/// Aggregated audit telemetry for underlay planning (ADR-0277). Mirrors
/// [`OverlayTelemetry`](super::OverlayTelemetry) so the rejection vocabulary is
/// observable without per-frame log spam.
#[derive(Debug, Default)]
pub struct UnderlayTelemetry {
    interval_counts: std::collections::BTreeMap<UnderlayRejectReason, u64>,
    last_report: Option<Instant>,
    last_accepted_surface: Option<usize>,
}

impl UnderlayTelemetry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record(&mut self, host: &str, plan: &UnderlayPlan) {
        let Some(rejection) = plan.rejection() else {
            if plan.candidate_surface_id() != self.last_accepted_surface {
                self.last_accepted_surface = plan.candidate_surface_id();
                log::debug!(
                    "{host}: underlay candidate accepted by policy: surface {:?} at {:?} (zpos {:?}, primary zpos {:?})",
                    plan.candidate_surface_id(),
                    plan.target(),
                    plan.zpos(),
                    plan.primary_zpos()
                );
            }
            self.interval_counts.clear();
            return;
        };
        *self.interval_counts.entry(rejection).or_default() += 1;
        let now = Instant::now();
        if self
            .last_report
            .is_some_and(|last| now.saturating_duration_since(last) < UNDERLAY_TELEMETRY_INTERVAL)
        {
            return;
        }
        let mut summary = String::new();
        for (index, (reason, count)) in self.interval_counts.iter().enumerate() {
            use std::fmt::Write as _;
            if index != 0 {
                summary.push_str(", ");
            }
            let _ = write!(summary, "{}={count}", reason.label());
        }
        log::debug!(
            "{host}: video underlay unavailable ({rejection}); recent rejection counts: {summary}"
        );
        self.interval_counts.clear();
        self.last_report = Some(now);
        self.last_accepted_surface = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessera_primitives::{
        PresentationHint, SurfaceGeometry,
        color::{
            ContentColor, ContentPrimaries, ContentTransfer, NamedPrimaries, NamedTransfer,
            ParametricColor,
        },
    };

    fn test_surface(id: usize, window: WindowId) -> SurfaceDmabuf {
        SurfaceDmabuf {
            id,
            window: Some(window),
            width: 1280,
            height: 720,
            generation: 1,
            damage: Vec::new(),
            damage_full: false,
            buffer_id: 1,
            fd: -1,
            drm_format: 0x3432_5258,
            modifier: 0,
            offset: 0,
            stride: 1280 * 4,
            extra_planes: [None; 3],
            acquire_fence: -1,
            geometry: SurfaceGeometry::default(),
            opaque_region: None,
            color: None,
            presentation_hint: PresentationHint::default(),
        }
    }

    #[test]
    fn test_inv_arch_172_underlay_activity_fast_path_and_hysteresis() {
        let mut tracker = UnderlayActivityTracker::default();
        let rect = Rect::new(100, 100, 1280, 720);
        let source = Some(ScanoutSource::full(1280, 720));
        let t0 = Instant::now();

        // Fast path: ContentType::Video engages immediately on frame 1.
        assert!(tracker.observe(1, 1, rect, source, 0x3432_5258, ContentType::Video, t0));
        // Fast path: YUV fourcc (NV12) engages immediately even without content type.
        assert!(tracker.observe(2, 1, rect, source, 0x3231_564E, ContentType::None, t0));

        // Hysteresis path: untagged RGB subsurface does not engage immediately.
        assert!(!tracker.observe(3, 1, rect, source, 0x3432_5258, ContentType::None, t0));
        // Sustain ~20 fps (every 50 ms) over 450 ms => engages once window thresholds meet.
        let mut engaged = false;
        for step in 1..=10 {
            let now = t0 + Duration::from_millis(step * 50);
            engaged = tracker.observe(
                3,
                1 + step,
                rect,
                source,
                0x3432_5258,
                ContentType::None,
                now,
            );
        }
        assert!(
            engaged,
            "sustained in-place 20 fps RGB subsurface must engage"
        );

        // Geometry change immediately resets engagement so resizing does not churn Primary alpha.
        let moved = Rect::new(120, 100, 1280, 720);
        assert!(!tracker.observe(
            3,
            12,
            moved,
            source,
            0x3432_5258,
            ContentType::None,
            t0 + Duration::from_millis(550)
        ));

        // Re-engage, then verify idle timeout disengages cleanly.
        for step in 1..=10 {
            let now = t0 + Duration::from_millis(600 + step * 50);
            engaged = tracker.observe(
                3,
                20 + step,
                moved,
                source,
                0x3432_5258,
                ContentType::None,
                now,
            );
        }
        assert!(engaged);
        // After 1.5s without a new generation, disengages cleanly.
        assert!(!tracker.observe(
            3,
            30,
            moved,
            source,
            0x3432_5258,
            ContentType::None,
            t0 + Duration::from_millis(2_700)
        ));
    }

    #[test]
    fn test_inv_arch_172_underlay_planner_enforces_backdrop_color_and_plane_contracts() {
        let win = WindowId(42);
        let mut surface = test_surface(77, win);
        let output = Rect::new(0, 0, 1920, 1080);
        let target = Rect::new(100, 100, 1280, 720);
        let base_scene = UnderlaySceneFacts {
            output,
            output_pipeline: ColorPipeline::Sdr,
            ..Default::default()
        };
        let base_facts = UnderlayCandidateFacts {
            window: win,
            target,
            opaque: true,
            source: Some(ScanoutSource::full(1280, 720)),
            video_active: true,
        };
        let base_plane = UnderlayPlaneFacts {
            underlay_zpos: Some(0),
            primary_zpos: Some(1),
            primary_alpha_supported: true,
            format_supported: true,
            modifier_supported: true,
            kms_rejected: false,
        };

        // Valid candidate is accepted with underlay zpos + Primary zpos override.
        let plan = plan_underlay(base_scene, Some(base_facts), Some(&surface), base_plane);
        assert!(plan.is_accepted());
        let placement = plan.placement("DP-1".into(), target).unwrap();
        assert!(placement.underlay);
        assert_eq!(placement.zpos, Some(0));
        assert_eq!(placement.primary_zpos, Some(1));
        assert_eq!(placement.surface_id, 77);

        // Glass / backdrop blur overlapping the candidate MUST veto underlay.
        let blurred = plan_underlay(
            UnderlaySceneFacts {
                backdrop_overlaps_candidate: true,
                ..base_scene
            },
            Some(base_facts),
            Some(&surface),
            base_plane,
        );
        assert_eq!(
            blurred.rejection(),
            Some(UnderlayRejectReason::BackdropOverlap)
        );

        // Color mismatch (PQ surface on SDR output) MUST veto underlay.
        surface.color = Some(ContentColor::Parametric(ParametricColor {
            primaries: ContentPrimaries::Named(NamedPrimaries::Bt2020),
            transfer: ContentTransfer::Named(NamedTransfer::Pq),
            luminances: None,
            max_cll: None,
            max_fall: None,
        }));
        let mismatched = plan_underlay(base_scene, Some(base_facts), Some(&surface), base_plane);
        assert_eq!(
            mismatched.rejection(),
            Some(UnderlayRejectReason::ColorMismatch)
        );

        // Matching PQ surface on HDR output is accepted.
        let hdr_ok = plan_underlay(
            UnderlaySceneFacts {
                output_pipeline: ColorPipeline::Hdr,
                ..base_scene
            },
            Some(base_facts),
            Some(&surface),
            base_plane,
        );
        assert!(hdr_ok.is_accepted());
        surface.color = None;

        // Primary without alpha format support MUST veto underlay.
        let no_alpha = plan_underlay(
            base_scene,
            Some(base_facts),
            Some(&surface),
            UnderlayPlaneFacts {
                primary_alpha_supported: false,
                ..base_plane
            },
        );
        assert_eq!(
            no_alpha.rejection(),
            Some(UnderlayRejectReason::PrimaryAlphaUnsupported)
        );

        // Missing underlay zpos MUST veto underlay.
        let no_zpos = plan_underlay(
            base_scene,
            Some(base_facts),
            Some(&surface),
            UnderlayPlaneFacts {
                underlay_zpos: None,
                ..base_plane
            },
        );
        assert_eq!(
            no_zpos.rejection(),
            Some(UnderlayRejectReason::NoUnderlayPlane)
        );
    }
}
