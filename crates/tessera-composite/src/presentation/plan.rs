//! Unified per-output KMS plane assignment model (ADR-0291, `[INV-ARCH-174]`).
//!
//! Direct primary scanout, topmost overlay offload (above Primary), subsurface
//! video underlay (below Primary with hole-punching), and full GPU composition
//! are four outcomes of one per-output plane assignment problem. This module
//! provides:
//! - [`OutputSceneBlockers`]: the single shared snapshot of scene-level
//!   conditions that disqualify every hardware plane bypass.
//! - [`OutputPlaneAssignment`]: the resolved per-output tier in priority order
//!   (`DirectScanout` -> `Overlay` -> `Underlay` -> `Composite`).
//! - [`CommittedOutputPlane`]: single authoritative per-output KMS plane
//!   ownership state (`Unassigned` | `Direct` | `Composited { aux }`).
//! - [`PerOutputPlaneState`]: unified per-output state machine owning both
//!   direct primary scanout and auxiliary overlay/underlay placements, making
//!   split-brain global vs. per-output tracking structurally impossible.
//! - [`PlaneProofKey`] / [`PlaneProofCache`]: single bounded per-output LRU
//!   rejection cache with monotonic epoch invalidation across all bypass tiers.

use std::collections::BTreeMap;

use tessera_primitives::{PresentationPolicy, Rect};

use super::overlay::{AuxPlaneChange, AuxPlanePlacement, OverlayPlan, OverlayProofKey};
use super::scanout::{DirectScanoutProofKey, PrimaryPlanePlan};
use super::underlay::UnderlayPlan;

/// Global policy is evaluated once. All paths report the same first blocker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SceneBlocker {
    /// Transient per-candidate wait. Never cache as a KMS configuration failure.
    AcquirePending,
    SessionLocked,
    CapturePending,
    ApertureFreeze,
    SurfaceTransition,
    Vista,
    Reel,
    MirrorPresent,
    WorkspaceGlow,
    Ink,
}

impl SceneBlocker {
    pub const fn label(self) -> &'static str {
        match self {
            Self::AcquirePending => "acquire-pending",
            Self::SessionLocked => "session-locked",
            Self::CapturePending => "capture-pending",
            Self::ApertureFreeze => "aperture-freeze",
            Self::SurfaceTransition => "surface-transition",
            Self::Vista => "vista",
            Self::Reel => "window-switcher",
            Self::MirrorPresent => "mirror-present",
            Self::WorkspaceGlow => "workspace-glow",
            Self::Ink => "ink",
        }
    }
}

/// Shared scene-level blockers observed once per frame and consumed by every
/// plane tier (`DirectScanout`, `Overlay`, `Underlay`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OutputSceneBlockers {
    pub session_locked: bool,
    pub capture_pending: bool,
    pub aperture_freeze: bool,
    pub transition_pending: bool,
    pub vista_active: bool,
    pub reel_active: bool,
    pub mirror_present: bool,
    pub workspace_glow_active: bool,
    pub ink_active: bool,
}

impl OutputSceneBlockers {
    pub const fn first(self) -> Option<SceneBlocker> {
        if self.session_locked {
            Some(SceneBlocker::SessionLocked)
        } else if self.mirror_present {
            Some(SceneBlocker::MirrorPresent)
        } else if self.capture_pending {
            Some(SceneBlocker::CapturePending)
        } else if self.aperture_freeze {
            Some(SceneBlocker::ApertureFreeze)
        } else if self.transition_pending {
            Some(SceneBlocker::SurfaceTransition)
        } else if self.vista_active {
            Some(SceneBlocker::Vista)
        } else if self.reel_active {
            Some(SceneBlocker::Reel)
        } else if self.workspace_glow_active {
            Some(SceneBlocker::WorkspaceGlow)
        } else if self.ink_active {
            Some(SceneBlocker::Ink)
        } else {
            None
        }
    }

    pub const fn any_blocking(self) -> bool {
        self.first().is_some()
    }
}

/// Resolved presentation tier for one physical output, ordered from lowest to
/// highest GPU cost (ADR-0291, ADR-0314).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutputPlaneAssignment {
    /// Primary plane scans out a single full-output opaque client buffer
    /// directly (zero GPU composition).
    DirectScanout { surface_id: usize },
    /// Auxiliary plane placed above an opaque Primary plane (Overlay) scanning
    /// out a topmost opaque single-surface client buffer (zero GPU on
    /// steady-state buffer swaps).
    AbovePrimary(AuxPlanePlacement),
    /// Auxiliary plane placed below an alpha hole-punched Primary plane
    /// (Underlay) scanning out an opaque video/active client buffer (zero GPU
    /// on steady-state buffer swaps).
    BelowPrimary(AuxPlanePlacement),
    /// Fail-closed GPU composition onto Primary.
    Composite,
}

impl OutputPlaneAssignment {
    /// Resolve the winning tier for one output from the policy and tier plans
    /// in strict priority order: `DirectScanout` -> `AbovePrimary` (Overlay)
    /// -> `BelowPrimary` (Underlay) -> `Composite`.
    pub fn resolve(
        policy: PresentationPolicy,
        output: &str,
        primary: &PrimaryPlanePlan,
        overlay: Option<(&OverlayPlan, Rect)>,
        underlay: Option<(&UnderlayPlan, Rect)>,
        has_output_target: bool,
    ) -> Self {
        if !policy.allows_direct_scanout() {
            return Self::Composite;
        }
        if let Some(candidate) = primary.direct_candidate() {
            return Self::DirectScanout {
                surface_id: candidate.id,
            };
        }
        if policy.allows_overlay()
            && let Some((plan, target)) = overlay
            && let Some(placement) = AuxPlanePlacement::from_plan(plan, output.to_owned(), target)
        {
            return Self::AbovePrimary(placement);
        }
        if policy.allows_underlay()
            && has_output_target
            && let Some((plan, target)) = underlay
            && let Some(placement) = plan.placement(output.to_owned(), target)
        {
            return Self::BelowPrimary(placement);
        }
        Self::Composite
    }

    #[inline]
    pub fn is_direct_scanout(&self) -> bool {
        matches!(self, Self::DirectScanout { .. })
    }

    /// Numeric bypass tier priority: higher wins when multiple outputs contend
    /// for shared card bandwidth, display FIFO, or auxiliary planes.
    #[inline]
    pub const fn tier_rank(&self) -> u8 {
        match self {
            Self::DirectScanout { .. } => 3,
            Self::AbovePrimary(_) => 2,
            Self::BelowPrimary(_) => 1,
            Self::Composite => 0,
        }
    }

    /// Return the active auxiliary-plane placement (`AbovePrimary` or
    /// `BelowPrimary`), if any.
    #[inline]
    pub fn bypass_placement(&self) -> Option<&AuxPlanePlacement> {
        match self {
            Self::AbovePrimary(placement) | Self::BelowPrimary(placement) => Some(placement),
            Self::DirectScanout { .. } | Self::Composite => None,
        }
    }

    /// Consume the assignment and return the auxiliary-plane placement, if any.
    #[inline]
    pub fn into_bypass_placement(self) -> Option<AuxPlanePlacement> {
        match self {
            Self::AbovePrimary(placement) | Self::BelowPrimary(placement) => Some(placement),
            Self::DirectScanout { .. } | Self::Composite => None,
        }
    }
}

/// Authoritative KMS plane ownership committed on one physical output.
///
/// Direct primary scanout and composited primary (with optional auxiliary
/// overlay/underlay) are mutually exclusive states of one output connector,
/// eliminating parallel global `PrimaryPlaneState` / `direct_outputs` /
/// `plane_state` tracking.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum CommittedOutputPlane {
    #[default]
    Unassigned,
    Direct {
        surface_id: usize,
        generation: u64,
    },
    Composited {
        aux: Option<AuxPlanePlacement>,
    },
}

impl CommittedOutputPlane {
    #[inline]
    pub const fn is_direct(&self) -> bool {
        matches!(self, Self::Direct { .. })
    }

    #[inline]
    pub fn aux(&self) -> Option<&AuxPlanePlacement> {
        match self {
            Self::Composited { aux } => aux.as_ref(),
            Self::Unassigned | Self::Direct { .. } => None,
        }
    }
}

/// Pure transition verdict emitted when reconciling one output's committed
/// plane state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputPlaneTransition {
    None,
    EnteredDirect,
    UpdatedDirect,
    LeftDirect,
    Aux(AuxPlaneChange),
}

impl OutputPlaneTransition {
    #[inline]
    pub const fn requires_primary_repaint(self) -> bool {
        match self {
            Self::LeftDirect => true,
            Self::Aux(change) => matches!(
                change,
                AuxPlaneChange::Activated | AuxPlaneChange::Replaced | AuxPlaneChange::Deactivated
            ),
            Self::None | Self::EnteredDirect | Self::UpdatedDirect => false,
        }
    }

    /// Whether this transition released hardware bypass resources (direct
    /// scanout or an auxiliary plane), which may unblock peer outputs sharing
    /// card bandwidth or display FIFOs.
    #[inline]
    pub const fn released_bypass(self) -> bool {
        matches!(
            self,
            Self::LeftDirect | Self::Aux(AuxPlaneChange::Deactivated)
        )
    }
}

/// Single authoritative per-output KMS plane state machine (`[INV-ARCH-174]`).
///
/// Tracks one [`CommittedOutputPlane`] per physical output connector, uniting
/// direct primary scanout ownership, direct surface revisions, and auxiliary
/// overlay/underlay placements inside one map.
#[derive(Debug, Default, Clone)]
pub struct PerOutputPlaneState {
    outputs: BTreeMap<String, CommittedOutputPlane>,
}

impl PerOutputPlaneState {
    #[inline]
    pub fn state_for(&self, output: &str) -> &CommittedOutputPlane {
        self.outputs
            .get(output)
            .unwrap_or(&CommittedOutputPlane::Unassigned)
    }

    #[inline]
    pub fn is_direct(&self, output: &str) -> bool {
        self.state_for(output).is_direct()
    }

    #[inline]
    pub fn any_direct(&self) -> bool {
        self.outputs.values().any(CommittedOutputPlane::is_direct)
    }

    /// Whether `output` is already directly scanning out this exact
    /// `(surface_id, generation)`.
    #[inline]
    pub fn direct_matches(&self, output: &str, surface_id: usize, generation: u64) -> bool {
        matches!(
            self.outputs.get(output),
            Some(CommittedOutputPlane::Direct {
                surface_id: current_id,
                generation: current_gen,
            }) if *current_id == surface_id && *current_gen == generation
        )
    }

    /// Return all outputs currently owned by direct primary scanout.
    pub fn direct_outputs(&self) -> Vec<&str> {
        self.outputs
            .iter()
            .filter_map(|(name, state)| state.is_direct().then_some(name.as_str()))
            .collect()
    }

    pub fn direct_count(&self) -> usize {
        self.outputs
            .values()
            .filter(|state| state.is_direct())
            .count()
    }

    /// Commit direct primary scanout ownership on `output`.
    pub fn commit_direct(
        &mut self,
        output: &str,
        surface_id: usize,
        generation: u64,
    ) -> OutputPlaneTransition {
        let prev = self.outputs.insert(
            output.to_owned(),
            CommittedOutputPlane::Direct {
                surface_id,
                generation,
            },
        );
        match prev {
            Some(CommittedOutputPlane::Direct { .. }) => OutputPlaneTransition::UpdatedDirect,
            _ => OutputPlaneTransition::EnteredDirect,
        }
    }

    /// Publish the complete successful Primary commit. A rendered Primary
    /// can carry an auxiliary plane in the same atomic transaction.
    pub fn commit_composited(
        &mut self,
        output: &str,
        aux: Option<AuxPlanePlacement>,
    ) -> OutputPlaneTransition {
        debug_assert!(aux.as_ref().is_none_or(|layer| layer.output == output));
        let previous = self.state_for(output);
        let change = AuxPlaneChange::between(previous.aux(), aux.as_ref());
        let transition = if previous.is_direct() {
            OutputPlaneTransition::LeftDirect
        } else if change == AuxPlaneChange::None {
            OutputPlaneTransition::None
        } else {
            OutputPlaneTransition::Aux(change)
        };
        self.outputs
            .insert(output.to_owned(), CommittedOutputPlane::Composited { aux });
        transition
    }

    /// Forget `output`'s committed plane ownership (e.g., returning a direct
    /// output to composited fallback before the next frame lands).
    pub fn reclaim_output(&mut self, output: &str) -> OutputPlaneTransition {
        match self.outputs.remove(output) {
            Some(CommittedOutputPlane::Direct { .. }) => OutputPlaneTransition::LeftDirect,
            Some(CommittedOutputPlane::Composited { aux: Some(_) }) => {
                OutputPlaneTransition::Aux(AuxPlaneChange::Deactivated)
            }
            _ => OutputPlaneTransition::None,
        }
    }

    /// Reconcile the auxiliary bypass placement on `output` (preserving any
    /// `Direct` ownership unless caller explicitly reclaims it first).
    pub fn reconcile_aux_output(
        &mut self,
        output: &str,
        wanted: Option<AuxPlanePlacement>,
    ) -> AuxPlaneChange {
        if matches!(
            self.outputs.get(output),
            Some(CommittedOutputPlane::Direct { .. })
        ) {
            return AuxPlaneChange::None;
        }
        let change = AuxPlaneChange::between(self.active_for(output), wanted.as_ref());
        self.outputs.insert(
            output.to_owned(),
            CommittedOutputPlane::Composited { aux: wanted },
        );
        change
    }

    /// Reconcile a full per-output map of wanted auxiliary bypass placements
    /// (ADR-0291). Direct outputs are left untouched; non-direct outputs
    /// absent from `wanted` deactivate their auxiliary plane.
    pub fn reconcile_outputs(
        &mut self,
        wanted: BTreeMap<String, AuxPlanePlacement>,
    ) -> BTreeMap<String, AuxPlaneChange> {
        let mut changes = BTreeMap::new();
        let existing_keys: Vec<String> = self
            .outputs
            .iter()
            .filter_map(|(k, v)| v.aux().is_some().then_some(k.clone()))
            .collect();
        for key in existing_keys {
            if !wanted.contains_key(&key) {
                let change = self.reconcile_aux_output(&key, None);
                if change != AuxPlaneChange::None {
                    changes.insert(key, change);
                }
            }
        }
        for (output, placement) in wanted {
            let change = self.reconcile_aux_output(&output, Some(placement));
            if change != AuxPlaneChange::None {
                changes.insert(output, change);
            }
        }
        changes
    }

    /// Reconcile a single output's wanted auxiliary placement across the map.
    pub fn reconcile_output(
        &mut self,
        output: &str,
        wanted: Option<AuxPlanePlacement>,
    ) -> AuxPlaneChange {
        self.reconcile_aux_output(output, wanted)
    }

    /// Return all currently active auxiliary offloaded surface IDs across
    /// every output.
    pub fn active_surface_ids(&self) -> Vec<usize> {
        self.outputs
            .values()
            .filter_map(|state| state.aux().map(|p| p.surface_id))
            .collect()
    }

    pub fn active_for(&self, output: &str) -> Option<&AuxPlanePlacement> {
        self.outputs.get(output).and_then(CommittedOutputPlane::aux)
    }

    /// Return the first active auxiliary bypass placement (single-output fast
    /// paths).
    pub fn primary_active(&self) -> Option<&AuxPlanePlacement> {
        self.outputs.values().find_map(CommittedOutputPlane::aux)
    }

    pub fn deactivate_output(&mut self, output: &str) -> bool {
        matches!(
            self.reconcile_aux_output(output, None),
            AuxPlaneChange::Deactivated
        )
    }

    pub fn deactivate_aux_all(&mut self) {
        for state in self.outputs.values_mut() {
            if let CommittedOutputPlane::Composited { aux } = state {
                *aux = None;
            }
        }
    }

    /// Forget all committed plane ownership across a backend epoch boundary
    /// (VT switch, DPMS off/on, or lost page-flip recovery).
    pub fn invalidate_all(&mut self) {
        self.outputs.clear();
    }

    pub fn retain_outputs(&mut self, live: &[&str]) {
        self.outputs.retain(|k, _| live.contains(&k.as_str()));
    }

    pub fn aux_count(&self) -> usize {
        self.outputs
            .values()
            .filter(|state| state.aux().is_some())
            .count()
    }

    pub fn has_any_aux(&self) -> bool {
        self.outputs.values().any(|state| state.aux().is_some())
    }

    pub fn iter_aux(&self) -> impl Iterator<Item = (&str, &AuxPlanePlacement)> {
        self.outputs
            .iter()
            .filter_map(|(k, v)| v.aux().map(|aux| (k.as_str(), aux)))
    }
}

/// Unified proof key covering every hardware bypass tier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaneProofKey {
    Direct(DirectScanoutProofKey),
    Aux(OverlayProofKey),
}

impl PlaneProofKey {
    #[inline]
    pub fn output(&self) -> &str {
        match self {
            Self::Direct(key) => &key.output,
            Self::Aux(key) => &key.output,
        }
    }
}

const MAX_REJECTED_PROOFS_PER_OUTPUT: usize = 8;

/// Single bounded per-output LRU rejection cache across DirectScanout, Overlay,
/// and Underlay tiers, invalidated atomically via a monotonic `epoch`.
#[derive(Debug, Default)]
pub struct PlaneProofCache {
    epoch: u64,
    rejected: BTreeMap<String, (u64, Vec<PlaneProofKey>)>,
}

impl PlaneProofCache {
    #[inline]
    pub const fn epoch(&self) -> u64 {
        self.epoch
    }

    /// Advance the cache epoch, lazily invalidating all prior rejections
    /// (e.g., on output reconfiguration, backend epoch reset, or when a peer
    /// output releases bypass bandwidth).
    pub fn bump_epoch(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.rejected.clear();
    }

    pub fn record(&mut self, key: PlaneProofKey) {
        let output = key.output().to_owned();
        let entry = self
            .rejected
            .entry(output)
            .or_insert_with(|| (self.epoch, Vec::new()));
        if entry.0 != self.epoch {
            entry.0 = self.epoch;
            entry.1.clear();
        }
        if let Some(pos) = entry.1.iter().position(|existing| existing == &key) {
            entry.1.remove(pos);
        } else if entry.1.len() >= MAX_REJECTED_PROOFS_PER_OUTPUT {
            entry.1.remove(0);
        }
        entry.1.push(key);
    }

    pub fn is_rejected(&self, key: &PlaneProofKey) -> bool {
        self.rejected
            .get(key.output())
            .is_some_and(|(epoch, keys)| *epoch == self.epoch && keys.contains(key))
    }

    pub fn clear_output(&mut self, output: &str) {
        self.rejected.remove(output);
    }
}

/// Deterministic card-level bypass priority used to order candidate
/// submissions when multiple outputs contend for shared display bandwidth,
/// FIFO slots, or auxiliary planes (eliminating accidental alphabetical
/// connector ordering such as `"DP-1"` beating `"eDP-1"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BypassPriority {
    pub tier_rank: u8,
    pub is_primary: bool,
    pub pixel_area: u64,
}

impl BypassPriority {
    pub const fn new(tier_rank: u8, is_primary: bool, width: i32, height: i32) -> Self {
        let w = if width > 0 { width as u64 } else { 0 };
        let h = if height > 0 { height as u64 } else { 0 };
        Self {
            tier_rank,
            is_primary,
            pixel_area: w.saturating_mul(h),
        }
    }

    /// Compare two outputs' priorities in **descending** order (highest
    /// priority sorts first: `tier_rank` -> `is_primary` -> `pixel_area` ->
    /// connector name ascending as the deterministic tie-breaker).
    pub fn cmp_descending(
        self,
        self_output: &str,
        other: Self,
        other_output: &str,
    ) -> std::cmp::Ordering {
        other
            .tier_rank
            .cmp(&self.tier_rank)
            .then_with(|| other.is_primary.cmp(&self.is_primary))
            .then_with(|| other.pixel_area.cmp(&self.pixel_area))
            .then_with(|| self_output.cmp(other_output))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presentation::{
        AuxPlaneFacts, OverlaySceneFacts, OverlaySurfaceFacts, ScanoutSceneFacts,
        UnderlayCandidateFacts, UnderlayPlaneFacts, UnderlaySceneFacts, plan_overlay, plan_scanout,
        plan_underlay,
    };
    use tessera_desktop::output::ColorPipeline;
    use tessera_desktop::window::WindowId;
    use tessera_primitives::{ScanoutSource, SurfaceDmabuf, SurfaceGeometry};

    fn dmabuf(id: usize, window: WindowId, w: i32, h: i32) -> SurfaceDmabuf {
        SurfaceDmabuf {
            id,
            window: Some(window),
            width: w,
            height: h,
            generation: 1,
            damage: Vec::new(),
            damage_full: false,
            buffer_id: 1,
            fd: -1,
            drm_format: tessera_primitives::dmabuf::DRM_FORMAT_XRGB8888,
            modifier: 0,
            offset: 0,
            stride: (w * 4) as u32,
            extra_planes: [None; 3],
            acquire_fence: -1,
            geometry: SurfaceGeometry::default(),
            opaque_region: None,
            color: None,
            yuv_color: None,
            presentation_hint: tessera_primitives::PresentationHint::Vsync,
        }
    }

    #[test]
    fn test_inv_arch_174_priority_order_and_composite_only_policy() {
        let output_rect = Rect::new(0, 0, 1920, 1080);
        let target = Rect::new(100, 100, 800, 600);
        let surface = dmabuf(10, WindowId(1), 800, 600);

        // Composite primary plan (windowed, not fullscreen).
        let primary = plan_scanout(
            ScanoutSceneFacts {
                dmabuf_surface_count: 1,
                toplevel_dmabuf_count: 1,
                candidate_matches_scene: true,
                ..Default::default()
            },
            (1920, 1080),
            (1920, 1080),
            Some(surface.clone()),
            true,
        );
        assert!(primary.direct_candidate().is_none());

        let overlay_plan = plan_overlay(
            OverlaySceneFacts {
                candidate_is_topmost: true,
                dma_buf_surfaces_for_window: 1,
                output: output_rect,
                ..Default::default()
            },
            Some(OverlaySurfaceFacts {
                window: WindowId(1),
                target,
                opaque: true,
                source: Some(ScanoutSource::full(800, 600)),
                scene_feedback: false,
            }),
            Some(&surface),
            AuxPlaneFacts {
                available: true,
                format_supported: true,
                modifier_supported: true,
                zpos: Some(2),
                kms_rejected: false,
            },
        );
        let underlay_plan = plan_underlay(
            UnderlaySceneFacts {
                output: output_rect,
                output_pipeline: ColorPipeline::Sdr,
                ..Default::default()
            },
            Some(UnderlayCandidateFacts {
                window: WindowId(1),
                target,
                opaque: true,
                source: Some(ScanoutSource::full(800, 600)),
                video_active: true,
            }),
            Some(&surface),
            UnderlayPlaneFacts {
                underlay_zpos: Some(0),
                primary_zpos: Some(1),
                primary_alpha_supported: true,
                format_supported: true,
                modifier_supported: true,
                kms_rejected: false,
            },
        );

        // Auto policy prefers Overlay over Underlay when both are accepted.
        let resolved = OutputPlaneAssignment::resolve(
            PresentationPolicy::Auto,
            "DP-1",
            &primary,
            Some((&overlay_plan, target)),
            Some((&underlay_plan, target)),
            true,
        );
        assert!(matches!(resolved, OutputPlaneAssignment::AbovePrimary(_)));

        // When Overlay is unavailable, Auto falls through cleanly to Underlay.
        let resolved_underlay = OutputPlaneAssignment::resolve(
            PresentationPolicy::Auto,
            "DP-1",
            &primary,
            None,
            Some((&underlay_plan, target)),
            true,
        );
        assert!(matches!(
            resolved_underlay,
            OutputPlaneAssignment::BelowPrimary(_)
        ));

        // CompositeOnly policy disables all bypass tiers.
        let forced_composite = OutputPlaneAssignment::resolve(
            PresentationPolicy::CompositeOnly,
            "DP-1",
            &primary,
            Some((&overlay_plan, target)),
            Some((&underlay_plan, target)),
            true,
        );
        assert_eq!(forced_composite, OutputPlaneAssignment::Composite);
    }

    #[test]
    fn test_inv_arch_174_per_output_plane_state_tracks_independent_outputs() {
        let mut state = PerOutputPlaneState::default();
        let dp1 = AuxPlanePlacement {
            window: WindowId(1),
            surface_id: 10,
            output: "DP-1".into(),
            target: Rect::new(0, 0, 800, 600),
            zpos: Some(2),
            role: crate::presentation::AuxPlaneRole::AbovePrimary,
            primary_zpos: None,
        };
        let dp2 = AuxPlanePlacement {
            window: WindowId(2),
            surface_id: 20,
            output: "DP-2".into(),
            target: Rect::new(0, 0, 1280, 720),
            zpos: Some(0),
            role: crate::presentation::AuxPlaneRole::BelowPrimary,
            primary_zpos: Some(1),
        };

        assert_eq!(
            state.reconcile_output("DP-1", Some(dp1.clone())),
            AuxPlaneChange::Activated
        );
        assert_eq!(
            state.reconcile_output("DP-2", Some(dp2.clone())),
            AuxPlaneChange::Activated
        );
        assert_eq!(state.aux_count(), 2);
        assert_eq!(state.active_for("DP-1").unwrap().window, WindowId(1));
        assert_eq!(state.active_for("DP-2").unwrap().window, WindowId(2));

        // Completing a render must preserve both accepted auxiliary roles.
        // Otherwise every new video buffer reactivates the plane and forces a
        // full Primary repaint instead of taking the auxiliary-only path.
        for placement in [&dp1, &dp2] {
            let change = state.commit_composited(&placement.output, Some(placement.clone()));
            assert!(!change.requires_primary_repaint());
            assert_eq!(state.active_for(&placement.output), Some(placement));
        }
        // In-place buffer update on DP-1 does not disturb DP-2.
        let dp1_next = dp1;
        assert_eq!(
            state.reconcile_output("DP-1", Some(dp1_next)),
            AuxPlaneChange::Updated
        );
        assert_eq!(state.active_for("DP-2").unwrap().surface_id, 20);

        // Deactivating DP-1 leaves DP-2 intact.
        assert_eq!(
            state.reconcile_output("DP-1", None),
            AuxPlaneChange::Deactivated
        );
        assert!(state.active_for("DP-1").is_none());
        assert!(state.active_for("DP-2").is_some());

        // Committing direct scanout on DP-1 cannot disturb DP-2's underlay,
        // and cannot silently leak an aux placement on DP-1.
        assert_eq!(
            state.commit_direct("DP-1", 99, 1),
            OutputPlaneTransition::EnteredDirect
        );
        assert!(state.is_direct("DP-1"));
        assert!(state.direct_matches("DP-1", 99, 1));
        assert!(!state.direct_matches("DP-1", 99, 2));
        assert_eq!(
            state.commit_direct("DP-1", 99, 2),
            OutputPlaneTransition::UpdatedDirect
        );
        assert_eq!(state.active_for("DP-1"), None);
        assert_eq!(state.active_for("DP-2").unwrap().surface_id, 20);

        // Reclaiming DP-1 reports LeftDirect and leaves DP-2 intact.
        let left = state.reclaim_output("DP-1");
        assert_eq!(left, OutputPlaneTransition::LeftDirect);
        assert!(left.requires_primary_repaint());
        assert!(left.released_bypass());
        assert!(!state.is_direct("DP-1"));
        assert_eq!(state.active_for("DP-2").unwrap().surface_id, 20);
    }

    #[test]
    fn unified_plane_proof_cache_handles_direct_and_aux_with_epoch() {
        let mut cache = PlaneProofCache::default();
        let surf = dmabuf(10, WindowId(1), 1920, 1080);
        let direct = PlaneProofKey::Direct(DirectScanoutProofKey::new(
            "DP-1",
            &surf,
            tessera_primitives::Transform::Normal,
            ColorPipeline::Sdr,
        ));
        let aux = PlaneProofKey::Aux(OverlayProofKey::new(
            WindowId(1),
            &surf,
            "DP-1",
            Rect::new(0, 0, 800, 600),
            Some(2),
            crate::presentation::AuxPlaneRole::AbovePrimary,
            None,
        ));
        cache.record(direct.clone());
        cache.record(aux.clone());
        assert!(cache.is_rejected(&direct));
        assert!(cache.is_rejected(&aux));
        let epoch_before = cache.epoch();
        cache.bump_epoch();
        assert_ne!(cache.epoch(), epoch_before);
        assert!(!cache.is_rejected(&direct));
        assert!(!cache.is_rejected(&aux));
    }

    #[test]
    fn plane_proof_cache_is_bounded_per_output_with_lru_eviction() {
        let mut cache = PlaneProofCache::default();
        let surf = dmabuf(10, WindowId(1), 640, 480);
        let make_key = |idx: i32| {
            PlaneProofKey::Aux(OverlayProofKey::new(
                WindowId(1),
                &surf,
                "DP-1",
                Rect::new(idx, 0, 640, 480),
                Some(2),
                crate::presentation::AuxPlaneRole::AbovePrimary,
                None,
            ))
        };
        for idx in 0..(MAX_REJECTED_PROOFS_PER_OUTPUT as i32) {
            cache.record(make_key(idx));
        }
        // Touch key 0 so key 1 becomes oldest.
        cache.record(make_key(0));
        cache.record(make_key(99));
        assert!(cache.is_rejected(&make_key(0)));
        assert!(!cache.is_rejected(&make_key(1)));
        assert!(cache.is_rejected(&make_key(99)));
    }

    mod property_tests {
        use super::*;
        use proptest::prelude::*;

        const CONNECTORS: [&str; 4] = ["DP-1", "DP-2", "eDP-1", "HDMI-A-1"];

        #[derive(Debug, Clone)]
        enum Op {
            CommitDirect {
                output: usize,
                surface_id: usize,
                generation: u64,
            },
            CommitComposited {
                output: usize,
            },
            Reclaim {
                output: usize,
            },
            ReconcileAux {
                output: usize,
                window: u64,
                surface_id: usize,
                below: bool,
                target_x: i32,
                zpos: Option<u32>,
                primary_zpos: Option<u32>,
            },
            DeactivateAux {
                output: usize,
            },
            DeactivateAuxAll,
            RetainOutputs {
                mask: u8,
            },
            InvalidateAll,
            RecordProof {
                output: usize,
                is_direct: bool,
                surface_id: usize,
                width: i32,
            },
            ClearOutputProof {
                output: usize,
            },
            BumpEpoch,
        }

        fn op_strategy() -> impl Strategy<Value = Op> {
            prop_oneof![
                (0usize..4, 1usize..6, 1u64..8).prop_map(|(output, surface_id, generation)| {
                    Op::CommitDirect {
                        output,
                        surface_id,
                        generation,
                    }
                }),
                (0usize..4).prop_map(|output| Op::CommitComposited { output }),
                (0usize..4).prop_map(|output| Op::Reclaim { output }),
                (
                    0usize..4,
                    1u64..4,
                    1usize..5,
                    any::<bool>(),
                    0i32..3,
                    prop::option::of(0u32..3),
                    prop::option::of(1u32..4),
                )
                    .prop_map(
                        |(output, window, surface_id, below, target_x, zpos, primary_zpos)| {
                            Op::ReconcileAux {
                                output,
                                window,
                                surface_id,
                                below,
                                target_x,
                                zpos,
                                primary_zpos,
                            }
                        },
                    ),
                (0usize..4).prop_map(|output| Op::DeactivateAux { output }),
                Just(Op::DeactivateAuxAll),
                (0u8..16).prop_map(|mask| Op::RetainOutputs { mask }),
                Just(Op::InvalidateAll),
                (0usize..4, any::<bool>(), 1usize..4, 1i32..12).prop_map(
                    |(output, is_direct, surface_id, width)| Op::RecordProof {
                        output,
                        is_direct,
                        surface_id,
                        width: width * 100,
                    }
                ),
                (0usize..4).prop_map(|output| Op::ClearOutputProof { output }),
                Just(Op::BumpEpoch),
            ]
        }

        fn assert_plane_state_invariants(state: &PerOutputPlaneState) {
            for name in CONNECTORS {
                // Mutual exclusivity: Direct and Aux can never coexist on one output.
                if state.is_direct(name) {
                    assert!(
                        state.active_for(name).is_none(),
                        "{name} cannot be both Direct and Aux"
                    );
                }
            }
            assert_eq!(state.direct_count(), state.direct_outputs().len());
            assert_eq!(state.aux_count(), state.iter_aux().count());
            assert_eq!(state.has_any_aux(), state.aux_count() > 0);
            assert_eq!(state.any_direct(), state.direct_count() > 0);
            for (name, aux) in state.iter_aux() {
                assert!(!state.is_direct(name));
                assert_eq!(aux.output, name);
            }
        }

        proptest! {
            #![proptest_config(ProptestConfig::with_cases(256))]

            #[test]
            fn state_machine_and_proof_cache_invariants_hold(
                ops in prop::collection::vec(op_strategy(), 1..48),
            ) {
                let mut state = PerOutputPlaneState::default();
                let mut cache = PlaneProofCache::default();
                let mut recorded_in_epoch: Vec<PlaneProofKey> = Vec::new();

                for op in ops {
                    let snapshot: Vec<CommittedOutputPlane> = CONNECTORS
                        .iter()
                        .map(|name| state.state_for(name).clone())
                        .collect();

                    match op {
                        Op::CommitDirect { output, surface_id, generation } => {
                            let name = CONNECTORS[output];
                            let was_direct = state.is_direct(name);
                            let transition = state.commit_direct(name, surface_id, generation);
                            assert_eq!(
                                transition,
                                if was_direct {
                                    OutputPlaneTransition::UpdatedDirect
                                } else {
                                    OutputPlaneTransition::EnteredDirect
                                }
                            );
                            assert!(!transition.released_bypass());
                            assert!(state.direct_matches(name, surface_id, generation));
                            // Peer isolation.
                            for (idx, peer) in CONNECTORS.iter().enumerate() {
                                if idx != output {
                                    assert_eq!(state.state_for(peer), &snapshot[idx]);
                                }
                            }
                        }
                        Op::CommitComposited { output } => {
                            let name = CONNECTORS[output];
                            let was_direct = state.is_direct(name);
                            let had_aux = state.active_for(name).is_some();
                            let transition = state.commit_composited(name, None);
                            if was_direct {
                                assert_eq!(transition, OutputPlaneTransition::LeftDirect);
                                assert!(transition.requires_primary_repaint());
                                assert!(transition.released_bypass());
                            } else if had_aux {
                                assert_eq!(
                                    transition,
                                    OutputPlaneTransition::Aux(AuxPlaneChange::Deactivated)
                                );
                                assert!(transition.released_bypass());
                            } else {
                                assert_eq!(transition, OutputPlaneTransition::None);
                            }
                            for (idx, peer) in CONNECTORS.iter().enumerate() {
                                if idx != output {
                                    assert_eq!(state.state_for(peer), &snapshot[idx]);
                                }
                            }
                        }
                        Op::Reclaim { output } => {
                            let name = CONNECTORS[output];
                            let was_direct = state.is_direct(name);
                            let transition = state.reclaim_output(name);
                            if was_direct {
                                assert_eq!(transition, OutputPlaneTransition::LeftDirect);
                                assert!(transition.requires_primary_repaint());
                                assert!(transition.released_bypass());
                            }
                            assert_eq!(state.state_for(name), &CommittedOutputPlane::Unassigned);
                            for (idx, peer) in CONNECTORS.iter().enumerate() {
                                if idx != output {
                                    assert_eq!(state.state_for(peer), &snapshot[idx]);
                                }
                            }
                        }
                        Op::ReconcileAux {
                            output,
                            window,
                            surface_id,
                            below,
                            target_x,
                            zpos,
                            primary_zpos,
                        } => {
                            let name = CONNECTORS[output];
                            let was_direct = state.is_direct(name);
                            let placement = AuxPlanePlacement {
                                window: WindowId(window),
                                surface_id,
                                output: name.to_owned(),
                                target: Rect::new(target_x, 0, 640, 480),
                                zpos,
                                role: if below {
                                    crate::presentation::AuxPlaneRole::BelowPrimary
                                } else {
                                    crate::presentation::AuxPlaneRole::AbovePrimary
                                },
                                primary_zpos,
                            };
                            let change = state.reconcile_aux_output(name, Some(placement));
                            if was_direct {
                                // Direct ownership must be strictly immune to aux reconcile.
                                assert_eq!(change, AuxPlaneChange::None);
                                assert_eq!(state.state_for(name), &snapshot[output]);
                            }
                            for (idx, peer) in CONNECTORS.iter().enumerate() {
                                if idx != output {
                                    assert_eq!(state.state_for(peer), &snapshot[idx]);
                                }
                            }
                        }
                        Op::DeactivateAux { output } => {
                            let name = CONNECTORS[output];
                            let was_direct = state.is_direct(name);
                            let deactivated = state.deactivate_output(name);
                            if was_direct {
                                assert!(!deactivated);
                                assert_eq!(state.state_for(name), &snapshot[output]);
                            }
                            assert!(state.active_for(name).is_none());
                            for (idx, peer) in CONNECTORS.iter().enumerate() {
                                if idx != output {
                                    assert_eq!(state.state_for(peer), &snapshot[idx]);
                                }
                            }
                        }
                        Op::DeactivateAuxAll => {
                            state.deactivate_aux_all();
                            assert_eq!(state.aux_count(), 0);
                            // Direct outputs survive deactivate_aux_all.
                            for (idx, name) in CONNECTORS.iter().enumerate() {
                                if snapshot[idx].is_direct() {
                                    assert_eq!(state.state_for(name), &snapshot[idx]);
                                }
                            }
                        }
                        Op::RetainOutputs { mask } => {
                            let live: Vec<&str> = CONNECTORS
                                .iter()
                                .enumerate()
                                .filter(|(i, _)| (mask & (1 << i)) != 0)
                                .map(|(_, name)| *name)
                                .collect();
                            state.retain_outputs(&live);
                            for (idx, name) in CONNECTORS.iter().enumerate() {
                                if live.contains(name) {
                                    assert_eq!(state.state_for(name), &snapshot[idx]);
                                } else {
                                    assert_eq!(
                                        state.state_for(name),
                                        &CommittedOutputPlane::Unassigned
                                    );
                                }
                            }
                        }
                        Op::InvalidateAll => {
                            state.invalidate_all();
                            assert_eq!(state.direct_count(), 0);
                            assert_eq!(state.aux_count(), 0);
                        }
                        Op::RecordProof { output, is_direct, surface_id, width } => {
                            let name = CONNECTORS[output];
                            let surf = dmabuf(surface_id, WindowId(1), width, 720);
                            let key = if is_direct {
                                PlaneProofKey::Direct(DirectScanoutProofKey::new(
                                    name,
                                    &surf,
                                    tessera_primitives::Transform::Normal,
                                    ColorPipeline::Sdr,
                                ))
                            } else {
                                PlaneProofKey::Aux(OverlayProofKey::new(
                                    WindowId(1),
                                    &surf,
                                    name,
                                    Rect::new(0, 0, width, 720),
                                    Some(2),
                                    crate::presentation::AuxPlaneRole::AbovePrimary,
                                    None,
                                ))
                            };
                            cache.record(key.clone());
                            // Immediately rejected with no oscillation.
                            assert!(cache.is_rejected(&key));
                            recorded_in_epoch.push(key);
                        }
                        Op::ClearOutputProof { output } => {
                            let name = CONNECTORS[output];
                            cache.clear_output(name);
                            for key in &recorded_in_epoch {
                                if key.output() == name {
                                    assert!(!cache.is_rejected(key));
                                }
                            }
                            recorded_in_epoch.retain(|k| k.output() != name);
                        }
                        Op::BumpEpoch => {
                            let before = cache.epoch();
                            cache.bump_epoch();
                            assert_ne!(cache.epoch(), before);
                            for key in &recorded_in_epoch {
                                assert!(!cache.is_rejected(key));
                            }
                            recorded_in_epoch.clear();
                        }
                    }

                    assert_plane_state_invariants(&state);
                }
            }

            #[test]
            fn bypass_priority_is_strict_total_order_and_ranks_tiers_and_primary(
                t1 in 0u8..=3, p1 in any::<bool>(), w1 in 0i32..4000, h1 in 0i32..2500, n1 in 0usize..4,
                t2 in 0u8..=3, p2 in any::<bool>(), w2 in 0i32..4000, h2 in 0i32..2500, n2 in 0usize..4,
            ) {
                let a = BypassPriority::new(t1, p1, w1, h1);
                let b = BypassPriority::new(t2, p2, w2, h2);
                let oa = CONNECTORS[n1];
                let ob = CONNECTORS[n2];
                // Reflexivity.
                assert_eq!(a.cmp_descending(oa, a, oa), std::cmp::Ordering::Equal);
                // Antisymmetry.
                assert_eq!(
                    a.cmp_descending(oa, b, ob),
                    b.cmp_descending(ob, a, oa).reverse()
                );
                // Higher tier always wins.
                if t1 > t2 {
                    assert_eq!(a.cmp_descending(oa, b, ob), std::cmp::Ordering::Less);
                }
                // Same tier: primary beats secondary.
                if t1 == t2 && p1 && !p2 {
                    assert_eq!(a.cmp_descending(oa, b, ob), std::cmp::Ordering::Less);
                }
            }
        }
    }
}
