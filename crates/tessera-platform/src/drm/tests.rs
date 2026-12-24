use super::*;

fn fake_overlay_plane(
    alpha: bool,
    zpos: bool,
    in_fence_fd: bool,
    damage_clips: bool,
) -> AuxPlaneCapabilities {
    let raw = |value| std::num::NonZeroU32::new(value).expect("non-zero test handle");
    AuxPlaneCapabilities {
        handle: plane::Handle::from(raw(30)),
        possible_crtcs: Vec::new(),
        formats: Vec::new(),
        zpos: zpos.then_some((1, 4)),
        alpha,
        in_fence_fd,
        fb_damage_clips: damage_clips,
        yuv_color: None,
        props: AuxPlaneProperties {
            fb_id: property::Handle::from(raw(31)),
            crtc_id: property::Handle::from(raw(32)),
            src_x: property::Handle::from(raw(33)),
            src_y: property::Handle::from(raw(34)),
            src_w: property::Handle::from(raw(35)),
            src_h: property::Handle::from(raw(36)),
            crtc_x: property::Handle::from(raw(37)),
            crtc_y: property::Handle::from(raw(38)),
            crtc_w: property::Handle::from(raw(39)),
            crtc_h: property::Handle::from(raw(40)),
            alpha: alpha.then(|| property::Handle::from(raw(41))),
            zpos: zpos.then(|| property::Handle::from(raw(42))),
            in_fence_fd: in_fence_fd.then(|| property::Handle::from(raw(43))),
            fb_damage_clips: damage_clips.then(|| property::Handle::from(raw(44))),
        },
    }
}

#[test]
fn overlay_plane_request_carries_full_geometry_and_optional_properties() {
    let raw = |value| std::num::NonZeroU32::new(value).expect("non-zero test handle");
    let framebuffer = control::framebuffer::Handle::from(raw(20));
    let crtc = crtc::Handle::from(raw(21));
    let fence: OwnedFd = std::fs::File::open("/dev/null").unwrap().into();
    let values = overlay_plane_request(
        &fake_overlay_plane(true, true, true, true),
        framebuffer,
        crtc,
        tessera_primitives::ScanoutSource::full(640, 480),
        tessera_primitives::Rect::new(100, 50, 640, 480),
        Some(2),
        Some(&fence),
        None,
    );
    assert_eq!(values.framebuffer, framebuffer);
    assert_eq!(values.crtc, crtc);
    assert_eq!(values.src, (0, 0, 640 << 16, 480 << 16));
    assert_eq!(values.dst, (100, 50, 640, 480));
    assert_eq!(values.alpha, Some(0xffff));
    assert_eq!(values.zpos, Some(2));
    assert!(values.in_fence_fd.is_some());
}

#[test]
fn overlay_plane_request_supported_rejects_unsupported_zpos_fence_and_geometry() {
    let fence: OwnedFd = std::fs::File::open("/dev/null").unwrap().into();
    assert!(!overlay_plane_request_supported(
        &fake_overlay_plane(false, false, false, false),
        tessera_primitives::ScanoutSource::full(640, 480),
        tessera_primitives::Rect::new(0, 0, 640, 480),
        Some(2),
        None,
    ));
    assert!(!overlay_plane_request_supported(
        &fake_overlay_plane(false, false, false, false),
        tessera_primitives::ScanoutSource::full(640, 480),
        tessera_primitives::Rect::new(0, 0, 640, 480),
        None,
        Some(&fence),
    ));
    assert!(!overlay_plane_request_supported(
        &fake_overlay_plane(false, false, false, false),
        tessera_primitives::ScanoutSource {
            w: 0,
            ..tessera_primitives::ScanoutSource::full(640, 480)
        },
        tessera_primitives::Rect::new(0, 0, 640, 480),
        None,
        None,
    ));
    assert!(overlay_plane_request_supported(
        &fake_overlay_plane(true, true, true, true),
        tessera_primitives::ScanoutSource::full(640, 480),
        tessera_primitives::Rect::new(0, 0, 640, 480),
        Some(2),
        Some(&fence),
    ));
}

#[test]
fn test_inv_arch_163_overlay_request_programs_cropped_source_onto_scaled_target() {
    // A 1920x1080 buffer cropped to its centre 1280x720 and scanned out into
    // a 640x360 rect: SRC carries the 16.16 crop, CRTC the destination.
    let raw = |value| std::num::NonZeroU32::new(value).expect("non-zero test handle");
    let source = tessera_primitives::ScanoutSource {
        x: 320 << 16,
        y: 180 << 16,
        w: 1280 << 16,
        h: 720 << 16,
    };
    let values = overlay_plane_request(
        &fake_overlay_plane(true, false, false, false),
        control::framebuffer::Handle::from(raw(20)),
        crtc::Handle::from(raw(21)),
        source,
        tessera_primitives::Rect::new(40, 30, 640, 360),
        None,
        None,
        None,
    );
    assert_eq!(values.src, (320 << 16, 180 << 16, 1280 << 16, 720 << 16));
    assert_eq!(values.dst, (40, 30, 640, 360));
}

#[test]
fn wheel_scaling_keeps_value120_and_steps_consistent() {
    // Neutral factor: one full detent unchanged.
    let neutral = scaled_wheel_value(120, 1.0);
    assert_eq!(neutral.value, Some(10.0));
    assert_eq!(neutral.discrete, Some(1));
    assert_eq!(neutral.value120, Some(120));
    // Double speed doubles every representation.
    let doubled = scaled_wheel_value(120, 2.0);
    assert_eq!(doubled.value, Some(20.0));
    assert_eq!(doubled.discrete, Some(2));
    assert_eq!(doubled.value120, Some(240));
    // Half a detent doubled becomes exactly one detent.
    let fraction = scaled_wheel_value(60, 2.0);
    assert_eq!(fraction.discrete, Some(1));
    assert_eq!(fraction.value120, Some(120));
    // A click slowed below one detent still steps once for legacy v5–7
    // clients while the continuous value carries the fraction.
    let slow = scaled_wheel_value(120, 0.5);
    assert_eq!(slow.value, Some(5.0));
    assert_eq!(slow.discrete, Some(1));
    assert_eq!(slow.value120, Some(60));
    // High-resolution fractions carry no whole step at neutral speed so
    // legacy clients do not see one full click per fraction.
    let fraction = scaled_wheel_value(30, 1.0);
    assert_eq!(fraction.discrete, None);
    assert_eq!(fraction.value120, Some(30));
    // A fraction scaled below the reporting floor (rounds to zero 120ths)
    // is suppressed entirely.
    assert_eq!(scaled_wheel_value(10, 0.04), PointerAxis::default());
    // A negative factor inverts direction (defensive; the UI range is
    // positive).
    let inverted = scaled_wheel_value(120, -1.0);
    assert_eq!(inverted.value, Some(-10.0));
    assert_eq!(inverted.discrete, Some(-1));
    assert_eq!(inverted.value120, Some(-120));
}

#[test]
fn test_inv_arch_122_primary_source_and_lifetime_are_one_contract() {
    assert!(
        PrimaryScanoutOwnership::TransientCompositor.matches_source(PrimaryPlaneSource::Composited)
    );
    assert!(
        !PrimaryScanoutOwnership::TransientCompositor
            .matches_source(PrimaryPlaneSource::DirectClient)
    );
    assert!(
        PrimaryScanoutOwnership::TransientClient.matches_source(PrimaryPlaneSource::DirectClient)
    );
    assert!(
        !PrimaryScanoutOwnership::TransientClient.matches_source(PrimaryPlaneSource::Composited)
    );
}

#[test]
fn test_inv_arch_135_overlay_requires_composited_primary() {
    assert!(overlay_source_supported(PrimaryPlaneSource::Composited));
    assert!(!overlay_source_supported(PrimaryPlaneSource::DirectClient));
}

/// [INV-ARCH-70]: a cached client direct-scanout import must satisfy the
/// same primary-plane source contract as the uncached transient form, so a
/// cache hit can never be paired with a composited frame (and vice versa).
#[test]
fn cached_client_ownership_is_direct_client_only() {
    let cached = PrimaryScanoutOwnership::CachedClient(ClientFbKey {
        identity: DmabufIdentity {
            device: 1,
            inode: 2,
        },
        width: 4,
        height: 4,
        stride: 16,
        offset: 0,
        extra_layout: [(0, 0); 3],
        fourcc: 0,
        modifier: 0,
    });
    assert!(cached.matches_source(PrimaryPlaneSource::DirectClient));
    assert!(!cached.matches_source(PrimaryPlaneSource::Composited));
}

#[test]
fn damage_clip_intersects_output_rect() {
    use tessera_primitives::Rect;
    // Unknown damage covers the whole output.
    assert_eq!(
        damage_clip_for_output(None, 1920, 0, 1920, 1080),
        vec![[1920, 0, 3840, 1080]]
    );
    // A box spanning both outputs of a side-by-side desktop clips to each.
    let damage_rects = [Rect::new(1900, 100, 100, 200)];
    let damage = Some(&damage_rects[..]);
    assert_eq!(
        damage_clip_for_output(damage, 0, 0, 1920, 1080),
        vec![[1900, 100, 1920, 300]]
    );
    assert_eq!(
        damage_clip_for_output(damage, 1920, 0, 1920, 1080),
        vec![[1920, 100, 2000, 300]]
    );
    // Disjoint damage leaves the output untouched.
    let other_rects = [Rect::new(0, 0, 100, 100)];
    let other = Some(&other_rects[..]);
    assert_eq!(
        damage_clip_for_output(other, 1920, 0, 1920, 1080),
        Vec::<[i32; 4]>::new()
    );
    // Damage fully outside the framebuffer on the negative side.
    let negative_rects = [Rect::new(-50, -50, 40, 40)];
    let negative = Some(&negative_rects[..]);
    assert_eq!(
        damage_clip_for_output(negative, 0, 0, 1920, 1080),
        Vec::<[i32; 4]>::new()
    );
    // Disjoint dirty regions are preserved as separate clips.
    let disjoint_rects = [Rect::new(10, 10, 5, 5), Rect::new(500, 400, 8, 8)];
    let disjoint = Some(&disjoint_rects[..]);
    assert_eq!(
        damage_clip_for_output(disjoint, 0, 0, 1920, 1080),
        vec![[10, 10, 15, 15], [500, 400, 508, 408]]
    );
}

#[test]
fn cursor_plane_rect_clips_hotspot_and_output_boundaries() {
    assert_eq!(
        cursor_plane_rect((100, 80), (4, 6), (24, 24), (0, 0), (1920, 1080)),
        Some(CursorPlaneRect {
            src: (0, 0, 24, 24),
            dst: (96, 74, 24, 24),
        })
    );
    // Hotspot near the top-left keeps the full source and lets KMS clip a
    // negative destination, as cursor planes conventionally require.
    assert_eq!(
        cursor_plane_rect((2, 3), (6, 7), (24, 24), (0, 0), (1920, 1080)),
        Some(CursorPlaneRect {
            src: (0, 0, 24, 24),
            dst: (-4, -4, 24, 24),
        })
    );
    // The same sprite can be committed to two cursor planes while it
    // straddles side-by-side outputs.
    assert_eq!(
        cursor_plane_rect((1920, 100), (12, 12), (24, 24), (0, 0), (1920, 1080)),
        Some(CursorPlaneRect {
            src: (0, 0, 24, 24),
            dst: (1908, 88, 24, 24),
        })
    );
    assert_eq!(
        cursor_plane_rect((1920, 100), (12, 12), (24, 24), (1920, 0), (1920, 1080),),
        Some(CursorPlaneRect {
            src: (0, 0, 24, 24),
            dst: (-12, 88, 24, 24),
        })
    );
}

#[test]
fn pump_deadline_expires_only_when_reached() {
    let now = std::time::Instant::now();
    assert!(!deadline_passed(None));
    assert!(!deadline_passed(Some(now + Duration::from_secs(60))));
    assert!(deadline_passed(Some(now)));
}

#[test]
fn busy_nonblocking_commit_is_a_transient_frame_skip() {
    let error = std::io::Error::from_raw_os_error(libc::EBUSY);
    assert!(commit_error_is_transient(&error));
    assert!(matches!(commit_error(error), DrmError::Busy));
}

#[test]
fn a_denied_commit_is_an_inactive_session_not_a_fatal_error() {
    let error = std::io::Error::from_raw_os_error(libc::EACCES);
    assert!(commit_error_is_transient(&error));
    assert!(matches!(commit_error(error), DrmError::Inactive));
}

/// A VT switch revokes master before the seat says so (ADR-0281). The first
/// rejected commit demotes the session, a retry while demoted must not report
/// again (the retry site is per frame), and the seat's re-open is the only
/// thing that restores it.
#[test]
fn a_rejected_commit_demotes_the_session_until_the_seat_regrants_it() {
    let master = MasterOwnership::default();
    assert!(!master.is_lost());
    assert!(master.rejected(), "the first rejection is the losing edge");
    assert!(master.is_lost());
    assert!(
        !master.rejected(),
        "a retry while masterless is not a new edge and must stay quiet"
    );
    assert!(master.is_lost(), "a quiet retry never restores ownership");
    assert!(master.granted(), "the re-open is the recovering edge");
    assert!(!master.is_lost());
    assert!(!master.granted(), "a second grant is not an edge");
}

#[test]
fn card_candidates_honor_explicit_override() {
    assert_eq!(
        candidate_cards_with_override(Some("/dev/dri/card-test".into())),
        vec![PathBuf::from("/dev/dri/card-test")]
    );
}

#[test]
fn imported_buffer_exposes_single_xrgb_plane() {
    let buffer = ImportedBuffer {
        size: (1920, 1080),
        stride: 7680,
        modifier: DrmModifier::Linear,
        format: DrmFourcc::Xrgb8888,
        offset: 0,
        gem: BufferHandle::from(std::num::NonZeroU32::new(1).unwrap()),
        extra_planes: [None; 3],
    };
    assert_eq!(buffer.size(), (1920, 1080));

    let y_gem = BufferHandle::from(std::num::NonZeroU32::new(10).unwrap());
    let uv_gem = BufferHandle::from(std::num::NonZeroU32::new(11).unwrap());
    let nv12 = ImportedBuffer {
        size: (1920, 1080),
        stride: 1920,
        modifier: DrmModifier::Linear,
        format: DrmFourcc::Nv12,
        offset: 0,
        gem: y_gem,
        extra_planes: [Some((uv_gem, 1920, 1920 * 1080)), None, None],
    };
    assert_eq!(nv12.pitches(), [1920, 1920, 0, 0]);
    assert_eq!(nv12.offsets(), [0, 1920 * 1080, 0, 0]);
    assert_eq!(nv12.handles(), [Some(y_gem), Some(uv_gem), None, None]);
    assert_eq!(buffer.format(), DrmFourcc::Xrgb8888);
    assert_eq!(buffer.pitches(), [7680, 0, 0, 0]);
    assert_eq!(buffer.offsets(), [0; 4]);
    assert_eq!(buffer.modifier(), Some(DrmModifier::Linear));
}

#[test]
fn parses_in_formats_modifier_bitsets() {
    // Header + two fourcc values + one aligned modifier record.
    let mut blob = vec![0_u8; 56];
    blob[8..12].copy_from_slice(&2_u32.to_ne_bytes());
    blob[12..16].copy_from_slice(&24_u32.to_ne_bytes());
    blob[16..20].copy_from_slice(&1_u32.to_ne_bytes());
    blob[20..24].copy_from_slice(&32_u32.to_ne_bytes());
    blob[24..28].copy_from_slice(&(DrmFourcc::Argb8888 as u32).to_ne_bytes());
    blob[28..32].copy_from_slice(&(DrmFourcc::Xrgb8888 as u32).to_ne_bytes());
    blob[32..40].copy_from_slice(&0b10_u64.to_ne_bytes());
    blob[40..44].copy_from_slice(&0_u32.to_ne_bytes());
    blob[48..56].copy_from_slice(&0x1234_u64.to_ne_bytes());

    assert_eq!(
        parse_format_modifiers(&blob, DrmFourcc::Xrgb8888 as u32).unwrap(),
        vec![0x1234]
    );
    assert!(
        parse_format_modifiers(&blob, DrmFourcc::Argb8888 as u32)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn native_modifier_precedes_linear_fallback() {
    // Preserve deterministic preference even when the kernel blob lists
    // LINEAR first: output composition should use a GPU-native tiled
    // layout whenever the primary plane and Vulkan both accept it.
    let mut blob = vec![0_u8; 80];
    blob[8..12].copy_from_slice(&1_u32.to_ne_bytes());
    blob[12..16].copy_from_slice(&24_u32.to_ne_bytes());
    blob[16..20].copy_from_slice(&2_u32.to_ne_bytes());
    blob[20..24].copy_from_slice(&32_u32.to_ne_bytes());
    blob[24..28].copy_from_slice(&(DrmFourcc::Xrgb8888 as u32).to_ne_bytes());

    let linear = u64::from(DrmModifier::Linear);
    let tiled = u64::from(DrmModifier::I915_x_tiled);
    for (base, modifier) in [(32, linear), (56, tiled)] {
        blob[base..base + 8].copy_from_slice(&1_u64.to_ne_bytes());
        blob[base + 8..base + 12].copy_from_slice(&0_u32.to_ne_bytes());
        blob[base + 16..base + 24].copy_from_slice(&modifier.to_ne_bytes());
    }

    assert_eq!(
        parse_format_modifiers(&blob, DrmFourcc::Xrgb8888 as u32).unwrap(),
        vec![tiled, linear]
    );
}

#[test]
fn rejects_out_of_bounds_in_formats_blob() {
    let mut blob = vec![0_u8; 24];
    blob[8..12].copy_from_slice(&u32::MAX.to_ne_bytes());
    blob[12..16].copy_from_slice(&24_u32.to_ne_bytes());
    assert!(parse_format_modifiers(&blob, DrmFourcc::Xrgb8888 as u32).is_err());
}

#[test]
fn mirror_layout_excludes_width_and_scans_the_source_slice() {
    let inputs = [
        super::output::PlacementInput {
            name: "eDP-1",
            size: (1920, 1080),
            mirror: None,
        },
        super::output::PlacementInput {
            name: "HDMI-A-1",
            size: (1280, 720),
            mirror: Some("eDP-1"),
        },
        super::output::PlacementInput {
            name: "DP-1",
            size: (2560, 1440),
            mirror: None,
        },
    ];
    let (layout, width, height) = super::output::layout_outputs(&inputs).unwrap();
    assert_eq!(layout["eDP-1"], (0, (1920, 1080)));
    assert_eq!(layout["DP-1"], (1920, (2560, 1440)));
    assert_eq!(
        layout["HDMI-A-1"],
        (0, (1920, 1080)),
        "the mirror scans its source rectangle, not its own mode"
    );
    assert_eq!(width, 4480, "only extended outputs consume union width");
    assert_eq!(height, 1440);
}

#[test]
fn mirror_destination_preserves_aspect_with_centered_bars() {
    assert_eq!(
        super::output::fitted_destination((1920, 1080), (1920, 1080)),
        (0, 0, 1920, 1080)
    );
    // 16:10 source on a 16:9 target: pillarbox 1728x1080 centered at x=96.
    assert_eq!(
        super::output::fitted_destination((1920, 1080), (1920, 1200)),
        (96, 0, 1728, 1080)
    );
    // A zero-sized mode/source degrades to the full mode rather than dividing
    // by zero.
    assert_eq!(
        super::output::fitted_destination((0, 0), (1920, 1080)),
        (0, 0, 1, 1)
    );
}

#[test]
fn output_assignment_backtracks_and_intersects_modifiers() {
    let raw = |value| std::num::NonZeroU32::new(value).unwrap();
    // Mode is a transparent kernel modeinfo value and assignment never
    // reads it; all-zero modeinfo is valid test storage.
    let mode: Mode = unsafe { std::mem::zeroed() };
    let candidates = vec![
        OutputCandidate {
            connector: connector::Handle::from(raw(1)),
            name: "A".into(),
            mode,
            physical_size_mm: None,
            ppi: None,
            kind: OutputKind::External,
            scale: Scale::IDENTITY,
            choices: vec![
                OutputChoice {
                    crtc: crtc::Handle::from(raw(10)),
                    plane: plane::Handle::from(raw(20)),
                    modifiers: vec![0, 7],
                },
                OutputChoice {
                    crtc: crtc::Handle::from(raw(11)),
                    plane: plane::Handle::from(raw(21)),
                    modifiers: vec![0],
                },
            ],
            preferred_crtc: None,
            preferred_plane: None,
            available_modes: Vec::new(),
            color_caps: tessera_primitives::edid::EdidColorCapabilities::default(),
            role: tessera_desktop::output::OutputRole::Extend,
            role_source: tessera_desktop::output::OutputRoleSource::Auto,
        },
        OutputCandidate {
            connector: connector::Handle::from(raw(2)),
            name: "B".into(),
            mode,
            physical_size_mm: None,
            ppi: None,
            kind: OutputKind::External,
            scale: Scale::IDENTITY,
            choices: vec![OutputChoice {
                crtc: crtc::Handle::from(raw(10)),
                plane: plane::Handle::from(raw(20)),
                modifiers: vec![0, 9],
            }],
            preferred_crtc: None,
            preferred_plane: None,
            available_modes: Vec::new(),
            color_caps: tessera_primitives::edid::EdidColorCapabilities::default(),
            role: tessera_desktop::output::OutputRole::Extend,
            role_source: tessera_desktop::output::OutputRoleSource::Auto,
        },
    ];

    let (selected, modifiers) = assign_outputs(&candidates).unwrap();
    assert_eq!(selected[0].crtc, crtc::Handle::from(raw(11)));
    assert_eq!(selected[1].crtc, crtc::Handle::from(raw(10)));
    assert_eq!(modifiers, vec![0]);
}

#[test]
fn scanout_capabilities_are_checked_per_client_format() {
    let mut formats = HashMap::new();
    formats.insert(DrmFourcc::Xrgb8888 as u32, vec![0, 7]);
    formats.insert(DrmFourcc::Argb8888 as u32, vec![0, 9]);

    assert!(device::scanout_formats_support(
        &formats,
        DrmFourcc::Argb8888 as u32,
        9
    ));
    assert!(!device::scanout_formats_support(
        &formats,
        DrmFourcc::Argb8888 as u32,
        7
    ));
    assert!(!device::scanout_formats_support(
        &formats,
        DrmFourcc::Abgr8888 as u32,
        0
    ));
}

#[test]
fn scanout_modifier_intersection_requires_every_output() {
    assert_eq!(
        output::intersect_modifier_sets(&[vec![0, 7, 9], vec![0, 9], vec![9, 11]]),
        vec![9]
    );
    assert!(output::intersect_modifier_sets(&[]).is_empty());
}

#[test]
fn pick_mode_without_spec_uses_highest_pixel_count_then_refresh() {
    let modes = [
        (1920, 1080, 60_000, false),
        (2560, 1440, 60_000, true),
        (2560, 1440, 144_000, false),
        (3840, 2160, 60_000, false),
    ];
    assert_eq!(pick_mode(&modes, None), Some(3));

    let same_resolution = [(2560, 1440, 60_000, true), (2560, 1440, 144_000, false)];
    assert_eq!(pick_mode(&same_resolution, None), Some(1));
    assert_eq!(pick_mode(&[], None), None);
}

#[test]
fn pick_mode_with_spec_requires_exact_size() {
    let modes = [(1920, 1080, 60_000, false), (2560, 1440, 60_000, true)];
    let spec: ModeSpec = "1920x1080".parse().unwrap();
    assert_eq!(pick_mode(&modes, Some(&spec)), Some(0));
    // Nothing matches → None so the caller can fall back and warn.
    let missing: ModeSpec = "1280x720".parse().unwrap();
    assert_eq!(pick_mode(&modes, Some(&missing)), None);
}

#[test]
fn pick_mode_with_spec_uses_highest_refresh_then_tie_breakers() {
    let modes = [
        (1920, 1080, 60_000, false),
        (1920, 1080, 144_000, false),
        (1920, 1080, 75_000, true),
    ];
    let spec: ModeSpec = "1920x1080".parse().unwrap();
    assert_eq!(pick_mode(&modes, Some(&spec)), Some(1));
    // An exact refresh request selects only that rate (rounded).
    let hz: ModeSpec = "1920x1080@144".parse().unwrap();
    assert_eq!(pick_mode(&modes, Some(&hz)), Some(1));
    let odd: ModeSpec = "1920x1080@75".parse().unwrap();
    assert_eq!(pick_mode(&modes, Some(&odd)), Some(2));
}

#[test]
fn flip_timing_uses_the_kernel_event_and_is_scoped_to_the_slot() {
    use std::time::Duration;

    let crtc = |raw| crtc::Handle::from(std::num::NonZeroU32::new(raw).unwrap());
    let mut first = FlipTiming::default();
    let mut other = FlipTiming::default();
    let event = |frame, ms, id| control::PageFlipEvent {
        frame,
        duration: Duration::from_millis(ms),
        crtc: crtc(id),
    };
    first.submitted(
        Some(Duration::from_millis(10)),
        Some(Duration::from_millis(11)),
        None,
        None,
    );
    first.complete(&event(u32::MAX, 12, 1), "eDP-1", true);
    assert_eq!(first.commit_returned, None);
    other.asynchronous = true;
    let fallback = other.complete(&event(60, 15, 2), "DP-1", false);
    assert!(!fallback.hardware_clock && !fallback.vsync);
    assert!(fallback.monotonic_ns > 0);
    assert_eq!(first.latest.unwrap().commit_to_flip_us, Some(2_000));
    assert_eq!(first.latest.unwrap().interval_us, None);
    assert_eq!(other.latest.unwrap().flip_mono_us, None);

    let stamp = first.complete(&event(1, 28, 1), "eDP-1", true);
    assert_eq!(stamp.sequence, (1u64 << 32) + 1);
    assert_eq!(stamp.monotonic_ns, 28_000_000);
    assert!(stamp.hardware_clock && stamp.vsync);
    first.complete(&event(2, 36, 1), "eDP-1", true);
    let gap = first.latest.unwrap().last_vblank_gap.unwrap();
    assert_eq!(
        (gap.sequence, gap.vblanks, gap.interval_us, gap.flip_mono_us),
        (1, 2, 16_000, Some(28_000))
    );
    assert_eq!(first.latest.unwrap().flip_mono_us, Some(36_000));
    assert_eq!(first.intervals.stats().max_us, 16_000);
    assert_eq!(first.commit_to_flip.stats().samples, 1);
    assert!(other.latest.unwrap().last_vblank_gap.is_none());
    assert_eq!(other.intervals.stats().samples, 0);

    for (seq, ms, id, mono) in [
        (0, 44, 1, true),  // sequence reset
        (0, 52, 1, true),  // duplicate sequence
        (1, 52, 1, true),  // duplicate timestamp
        (2, 48, 1, true),  // backwards timestamp
        (3, 56, 2, true),  // new CRTC
        (4, 64, 2, false), // changed clock domain
    ] {
        first.complete(&event(seq, ms, id), "eDP-1", mono);
        assert_eq!(first.latest.unwrap().interval_us, None);
        assert!(first.latest.unwrap().last_vblank_gap.is_none());
        assert_eq!(first.intervals.stats().samples, 0);
        assert_eq!(first.commit_to_flip.stats().samples, 0);
    }
    first.complete(&event(5, 72, 2), "eDP-1", false);
    assert_eq!(first.latest.unwrap().interval_us, Some(8000));
    assert_eq!(first.intervals.stats().samples, 1);
    assert!(first.latest.unwrap().last_vblank_gap.is_none());
}

#[test]
fn per_crtc_modeset_tracks_each_slot_independently() {
    let raw = |value| std::num::NonZeroU32::new(value).expect("non-zero crtc");
    let mut slots = vec![
        PlaneSlot {
            crtc: crtc::Handle::from(raw(1)),
            current: None,
            retiring: None,
            current_overlay: None,
            retiring_overlay: None,
            source: None,
            geometry: device::PrimaryScanoutGeometry::UnionLayout,
            pending: false,
            flip_timing: Default::default(),
            flip_completion: None,
            flip_identity: Rc::new(()),
            submission_serial: 0,
            modeset_done: false,
            committed_props: None,
            async_flip_unsupported: false,
        },
        PlaneSlot {
            crtc: crtc::Handle::from(raw(2)),
            current: None,
            retiring: None,
            current_overlay: None,
            retiring_overlay: None,
            source: None,
            geometry: device::PrimaryScanoutGeometry::UnionLayout,
            pending: false,
            flip_timing: Default::default(),
            flip_completion: None,
            flip_identity: Rc::new(()),
            submission_serial: 0,
            modeset_done: false,
            committed_props: None,
            async_flip_unsupported: false,
        },
    ];
    // Before initial commit, every target needs ALLOW_MODESET.
    assert!(device::targets_need_modeset(&slots, &[0]));
    assert!(device::targets_need_modeset(&slots, &[1]));
    assert!(device::targets_need_modeset(&slots, &[0, 1]));

    // Committing CRTC 0 marks only CRTC 0 done; CRTC 1 still requires ALLOW_MODESET.
    slots[0].modeset_done = true;
    slots[0].pending = true;
    let receipt = slots[0].track_pending_flip();
    let lock = SecureFlip {
        slot: Rc::clone(&slots[0].flip_identity),
        receipt: receipt.clone(),
    };
    assert!(!lock.presented_on(&slots[0]));
    slots[1].mark_flip_presented(
        &control::PageFlipEvent {
            frame: 1,
            duration: Duration::ZERO,
            crtc: crtc::Handle::from(raw(2)),
        },
        "DP-2",
        true,
    );
    assert_eq!(receipt.state(), FlipState::Pending);
    slots[0].mark_flip_presented(
        &control::PageFlipEvent {
            frame: 2,
            duration: Duration::ZERO,
            crtc: crtc::Handle::from(raw(1)),
        },
        "DP-1",
        true,
    );
    assert!(lock.presented_on(&slots[0]));
    slots[0].mark_scanout_disabled();
    assert!(!lock.presented_on(&slots[0]));
    assert!(!device::targets_need_modeset(&slots, &[0]));
    assert!(device::targets_need_modeset(&slots, &[1]));
    assert!(device::targets_need_modeset(&slots, &[0, 1]));

    // Once both complete modeset, neither single nor grouped commits need ALLOW_MODESET.
    slots[1].modeset_done = true;
    assert!(!device::targets_need_modeset(&slots, &[0]));
    assert!(!device::targets_need_modeset(&slots, &[1]));
    assert!(!device::targets_need_modeset(&slots, &[0, 1]));
}

#[test]
fn assign_outputs_preserves_existing_crtc_when_lower_interface_connector_hotplugs() {
    let raw = |value| std::num::NonZeroU32::new(value).unwrap();
    let mode: Mode = unsafe { std::mem::zeroed() };
    let pipe_a = crtc::Handle::from(raw(152));
    let pipe_b = crtc::Handle::from(raw(271));
    let plane_a = plane::Handle::from(raw(35));
    let plane_b = plane::Handle::from(raw(154));

    // HDMI-A-1 sorts before eDP-1 by connector interface number, and has no
    // active CRTC yet. eDP-1 already owns pipe_a/plane_a.
    let candidates = vec![
        OutputCandidate {
            connector: connector::Handle::from(raw(521)),
            name: "HDMI-A-1".into(),
            mode,
            physical_size_mm: None,
            ppi: None,
            kind: OutputKind::External,
            scale: Scale::IDENTITY,
            choices: vec![
                OutputChoice {
                    crtc: pipe_a,
                    plane: plane_a,
                    modifiers: vec![0, 1],
                },
                OutputChoice {
                    crtc: pipe_b,
                    plane: plane_b,
                    modifiers: vec![0, 1],
                },
            ],
            preferred_crtc: None,
            preferred_plane: None,
            available_modes: Vec::new(),
            color_caps: tessera_primitives::edid::EdidColorCapabilities::default(),
            role: tessera_desktop::output::OutputRole::Mirror {
                source: "eDP-1".into(),
            },
            role_source: tessera_desktop::output::OutputRoleSource::Auto,
        },
        OutputCandidate {
            connector: connector::Handle::from(raw(512)),
            name: "eDP-1".into(),
            mode,
            physical_size_mm: None,
            ppi: None,
            kind: OutputKind::Internal,
            scale: Scale::IDENTITY,
            choices: vec![
                OutputChoice {
                    crtc: pipe_a,
                    plane: plane_a,
                    modifiers: vec![0, 1],
                },
                OutputChoice {
                    crtc: pipe_b,
                    plane: plane_b,
                    modifiers: vec![0, 1],
                },
            ],
            preferred_crtc: Some(pipe_a),
            preferred_plane: Some(plane_a),
            available_modes: Vec::new(),
            color_caps: tessera_primitives::edid::EdidColorCapabilities::default(),
            role: tessera_desktop::output::OutputRole::Extend,
            role_source: tessera_desktop::output::OutputRoleSource::Auto,
        },
    ];

    let (selected, modifiers) = assign_outputs(&candidates).unwrap();
    assert_eq!(
        selected[1].crtc, pipe_a,
        "active eDP-1 must keep pipe A instead of migrating and flashing black"
    );
    assert_eq!(selected[1].plane, plane_a);
    assert_eq!(
        selected[0].crtc, pipe_b,
        "newly plugged HDMI-A-1 must take the free pipe B"
    );
    assert_eq!(selected[0].plane, plane_b);
    assert_eq!(modifiers, vec![0, 1]);
}

#[test]
fn assign_outputs_still_backtracks_when_hardware_requires_migrating_preferred_crtc() {
    let raw = |value| std::num::NonZeroU32::new(value).unwrap();
    let mode: Mode = unsafe { std::mem::zeroed() };
    let pipe_a = crtc::Handle::from(raw(152));
    let pipe_b = crtc::Handle::from(raw(271));
    let plane_a = plane::Handle::from(raw(35));
    let plane_b = plane::Handle::from(raw(154));

    let candidates = vec![
        OutputCandidate {
            connector: connector::Handle::from(raw(521)),
            name: "HDMI-A-1".into(),
            mode,
            physical_size_mm: None,
            ppi: None,
            kind: OutputKind::External,
            scale: Scale::IDENTITY,
            // Hardware constraint: HDMI-A-1 can ONLY drive pipe_a.
            choices: vec![OutputChoice {
                crtc: pipe_a,
                plane: plane_a,
                modifiers: vec![0],
            }],
            preferred_crtc: None,
            preferred_plane: None,
            available_modes: Vec::new(),
            color_caps: tessera_primitives::edid::EdidColorCapabilities::default(),
            role: tessera_desktop::output::OutputRole::Extend,
            role_source: tessera_desktop::output::OutputRoleSource::Auto,
        },
        OutputCandidate {
            connector: connector::Handle::from(raw(512)),
            name: "eDP-1".into(),
            mode,
            physical_size_mm: None,
            ppi: None,
            kind: OutputKind::Internal,
            scale: Scale::IDENTITY,
            choices: vec![
                OutputChoice {
                    crtc: pipe_a,
                    plane: plane_a,
                    modifiers: vec![0],
                },
                OutputChoice {
                    crtc: pipe_b,
                    plane: plane_b,
                    modifiers: vec![0],
                },
            ],
            preferred_crtc: Some(pipe_a),
            preferred_plane: Some(plane_a),
            available_modes: Vec::new(),
            color_caps: tessera_primitives::edid::EdidColorCapabilities::default(),
            role: tessera_desktop::output::OutputRole::Extend,
            role_source: tessera_desktop::output::OutputRoleSource::Auto,
        },
    ];

    let (selected, _) = assign_outputs(&candidates).unwrap();
    assert_eq!(selected[0].crtc, pipe_a);
    assert_eq!(selected[1].crtc, pipe_b);
}

#[test]
fn disable_plan_clears_crtc_mode_id_and_active_while_protecting_preserved_outputs() {
    let raw = |value| std::num::NonZeroU32::new(value).unwrap();
    let edp_conn = connector::Handle::from(raw(512));
    let hdmi_conn = connector::Handle::from(raw(521));
    let edp_crtc = crtc::Handle::from(raw(152));
    let hdmi_crtc = crtc::Handle::from(raw(271));
    let edp_primary = plane::Handle::from(raw(35));
    let hdmi_primary = plane::Handle::from(raw(154));
    let dropped_cursor = plane::Handle::from(raw(145));

    let prop = |id| property::Handle::from(raw(id));
    let hdmi_spec = output::DisableOutputSpec {
        connector: output::DisableConnectorOp {
            connector: hdmi_conn,
            crtc_id: prop(10),
        },
        crtc: output::DisableCrtcOp {
            crtc: hdmi_crtc,
            active: prop(11),
            mode_id: prop(12),
        },
        planes: vec![output::DisablePlaneOp {
            plane: hdmi_primary,
            fb_id: prop(13),
            crtc_id: prop(14),
        }],
    };
    let edp_spec = output::DisableOutputSpec {
        connector: output::DisableConnectorOp {
            connector: edp_conn,
            crtc_id: prop(20),
        },
        crtc: output::DisableCrtcOp {
            crtc: edp_crtc,
            active: prop(21),
            mode_id: prop(22),
        },
        planes: vec![output::DisablePlaneOp {
            plane: edp_primary,
            fb_id: prop(23),
            crtc_id: prop(24),
        }],
    };
    let extra_cursor = output::DisablePlaneOp {
        plane: dropped_cursor,
        fb_id: prop(30),
        crtc_id: prop(31),
    };

    let preserved_connectors = HashSet::from([edp_conn]);
    let preserved_crtcs = HashSet::from([edp_crtc]);
    let preserved_planes = HashSet::from([edp_primary]);

    let plan = output::build_disable_plan(
        &[hdmi_spec, edp_spec],
        &[extra_cursor],
        &preserved_connectors,
        &preserved_crtcs,
        &preserved_planes,
    );

    assert_eq!(plan.connectors.len(), 1);
    assert_eq!(plan.connectors[0].connector, hdmi_conn);
    assert_eq!(plan.crtcs.len(), 1);
    assert_eq!(plan.crtcs[0].crtc, hdmi_crtc);
    assert_eq!(plan.crtcs[0].active, prop(11));
    assert_eq!(
        plan.crtcs[0].mode_id,
        prop(12),
        "disabling a CRTC must clear MODE_ID=0 alongside ACTIVE=false or DRM returns EINVAL"
    );
    assert_eq!(
        plan.planes.iter().map(|p| p.plane).collect::<Vec<_>>(),
        vec![dropped_cursor, hdmi_primary]
    );
}

#[test]
fn hotplug_transition_preserves_unchanged_outputs_and_retrains_bad_links() {
    let raw = |value| std::num::NonZeroU32::new(value).unwrap();
    let edp_mode = output::ModeSignature {
        size: (3072, 1920),
        clock: 783_824,
        hsync: (3120, 3152, 3232),
        vsync: (1923, 1929, 2021),
        vrefresh: 120,
        flags: 0xa,
    };
    let hdmi_mode = output::ModeSignature {
        size: (3840, 2160),
        clock: 594_000,
        hsync: (4016, 4104, 4400),
        vsync: (2168, 2178, 2250),
        vrefresh: 60,
        flags: 0x9,
    };
    let edp = output::HotplugOutputKey {
        connector: connector::Handle::from(raw(512)),
        crtc: crtc::Handle::from(raw(152)),
        primary_plane: plane::Handle::from(raw(35)),
        mode: edp_mode,
        modeset_done: true,
        link_bad: false,
    };
    let hdmi = output::HotplugOutputKey {
        connector: connector::Handle::from(raw(521)),
        crtc: crtc::Handle::from(raw(271)),
        primary_plane: plane::Handle::from(raw(154)),
        mode: hdmi_mode,
        modeset_done: true,
        link_bad: false,
    };

    // Plugging HDMI-A-1 preserves live eDP-1 with zero disables.
    let attach = output::plan_hotplug_transition(&[edp], &[hdmi, edp], true);
    assert_eq!(attach.preserved, vec![(0, 1)]);
    assert!(attach.disable_old_indices.is_empty());
    assert!(attach.release_old_indices.is_empty());

    // Unplugging HDMI-A-1 preserves live eDP-1 and disables only HDMI-A-1.
    let detach = output::plan_hotplug_transition(&[hdmi, edp], &[edp], true);
    assert_eq!(detach.preserved, vec![(1, 0)]);
    assert_eq!(detach.disable_old_indices, vec![0]);
    assert_eq!(detach.release_old_indices, vec![0]);

    // A bad link-status on HDMI-A-1 retrains only HDMI-A-1 while keeping eDP-1 live.
    let hdmi_bad = output::HotplugOutputKey {
        link_bad: true,
        ..hdmi
    };
    let retrain = output::plan_hotplug_transition(&[hdmi, edp], &[hdmi_bad, edp], true);
    assert_eq!(retrain.preserved, vec![(1, 1)]);
    assert_eq!(retrain.disable_old_indices, vec![0]);
    assert_eq!(retrain.release_old_indices, vec![0]);

    // Changing session format/color mode disables every active output cleanly.
    let color_switch = output::plan_hotplug_transition(&[hdmi, edp], &[hdmi, edp], false);
    assert!(color_switch.preserved.is_empty());
    assert_eq!(color_switch.disable_old_indices, vec![0, 1]);
    assert_eq!(color_switch.release_old_indices, vec![0, 1]);
}

#[test]
fn mirror_disabled_cursor_plane_is_always_explicitly_cleared_on_commit() {
    let raw = |value| std::num::NonZeroU32::new(value).unwrap();
    let prop = |id| property::Handle::from(raw(id));
    let cursor = CursorPlane {
        handle: plane::Handle::from(raw(145)),
        props: CursorPlaneProperties {
            plane_fb_id: prop(1),
            plane_crtc_id: prop(2),
            plane_src_x: prop(3),
            plane_src_y: prop(4),
            plane_src_w: prop(5),
            plane_src_h: prop(6),
            plane_crtc_x: prop(7),
            plane_crtc_y: prop(8),
            plane_crtc_w: prop(9),
            plane_crtc_h: prop(10),
        },
    };
    let action = plan_cursor_plane_commit(
        "HDMI-A-1",
        None,
        Some(cursor),
        crtc::Handle::from(raw(152)),
        (0, 0),
        (3840, 2160),
        None,
        &[],
    );
    assert_eq!(action, CursorPlaneCommit::Disable(cursor.handle));

    let skip = plan_cursor_plane_commit(
        "HDMI-A-1",
        None,
        None,
        crtc::Handle::from(raw(152)),
        (0, 0),
        (3840, 2160),
        None,
        &[],
    );
    assert_eq!(skip, CursorPlaneCommit::Skip);
}

#[test]
fn test_inv_arch_169_rotated_cursor_sprite_and_hotspot_agree_with_output_mapping() {
    use tessera_primitives::Transform;
    let size = (3u32, 5u32);
    let hotspot = (1u32, 2u32);
    // Tag every pixel uniquely with its upright (sx, sy) coordinates.
    let mut pixels = vec![0u8; (size.0 * size.1 * 4) as usize];
    for sy in 0..size.1 {
        for sx in 0..size.0 {
            let idx = ((sy * size.0 + sx) as usize) * 4;
            pixels[idx] = sx as u8;
            pixels[idx + 1] = sy as u8;
            pixels[idx + 2] = (sx * 10 + sy) as u8;
            pixels[idx + 3] = 255;
        }
    }

    for transform in [
        Transform::Normal,
        Transform::Rotate90,
        Transform::Rotate180,
        Transform::Rotate270,
        Transform::FlipHorizontal,
        Transform::FlipRotate90,
        Transform::FlipRotate180,
        Transform::FlipRotate270,
    ] {
        let sprite = rotate_cursor_sprite(&pixels, size, hotspot, transform);
        let (rotated, (rw, rh), (rhx, rhy)) = (sprite.pixels, sprite.size, sprite.hotspot);
        assert_eq!(
            (rw, rh),
            if transform.swap_axes() {
                (size.1, size.0)
            } else {
                size
            }
        );
        // Every pixel center (sx+0.5, sy+0.5) must land at the exact buffer
        // pixel `map_surface_point_to_buffer` predicts.
        for sy in 0..size.1 {
            for sx in 0..size.0 {
                let (bx_f, by_f) = transform.map_surface_point_to_buffer(
                    (f64::from(sx) + 0.5, f64::from(sy) + 0.5),
                    (rw as i32, rh as i32),
                );
                let bx = bx_f.floor() as u32;
                let by = by_f.floor() as u32;
                let dst = ((by * rw + bx) as usize) * 4;
                assert_eq!(
                    &rotated[dst..dst + 4],
                    &[sx as u8, sy as u8, (sx * 10 + sy) as u8, 255],
                    "{transform:?} ({sx},{sy}) -> ({bx},{by})"
                );
            }
        }
        // The hotspot pixel in the rotated sprite must carry the original
        // hotspot texel `(hotspot.0, hotspot.1)`.
        let hot_dst = ((rhy * rw + rhx) as usize) * 4;
        assert_eq!(
            &rotated[hot_dst..hot_dst + 2],
            &[hotspot.0 as u8, hotspot.1 as u8],
            "{transform:?} rotated hotspot"
        );
    }

    // Verify CRTC placement math for a Rotate90 1440x2560 panel:
    // Logical (50, 30) -> OutputGeometry::logical_point_to_physical -> CRTC
    // hotspot minus rotated hotspot puts the hotspot pixel on the exact
    // physical target coordinate.
    let geometry = tessera_desktop::output::OutputGeometry {
        mode: tessera_desktop::output::OutputMode {
            width: 1440,
            height: 2560,
            refresh_mhz: 60_000,
        },
        scale: tessera_desktop::output::Scale::IDENTITY,
        transform: Transform::Rotate90,
        logical_origin: tessera_primitives::Point { x: 0, y: 0 },
        logical_size_override: None,
    };
    let (px, py) = geometry.logical_point_to_physical((50.0, 30.0));
    let pos = (px.round() as i32, py.round() as i32);
    let rot_hot = transform_cursor_pixel((0, 0), (10, 20), Transform::Rotate90);
    // Upright (0, 0) under Rotate90 moves to rotated (0, 9) in a 20x10 sprite.
    assert_eq!(rot_hot, (0, 9));
    let rect = cursor_plane_rect(pos, rot_hot, (64, 64), (0, 0), (1440, 2560))
        .expect("cursor intersects rotated panel");
    assert_eq!(rect.dst.0 + rot_hot.0 as i32, pos.0);
    assert_eq!(rect.dst.1 + rot_hot.1 as i32, pos.1);
}

#[test]
fn mode_sized_target_geometry_stays_local_without_clobbering_output_origin() {
    let target = device::primary_plane_geometry(
        (2560, 1440),
        (3072, 0),
        (2560, 1440),
        (0, 0, 2560, 1440),
        device::PrimaryScanoutGeometry::ModeSizedTarget,
    );
    assert_eq!(target.src, (0, 0, 2560, 1440));
    assert_eq!(target.dst, (0, 0, 2560, 1440));

    let union = device::primary_plane_geometry(
        (3840, 2160),
        (0, 0),
        (3072, 1920),
        (192, 0, 3456, 2160),
        device::PrimaryScanoutGeometry::UnionLayout,
    );
    assert_eq!(union.src, (0, 0, 3072, 1920));
    assert_eq!(union.dst, (192, 0, 3456, 2160));
}

#[test]
fn test_inv_arch_159_direct_scanout_uses_mode_sized_geometry() {
    let direct = device::primary_plane_geometry(
        (3072, 1920),
        (1920, 0),
        (3072, 1920),
        (0, 0, 3072, 1920),
        device::PrimaryScanoutGeometry::ModeSizedTarget,
    );
    assert_eq!(direct.src, (0, 0, 3072, 1920));
    assert_eq!(direct.dst, (0, 0, 3072, 1920));
}

#[test]
fn lost_flip_recovery_retires_receipt_without_confirming_secure_lock() {
    use tessera_primitives::completion::{FlipState, ReadCompletion};

    let mut slot = PlaneSlot {
        crtc: crtc::Handle::from(std::num::NonZeroU32::new(1).unwrap()),
        current: None,
        retiring: None,
        current_overlay: None,
        retiring_overlay: None,
        source: None,
        geometry: device::PrimaryScanoutGeometry::ModeSizedTarget,
        pending: true,
        flip_timing: Default::default(),
        flip_completion: None,
        flip_identity: Rc::new(()),
        submission_serial: 1,
        modeset_done: true,
        committed_props: None,
        async_flip_unsupported: false,
    };
    let receipt = slot.track_pending_flip();
    let lock = SecureFlip {
        slot: Rc::clone(&slot.flip_identity),
        receipt: receipt.clone(),
    };
    let read_completion = ReadCompletion::Flip(receipt.clone());
    assert!(!read_completion.is_complete(|_| false));
    assert!(!lock.presented_on(&slot));

    slot.recover_lost_flip();

    assert!(!slot.pending);
    assert_eq!(receipt.state(), FlipState::Retired);
    assert!(
        read_completion.is_complete(|_| false),
        "retired lost flip must unblock client buffer release"
    );
    assert!(
        !lock.presented_on(&slot),
        "retired lost flip must never falsely confirm a SecureFlip"
    );
}

#[test]
fn overlays_commit_allows_independent_per_crtc_planes_and_rejects_invalid_sets() {
    // Composited subset commit on CRTC 0 with overlay on CRTC 0.
    assert!(device::overlays_commit_allowed(
        PrimaryPlaneSource::Composited,
        &[0],
        &[0],
    ));
    // Simultaneous independent overlays on CRTC 0 and CRTC 1 in one atomic commit.
    assert!(device::overlays_commit_allowed(
        PrimaryPlaneSource::Composited,
        &[0, 1],
        &[0, 1],
    ));
    // Reject duplicate overlay targeting the same CRTC in one commit.
    assert!(!device::overlays_commit_allowed(
        PrimaryPlaneSource::Composited,
        &[0, 0],
        &[0, 1],
    ));
    // Reject overlay targeting an output not in `targets`, or on DirectClient.
    assert!(!device::overlays_commit_allowed(
        PrimaryPlaneSource::Composited,
        &[1],
        &[0],
    ));
    assert!(!device::overlays_commit_allowed(
        PrimaryPlaneSource::DirectClient,
        &[0],
        &[0],
    ));
    // No overlays is always allowed.
    assert!(device::overlays_commit_allowed(
        PrimaryPlaneSource::Composited,
        &[],
        &[0],
    ));
}

#[test]
fn test_inv_arch_170_an_output_runs_above_the_floor_only_when_its_plane_can() {
    use super::output::output_color_upgrade;
    let ten_bit = [DrmFourcc::Xbgr2101010 as u32, DrmFourcc::Xrgb8888 as u32];
    let modifiers = |_| vec![0_u64];
    // An HDR output in an SDR-floor session upgrades on a 10-bit plane.
    assert_eq!(
        output_color_upgrade(
            DisplayColorMode::Sdr,
            DisplayColorMode::Hdr,
            false,
            &ten_bit,
            modifiers
        ),
        Some((DisplayColorMode::Hdr, vec![0]))
    );
    // Never at or below the floor, never when mirrored.
    assert_eq!(
        output_color_upgrade(
            DisplayColorMode::Hdr,
            DisplayColorMode::Hdr,
            false,
            &ten_bit,
            modifiers
        ),
        None
    );
    assert_eq!(
        output_color_upgrade(
            DisplayColorMode::Sdr,
            DisplayColorMode::Hdr,
            true,
            &ten_bit,
            modifiers
        ),
        None
    );
    // An 8-bit-only plane, or a 10-bit format without modifiers, stays at the floor.
    assert_eq!(
        output_color_upgrade(
            DisplayColorMode::Sdr,
            DisplayColorMode::Hdr,
            false,
            &[DrmFourcc::Xrgb8888 as u32],
            modifiers
        ),
        None
    );
    assert_eq!(
        output_color_upgrade(
            DisplayColorMode::Sdr,
            DisplayColorMode::SdrDeepColor,
            false,
            &ten_bit,
            |_| Vec::new()
        ),
        None
    );
    // The first 10-bit candidate the plane lists wins.
    assert_eq!(
        output_color_upgrade(
            DisplayColorMode::Sdr,
            DisplayColorMode::SdrDeepColor,
            false,
            &[DrmFourcc::Abgr2101010 as u32],
            |format| if format == DrmFourcc::Abgr2101010 {
                vec![7]
            } else {
                Vec::new()
            }
        ),
        Some((DisplayColorMode::SdrDeepColor, vec![7]))
    );
}

#[test]
fn test_inv_arch_170_hdr_white_level_and_metadata_are_per_output() {
    use super::device::{hdr_output_metadata_bytes_for, sdr_white_nits_for_output};
    use tessera_primitives::edid::EdidColorCapabilities;

    let mut configured = HashMap::new();
    configured.insert(
        "DP-1".to_owned(),
        ColorPolicy {
            hdr: true,
            deep_color: false,
            sdr_white_nits: Some(250.0),
        },
    );
    configured.insert(
        "HDMI-A-1".to_owned(),
        ColorPolicy {
            hdr: true,
            deep_color: false,
            sdr_white_nits: Some(320.0),
        },
    );
    configured.insert(
        "DP-2".to_owned(),
        ColorPolicy {
            hdr: true,
            deep_color: false,
            sdr_white_nits: None,
        },
    );

    assert_eq!(sdr_white_nits_for_output(&configured, Some("DP-1")), 250.0);
    assert_eq!(
        sdr_white_nits_for_output(&configured, Some("HDMI-A-1")),
        320.0
    );
    // An unconfigured HDR output uses the 203 cd/m² default, never another output's value.
    assert_eq!(sdr_white_nits_for_output(&configured, Some("DP-2")), 203.0);

    let panel_a = EdidColorCapabilities {
        hdr_pq: true,
        max_luminance_nits: Some(600),
        max_fall_nits: Some(250),
        min_luminance_0001_nits: Some(10),
        ..Default::default()
    };
    let panel_b = EdidColorCapabilities {
        hdr_pq: true,
        max_luminance_nits: Some(1400),
        max_fall_nits: Some(500),
        min_luminance_0001_nits: Some(5),
        ..Default::default()
    };
    let bytes_a = hdr_output_metadata_bytes_for(&panel_a, Some(300.0));
    let bytes_b = hdr_output_metadata_bytes_for(&panel_b, Some(203.0));
    assert_ne!(bytes_a, bytes_b);

    // Inspect little-endian CTA-861.3 luminance fields at bytes 22..30:
    // max_mastering (22..24), min_mastering (24..26), max_cll (26..28), max_fall (28..30).
    let u16_at =
        |bytes: &[u8; 32], offset: usize| u16::from_le_bytes([bytes[offset], bytes[offset + 1]]);
    assert_eq!(u16_at(&bytes_a, 22), 600);
    assert_eq!(u16_at(&bytes_a, 24), 10);
    assert_eq!(u16_at(&bytes_a, 26), 600);
    // sdr_white_nits (300) raises max_fall above EDID's 250, clamped to max_cll.
    assert_eq!(u16_at(&bytes_a, 28), 300);

    assert_eq!(u16_at(&bytes_b, 22), 1400);
    assert_eq!(u16_at(&bytes_b, 24), 5);
    assert_eq!(u16_at(&bytes_b, 26), 1400);
    assert_eq!(u16_at(&bytes_b, 28), 500);

    // Without EDID luminance or custom white level, defaults stay 1000 / 50 / 1000 / 400.
    let default_bytes = hdr_output_metadata_bytes_for(&EdidColorCapabilities::default(), None);
    assert_eq!(u16_at(&default_bytes, 22), 1000);
    assert_eq!(u16_at(&default_bytes, 24), 50);
    assert_eq!(u16_at(&default_bytes, 26), 1000);
    assert_eq!(u16_at(&default_bytes, 28), 400);
}

#[test]
fn test_inv_arch_172_primary_alpha_fourcc_and_underlay_zpos_contract() {
    use super::planes::{alpha_twin_fourcc, resolve_underlay_zpos};

    // Opaque scanout formats map cleanly to their same-layout alpha twins.
    assert_eq!(
        alpha_twin_fourcc(DrmFourcc::Xrgb8888),
        Some(DrmFourcc::Argb8888)
    );
    assert_eq!(
        alpha_twin_fourcc(DrmFourcc::Xbgr8888),
        Some(DrmFourcc::Abgr8888)
    );
    assert_eq!(
        alpha_twin_fourcc(DrmFourcc::Xbgr2101010),
        Some(DrmFourcc::Abgr2101010)
    );
    assert_eq!(
        alpha_twin_fourcc(DrmFourcc::Xrgb2101010),
        Some(DrmFourcc::Argb2101010)
    );
    assert_eq!(alpha_twin_fourcc(DrmFourcc::Nv12), None);

    // Case 1: Fixed Primary zpos strictly above overlay's min zpos needs no Primary override.
    assert_eq!(
        resolve_underlay_zpos(Some((1, 1)), Some(1), false, Some((0, 3))),
        Some((0, None))
    );
    // Case 2: Mutable Primary starting at 0 can lift to 1 so overlay takes 0.
    assert_eq!(
        resolve_underlay_zpos(Some((0, 3)), Some(0), true, Some((0, 3))),
        Some((0, Some(1)))
    );
    // Case 3: Immutable Primary at 0 with overlay min 0 cannot place underlay below Primary.
    assert_eq!(
        resolve_underlay_zpos(Some((0, 0)), Some(0), false, Some((0, 3))),
        None
    );
    // Case 4: Overlay without a zpos property cannot prove ordering below Primary.
    assert_eq!(
        resolve_underlay_zpos(Some((0, 3)), Some(1), true, None),
        None
    );
}

#[test]
fn atomic_async_flip_requires_minimal_steady_state_conditions() {
    // All conditions met: steady-state single-output direct scanout with no
    // modeset, overlay transition, cursor update, sticky prop change, or fence.
    assert!(device::can_attempt_atomic_async_flip(
        true, true, false, false, false, false, true, true, true, true
    ));
    // Any single violation must suppress PAGE_FLIP_ASYNC.
    assert!(!device::can_attempt_atomic_async_flip(
        false, true, false, false, false, false, true, true, true, true
    ));
    assert!(!device::can_attempt_atomic_async_flip(
        true, false, false, false, false, false, true, true, true, true
    ));
    assert!(!device::can_attempt_atomic_async_flip(
        true, true, true, false, false, false, true, true, true, true
    ));
    assert!(!device::can_attempt_atomic_async_flip(
        true, true, false, true, false, false, true, true, true, true
    ));
    assert!(!device::can_attempt_atomic_async_flip(
        true, true, false, false, true, false, true, true, true, true
    ));
    assert!(!device::can_attempt_atomic_async_flip(
        true, true, false, false, false, true, true, true, true, true
    ));
    assert!(!device::can_attempt_atomic_async_flip(
        true, true, false, false, false, false, false, true, true, true
    ));
    assert!(!device::can_attempt_atomic_async_flip(
        true, true, false, false, false, false, true, false, true, true
    ));
    assert!(!device::can_attempt_atomic_async_flip(
        true, true, false, false, false, false, true, true, false, true
    ));
    assert!(!device::can_attempt_atomic_async_flip(
        true, true, false, false, false, false, true, true, true, false
    ));
}

#[test]
fn overlay_transition_test_error_maps_permanent_rejections_to_scanout_unsupported() {
    assert!(matches!(
        device::map_overlay_transition_test_error(DrmError::Io(std::io::Error::from_raw_os_error(
            libc::EINVAL
        ))),
        DrmError::ScanoutUnsupported
    ));
    assert!(matches!(
        device::map_overlay_transition_test_error(DrmError::Busy),
        DrmError::Busy
    ));
    assert!(matches!(
        device::map_overlay_transition_test_error(DrmError::Inactive),
        DrmError::Inactive
    ));
    assert!(matches!(
        device::map_overlay_transition_test_error(DrmError::FlipTimeout),
        DrmError::FlipTimeout
    ));
}

#[test]
fn sticky_output_props_diff_emits_only_changed_groups_after_modeset() {
    let base = CommittedOutputProps {
        signaled_mode: DisplayColorMode::Sdr,
        content_type: 0,
        vrr_enabled: 0,
    };

    // Modeset or missing baseline writes every sticky group.
    let initial = device::diff_sticky_output_props(false, None, base);
    assert!(initial.write_color && initial.write_content_type && initial.write_vrr);
    assert!(!initial.all_unchanged);

    // Steady-state unchanged writes nothing and allows minimal async flip.
    let steady = device::diff_sticky_output_props(true, Some(base), base);
    assert!(!steady.write_color && !steady.write_content_type && !steady.write_vrr);
    assert!(steady.all_unchanged);

    // SDR -> HDR change writes only color group.
    let hdr = CommittedOutputProps {
        signaled_mode: DisplayColorMode::Hdr,
        ..base
    };
    let color_diff = device::diff_sticky_output_props(true, Some(base), hdr);
    assert!(color_diff.write_color && !color_diff.write_content_type && !color_diff.write_vrr);
    assert!(!color_diff.all_unchanged);

    // Content type change writes only content_type.
    let game = CommittedOutputProps {
        content_type: 4,
        ..base
    };
    let ct_diff = device::diff_sticky_output_props(true, Some(base), game);
    assert!(!ct_diff.write_color && ct_diff.write_content_type && !ct_diff.write_vrr);
    assert!(!ct_diff.all_unchanged);

    // VRR change writes only VRR.
    let vrr = CommittedOutputProps {
        vrr_enabled: 1,
        ..base
    };
    let vrr_diff = device::diff_sticky_output_props(true, Some(base), vrr);
    assert!(!vrr_diff.write_color && !vrr_diff.write_content_type && vrr_diff.write_vrr);
    assert!(!vrr_diff.all_unchanged);
}

#[test]
fn yuv_color_props_resolves_only_advertised_encoding_and_range() {
    use tessera_primitives::color::{ColorRange, YuvCoefficients};
    let raw = |v| std::num::NonZeroU32::new(v).unwrap();
    let props = planes::YuvColorProps {
        encoding_handle: Some(property::Handle::from(raw(10))),
        encodings: vec![(YuvCoefficients::Bt601, 0), (YuvCoefficients::Bt709, 1)],
        range_handle: None,
        ranges: vec![(ColorRange::Limited, 0)],
    };
    assert_eq!(
        props.values_for(YuvCoefficients::Bt709, ColorRange::Limited),
        Some((1, 0))
    );
    assert!(
        props
            .values_for(YuvCoefficients::Bt601, ColorRange::Limited)
            .is_some()
    );
    assert_eq!(
        props.values_for(YuvCoefficients::Bt2020, ColorRange::Limited),
        None
    );
    assert_eq!(
        props.values_for(YuvCoefficients::Bt709, ColorRange::Full),
        None
    );
    assert!(props.encoding_handle.is_some());
    assert!(props.range_handle.is_none());
}

#[test]
fn direct_scanout_fourccs_include_nv12_and_p010() {
    assert!(output::DIRECT_SCANOUT_FOURCCS.contains(&DrmFourcc::Nv12));
    assert!(output::DIRECT_SCANOUT_FOURCCS.contains(&DrmFourcc::P010));
}
