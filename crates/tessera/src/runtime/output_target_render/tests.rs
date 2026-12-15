// These tests assert damage and ring ownership. Allow software Vulkan
// to finish earlier submissions within a bounded test deadline.
const TEST_ACQUIRE_TIMEOUT_NS: u64 = 2_000_000_000;

use super::*;
use tessera_desktop::output::{
    OutputGeometry, OutputInfo, OutputKind, OutputMode, OutputRole, OutputRoleSource,
};

fn make_output(connector: &str, role: OutputRole) -> OutputInfo {
    OutputInfo {
        connector: connector.to_owned(),
        geometry: OutputGeometry {
            mode: OutputMode {
                width: 1920,
                height: 1080,
                refresh_mhz: 60_000,
            },
            logical_size_override: None,
            ..Default::default()
        },
        kind: OutputKind::External,
        available_modes: Vec::new(),
        color_caps: Default::default(),
        role,
        role_source: OutputRoleSource::Auto,
        vrr: Default::default(),
        scanout_device: Default::default(),
    }
}

#[test]
fn target_damage_clips_and_translates_union_pixels() {
    let source = tessera_primitives::Rect::new(3840, 0, 2560, 1440);
    let damage = FrameDamage::from_rects(vec![
        tessera_primitives::Rect::new(3900, 100, 200, 300),
        tessera_primitives::Rect::new(10, 10, 100, 100),
    ]);
    let local = target_damage_frame(&damage, source, (2560, 1440)).unwrap();
    assert_eq!(
        local,
        FrameDamage::Area(vec![tessera_primitives::Rect::new(60, 100, 200, 300)])
    );
}

#[test]
fn target_damage_without_intersection_skips_the_output() {
    let source = tessera_primitives::Rect::new(3840, 0, 2560, 1440);
    let damage = FrameDamage::from_rects(vec![tessera_primitives::Rect::new(10, 10, 100, 100)]);
    assert!(target_damage_frame(&damage, source, (2560, 1440)).is_none());
}

#[test]
fn target_damage_full_forces_a_full_pass() {
    let source = tessera_primitives::Rect::new(0, 0, 1920, 1080);
    assert_eq!(
        target_damage_frame(&FrameDamage::Full, source, (1920, 1080)),
        Some(FrameDamage::Full)
    );
}

#[test]
fn partial_damage_on_one_peer_in_a_multi_source_group_skips_untouched_peer() {
    let outputs = vec![
        make_output("DP-1", OutputRole::Extend),
        make_output("DP-2", OutputRole::Extend),
    ];
    let group = vec!["DP-1".to_owned(), "DP-2".to_owned()];
    let rect = tessera_primitives::Rect::new(10, 20, 100, 100);
    let plan = plan_group_render(
        &group,
        &outputs,
        |output| (output.connector == "DP-1").then(|| FrameDamage::Area(vec![rect])),
        |_| false,
        false,
        |_| false,
    );
    assert_eq!(
        plan.sources,
        vec![("DP-1".to_owned(), FrameDamage::Area(vec![rect]))]
    );
    assert!(plan.mirrors.is_empty());
}

#[test]
fn mirror_needing_initial_present_pulls_its_source_into_the_group_plan() {
    let outputs = vec![
        make_output("eDP-1", OutputRole::Extend),
        make_output(
            "HDMI-A-1",
            OutputRole::Mirror {
                source: "eDP-1".into(),
            },
        ),
    ];
    let group = vec!["eDP-1".to_owned(), "HDMI-A-1".to_owned()];
    let plan = plan_group_render(
        &group,
        &outputs,
        |_| None,
        |connector| connector == "HDMI-A-1",
        false,
        |_| false,
    );
    assert_eq!(plan.sources, vec![("eDP-1".to_owned(), FrameDamage::Full)]);
    assert_eq!(plan.mirrors, vec!["HDMI-A-1".to_owned()]);
}

#[test]
fn test_inv_arch_159_retained_output_completions_isolate_independent_outputs() {
    use std::os::fd::FromRawFd;

    let new_live_fd = || {
        let raw = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
        assert!(raw >= 0);
        unsafe { OwnedFd::from_raw_fd(raw) }
    };

    let mut retained = RetainedOutputCompletions::default();
    retained.record(
        Some(&["eDP-1"]),
        &CompletionFence::Live(new_live_fd()).into_read_completions(),
    );
    retained.record(
        Some(&["HDMI-A-1"]),
        &CompletionFence::Live(new_live_fd()).into_read_completions(),
    );

    // Clearing or overwriting eDP-1 (e.g. entering direct scanout on eDP-1)
    // must not disturb HDMI-A-1's retained fence.
    retained.record(Some(&["eDP-1"]), &[]);
    let edp_idle = retained.completion_for_idle(false, &["eDP-1".to_owned()]);
    assert!(edp_idle.is_empty());

    let hdmi_idle = retained.completion_for_idle(false, &["HDMI-A-1".to_owned()]);
    assert_eq!(hdmi_idle.len(), 1);
}

#[test]
fn test_inv_arch_160_mirror_cursor_only_update_skips_source_rerender_when_retained() {
    let outputs = vec![
        make_output("eDP-1", OutputRole::Extend),
        make_output(
            "HDMI-A-1",
            OutputRole::Mirror {
                source: "eDP-1".into(),
            },
        ),
    ];
    let group = vec!["eDP-1".to_owned(), "HDMI-A-1".to_owned()];

    // Source already retains its last presented frame: mirror updates its
    // cursor alone without forcing eDP-1 to re-render.
    let plan = plan_group_render(
        &group,
        &outputs,
        |_| None,
        |_| false,
        true,
        |src| src == "eDP-1",
    );
    assert!(plan.sources.is_empty());
    assert_eq!(plan.mirrors, vec!["HDMI-A-1".to_owned()]);

    // Without a retained source export (e.g. after VT resume), pull source.
    let fallback_plan = plan_group_render(&group, &outputs, |_| None, |_| false, true, |_| false);
    assert_eq!(
        fallback_plan.sources,
        vec![("eDP-1".to_owned(), FrameDamage::Full)]
    );
    assert_eq!(fallback_plan.mirrors, vec!["HDMI-A-1".to_owned()]);
}

#[test]
fn test_inv_arch_160_mirror_damage_projection_scales_and_localizes_with_margin() {
    // 3072x1920 (16:10) fitted into 3840x2160 (16:9): 3456x2160 at x=192.
    let src_rect = tessera_primitives::Rect::new(100, 200, 300, 150);
    let projected = project_source_damage_to_mirror(
        &FrameDamage::Area(vec![src_rect]),
        (3072, 1920),
        (192.0, 0.0, 3456.0, 2160.0),
        (3840, 2160),
    );
    let FrameDamage::Area(rects) = projected else {
        panic!("expected partial mirror damage, got {projected:?}");
    };
    assert_eq!(rects.len(), 1);
    let r = rects[0];
    // sx = 3456/3072 = 1.125, sy = 2160/1920 = 1.125
    // x0 = floor(192 + 112.5) - 2 = 302, x1 = ceil(192 + 450) + 2 = 644 -> w = 342
    // y0 = floor(225) - 2 = 223, y1 = ceil(393.75) + 2 = 396 -> h = 173
    assert_eq!(r, tessera_primitives::Rect::new(302, 223, 342, 173));

    // Cursor-only mirror damage covers only old + new cursor rects, never Full.
    let old_cursor = tessera_primitives::Rect::new(400, 400, 48, 48);
    let new_cursor = tessera_primitives::Rect::new(460, 420, 48, 48);
    let cursor_only = compute_mirror_damage(
        false,
        None,
        (3072, 1920),
        (192.0, 0.0, 3456.0, 2160.0),
        (3840, 2160),
        true,
        true,
        Some(old_cursor),
        Some(new_cursor),
    );
    let FrameDamage::Area(cursor_rects) = cursor_only else {
        panic!("expected localized mirror cursor damage, got {cursor_only:?}");
    };
    assert!(cursor_rects.iter().all(|rect| rect.size.w < 3840));
    assert!(cursor_rects.contains(&old_cursor));
    assert!(cursor_rects.contains(&new_cursor));
}

#[test]
fn cursor_only_mirror_check_ignores_non_mirror_output_targets() {
    let single = vec![make_output("eDP-1", OutputRole::Extend)];
    assert!(!super::presentation::has_active_mirror_target(
        &single,
        |_| true
    ));

    let extended = vec![
        make_output("eDP-1", OutputRole::Extend),
        make_output("HDMI-A-1", OutputRole::Extend),
    ];
    assert!(!super::presentation::has_active_mirror_target(
        &extended,
        |_| true
    ));

    let mirrored = vec![
        make_output("eDP-1", OutputRole::Extend),
        make_output(
            "HDMI-A-1",
            OutputRole::Mirror {
                source: "eDP-1".into(),
            },
        ),
    ];
    assert!(super::presentation::has_active_mirror_target(
        &mirrored,
        |_| true
    ));
    assert!(!super::presentation::has_active_mirror_target(
        &mirrored,
        |c| c == "eDP-1"
    ));
}

#[test]
fn transient_drm_and_gfx_errors_preserve_output_targets() {
    assert_eq!(
        classify_target_commit_error(&HostError::Drm(DrmError::Busy)),
        TargetCommitFailure::TransientBusy
    );
    assert_eq!(
        classify_target_commit_error(&HostError::Drm(DrmError::FlipTimeout)),
        TargetCommitFailure::TransientBusy
    );
    assert_eq!(
        classify_target_commit_error(&HostError::Drm(DrmError::CursorFallback)),
        TargetCommitFailure::CursorFallback
    );
    assert_eq!(
        classify_target_commit_error(&HostError::Drm(DrmError::Inactive)),
        TargetCommitFailure::ReconfiguredOrInactive
    );
    assert_eq!(
        classify_target_commit_error(&HostError::Drm(DrmError::Reconfigured)),
        TargetCommitFailure::ReconfiguredOrInactive
    );
    assert_eq!(
        classify_target_commit_error(&HostError::Drm(DrmError::ScanoutUnsupported)),
        TargetCommitFailure::Permanent
    );
    assert!(gfx_target_acquire_is_transient(&optics_gfx::Error(
        optics_gfx::sys::optics_gfx_result::OPTICS_GFX_ERROR_BUSY
    )));
    assert!(gfx_target_acquire_is_transient(&optics_gfx::Error(
        optics_gfx::sys::optics_gfx_result::OPTICS_GFX_ERROR_TIMEOUT
    )));
    assert!(!gfx_target_acquire_is_transient(&optics_gfx::Error(
        optics_gfx::sys::optics_gfx_result::OPTICS_GFX_ERROR_SURFACE_LOST
    )));
}

#[test]
fn offscreen_target_damage_ledger_tracks_initial_full_partial_and_invalidation() {
    const RING_DEPTH: usize = 3;
    let Ok(device) = optics_gfx::Device::new(true, &[], &[], RING_DEPTH as u32) else {
        return;
    };
    let size = (64, 64);
    let surface = optics_gfx::Surface::offscreen(&device, size.0, size.1).unwrap();
    let mut canvas = optics_gfx::Canvas::new(&surface).unwrap();

    // Frame 1 (initial Full): must report Full repaint scope.
    {
        let mut frame = surface
            .begin_frame_timeout_with_damage(TEST_ACQUIRE_TIMEOUT_NS, &optics_gfx::Damage::Full)
            .unwrap();
        let repaint = FrameDamage::from_gfx_damage(frame.repaint_scope().unwrap());
        assert_eq!(repaint, FrameDamage::Full);
        let session =
            begin_opaque_frame(&mut canvas, &mut frame, optics_gfx::rgba(0, 0, 0, 255)).unwrap();
        session.end().unwrap();
        frame.submit().unwrap().present().unwrap();
    }

    // Remaining uninitialized slots receive partial current-frame damage;
    // gfx automatically forces Full repaint on each slot's first use while
    // recording only the partial damage in the epoch ledger.
    let rect = tessera_primitives::Rect::new(8, 12, 16, 16);
    let local = FrameDamage::Area(vec![rect]);
    for _ in 1..RING_DEPTH {
        let mut frame = surface
            .begin_frame_timeout_with_damage(TEST_ACQUIRE_TIMEOUT_NS, &local.to_gfx_damage())
            .unwrap();
        let repaint = FrameDamage::from_gfx_damage(frame.repaint_scope().unwrap());
        assert_eq!(repaint, FrameDamage::Full);
        let session =
            begin_opaque_frame(&mut canvas, &mut frame, optics_gfx::rgba(0, 0, 0, 255)).unwrap();
        session.end().unwrap();
        frame.submit().unwrap().present().unwrap();
    }

    // Now every slot has been rendered at least once and every intervening
    // epoch after slot 0 was partial: reusing slot 0 must yield a scoped
    // Area repaint, NOT Full.
    let mut frame = surface
        .begin_frame_timeout_with_damage(TEST_ACQUIRE_TIMEOUT_NS, &local.to_gfx_damage())
        .unwrap();
    let repaint = FrameDamage::from_gfx_damage(frame.repaint_scope().unwrap());
    assert!(
        matches!(repaint, FrameDamage::Area(ref rects) if !rects.is_empty()),
        "expected scoped repaint area on primed offscreen target, got {repaint:?}"
    );
    let areas = frame_damage_scope(&repaint, size);
    let session = canvas
        .begin_session(
            &mut frame,
            optics_gfx::CanvasPassOptions {
                clear: Some(optics_gfx::rgba(10, 20, 30, 255)),
                damage: areas,
            },
        )
        .unwrap();
    session.end().unwrap();
    frame.submit().unwrap().present().unwrap();

    // Invalidating damage (VT resume / scanout exit / cursor fallback)
    // must force a Full repaint on the next acquire.
    surface.invalidate_damage();
    let mut frame = surface
        .begin_frame_timeout_with_damage(TEST_ACQUIRE_TIMEOUT_NS, &local.to_gfx_damage())
        .unwrap();
    let repaint = FrameDamage::from_gfx_damage(frame.repaint_scope().unwrap());
    assert_eq!(repaint, FrameDamage::Full);
    let session =
        begin_opaque_frame(&mut canvas, &mut frame, optics_gfx::rgba(0, 0, 0, 255)).unwrap();
    session.end().unwrap();
    frame.submit().unwrap().present().unwrap();
}

#[test]
fn prepared_slots_preserve_the_background_outside_first_scene_damage() {
    let device = optics_gfx::Device::new(true, &[], &[], 3).unwrap();
    let surface = optics_gfx::Surface::offscreen_readback(&device, 64, 64).unwrap();
    let mut canvas = optics_gfx::Canvas::new(&surface).unwrap();
    super::super::output_target::prepare_output_slots(
        &surface,
        &mut canvas,
        optics_gfx::rgba(255, 0, 0, 255),
        false,
        |_| {},
    )
    .unwrap();
    let mut slots = std::collections::BTreeSet::new();
    let local = FrameDamage::Area(vec![tessera_primitives::Rect::new(2, 2, 1, 1)]);
    for _ in 0..surface.info().image_count {
        let mut frame = surface
            .begin_frame_with_damage(&local.to_gfx_damage())
            .unwrap();
        assert!(slots.insert(frame.index()));
        assert!(matches!(
            frame.repaint_scope().unwrap(),
            optics_gfx::Damage::Area(_)
        ));
        let scope = frame_damage_scope(&local, (64, 64));
        canvas
            .begin_session(
                &mut frame,
                optics_gfx::CanvasPassOptions {
                    clear: Some(optics_gfx::rgba(0, 0, 255, 255)),
                    damage: scope,
                },
            )
            .unwrap()
            .end()
            .unwrap();
        frame.submit().unwrap().present().unwrap();
        let mut rgba = vec![0; 64 * 64 * 4];
        surface.read_pixels(&mut rgba).unwrap();
        let blue = (2 * 64 + 2) * 4;
        assert!(rgba[0] >= 253 && rgba[2] <= 2);
        assert!(rgba[blue] <= 2 && rgba[blue + 2] >= 253);
    }
    assert_eq!(slots.len(), 3);
}

#[test]
fn disjoint_damage_updates_both_regions_and_preserves_untouched_gap() {
    let device = optics_gfx::Device::new(true, &[], &[], 3).unwrap();
    let surface = optics_gfx::Surface::offscreen_readback(&device, 128, 128).unwrap();
    let mut canvas = optics_gfx::Canvas::new(&surface).unwrap();
    super::super::output_target::prepare_output_slots(
        &surface,
        &mut canvas,
        optics_gfx::rgba(0, 255, 0, 255),
        false,
        |_| {},
    )
    .unwrap();

    // Two separated dirty regions (centered window + bottom dock) whose
    // bounding box spans an untouched middle band.
    let window_rect = tessera_primitives::Rect::new(32, 8, 64, 16);
    let dock_rect = tessera_primitives::Rect::new(32, 104, 64, 16);
    let local = FrameDamage::from_rects(vec![window_rect, dock_rect]);
    assert_eq!(gpu_timing::damage_shape(&local, 128 * 128), (2, 64 * 112));

    let mut frame = surface
        .begin_frame_with_damage(&local.to_gfx_damage())
        .unwrap();
    let repaint = FrameDamage::from_gfx_damage(frame.repaint_scope().unwrap());
    let scope = frame_damage_scope(&repaint, (128, 128));
    let mut wallpaper = None;
    let session = super::super::presentation::begin_desktop_output(
        &mut canvas,
        &device,
        &mut frame,
        &mut wallpaper,
        (128, 128),
        1.0,
        optics_gfx::rgba(0, 0, 0, 255),
        scope,
        false,
        false,
    )
    .unwrap();
    // Draw a full-output semi-transparent fill across the whole surface,
    // matching how an output-covering wallpaper straddles disjoint regions.
    session.fill_rect(0.0, 0.0, 128.0, 128.0, optics_gfx::rgba(0, 0, 255, 128));
    session.end().unwrap();
    frame.submit().unwrap().present().unwrap();

    let mut rgba = vec![0; 128 * 128 * 4];
    surface.read_pixels(&mut rgba).unwrap();
    let px = |x: usize, y: usize| {
        let idx = (y * 128 + x) * 4;
        (rgba[idx], rgba[idx + 1], rgba[idx + 2], rgba[idx + 3])
    };
    let top = px(64, 16);
    let gap = px(64, 64);
    let bottom = px(64, 112);
    assert!(
        top.0 <= 3 && top.1 <= 3 && (160..=210).contains(&top.2) && top.3 >= 250,
        "window region should be cleared and single-blended, got {top:?}"
    );
    assert!(
        bottom.0 <= 3 && bottom.1 <= 3 && bottom.2.abs_diff(top.2) <= 2 && bottom.3 >= 250,
        "dock region should match window region, got {bottom:?} vs {top:?}"
    );
    assert!(
        gap.0 <= 3 && gap.1 >= 252 && gap.2 <= 3 && gap.3 >= 250,
        "untouched gap between window and dock must stay green, got {gap:?}"
    );
}

#[test]
fn abandoned_target_submission_preserves_ring_slot_on_kms_rejection() {
    let Ok(device) = optics_gfx::Device::new(true, &[], &[], 0) else {
        return;
    };
    let surface = optics_gfx::Surface::offscreen(&device, 64, 64).unwrap();
    let mut canvas = optics_gfx::Canvas::new(&surface).unwrap();

    let mut frame = surface
        .begin_frame_timeout_with_damage(TEST_ACQUIRE_TIMEOUT_NS, &optics_gfx::Damage::Full)
        .unwrap();
    let slot_before = frame.index();
    let session =
        begin_opaque_frame(&mut canvas, &mut frame, optics_gfx::rgba(0, 0, 0, 255)).unwrap();
    session.end().unwrap();
    // Simulate KMS rejecting present_render_targets(Busy): drop without
    // calling present(), so the ring slot must not advance.
    let submitted = frame.submit().unwrap();
    drop(submitted);

    let mut retry_frame = surface
        .begin_frame_timeout_with_damage(TEST_ACQUIRE_TIMEOUT_NS, &optics_gfx::Damage::Full)
        .unwrap();
    assert_eq!(
        retry_frame.index(),
        slot_before,
        "abandoned submission must reuse the same ring slot on retry"
    );
    let session = begin_opaque_frame(
        &mut canvas,
        &mut retry_frame,
        optics_gfx::rgba(0, 0, 0, 255),
    )
    .unwrap();
    session.end().unwrap();
    retry_frame.submit().unwrap().present().unwrap();
}

#[test]
fn test_inv_arch_169_rotated_target_damage_matches_the_output_mapping() {
    use tessera_primitives::{Rect, Transform};
    for transform in [
        Transform::Rotate90,
        Transform::Rotate180,
        Transform::Rotate270,
        Transform::FlipRotate90,
    ] {
        let geometry = tessera_desktop::output::OutputGeometry {
            mode: tessera_desktop::output::OutputMode {
                width: 2560,
                height: 1440,
                refresh_mhz: 60_000,
            },
            scale: tessera_desktop::output::Scale::IDENTITY,
            transform,
            logical_origin: tessera_primitives::Point::default(),
            logical_size_override: None,
        };
        let info = tessera_desktop::output::OutputInfo {
            connector: "DP-1".into(),
            geometry,
            kind: tessera_desktop::output::OutputKind::External,
            available_modes: Vec::new(),
            color_caps: tessera_primitives::edid::EdidColorCapabilities::default(),
            role: tessera_desktop::output::OutputRole::Extend,
            role_source: tessera_desktop::output::OutputRoleSource::Auto,
            vrr: Default::default(),
            scanout_device: Default::default(),
        };
        let upright = drawing_size(&info, (2560, 1440));
        assert_eq!(
            upright,
            if transform.swap_axes() {
                (1440, 2560)
            } else {
                (2560, 1440)
            }
        );
        // Upright drawing-space damage rotates to exactly the framebuffer
        // rect the shared output mapping produces for the same pixels.
        let rect = Rect::new(100, 300, 50, 20);
        let rotated = rotate_frame_damage(&FrameDamage::Area(vec![rect]), transform, (2560, 1440));
        assert_eq!(
            rotated,
            FrameDamage::Area(vec![geometry.logical_rect_to_physical(rect).unwrap()]),
            "{transform:?}"
        );
        assert_eq!(
            rotate_frame_damage(&FrameDamage::Full, transform, (2560, 1440)),
            FrameDamage::Full
        );
    }
}

#[test]
fn test_inv_arch_170_union_srgb_blit_into_hdr_target_encodes_pq_at_output_white() {
    let Ok(device) = optics_gfx::Device::new(true, &[], &[], 0) else {
        return;
    };
    let render_sdr_white_into_hdr = |sdr_white_nits: f32| -> [u8; 4] {
        let surface = optics_gfx::Surface::offscreen_with_color_options(
            &device,
            8,
            8,
            optics_gfx::SurfaceColorOptions {
                color_spaces: &[optics_gfx::ColorSpace::BT2020_PQ],
                hdr: Some(optics_gfx::SurfaceHdr {
                    sdr_white_nits,
                    metadata: None,
                }),
                ..Default::default()
            },
        )
        .expect("HDR offscreen surface");
        assert_eq!(surface.info().format, optics_gfx::Format::Rgb10a2Unorm);
        let mut canvas = optics_gfx::Canvas::new(&surface).expect("HDR canvas");
        // Floor-SDR white union image tagged sRGB, matching TargetImportCache.
        let pixels = vec![255u8; 8 * 8 * 4];
        let image = optics_gfx::Image::from_bytes_with_color_space(
            &device,
            8,
            8,
            optics_gfx::Format::Rgba8Unorm,
            &pixels,
            optics_gfx::ImageColorSpace {
                space: Some(optics_gfx::ColorSpace::SRGB),
                icc: None,
            },
        )
        .expect("sRGB union image");
        let mut frame = surface
            .begin_frame_timeout_with_damage(TEST_ACQUIRE_TIMEOUT_NS, &optics_gfx::Damage::Full)
            .expect("begin HDR frame");
        let session = canvas
            .begin_session(
                &mut frame,
                optics_gfx::CanvasPassOptions {
                    clear: Some(optics_gfx::rgba(0, 0, 0, 255)),
                    damage: Vec::new(),
                },
            )
            .expect("begin HDR session");
        session.draw_image_with(
            &image,
            (0.0, 0.0, 8.0, 8.0),
            &optics_gfx::ImageDrawOpts {
                opaque_only: true,
                ..Default::default()
            },
        );
        session.end().expect("end HDR session");
        frame
            .submit()
            .expect("submit HDR frame")
            .present()
            .expect("present HDR frame");
        let mut readback = vec![0u8; 8 * 8 * 4];
        surface
            .read_pixels(&mut readback)
            .expect("read back HDR pixels");
        [readback[0], readback[1], readback[2], readback[3]]
    };

    let p203 = render_sdr_white_into_hdr(203.0);
    let p350 = render_sdr_white_into_hdr(350.0);
    // `read_pixels` unpacks RGB10A2 to RGBA8:
    // ST 2084 PQ(203/10000) ≈ 0.5807 (~148/255); PQ(350/10000) ≈ 0.6426 (~164/255).
    // Verify conversion occurred (nowhere near 255 raw passthrough) and
    // responds to per-output sdr_white_nits while staying neutral D65 white.
    assert!(
        (138..=158).contains(&p203[0])
            && (138..=158).contains(&p203[1])
            && (138..=158).contains(&p203[2])
            && p203[3] == 255,
        "expected PQ-encoded 203-nit white (~148/255), got {p203:?}"
    );
    assert!(
        (154..=174).contains(&p350[0])
            && (154..=174).contains(&p350[1])
            && (154..=174).contains(&p350[2])
            && p350[3] == 255,
        "expected PQ-encoded 350-nit white (~164/255), got {p350:?}"
    );
    assert!(
        p350[0] > p203[0] + 8,
        "350 nits ({p350:?}) must exceed 203 nits ({p203:?})"
    );
}

#[test]
fn acquired_target_reports_its_physical_delta_and_actual_canvas_scope() {
    use tessera_primitives::{Rect, Transform};
    let startup = [Rect::new(2, 4, 16, 12)];
    let delta = scanout_damage(
        &FrameDamage::Full,
        Transform::Normal,
        (1280, 720),
        2.0,
        Some(&startup),
    );
    assert_eq!(*delta, FrameDamage::Area(vec![Rect::new(4, 8, 32, 24)]));
    let rotated = scanout_damage(&delta, Transform::Rotate90, (720, 1280), 2.0, None);
    assert_eq!(
        *rotated,
        FrameDamage::Area(vec![Rect::new(8, 1244, 24, 32)])
    );
    assert_eq!(
        FrameDamage::for_canvas_repaint(rotated.to_gfx_damage()),
        *rotated
    );
    assert_eq!(
        FrameDamage::for_canvas_repaint(optics_gfx::Damage::None),
        FrameDamage::Full
    );
    assert_eq!(
        FrameDamage::from_gfx_damage(optics_gfx::Damage::None),
        FrameDamage::None
    );
}
