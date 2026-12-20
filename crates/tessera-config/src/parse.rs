use super::*;

impl Config {
    /// Parse a config file from its text. Returns the parsed [`Config`] or
    /// the diagnostics that prevented it. Parse errors carry a 1-based
    /// source line where the `toml` crate provides a byte span.
    pub fn parse(text: &str) -> Result<Config, Vec<Diagnostic>> {
        let cfg: Config = match toml::from_str(text) {
            Ok(c) => c,
            Err(e) => {
                let line = e.span().map(|span| byte_to_line(text, span.start));
                return Err(vec![Diagnostic {
                    line,
                    field: None,
                    message: format!("parse error: {e}"),
                }]);
            }
        };
        if cfg.schema_version != SUPPORTED_SCHEMA_VERSION {
            return Err(vec![Diagnostic {
                line: None,
                field: Some("schema_version".into()),
                message: format!(
                    "unsupported schema_version {} (this build supports {SUPPORTED_SCHEMA_VERSION})",
                    cfg.schema_version
                ),
            }]);
        }
        let mut diagnostics = Vec::new();
        if let Some(name) = &cfg.appearance.theme
            && !tessera_theme::valid_name(name)
        {
            diagnostics.push(Diagnostic::new(
                Some("appearance.theme".into()),
                "expected 1–64 ASCII letters, digits, underscores or hyphens",
            ));
        }
        if cfg.layout.gaps < 0 {
            diagnostics.push(Diagnostic::new(
                Some("layout.gaps".into()),
                "must be zero or greater",
            ));
        }
        if !cfg.layout.master_ratio.is_finite() || !(0.0..=1.0).contains(&cfg.layout.master_ratio) {
            diagnostics.push(Diagnostic::new(
                Some("layout.master_ratio".into()),
                "must be between 0.0 and 1.0",
            ));
        }
        validate_wallpaper(&cfg.wallpaper, &mut diagnostics);
        validate_lock_screen(&cfg.lock_screen, &mut diagnostics);
        validate_night_light(&cfg.night_light, &mut diagnostics);
        validate_scheduling(&cfg.compositor, &mut diagnostics);
        diagnostics.extend(cfg.cast.validate());
        diagnostics.extend(cfg.hot_zones.validate(cfg.dock.position));
        if !(64..=65_536).contains(&cfg.audit.capacity) {
            diagnostics.push(Diagnostic::new(
                Some("audit.capacity".into()),
                "must be between 64 and 65536",
            ));
        }
        for (index, output) in cfg.outputs.iter().enumerate() {
            if output.connector.trim().is_empty() {
                diagnostics.push(Diagnostic::new(
                    Some(format!("output.{index}.connector")),
                    "must not be empty",
                ));
            }
            match (output.role, output.mirror_of.as_deref()) {
                (Some(OutputRoleConfig::Mirror), None | Some("")) => {
                    diagnostics.push(Diagnostic::new(
                        Some(format!("output.{index}.mirror_of")),
                        "a mirror output requires the source connector",
                    ))
                }
                (Some(OutputRoleConfig::Mirror), Some(source)) if source == output.connector => {
                    diagnostics.push(Diagnostic::new(
                        Some(format!("output.{index}.mirror_of")),
                        "an output cannot mirror itself",
                    ));
                }
                (Some(OutputRoleConfig::Mirror), Some(_))
                    if output.scale.is_some() || output.position.is_some() || output.primary =>
                {
                    diagnostics.push(Diagnostic::new(
                        Some(format!("output.{index}.role")),
                        "a mirror follows its source's scale, position, and primary status",
                    ));
                }
                (Some(OutputRoleConfig::Extend), Some(_)) => diagnostics.push(Diagnostic::new(
                    Some(format!("output.{index}.mirror_of")),
                    "mirror_of is only valid with role = \"mirror\"",
                )),
                _ => {}
            }
            if let Some(scale) = output.scale
                && (!scale.is_finite() || !(0.25..=4.0).contains(&scale))
            {
                diagnostics.push(Diagnostic::new(
                    Some(format!("output.{index}.scale")),
                    "must be between 0.25 and 4.0",
                ));
            }
            if let Some(mode) = &output.mode {
                match mode.parse::<tessera_desktop::output::ModeSpec>() {
                    Ok(spec) => {
                        // Sanity caps, not hardware limits: they catch typos
                        // (a stray digit) that would otherwise fall back to the
                        // best available mode with a confusing log line.
                        if spec.width > 16384 || spec.height > 16384 {
                            diagnostics.push(Diagnostic::new(
                                Some(format!("output.{index}.mode")),
                                "resolution must not exceed 16384",
                            ));
                        }
                        if spec.refresh_hz.is_some_and(|hz| hz > 1000) {
                            diagnostics.push(Diagnostic::new(
                                Some(format!("output.{index}.mode")),
                                "refresh rate must not exceed 1000 Hz",
                            ));
                        }
                    }
                    Err(()) => diagnostics.push(Diagnostic::new(
                        Some(format!("output.{index}.mode")),
                        format!("invalid mode '{mode}'; expected \"WxH\" or \"WxH@Hz\""),
                    )),
                }
            }
            if let Some(transform) = &output.transform
                && tessera_primitives::Transform::from_name(transform).is_none()
            {
                diagnostics.push(Diagnostic::new(
                    Some(format!("output.{index}.transform")),
                    format!("unknown transform '{transform}'"),
                ));
            }
            if let Some(sdr_white) = output.sdr_white_nits
                && (!sdr_white.is_finite() || !(80.0..=500.0).contains(&sdr_white))
            {
                diagnostics.push(Diagnostic::new(
                    Some(format!("output.{index}.sdr_white_nits")),
                    "must be between 80.0 and 500.0 (nits)",
                ));
            }
            if output.role.is_none()
                && output.mirror_of.is_none()
                && output.scale.is_none()
                && output.mode.is_none()
                && output.position.is_none()
                && output.transform.is_none()
                && !output.primary
                && !output.hdr
                && !output.deep_color
                && output.sdr_white_nits.is_none()
                && output.icc_profile.is_none()
                && output.vrr == tessera_desktop::output::VrrMode::Off
            {
                diagnostics.push(Diagnostic::new(
                    Some(format!("output.{index}")),
                    "has no effect; set at least one of scale, mode, position, transform, primary, hdr, deep_color, sdr_white_nits, icc_profile",
                ));
            }
        }
        if let Some(size) = cfg.ui.cursor_size
            && !(8..=128).contains(&size)
        {
            diagnostics.push(Diagnostic::new(
                Some("ui.cursor_size".into()),
                "must be between 8 and 128",
            ));
        }
        for (field, value) in [
            ("ui.icon_theme", cfg.ui.icon_theme.as_deref()),
            ("ui.cursor_theme", cfg.ui.cursor_theme.as_deref()),
            ("appearance.font_name", cfg.appearance.font_name.as_deref()),
            (
                "appearance.monospace_font_name",
                cfg.appearance.monospace_font_name.as_deref(),
            ),
        ] {
            if value.is_some_and(|value| value.trim().is_empty() || value.len() > 256) {
                diagnostics.push(Diagnostic::new(
                    Some(field.into()),
                    "must not be empty or longer than 256 bytes",
                ));
            }
        }
        if let Some(value) = cfg.appearance.accent_color.as_deref()
            && AccentColor::parse_hex(value).is_err()
        {
            diagnostics.push(Diagnostic::new(
                Some("appearance.accent_color".into()),
                "must use #RRGGBB",
            ));
        }
        if let Some(scale) = cfg.appearance.text_scale
            && (!scale.is_finite() || !(0.5..=3.0).contains(&scale))
        {
            diagnostics.push(Diagnostic::new(
                Some("appearance.text_scale".into()),
                "must be between 0.5 and 3.0",
            ));
        }
        if let Err(message) = cfg.idle.validate() {
            diagnostics.push(Diagnostic::new(Some("idle".into()), message));
        }
        if let Err(message) = cfg.sounds.validate() {
            diagnostics.push(Diagnostic::new(Some("sounds.volume".into()), message));
        }
        if let Err(message) = cfg.battery.validate() {
            diagnostics.push(Diagnostic::new(Some("battery".into()), message));
        }
        if let Err(message) = cfg.appearance.material_power.validate() {
            diagnostics.push(Diagnostic::new(
                Some("appearance.material_power.low_battery_percent".into()),
                message,
            ));
        }
        if !cfg.input.touchpad.pointer_speed.is_finite()
            || !(-1.0..=1.0).contains(&cfg.input.touchpad.pointer_speed)
        {
            diagnostics.push(Diagnostic::new(
                Some("input.touchpad.pointer_speed".into()),
                "must be between -1.0 and 1.0",
            ));
        }
        if !cfg.input.touchpad.scroll_speed.is_finite()
            || !tessera_primitives::input::SCROLL_SPEED_RANGE
                .contains(&cfg.input.touchpad.scroll_speed)
        {
            diagnostics.push(Diagnostic::new(
                Some("input.touchpad.scroll_speed".into()),
                "must be between 0.1 and 10.0",
            ));
        }
        if !cfg.input.mouse.pointer_speed.is_finite()
            || !(-1.0..=1.0).contains(&cfg.input.mouse.pointer_speed)
        {
            diagnostics.push(Diagnostic::new(
                Some("input.mouse.pointer_speed".into()),
                "must be between -1.0 and 1.0",
            ));
        }
        if !cfg.input.mouse.scroll_speed.is_finite()
            || !tessera_primitives::input::SCROLL_SPEED_RANGE
                .contains(&cfg.input.mouse.scroll_speed)
        {
            diagnostics.push(Diagnostic::new(
                Some("input.mouse.scroll_speed".into()),
                "must be between 0.1 and 10.0",
            ));
        }
        if cfg.input.keyboard.repeat_rate > tessera_primitives::input::MAX_REPEAT_RATE {
            diagnostics.push(Diagnostic::new(
                Some("input.keyboard.repeat_rate".into()),
                "must be at most 150",
            ));
        }
        if cfg.input.keyboard.repeat_delay_ms == 0
            || cfg.input.keyboard.repeat_delay_ms > tessera_primitives::input::MAX_REPEAT_DELAY_MS
        {
            diagnostics.push(Diagnostic::new(
                Some("input.keyboard.repeat_delay_ms".into()),
                "must be between 1 and 2000",
            ));
        }
        let mut mapped_devices = std::collections::HashSet::new();
        for (index, mapping) in cfg.input.mappings.iter().enumerate() {
            let prefix = format!("input.mapping.{index}");
            if mapping.device.trim().is_empty() || mapping.device.len() > 256 {
                diagnostics.push(Diagnostic::new(
                    Some(format!("{prefix}.device")),
                    "must name a device (1-256 bytes)",
                ));
            }
            if mapping.output.trim().is_empty() || mapping.output.len() > 128 {
                diagnostics.push(Diagnostic::new(
                    Some(format!("{prefix}.output")),
                    "must name a connector (1-128 bytes)",
                ));
            }
            if !mapped_devices.insert(mapping.device.as_str()) {
                diagnostics.push(Diagnostic::new(
                    Some(format!("{prefix}.device")),
                    "duplicate device binding",
                ));
            }
        }
        validate_interaction_domain_sandbox_limits(
            "interaction_domain_sandbox",
            cfg.interaction_domain_sandbox.memory_max_mib,
            cfg.interaction_domain_sandbox.pids_max,
            cfg.interaction_domain_sandbox.cpu_weight,
            &mut diagnostics,
        );
        for (index, app) in cfg.interaction_domain_sandbox.apps.iter().enumerate() {
            let prefix = format!("interaction_domain_sandbox.app.{index}");
            if app.desktop_id.trim().is_empty() {
                diagnostics.push(Diagnostic::new(
                    Some(format!("{prefix}.desktop_id")),
                    "must not be empty",
                ));
            }
            validate_interaction_domain_sandbox_limits(
                &prefix,
                app.memory_max_mib
                    .unwrap_or(cfg.interaction_domain_sandbox.memory_max_mib),
                app.pids_max
                    .unwrap_or(cfg.interaction_domain_sandbox.pids_max),
                app.cpu_weight
                    .unwrap_or(cfg.interaction_domain_sandbox.cpu_weight),
                &mut diagnostics,
            );
        }
        if cfg.screenshot.save_dir.trim().is_empty() {
            diagnostics.push(Diagnostic::new(
                Some("screenshot.save_dir".into()),
                "must not be empty",
            ));
        }
        validate_input_method(&cfg.input_method, &mut diagnostics);
        if diagnostics.is_empty() {
            Ok(cfg)
        } else {
            Err(diagnostics)
        }
    }

    /// Resolve optional configuration fields against Tessera' deterministic
    /// built-in defaults. Explicit process-environment overrides are applied
    /// by the compositor runtime, not by this pure schema crate.
    pub fn desktop_preferences(&self) -> DesktopPreferences {
        let defaults = DesktopPreferences::default();
        DesktopPreferences {
            color_scheme: self.appearance.color_scheme,
            theme: self.appearance.theme.clone(),
            accent_color: self
                .appearance
                .accent_color
                .as_deref()
                .and_then(|value| AccentColor::parse_hex(value).ok()),
            contrast: self.appearance.contrast,
            material: self.appearance.material,
            material_power: self.appearance.material_power,
            reduced_motion: self.ui.reduced_motion,
            font_name: self
                .appearance
                .font_name
                .clone()
                .unwrap_or(defaults.font_name),
            monospace_font_name: self
                .appearance
                .monospace_font_name
                .clone()
                .unwrap_or(defaults.monospace_font_name),
            text_scale: self.appearance.text_scale.unwrap_or(defaults.text_scale),
            icon_theme: self.ui.icon_theme.clone().unwrap_or(defaults.icon_theme),
            cursor_theme: self
                .ui
                .cursor_theme
                .clone()
                .unwrap_or(defaults.cursor_theme),
            cursor_size: self.ui.cursor_size.unwrap_or(defaults.cursor_size),
            accessibility: self.accessibility,
        }
    }

    /// Resolve the configured key bindings into [`Keybind`]s. Returns the
    /// resolved bindings plus one diagnostic per entry that could not
    /// resolve (unknown modifier, key, or action). Good entries are kept so
    /// a file with one typo still yields the rest.
    pub fn resolve_keybinds(&self) -> (Vec<Keybind>, Vec<Diagnostic>) {
        let mut binds = Vec::new();
        let mut errs = Vec::new();
        for (i, entry) in self.keybinds.iter().enumerate() {
            let field = format!("keybind[{i}]");
            let mut mods = Mods::NONE;
            let mut mods_ok = true;
            for m in &entry.mods {
                match tessera_desktop::keybind::mod_from_name(m) {
                    Some(bit) => mods |= bit,
                    None => {
                        errs.push(Diagnostic::new(
                            Some(field.clone()),
                            format!("unknown modifier '{m}'"),
                        ));
                        mods_ok = false;
                    }
                }
            }
            let Some(keysym) = tessera_desktop::keybind::keysym_from_name(&entry.key) else {
                errs.push(Diagnostic::new(
                    Some(field.clone()),
                    format!("unknown key '{}'", entry.key),
                ));
                continue;
            };
            let Some(action) = tessera_desktop::keybind::action_from_name(&entry.action) else {
                errs.push(Diagnostic::new(
                    Some(field.clone()),
                    format!("unknown action '{}'", entry.action),
                ));
                continue;
            };
            if mods_ok {
                binds.push(Keybind {
                    mods,
                    keysym,
                    action,
                });
            }
        }
        (binds, errs)
    }

    /// Build the active [`Keymap`]: built-in defaults overridden by the
    /// configured entries, plus the diagnostics from resolution. Callers log
    /// the diagnostics and install the returned keymap.
    pub fn keymap(&self) -> (Keymap, Vec<Diagnostic>) {
        let (overrides, errs) = self.resolve_keybinds();
        (Keymap::defaults().with_overrides(overrides), errs)
    }

    /// Resolve the configured swipe bindings into
    /// [`tessera_desktop::gesture::GestureBinding`]s.
    /// Returns the resolved bindings plus one diagnostic per entry that
    /// could not resolve (bad finger count, unknown axis, or unknown
    /// action). Good entries are kept so a file with one typo still yields
    /// the rest.
    pub fn resolve_gestures(
        &self,
    ) -> (
        Vec<tessera_desktop::gesture::GestureBinding>,
        Vec<Diagnostic>,
    ) {
        let mut binds = Vec::new();
        let mut errs = Vec::new();
        for (i, entry) in self.gestures.iter().enumerate() {
            let field = format!("gesture[{i}]");
            if entry.fingers < 3 {
                errs.push(Diagnostic::new(
                    Some(field.clone()),
                    format!(
                        "swipe gestures need at least 3 fingers, got {}",
                        entry.fingers
                    ),
                ));
                continue;
            }
            let Some(axis) = tessera_desktop::gesture::gesture_axis_from_name(&entry.axis) else {
                errs.push(Diagnostic::new(
                    Some(field.clone()),
                    format!("unknown axis '{}'", entry.axis),
                ));
                continue;
            };
            let Some(action) = tessera_desktop::gesture::gesture_action_from_name(&entry.action)
            else {
                errs.push(Diagnostic::new(
                    Some(field.clone()),
                    format!("unknown action '{}'", entry.action),
                ));
                continue;
            };
            binds.push(tessera_desktop::gesture::GestureBinding {
                fingers: entry.fingers,
                axis,
                action,
            });
        }
        (binds, errs)
    }

    /// Build the active [`tessera_desktop::gesture::GestureMap`]: built-in defaults
    /// overridden by the configured entries, plus the diagnostics from
    /// resolution. Callers log the diagnostics and install the returned map.
    pub fn gesture_map(&self) -> (tessera_desktop::gesture::GestureMap, Vec<Diagnostic>) {
        let (overrides, errs) = self.resolve_gestures();
        (
            tessera_desktop::gesture::GestureMap::defaults().with_overrides(overrides),
            errs,
        )
    }

    /// Resolve the `[[output]]` entries into per-connector
    /// [`tessera_desktop::output::OutputPolicy`]s (ADR-0028). Mode and transform
    /// strings were validated at parse time, so unresolvable ones degrade to
    /// `None` rather than failing here. When several entries name the same
    /// connector, the later entry wins.
    pub fn output_policies(
        &self,
    ) -> std::collections::HashMap<String, tessera_desktop::output::OutputPolicy> {
        let mut policies = std::collections::HashMap::new();
        for output in &self.outputs {
            policies.insert(
                output.connector.clone(),
                tessera_desktop::output::OutputPolicy {
                    role: match output.role {
                        Some(OutputRoleConfig::Extend) => {
                            Some(tessera_desktop::output::OutputRole::Extend)
                        }
                        Some(OutputRoleConfig::Mirror) => output
                            .mirror_of
                            .clone()
                            .map(|source| tessera_desktop::output::OutputRole::Mirror { source }),
                        None => None,
                    },
                    scale: output.scale,
                    mode: output.mode.as_deref().and_then(|m| m.parse().ok()),
                    position: output
                        .position
                        .map(|p| tessera_primitives::Point { x: p.x, y: p.y }),
                    transform: output
                        .transform
                        .as_deref()
                        .and_then(tessera_primitives::Transform::from_name),
                    primary: output.primary,
                    hdr: output.hdr,
                    deep_color: output.deep_color,
                    sdr_white_nits: output.sdr_white_nits,
                    vrr: output.vrr,
                },
            );
        }
        policies
    }

    /// The session display-topology policy (`[display] topology`).
    pub fn display_topology(&self) -> tessera_desktop::output::DisplayTopology {
        self.display.topology
    }
}

fn validate_scheduling(config: &CompositorConfig, diagnostics: &mut Vec<Diagnostic>) {
    if !config.realtime {
        return;
    }
    let s = &config.scheduling;
    if s.rt_priority == 0 || s.rt_priority > 99 {
        diagnostics.push(Diagnostic::new(
            Some("compositor.scheduling.rt_priority".into()),
            "must be between 1 and 99",
        ));
    }
    if !(-20..=19).contains(&s.frame_nice) {
        diagnostics.push(Diagnostic::new(
            Some("compositor.scheduling.frame_nice".into()),
            "must be between -20 and 19",
        ));
    }
    if s.watchdog_ms == 0 {
        diagnostics.push(Diagnostic::new(
            Some("compositor.scheduling.watchdog_ms".into()),
            "must be greater than zero",
        ));
    }
}

fn validate_night_light(config: &NightLightConfig, diagnostics: &mut Vec<Diagnostic>) {
    if !(1000..=10000).contains(&config.temperature) {
        diagnostics.push(Diagnostic::new(
            Some("night_light.temperature".into()),
            "must be between 1000 and 10000 (Kelvin)",
        ));
    }
    if config.fade_seconds < 0 {
        diagnostics.push(Diagnostic::new(
            Some("night_light.fade_seconds".into()),
            "must not be negative",
        ));
    }
    match (&config.start, &config.end) {
        (Some(start), Some(end)) => {
            for (field, value) in [("start", start), ("end", end)] {
                if tessera_desktop::night_light::ClockTime::from_hhmm(value).is_none() {
                    diagnostics.push(Diagnostic::new(
                        Some(format!("night_light.{field}")),
                        "must be local \"HH:MM\" (24-hour)",
                    ));
                }
            }
        }
        (Some(_), None) | (None, Some(_)) => {
            diagnostics.push(Diagnostic::new(
                Some("night_light.start/end".into()),
                "schedule needs both `start` and `end`",
            ));
        }
        (None, None) => {}
    }
}

fn validate_wallpaper(config: &WallpaperConfig, diagnostics: &mut Vec<Diagnostic>) {
    let nonempty = |value: &Option<String>| {
        value
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty())
    };
    let reject_layers = |diagnostics: &mut Vec<Diagnostic>| {
        if !config.layers.is_empty() {
            diagnostics.push(Diagnostic::new(
                Some("wallpaper.layer".into()),
                "is only valid when wallpaper.mode is 'parallax'",
            ));
        }
    };

    match config.mode {
        WallpaperMode::Image => {
            if config
                .source
                .as_ref()
                .is_some_and(|path| path.trim().is_empty())
            {
                diagnostics.push(Diagnostic::new(
                    Some("wallpaper.source".into()),
                    "must not be empty",
                ));
            }
            if config.background.is_some() {
                diagnostics.push(Diagnostic::new(
                    Some("wallpaper.background".into()),
                    "is only valid when wallpaper.mode is '3d'",
                ));
            }
            reject_layers(diagnostics);
        }
        WallpaperMode::Video => {
            if !nonempty(&config.source) {
                diagnostics.push(Diagnostic::new(
                    Some("wallpaper.source".into()),
                    "is required when wallpaper.mode is 'video'",
                ));
            }
            if config.background.is_some() {
                diagnostics.push(Diagnostic::new(
                    Some("wallpaper.background".into()),
                    "is only valid when wallpaper.mode is '3d'",
                ));
            }
            reject_layers(diagnostics);
        }
        WallpaperMode::ThreeD => {
            if !nonempty(&config.source) {
                diagnostics.push(Diagnostic::new(
                    Some("wallpaper.source".into()),
                    "is required when wallpaper.mode is '3d'",
                ));
            }
            if config
                .background
                .as_ref()
                .is_some_and(|path| path.trim().is_empty())
            {
                diagnostics.push(Diagnostic::new(
                    Some("wallpaper.background".into()),
                    "must not be empty",
                ));
            }
            reject_layers(diagnostics);
        }
        WallpaperMode::Parallax => {
            if config.source.is_some() {
                diagnostics.push(Diagnostic::new(
                    Some("wallpaper.source".into()),
                    "is not used when wallpaper.mode is 'parallax'; use [[wallpaper.layer]]",
                ));
            }
            if config.background.is_some() {
                diagnostics.push(Diagnostic::new(
                    Some("wallpaper.background".into()),
                    "is not used when wallpaper.mode is 'parallax'; use [[wallpaper.layer]]",
                ));
            }
            if !(2..=8).contains(&config.layers.len()) {
                diagnostics.push(Diagnostic::new(
                    Some("wallpaper.layer".into()),
                    "parallax requires between 2 and 8 layers",
                ));
            }
            if !config.max_shift.is_finite() || !(1.0..=256.0).contains(&config.max_shift) {
                diagnostics.push(Diagnostic::new(
                    Some("wallpaper.max_shift".into()),
                    "must be between 1 and 256 logical pixels",
                ));
            }
            if !(80..=2_000).contains(&config.transition_ms) {
                diagnostics.push(Diagnostic::new(
                    Some("wallpaper.transition_ms".into()),
                    "must be between 80 and 2000 milliseconds",
                ));
            }
            let mut previous_depth = f32::NEG_INFINITY;
            for (index, layer) in config.layers.iter().enumerate() {
                let prefix = format!("wallpaper.layer.{index}");
                if layer.path.trim().is_empty() {
                    diagnostics.push(Diagnostic::new(
                        Some(format!("{prefix}.path")),
                        "must not be empty",
                    ));
                }
                if !layer.depth.is_finite() || !(0.0..=1.0).contains(&layer.depth) {
                    diagnostics.push(Diagnostic::new(
                        Some(format!("{prefix}.depth")),
                        "must be between 0.0 (fixed/far) and 1.0 (nearest)",
                    ));
                } else if layer.depth < previous_depth {
                    diagnostics.push(Diagnostic::new(
                        Some(format!("{prefix}.depth")),
                        "layers must be ordered from farthest to nearest (ascending depth)",
                    ));
                }
                previous_depth = previous_depth.max(layer.depth);
            }
        }
    }
}

fn validate_lock_screen(config: &LockScreenConfig, diagnostics: &mut Vec<Diagnostic>) {
    let background = &config.background;
    if !background.dim.is_finite() || !(0.0..=0.85).contains(&background.dim) {
        diagnostics.push(Diagnostic::new(
            Some("lock_screen.background.dim".into()),
            "must be between 0.0 and 0.85",
        ));
    }
    match background.mode {
        LockScreenBackgroundMode::Builtin => {
            if background.source.is_some() {
                diagnostics.push(Diagnostic::new(
                    Some("lock_screen.background.source".into()),
                    "is only valid when lock_screen.background.mode is 'image'",
                ));
            }
            if background.color.is_some() {
                diagnostics.push(Diagnostic::new(
                    Some("lock_screen.background.color".into()),
                    "is only valid when lock_screen.background.mode is 'solid'",
                ));
            }
        }
        LockScreenBackgroundMode::Solid => {
            if background.source.is_some() {
                diagnostics.push(Diagnostic::new(
                    Some("lock_screen.background.source".into()),
                    "is only valid when lock_screen.background.mode is 'image'",
                ));
            }
            if background
                .color
                .as_deref()
                .is_some_and(|value| AccentColor::parse_hex(value).is_err())
            {
                diagnostics.push(Diagnostic::new(
                    Some("lock_screen.background.color".into()),
                    "must use #RRGGBB",
                ));
            }
        }
        LockScreenBackgroundMode::Image => {
            if background
                .source
                .as_deref()
                .is_none_or(|source| source.trim().is_empty())
            {
                diagnostics.push(Diagnostic::new(
                    Some("lock_screen.background.source".into()),
                    "is required when lock_screen.background.mode is 'image'",
                ));
            }
            if background.color.is_some() {
                diagnostics.push(Diagnostic::new(
                    Some("lock_screen.background.color".into()),
                    "is only valid when lock_screen.background.mode is 'solid'",
                ));
            }
        }
    }
}

fn validate_input_method(cfg: &InputMethodConfig, diagnostics: &mut Vec<Diagnostic>) {
    let Some((program, args)) = cfg.command.split_first() else {
        return;
    };
    if program.trim().is_empty() || program.contains('\0') {
        diagnostics.push(Diagnostic::new(
            Some("input_method.command.0".into()),
            "program must not be empty or contain NUL bytes",
        ));
    } else if program.contains('/') && !program.starts_with('/') {
        diagnostics.push(Diagnostic::new(
            Some("input_method.command.0".into()),
            "program must be an absolute path or a bare executable name on PATH",
        ));
    }
    for (index, arg) in args.iter().enumerate() {
        if arg.contains('\0') {
            diagnostics.push(Diagnostic::new(
                Some(format!("input_method.command.{}", index + 1)),
                "argument must not contain NUL bytes",
            ));
        }
    }
}

impl std::str::FromStr for Config {
    type Err = Vec<Diagnostic>;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Config::parse(text)
    }
}

pub(crate) fn read_config_text(path: &Path) -> std::io::Result<String> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;

    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "configuration is not a regular file",
        ));
    }
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    Ok(text)
}

/// Read and parse the config file at `path`. Returns `Ok(None)` when the
/// file does not exist (the caller falls back to defaults), an error for
/// read or validation failures.
pub fn load(path: &Path) -> Result<Option<Config>, LoadError> {
    read_document(path).map(|config| config.map(|cfg| theme::resolve(path, cfg)))
}

pub(super) fn read_document(path: &Path) -> Result<Option<Config>, LoadError> {
    let text = match read_config_text(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(LoadError::Read {
                path: path.into(),
                source: e,
            });
        }
    };
    match Config::parse(&text) {
        Ok(cfg) => Ok(Some(cfg)),
        Err(diagnostics) => Err(LoadError::Invalid {
            path: path.into(),
            diagnostics,
        }),
    }
}
