//! Public-boundary integration test for the subsurface video underlay contract
//! (ADR-0277) and the multi-GPU presentation boundaries (ADR-0276).
//!
//! Like `composite_overlay`, this deliberately exercises the public
//! `tessera_composite::presentation` and `tessera_desktop::output` surfaces the
//! composition root consumes, so a breaking contract change fails here.

use std::time::{Duration, Instant};

use tessera_composite::presentation::{
    UnderlayActivityTracker, UnderlayCandidateFacts, UnderlayPlan, UnderlayPlaneFacts,
    UnderlayRejectReason, UnderlaySceneFacts, is_yuv_fourcc, plan_underlay,
};
use tessera_desktop::output::{
    ColorPipeline, DisplayTopology, OutputInfo, OutputKind, OutputPolicy, OutputRole,
    OutputRoleSource, OutputScanoutDevice, OutputVrr, presentation_groups_for_windows,
    resolve_output_roles,
};
use tessera_desktop::window::WindowId;
use tessera_primitives::{
    ContentType, Rect, ScanoutSource, SurfaceDmabuf, SurfaceGeometry,
    color::{
        ContentColor, ContentPrimaries, ContentTransfer, NamedPrimaries, NamedTransfer,
        ParametricColor,
    },
};

fn rect(x: i32, y: i32, w: i32, h: i32) -> Rect {
    Rect::new(x, y, w, h)
}

fn output(connector: &str, origin_x: i32, dev_id: u64, foreign: bool) -> OutputInfo {
    OutputInfo {
        connector: connector.into(),
        geometry: tessera_desktop::output::OutputGeometry {
            mode: tessera_desktop::output::OutputMode {
                width: 1920,
                height: 1080,
                refresh_mhz: 60_000,
            },
            scale: tessera_desktop::output::Scale::IDENTITY,
            transform: tessera_primitives::Transform::Normal,
            logical_origin: tessera_primitives::Point { x: origin_x, y: 0 },
            logical_size_override: None,
        },
        kind: OutputKind::External,
        available_modes: Vec::new(),
        color_caps: Default::default(),
        role: OutputRole::Extend,
        role_source: OutputRoleSource::Auto,
        vrr: OutputVrr::default(),
        scanout_device: OutputScanoutDevice { dev_id, foreign },
    }
}

fn video_surface(window: WindowId, format: u32) -> SurfaceDmabuf {
    SurfaceDmabuf {
        id: 21,
        window: Some(window),
        width: 1280,
        height: 720,
        generation: 1,
        damage: Vec::new(),
        damage_full: false,
        buffer_id: 1,
        fd: -1,
        drm_format: format,
        modifier: 0,
        offset: 0,
        stride: 1280 * 4,
        extra_planes: [None; 3],
        acquire_fence: -1,
        geometry: SurfaceGeometry::default(),
        opaque_region: None,
        color: None,
        yuv_color: None,
        presentation_hint: tessera_primitives::PresentationHint::Vsync,
    }
}

fn scene() -> UnderlaySceneFacts {
    UnderlaySceneFacts {
        output: rect(0, 0, 1920, 1080),
        output_pipeline: ColorPipeline::Sdr,
        ..Default::default()
    }
}

fn candidate_facts(window: WindowId) -> UnderlayCandidateFacts {
    UnderlayCandidateFacts {
        window,
        target: rect(100, 100, 1280, 720),
        opaque: true,
        source: Some(ScanoutSource::full(1280, 720)),
        video_active: true,
    }
}

fn plane_facts() -> UnderlayPlaneFacts {
    UnderlayPlaneFacts {
        underlay_zpos: Some(0),
        primary_zpos: Some(1),
        primary_alpha_supported: true,
        format_supported: true,
        modifier_supported: true,
        kms_rejected: false,
    }
}

#[test]
fn underlay_accepts_opaque_video_subsurface_below_primary() {
    let window = WindowId(3);
    let surface = video_surface(window, tessera_primitives::dmabuf::DRM_FORMAT_XRGB8888);
    let plan: UnderlayPlan = plan_underlay(
        scene(),
        Some(candidate_facts(window)),
        Some(&surface),
        plane_facts(),
    );
    assert!(
        plan.is_accepted(),
        "opaque RGB video subsurface must be accepted"
    );

    // The accepted plan becomes a below-Primary placement carrying zpos and
    // the Primary zpos override the backend must program.
    let placement = plan
        .placement("DP-1".into(), rect(100, 100, 1280, 720))
        .expect("accepted plan yields a placement");
    assert!(
        placement.is_below_primary(),
        "underlay placement must be marked underlay"
    );
    assert_eq!(placement.zpos, Some(0));
    assert_eq!(placement.primary_zpos, Some(1));
    assert_eq!(placement.surface_id, surface.id);
}

#[test]
fn underlay_vetoes_glass_backdrop_and_color_mismatch() {
    let window = WindowId(4);
    let mut surface = video_surface(window, tessera_primitives::dmabuf::DRM_FORMAT_XRGB8888);

    // Glass/backdrop-blur above a video must never sample a transparent hole.
    let blurred = plan_underlay(
        UnderlaySceneFacts {
            backdrop_overlaps_candidate: true,
            ..scene()
        },
        Some(candidate_facts(window)),
        Some(&surface),
        plane_facts(),
    );
    assert_eq!(
        blurred.rejection(),
        Some(UnderlayRejectReason::BackdropOverlap)
    );
    assert!(blurred.placement("DP-1".into(), rect(0, 0, 1, 1)).is_none());

    // A PQ-tagged surface on an SDR output must fall back to composition.
    surface.color = Some(ContentColor::Parametric(ParametricColor {
        primaries: ContentPrimaries::Named(NamedPrimaries::Bt2020),
        transfer: ContentTransfer::Named(NamedTransfer::Pq),
        luminances: None,
        max_cll: None,
        max_fall: None,
    }));
    let mismatched = plan_underlay(
        scene(),
        Some(candidate_facts(window)),
        Some(&surface),
        plane_facts(),
    );
    assert_eq!(
        mismatched.rejection(),
        Some(UnderlayRejectReason::ColorMismatch)
    );
}

#[test]
fn underlay_requires_primary_alpha_and_cannot_be_proven_on_xrgb_only() {
    let window = WindowId(5);
    let surface = video_surface(window, tessera_primitives::dmabuf::DRM_FORMAT_XRGB8888);

    // Without a Primary alpha format there can be no hole, so the plan must be
    // refused before any commit (`[INV-ARCH-172]`).
    let no_alpha = plan_underlay(
        scene(),
        Some(candidate_facts(window)),
        Some(&surface),
        UnderlayPlaneFacts {
            primary_alpha_supported: false,
            ..plane_facts()
        },
    );
    assert_eq!(
        no_alpha.rejection(),
        Some(UnderlayRejectReason::PrimaryAlphaUnsupported)
    );

    // Without a zpos ordering below Primary there is no underlay at all.
    let no_zpos = plan_underlay(
        scene(),
        Some(candidate_facts(window)),
        Some(&surface),
        UnderlayPlaneFacts {
            underlay_zpos: None,
            ..plane_facts()
        },
    );
    assert_eq!(
        no_zpos.rejection(),
        Some(UnderlayRejectReason::NoUnderlayPlane)
    );
}

#[test]
fn untagged_rgb_subsurface_engages_only_after_sustained_updates() {
    let mut tracker = UnderlayActivityTracker::default();
    let target = rect(100, 100, 1280, 720);
    let source = Some(ScanoutSource::full(1280, 720));
    let start = Instant::now();

    // Frame 1 of an untagged RGB subsurface does not engage.
    assert!(!tracker.observe(
        7,
        1,
        target,
        source,
        tessera_primitives::dmabuf::DRM_FORMAT_XRGB8888,
        ContentType::None,
        start
    ));
    // Sustained ~20 fps engages within the bounded hysteresis window.
    let mut engaged = false;
    for step in 1..=10 {
        engaged = tracker.observe(
            7,
            1 + step,
            target,
            source,
            tessera_primitives::dmabuf::DRM_FORMAT_XRGB8888,
            ContentType::None,
            start + Duration::from_millis(step * 50),
        );
    }
    assert!(engaged, "sustained untagged RGB video must engage underlay");

    // Explicit `ContentType::Video` and YUV engage immediately (fast path).
    assert!(tracker.observe(
        8,
        1,
        target,
        source,
        tessera_primitives::dmabuf::DRM_FORMAT_XRGB8888,
        ContentType::Video,
        start
    ));
    assert!(is_yuv_fourcc(0x3231_564E)); // NV12
    assert!(tracker.observe(9, 1, target, source, 0x3231_564E, ContentType::None, start));
}

#[test]
fn cross_gpu_presentation_groups_never_merge_and_mirror_source_is_local_only() {
    // Two touching outputs on distinct scanout devices plus a window spanning
    // their seam must remain in separate atomic presentation groups
    // (`[INV-ARCH-173]`).
    let local = output("eDP-1", 0, 0xE200, false);
    let mut foreign = output("HDMI-A-1", 1920, 0xE201, true);
    let spanning = tessera_desktop::window::Window {
        position: tessera_primitives::Point { x: 1800, y: 100 },
        size: tessera_primitives::Size { w: 400, h: 300 },
        ..Default::default()
    };
    let groups = presentation_groups_for_windows(
        &[local.clone(), foreign.clone()],
        std::slice::from_ref(&spanning),
    );
    assert_eq!(
        groups.len(),
        2,
        "a cross-GPU seam can never share one atomic commit: {groups:?}"
    );

    // A foreign output is a legal mirror destination...
    foreign.role = OutputRole::Mirror {
        source: "eDP-1".into(),
    };
    let mirror_groups = presentation_groups_for_windows(&[local.clone(), foreign], &[]);
    assert_eq!(mirror_groups.len(), 2);

    // ...but not a legal mirror source; that configuration degrades to Extend.
    let mut policies = std::collections::HashMap::new();
    policies.insert(
        "eDP-1".to_owned(),
        OutputPolicy {
            role: Some(OutputRole::Mirror {
                source: "HDMI-A-1".into(),
            }),
            ..Default::default()
        },
    );
    let roles = resolve_output_roles(
        &[local, output("HDMI-A-1", 1920, 0xE201, true)],
        &policies,
        DisplayTopology::Extend,
    );
    assert_eq!(roles[0], OutputRole::Extend);
}
