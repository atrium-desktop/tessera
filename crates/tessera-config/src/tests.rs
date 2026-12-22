use super::*;
use tessera_desktop::keybind::Action;
use tessera_primitives::input::Mods as M;

#[test]
fn minimal_valid_config_loads() {
    let cfg = Config::parse("schema_version = 2\n").unwrap();
    assert_eq!(cfg.schema_version, 2);
    assert!(cfg.keybinds.is_empty());
    assert!(cfg.agent.lockdown, "agent IPC must fail closed by default");
    assert_eq!(cfg.audit.capacity, 4_096);
}

#[test]
fn cast_defaults_and_validation() {
    let defaults = Config::parse("schema_version = 2\n").unwrap();
    assert_eq!(defaults.cast, CastConfig::default());
    assert_eq!(defaults.cast.video_formats, DEFAULT_CAST_VIDEO_FORMATS);
    assert_eq!(defaults.cast.opening, CastOpening::Source);
    assert!(!defaults.cast.audio, "audio capture is opt-in");
    assert_eq!(defaults.cast.audio_source, CastAudioSource::System);
    assert_eq!(defaults.cast.audio_bitrate_kbps, 128);
    assert_eq!(defaults.cast.control_port, 7236);

    let configured = Config::parse(
        "schema_version = 2\n\
         [cast]\n\
         video_formats = \"00 00 02 10\"\n\
         source = \"pattern\"\n\
         opening = \"source\"\n\
         audio = true\n\
         audio_source = \"microphone\"\n\
         audio_bitrate_kbps = 192\n\
         fps = 60\n\
         control_port = 7236\n\
         rtp_port = 19000\n\
         settle_seconds = 2\n\
         session_timeout_seconds = 30\n",
    )
    .unwrap();
    assert_eq!(configured.cast.source, CastSource::Pattern);
    assert_eq!(configured.cast.opening, CastOpening::Source);
    assert!(configured.cast.audio);
    assert_eq!(configured.cast.audio_source, CastAudioSource::Microphone);
    assert_eq!(configured.cast.audio_bitrate_kbps, 192);
    assert_eq!(configured.cast.fps, 60);
    assert_eq!(configured.cast.video_formats, "00 00 02 10");

    for body in [
        "fps = 0",
        "fps = 121",
        "audio_bitrate_kbps = 31",
        "audio_bitrate_kbps = 513",
        "control_port = 80",
        "rtp_port = 0",
        "settle_seconds = 61",
        "session_timeout_seconds = 0",
        "video_formats = \"00\\n01\"",
    ] {
        assert!(
            Config::parse(&format!("schema_version = 2\n[cast]\n{body}\n")).is_err(),
            "invalid cast policy was accepted: {body}"
        );
    }
}

#[test]
fn network_backend_defaults_to_auto_and_accepts_explicit_choices() {
    use tessera_network::BackendChoice;

    let defaults = Config::parse("schema_version = 2\n").unwrap();
    assert_eq!(defaults.network, NetworkConfig::default());
    assert_eq!(defaults.network.backend, BackendChoice::Auto);

    for (text, expected) in [
        ("auto", BackendChoice::Auto),
        ("kestrel", BackendChoice::Kestrel),
        ("networkmanager", BackendChoice::NetworkManager),
    ] {
        let config = Config::parse(&format!(
            "schema_version = 2\n[network]\nbackend = \"{text}\"\n"
        ))
        .unwrap();
        assert_eq!(config.network.backend, expected);
    }

    for body in [
        "backend = \"mock\"",
        "backend = \"NetworkManager\"",
        "backend = \"network-manager\"",
        "bogus = true",
    ] {
        assert!(
            Config::parse(&format!("schema_version = 2\n[network]\n{body}\n")).is_err(),
            "invalid network policy was accepted: {body}"
        );
    }
}

#[test]
fn compositor_realtime_defaults_and_validation() {
    let defaults = Config::parse("schema_version = 2\n").unwrap();
    // Realtime scheduling is on by default (graceful degradation when the
    // kernel/unit forbids it).
    assert!(defaults.compositor.realtime);
    let s = &defaults.compositor.scheduling;
    // Pinning is *off* by default: the frame loop's one serial burst of work
    // needs the scheduler's freedom to use a second core, and its protection
    // from a compile is priority, not affinity.
    assert!(!s.pin_frame);
    assert_eq!(s.pin_cpu, None);
    assert_eq!(s.rt_priority, 10);
    assert_eq!(s.frame_nice, -10);
    assert_eq!(s.watchdog_ms, 100);
    // Only the resident hot set is locked; `MCL_FUTURE` would make the
    // compositor's own growth unreclaimable under the memory pressure a
    // compile creates.
    assert_eq!(s.memory_lock, MemoryLockConfig::Current);

    let configured = Config::parse(
        "schema_version = 2\n\
         [compositor]\n\
         realtime = true\n\
         [compositor.scheduling]\n\
         pin_frame = true\n\
         pin_cpu = 2\n\
         rt_priority = 20\n\
         frame_nice = -15\n\
         watchdog_ms = 250\n\
         memory_lock = \"all\"\n",
    )
    .unwrap();
    assert!(configured.compositor.realtime);
    let s = &configured.compositor.scheduling;
    assert!(s.pin_frame);
    assert_eq!(s.pin_cpu, Some(2));
    assert_eq!(s.rt_priority, 20);
    assert_eq!(s.frame_nice, -15);
    assert_eq!(s.watchdog_ms, 250);
    assert_eq!(s.memory_lock, MemoryLockConfig::All);

    // Every memory-lock spelling round-trips.
    for (name, expected) in [
        ("current", MemoryLockConfig::Current),
        ("all", MemoryLockConfig::All),
        ("off", MemoryLockConfig::Off),
    ] {
        let parsed = Config::parse(&format!(
            "schema_version = 2\n[compositor.scheduling]\nmemory_lock = \"{name}\"\n"
        ))
        .unwrap();
        assert_eq!(parsed.compositor.scheduling.memory_lock, expected);
    }

    // Disabling realtime keeps a valid plan with default sub-values.
    let off = Config::parse(
        "schema_version = 2\n\
         [compositor]\n\
         realtime = false\n",
    )
    .unwrap();
    assert!(!off.compositor.realtime);

    // Out-of-range knobs are rejected.
    for body in [
        "rt_priority = 0",
        "rt_priority = 100",
        "frame_nice = 20",
        "frame_nice = -21",
        "watchdog_ms = 0",
        "memory_lock = \"sometimes\"",
    ] {
        assert!(
            Config::parse(&format!(
                "schema_version = 2\n\
                 [compositor]\n\
                 realtime = true\n\
                 [compositor.scheduling]\n\
                 {body}\n"
            ))
            .is_err(),
            "invalid scheduling policy was accepted: {body}"
        );
    }

    // Unrecognized scheduling keys are rejected (deny_unknown_fields).
    assert!(
        Config::parse(
            "schema_version = 2\n\
             [compositor.scheduling]\n\
             bogus = true\n"
        )
        .is_err(),
        "unknown scheduling key was accepted"
    );
}

#[test]
fn audit_ring_capacity_parses_and_validates() {
    let configured = Config::parse(
        "schema_version = 2\n\
         [audit]\n\
         capacity = 8192\n",
    )
    .unwrap();
    assert_eq!(configured.audit.capacity, 8_192);

    for body in ["capacity = 32", "capacity = 100000"] {
        assert!(
            Config::parse(&format!("schema_version = 2\n[audit]\n{body}\n")).is_err(),
            "invalid audit capacity was accepted: {body}"
        );
    }
}

#[test]
fn night_light_defaults_off_and_parses_schedule() {
    let defaults = Config::parse("schema_version = 2\n").unwrap();
    assert!(!defaults.night_light.enable);
    assert_eq!(defaults.night_light.temperature, 4000);

    let configured = Config::parse(
        "schema_version = 2\n\
         [night_light]\n\
         enable = true\n\
         temperature = 3400\n\
         start = \"19:00\"\n\
         end = \"07:00\"\n",
    )
    .unwrap();
    assert!(configured.night_light.enable);
    assert_eq!(configured.night_light.temperature, 3400);
    assert_eq!(configured.night_light.start.as_deref(), Some("19:00"));
}

#[test]
fn night_light_rejects_bad_temperature_and_half_schedule() {
    assert!(
        Config::parse("schema_version = 2\n[night_light]\ntemperature = 100\n").is_err(),
        "below the Kelvin floor is a diagnostic"
    );
    assert!(
        Config::parse("schema_version = 2\n[night_light]\nstart = \"19:00\"\n").is_err(),
        "a schedule needs both ends"
    );
    assert!(
        Config::parse("schema_version = 2\n[night_light]\nstart = \"7pm\"\nend = \"07:00\"\n")
            .is_err(),
        "strict HH:MM only"
    );
}

#[test]
fn appearance_defaults_to_no_preference() {
    let cfg = Config::parse("schema_version = 2\n").unwrap();
    assert_eq!(cfg.appearance.color_scheme, ColorScheme::System);
}

#[test]
fn idle_policy_defaults_parses_and_enforces_security_order() {
    let defaults = Config::parse("schema_version = 2\n").unwrap();
    assert_eq!(defaults.idle, PowerProfiles::default());

    let configured = Config::parse(
        "schema_version = 2\n\
         [idle]\n\
         enabled = true\n\
         dim_after_seconds = 120\n\
         lock_after_seconds = 300\n\
         display_off_after_seconds = 360\n\
         suspend_after_seconds = 900\n\
         dim_percent = 25\n",
    )
    .unwrap();
    assert_eq!(configured.idle.active, "imported");
    let imported = configured.idle.find("imported").unwrap();
    assert_eq!(imported.plugged_in, imported.battery);
    assert_eq!(imported.battery.lock_after_seconds, 300);
    assert_eq!(imported.battery.off_after_lock_seconds, 60);
    assert_eq!(imported.battery.suspend_after_seconds, 900);
    assert_eq!(imported.battery.dim_percent, 25);

    let invalid = Config::parse(
        "schema_version = 2\n\
         [idle]\n\
         lock_after_seconds = 0\n\
         display_off_after_seconds = 0\n",
    )
    .unwrap_err();
    assert!(invalid.iter().any(|diagnostic| {
        diagnostic.field.as_deref() == Some("idle")
            && diagnostic.message.contains("locking must be enabled")
    }));
}

#[test]
fn battery_warnings_default_parse_and_enforce_order() {
    let defaults = Config::parse("schema_version = 2\n").unwrap();
    assert_eq!(defaults.battery, BatterySettings::default());

    let configured = Config::parse(
        "schema_version = 2\n\
         [battery]\n\
         warn_at = [25, 10, 5]\n",
    )
    .unwrap();
    assert_eq!(configured.battery.warn_at, vec![25, 10, 5]);

    let disabled = Config::parse(
        "schema_version = 2\n\
         [battery]\n\
         warn_at = []\n",
    )
    .unwrap();
    assert!(disabled.battery.warn_at.is_empty());

    let invalid = Config::parse(
        "schema_version = 2\n\
         [battery]\n\
         warn_at = [5, 20]\n",
    )
    .unwrap_err();
    assert!(invalid.iter().any(|diagnostic| {
        diagnostic.field.as_deref() == Some("battery")
            && diagnostic.message.contains("strictly descending")
    }));
}

#[test]
fn config_store_persists_idle_policy_without_losing_other_sections() {
    let path = temp_config_path("idle-policy");
    std::fs::write(
        &path,
        "schema_version = 2\n\n# keep this\n[ui]\nreduced_motion = true\n",
    )
    .unwrap();
    let mut settings = PowerProfiles::default();
    settings.profiles[0].battery = IdleSettings {
        enabled: false,
        dim_after_seconds: 60,
        lock_after_seconds: 120,
        off_after_lock_seconds: 180,
        suspend_after_seconds: 600,
        dim_percent: 20,
    };
    ConfigStore::new(&path)
        .apply(ConfigEdit::SetIdle {
            settings: settings.clone(),
        })
        .unwrap();
    let contents = std::fs::read_to_string(&path).unwrap();
    assert!(contents.contains("# keep this"));
    let config = load(&path).unwrap().expect("updated config");
    assert_eq!(config.idle, settings);
    assert!(config.ui.reduced_motion);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn appearance_material_defaults_to_opaque_and_parses_every_material() {
    let cfg = Config::parse("schema_version = 2\n").unwrap();
    assert_eq!(cfg.appearance.material, Material::Opaque);
    for (spelling, material) in [
        ("opaque", Material::Opaque),
        ("translucent", Material::Translucent),
        ("frosted", Material::Frosted),
        ("liquid-glass", Material::LiquidGlass),
    ] {
        let cfg = Config::parse(&format!(
            "schema_version = 2\n[appearance]\nmaterial = \"{spelling}\"\n"
        ))
        .unwrap();
        assert_eq!(cfg.appearance.material, material);
        assert_eq!(material.as_str(), spelling, "writer and parser agree");
        assert_eq!(cfg.desktop_preferences().material, material);
    }
    assert!(Config::parse("schema_version = 2\n[appearance]\nmaterial = \"glass\"\n").is_err());
}

#[test]
fn appearance_material_power_defaults_parse_and_validate() {
    use tessera_desktop::settings::MaterialPowerPolicy;
    let cfg = Config::parse("schema_version = 2\n").unwrap();
    assert_eq!(
        cfg.appearance.material_power,
        MaterialPowerPolicy::default()
    );
    let cfg = Config::parse(
        "schema_version = 2\n[appearance.material_power]\non_battery = \"translucent\"\nlow_battery_percent = 30\n",
    )
    .unwrap();
    let power = cfg.desktop_preferences().material_power;
    assert_eq!(power.on_battery, Material::Translucent);
    assert_eq!(power.low_battery_percent, 30);
    assert_eq!(
        power.low_battery,
        MaterialPowerPolicy::default().low_battery,
        "an omitted rule keeps its default"
    );
    assert!(
        Config::parse("schema_version = 2\n[appearance.material_power]\nlow_battery_percent = 0\n")
            .is_err()
    );
    assert!(
        Config::parse("schema_version = 2\n[appearance.material_power]\non_battery = \"glass\"\n")
            .is_err()
    );
}

#[test]
fn appearance_color_scheme_parses_portal_vocabulary() {
    let cfg = Config::parse("schema_version = 2\n[appearance]\ncolor_scheme = \"dark\"\n").unwrap();
    assert_eq!(cfg.appearance.color_scheme, ColorScheme::Dark);
    let cfg =
        Config::parse("schema_version = 2\n[appearance]\ncolor_scheme = \"light\"\n").unwrap();
    assert_eq!(cfg.appearance.color_scheme, ColorScheme::Light);
    assert!(Config::parse("schema_version = 2\n[appearance]\ncolor_scheme = \"neon\"\n").is_err());
}

#[test]
fn ui_icon_theme_is_a_declared_configuration_field() {
    let cfg = Config::parse("schema_version = 2\n[ui]\nicon_theme = \"Papirus-Dark\"\n").unwrap();
    assert_eq!(cfg.ui.icon_theme.as_deref(), Some("Papirus-Dark"));
}

#[test]
fn desktop_preferences_resolve_the_complete_config_profile() {
    let cfg = Config::parse(
        "schema_version = 2\n\
         [appearance]\n\
         color_scheme = \"dark\"\n\
         accent_color = \"#3366FF\"\n\
         contrast = \"high\"\n\
         font_name = \"Inter 11\"\n\
         monospace_font_name = \"Iosevka 11\"\n\
         text_scale = 1.25\n\
         [ui]\n\
         reduced_motion = true\n\
         icon_theme = \"Papirus\"\n\
         cursor_theme = \"Bibata\"\n\
         cursor_size = 32\n",
    )
    .unwrap();
    let preferences = cfg.desktop_preferences();
    assert_eq!(preferences.color_scheme, ColorScheme::Dark);
    assert_eq!(preferences.accent_color.unwrap().to_hex(), "#3366FF");
    assert_eq!(preferences.contrast, Contrast::High);
    assert!(preferences.reduced_motion);
    assert_eq!(preferences.font_name, "Inter 11");
    assert_eq!(preferences.monospace_font_name, "Iosevka 11");
    assert_eq!(preferences.text_scale, 1.25);
    assert_eq!(preferences.icon_theme, "Papirus");
    assert_eq!(preferences.cursor_theme, "Bibata");
    assert_eq!(preferences.cursor_size, 32);
}

#[test]
fn desktop_preferences_reject_invalid_values_at_parse_time() {
    for body in [
        "[appearance]\naccent_color = \"blue\"\n",
        "[appearance]\ntext_scale = 8.0\n",
        "[appearance]\nfont_name = \"\"\n",
        "[ui]\ncursor_size = 4\n",
        "[ui]\nicon_theme = \"\"\n",
    ] {
        assert!(Config::parse(&format!("schema_version = 2\n{body}")).is_err());
    }
}

#[test]
fn editing_inline_preferences_preserves_ui_policy_and_clears_overrides() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(
        &path,
        r##"schema_version = 2
ui = { window_decorations = "client-side" }
appearance = { theme = "forest", accent_color = "#123456" }
accessibility = { visual = { high_contrast = true } }
"##,
    )
    .unwrap();
    let store = ConfigStore::new(&path);
    let mut preferences = DesktopPreferences::default();
    preferences.material_power.low_battery_percent = 17;
    for preferences in [preferences, DesktopPreferences::default()] {
        let commit = store
            .apply_snapshot(ConfigEdit::SetDesktopPreferences {
                preferences: preferences.clone(),
            })
            .unwrap();
        assert_eq!(commit.config.desktop_preferences(), preferences);
        assert_eq!(
            commit.config.ui.window_decorations,
            tessera_desktop::window::DecorationPolicy::ClientSide
        );
    }
}

#[test]
fn config_store_persists_desktop_preferences_without_losing_ui_policy() {
    let path = temp_config_path("desktop-preferences");
    std::fs::write(
        &path,
        "schema_version = 2\n\
         # keep this policy and comment\n\
         [ui]\n\
         window_decorations = \"client-side\"\n",
    )
    .unwrap();
    let preferences = DesktopPreferences {
        color_scheme: ColorScheme::Light,
        theme: None,
        accent_color: Some(AccentColor {
            red: 51,
            green: 102,
            blue: 255,
        }),
        contrast: Contrast::High,
        material: Material::LiquidGlass,
        material_power: tessera_desktop::settings::MaterialPowerPolicy {
            on_battery: Material::Frosted,
            low_battery: Material::Opaque,
            low_battery_percent: 15,
            power_saver: Material::Translucent,
        },
        reduced_motion: true,
        font_name: "Inter 11".into(),
        monospace_font_name: "Iosevka 11".into(),
        text_scale: 1.2,
        icon_theme: "Papirus".into(),
        cursor_theme: "Bibata".into(),
        cursor_size: 36,
        accessibility: Default::default(),
    };
    ConfigStore::new(&path)
        .apply(ConfigEdit::SetDesktopPreferences {
            preferences: preferences.clone(),
        })
        .unwrap();
    let contents = std::fs::read_to_string(&path).unwrap();
    assert!(contents.contains("# keep this policy and comment"));
    assert!(contents.contains("window_decorations = \"client-side\""));
    assert_eq!(
        load(&path)
            .unwrap()
            .expect("updated config")
            .desktop_preferences(),
        preferences
    );
    std::fs::remove_file(path).unwrap();
}

#[test]
fn dock_defaults_to_an_empty_user_owned_strip() {
    let cfg = Config::parse("schema_version = 2\n").unwrap();
    assert!(cfg.dock.pinned.is_empty());
    assert!(!cfg.dock.autopopulate);
}

#[test]
fn removed_dock_autohide_keys_are_rejected_by_parse() {
    for line in [
        "autohide = true",
        "autohide_timeout = 0.8",
        "autohide_dwell = 0.25",
    ] {
        let input = format!("schema_version = 2\n[dock]\n{line}\n");
        assert!(
            Config::parse(&input).is_err(),
            "expected [dock] `{line}` to be rejected"
        );
    }
}

#[test]
fn dock_autopopulation_remains_an_explicit_opt_in() {
    let cfg = Config::parse(
        "schema_version = 2\n\
             [dock]\n\
             autopopulate = true\n",
    )
    .unwrap();
    assert!(cfg.dock.autopopulate);
}

#[test]
fn dock_position_defaults_to_bottom_and_parses_kebab_case_edges() {
    let cfg = Config::parse("schema_version = 2\n").unwrap();
    assert_eq!(
        cfg.dock.position,
        tessera_desktop::dock::DockPosition::Bottom
    );

    for (spelling, want) in [
        ("top", tessera_desktop::dock::DockPosition::Top),
        ("left", tessera_desktop::dock::DockPosition::Left),
        ("bottom", tessera_desktop::dock::DockPosition::Bottom),
        ("right", tessera_desktop::dock::DockPosition::Right),
    ] {
        let cfg = Config::parse(&format!(
            "schema_version = 2\n[dock]\nposition = \"{spelling}\"\n"
        ))
        .unwrap();
        assert_eq!(cfg.dock.position, want, "position = {spelling:?}");
    }
}

#[test]
fn dock_position_rejects_unknown_spellings() {
    for spelling in ["floating", "BOTTOM", "center"] {
        assert!(
            Config::parse(&format!(
                "schema_version = 2\n[dock]\nposition = \"{spelling}\"\n"
            ))
            .is_err(),
            "position = {spelling:?} must be rejected"
        );
    }
}

#[test]
fn hot_zones_config_validates_places_and_component_capabilities() {
    use tessera_desktop::dock::DockPosition;
    use tessera_desktop::hot_zone::{Corner, HotZoneTarget, HotZoneTrigger};
    // Valid explicit bindings
    let cfg = Config::parse(
        "schema_version = 2\n\
         [hot_zones]\n\
         proximity_px = 64.0\n\
         hover_dwell_ms = 120\n\
         [[hot_zones.binding]]\n\
         edge = \"top\"\n\
         target = \"dock\"\n\
         [[hot_zones.binding]]\n\
         corner = \"top-left\"\n\
         target = \"vista\"\n\
         [[hot_zones.binding]]\n\
         corner = \"bottom-right\"\n\
         target = \"show-desktop\"\n",
    )
    .unwrap();
    let policy = cfg.hot_zones.resolve(cfg.dock.position);
    assert_eq!(policy.proximity_px, 64.0);
    assert_eq!(policy.hover_dwell_ms, 120);
    assert_eq!(policy.dock_edge(), Some(DockPosition::Top));
    assert_eq!(
        policy
            .binding_at_corner(Corner::BottomRight)
            .map(|b| (b.target, b.trigger)),
        Some((HotZoneTarget::ShowDesktop, HotZoneTrigger::Click))
    );

    // Dock cannot mount on a corner
    assert!(
        Config::parse(
            "schema_version = 2\n\
             [[hot_zones.binding]]\n\
             corner = \"top-left\"\n\
             target = \"dock\"\n",
        )
        .is_err()
    );

    // Overlapping edge offsets are rejected
    assert!(
        Config::parse(
            "schema_version = 2\n\
             [[hot_zones.binding]]\n\
             edge = \"top\"\n\
             at = 0.5\n\
             target = \"skylight\"\n\
             [[hot_zones.binding]]\n\
             edge = \"top\"\n\
             at = 0.52\n\
             target = \"vista\"\n",
        )
        .is_err()
    );
}

#[test]
fn config_store_writes_the_dock_minimize_animation() {
    let path = temp_config_path("dock-minimize");
    let original = "schema_version = 2\n\n[dock]\nminimize_animation = \"genie\"\n";
    std::fs::write(&path, original).unwrap();
    ConfigStore::new(&path)
        .apply(ConfigEdit::SetDockMinimizeAnimation {
            style: tessera_desktop::dock::MinimizeAnimationStyle::Scale,
        })
        .unwrap();
    let cfg = load(&path).unwrap().expect("file still valid");
    assert_eq!(
        cfg.dock.minimize_animation,
        tessera_desktop::dock::MinimizeAnimationStyle::Scale
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn dock_minimize_animation_defaults_to_genie_and_parses_every_style() {
    use tessera_desktop::dock::MinimizeAnimationStyle;
    let cfg = Config::parse("schema_version = 2\n").unwrap();
    assert_eq!(cfg.dock.minimize_animation, MinimizeAnimationStyle::Genie);

    for (spelling, want) in [
        ("genie", MinimizeAnimationStyle::Genie),
        ("scale", MinimizeAnimationStyle::Scale),
        ("suck", MinimizeAnimationStyle::Suck),
    ] {
        let cfg = Config::parse(&format!(
            "schema_version = 2\n[dock]\nminimize_animation = \"{spelling}\"\n"
        ))
        .unwrap();
        assert_eq!(
            cfg.dock.minimize_animation, want,
            "minimize_animation = {spelling:?}"
        );
    }

    assert!(
        Config::parse("schema_version = 2\n[dock]\nminimize_animation = \"magic\"\n").is_err(),
        "unknown styles must be rejected"
    );
}

#[test]
fn config_store_writes_the_dock_minimize_animation_without_touching_pins() {
    let path = temp_config_path("dock-minimize-animation");
    let original = "schema_version = 2\n\n[dock]\npinned = [\"a.desktop\"]\nposition = \"left\"\n";
    std::fs::write(&path, original).unwrap();
    ConfigStore::new(&path)
        .apply(ConfigEdit::SetDockMinimizeAnimation {
            style: tessera_desktop::dock::MinimizeAnimationStyle::Suck,
        })
        .unwrap();
    let cfg = load(&path).unwrap().expect("file still valid");
    assert_eq!(
        cfg.dock.minimize_animation,
        tessera_desktop::dock::MinimizeAnimationStyle::Suck
    );
    assert_eq!(cfg.dock.pinned, vec!["a.desktop"], "pins survive the edit");
    assert_eq!(
        cfg.dock.position,
        tessera_desktop::dock::DockPosition::Left,
        "position survives the edit"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn the_removed_status_hud_table_is_rejected_as_an_unknown_field() {
    // The display-only status HUD was removed with its `[hud]` table
    // (ADR-0213). A stale `[hud]` key must fail loudly: silently ignoring it
    // would leave a user believing they had configured a surface that no
    // longer exists.
    let diagnostics = Config::parse("schema_version = 2\n[hud]\nenabled = false\n").unwrap_err();
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| format!("{diagnostic:?}").contains("hud")),
        "the diagnostic names the stale table: {diagnostics:?}"
    );
}

fn temp_config_path(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "tessera-config-test-{}-{tag}.toml",
        std::process::id()
    ))
}

#[test]
fn config_store_preserves_other_content_and_comments() {
    let path = temp_config_path("preserve");
    let original = "schema_version = 2\n\n# my apps\n[dock]\nminimize_animation = \"genie\"\n\n[ui]\nreduced_motion = true\n";
    std::fs::write(&path, original).unwrap();
    ConfigStore::new(&path)
        .apply(ConfigEdit::SetDockMinimizeAnimation {
            style: tessera_desktop::dock::MinimizeAnimationStyle::Scale,
        })
        .unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("# my apps"), "comment survives: {text}");
    let cfg = load(&path).unwrap().expect("file still valid");
    assert_eq!(
        cfg.dock.minimize_animation,
        tessera_desktop::dock::MinimizeAnimationStyle::Scale
    );
    assert!(cfg.ui.reduced_motion, "untouched section survives");
    let _ = std::fs::remove_file(&path);
}

#[test]
fn config_store_does_not_overwrite_invalid_toml() {
    let path = temp_config_path("invalid");
    std::fs::write(&path, "schema_version = [unterminated\n").unwrap();
    let err = ConfigStore::new(&path)
        .apply(ConfigEdit::SetDockMinimizeAnimation {
            style: tessera_desktop::dock::MinimizeAnimationStyle::Scale,
        })
        .unwrap_err();
    assert!(matches!(err, LoadError::Invalid { .. }), "{err}");
    // The invalid file must not be overwritten.
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "schema_version = [unterminated\n"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn config_store_validates_the_complete_document_before_replacing_it() {
    let path = temp_config_path("invalid-schema");
    let original = "schema_version = 99\n";
    std::fs::write(&path, original).unwrap();
    let err = ConfigStore::new(&path)
        .apply(ConfigEdit::SetDockMinimizeAnimation {
            style: tessera_desktop::dock::MinimizeAnimationStyle::Scale,
        })
        .unwrap_err();
    assert!(matches!(err, LoadError::Invalid { .. }), "{err}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn config_store_rejects_an_invalid_edit_without_replacing_a_valid_document() {
    let path = temp_config_path("invalid-edit");
    let original = "schema_version = 2\n\n# keep this\n[ui]\nreduced_motion = true\n";
    std::fs::write(&path, original).unwrap();
    let err = ConfigStore::new(&path)
        .apply(ConfigEdit::SetOutput {
            settings: tessera_desktop::settings::DisplaySettings {
                connector: String::new(),
                role: Some(tessera_desktop::output::OutputRole::Extend),
                mode: Some(tessera_desktop::output::ModeSpec {
                    width: 1920,
                    height: 1080,
                    refresh_hz: Some(60),
                }),
                scale: Some(5.0),
                position: Some(tessera_primitives::Point::default()),
                primary: true,
                vrr: None,
                tentative: false,
            },
        })
        .unwrap_err();
    assert!(matches!(err, LoadError::Invalid { .. }), "{err}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn config_store_composes_typed_edits_without_losing_fields() {
    let path = temp_config_path("composed-edits");
    let _ = std::fs::remove_file(&path);
    let store = ConfigStore::new(&path);
    store
        .apply(ConfigEdit::SetDockMinimizeAnimation {
            style: tessera_desktop::dock::MinimizeAnimationStyle::Suck,
        })
        .unwrap();
    let touchpad = TouchpadConfig {
        natural_scroll: true,
        pointer_speed: 0.25,
        ..TouchpadConfig::default()
    };
    let mouse = tessera_primitives::input::MouseConfig {
        pointer_speed: -0.3,
        scroll_speed: 2.0,
        ..tessera_primitives::input::MouseConfig::default()
    };
    let keyboard = tessera_primitives::input::KeyboardConfig {
        repeat_rate: 40,
        repeat_delay_ms: 180,
    };
    store
        .apply(ConfigEdit::SetInput {
            touchpad,
            mouse,
            keyboard,
            mappings: Vec::new(),
        })
        .unwrap();
    store
        .apply(ConfigEdit::SetOutput {
            settings: tessera_desktop::settings::DisplaySettings {
                connector: "DP-1".into(),
                role: Some(tessera_desktop::output::OutputRole::Extend),
                mode: Some(tessera_desktop::output::ModeSpec {
                    width: 1920,
                    height: 1080,
                    refresh_hz: Some(60),
                }),
                scale: Some(1.0),
                position: Some(tessera_primitives::Point::default()),
                primary: true,
                vrr: None,
                tentative: false,
            },
        })
        .unwrap();

    let config = store.load().unwrap().unwrap();
    assert_eq!(store.path(), path);
    assert_eq!(
        config.dock.minimize_animation,
        tessera_desktop::dock::MinimizeAnimationStyle::Suck
    );
    assert_eq!(config.input.touchpad, touchpad);
    assert_eq!(config.input.mouse, mouse);
    assert_eq!(config.input.keyboard, keyboard);
    assert_eq!(config.outputs.len(), 1);
    assert_eq!(config.outputs[0].connector, "DP-1");
    let _ = std::fs::remove_file(&path);
}

#[test]
fn touchpad_config_parses_defaults_and_rejects_bad_speed() {
    let defaults = Config::parse("schema_version = 2\n").unwrap();
    assert_eq!(defaults.input.touchpad, TouchpadConfig::default());
    assert!(defaults.input.touchpad.natural_scroll);
    assert_eq!(
        defaults.input.mouse,
        tessera_primitives::input::MouseConfig::default()
    );
    assert_eq!(
        defaults.input.keyboard,
        tessera_primitives::input::KeyboardConfig::default()
    );

    let cfg = Config::parse(
        "schema_version = 2\n\
             [input.touchpad]\n\
             natural_scroll = true\n\
             tap_to_click = false\n\
             tap_and_drag = false\n\
             drag_lock = true\n\
             disable_while_typing = false\n\
             pointer_speed = 0.35\n\
             scroll_speed = 1.5\n\
             scroll_method = \"edge\"\n",
    )
    .unwrap();
    assert!(cfg.input.touchpad.natural_scroll);
    assert!(!cfg.input.touchpad.tap_to_click);
    assert_eq!(cfg.input.touchpad.pointer_speed, 0.35);
    assert_eq!(cfg.input.touchpad.scroll_speed, 1.5);
    assert_eq!(cfg.input.touchpad.scroll_method, TouchpadScrollMethod::Edge);

    let err =
        Config::parse("schema_version = 2\n[input.touchpad]\npointer_speed = 1.5\n").unwrap_err();
    assert!(
        err.iter()
            .any(|d| d.field.as_deref() == Some("input.touchpad.pointer_speed"))
    );
    let err =
        Config::parse("schema_version = 2\n[input.touchpad]\nscroll_speed = 0.0\n").unwrap_err();
    assert!(
        err.iter()
            .any(|d| d.field.as_deref() == Some("input.touchpad.scroll_speed"))
    );
}

#[test]
fn mouse_and_keyboard_tables_parse_and_validate() {
    let cfg = Config::parse(
        "schema_version = 2\n\
             [input.mouse]\n\
             natural_scroll = true\n\
             pointer_speed = -0.5\n\
             scroll_speed = 3.0\n\
             [input.keyboard]\n\
             repeat_rate = 40\n\
             repeat_delay_ms = 300\n",
    )
    .unwrap();
    assert!(cfg.input.mouse.natural_scroll);
    assert_eq!(cfg.input.mouse.pointer_speed, -0.5);
    assert_eq!(cfg.input.mouse.scroll_speed, 3.0);
    assert_eq!(cfg.input.keyboard.repeat_rate, 40);
    assert_eq!(cfg.input.keyboard.repeat_delay_ms, 300);

    for (field, document) in [
        ("input.mouse.pointer_speed", "pointer_speed = 1.5\n"),
        ("input.mouse.scroll_speed", "scroll_speed = 20.0\n"),
        ("input.keyboard.repeat_rate", "repeat_rate = 500\n"),
        ("input.keyboard.repeat_delay_ms", "repeat_delay_ms = 0\n"),
    ] {
        let table = match field {
            "input.mouse.pointer_speed" | "input.mouse.scroll_speed" => "mouse",
            _ => "keyboard",
        };
        let err =
            Config::parse(&format!("schema_version = 2\n[input.{table}]\n{document}")).unwrap_err();
        assert!(
            err.iter().any(|d| d.field.as_deref() == Some(field)),
            "{field}: {err:?}"
        );
    }
}

#[test]
fn absolute_input_mappings_parse_and_validate() {
    let cfg = Config::parse(
        "schema_version = 2\n\
         [[input.mapping]]\n\
         device = \"Wacom One by Wacom S\"\n\
         output = \"HDMI-A-1\"\n\
         [[input.mapping]]\n\
         device = \"ELAN Touchscreen\"\n\
         output = \"eDP-1\"\n",
    )
    .unwrap();
    assert_eq!(cfg.input.mappings.len(), 2);
    assert_eq!(cfg.input.mappings[0].device, "Wacom One by Wacom S");
    assert_eq!(cfg.input.mappings[0].output, "HDMI-A-1");

    let duplicate = Config::parse(
        "schema_version = 2\n\
         [[input.mapping]]\n\
         device = \"Touch\"\n\
         output = \"DP-1\"\n\
         [[input.mapping]]\n\
         device = \"Touch\"\n\
         output = \"DP-2\"\n",
    )
    .unwrap_err();
    assert!(
        duplicate
            .iter()
            .any(|d| d.message.contains("duplicate device binding"))
    );

    let empty = Config::parse(
        "schema_version = 2\n\
         [[input.mapping]]\n\
         device = \"\"\n\
         output = \"\"\n",
    )
    .unwrap_err();
    assert!(empty.iter().any(|d| {
        d.field
            .as_deref()
            .is_some_and(|field| field.ends_with(".device"))
    }));
}

#[test]
fn config_store_sets_input_profile_and_preserves_other_content() {
    let path = temp_config_path("input");
    let original = "schema_version = 2\n\n# keep this\n[ui]\nreduced_motion = true\n\
                    [[input.mapping]]\n\
                    device = \"Wacom One\"\n\
                    output = \"HDMI-A-1\"\n";
    std::fs::write(&path, original).unwrap();
    let profile = TouchpadConfig {
        natural_scroll: true,
        tap_to_click: false,
        tap_and_drag: false,
        drag_lock: true,
        disable_while_typing: false,
        pointer_speed: -0.4,
        scroll_speed: 1.5,
        scroll_method: TouchpadScrollMethod::Edge,
    };
    let mouse = tessera_primitives::input::MouseConfig {
        natural_scroll: true,
        pointer_speed: 0.5,
        scroll_speed: 0.75,
    };
    let keyboard = tessera_primitives::input::KeyboardConfig {
        repeat_rate: 30,
        repeat_delay_ms: 400,
    };
    ConfigStore::new(&path)
        .apply(ConfigEdit::SetInput {
            touchpad: profile,
            mouse,
            keyboard,
            mappings: vec![tessera_primitives::input::InputMapping {
                device: "Wacom One".into(),
                output: "HDMI-A-1".into(),
            }],
        })
        .unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("# keep this"), "comment survives: {text}");
    let cfg = load(&path).unwrap().expect("file remains loadable");
    assert_eq!(cfg.input.touchpad, profile);
    assert_eq!(cfg.input.mouse, mouse);
    assert_eq!(cfg.input.keyboard, keyboard);
    assert!(cfg.ui.reduced_motion);
    assert_eq!(cfg.input.mappings.len(), 1);
    assert_eq!(cfg.input.mappings[0].device, "Wacom One");
    let _ = std::fs::remove_file(&path);
}

#[test]
fn missing_schema_version_is_rejected() {
    let err = Config::parse("").unwrap_err();
    assert_eq!(err.len(), 1);
    assert!(
        err[0].message.contains("schema_version"),
        "{}",
        err[0].message
    );
}

#[test]
fn future_schema_version_is_rejected() {
    let err = Config::parse("schema_version = 99\n").unwrap_err();
    assert_eq!(err.len(), 1);
    assert!(err[0].field.as_deref() == Some("schema_version"));
    assert!(err[0].message.contains("99"));
}

#[test]
fn unknown_fields_are_rejected_instead_of_silently_ignored() {
    let top = Config::parse("schema_version = 2\ntheme = \"mystery\"\n").unwrap_err();
    assert!(top[0].message.contains("unknown field"), "{top:?}");

    let nested =
        Config::parse("schema_version = 2\n[layout]\ngaps = 8\nmaster_rato = 0.7\n").unwrap_err();
    assert!(nested[0].message.contains("master_rato"), "{nested:?}");
}

#[test]
fn ipc_scope_executables_default_to_the_compiled_in_allowlists() {
    // No `[ipc]` table: the overlay is empty and every built-in scope keeps
    // its compiled-in executable defaults (ADR-0128).
    let cfg = Config::parse("schema_version = 2\n").unwrap();
    assert!(cfg.ipc.scope_executables.is_empty());
}

#[test]
fn ipc_scope_executables_parse_as_a_per_scope_replacement() {
    let cfg = Config::parse(
        "schema_version = 2\n\
         [ipc.scope_executables]\n\
         atrium-portal = [\"/opt/tessera/bin/xdg-desktop-portal-atrium\"]\n\
         tessera-owner-admin = [\"/usr/bin/tessera\", \"/usr/local/bin/tessera\"]\n",
    )
    .unwrap();
    assert_eq!(
        cfg.ipc.scope_executables.get("atrium-portal"),
        Some(&vec![PathBuf::from(
            "/opt/tessera/bin/xdg-desktop-portal-atrium"
        )])
    );
    assert_eq!(
        cfg.ipc.scope_executables.get("tessera-owner-admin"),
        Some(&vec![
            PathBuf::from("/usr/bin/tessera"),
            PathBuf::from("/usr/local/bin/tessera")
        ])
    );
    // Scopes absent from the table are not in the overlay; they keep the
    // compiled-in defaults instead of being refused.
    assert!(
        !cfg.ipc
            .scope_executables
            .contains_key("tessera-agent-admin")
    );
}

#[test]
fn ipc_scope_executables_accepts_an_empty_list_as_fail_closed() {
    // An empty list is a deliberate "no executable may claim this scope",
    // not a parse error.
    let cfg = Config::parse(
        "schema_version = 2\n\
         [ipc.scope_executables]\n\
         atrium-portal = []\n",
    )
    .unwrap();
    assert_eq!(
        cfg.ipc.scope_executables.get("atrium-portal"),
        Some(&Vec::new())
    );
}

#[test]
fn ipc_table_rejects_unknown_fields() {
    let err = Config::parse("schema_version = 2\n[ipc]\nscope = \"atrium-portal\"\n").unwrap_err();
    assert!(err[0].message.contains("unknown field"), "{err:?}");
    assert!(err[0].message.contains("scope"), "{err:?}");
}

#[test]
fn invalid_layout_ranges_are_diagnosed() {
    let err =
        Config::parse("schema_version = 2\n[layout]\ngaps = -1\nmaster_ratio = 1.5\n").unwrap_err();
    assert_eq!(err.len(), 2);
    assert!(
        err.iter()
            .any(|d| d.field.as_deref() == Some("layout.gaps"))
    );
    assert!(
        err.iter()
            .any(|d| d.field.as_deref() == Some("layout.master_ratio"))
    );
}

#[test]
fn parse_error_reports_a_line() {
    // Malformed TOML: an unterminated string.
    let err = Config::parse("schema_version = 2\nkey = \"oops\n").unwrap_err();
    assert_eq!(err.len(), 1);
    assert!(err[0].line.is_some(), "parse error should map to a line");
    assert!(err[0].message.starts_with("parse error"));
}

#[test]
fn keybind_entry_resolves_to_keybind() {
    let cfg = Config::parse(
        "schema_version = 2\n\
             [[keybind]]\n\
             mods = [\"super\", \"shift\"]\n\
             key = \"q\"\n\
             action = \"close\"\n",
    )
    .unwrap();
    let (binds, errs) = cfg.resolve_keybinds();
    assert!(errs.is_empty(), "{errs:?}");
    assert_eq!(binds.len(), 1);
    assert_eq!(
        binds[0].mods,
        M::SUPER | M::SHIFT,
        "mods should OR together"
    );
    assert_eq!(binds[0].action, Action::CloseFocused);
}

#[test]
fn unknown_modifier_key_and_action_each_diagnose_without_aborting() {
    let cfg = Config::parse(
        "schema_version = 2\n\
             [[keybind]]\n\
             mods = [\"super\", \"caps\"]\n\
             key = \"q\"\n\
             action = \"close\"\n\
             [[keybind]]\n\
             mods = [\"super\"]\n\
             key = \"nonsense\"\n\
             action = \"cycle\"\n\
             [[keybind]]\n\
             mods = [\"super\"]\n\
             key = \"w\"\n\
             action = \"fly-away\"\n",
    )
    .unwrap();
    let (binds, errs) = cfg.resolve_keybinds();
    // Entry 0 dropped (bad mod), entry 1 dropped (bad key), entry 2
    // dropped (bad action): no survivors, three diagnostics.
    assert!(binds.is_empty());
    assert_eq!(errs.len(), 3);
    assert!(errs.iter().any(|d| d.message.contains("caps")));
    assert!(errs.iter().any(|d| d.message.contains("nonsense")));
    assert!(errs.iter().any(|d| d.message.contains("fly-away")));
    assert!(
        errs.iter()
            .all(|d| d.field.as_deref().unwrap_or("").starts_with("keybind["))
    );
}

#[test]
fn good_entries_survive_alongside_bad_ones() {
    let cfg = Config::parse(
        "schema_version = 2\n\
             [[keybind]]\n\
             mods = [\"super\"]\n\
             key = \"q\"\n\
             action = \"close\"\n\
             [[keybind]]\n\
             mods = [\"super\"]\n\
             key = \"bad\"\n\
             action = \"close\"\n",
    )
    .unwrap();
    let (binds, errs) = cfg.resolve_keybinds();
    assert_eq!(binds.len(), 1, "the good entry survives");
    assert_eq!(errs.len(), 1);
}

#[test]
fn keymap_layers_overrides_on_defaults() {
    let cfg = Config::parse(
        "schema_version = 2\n\
             [[keybind]]\n\
             mods = [\"super\"]\n\
             key = \"space\"\n\
             action = \"pivot\"\n",
    )
    .unwrap();
    let (km, errs) = cfg.keymap();
    assert!(errs.is_empty());
    // Override present.
    assert_eq!(km.match_key(M::SUPER, 0x20), Some(Action::TogglePivot));
    // Defaults still present.
    assert_eq!(
        km.match_key(M::SUPER, tessera_primitives::input::XKB_KEY_Tab),
        Some(Action::CycleFocus)
    );
    assert!(km.len() >= 6);
}

#[test]
fn pivot_keybind_action_resolves() {
    let cfg = Config::parse(
        "schema_version = 2\n\
             [[keybind]]\n\
             mods = [\"super\"]\n\
             key = \"space\"\n\
             action = \"pivot\"\n",
    )
    .unwrap();
    let (binds, errs) = cfg.resolve_keybinds();
    assert!(errs.is_empty());
    assert_eq!(binds.len(), 1);
    assert_eq!(binds[0].mods, M::SUPER);
    assert_eq!(binds[0].keysym, 0x20);
    assert_eq!(binds[0].action, Action::TogglePivot);
}

#[test]
fn lock_keybind_action_resolves() {
    let cfg = Config::parse(
        "schema_version = 2\n\
             [[keybind]]\n\
             mods = [\"super\"]\n\
             key = \"l\"\n\
             action = \"lockscreen\"\n",
    )
    .unwrap();
    let (binds, errs) = cfg.resolve_keybinds();
    assert!(errs.is_empty());
    assert_eq!(binds[0].action, Action::Lock);
}

#[test]
fn gesture_entry_resolves_to_gesture_binding() {
    let cfg = Config::parse(
        "schema_version = 2\n\
             [[gesture]]\n\
             fingers = 4\n\
             axis = \"horizontal\"\n\
             action = \"workspace_switch\"\n",
    )
    .unwrap();
    let (binds, errs) = cfg.resolve_gestures();
    assert!(errs.is_empty(), "{errs:?}");
    assert_eq!(binds.len(), 1);
    assert_eq!(binds[0].fingers, 4);
    assert_eq!(
        binds[0].axis,
        tessera_desktop::gesture::GestureAxis::Horizontal
    );
    assert_eq!(
        binds[0].action,
        tessera_desktop::gesture::GestureAction::WorkspaceSwitch
    );
}

#[test]
fn bad_gesture_entries_diagnose_without_aborting() {
    let cfg = Config::parse(
        "schema_version = 2\n\
             [[gesture]]\n\
             fingers = 2\n\
             axis = \"vertical\"\n\
             action = \"control_center\"\n\
             [[gesture]]\n\
             fingers = 3\n\
             axis = \"diagonal\"\n\
             action = \"window_cycle\"\n\
             [[gesture]]\n\
             fingers = 3\n\
             axis = \"vertical\"\n\
             action = \"fly-away\"\n",
    )
    .unwrap();
    let (binds, errs) = cfg.resolve_gestures();
    // Entry 0 dropped (too few fingers), entry 1 dropped (bad axis),
    // entry 2 dropped (bad action): no survivors, three diagnostics.
    assert!(binds.is_empty());
    assert_eq!(errs.len(), 3);
    assert!(errs.iter().any(|d| d.message.contains("at least 3")));
    assert!(errs.iter().any(|d| d.message.contains("diagonal")));
    assert!(errs.iter().any(|d| d.message.contains("fly-away")));
    assert!(
        errs.iter()
            .all(|d| d.field.as_deref().unwrap_or("").starts_with("gesture["))
    );
}

#[test]
fn gesture_map_layers_overrides_on_defaults() {
    let cfg = Config::parse(
        "schema_version = 2\n\
             [[gesture]]\n\
             fingers = 3\n\
             axis = \"vertical\"\n\
             action = \"control_center\"\n",
    )
    .unwrap();
    let (gm, errs) = cfg.gesture_map();
    assert!(errs.is_empty());
    // Override present.
    assert_eq!(
        gm.lookup(3, tessera_desktop::gesture::GestureAxis::Vertical),
        Some(tessera_desktop::gesture::GestureAction::ControlCenter)
    );
    // Defaults still present.
    assert_eq!(
        gm.lookup(3, tessera_desktop::gesture::GestureAxis::Horizontal),
        Some(tessera_desktop::gesture::GestureAction::WorkspaceSwitch)
    );
    assert!(gm.len() >= 4);
}

#[test]
fn diagnostic_display_formats_line_and_field() {
    let d = Diagnostic {
        line: Some(4),
        field: Some("keybind[1]".into()),
        message: "unknown key 'bad'".into(),
    };
    assert_eq!(d.to_string(), "line 4, keybind[1]: unknown key 'bad'");
}

#[test]
fn layout_section_overrides_defaults() {
    let cfg = Config::parse(
        "schema_version = 2\n\
             [layout]\n\
             gaps = 16\n\
             master_ratio = 0.6\n",
    )
    .unwrap();
    assert_eq!(cfg.layout.gaps, 16);
    assert_eq!(cfg.layout.master_ratio, 0.6);
    // Absent section → defaults.
    let cfg2 = Config::parse("schema_version = 2\n").unwrap();
    assert_eq!(cfg2.layout, LayoutConfig::default());
    // Partial section fills the rest with field defaults.
    let cfg3 = Config::parse("schema_version = 2\n[layout]\ngaps = 4\n").unwrap();
    assert_eq!(cfg3.layout.gaps, 4);
    assert_eq!(cfg3.layout.master_ratio, 0.5);
    // Converts to the core layout params.
    let p = tessera_desktop::layout::LayoutParams::from(cfg.layout);
    assert_eq!(p.gaps, 16);
}

#[test]
fn layout_default_tiled_parses_and_defaults_false() {
    let cfg = Config::parse("schema_version = 2\n[layout]\ndefault_tiled = true\n").unwrap();
    assert!(cfg.layout.default_tiled);
    // Absent key → false.
    let cfg2 = Config::parse("schema_version = 2\n[layout]\ngaps = 4\n").unwrap();
    assert!(!cfg2.layout.default_tiled);
    assert!(!LayoutConfig::default().default_tiled);
}

#[test]
fn ui_reduced_motion_parses_and_defaults_false() {
    let cfg = Config::parse("schema_version = 2\n[ui]\nreduced_motion = true\n").unwrap();
    assert!(cfg.ui.reduced_motion);
    // Absent section → false.
    let cfg2 = Config::parse("schema_version = 2\n").unwrap();
    assert!(!cfg2.ui.reduced_motion);
    assert_eq!(cfg2.ui, UiConfig::default());
}

#[test]
fn wallpaper_modes_parse_with_safe_defaults() {
    let default = Config::parse("schema_version = 2\n").unwrap();
    assert_eq!(default.wallpaper, WallpaperConfig::default());

    let parallax = Config::parse(
        "schema_version = 2\n\
         [wallpaper]\n\
         mode = \"parallax\"\n\
         max_shift = 40.0\n\
         transition_ms = 300\n\
         [[wallpaper.layer]]\n\
         path = \"wallpapers/sky.png\"\n\
         depth = 0.0\n\
         [[wallpaper.layer]]\n\
         path = \"wallpapers/trees.png\"\n\
         depth = 1.0\n",
    )
    .unwrap();
    assert_eq!(parallax.wallpaper.mode, WallpaperMode::Parallax);
    assert_eq!(parallax.wallpaper.layers.len(), 2);
    assert_eq!(parallax.wallpaper.max_shift, 40.0);

    let model = Config::parse(
        "schema_version = 2\n\
         [wallpaper]\n\
         mode = \"3d\"\n\
         source = \"builtin\"\n\
         background = \"wallpapers/sky.png\"\n",
    )
    .unwrap();
    assert_eq!(model.wallpaper.mode, WallpaperMode::ThreeD);
}

#[test]
fn lock_screen_defaults_to_cinematic_with_an_independent_builtin_background() {
    let config = Config::parse("schema_version = 2\n").unwrap();
    assert_eq!(config.lock_screen.style, LockScreenStyle::Cinematic);
    assert_eq!(
        config.lock_screen.background.mode,
        LockScreenBackgroundMode::Builtin
    );
    assert!(config.lock_screen.background.source.is_none());

    let config = Config::parse(
        "schema_version = 2\n\
         [lock_screen]\n\
         style = \"centered\"\n\
         [lock_screen.background]\n\
         mode = \"image\"\n\
         source = \"wallpapers/night-lock.png\"\n\
         dim = 0.4\n",
    )
    .unwrap();
    assert_eq!(config.lock_screen.style, LockScreenStyle::Centered);
    assert_eq!(
        config.lock_screen.background.mode,
        LockScreenBackgroundMode::Image
    );
    assert_eq!(
        config.lock_screen.background.source.as_deref(),
        Some("wallpapers/night-lock.png")
    );
    assert_eq!(config.lock_screen.background.dim, 0.4);

    let config = Config::parse("schema_version = 2\n[lock_screen]\nstyle = \"bsod\"\n").unwrap();
    assert_eq!(config.lock_screen.style, LockScreenStyle::Bsod);
}

#[test]
fn lock_screen_background_rejects_ambiguous_or_unsafe_fields() {
    for text in [
        "schema_version = 2\n[lock_screen.background]\nmode = \"image\"\n",
        "schema_version = 2\n[lock_screen.background]\nmode = \"solid\"\nsource = \"lock.png\"\n",
        "schema_version = 2\n[lock_screen.background]\nmode = \"solid\"\ncolor = \"navy\"\n",
        "schema_version = 2\n[lock_screen.background]\ndim = 1.0\n",
    ] {
        assert!(
            Config::parse(text).is_err(),
            "accepted invalid config: {text}"
        );
    }
}

#[test]
fn wallpaper_parallax_rejects_discrete_or_ambiguous_configs() {
    for text in [
        "schema_version = 2\n[wallpaper]\nmode = \"parallax\"\n",
        "schema_version = 2\n[wallpaper]\nmode = \"video\"\n",
        "schema_version = 2\n[wallpaper]\nmode = \"image\"\n[[wallpaper.layer]]\npath = \"a.png\"\ndepth = 0.0\n",
        "schema_version = 2\n[wallpaper]\nmode = \"parallax\"\ntransition_ms = 0\n[[wallpaper.layer]]\npath = \"near.png\"\ndepth = 1.0\n[[wallpaper.layer]]\npath = \"far.png\"\ndepth = 0.0\n",
    ] {
        assert!(Config::parse(text).is_err(), "unexpectedly accepted {text}");
    }
}

#[test]
fn bundled_parallax_example_and_its_layers_stay_valid() {
    let text = include_str!("../../../docs/examples/parallax-wallpaper/tessera/config.toml");
    let config = Config::parse(text).expect("example config parses");
    assert_eq!(config.wallpaper.mode, WallpaperMode::Parallax);
    let config_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/examples/parallax-wallpaper/tessera");
    for layer in &config.wallpaper.layers {
        assert!(
            config_dir.join(&layer.path).is_file(),
            "missing example layer {}",
            layer.path
        );
    }
}

#[test]
fn config_store_round_trips_all_wallpaper_modes_and_power_policy() {
    use tessera_desktop::settings::{WallpaperLayer, WallpaperSettings};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, "schema_version = 2\n").unwrap();
    let store = ConfigStore::new(&path);

    // 1. Parallax mode with layers, shift, transition, and pause_on_battery = false.
    let parallax = WallpaperSettings {
        mode: WallpaperMode::Parallax,
        max_shift: 48.0,
        transition_ms: 320,
        layers: vec![
            WallpaperLayer {
                path: "layers/far.png".into(),
                depth: 0.0,
            },
            WallpaperLayer {
                path: "layers/mid.png".into(),
                depth: 0.5,
            },
            WallpaperLayer {
                path: "layers/near.png".into(),
                depth: 1.0,
            },
        ],
        pause_on_battery: false,
        ..Default::default()
    };
    store
        .apply(ConfigEdit::SetWallpaper {
            settings: parallax.clone(),
        })
        .unwrap();
    let saved = Config::parse(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(WallpaperSettings::from(&saved.wallpaper), parallax);

    // 2. Switch to 3D mode with background — parallax keys must be cleaned up.
    let three_d = WallpaperSettings {
        mode: WallpaperMode::ThreeD,
        source: Some("builtin".into()),
        background: Some("/tmp/studio.png".into()),
        pause_on_battery: true,
        ..Default::default()
    };
    store
        .apply(ConfigEdit::SetWallpaper {
            settings: three_d.clone(),
        })
        .unwrap();
    let saved = Config::parse(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(WallpaperSettings::from(&saved.wallpaper), three_d);

    // 3. Switch to Video mode — background must be cleaned up.
    let video = WallpaperSettings {
        mode: WallpaperMode::Video,
        source: Some("/tmp/ambient.mp4".into()),
        pause_on_battery: true,
        ..Default::default()
    };
    store
        .apply(ConfigEdit::SetWallpaper {
            settings: video.clone(),
        })
        .unwrap();
    let saved = Config::parse(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(WallpaperSettings::from(&saved.wallpaper), video);

    // 4. Switch back to default Image mode.
    let default_img = WallpaperSettings::default();
    store
        .apply(ConfigEdit::SetWallpaper {
            settings: default_img.clone(),
        })
        .unwrap();
    let saved = Config::parse(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(WallpaperSettings::from(&saved.wallpaper), default_img);
}

#[test]
fn ui_window_decorations_default_to_borderless_and_accept_client_side() {
    let default = Config::parse("schema_version = 2\n").unwrap();
    assert_eq!(
        default.ui.window_decorations,
        tessera_desktop::window::DecorationPolicy::Borderless
    );

    let client = Config::parse(
        "schema_version = 2\n\
             [ui]\n\
             window_decorations = \"client-side\"\n",
    )
    .unwrap();
    assert_eq!(
        client.ui.window_decorations,
        tessera_desktop::window::DecorationPolicy::ClientSide
    );

    assert!(
        Config::parse(
            "schema_version = 2\n\
                 [ui]\n\
                 window_decorations = \"server-side\"\n",
        )
        .is_err()
    );
}

#[test]
fn output_entries_parse_and_validate() {
    let cfg = Config::parse(
        "schema_version = 2\n\
             [[output]]\n\
             connector = \"DP-1\"\n\
             scale = 1.5\n\
             [[output]]\n\
             connector = \"HDMI-A-1\"\n\
             scale = 2.0\n",
    )
    .unwrap();
    assert_eq!(cfg.outputs.len(), 2);
    assert_eq!(cfg.outputs[0].connector, "DP-1");
    assert_eq!(cfg.outputs[0].scale, Some(1.5));
    assert_eq!(cfg.outputs[1].connector, "HDMI-A-1");
    // Absent section → empty.
    let cfg2 = Config::parse("schema_version = 2\n").unwrap();
    assert!(cfg2.outputs.is_empty());
    // Out-of-range scale and empty connector are diagnosed.
    let err = Config::parse(
        "schema_version = 2\n\
             [[output]]\n\
             connector = \"\"\n\
             scale = 9.0\n",
    )
    .unwrap_err();
    assert!(
        err.iter()
            .any(|d| d.field.as_deref() == Some("output.0.connector"))
    );
    assert!(
        err.iter()
            .any(|d| d.field.as_deref() == Some("output.0.scale"))
    );
}

#[test]
fn output_mode_position_transform_and_primary_parse() {
    let cfg = Config::parse(
        "schema_version = 2\n\
             [[output]]\n\
             connector = \"DP-1\"\n\
             mode = \"2560x1440@144\"\n\
             position = { x = 1920, y = 0 }\n\
             transform = \"flipped-90\"\n\
             [[output]]\n\
             connector = \"HDMI-A-1\"\n\
             mode = \"1920x1080\"\n\
             primary = true\n",
    )
    .unwrap();
    assert_eq!(cfg.outputs[0].mode.as_deref(), Some("2560x1440@144"));
    assert_eq!(
        cfg.outputs[0].position,
        Some(OutputPosition { x: 1920, y: 0 })
    );
    assert_eq!(cfg.outputs[0].transform.as_deref(), Some("flipped-90"));
    assert!(!cfg.outputs[0].primary);
    assert_eq!(cfg.outputs[1].mode.as_deref(), Some("1920x1080"));
    assert!(cfg.outputs[1].primary);
}

#[test]
fn output_vrr_parses_resolves_and_rejects_unknown_values() {
    use tessera_desktop::output::VrrMode;
    let cfg = Config::parse(
        "schema_version = 2\n\
             [[output]]\n\
             connector = \"DP-1\"\n\
             vrr = \"auto\"\n\
             [[output]]\n\
             connector = \"HDMI-A-1\"\n\
             vrr = \"on\"\n\
             [[output]]\n\
             connector = \"eDP-1\"\n\
             mode = \"1920x1080\"\n",
    )
    .unwrap();
    assert_eq!(cfg.outputs[0].vrr, VrrMode::Automatic);
    assert_eq!(cfg.outputs[1].vrr, VrrMode::On);
    assert_eq!(cfg.outputs[2].vrr, VrrMode::Off, "VRR defaults to off");
    let policies = cfg.output_policies();
    assert_eq!(policies["DP-1"].vrr, VrrMode::Automatic);
    assert_eq!(policies["eDP-1"].vrr, VrrMode::Off);

    // An entry whose only setting is `vrr` still has an effect.
    assert!(
        Config::parse("schema_version = 2\n[[output]]\nconnector = \"DP-2\"\nvrr = \"on\"\n")
            .is_ok()
    );
    assert!(
        Config::parse("schema_version = 2\n[[output]]\nconnector = \"DP-2\"\nvrr = \"always\"\n")
            .is_err()
    );
}

#[test]
fn output_mode_and_transform_errors_are_diagnosed() {
    let err = Config::parse(
        "schema_version = 2\n\
             [[output]]\n\
             connector = \"DP-1\"\n\
             mode = \"1080p\"\n\
             transform = \"upside-down\"\n\
             [[output]]\n\
             connector = \"HDMI-A-1\"\n\
             mode = \"99999x99999@2000\"\n",
    )
    .unwrap_err();
    assert_eq!(err.len(), 4, "{err:?}");
    assert!(
        err.iter()
            .any(|d| d.field.as_deref() == Some("output.0.mode") && d.message.contains("1080p"))
    );
    assert!(
        err.iter()
            .any(|d| d.field.as_deref() == Some("output.0.transform")
                && d.message.contains("upside-down"))
    );
    assert!(
        err.iter()
            .any(|d| d.field.as_deref() == Some("output.1.mode") && d.message.contains("16384"))
    );
    assert!(
        err.iter()
            .any(|d| d.field.as_deref() == Some("output.1.mode") && d.message.contains("1000"))
    );
}

#[test]
fn output_entry_with_no_effect_is_diagnosed() {
    let err = Config::parse("schema_version = 2\n[[output]]\nconnector = \"DP-1\"\n").unwrap_err();
    assert_eq!(err.len(), 1);
    assert_eq!(err[0].field.as_deref(), Some("output.0"));
    assert!(err[0].message.contains("no effect"), "{err:?}");
    // Any single field is enough to make the entry meaningful.
    let cfg =
        Config::parse("schema_version = 2\n[[output]]\nconnector = \"DP-1\"\nprimary = true\n")
            .unwrap();
    assert!(cfg.outputs[0].primary);
}

#[test]
fn output_policies_resolve_and_later_duplicate_wins() {
    let cfg = Config::parse(
        "schema_version = 2\n\
             [[output]]\n\
             connector = \"DP-1\"\n\
             scale = 1.5\n\
             mode = \"2560x1440@144\"\n\
             position = { x = 1920, y = 0 }\n\
             transform = \"180\"\n\
             primary = true\n\
             [[output]]\n\
             connector = \"HDMI-A-1\"\n\
             scale = 1.0\n\
             [[output]]\n\
             connector = \"HDMI-A-1\"\n\
             scale = 2.0\n",
    )
    .unwrap();
    let policies = cfg.output_policies();
    assert_eq!(policies.len(), 2, "duplicate connector collapses");
    let dp = &policies["DP-1"];
    assert_eq!(dp.scale, Some(1.5));
    assert_eq!(dp.mode, "2560x1440@144".parse().ok());
    assert_eq!(
        dp.position,
        Some(tessera_primitives::Point { x: 1920, y: 0 })
    );
    assert_eq!(dp.transform, Some(tessera_primitives::Transform::Rotate180));
    assert!(dp.primary);
    // The later HDMI-A-1 entry replaces the earlier one wholesale.
    let hdmi = &policies["HDMI-A-1"];
    assert_eq!(hdmi.scale, Some(2.0));
    assert!(!hdmi.primary);
}

#[test]
fn window_rules_parse_from_toml() {
    let cfg = Config::parse(
        "schema_version = 2\n\
             [[window_rule]]\n\
             app_id = \"firefox\"\n\
             workspace = 2\n\
             role = \"tiled\"\n\
             [[window_rule]]\n\
             title = \"calculator\"\n\
             role = \"floating\"\n",
    )
    .unwrap();
    assert_eq!(cfg.window_rules.len(), 2);
    assert_eq!(cfg.window_rules[0].app_id.as_deref(), Some("firefox"));
    assert_eq!(cfg.window_rules[0].workspace, Some(2));
    assert_eq!(
        cfg.window_rules[0].role,
        Some(tessera_desktop::layout::LayoutRole::Tiled)
    );
    assert_eq!(cfg.window_rules[1].title.as_deref(), Some("calculator"));
    assert_eq!(
        cfg.window_rules[1].role,
        Some(tessera_desktop::layout::LayoutRole::Floating)
    );
    assert!(cfg.window_rules[1].matches(None, Some("GNOME Calculator")));
}

#[test]
fn screenshot_config_defaults_and_parses() {
    let cfg = Config::parse("schema_version = 2\n").unwrap();
    assert!(!cfg.screenshot.save_dir.is_empty());
    assert!(cfg.screenshot.save_dir.ends_with("screenshots"));
    assert!(cfg.screenshot.include_cursor);

    let cfg2 = Config::parse(
        "schema_version = 2\n\
             [screenshot]\n\
             save_dir = \"/tmp/shots\"\n\
             include_cursor = false\n",
    )
    .unwrap();
    assert_eq!(cfg2.screenshot.save_dir, "/tmp/shots");
    assert!(!cfg2.screenshot.include_cursor);

    let err = Config::parse("schema_version = 2\n[screenshot]\nsave_dir = \"\"\n").unwrap_err();
    assert!(
        err.iter()
            .any(|d| d.field.as_deref() == Some("screenshot.save_dir"))
    );
}

#[test]
fn xdg_user_dir_follows_user_dirs_file() {
    let home = Path::new("/home/alice");
    // The file is shell syntax: quotes are stripped, `$HOME`/`${HOME}` expand,
    // comments and unrelated entries are ignored, and later assignments win.
    let file = "# Written by xdg-user-dirs-update\n\
                XDG_DESKTOP_DIR=\"$HOME/Desktop\"\n\
                # XDG_PICTURES_DIR=\"$HOME/ignored\"\n\
                XDG_PICTURES_DIR=\"$HOME/pictures\" # custom\n\
                XDG_PICTURES_DIR=\"${HOME}/photos\"\n";
    assert_eq!(
        user_dir_from(file, "XDG_PICTURES_DIR", Some(home)),
        Some(PathBuf::from("/home/alice/photos"))
    );
    assert_eq!(
        user_dir_from(file, "XDG_DESKTOP_DIR", Some(home)),
        Some(PathBuf::from("/home/alice/Desktop"))
    );
    // Absolute values are honored verbatim; relative ones resolve against `$HOME`.
    assert_eq!(
        user_dir_from(
            "XDG_PICTURES_DIR=\"/srv/pictures\"\n",
            "XDG_PICTURES_DIR",
            Some(home)
        ),
        Some(PathBuf::from("/srv/pictures"))
    );
    assert_eq!(
        user_dir_from(
            "XDG_PICTURES_DIR=\"Pictures\"\n",
            "XDG_PICTURES_DIR",
            Some(home)
        ),
        Some(PathBuf::from("/home/alice/Pictures"))
    );
    // Missing entry, foreign variables, and a home-less relative value give up
    // so the caller can fall back instead of guessing.
    assert_eq!(
        user_dir_from(
            "XDG_DESKTOP_DIR=\"$HOME/Desktop\"\n",
            "XDG_PICTURES_DIR",
            Some(home)
        ),
        None
    );
    assert_eq!(
        user_dir_from(
            "XDG_PICTURES_DIR=\"$XDG_DATA_HOME/pictures\"\n",
            "XDG_PICTURES_DIR",
            Some(home)
        ),
        None
    );
    assert_eq!(
        user_dir_from("XDG_PICTURES_DIR=\"Pictures\"\n", "XDG_PICTURES_DIR", None),
        None
    );
    assert_eq!(
        user_dir_from(
            "XDG_PICTURES_DIR=\"/srv/pictures\"\n",
            "XDG_PICTURES_DIR",
            None
        ),
        Some(PathBuf::from("/srv/pictures"))
    );
    assert_eq!(user_dir_from("", "XDG_PICTURES_DIR", Some(home)), None);
}

#[test]
fn interaction_domain_sandbox_policy_is_default_deny_and_app_overrides_are_last_wins() {
    let cfg = Config::parse(
        "schema_version = 2\n\
             [interaction_domain_sandbox]\n\
             memory_max_mib = 4096\n\
             [[interaction_domain_sandbox.app]]\n\
             desktop_id = \"browser.desktop\"\n\
             [[interaction_domain_sandbox.app]]\n\
             desktop_id = \"browser.desktop\"\n\
             memory_max_mib = 2048\n",
    )
    .unwrap();
    let default = cfg.interaction_domain_sandbox.policy_for("editor.desktop");
    assert_eq!(default.memory_max_bytes, 4096 * 1024 * 1024);

    let browser = cfg.interaction_domain_sandbox.policy_for("browser.desktop");
    assert_eq!(browser.memory_max_bytes, 2048 * 1024 * 1024);
}

#[test]
fn ambient_network_paths_and_legacy_realm_sandbox_are_rejected() {
    for text in [
        "schema_version = 2\n[interaction_domain_sandbox]\nnetwork = true\n",
        "schema_version = 2\n[interaction_domain_sandbox]\nreadable_paths = [\"/srv\"]\n",
        "schema_version = 2\n[interaction_domain_sandbox]\nwritable_paths = [\"/srv\"]\n",
        "schema_version = 2\n[realm_sandbox]\nmemory_max_mib = 2048\n",
    ] {
        assert!(
            Config::parse(text).is_err(),
            "accepted ambient authority: {text}"
        );
    }
}

#[test]
fn interaction_domain_sandbox_policy_rejects_unbounded_limits() {
    let diagnostics = Config::parse(
        "schema_version = 2\n\
             [interaction_domain_sandbox]\n\
             memory_max_mib = 1\n\
             pids_max = 1\n\
             cpu_weight = 0\n",
    )
    .unwrap_err();
    for field in [
        "interaction_domain_sandbox.memory_max_mib",
        "interaction_domain_sandbox.pids_max",
        "interaction_domain_sandbox.cpu_weight",
    ] {
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.field.as_deref() == Some(field)),
            "missing diagnostic for {field}: {diagnostics:?}"
        );
    }
}

#[test]
fn config_store_persists_output_atomically_and_keeps_unrelated_fields() {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let directory = std::env::temp_dir().join(format!(
        "tessera-config-output-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("config.toml");
    std::fs::write(
        &path,
        "schema_version = 2 # keep this comment\n\
             [[output]]\nconnector = \"DP-1\"\nprimary = true\n\
             [[output]]\nconnector = \"HDMI-A-1\"\ntransform = \"180\"\n",
    )
    .unwrap();

    ConfigStore::new(&path)
        .apply(ConfigEdit::SetOutput {
            settings: tessera_desktop::settings::DisplaySettings {
                connector: "HDMI-A-1".into(),
                role: Some(tessera_desktop::output::OutputRole::Extend),
                mode: Some(tessera_desktop::output::ModeSpec {
                    width: 2560,
                    height: 1440,
                    refresh_hz: Some(144),
                }),
                scale: Some(1.5),
                position: Some(tessera_primitives::Point { x: 120, y: -40 }),
                primary: true,
                vrr: None,
                tentative: false,
            },
        })
        .unwrap();

    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("# keep this comment"));
    assert!(text.contains("transform = \"180\""));
    assert!(!text.contains("connector = \"DP-1\""));
    let config = load(&path).unwrap().unwrap();
    assert_eq!(config.outputs.len(), 1);
    let policy = &config.output_policies()["HDMI-A-1"];
    assert_eq!(policy.scale, Some(1.5));
    assert_eq!(policy.mode.unwrap().refresh_hz, Some(144));
    assert_eq!(
        policy.position,
        Some(tessera_primitives::Point { x: 120, y: -40 })
    );
    assert!(policy.primary);
    assert_eq!(
        policy.transform,
        Some(tessera_primitives::Transform::Rotate180)
    );
    assert!(
        std::fs::read_dir(&directory)
            .unwrap()
            .flatten()
            .all(|entry| !entry.file_name().to_string_lossy().ends_with(".tmp"))
    );
    std::fs::remove_dir_all(directory).ok();
}

#[test]
fn output_role_and_display_topology_parse_and_resolve() {
    let cfg = Config::parse(
        "schema_version = 2\n\
         [display]\ntopology = \"mirror\"\n\
         [[output]]\nconnector = \"eDP-1\"\nprimary = true\n\
         [[output]]\nconnector = \"HDMI-A-1\"\nrole = \"mirror\"\nmirror_of = \"eDP-1\"\n",
    )
    .unwrap();
    assert_eq!(
        cfg.display_topology(),
        tessera_desktop::output::DisplayTopology::Mirror
    );
    let policies = cfg.output_policies();
    assert_eq!(
        policies["HDMI-A-1"].role,
        Some(tessera_desktop::output::OutputRole::Mirror {
            source: "eDP-1".into()
        })
    );
    assert_eq!(
        policies["eDP-1"].role, None,
        "an omitted role follows [display]"
    );
}

#[test]
fn mirror_role_requires_a_source_and_rejects_self_reference() {
    for body in [
        "[[output]]\nconnector = \"HDMI-A-1\"\nrole = \"mirror\"\n",
        "[[output]]\nconnector = \"HDMI-A-1\"\nrole = \"mirror\"\nmirror_of = \"HDMI-A-1\"\n",
        "[[output]]\nconnector = \"HDMI-A-1\"\nrole = \"extend\"\nmirror_of = \"eDP-1\"\n",
        "[[output]]\nconnector = \"HDMI-A-1\"\nrole = \"mirror\"\nmirror_of = \"eDP-1\"\nscale = 2.0\n",
        "[[output]]\nconnector = \"HDMI-A-1\"\nrole = \"mirror\"\nmirror_of = \"eDP-1\"\nprimary = true\n",
    ] {
        assert!(
            Config::parse(&format!("schema_version = 2\n{body}")).is_err(),
            "invalid role body must be rejected: {body}"
        );
    }
}

#[test]
fn applying_a_mirror_settings_edit_round_trips_through_the_schema() {
    let path = temp_config_path("mirror-edit");
    let _ = std::fs::remove_file(&path);
    ConfigStore::new(&path)
        .apply(ConfigEdit::SetOutput {
            settings: tessera_desktop::settings::DisplaySettings {
                connector: "HDMI-A-1".into(),
                role: Some(tessera_desktop::output::OutputRole::Mirror {
                    source: "eDP-1".into(),
                }),
                mode: None,
                scale: None,
                position: None,
                primary: false,
                vrr: None,
                tentative: false,
            },
        })
        .unwrap();

    let config = load(&path).unwrap().unwrap();
    let policy = &config.output_policies()["HDMI-A-1"];
    assert_eq!(
        policy.role,
        Some(tessera_desktop::output::OutputRole::Mirror {
            source: "eDP-1".into()
        })
    );
    assert!(policy.mode.is_none());
    assert!(policy.scale.is_none());
    assert!(policy.position.is_none());
    let _ = std::fs::remove_file(&path);
}

#[test]
fn display_topology_edit_round_trips() {
    let path = temp_config_path("display-topology");
    let _ = std::fs::remove_file(&path);
    ConfigStore::new(&path)
        .apply(ConfigEdit::SetDisplayTopology {
            topology: tessera_desktop::output::DisplayTopology::Mirror,
        })
        .unwrap();
    assert_eq!(
        load(&path).unwrap().unwrap().display_topology(),
        tessera_desktop::output::DisplayTopology::Mirror
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn applying_automatic_role_removes_the_last_override() {
    let path = temp_config_path("automatic-role");
    let _ = std::fs::remove_file(&path);
    let store = ConfigStore::new(&path);
    store
        .apply(ConfigEdit::SetOutput {
            settings: tessera_desktop::settings::DisplaySettings {
                connector: "HDMI-A-1".into(),
                role: Some(tessera_desktop::output::OutputRole::Mirror {
                    source: "eDP-1".into(),
                }),
                mode: None,
                scale: None,
                position: None,
                primary: false,
                vrr: None,
                tentative: false,
            },
        })
        .unwrap();
    store
        .apply(ConfigEdit::SetOutput {
            settings: tessera_desktop::settings::DisplaySettings {
                connector: "HDMI-A-1".into(),
                role: None,
                mode: None,
                scale: None,
                position: None,
                primary: false,
                vrr: None,
                tentative: false,
            },
        })
        .unwrap();

    let config = load(&path).unwrap().unwrap();
    assert!(
        config.outputs.is_empty(),
        "an automatic edit with no remaining override removes the entry"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn output_vrr_edit_round_trips_and_clears_on_off() {
    let path = temp_config_path("vrr-edit");
    let _ = std::fs::remove_file(&path);
    let store = ConfigStore::new(&path);

    // Setting only VRR keeps the [[output]] table alive.
    store
        .apply(ConfigEdit::SetOutput {
            settings: tessera_desktop::settings::DisplaySettings {
                connector: "DP-1".into(),
                role: None,
                mode: None,
                scale: None,
                position: None,
                primary: false,
                vrr: Some(tessera_desktop::output::VrrMode::Automatic),
                tentative: false,
            },
        })
        .unwrap();
    assert_eq!(
        load(&path).unwrap().unwrap().output_policies()["DP-1"].vrr,
        tessera_desktop::output::VrrMode::Automatic
    );

    // An edit with vrr = None preserves the existing VRR setting.
    store
        .apply(ConfigEdit::SetOutput {
            settings: tessera_desktop::settings::DisplaySettings {
                connector: "DP-1".into(),
                role: Some(tessera_desktop::output::OutputRole::Extend),
                mode: None,
                scale: None,
                position: None,
                primary: false,
                vrr: None,
                tentative: false,
            },
        })
        .unwrap();
    assert_eq!(
        load(&path).unwrap().unwrap().output_policies()["DP-1"].vrr,
        tessera_desktop::output::VrrMode::Automatic
    );

    // Setting vrr = On updates it, and vrr = Off clears it (and removes the
    // table once no other override remains).
    store
        .apply(ConfigEdit::SetOutput {
            settings: tessera_desktop::settings::DisplaySettings {
                connector: "DP-1".into(),
                role: None,
                mode: None,
                scale: None,
                position: None,
                primary: false,
                vrr: Some(tessera_desktop::output::VrrMode::On),
                tentative: false,
            },
        })
        .unwrap();
    assert_eq!(
        load(&path).unwrap().unwrap().output_policies()["DP-1"].vrr,
        tessera_desktop::output::VrrMode::On
    );

    store
        .apply(ConfigEdit::SetOutput {
            settings: tessera_desktop::settings::DisplaySettings {
                connector: "DP-1".into(),
                role: None,
                mode: None,
                scale: None,
                position: None,
                primary: false,
                vrr: Some(tessera_desktop::output::VrrMode::Off),
                tentative: false,
            },
        })
        .unwrap();
    assert!(load(&path).unwrap().unwrap().outputs.is_empty());
    let _ = std::fs::remove_file(&path);
}

#[test]
fn byte_to_line_is_one_based_and_clamps() {
    let text = "a\nb\nc\n"; // indices: 0='a' 1='\n' 2='b' 3='\n' 4='c' 5='\n'
    assert_eq!(byte_to_line(text, 0), 1); // first line
    assert_eq!(byte_to_line(text, 2), 2); // after the first newline
    assert_eq!(byte_to_line(text, 4), 3); // after the second newline
    // An offset past the final newline is the line that follows it; a
    // huge offset clamps to the text end rather than indexing past it.
    assert_eq!(byte_to_line(text, usize::MAX), 4);
}

#[test]
fn removed_dev_table_is_rejected_by_name() {
    // The development-only `[dev] allow_quit_while_locked` escape hatch was
    // removed before release: the lock guarantee has no override. A file that still carries it must fail with a diagnostic
    // naming the key, not load with the table silently ignored.
    let diagnostics = Config::parse(
        "schema_version = 2\n\
         [dev]\n\
         allow_quit_while_locked = true\n",
    )
    .expect_err("a removed table must be rejected");
    let message = diagnostics
        .iter()
        .map(|diagnostic| diagnostic.message.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        message.contains("dev") || message.contains("unknown"),
        "diagnostic must name the removed table: {message}"
    );
}

#[test]
fn input_method_defaults_to_disabled_without_command() {
    let cfg = Config::parse("schema_version = 2\n").unwrap();
    assert!(cfg.input_method.enabled);
    assert!(cfg.input_method.command.is_empty());
    assert_eq!(cfg.input_method.effective_command(), None);
}

#[test]
fn input_method_parses_bare_program_and_absolute_path_with_args() {
    let cfg = Config::parse(
        "schema_version = 2\n\
         [input_method]\n\
         command = [\"typio\", \"-v\"]\n",
    )
    .unwrap();
    assert_eq!(
        cfg.input_method.effective_command(),
        Some(&["typio".to_owned(), "-v".to_owned()][..])
    );

    let disabled = Config::parse(
        "schema_version = 2\n\
         [input_method]\n\
         enabled = false\n\
         command = [\"/usr/bin/typio\"]\n",
    )
    .unwrap();
    assert_eq!(disabled.input_method.effective_command(), None);
}

#[test]
fn input_method_rejects_empty_and_relative_program_paths() {
    let empty = Config::parse(
        "schema_version = 2\n\
         [input_method]\n\
         command = [\"   \"]\n",
    )
    .expect_err("whitespace-only program must fail validation");
    assert_eq!(empty[0].field.as_deref(), Some("input_method.command.0"));

    let relative = Config::parse(
        "schema_version = 2\n\
         [input_method]\n\
         command = [\"./typio\"]\n",
    )
    .expect_err("relative path program must fail validation");
    assert_eq!(relative[0].field.as_deref(), Some("input_method.command.0"));
}

#[test]
fn config_store_set_input_preserves_input_method_section() {
    let dir =
        std::env::temp_dir().join(format!("tessera-config-im-preserve-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("config.toml");
    std::fs::write(
        &path,
        "schema_version = 2\n\
         [input_method]\n\
         command = [\"typio\"]\n",
    )
    .unwrap();
    let store = ConfigStore::new(&path);
    store
        .apply(ConfigEdit::SetInput {
            touchpad: TouchpadConfig::default(),
            mouse: tessera_primitives::input::MouseConfig::default(),
            keyboard: tessera_primitives::input::KeyboardConfig::default(),
            mappings: Vec::new(),
        })
        .unwrap();
    let loaded = store.load().unwrap().unwrap();
    assert_eq!(
        loaded.input_method.effective_command(),
        Some(&["typio".to_owned()][..])
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn hot_zone_positions_and_secondary_actions_resolve_stable_sheet_anchors() {
    use tessera_desktop::{
        dock::DockPosition,
        hot_zone::{EdgeOffset, SheetAnchor},
    };
    let config = Config::parse(
        r#"
schema_version = 2
[[hot_zones.binding]]
edge = "right"
at = 0.85
target = "control-center"
secondary = "notifications"

[[hot_zones.binding]]
edge = "right"
at = 0.1
target = "notifications"

[[hot_zones.binding]]
corner = "bottom-left"
target = "notifications"
"#,
    )
    .unwrap();
    let policy = config.hot_zones.resolve(config.dock.position);
    let anchors = policy.sheet_anchors();
    assert_eq!(
        anchors.controls,
        SheetAnchor {
            edge: DockPosition::Right,
            at: EdgeOffset::clamped(850),
        }
    );
    assert_eq!(
        anchors.notifications,
        SheetAnchor {
            edge: DockPosition::Right,
            at: EdgeOffset::clamped(100),
        }
    );

    let empty = Config::parse("schema_version = 2\n[hot_zones]\nbinding = []").unwrap();
    assert!(
        empty
            .hot_zones
            .resolve(empty.dock.position)
            .bindings
            .is_empty()
    );
}

#[test]
fn hot_zone_rejects_conflicting_positions_and_invalid_secondary_actions() {
    for binding in [
        "corner='top-right'\nat=0.8\ntarget='notifications'",
        "edge='top'\ncorner='top-right'\ntarget='notifications'",
        "target='notifications'",
        "edge='left'\ntarget='notifications'\nsecondary='notifications'",
        "edge='bottom'\ntarget='skylight'\ntrigger='hover'\nsecondary='control-center'",
        "corner='top-left'\ntarget='control-center'\nsecondary='dock'",
        "edge='right'\ntarget='control-center'\nat=0.9\n[[hot_zones.binding]]\nedge='right'\ntarget='notifications'\nat=0.92",
    ] {
        assert!(
            Config::parse(&format!(
                "schema_version=2\n[[hot_zones.binding]]\n{binding}"
            ))
            .is_err(),
            "{binding}"
        );
    }
}

#[test]
fn hot_zone_edits_round_trip_custom_empty_and_default_mappings() {
    use tessera_desktop::dock::DockPosition;
    use tessera_desktop::hot_zone::{
        EdgeOffset, HotZoneBinding, HotZonePlace, HotZoneTarget, HotZoneTrigger,
    };
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("config.toml");
    let store = ConfigStore::new(&path);
    for section in [
        "[hot_zones]\nproximity_px=35.0\nhover_dwell_ms=160",
        "hot_zones={proximity_px=35.0,hover_dwell_ms=160}",
        "hot_zones.proximity_px=35.0\nhot_zones.hover_dwell_ms=160",
        "hot_zones={proximity_px=35.0,hover_dwell_ms=160,binding=[{edge='left',target='dock'}]}",
    ] {
        std::fs::write(
            &path,
            format!("schema_version=2\n{section}\n[dock]\nposition='left' # keep me\n"),
        )
        .unwrap();
        let bindings = vec![
            HotZoneBinding {
                secondary: Some(HotZoneTarget::Notifications),
                trigger: HotZoneTrigger::Click,
                ..HotZoneBinding::new(
                    HotZonePlace::edge(DockPosition::Bottom, EdgeOffset::clamped(820)),
                    HotZoneTarget::Skylight,
                )
            },
            HotZoneBinding::new(
                HotZonePlace::edge_center(DockPosition::Left),
                HotZoneTarget::Dock,
            ),
        ];
        store
            .apply(ConfigEdit::SetHotZones {
                bindings: Some(bindings.clone()),
            })
            .unwrap();
        let config = store.load().unwrap().unwrap();
        assert_eq!(
            config.hot_zones.resolve(config.dock.position).bindings,
            bindings
        );
        let reversed = vec![bindings[1], bindings[0]];
        store
            .apply(ConfigEdit::SetHotZones {
                bindings: Some(reversed.clone()),
            })
            .unwrap();
        assert_eq!(
            store
                .load()
                .unwrap()
                .unwrap()
                .hot_zones
                .resolve(config.dock.position)
                .bindings,
            reversed
        );
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(
            store
                .apply(ConfigEdit::SetHotZones {
                    bindings: Some(vec![bindings[0]; 2])
                })
                .is_err()
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), saved);
        store
            .apply(ConfigEdit::SetHotZones {
                bindings: Some(vec![]),
            })
            .unwrap();
        assert_eq!(
            store.load().unwrap().unwrap().hot_zones.bindings,
            Some(vec![])
        );
        store
            .apply(ConfigEdit::SetHotZones { bindings: None })
            .unwrap();
        let config = store.load().unwrap().unwrap();
        assert_eq!(config.hot_zones.bindings, None);
        assert_eq!(config.hot_zones.proximity_px, 35.);
        assert_eq!(config.hot_zones.hover_dwell_ms, 160);
        assert_eq!(
            config.hot_zones.resolve(config.dock.position).dock_edge(),
            Some(DockPosition::Left)
        );
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("# keep me")
        );
    }
}

#[test]
fn resetting_hot_zones_does_not_erase_an_invalid_binding_on_disk() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("config.toml");
    let contents = "schema_version=2\n[[hot_zones.binding]]\nedge='top'\ntarget='unknown'\n";
    std::fs::write(&path, contents).unwrap();
    let result = ConfigStore::new(&path).apply(ConfigEdit::SetHotZones { bindings: None });
    assert!(matches!(result, Err(LoadError::Invalid { .. })));
    assert_eq!(std::fs::read_to_string(path).unwrap(), contents);
}

#[test]
fn sound_settings_are_partial_and_strict() {
    let parse = |body: &str| Config::parse(&format!("schema_version = 2\n[sounds]\n{body}"));
    let cfg = parse("notifications=true\nvolume=0").unwrap().sounds;
    assert!(cfg.notifications && cfg.battery);
    assert_eq!(cfg.volume, 0);
    assert_eq!(cfg.theme, crate::SoundTheme::Classic);
    assert!(!cfg.screenshots);
    let soft = parse("theme='soft'\nscreenshots=true").unwrap().sounds;
    assert_eq!(soft.theme, crate::SoundTheme::Soft);
    assert!(soft.screenshots);
    for invalid in [
        "theme='unknown'",
        "volume=101",
        "volume=-1",
        "adjustment=true",
        "enabled=1",
    ] {
        assert!(parse(invalid).is_err());
    }
}

#[test]
fn sound_edit_round_trips_every_gate_and_invalid_gain_never_commits() {
    let path = temp_config_path("sound-policy");
    std::fs::write(
        &path,
        "schema_version = 2\n# keep this\n[ui]\nreduced_motion = true\n",
    )
    .unwrap();
    let store = ConfigStore::new(&path);
    let settings = SoundConfig {
        enabled: false,
        volume: 37,
        adjustments: false,
        battery: false,
        theme: SoundTheme::Soft,
        notifications: true,
        screenshots: true,
        workspaces: true,
    };
    store.apply(ConfigEdit::SetSounds { settings }).unwrap();
    let installed = load(&path).unwrap().unwrap();
    assert_eq!(installed.sounds, settings);
    assert!(installed.ui.reduced_motion);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("# keep this"));
    assert!(
        store
            .apply(ConfigEdit::SetSounds {
                settings: SoundConfig {
                    volume: 101,
                    ..settings
                }
            })
            .is_err()
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn cast_video_edit_is_atomic_scoped_and_round_trips_device_keys() {
    use tessera_desktop::cast::{CastPreferences, Priority, Timing, VideoPolicy};
    let path = temp_config_path("cast-video");
    let mut preferences = CastPreferences::default();
    let id = "00:11:22:33:44:55";
    preferences.devices.insert(
        id.into(),
        VideoPolicy {
            priority: Priority::Motion,
            timing: Some(Timing {
                width: 1280,
                height: 720,
                fps: 60,
            }),
            peak_mbps: Some(5),
        },
    );
    let store = ConfigStore::new(&path);
    for input in ["", "[cast]\naudio = true\n", "cast = { audio = true }\n"] {
        std::fs::write(&path, format!("schema_version = 2\n# preserved\n{input}")).unwrap();
        store
            .apply(ConfigEdit::SetCastVideo {
                preferences: preferences.clone(),
            })
            .unwrap();
        let config = load(&path).unwrap().unwrap();
        assert_eq!(config.cast.video, preferences);
        assert_eq!(config.cast.audio, !input.is_empty());
        let before = std::fs::read_to_string(&path).unwrap();
        assert!(before.contains("# preserved"));
        let mut invalid = preferences.clone();
        invalid.default.peak_mbps = Some(0);
        assert!(
            store
                .apply(ConfigEdit::SetCastVideo {
                    preferences: invalid
                })
                .is_err()
        );
        assert_eq!(before, std::fs::read_to_string(&path).unwrap());
    }
    std::fs::remove_file(path).unwrap();
}
