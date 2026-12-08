use super::*;

fn mode(w: i32, h: i32) -> OutputMode {
    OutputMode {
        width: w,
        height: h,
        refresh_mhz: 60000,
    }
}

#[test]
fn domain_refresh_period_is_bounded_by_the_slowest_output() {
    // The atomic batch retires only when the slowest CRTC flips, so a
    // 165 Hz + 60 Hz pair presents at 60 Hz. 1e12 / 60_000 = 16_666_666 ns.
    assert_eq!(
        domain_refresh_period_ns([165_000, 60_000]),
        Some(16_666_666)
    );
    // A single output is its own slowest.
    assert_eq!(domain_refresh_period_ns([60_000]), Some(16_666_666));
    assert_eq!(domain_refresh_period_ns([144_000]), Some(6_944_444));
}

#[test]
fn domain_refresh_period_ignores_unknown_rates() {
    // 0 is the "unknown" sentinel a nested/headless output reports; it must
    // not win the `min` and fabricate a period.
    assert_eq!(domain_refresh_period_ns([0, 60_000]), Some(16_666_666));
    // With no real rate at all the honest answer is "unknown".
    assert_eq!(domain_refresh_period_ns([0, 0]), None);
    assert_eq!(domain_refresh_period_ns(std::iter::empty()), None);
}

fn info(connector: &str, refresh_mhz: u32, kind: OutputKind) -> OutputInfo {
    OutputInfo {
        connector: connector.to_owned(),
        geometry: OutputGeometry {
            mode: OutputMode {
                width: 1920,
                height: 1080,
                refresh_mhz,
            },
            logical_size_override: None,
            ..Default::default()
        },
        kind,
        available_modes: Vec::new(),
        color_caps: Default::default(),
        role: crate::output::OutputRole::Extend,
        role_source: crate::output::OutputRoleSource::Auto,
        vrr: Default::default(),
        scanout_device: Default::default(),
    }
}

#[test]
fn presentation_domain_period_counts_physical_outputs_only() {
    // A virtual output is a headless stream target, never part of the DRM
    // atomic batch, so a slow recording target must not throttle the
    // desktop: 60 Hz + 144 Hz physical, plus a 24 Hz virtual, presents at
    // the slowest *physical* rate (60 Hz), not 24 Hz.
    let outputs = [
        info("eDP-1", 60_000, OutputKind::Internal),
        info("DP-1", 144_000, OutputKind::External),
        info("VIRTUAL-1", 24_000, OutputKind::Virtual),
    ];
    assert_eq!(
        presentation_domain_period_ns(&outputs),
        Some(16_666_666),
        "a 24 Hz virtual output must not drag the physical domain to 24 Hz"
    );

    // Physical-only inputs still resolve through the slowest panel.
    let physical_only = [
        info("DP-1", 165_000, OutputKind::External),
        info("DP-2", 60_000, OutputKind::External),
    ];
    assert_eq!(
        presentation_domain_period_ns(&physical_only),
        Some(16_666_666)
    );

    // No physical output at all (a headless desktop driving only virtual
    // outputs) has no vblank, so the honest answer is "unknown".
    let virtual_only = [info("VIRTUAL-1", 60_000, OutputKind::Virtual)];
    assert_eq!(presentation_domain_period_ns(&virtual_only), None);
    assert_eq!(presentation_domain_period_ns(&[]), None);
}

#[test]
fn identity_scale_and_transform_keeps_physical_size() {
    let g = OutputGeometry {
        mode: mode(1920, 1080),
        logical_size_override: None,
        ..Default::default()
    };
    assert_eq!(g.logical_size(), Size { w: 1920, h: 1080 });
}

#[test]
fn integer_scale_halves_a_hidpi_mode() {
    let g = OutputGeometry {
        mode: mode(3840, 2160),
        scale: Scale(2.0),
        logical_size_override: None,
        ..Default::default()
    };
    assert_eq!(g.logical_size(), Size { w: 1920, h: 1080 });
}

#[test]
fn fractional_scale_supports_non_integer() {
    let g = OutputGeometry {
        mode: mode(3000, 2000),
        scale: Scale(1.5),
        logical_size_override: None,
        ..Default::default()
    };
    // 3000/1.5 = 2000, 2000/1.5 ≈ 1333.33 → 1333.
    assert_eq!(g.logical_size(), Size { w: 2000, h: 1333 });
}

#[test]
fn rotate_90_swaps_axes() {
    let g = OutputGeometry {
        mode: mode(1920, 1080), // landscape panel
        transform: Transform::Rotate90,
        logical_size_override: None,
        ..Default::default()
    };
    // Rotated portrait: logical width = physical height and vice versa.
    assert_eq!(g.logical_size(), Size { w: 1080, h: 1920 });
}

#[test]
fn rotate_90_and_scale_compose() {
    let g = OutputGeometry {
        mode: mode(3840, 2160),
        scale: Scale(2.0),
        transform: Transform::Rotate90,
        logical_size_override: None,
        ..Default::default()
    };
    // Swap → (2160, 3840); /2 → (1080, 1920).
    assert_eq!(g.logical_size(), Size { w: 1080, h: 1920 });
}

#[test]
fn flip_variants_swap_axes_only_for_90_270() {
    let normal = OutputGeometry {
        mode: mode(1920, 1080),
        logical_size_override: None,
        ..Default::default()
    };
    let flip_h = OutputGeometry {
        mode: mode(1920, 1080),
        transform: Transform::FlipHorizontal,
        ..normal
    };
    // Pure flips (no rotation) do not swap axes.
    assert_eq!(flip_h.logical_size(), normal.logical_size());
}

#[test]
fn logical_rect_combines_origin_and_size() {
    let g = OutputGeometry {
        mode: mode(2560, 1440),
        scale: Scale(2.0),
        logical_origin: Point { x: 960, y: 0 },
        logical_size_override: None,
        ..Default::default()
    };
    assert_eq!(
        g.logical_rect(),
        Rect {
            origin: Point { x: 960, y: 0 },
            size: Size { w: 1280, h: 720 },
        }
    );
}

#[test]
fn non_positive_scale_falls_back_to_physical() {
    let g = OutputGeometry {
        mode: mode(100, 50),
        scale: Scale(0.0),
        logical_size_override: None,
        ..Default::default()
    };
    assert_eq!(g.logical_size(), Size { w: 100, h: 50 });
}

#[test]
fn physical_ppi_uses_mode_and_millimeter_dimensions() {
    let ppi = physical_ppi(mode(3072, 1920), (312, 195)).unwrap();
    assert!((ppi - 250.09).abs() < 0.01, "{ppi}");
}

#[test]
fn automatic_scale_selects_two_for_hidpi_laptop_panel() {
    assert_eq!(
        automatic_scale(mode(3072, 1920), (312, 195), OutputKind::Internal),
        Some(Scale(2.0))
    );
}

#[test]
fn automatic_scale_uses_output_kind_and_integral_steps() {
    // A typical 15.6-inch 1080p laptop panel is about 141 PPI: 200% would
    // drop logical density to 71 PPI, below the internal floor.
    assert_eq!(
        automatic_scale(mode(1920, 1080), (344, 194), OutputKind::Internal),
        Some(Scale(1.0))
    );
    // A 27-inch 4K external display is about 163 PPI and is normally
    // viewed farther away, so it steps up to the mainstream 200%.
    assert_eq!(
        automatic_scale(mode(3840, 2160), (598, 336), OutputKind::External),
        Some(Scale(2.0))
    );
    assert_eq!(
        automatic_scale(mode(1920, 1080), (509, 286), OutputKind::External),
        Some(Scale::IDENTITY)
    );
}

#[test]
fn test_inv_arch_73_automatic_scale_stays_on_the_integral_grid() {
    // Sweep a wide PPI range: a fractional recommendation would make every
    // legacy client render at ceil()x the physical grid and would break the
    // mode-extent equality direct scanout depends on.
    for ppi in [60_u32, 90, 109, 130, 141, 163, 190, 220, 250, 282, 340, 440] {
        for kind in [OutputKind::Internal, OutputKind::External] {
            let mode = mode(ppi as i32 * 10, ppi as i32 * 10);
            let mm = 25_400_u64
                .checked_div(ppi as u64)
                .map(|edge| (edge as u32, edge as u32))
                .unwrap();
            let Some(scale) = automatic_scale(mode, mm, kind) else {
                continue;
            };
            let raw = scale.as_f32();
            assert_eq!(raw, raw.round(), "{ppi} PPI {kind:?} -> {raw}");
            assert!((1.0..=4.0).contains(&raw), "{ppi} PPI {kind:?} -> {raw}");
        }
    }
}

#[test]
fn automatic_scale_rejects_missing_or_inconsistent_physical_size() {
    assert_eq!(
        automatic_scale(mode(3072, 1920), (0, 0), OutputKind::Internal),
        None
    );
    assert_eq!(
        automatic_scale(mode(1920, 1080), (300, 100), OutputKind::Internal),
        None
    );
}

#[test]
fn mode_spec_parses_resolution_with_optional_refresh() {
    assert_eq!(
        "1920x1080".parse::<ModeSpec>(),
        Ok(ModeSpec {
            width: 1920,
            height: 1080,
            refresh_hz: None,
        })
    );
    assert_eq!(
        "2560x1440@144".parse::<ModeSpec>(),
        Ok(ModeSpec {
            width: 2560,
            height: 1440,
            refresh_hz: Some(144),
        })
    );
}

#[test]
fn mode_spec_rejects_garbage() {
    for bad in [
        "",
        "1920",
        "1920x",
        "x1080",
        "1920X1080",
        "1920 x 1080",
        "1920x1080x2",
        "1920x1080@",
        "1920x1080@60@2",
        "0x1080",
        "1920x-1080",
        "+1920x1080",
        "1920x1080@0",
        "99999999999x1080",
    ] {
        assert!(bad.parse::<ModeSpec>().is_err(), "{bad:?} should fail");
    }
}

#[test]
fn mode_spec_matches_exact_size_and_rounded_refresh() {
    let spec: ModeSpec = "1920x1080@144".parse().unwrap();
    assert!(spec.matches(&OutputMode {
        width: 1920,
        height: 1080,
        refresh_mhz: 144_000,
    }));
    // 143.856 Hz rounds to 144.
    assert!(spec.matches(&OutputMode {
        width: 1920,
        height: 1080,
        refresh_mhz: 143_856,
    }));
    // Wrong refresh, wrong size, and 144.5+ Hz (rounds to 145) all miss.
    assert!(!spec.matches(&OutputMode {
        width: 1920,
        height: 1080,
        refresh_mhz: 60_000,
    }));
    assert!(!spec.matches(&OutputMode {
        width: 2560,
        height: 1080,
        refresh_mhz: 144_000,
    }));
    assert!(!spec.matches(&OutputMode {
        width: 1920,
        height: 1080,
        refresh_mhz: 144_501,
    }));
    // No refresh in the spec matches any rate of the right size.
    let any_rate: ModeSpec = "1920x1080".parse().unwrap();
    assert!(any_rate.matches(&OutputMode {
        width: 1920,
        height: 1080,
        refresh_mhz: 60_000,
    }));
}

#[test]
fn virtual_output_spec_validates_connector_dimensions_and_frame_ceiling() {
    let valid = VirtualOutputSpec {
        connector: Some("VIRTUAL-1".into()),
        mode: OutputMode {
            width: 1920,
            height: 1080,
            refresh_mhz: 60_000,
        },
        scale: Scale::IDENTITY,
        logical_origin: Some(Point { x: 1920, y: 0 }),
        persistent: false,
    };
    assert_eq!(valid.validate(), Ok(()));

    // Auto-named virtual connector is valid.
    let auto_named = VirtualOutputSpec {
        connector: None,
        ..valid
    };
    assert_eq!(auto_named.validate(), Ok(()));

    // Non-VIRTUAL prefix or empty suffix is rejected.
    for bad_name in ["HDMI-A-1", "VIRTUAL-", "VIRTUAL-1/bad", "virtual-1"] {
        let spec = VirtualOutputSpec {
            connector: Some(bad_name.into()),
            ..valid
        };
        assert!(spec.validate().is_err(), "{bad_name:?} must fail");
    }

    // Oversized pixel area (> 67,108,864 pixels) is rejected even when
    // individual dimensions are within 64..=16_384.
    let oversized = VirtualOutputSpec {
        mode: OutputMode {
            width: 16_384,
            height: 8_192,
            refresh_mhz: 60_000,
        },
        ..valid
    };
    assert!(oversized.validate().is_err());

    // Virtual outputs always recommend 1.0 scale regardless of millimeter hints.
    assert_eq!(
        automatic_scale(mode(3840, 2160), (0, 0), OutputKind::Virtual),
        Some(Scale::IDENTITY)
    );
}

fn role_info(connector: &str, kind: OutputKind, mode: OutputMode) -> OutputInfo {
    OutputInfo {
        connector: connector.into(),
        geometry: OutputGeometry {
            mode,
            scale: Scale::IDENTITY,
            transform: Transform::Normal,
            logical_origin: Point::default(),
            logical_size_override: None,
        },
        kind,
        available_modes: Vec::new(),
        color_caps: tessera_primitives::edid::EdidColorCapabilities::default(),
        role: OutputRole::Extend,
        role_source: crate::output::OutputRoleSource::Auto,
        vrr: Default::default(),
        scanout_device: Default::default(),
    }
}

#[test]
fn default_topology_is_mirror_and_mirrors_larger_external_hdmi() {
    assert_eq!(DisplayTopology::default(), DisplayTopology::Mirror);
    let outputs = [
        role_info("eDP-1", OutputKind::Internal, mode(3072, 1920)),
        role_info("HDMI-A-1", OutputKind::External, mode(3840, 2160)),
    ];
    let roles = resolve_output_roles(&outputs, &Default::default(), DisplayTopology::default());
    assert_eq!(roles[0], OutputRole::Extend);
    assert_eq!(
        roles[1],
        OutputRole::Mirror {
            source: "eDP-1".into()
        }
    );
}

#[test]
fn auto_topology_mirrors_a_smaller_external_display() {
    let outputs = [
        role_info("eDP-1", OutputKind::Internal, mode(1920, 1080)),
        role_info("HDMI-A-1", OutputKind::External, mode(1280, 720)),
    ];
    let roles = resolve_output_roles(&outputs, &Default::default(), DisplayTopology::Auto);
    assert_eq!(roles[0], OutputRole::Extend);
    assert_eq!(
        roles[1],
        OutputRole::Mirror {
            source: "eDP-1".into()
        }
    );
}

#[test]
fn auto_topology_extends_a_larger_external_display() {
    let outputs = [
        role_info("eDP-1", OutputKind::Internal, mode(1920, 1080)),
        role_info("HDMI-A-1", OutputKind::External, mode(3840, 2160)),
    ];
    let roles = resolve_output_roles(&outputs, &Default::default(), DisplayTopology::Auto);
    assert_eq!(roles[1], OutputRole::Extend);
}

#[test]
fn auto_topology_extends_equal_external_monitors() {
    let outputs = [
        role_info("DP-1", OutputKind::External, mode(2560, 1440)),
        role_info("HDMI-A-1", OutputKind::External, mode(2560, 1440)),
    ];
    let roles = resolve_output_roles(&outputs, &Default::default(), DisplayTopology::Auto);
    assert_eq!(roles[1], OutputRole::Extend);
}

#[test]
fn auto_topology_uses_the_native_mode_list_not_the_selected_mode() {
    let mut source = role_info("DP-1", OutputKind::External, mode(1280, 720));
    source.available_modes = vec![mode(1920, 1080), mode(1280, 720)];
    let outputs = [
        source,
        role_info("HDMI-A-1", OutputKind::External, mode(1600, 900)),
    ];
    let roles = resolve_output_roles(&outputs, &Default::default(), DisplayTopology::Auto);
    assert_eq!(
        roles[1],
        OutputRole::Mirror {
            source: "DP-1".into()
        }
    );
}

#[test]
fn an_explicit_primary_is_the_auto_mirror_source_not_the_internal_panel() {
    let outputs = [
        role_info("eDP-1", OutputKind::Internal, mode(1920, 1080)),
        role_info("HDMI-A-1", OutputKind::External, mode(1920, 1080)),
    ];
    let policies = std::collections::HashMap::from([(
        "HDMI-A-1".to_owned(),
        OutputPolicy {
            primary: true,
            ..Default::default()
        },
    )]);
    let roles = resolve_output_roles(&outputs, &policies, DisplayTopology::Auto);
    assert_eq!(roles[0], OutputRole::Extend);
    assert_eq!(
        roles[1],
        OutputRole::Extend,
        "an explicit primary is the source, and the internal panel extends"
    );
}

#[test]
fn explicit_role_wins_over_topology_policy() {
    let outputs = [
        role_info("eDP-1", OutputKind::Internal, mode(1920, 1080)),
        role_info("HDMI-A-1", OutputKind::External, mode(1280, 720)),
    ];
    let policies = std::collections::HashMap::from([(
        "HDMI-A-1".to_owned(),
        OutputPolicy {
            role: Some(OutputRole::Extend),
            ..Default::default()
        },
    )]);
    let roles = resolve_output_roles(&outputs, &policies, DisplayTopology::Auto);
    assert_eq!(roles[1], OutputRole::Extend);
}

#[test]
fn an_explicit_mirror_source_is_not_re_mirrored_by_the_topology() {
    let outputs = [
        role_info("eDP-1", OutputKind::Internal, mode(1920, 1080)),
        role_info("DP-1", OutputKind::External, mode(2560, 1440)),
        role_info("HDMI-A-1", OutputKind::External, mode(1280, 720)),
    ];
    let policies = std::collections::HashMap::from([
        (
            "eDP-1".to_owned(),
            OutputPolicy {
                primary: true,
                ..Default::default()
            },
        ),
        (
            "HDMI-A-1".to_owned(),
            OutputPolicy {
                role: Some(OutputRole::Mirror {
                    source: "DP-1".into(),
                }),
                ..Default::default()
            },
        ),
    ]);
    let roles = resolve_output_roles(&outputs, &policies, DisplayTopology::Mirror);
    assert_eq!(roles[0], OutputRole::Extend);
    assert_eq!(
        roles[1],
        OutputRole::Extend,
        "the explicit source stays extended"
    );
    assert_eq!(
        roles[2],
        OutputRole::Mirror {
            source: "DP-1".into()
        }
    );
}

#[test]
fn dangling_or_chained_mirrors_degrade_to_extend() {
    let outputs = [
        role_info("eDP-1", OutputKind::Internal, mode(1920, 1080)),
        role_info("HDMI-A-1", OutputKind::External, mode(1280, 720)),
        role_info("DP-1", OutputKind::External, mode(1920, 1080)),
    ];
    let policies = std::collections::HashMap::from([
        (
            "HDMI-A-1".to_owned(),
            OutputPolicy {
                role: Some(OutputRole::Mirror {
                    source: "missing".into(),
                }),
                ..Default::default()
            },
        ),
        (
            "DP-1".to_owned(),
            OutputPolicy {
                role: Some(OutputRole::Mirror {
                    source: "HDMI-A-1".into(),
                }),
                ..Default::default()
            },
        ),
    ]);
    let roles = resolve_output_roles(&outputs, &policies, DisplayTopology::Auto);
    assert_eq!(roles[1], OutputRole::Extend);
    assert_eq!(roles[2], OutputRole::Extend);
}

fn content_info(role: OutputRole, dims: (i32, i32), logical: (i32, i32)) -> OutputInfo {
    OutputInfo {
        connector: "test".into(),
        geometry: OutputGeometry {
            mode: mode(dims.0, dims.1),
            scale: Scale::IDENTITY,
            transform: Transform::Normal,
            logical_origin: Point::default(),
            logical_size_override: Some(Size {
                w: logical.0,
                h: logical.1,
            }),
        },
        kind: OutputKind::External,
        available_modes: Vec::new(),
        color_caps: tessera_primitives::edid::EdidColorCapabilities::default(),
        role,
        role_source: OutputRoleSource::Explicit,
        vrr: Default::default(),
        scanout_device: Default::default(),
    }
}

#[test]
fn extended_output_content_fills_the_panel() {
    let output = content_info(OutputRole::Extend, (1920, 1080), (1920, 1080));
    assert_eq!(output.content_fraction(), (0.0, 0.0, 1.0, 1.0));
}

#[test]
fn wider_mirror_panel_gets_pillarbox_insets() {
    // 16:10 source on a 16:9 panel: 0.9 of the width, centered.
    let output = content_info(
        OutputRole::Mirror {
            source: "eDP-1".into(),
        },
        (1920, 1080),
        (2560, 1600),
    );
    let (x, y, w, h) = output.content_fraction();
    assert!((x - 0.05).abs() < 1e-5);
    assert_eq!(y, 0.0);
    assert!((w - 0.9).abs() < 1e-5);
    assert_eq!(h, 1.0);
}

#[test]
fn narrower_mirror_panel_gets_letterbox_insets() {
    // 16:9 source on a 5:4 panel: 0.703125 of the height, centered.
    let output = content_info(
        OutputRole::Mirror {
            source: "eDP-1".into(),
        },
        (1280, 1024),
        (1920, 1080),
    );
    let (x, y, w, h) = output.content_fraction();
    assert_eq!(x, 0.0);
    assert!((y - 0.1484375).abs() < 1e-5);
    assert_eq!(w, 1.0);
    assert!((h - 0.703125).abs() < 1e-5);
}

fn group_info(connector: &str, refresh: u32, x: i32, role: OutputRole) -> OutputInfo {
    OutputInfo {
        connector: connector.into(),
        geometry: OutputGeometry {
            mode: OutputMode {
                width: 1920,
                height: 1080,
                refresh_mhz: refresh,
            },
            scale: Scale::IDENTITY,
            transform: Transform::Normal,
            logical_origin: Point { x, y: 0 },
            logical_size_override: None,
        },
        kind: OutputKind::External,
        available_modes: Vec::new(),
        color_caps: tessera_primitives::edid::EdidColorCapabilities::default(),
        role,
        role_source: OutputRoleSource::Explicit,
        vrr: Default::default(),
        scanout_device: Default::default(),
    }
}

#[test]
fn presentation_groups_join_touching_same_refresh_outputs() {
    let outputs = vec![
        group_info("eDP-1", 60_000, 0, OutputRole::Extend),
        group_info("HDMI-A-1", 60_000, 1920, OutputRole::Extend),
        group_info("DP-1", 60_000, 5000, OutputRole::Extend),
    ];
    let groups = presentation_groups(&outputs);
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].outputs, ["eDP-1", "HDMI-A-1"]);
    assert_eq!(groups[1].outputs, ["DP-1"]);
}

#[test]
fn presentation_groups_split_mixed_refresh_neighbors() {
    let outputs = vec![
        group_info("eDP-1", 165_000, 0, OutputRole::Extend),
        group_info("HDMI-A-1", 60_000, 1920, OutputRole::Extend),
    ];
    let groups = presentation_groups(&outputs);
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].refresh_mhz, 165_000);
    assert_eq!(groups[1].refresh_mhz, 60_000);
}

#[test]
fn presentation_groups_merge_for_a_window_spanning_groups() {
    let outputs = vec![
        group_info("eDP-1", 165_000, 0, OutputRole::Extend),
        group_info("HDMI-A-1", 60_000, 1920, OutputRole::Extend),
    ];
    assert_eq!(presentation_groups(&outputs).len(), 2);
    let mut window = crate::window::Window::new(crate::window::WindowId(1));
    window.position = tessera_primitives::Point { x: 1500, y: 100 };
    window.size = tessera_primitives::Size { w: 800, h: 600 };
    let groups = presentation_groups_for_windows(&outputs, &[window]);
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].outputs, ["eDP-1", "HDMI-A-1"]);
    assert_eq!(groups[0].refresh_mhz, 60_000);
}

#[test]
fn presentation_groups_follow_mirror_source() {
    let outputs = vec![
        group_info("eDP-1", 165_000, 0, OutputRole::Extend),
        group_info(
            "HDMI-A-1",
            60_000,
            0,
            OutputRole::Mirror {
                source: "eDP-1".into(),
            },
        ),
    ];
    let groups = presentation_groups(&outputs);
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].outputs, ["eDP-1", "HDMI-A-1"]);
    assert_eq!(groups[0].refresh_mhz, 60_000);
}

#[test]
fn mirror_geometry_uses_the_source_logical_extent() {
    let mut geometry = OutputGeometry {
        mode: mode(1920, 1080),
        scale: Scale(1.5),
        transform: Transform::Normal,
        logical_origin: Point { x: 320, y: 10 },
        logical_size_override: Some(Size { w: 1280, h: 720 }),
    };
    assert_eq!(geometry.logical_size(), Size { w: 1280, h: 720 });
    assert_eq!(geometry.logical_rect(), Rect::new(320, 10, 1280, 720));
    geometry.logical_size_override = None;
    assert_eq!(geometry.logical_size(), Size { w: 1280, h: 720 });
}

mod output_transform {
    use super::*;

    const ALL: [Transform; 8] = [
        Transform::Normal,
        Transform::Rotate90,
        Transform::Rotate180,
        Transform::Rotate270,
        Transform::FlipHorizontal,
        Transform::FlipRotate90,
        Transform::FlipRotate180,
        Transform::FlipRotate270,
    ];

    fn geometry(transform: Transform, scale: f32) -> OutputGeometry {
        OutputGeometry {
            mode: OutputMode {
                width: 2560,
                height: 1440,
                refresh_mhz: 60_000,
            },
            scale: Scale(scale),
            transform,
            logical_origin: Point { x: 1920, y: 0 },
            logical_size_override: None,
        }
    }

    #[test]
    fn test_inv_arch_169_points_round_trip_for_every_transform_and_scale() {
        for transform in ALL {
            for scale in [1.0, 1.25, 2.0] {
                let output = geometry(transform, scale);
                let size = output.logical_size();
                for (fx, fy) in [(0.0, 0.0), (0.25, 0.75), (0.5, 0.5), (1.0, 1.0)] {
                    let logical = (1920.0 + f64::from(size.w) * fx, f64::from(size.h) * fy);
                    let physical = output.logical_point_to_physical(logical);
                    assert!(
                        physical.0 >= -1e-6
                            && physical.1 >= -1e-6
                            && physical.0 <= 2560.0 + 1e-6
                            && physical.1 <= 1440.0 + 1e-6,
                        "{transform:?}@{scale}: {logical:?} -> {physical:?} leaves the framebuffer"
                    );
                    let back = output.physical_point_to_logical(physical);
                    assert!(
                        (back.0 - logical.0).abs() < 1e-6 && (back.1 - logical.1).abs() < 1e-6,
                        "{transform:?}@{scale}: {logical:?} -> {physical:?} -> {back:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn test_inv_arch_169_known_corners_follow_wayland_output_transform() {
        // The logical top-left lands where a buffer_transform-matched
        // client's buffer top-left would: the framebuffer origin for
        // normal, and the framebuffer's bottom-left for 90 (content
        // rotated 90 degrees counter-clockwise on the panel).
        let origin = (1920.0, 0.0);
        let corner = |transform| geometry(transform, 1.0).logical_point_to_physical(origin);
        assert_eq!(corner(Transform::Normal), (0.0, 0.0));
        assert_eq!(corner(Transform::Rotate90), (0.0, 1440.0));
        assert_eq!(corner(Transform::Rotate180), (2560.0, 1440.0));
        assert_eq!(corner(Transform::Rotate270), (2560.0, 0.0));
        assert_eq!(corner(Transform::FlipHorizontal), (2560.0, 0.0));
        assert_eq!(corner(Transform::FlipRotate90), (0.0, 0.0));
        assert_eq!(corner(Transform::FlipRotate180), (0.0, 1440.0));
        assert_eq!(corner(Transform::FlipRotate270), (2560.0, 1440.0));
        // A 90 degree output is portrait in logical space.
        assert_eq!(
            geometry(Transform::Rotate90, 1.0).logical_size(),
            Size { w: 1440, h: 2560 }
        );
    }

    #[test]
    fn test_inv_arch_169_damage_rects_cover_their_mapped_points_without_loss() {
        for transform in ALL {
            for scale in [1.0, 1.5, 2.0] {
                let output = geometry(transform, scale);
                let size = output.logical_size();
                let whole = output.logical_rect();
                let full = output.logical_rect_to_physical(whole).unwrap();
                assert_eq!(full, Rect::new(0, 0, 2560, 1440), "{transform:?}@{scale}");

                let rect = Rect::new(1920 + size.w / 3, size.h / 5, 37, 23);
                let mapped = output.logical_rect_to_physical(rect).unwrap();
                // Every corner of the logical rect lands inside the damage.
                for (x, y) in [
                    (rect.origin.x, rect.origin.y),
                    (rect.origin.x + rect.size.w, rect.origin.y),
                    (rect.origin.x, rect.origin.y + rect.size.h),
                    (rect.origin.x + rect.size.w, rect.origin.y + rect.size.h),
                ] {
                    let (px, py) = output.logical_point_to_physical((f64::from(x), f64::from(y)));
                    assert!(
                        px >= f64::from(mapped.origin.x) - 1e-6
                            && py >= f64::from(mapped.origin.y) - 1e-6
                            && px <= f64::from(mapped.origin.x + mapped.size.w) + 1e-6
                            && py <= f64::from(mapped.origin.y + mapped.size.h) + 1e-6,
                        "{transform:?}@{scale}: corner ({x},{y}) -> ({px},{py}) outside {mapped:?}"
                    );
                }
                // Rotation never shrinks damage: area is preserved up to
                // outward rounding.
                let expected = (f64::from(rect.size.w) * f64::from(scale)).ceil()
                    * (f64::from(rect.size.h) * f64::from(scale)).ceil();
                let area = f64::from(mapped.size.w) * f64::from(mapped.size.h);
                assert!(area >= expected - 1.0, "{transform:?}@{scale}: {mapped:?}");

                // A rect on another output maps to nothing.
                assert_eq!(
                    output.logical_rect_to_physical(Rect::new(0, 0, 100, 100)),
                    None
                );
            }
        }
    }
}

#[test]
fn test_inv_arch_169_transforms_apply_only_to_unmirrored_extended_outputs() {
    let policy = OutputPolicy {
        transform: Some(Transform::Rotate90),
        ..Default::default()
    };
    let extend = OutputRole::Extend;
    let mirror = OutputRole::Mirror {
        source: "eDP-1".into(),
    };
    assert_eq!(
        applied_output_transform(&extend, false, Some(&policy)),
        Transform::Rotate90
    );
    // A mirror source, or a mirror itself, stays upright: mirror blits
    // would otherwise carry rotated pixels.
    assert_eq!(
        applied_output_transform(&extend, true, Some(&policy)),
        Transform::Normal
    );
    assert_eq!(
        applied_output_transform(&mirror, false, Some(&policy)),
        Transform::Normal
    );
    assert_eq!(
        applied_output_transform(&extend, false, None),
        Transform::Normal
    );
}

#[test]
fn test_inv_arch_170_each_output_resolves_its_own_color_pipeline() {
    use tessera_primitives::edid::EdidColorCapabilities;
    let pq = EdidColorCapabilities {
        hdr_pq: true,
        ..Default::default()
    };
    let plain = EdidColorCapabilities::default();
    let policy = |hdr, deep_color| ColorPolicy {
        hdr,
        deep_color,
        sdr_white_nits: None,
    };
    assert_eq!(ColorPipeline::for_output(None, &pq), ColorPipeline::Sdr);
    assert_eq!(
        ColorPipeline::for_output(Some(&policy(true, false)), &pq),
        ColorPipeline::Hdr
    );
    // HDR requested on a panel without ST 2084 still gets 10 bits.
    assert_eq!(
        ColorPipeline::for_output(Some(&policy(true, false)), &plain),
        ColorPipeline::SdrDeepColor
    );
    assert_eq!(
        ColorPipeline::for_output(Some(&policy(false, true)), &plain),
        ColorPipeline::SdrDeepColor
    );
    assert_eq!(
        ColorPipeline::for_output(Some(&policy(false, false)), &pq),
        ColorPipeline::Sdr
    );
}

#[test]
fn test_inv_arch_170_a_shared_framebuffer_runs_the_common_floor() {
    use ColorPipeline::{Hdr, Sdr, SdrDeepColor};
    assert_eq!(ColorPipeline::shared_floor([Hdr, Hdr]), Hdr);
    assert_eq!(
        ColorPipeline::shared_floor([Hdr, SdrDeepColor]),
        SdrDeepColor
    );
    assert_eq!(ColorPipeline::shared_floor([Hdr, Sdr, SdrDeepColor]), Sdr);
    assert_eq!(ColorPipeline::shared_floor([]), Sdr);
}

#[test]
fn test_inv_arch_173_presentation_groups_never_span_scanout_devices() {
    let mut local = group_info("eDP-1", 60_000, 0, OutputRole::Extend);
    local.scanout_device = OutputScanoutDevice {
        dev_id: 226 << 8,
        foreign: false,
    };
    let mut foreign = group_info("HDMI-A-1", 60_000, 1920, OutputRole::Extend);
    foreign.scanout_device = OutputScanoutDevice {
        dev_id: (226 << 8) + 1,
        foreign: true,
    };
    let spanning_window = crate::window::Window {
        position: Point { x: 1800, y: 100 },
        size: Size { w: 400, h: 300 },
        ..crate::window::Window::default()
    };
    let groups =
        presentation_groups_for_windows(&[local.clone(), foreign.clone()], &[spanning_window]);
    assert_eq!(
        groups.len(),
        2,
        "cross-GPU groups must never merge: {groups:?}"
    );
    assert_eq!(groups[0].outputs, vec!["eDP-1"]);
    assert_eq!(groups[1].outputs, vec!["HDMI-A-1"]);

    // A foreign output mirroring a local source is allowed as a mirror
    // destination, still in its own scanout-device PresentationGroup.
    let mut foreign_mirror = foreign.clone();
    foreign_mirror.role = OutputRole::Mirror {
        source: "eDP-1".into(),
    };
    let mirror_groups = presentation_groups(&[local.clone(), foreign_mirror]);
    assert_eq!(mirror_groups.len(), 2);

    // Explicit mirror using a foreign output as mirror *source* degrades
    // to Extend per ADR-0276.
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
    let roles = resolve_output_roles(&[local, foreign], &policies, DisplayTopology::Extend);
    assert_eq!(roles[0], OutputRole::Extend);
}
