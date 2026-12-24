//! Public-boundary integration test for the overlay planning contract.
//!
//! This deliberately goes through `tessera_composite::presentation` rather than
//! the module-private unit tests: the composition root consumes exactly these
//! types, and a breaking change to the public contract must fail here.

use tessera_composite::presentation::{
    AuxPlaneChange, AuxPlaneFacts, AuxPlanePlacement, AuxPlaneRole, OverlaySceneFacts,
    OverlaySurfaceFacts, PerOutputPlaneState, plan_overlay,
};
use tessera_desktop::window::WindowId;
use tessera_primitives::Rect;
use tessera_primitives::SurfaceDmabuf;

fn rect(x: i32, y: i32, w: i32, h: i32) -> Rect {
    Rect::new(x, y, w, h)
}

fn scene() -> OverlaySceneFacts {
    OverlaySceneFacts {
        candidate_is_topmost: true,
        dma_buf_surfaces_for_window: 1,
        output: rect(0, 0, 1920, 1080),
        ..Default::default()
    }
}

fn surface() -> OverlaySurfaceFacts {
    OverlaySurfaceFacts {
        window: WindowId(7),
        target: rect(100, 100, 640, 480),
        opaque: true,
        source: Some(tessera_primitives::ScanoutSource::full(640, 480)),
        scene_feedback: false,
    }
}

fn candidate() -> SurfaceDmabuf {
    SurfaceDmabuf {
        id: 11,
        window: Some(WindowId(7)),
        width: 640,
        height: 480,
        generation: 1,
        damage: Vec::new(),
        damage_full: false,
        buffer_id: 1,
        fd: -1,
        drm_format: tessera_primitives::dmabuf::DRM_FORMAT_XRGB8888,
        modifier: 0,
        offset: 0,
        stride: 640 * 4,
        extra_planes: [None; 3],
        acquire_fence: -1,
        geometry: tessera_primitives::SurfaceGeometry::default(),
        opaque_region: None,
        color: None,
        yuv_color: None,
        presentation_hint: tessera_primitives::PresentationHint::Vsync,
    }
}

fn plane() -> AuxPlaneFacts {
    AuxPlaneFacts {
        available: true,
        format_supported: true,
        modifier_supported: true,
        zpos: Some(2),
        kms_rejected: false,
    }
}

#[test]
fn accepted_plan_becomes_a_placement_and_buffer_updates_do_not_repaint_primary() {
    let plan = plan_overlay(scene(), Some(surface()), Some(&candidate()), plane());
    let placement = AuxPlanePlacement::from_plan(&plan, "DP-1".into(), rect(100, 100, 640, 480))
        .expect("accepted plan must become a placement");
    assert_eq!(placement.window, WindowId(7));
    assert_eq!(placement.surface_id, 11);

    let mut state = PerOutputPlaneState::default();
    assert_eq!(
        state.reconcile_output("DP-1", Some(placement.clone())),
        AuxPlaneChange::Activated
    );
    assert!(AuxPlaneChange::Activated.requires_primary_repaint());

    let mut next = candidate();
    next.buffer_id += 1;
    next.generation += 1;
    let plan = plan_overlay(scene(), Some(surface()), Some(&next), plane());
    let next_buffer = AuxPlanePlacement::from_plan(&plan, "DP-1".into(), placement.target).unwrap();
    assert_eq!(
        state.reconcile_output("DP-1", Some(next_buffer)),
        AuxPlaneChange::Updated
    );
    assert!(!AuxPlaneChange::Updated.requires_primary_repaint());
    let sibling = AuxPlanePlacement {
        surface_id: 12,
        ..placement
    };
    assert_eq!(
        state.reconcile_output("DP-1", Some(sibling)),
        AuxPlaneChange::Replaced
    );
    assert_eq!(
        state.active_for("DP-1").map(|active| active.surface_id),
        Some(12)
    );
}

#[test]
fn movement_repaints_primary_and_rejected_plan_never_activates() {
    let plan = plan_overlay(scene(), Some(surface()), Some(&candidate()), plane());
    let placement =
        AuxPlanePlacement::from_plan(&plan, "DP-1".into(), rect(100, 100, 640, 480)).unwrap();
    let mut state = PerOutputPlaneState::default();
    assert_eq!(
        state.reconcile_output("DP-1", Some(placement.clone())),
        AuxPlaneChange::Activated
    );

    let moved = AuxPlanePlacement {
        target: rect(300, 40, 640, 480),
        ..placement
    };
    assert_eq!(
        state.reconcile_output("DP-1", Some(moved)),
        AuxPlaneChange::Replaced
    );
    assert!(AuxPlaneChange::Replaced.requires_primary_repaint());

    let mut rejected_scene = scene();
    rejected_scene.blocker = Some(tessera_composite::presentation::SceneBlocker::SessionLocked);
    let rejected = plan_overlay(rejected_scene, Some(surface()), Some(&candidate()), plane());
    assert!(
        AuxPlanePlacement::from_plan(&rejected, "DP-1".into(), rect(100, 100, 640, 480)).is_none()
    );
    assert_eq!(
        state.reconcile_output("DP-1", None),
        AuxPlaneChange::Deactivated
    );
    assert!(state.active_for("DP-1").is_none());
}

#[test]
fn floating_shadowed_window_is_an_overlay_candidate_until_feedback_modulates_it() {
    // ADR-0269: the compositor's outer shadow stays in Primary around the
    // opaque overlay rect, so a plain floating window is eligible. Effects
    // that modulate the window's own pixels still force composition.
    let mut window = tessera_desktop::window::Window {
        id: WindowId(7),
        position: tessera_primitives::Point { x: 100, y: 100 },
        size: tessera_primitives::Size { w: 640, h: 480 },
        layout_role: tessera_desktop::layout::LayoutRole::Floating,
        ..Default::default()
    };
    assert!(tessera_composite::window_casts_shadow(&window));
    let facts = |window: &tessera_desktop::window::Window| OverlaySurfaceFacts {
        scene_feedback: tessera_composite::window_modulates_own_pixels(window),
        ..surface()
    };

    let plan = plan_overlay(scene(), Some(facts(&window)), Some(&candidate()), plane());
    assert!(
        AuxPlanePlacement::from_plan(&plan, "DP-1".into(), rect(100, 100, 640, 480)).is_some(),
        "a shadowed floating window must reach TEST_ONLY"
    );

    window.suspended_by_modal = true;
    let plan = plan_overlay(scene(), Some(facts(&window)), Some(&candidate()), plane());
    assert!(AuxPlanePlacement::from_plan(&plan, "DP-1".into(), rect(100, 100, 640, 480)).is_none());
}

#[test]
fn unified_presentation_policy_and_per_output_plane_state_contract() {
    use tessera_composite::presentation::OutputPlaneAssignment;
    use tessera_primitives::PresentationPolicy;

    assert_eq!(
        PresentationPolicy::parse_env_value(None),
        PresentationPolicy::Auto
    );
    assert_eq!(
        PresentationPolicy::parse_env_value(Some("composite")),
        PresentationPolicy::CompositeOnly
    );

    let plan = plan_overlay(scene(), Some(surface()), Some(&candidate()), plane());
    let primary = tessera_composite::presentation::plan_scanout(
        tessera_composite::presentation::ScanoutSceneFacts::default(),
        (1920, 1080),
        (1920, 1080),
        None,
        false,
    );
    let target = rect(100, 100, 640, 480);

    // Auto policy promotes accepted Overlay above Primary.
    let assignment = OutputPlaneAssignment::resolve(
        PresentationPolicy::Auto,
        "DP-1",
        &primary,
        Some((&plan, target)),
        None,
        true,
    );
    let placement = assignment
        .into_bypass_placement()
        .expect("Auto policy must admit accepted overlay");

    // PerOutputPlaneState reconciles independently per output.
    let mut state = PerOutputPlaneState::default();
    assert_eq!(
        state.reconcile_output("DP-1", Some(placement.clone())),
        AuxPlaneChange::Activated
    );
    assert!(state.active_for("DP-1").is_some());
    assert!(state.active_for("DP-2").is_none());

    // CompositeOnly policy disables all bypasses.
    let forced = OutputPlaneAssignment::resolve(
        PresentationPolicy::CompositeOnly,
        "DP-1",
        &primary,
        Some((&plan, target)),
        None,
        true,
    );
    assert_eq!(forced, OutputPlaneAssignment::Composite);

    // Multi-output simultaneous reconciliation: DP-1 runs Overlay while DP-2
    // runs Underlay independently, and both surface IDs are reported together
    // for damage splitting.
    let dp2_underlay = AuxPlanePlacement {
        window: WindowId(9),
        surface_id: 42,
        output: "DP-2".into(),
        target: rect(1920, 0, 1280, 720),
        zpos: Some(0),
        role: AuxPlaneRole::BelowPrimary,
        primary_zpos: Some(1),
    };
    let mut wanted = std::collections::BTreeMap::new();
    wanted.insert("DP-1".into(), placement);
    wanted.insert("DP-2".into(), dp2_underlay);
    let changes = state.reconcile_outputs(wanted);
    assert_eq!(changes.get("DP-1"), Some(&AuxPlaneChange::Updated));
    assert_eq!(changes.get("DP-2"), Some(&AuxPlaneChange::Activated));
    let mut ids = state.active_surface_ids();
    ids.sort_unstable();
    assert_eq!(ids, vec![11, 42]);

    // Per-output rejection memoization: rejecting DP-2 never evicts DP-1's memo.
    let mut cache = tessera_composite::presentation::PlaneProofCache::default();
    let surf_dp1 = candidate();
    let mut surf_dp2 = candidate();
    surf_dp2.id = 42;
    surf_dp2.window = Some(WindowId(9));
    let key_dp1 = tessera_composite::presentation::PlaneProofKey::Aux(
        tessera_composite::presentation::OverlayProofKey::new(
            WindowId(7),
            &surf_dp1,
            "DP-1",
            target,
            Some(2),
            tessera_composite::presentation::AuxPlaneRole::AbovePrimary,
            None,
        ),
    );
    let key_dp2 = tessera_composite::presentation::PlaneProofKey::Aux(
        tessera_composite::presentation::OverlayProofKey::new(
            WindowId(9),
            &surf_dp2,
            "DP-2",
            rect(1920, 0, 1280, 720),
            Some(0),
            tessera_composite::presentation::AuxPlaneRole::BelowPrimary,
            Some(1),
        ),
    );
    cache.record(key_dp1.clone());
    cache.record(key_dp2.clone());
    assert!(cache.is_rejected(&key_dp1));
    assert!(cache.is_rejected(&key_dp2));
    cache.clear_output("DP-1");
    assert!(!cache.is_rejected(&key_dp1));
    assert!(cache.is_rejected(&key_dp2));
}

#[test]
fn desktop_occlusion_tracks_mixed_buffers_and_yields_to_plane_ownership() {
    use tessera_composite::presentation::{
        ClientDamage, ClientDamageTracker, DesktopOcclusion, SurfaceDamageFrame,
    };
    let mut video = candidate();
    let declared = [rect(0, 0, i32::MAX, i32::MAX)];
    let terminal = tessera_primitives::SurfacePixels {
        id: 22,
        window: Some(WindowId(8)),
        width: 320,
        height: 240,
        generation: 1,
        pixels: tessera_primitives::SurfaceBytes::Cpu(&[]),
        format_opaque: false,
        geometry: Default::default(),
        damage: &[],
        damage_full: false,
        opaque_region: Some(&declared),
        color: None,
    };
    let mut tracker = ClientDamageTracker::default();
    let mut assess = |video: &SurfaceDmabuf, offloaded: &[usize]| {
        let stack = DesktopOcclusion::from_stack(
            &[video.id, terminal.id],
            std::slice::from_ref(&terminal),
            std::slice::from_ref(video),
        );
        let frames: [&dyn SurfaceDamageFrame; 2] = [&terminal, video];
        tracker.assess_scene(frames, offloaded, &stack)
    };
    assess(&video, &[]);
    video.generation += 1;
    video.damage = vec![rect(10, 10, 40, 40), rect(480, 240, 80, 80)];
    assert_eq!(
        assess(&video, &[]).total,
        ClientDamage::Area(vec![rect(480, 240, 80, 80)])
    );
    // Rebuild Primary on the ownership change. Subsequent video commits
    // belong only to the plane, including the part obscured by the terminal.
    assert_ne!(assess(&video, &[video.id]).primary_only, ClientDamage::None);
    video.generation += 1;
    let split = assess(&video, &[video.id]);
    assert_eq!(split.primary_only, ClientDamage::None);
    assert_eq!(split.total, ClientDamage::Area(video.damage.clone()));
}

#[test]
fn video_plane_fallback_and_recovery_are_local_to_the_affected_output() {
    use tessera_composite::presentation::{OverlayRejectReason as Reject, SceneBlocker};
    use tessera_primitives::color::{ColorRange, YuvCoefficients};
    use tessera_primitives::dmabuf::{DRM_FORMAT_NV12, DRM_FORMAT_P010};

    for format in [DRM_FORMAT_NV12, DRM_FORMAT_P010] {
        let frame = SurfaceDmabuf {
            drm_format: format,
            yuv_color: Some((YuvCoefficients::Bt709, ColorRange::Limited)),
            ..candidate()
        };
        let clear = OverlaySceneFacts {
            child_parent_bounds: Some(scene().output),
            shm_surfaces_for_window: 1,
            ..scene()
        };
        let mut state = PerOutputPlaneState::default();
        let accepted = plan_overlay(clear, Some(surface()), Some(&frame), plane());
        let placement = |output: &str| {
            AuxPlanePlacement::from_plan(&accepted, output.into(), surface().target).unwrap()
        };
        for output in ["DP-1", "DP-2"] {
            assert_eq!(
                state.reconcile_output(output, Some(placement(output))),
                AuxPlaneChange::Activated
            );
        }
        for reason in [
            Reject::NotTopmost,
            Reject::SoftwareCursorOverlap,
            Reject::ChromeOverlap,
            Reject::Scene(SceneBlocker::AcquirePending),
            Reject::Scene(SceneBlocker::CapturePending),
            Reject::UnsupportedMapping,
            Reject::NoOverlayPlane,
            Reject::PlaneFormat,
            Reject::KmsRejected,
        ] {
            let mut scene = clear;
            let mut hardware = plane();
            let mut video = surface();
            match reason {
                Reject::NotTopmost => scene.candidate_is_topmost = false,
                Reject::SoftwareCursorOverlap => scene.software_cursor_overlaps_candidate = true,
                Reject::ChromeOverlap => scene.chrome_overlaps_candidate = true,
                Reject::Scene(blocker) => scene.blocker = Some(blocker),
                Reject::UnsupportedMapping => video.source = None,
                Reject::NoOverlayPlane => hardware.available = false,
                Reject::PlaneFormat => hardware.modifier_supported = false,
                Reject::KmsRejected => hardware.kms_rejected = true,
                _ => unreachable!(),
            }
            let plan = plan_overlay(scene, Some(video), Some(&frame), hardware);
            assert_eq!(plan.rejection().unwrap().reason, reason);
            let next = AuxPlanePlacement::from_plan(&plan, "DP-1".into(), video.target);
            let change = state.reconcile_output("DP-1", next);
            assert_eq!(change, AuxPlaneChange::Deactivated);
            assert!(change.requires_primary_repaint());
            assert!(state.active_for("DP-1").is_none());
            assert_eq!(state.active_for("DP-2"), Some(&placement("DP-2")));
            assert_eq!(
                state.reconcile_output("DP-1", Some(placement("DP-1"))),
                AuxPlaneChange::Activated
            );
        }
    }
}
