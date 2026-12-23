use super::*;

#[test]
fn shell_surface_bindings_are_compositor_owned() {
    use tessera_desktop::gesture::GestureAction;
    use tessera_desktop::gesture::GestureAxis;
    use tessera_desktop::keybind::Action;
    use tessera_primitives::input::Mods;

    let keymap = build_keymap(None);
    assert_eq!(
        keymap.match_key(Mods::SUPER, b' ' as u32),
        Some(Action::TogglePivot)
    );
    assert_eq!(keymap.match_key(Mods::SUPER, b'a' as u32), None);
    assert_eq!(
        keymap.match_key(Mods::SUPER, b's' as u32),
        Some(Action::ToggleControlCenter)
    );

    let gestures = build_gesture_map(None);
    assert_eq!(
        gestures.lookup(4, GestureAxis::Vertical),
        Some(GestureAction::ControlCenter)
    );
    assert!(
        gestures.claims(4),
        "the four-finger control center gesture is compositor-owned"
    );
}

#[test]
fn nested_output_geometry_preserves_logical_size_at_integer_scale() {
    let geometry = output_geometry_from_host(945, 924, 2.0);
    assert_eq!(geometry.mode.width, 1890);
    assert_eq!(geometry.mode.height, 1848);
    assert_eq!(geometry.scale, tessera_desktop::output::Scale(2.0));
    assert_eq!(
        geometry.logical_size(),
        tessera_primitives::Size { w: 945, h: 924 }
    );
}

#[test]
fn nested_output_geometry_preserves_logical_size_at_fractional_scale() {
    let geometry = output_geometry_from_host(945, 924, 1.5);
    assert_eq!(geometry.mode.width, 1418);
    assert_eq!(geometry.mode.height, 1386);
    assert_eq!(geometry.scale, tessera_desktop::output::Scale(1.5));
    assert_eq!(
        geometry.logical_size(),
        tessera_primitives::Size { w: 945, h: 924 }
    );
}

#[test]
fn logical_capture_region_scales_to_physical_pixels() {
    assert_eq!(
        logical_rect_to_physical(
            tessera_primitives::Rect::new(10, 20, 100, 80),
            2.0,
            3840,
            2160
        ),
        tessera_primitives::Rect::new(20, 40, 200, 160)
    );
}

#[test]
fn directed_capture_points_round_trip_through_the_renderers_actual_crop() {
    use tessera_authority::authority::CaptureImageMapping;
    for scale_milli in [1000, 1250, 1333, 1500, 1750, 2000] {
        let scale = scale_milli as f32 / 1000.0;
        for offset in 0..8 {
            let crop = logical_rect_to_physical(
                tessera_primitives::Rect::new(offset, 7 - offset, 17, 11),
                scale,
                1920,
                1080,
            );
            let mapping = CaptureImageMapping {
                physical_origin: crop.origin,
                scale_milli,
                output_transform: 0,
                raster_width: crop.size.w as u32,
                raster_height: crop.size.h as u32,
            };
            for x in 0..crop.size.w {
                for y in 0..crop.size.h {
                    let (lx, ly) = mapping.pixel_to_logical_output(x, y).unwrap();
                    assert!(
                        (lx * f64::from(scale) - f64::from(crop.origin.x + x) - 0.5).abs() < 1e-10
                    );
                    assert!(
                        (ly * f64::from(scale) - f64::from(crop.origin.y + y) - 0.5).abs() < 1e-10
                    );
                }
            }
        }
    }
}

#[test]
fn interaction_domain_capture_region_is_intersected_in_logical_space() {
    assert_eq!(
        clamp_logical_region(tessera_primitives::Rect::new(-10, 5, 30, 40), 100, 30),
        Some(tessera_primitives::Rect::new(0, 5, 20, 25))
    );
    assert_eq!(
        clamp_logical_region(tessera_primitives::Rect::new(100, 0, 20, 20), 100, 100),
        None
    );
    assert_eq!(
        clamp_logical_region(tessera_primitives::Rect::new(0, 0, 0, 20), 100, 100),
        None
    );
    assert_eq!(
        clamp_logical_region(
            tessera_primitives::Rect::new(i32::MAX - 1, i32::MAX - 1, i32::MAX, i32::MAX),
            16_384,
            16_384,
        ),
        None
    );
}

#[test]
fn logical_capture_region_scales_endpoints_and_clamps() {
    assert_eq!(
        logical_rect_to_physical(tessera_primitives::Rect::new(-10, 10, 30, 20), 1.5, 30, 40),
        tessera_primitives::Rect::new(0, 15, 30, 25)
    );
    assert_eq!(
        logical_rect_to_physical(
            tessera_primitives::Rect::new(10, 20, 100, 80),
            0.0,
            200,
            200
        ),
        tessera_primitives::Rect::new(10, 20, 100, 80)
    );
}

#[test]
fn capture_encoding_crops_and_unpremultiplies_worker_payload() {
    let (width, height, png) = encode_rgba_capture(
        2,
        1,
        vec![10, 20, 30, 255, 50, 25, 0, 128],
        Some(tessera_primitives::Rect::new(1, 0, 1, 1)),
    )
    .unwrap();
    assert_eq!((width, height), (1, 1));
    let decoded = tessera_image::decode_memory(&png).unwrap();
    assert_eq!(decoded.into_raw(), vec![100, 50, 0, 128]);
}

#[test]
fn capture_security_generation_invalidates_pre_lock_frames() {
    let worker = CaptureWorker::spawn().unwrap();
    let before = worker.security_generation();
    assert!(worker.permits(before));
    worker.set_allowed(false);
    let locked = worker.security_generation();
    assert!(locked > before);
    assert!(!worker.permits(before));
    assert!(!worker.permits(locked));
    worker.set_allowed(true);
    assert_eq!(worker.security_generation(), locked);
    assert!(worker.permits(locked));
    worker.set_allowed(false);
    assert!(worker.security_generation() > locked);
}

#[test]
fn reclaim_and_vt_loss_invalidate_a_reserved_capture_even_after_reentry() {
    let worker = CaptureWorker::spawn().unwrap();
    for suspend in [false, true] {
        assert!(worker.reserve());
        let submitted = worker.security_generation();
        if suspend {
            worker.set_allowed(false);
            assert!(!worker.permits(submitted));
            worker.set_allowed(true);
        } else {
            worker.invalidate_security_context();
        }
        assert!(!worker.permits(submitted));
        assert!(
            !worker.reserve(),
            "old work must retain the bounded lane until completion"
        );
        worker.release();
        assert!(worker.permits(worker.security_generation()));
    }
}

#[test]
fn screenshot_file_uri_list_percent_encodes_path_bytes() {
    let dir = std::env::temp_dir().join(format!(
        "tessera-screenshot-uri-{}-{}",
        std::process::id(),
        std::thread::current().name().unwrap_or("test")
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("shot #.png");
    std::fs::write(&path, b"png").unwrap();
    let uri = screenshot_uri_list(path.to_str().unwrap()).unwrap();
    let uri = String::from_utf8(uri).unwrap();
    assert!(uri.starts_with("file:///"));
    assert!(uri.ends_with("/shot%20%23.png\r\n"));
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn only_user_initiated_screenshots_update_the_human_clipboard() {
    assert!(is_interactive_screenshot(&tessera_protocol::Origin::Chrome));
    assert!(is_interactive_screenshot(
        &tessera_protocol::Origin::Keybinding
    ));
    assert!(!is_interactive_screenshot(&tessera_protocol::Origin::Ipc {
        conn_id: 7
    }));
    assert!(!is_interactive_screenshot(
        &tessera_protocol::Origin::Internal
    ));
}

#[test]
fn desktop_preferences_have_one_deterministic_override_chain() {
    let config = tessera_config::Config::parse(
        "schema_version = 2\n\
         [ui]\n\
         icon_theme = \"Papirus-Dark\"\n\
         cursor_theme = \"Bibata\"\n\
         cursor_size = 32\n",
    )
    .unwrap();
    let preferences = resolve_desktop_preferences(
        Some(&config),
        &PreferenceOverrides {
            icon_theme: Some("Breeze".into()),
            cursor_theme: None,
            cursor_size: Some(48),
            color_scheme: Some(tessera_desktop::settings::ColorScheme::Light),
        },
    );
    assert_eq!(preferences.icon_theme, "Breeze");
    assert_eq!(preferences.cursor_theme, "Bibata");
    assert_eq!(preferences.cursor_size, 48);
    assert_eq!(
        preferences.color_scheme,
        tessera_desktop::settings::ColorScheme::Light
    );

    let defaults = resolve_desktop_preferences(None, &PreferenceOverrides::default());
    assert_eq!(defaults.icon_theme, "hicolor");
    assert_eq!(defaults.cursor_theme, "default");
    assert_eq!(defaults.cursor_size, 24);
    assert_eq!(
        defaults.color_scheme,
        tessera_desktop::settings::ColorScheme::System
    );
}

#[test]
fn desktop_preference_overrides_are_not_copied_into_persistence() {
    let config = tessera_config::Config::parse(
        "schema_version = 2\n\
         [ui]\n\
         icon_theme = \"Papirus\"\n\
         cursor_theme = \"Bibata\"\n\
         cursor_size = 32\n",
    )
    .unwrap();
    let requested = tessera_desktop::settings::DesktopPreferences {
        color_scheme: tessera_desktop::settings::ColorScheme::Light,
        icon_theme: "OverrideIcon".into(),
        cursor_theme: "OverrideCursor".into(),
        cursor_size: 64,
        ..config.desktop_preferences()
    };
    let persistent = preferences_for_persistence(
        Some(&config),
        requested,
        &PreferenceOverrides {
            icon_theme: Some("OverrideIcon".into()),
            cursor_theme: Some("OverrideCursor".into()),
            cursor_size: Some(64),
            color_scheme: Some(tessera_desktop::settings::ColorScheme::Light),
        },
    );
    assert_eq!(
        persistent.color_scheme,
        tessera_desktop::settings::ColorScheme::System
    );
    assert_eq!(persistent.icon_theme, "Papirus");
    assert_eq!(persistent.cursor_theme, "Bibata");
    assert_eq!(persistent.cursor_size, 32);
}

#[test]
fn every_material_is_drawn_as_chosen_unless_high_contrast_caps_it() {
    use tessera_desktop::settings::{
        Contrast, DesktopPreferences, Material, MaterialCeilingReason, resolve_material,
    };
    let mains = tessera_desktop::system::SystemStatus::default();
    for material in Material::ALL {
        let preferences = DesktopPreferences {
            material,
            ..DesktopPreferences::default()
        };
        let resolved = resolve_material(material, material_ceilings(&preferences, &mains));
        assert_eq!(
            resolved.effective, material,
            "the renderer draws {material:?}"
        );
        assert_eq!(resolved.limited_by, None);

        let high_contrast = DesktopPreferences {
            contrast: Contrast::High,
            ..preferences
        };
        let resolved = resolve_material(material, material_ceilings(&high_contrast, &mains));
        assert_eq!(resolved.effective, Material::Opaque);
        if material != Material::Opaque {
            assert_eq!(
                resolved.limited_by,
                Some(MaterialCeilingReason::HighContrast)
            );
        }
    }
}

#[test]
fn a_draining_battery_caps_glass_through_the_runtime_ceilings() {
    use tessera_desktop::settings::{
        DesktopPreferences, Material, MaterialCeilingReason, resolve_material,
    };
    use tessera_desktop::system::{BatteryStatus, PowerState, SystemStatus};
    let preferences = DesktopPreferences {
        material: Material::Frosted,
        ..DesktopPreferences::default()
    };
    let draining = SystemStatus {
        battery: Some(BatteryStatus {
            percent: 12,
            charging: false,
            time: tessera_desktop::system::BatteryTime::Unknown,
        }),
        power: PowerState {
            on_battery: true,
            power_saver: false,
        },
        ..SystemStatus::default()
    };
    let resolved = resolve_material(
        Material::Frosted,
        material_ceilings(&preferences, &draining),
    );
    assert_eq!(resolved.effective, Material::Translucent);
    assert_eq!(resolved.limited_by, Some(MaterialCeilingReason::LowBattery));
    let plugged_in = SystemStatus {
        power: PowerState::default(),
        ..draining
    };
    let resolved = resolve_material(
        Material::Frosted,
        material_ceilings(&preferences, &plugged_in),
    );
    assert_eq!(
        resolved.effective,
        Material::Frosted,
        "plugging in restores glass"
    );
}

#[test]
fn color_scheme_override_parsing_and_aliases() {
    use super::config::parse_color_scheme;
    use tessera_desktop::settings::ColorScheme;
    assert_eq!(parse_color_scheme("light"), Some(ColorScheme::Light));
    assert_eq!(parse_color_scheme("LIGHT"), Some(ColorScheme::Light));
    assert_eq!(parse_color_scheme("dark"), Some(ColorScheme::Dark));
    assert_eq!(parse_color_scheme("DARK "), Some(ColorScheme::Dark));
    assert_eq!(parse_color_scheme("system"), Some(ColorScheme::System));
    assert_eq!(parse_color_scheme("invalid"), None);
}

#[test]
fn icon_raster_scale_uses_effective_output_policy() {
    assert_eq!(effective_icon_scale(Some(2.0), 1.0), 2);
    assert_eq!(effective_icon_scale(Some(1.5), 1.0), 2);
    assert_eq!(effective_icon_scale(None, 2.0), 2);
    assert_eq!(effective_icon_scale(Some(f32::NAN), 0.0), 1);
}

#[test]
fn builtin_scopes_are_fail_closed_allowlists() {
    let scopes = builtin_ipc_scopes();
    assert_eq!(scopes.len(), 8, "only the eight built-in component scopes");

    // Nora (ADR-0341) holds desktop observation, orchestration, settings, and
    // PickConfirm, and explicitly excludes QuitSession, ControlHostPower,
    // InjectInput, and policy/agent admin writes.
    let nora = scopes
        .get(tessera_protocol::LOCAL_NORA_SCOPE)
        .expect("built-in nora scope");
    assert!(
        nora.ops
            .as_deref()
            .unwrap()
            .contains(&tessera_protocol::ActorCapability::PickConfirm)
    );
    assert!(!nora.permits(&tessera_protocol::Command::Quit));
    assert!(!nora.permits(&tessera_protocol::Command::System {
        action: tessera_protocol::SystemAction::PowerOff,
    }));
    for capability in [
        tessera_protocol::ActorCapability::InjectInput,
        tessera_protocol::ActorCapability::QuitSession,
        tessera_protocol::ActorCapability::ControlHostPower,
        tessera_protocol::ActorCapability::WritePolicy,
    ] {
        assert!(!nora.ops.as_deref().unwrap().contains(&capability));
    }

    // The shell (ADR-0297) holds exactly what its components emit: window,
    // workspace, launch, notification and system operations. It cannot inject
    // input, capture, or reach Interaction Domain authority.
    let shell = scopes
        .get(tessera_protocol::LOCAL_SHELL_SCOPE)
        .expect("built-in shell scope");
    assert!(shell.permits(&tessera_protocol::Command::Close {
        id: tessera_desktop::window::WindowId(9),
    }));
    assert!(shell.permits(&tessera_protocol::Command::LaunchApp {
        desktop_id: "foot.desktop".into(),
        placement: None,
    }));
    assert!(!shell.permits(&tessera_protocol::Command::Quit));
    assert!(!shell.permits(&tessera_protocol::Command::System {
        action: tessera_protocol::SystemAction::Suspend,
    }));
    assert!(!shell.permits(&tessera_protocol::Command::MoveToWorkspace {
        window: tessera_desktop::window::WindowId(9),
        workspace: tessera_desktop::workspace::WorkspaceId(2),
    }));
    for capability in [
        tessera_protocol::ActorCapability::InjectInput,
        tessera_protocol::ActorCapability::CaptureOutput,
        tessera_protocol::ActorCapability::StreamOutput,
        tessera_protocol::ActorCapability::CreateInteractionDomain,
    ] {
        assert!(!shell.ops.as_deref().unwrap().contains(&capability));
    }

    // The idle daemon holds an idle inhibitor and powers the displays
    // (ADR-0271, ADR-0303): no window command, no capture, no settings.
    let idle = scopes
        .get(tessera_protocol::LOCAL_IDLE_SCOPE)
        .expect("built-in idle scope");
    assert_eq!(
        idle.ops.as_deref(),
        Some(
            &[
                tessera_protocol::ActorCapability::IdleInhibit,
                tessera_protocol::ActorCapability::ControlBacklight,
            ][..]
        )
    );
    assert!(idle.permits(&tessera_protocol::Command::System {
        action: tessera_protocol::SystemAction::SetOutputPower { powered: false },
    }));
    assert!(!idle.permits(&tessera_protocol::Command::Focus {
        id: tessera_desktop::window::WindowId(9),
        reveal: true,
    }));

    // The Settings scope observes and writes desktop settings and may focus
    // only windows it owns (`FocusOwnWindow`), never an arbitrary window.
    let settings = scopes
        .get(tessera_protocol::LOCAL_SETTINGS_SCOPE)
        .expect("built-in Settings scope");
    for op in tessera_protocol::ActorCapability::ALL_SETTINGS_WRITE {
        assert!(settings.pregrants(op), "Settings scope lacks {op:?}");
    }
    assert!(settings.pregrants(tessera_protocol::ActorCapability::ObserveSettings));
    assert!(settings.pregrants(tessera_protocol::ActorCapability::FocusOwnWindow));
    assert!(!settings.pregrants(tessera_protocol::ActorCapability::Focus));
    assert!(!settings.permits(&tessera_protocol::Command::Focus {
        id: tessera_desktop::window::WindowId(9),
        reveal: true,
    }));

    let owner = scopes
        .get(tessera_protocol::LOCAL_OWNER_ADMIN_SCOPE)
        .expect("built-in owner scope");
    assert!(owner.permits(&tessera_protocol::Command::Focus {
        id: tessera_desktop::window::WindowId(9),
        reveal: true,
    }));
    assert!(
        !owner.permits(&tessera_protocol::Command::LaunchInInteractionDomain {
            background_workspace: false,
            interaction_domain: tessera_authority::interaction_domain::InteractionDomainId(9),
            desktop_id: "foot.desktop".into(),
        })
    );
    assert!(!owner.permits(&tessera_protocol::Command::LaunchApp {
        desktop_id: "foot.desktop".into(),
        placement: None,
    }));
    assert!(!owner.permits(&tessera_protocol::Command::LaunchApp {
        desktop_id: "foot.desktop".into(),
        placement: Some(tessera_desktop::workspace::LaunchPlacement::Workspace {
            id: tessera_desktop::workspace::WorkspaceId(9),
        }),
    }));

    let agent_admin = scopes
        .get(tessera_protocol::LOCAL_AGENT_ADMIN_SCOPE)
        .expect("built-in agent administration scope");
    // Principal and grant management only: no desktop command.
    assert_eq!(agent_admin, &tessera_protocol::Scope::agent_admin());
    assert!(!agent_admin.permits(&tessera_protocol::Command::Focus {
        id: tessera_desktop::window::WindowId(9),
        reveal: true,
    }));

    let admin = scopes
        .get(tessera_protocol::LOCAL_INTERACTION_DOMAIN_ADMIN_SCOPE)
        .expect("built-in InteractionDomain recovery scope");
    assert!(
        admin.permits(&tessera_protocol::Command::LaunchInInteractionDomain {
            background_workspace: false,
            interaction_domain: tessera_authority::interaction_domain::InteractionDomainId(9),
            desktop_id: "foot.desktop".into(),
        })
    );
    assert!(!admin.permits(&tessera_protocol::Command::LaunchApp {
        desktop_id: "foot.desktop".into(),
        placement: None,
    }));
    assert!(!admin.permits(&tessera_protocol::Command::LaunchApp {
        desktop_id: "foot.desktop".into(),
        placement: Some(tessera_desktop::workspace::LaunchPlacement::Workspace {
            id: tessera_desktop::workspace::WorkspaceId(9),
        }),
    }));

    let portal = scopes
        .get(tessera_protocol::LOCAL_PORTAL_SCOPE)
        .expect("built-in portal scope");
    assert!(!portal.permits(&tessera_protocol::Command::System {
        action: tessera_protocol::SystemAction::ToggleMute,
    }));
}

/// The compositor side of the casting contract (ADR-0188) is already a subset
/// of the identity-bound `atrium-portal` scope: the virtual-output + stream
/// pair a `ScreenCast` `SourceType::VIRTUAL` session needs, plus output-scoped
/// input on a virtual connector and nothing on a physical one.
#[test]
fn portal_scope_covers_the_cast_contract() {
    let scopes = builtin_ipc_scopes();
    let portal = scopes
        .get(tessera_protocol::LOCAL_PORTAL_SCOPE)
        .expect("built-in portal scope");
    let ops = portal
        .ops
        .as_ref()
        .expect("portal scope is an explicit allowlist");
    assert!(ops.contains(&tessera_protocol::ActorCapability::ManageVirtualOutput));
    assert!(ops.contains(&tessera_protocol::ActorCapability::StreamOutput));

    // Output-scoped remote input is reachable through `ManageVirtualOutput`
    // for a virtual connector, and refused for a physical one without the
    // dedicated input operation (`[INV-ARCH-78]`).
    assert!(
        portal.permits(&tessera_protocol::Command::InjectOutputInput {
            connector: "VIRTUAL-1".into(),
            actions: vec![],
        })
    );
    assert!(
        !portal.permits(&tessera_protocol::Command::InjectOutputInput {
            connector: "eDP-1".into(),
            actions: vec![],
        })
    );
}

#[test]
fn interaction_domain_scope_expands_atomic_groups_before_authorizing() {
    let mut model = tessera_authority::interaction_domain::InteractionDomainModel::new();
    let agent = model.create_agent_interaction_domain(
        "agent",
        tessera_authority::interaction_domain::SeatCapabilities::POINTER_KEYBOARD,
    );
    let client = model.register_client(None);
    let first = tessera_desktop::window::WindowId(7);
    let sibling = tessera_desktop::window::WindowId(8);
    let group = model
        .create_interaction_group(
            client,
            &[first, sibling],
            tessera_authority::interaction_domain::HUMAN_INTERACTION_DOMAIN,
        )
        .unwrap();
    let action = tessera_protocol::InteractionDomainAction::Transact {
        expected_revision: None,
        mutations: vec![
            tessera_authority::interaction_domain::InteractionDomainMutation::TransferWindow {
                window: first,
                target: agent.interaction_domain,
                retain_source_as_observer: true,
                expected_members: None,
            },
        ],
    };
    let one_window = tessera_protocol::Scope {
        windows: Some(vec![first]),
        workspaces: None,
        outputs: None,
        interaction_domains: Some(vec![agent.interaction_domain]),
        ops: Some(vec![
            tessera_protocol::ActorCapability::TransactInteractionDomain,
        ]),
        ask_ops: None,
    };
    assert!(one_window.permits_interaction_domain_action(&action));
    assert!(
        authorize_interaction_domain_action_against_snapshot(
            &one_window,
            &action,
            &model.snapshot()
        )
        .is_err(),
        "an allowlisted member cannot smuggle its interaction-group sibling"
    );

    let complete_group = tessera_protocol::Scope {
        windows: Some(vec![first, sibling]),
        ..one_window
    };
    assert!(
        authorize_interaction_domain_action_against_snapshot(
            &complete_group,
            &action,
            &model.snapshot()
        )
        .is_ok()
    );
    let observe = tessera_protocol::InteractionDomainAction::Transact {
        expected_revision: None,
        mutations: vec![
            tessera_authority::interaction_domain::InteractionDomainMutation::SetObserver {
                group,
                interaction_domain: agent.interaction_domain,
                observe: true,
            },
        ],
    };
    assert!(
        authorize_interaction_domain_action_against_snapshot(
            &complete_group,
            &observe,
            &model.snapshot()
        )
        .is_ok()
    );
}

#[test]
fn automation_operation_names_accept_canonical_and_snake_case() {
    assert_eq!(
        tessera_protocol::ActorCapability::from_name("SetWindowGeometry"),
        Some(tessera_protocol::ActorCapability::SetWindowGeometry)
    );
    assert_eq!(
        tessera_protocol::ActorCapability::from_name("set_window_geometry"),
        Some(tessera_protocol::ActorCapability::SetWindowGeometry)
    );
    assert_eq!(
        tessera_protocol::ActorCapability::from_name("inject_input"),
        Some(tessera_protocol::ActorCapability::InjectInput)
    );
    assert_eq!(
        tessera_protocol::ActorCapability::from_name("control_audio_output"),
        Some(tessera_protocol::ActorCapability::ControlAudioOutput)
    );
    assert_eq!(
        tessera_protocol::ActorCapability::from_name("system_control"),
        None
    );
}

#[test]
fn builtin_scope_executables_cover_every_builtin_scope() {
    let portal = builtin_scope_executables(tessera_protocol::LOCAL_PORTAL_SCOPE).unwrap();
    assert_eq!(
        portal,
        vec![
            std::path::PathBuf::from("/usr/bin/xdg-desktop-portal-atrium"),
            std::path::PathBuf::from("/usr/libexec/xdg-desktop-portal-atrium"),
            std::path::PathBuf::from("/usr/lib/xdg-desktop-portal-atrium"),
            std::path::PathBuf::from("/usr/local/bin/xdg-desktop-portal-atrium"),
        ]
    );
    for admin in [
        tessera_protocol::LOCAL_OWNER_ADMIN_SCOPE,
        tessera_protocol::LOCAL_AGENT_ADMIN_SCOPE,
        tessera_protocol::LOCAL_INTERACTION_DOMAIN_ADMIN_SCOPE,
    ] {
        // The installed CLI, then the compositor's own executable (the CLI
        // of the build the compositor runs from), and nothing else.
        assert_eq!(
            builtin_scope_executables(admin).unwrap(),
            vec![
                std::path::PathBuf::from("/usr/bin/tessera"),
                std::path::PathBuf::from("/usr/local/bin/tessera"),
                std::env::current_exe().unwrap(),
            ],
            "{admin}"
        );
    }
    // The settings scope admits the installed binary and, in addition, only a
    // trusted sibling beside the compositor (verified for ownership and mode,
    // identical to `tessera-idle` and `tessera-shell`).
    let settings = builtin_scope_executables(tessera_protocol::LOCAL_SETTINGS_SCOPE).unwrap();
    assert_eq!(
        settings[..2],
        [
            std::path::PathBuf::from("/usr/bin/tessera-settings"),
            std::path::PathBuf::from("/usr/local/bin/tessera-settings"),
        ]
    );
    assert!(
        settings[2..]
            .iter()
            .all(|path| path.file_name() == Some(std::ffi::OsStr::new("tessera-settings"))),
        "{settings:?}"
    );
    // The idle scope admits the installed daemon, and in addition only the
    // trusted sibling the compositor itself spawns (absent in unit tests).
    let idle = builtin_scope_executables(tessera_protocol::LOCAL_IDLE_SCOPE).unwrap();
    assert_eq!(
        idle[..3],
        [
            std::path::PathBuf::from("/usr/bin/tessera-idle"),
            std::path::PathBuf::from("/usr/libexec/tessera-idle"),
            std::path::PathBuf::from("/usr/local/bin/tessera-idle"),
        ]
    );
    assert!(
        idle[3..]
            .iter()
            .all(|path| path.file_name() == Some(std::ffi::OsStr::new("tessera-idle"))),
        "{idle:?}"
    );
    let nora = builtin_scope_executables(tessera_protocol::LOCAL_NORA_SCOPE).unwrap();
    assert_eq!(
        nora[..3],
        [
            std::path::PathBuf::from("/usr/bin/tessera-nora"),
            std::path::PathBuf::from("/usr/libexec/tessera-nora"),
            std::path::PathBuf::from("/usr/local/bin/tessera-nora"),
        ]
    );
    assert!(
        nora[3..]
            .iter()
            .all(|path| path.file_name() == Some(std::ffi::OsStr::new("tessera-nora"))),
        "{nora:?}"
    );
    assert!(builtin_scope_executables("some-agent-scope").is_none());
}

#[test]
fn scope_exe_permitted_matches_literally_and_through_symlinks() {
    let dir = std::env::temp_dir().join(format!("tessera-scope-exe-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let real = dir.join("real-portal");
    std::fs::write(&real, b"#!/bin/true\n").unwrap();
    let link = dir.join("linked-portal");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let canonical_real = std::fs::canonicalize(&real).unwrap();

    // A literal entry matches; a symlinked entry matches the canonical peer
    // path the kernel reports through /proc/<pid>/exe.
    assert!(scope_exe_permitted(
        std::slice::from_ref(&link),
        &canonical_real
    ));
    assert!(scope_exe_permitted(
        std::slice::from_ref(&real),
        &canonical_real
    ));
    assert!(!scope_exe_permitted(&[dir.join("other")], &canonical_real));
    // An entry that does not resolve still compares literally.
    let missing = dir.join("missing");
    assert!(!scope_exe_permitted(&[missing], &canonical_real));

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn config_reload_classification_isolates_wallpaper_and_chrome_impacts() {
    let base = tessera_config::Config::parse("schema_version = 2\n").unwrap();

    // Wallpaper-only reload must not dirty compositor chrome, scene, or outputs.
    let wallpaper_only = tessera_config::Config::parse(
        "schema_version = 2\n[wallpaper]\nsource = \"/tmp/next.png\"\n",
    )
    .unwrap();
    assert_eq!(
        settings::classify_config_reload(Some(&base), Some(&wallpaper_only)),
        settings::ConfigReloadImpact::default()
    );

    // Output/VRR change sets display_changed without conflating unrelated fields.
    let display_change = tessera_config::Config::parse(
        "schema_version = 2\n[[output]]\nconnector = \"eDP-1\"\nvrr = \"auto\"\n",
    )
    .unwrap();
    let impact = settings::classify_config_reload(Some(&base), Some(&display_change));
    assert!(impact.display_changed);
    assert!(!impact.compositor_scene_changed);

    // Window shadow / layout changes affect compositor-drawn frames even when shell is idle.
    let layout_change =
        tessera_config::Config::parse("schema_version = 2\n[layout]\ngaps = 20\n").unwrap();
    let impact = settings::classify_config_reload(Some(&base), Some(&layout_change));
    assert!(impact.compositor_scene_changed);
    assert!(!impact.display_changed);

    // Hot-zone / appearance changes affect compositor chrome only when it is composing.
    let hot_zone_change =
        tessera_config::Config::parse("schema_version = 2\n[hot_zones]\nhover_dwell_ms = 220\n")
            .unwrap();
    let impact = settings::classify_config_reload(Some(&base), Some(&hot_zone_change));
    assert!(impact.compositor_chrome_changed);
    assert!(!impact.compositor_scene_changed);
    assert!(!impact.display_changed);
}

#[test]
fn damage_tracking_keeps_output_policy_and_chrome_dirty_independent() {
    let mut damage = DamageTracking::default();
    assert!(!damage.chrome_dirty());
    assert!(!damage.take_output_policy_dirty());

    damage.mark_output_policy_dirty();
    assert!(!damage.chrome_dirty());
    assert!(damage.take_output_policy_dirty());
    assert!(!damage.take_output_policy_dirty());

    damage.mark_chrome_dirty();
    assert!(damage.chrome_dirty());
    assert!(!damage.take_output_policy_dirty());
    damage.clear_chrome_dirty();
    assert!(!damage.chrome_dirty());
}
