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
//! - [`PerOutputPlaneState`]: per-output active plane tracker replacing the
//!   legacy single global `AuxPlaneState`.

use std::collections::BTreeMap;

use tessera_primitives::{PresentationPolicy, Rect};

use super::overlay::{AuxPlaneChange, AuxPlanePlacement, OverlayPlan};
use super::scanout::PrimaryPlanePlan;
use super::underlay::UnderlayPlan;

/// Shared scene-level blockers observed once per frame and consumed by every
/// plane tier (`DirectScanout`, `Overlay`, `Underlay`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OutputSceneBlockers {
    pub session_locked: bool,
    pub capture_pending: bool,
    pub screenshot_freeze: bool,
    pub transition_pending: bool,
    pub overview_active: bool,
    pub window_switcher_active: bool,
    pub mirror_present: bool,
    pub workspace_glow_active: bool,
    pub annotation_active: bool,
}

impl OutputSceneBlockers {
    /// Whether any global scene state disqualifies hardware plane bypasses.
    #[inline]
    pub const fn any_blocking(self) -> bool {
        self.session_locked
            || self.capture_pending
            || self.screenshot_freeze
            || self.transition_pending
            || self.overview_active
            || self.window_switcher_active
            || self.mirror_present
            || self.workspace_glow_active
            || self.annotation_active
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

/// Per-output active bypass plane state machine (`[INV-ARCH-174]`).
///
/// Tracks one active [`AuxPlanePlacement`] (overlay above Primary or underlay
/// below Primary) per physical output connector, so multi-output sessions do
/// not clobber one another's plane assignments.
#[derive(Debug, Default, Clone)]
pub struct PerOutputPlaneState {
    outputs: BTreeMap<String, AuxPlanePlacement>,
}

impl PerOutputPlaneState {
    /// Reconcile the active bypass placement for `output` against `wanted`.
    pub fn reconcile_output(
        &mut self,
        output: &str,
        wanted: Option<AuxPlanePlacement>,
    ) -> AuxPlaneChange {
        match (self.outputs.remove(output), wanted) {
            (None, None) => AuxPlaneChange::None,
            (None, Some(wanted)) => {
                self.outputs.insert(output.to_owned(), wanted);
                AuxPlaneChange::Activated
            }
            (Some(_), None) => AuxPlaneChange::Deactivated,
            (Some(mut active), Some(wanted)) => {
                let same = active.window == wanted.window
                    && active.output == wanted.output
                    && active.target == wanted.target
                    && active.zpos == wanted.zpos
                    && active.role == wanted.role
                    && active.primary_zpos == wanted.primary_zpos
                    && (!active.is_below_primary() || active.surface_id == wanted.surface_id);
                let change = if same {
                    AuxPlaneChange::Updated
                } else {
                    AuxPlaneChange::Replaced
                };
                active.surface_id = wanted.surface_id;
                active.window = wanted.window;
                active.output = wanted.output;
                active.target = wanted.target;
                active.zpos = wanted.zpos;
                active.role = wanted.role;
                active.primary_zpos = wanted.primary_zpos;
                self.outputs.insert(output.to_owned(), active);
                change
            }
        }
    }

    /// Reconcile a single-output wanted placement across the whole map,
    /// deactivating any stale placement on other outputs.
    pub fn reconcile_single(&mut self, wanted: Option<AuxPlanePlacement>) -> AuxPlaneChange {
        match wanted {
            None => {
                if self.outputs.is_empty() {
                    AuxPlaneChange::None
                } else {
                    self.outputs.clear();
                    AuxPlaneChange::Deactivated
                }
            }
            Some(placement) => {
                let target_output = placement.output.clone();
                let had_other = self.outputs.keys().any(|k| k != &target_output);
                self.outputs.retain(|k, _| k == &target_output);
                let change = self.reconcile_output(&target_output, Some(placement));
                if had_other
                    && matches!(change, AuxPlaneChange::Activated | AuxPlaneChange::Updated)
                {
                    AuxPlaneChange::Replaced
                } else {
                    change
                }
            }
        }
    }

    /// Reconcile a full per-output map of wanted bypass placements (ADR-0291).
    ///
    /// Outputs present in `self` but absent from `wanted` are deactivated;
    /// outputs present in both reconcile independently. Returns the per-output
    /// [`AuxPlaneChange`] verdicts (omitting `AuxPlaneChange::None`).
    pub fn reconcile_outputs(
        &mut self,
        wanted: BTreeMap<String, AuxPlanePlacement>,
    ) -> BTreeMap<String, AuxPlaneChange> {
        let mut changes = BTreeMap::new();
        let existing_keys: Vec<String> = self.outputs.keys().cloned().collect();
        for key in existing_keys {
            if !wanted.contains_key(&key) {
                self.outputs.remove(&key);
                changes.insert(key, AuxPlaneChange::Deactivated);
            }
        }
        for (output, placement) in wanted {
            let change = self.reconcile_output(&output, Some(placement));
            if change != AuxPlaneChange::None {
                changes.insert(output, change);
            }
        }
        changes
    }

    /// Return all currently active offloaded surface IDs across every output.
    pub fn active_surface_ids(&self) -> Vec<usize> {
        self.outputs.values().map(|p| p.surface_id).collect()
    }

    pub fn active_for(&self, output: &str) -> Option<&AuxPlanePlacement> {
        self.outputs.get(output)
    }

    /// Return the first active bypass placement (useful on single-output fast paths).
    pub fn primary_active(&self) -> Option<&AuxPlanePlacement> {
        self.outputs.values().next()
    }

    pub fn deactivate_output(&mut self, output: &str) -> bool {
        self.outputs.remove(output).is_some()
    }

    pub fn deactivate_all(&mut self) {
        self.outputs.clear();
    }

    pub fn retain_outputs(&mut self, live: &[&str]) {
        self.outputs.retain(|k, _| live.contains(&k.as_str()));
    }

    pub fn is_empty(&self) -> bool {
        self.outputs.is_empty()
    }

    pub fn len(&self) -> usize {
        self.outputs.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &AuxPlanePlacement)> {
        self.outputs.iter().map(|(k, v)| (k.as_str(), v))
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
            state.reconcile_output("DP-2", Some(dp2)),
            AuxPlaneChange::Activated
        );
        assert_eq!(state.len(), 2);
        assert_eq!(state.active_for("DP-1").unwrap().window, WindowId(1));
        assert_eq!(state.active_for("DP-2").unwrap().window, WindowId(2));

        // In-place buffer update on DP-1 does not disturb DP-2.
        let dp1_next = AuxPlanePlacement {
            surface_id: 11,
            ..dp1
        };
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
    }
}
