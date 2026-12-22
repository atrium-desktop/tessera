use super::*;

/// One typed edit to the user-owned configuration document.
///
/// Edits are persistence operations, not application commands: the
/// compositor validates authority and applies live state before or after
/// submitting them. Keeping this enum in `tessera-config` centralizes the TOML
/// representation without exposing it to the System Settings application.
#[derive(Debug, Clone, PartialEq)]
pub enum ConfigEdit {
    SetCastVideo {
        preferences: tessera_desktop::cast::CastPreferences,
    },
    /// Change the perimeter mapping without changing trigger timing.
    SetHotZones {
        bindings: Option<Vec<tessera_desktop::hot_zone::HotZoneBinding>>,
    },
    /// Select the animation played when a window minimizes into the dock.
    SetDockMinimizeAnimation {
        style: tessera_desktop::dock::MinimizeAnimationStyle,
    },
    /// Replace the complete `[input]` profile: touchpad, mouse, and keyboard.
    SetInput {
        touchpad: TouchpadConfig,
        mouse: tessera_primitives::input::MouseConfig,
        keyboard: tessera_primitives::input::KeyboardConfig,
        mappings: Vec<tessera_primitives::input::InputMapping>,
    },
    /// Replace the user-editable fields for one `[[output]]` entry.
    SetOutput {
        settings: tessera_desktop::settings::DisplaySettings,
    },
    /// Replace the session default extend-or-mirror topology.
    SetDisplayTopology {
        topology: tessera_desktop::output::DisplayTopology,
    },
    /// Replace all compositor-owned desktop appearance and UI preference
    /// fields while preserving unrelated presentation policy.
    SetDesktopPreferences {
        preferences: DesktopPreferences,
    },
    /// Replace the complete `[idle]` staged inactivity policy.
    SetIdle {
        settings: PowerProfiles,
    },
    SetSounds {
        settings: SoundConfig,
    },
    /// Replace the desktop wallpaper configuration.
    SetWallpaper {
        settings: tessera_desktop::settings::WallpaperSettings,
    },
}

/// Path-bound access to the versioned configuration document.
///
/// [`ConfigStore::apply`] performs one complete read-modify-validate-write
/// transaction and publishes the result with an atomic same-directory
/// replacement. Callers that submit edits concurrently must serialize calls;
/// the compositor does so on its config-write worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigStore {
    path: PathBuf,
}

/// A published snapshot with its exact on-disk watcher baseline. The file
/// remains visible if the final directory sync fails.
pub struct ConfigCommit {
    pub config: Config,
    pub watcher: ReloadWatcher,
    pub durability: Result<(), LoadError>,
}

impl ConfigStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load(&self) -> Result<Option<Config>, LoadError> {
        load(&self.path)
    }

    /// Apply one typed edit while preserving comments and unrelated keys.
    ///
    /// A missing document is initialized with the current schema version. An
    /// existing document must remain valid after the edit; malformed TOML,
    /// unknown fields, unsupported schema versions, and invalid values are
    /// reported without replacing the original file.
    pub fn apply(&self, edit: ConfigEdit) -> Result<(), LoadError> {
        self.apply_snapshot(edit)?.durability
    }

    /// Commit the edit and return the validated configuration and watcher
    /// baseline for the exact file published by this transaction.
    pub fn apply_snapshot(&self, edit: ConfigEdit) -> Result<ConfigCommit, LoadError> {
        self.commit_snapshot(edit, None)
    }

    /// Commit a preview only if the file still matches its original baseline.
    pub fn confirm_snapshot(
        &self,
        edit: ConfigEdit,
        expected: &ReloadWatcher,
    ) -> Result<ConfigCommit, LoadError> {
        self.commit_snapshot(edit, Some(expected))
    }

    fn commit_snapshot(
        &self,
        edit: ConfigEdit,
        expected: Option<&ReloadWatcher>,
    ) -> Result<ConfigCommit, LoadError> {
        let (config, contents) = self.prepare_edit(edit)?;
        // Sample before reading so a concurrent palette replacement always
        // causes another probe, even during the atomic config rename.
        let mut watcher = ReloadWatcher::new(&self.path, None, config.appearance.theme.as_deref());
        let config = theme::resolve(&self.path, config);
        let (stamp, durability) = write_document_atomic(&self.path, &contents, expected)?;
        watcher.last = Some(stamp);
        Ok(ConfigCommit {
            watcher,
            config,
            durability: durability.map_err(|source| LoadError::Durability {
                path: self.path.clone(),
                source,
            }),
        })
    }

    /// Validate a candidate without changing the persistent document.
    pub fn preview(&self, edit: ConfigEdit) -> Result<Config, LoadError> {
        self.prepare_edit(edit)
            .map(|(config, _)| theme::resolve(&self.path, config))
    }

    fn prepare_edit(&self, edit: ConfigEdit) -> Result<(Config, String), LoadError> {
        let validate = |text: &str| {
            Config::parse(text).map_err(|diagnostics| LoadError::Invalid {
                path: self.path.clone(),
                diagnostics,
            })
        };
        let mut document = editable_document(&self.path)?;
        match edit {
            ConfigEdit::SetCastVideo { preferences } => {
                validate(&document.to_string())?;
                let encoded = toml_edit::ser::to_document(&preferences).map_err(|error| {
                    LoadError::Invalid {
                        path: self.path.clone(),
                        diagnostics: vec![Diagnostic::new(
                            Some("cast.video".into()),
                            error.to_string(),
                        )],
                    }
                })?;
                let mut table = encoded.into_table();
                if document
                    .get("cast")
                    .is_some_and(toml_edit::Item::is_inline_table)
                {
                    document["cast"]["video"] = toml_edit::value(table.into_inline_table());
                } else {
                    table.set_implicit(true);
                    document["cast"]["video"] = toml_edit::Item::Table(table);
                }
            }
            ConfigEdit::SetHotZones { bindings } => {
                // Replacing the list could silently erase invalid bindings
                // from a manual edit that the live reload rejected.
                if document.contains_key("hot_zones") {
                    validate(&document.to_string())?;
                }
                apply_hot_zones(&mut document, bindings.as_deref())
            }
            ConfigEdit::SetDockMinimizeAnimation { style } => {
                apply_dock_minimize_animation(&mut document, style)
            }
            ConfigEdit::SetInput {
                touchpad,
                mouse,
                keyboard,
                mappings,
            } => apply_input(&mut document, &touchpad, mouse, keyboard, &mappings),
            ConfigEdit::SetOutput { settings } => apply_output(&mut document, settings),
            ConfigEdit::SetDisplayTopology { topology } => {
                apply_display_topology(&mut document, topology)
            }
            ConfigEdit::SetDesktopPreferences { preferences } => {
                apply_desktop_preferences(&mut document, &preferences)
            }
            ConfigEdit::SetSounds { settings } => {
                if !document
                    .get("sounds")
                    .is_some_and(toml_edit::Item::is_table_like)
                {
                    document["sounds"] = toml_edit::Item::Table(toml_edit::Table::new());
                }
                let sounds = &mut document["sounds"];
                sounds["theme"] = toml_edit::value(match settings.theme {
                    SoundTheme::Classic => "classic",
                    SoundTheme::Soft => "soft",
                });
                sounds["volume"] = toml_edit::value(i64::from(settings.volume));
                sounds["enabled"] = toml_edit::value(settings.enabled);
                sounds["adjustments"] = toml_edit::value(settings.adjustments);
                sounds["battery"] = toml_edit::value(settings.battery);
                sounds["notifications"] = toml_edit::value(settings.notifications);
                sounds["screenshots"] = toml_edit::value(settings.screenshots);
                sounds["workspaces"] = toml_edit::value(settings.workspaces);
            }
            ConfigEdit::SetIdle { settings } => {
                let encoded =
                    toml_edit::ser::to_document(&settings).map_err(|error| LoadError::Invalid {
                        path: self.path.clone(),
                        diagnostics: vec![Diagnostic::new(Some("idle".into()), error.to_string())],
                    })?;
                document["idle"] = toml_edit::Item::Table(encoded.into_table());
            }
            ConfigEdit::SetWallpaper { settings } => {
                apply_wallpaper_edit(&mut document, &settings);
            }
        }
        let contents = document.to_string();
        let config = validate(&contents)?;
        Ok((config, contents))
    }
}

fn apply_hot_zones(
    document: &mut DocumentMut,
    bindings: Option<&[tessera_desktop::hot_zone::HotZoneBinding]>,
) {
    use tessera_desktop::hot_zone::{EdgeOffset, HotZonePlace, HotZoneTrigger};
    use toml_edit::{Array, ArrayOfTables, Item, Table, value};

    if !document.contains_key("hot_zones") {
        if bindings.is_none() {
            return;
        }
        document["hot_zones"] = Item::Table(Table::new());
    }
    let zones = &mut document["hot_zones"];
    // Inline tables cannot contain an array of tables. Normalize just this
    // section, retaining the owner's proximity, dwell and any other keys.
    if let Some(inline) = zones.as_inline_table_mut() {
        *zones = Item::Table(std::mem::take(inline).into_table());
    }
    let Some(table) = zones.as_table_mut() else {
        // Leave malformed input intact for the ordinary config validator.
        return;
    };
    let _ = table.remove("binding");
    let Some(bindings) = bindings else {
        return;
    };
    if bindings.is_empty() {
        table["binding"] = value(Array::new());
        return;
    }
    let mut rows = ArrayOfTables::new();
    for binding in bindings {
        let mut row = Table::new();
        match binding.place {
            HotZonePlace::Edge { edge, at } => {
                row["edge"] = value(edge.name());
                if at != EdgeOffset::CENTER {
                    row["at"] = value(f64::from(at.permille()) / f64::from(EdgeOffset::MAX));
                }
            }
            HotZonePlace::Corner { corner } => {
                row["corner"] = value(corner.name());
            }
        }
        row["target"] = value(binding.target.name());
        if let Some(secondary) = binding.secondary {
            row["secondary"] = value(secondary.name());
        }
        if binding.trigger != binding.target.capability().default_trigger {
            row["trigger"] = value(match binding.trigger {
                HotZoneTrigger::Click => "click",
                HotZoneTrigger::Hover => "hover",
            });
        }
        rows.push(row);
    }
    table["binding"] = Item::ArrayOfTables(rows);
}

fn apply_desktop_preferences(document: &mut DocumentMut, preferences: &DesktopPreferences) {
    for key in ["appearance", "ui", "accessibility"] {
        if !document
            .get(key)
            .is_some_and(toml_edit::Item::is_table_like)
        {
            document[key] = toml_edit::Item::Table(toml_edit::Table::new());
        }
    }

    let appearance = &mut document["appearance"];
    if let Some(name) = &preferences.theme {
        appearance["theme"] = toml_edit::value(name.as_str());
    } else if let Some(table) = appearance.as_table_like_mut() {
        table.remove("theme");
    }
    appearance["color_scheme"] = toml_edit::value(match preferences.color_scheme {
        ColorScheme::System => "system",
        ColorScheme::Dark => "dark",
        ColorScheme::Light => "light",
    });
    if let Some(accent) = preferences.accent_color {
        appearance["accent_color"] = toml_edit::value(accent.to_hex());
    } else if let Some(table) = appearance.as_table_like_mut() {
        table.remove("accent_color");
    }
    appearance["contrast"] = toml_edit::value(match preferences.contrast {
        Contrast::Normal => "normal",
        Contrast::High => "high",
    });
    appearance["material"] = toml_edit::value(preferences.material.as_str());
    let power = preferences.material_power;
    if power == MaterialPowerPolicy::default() {
        // The defaults are implicit: an untouched policy leaves no table.
        if let Some(table) = appearance.as_table_like_mut() {
            table.remove("material_power");
        }
    } else {
        let mut table = toml_edit::Table::new();
        table["on_battery"] = toml_edit::value(power.on_battery.as_str());
        table["low_battery"] = toml_edit::value(power.low_battery.as_str());
        table["low_battery_percent"] = toml_edit::value(i64::from(power.low_battery_percent));
        table["power_saver"] = toml_edit::value(power.power_saver.as_str());
        appearance["material_power"] = if appearance.is_inline_table() {
            toml_edit::value(table.into_inline_table())
        } else {
            toml_edit::Item::Table(table)
        };
    }
    appearance["font_name"] = toml_edit::value(preferences.font_name.as_str());
    appearance["monospace_font_name"] = toml_edit::value(preferences.monospace_font_name.as_str());
    appearance["text_scale"] = toml_edit::value(preferences.text_scale);

    let ui = &mut document["ui"];
    ui["reduced_motion"] = toml_edit::value(preferences.reduced_motion);
    ui["icon_theme"] = toml_edit::value(preferences.icon_theme.as_str());
    ui["cursor_theme"] = toml_edit::value(preferences.cursor_theme.as_str());
    ui["cursor_size"] = toml_edit::value(i64::from(preferences.cursor_size));

    let a11y = &mut document["accessibility"];
    for key in ["visual", "keyboard", "screen_reader"] {
        if !a11y.get(key).is_some_and(toml_edit::Item::is_table_like) {
            a11y[key] = if a11y.is_inline_table() {
                toml_edit::value(toml_edit::InlineTable::new())
            } else {
                toml_edit::Item::Table(toml_edit::Table::new())
            };
        }
    }
    a11y["visual"]["zoom_factor"] =
        toml_edit::value(f64::from(preferences.accessibility.visual.zoom_factor));
    a11y["visual"]["invert_colors"] =
        toml_edit::value(preferences.accessibility.visual.invert_colors);
    a11y["visual"]["high_contrast"] =
        toml_edit::value(preferences.accessibility.visual.high_contrast);
    a11y["visual"]["daltonism"] =
        toml_edit::value(match preferences.accessibility.visual.daltonism {
            DaltonismMode::None => "none",
            DaltonismMode::Protanopia => "protanopia",
            DaltonismMode::Deuteranopia => "deuteranopia",
            DaltonismMode::Tritanopia => "tritanopia",
        });

    a11y["keyboard"]["sticky_keys"] =
        toml_edit::value(preferences.accessibility.keyboard.sticky_keys);
    a11y["keyboard"]["slow_keys_ms"] =
        toml_edit::value(i64::from(preferences.accessibility.keyboard.slow_keys_ms));
    a11y["keyboard"]["bounce_keys_ms"] =
        toml_edit::value(i64::from(preferences.accessibility.keyboard.bounce_keys_ms));

    a11y["screen_reader"]["enabled"] =
        toml_edit::value(preferences.accessibility.screen_reader.enabled);
}

fn apply_dock_minimize_animation(
    document: &mut DocumentMut,
    style: tessera_desktop::dock::MinimizeAnimationStyle,
) {
    if !document.get("dock").is_some_and(toml_edit::Item::is_table) {
        document["dock"] = toml_edit::Item::Table(toml_edit::Table::new());
    }
    document["dock"]["minimize_animation"] = toml_edit::value(style.name());
}

fn apply_wallpaper_edit(
    document: &mut DocumentMut,
    settings: &tessera_desktop::settings::WallpaperSettings,
) {
    use toml_edit::{ArrayOfTables, Item, Table, value};

    let clean = settings.normalized();
    if !document
        .get("wallpaper")
        .is_some_and(toml_edit::Item::is_table)
    {
        document["wallpaper"] = Item::Table(Table::new());
    }
    let Some(table) = document["wallpaper"].as_table_mut() else {
        return;
    };
    table["mode"] = value(clean.mode.as_str());
    table["pause_on_battery"] = value(clean.pause_on_battery);

    // Clear mode-specific keys so the resulting table always obeys the
    // strict per-mode schema validator.
    let _ = table.remove("source");
    let _ = table.remove("background");
    let _ = table.remove("max_shift");
    let _ = table.remove("transition_ms");
    let _ = table.remove("layer");

    match clean.mode {
        WallpaperMode::Image | WallpaperMode::Video => {
            if let Some(src) = clean.source {
                table["source"] = value(src);
            }
        }
        WallpaperMode::ThreeD => {
            if let Some(src) = clean.source {
                table["source"] = value(src);
            }
            if let Some(bg) = clean.background {
                table["background"] = value(bg);
            }
        }
        WallpaperMode::Parallax => {
            table["max_shift"] = value(f64::from(clean.max_shift));
            table["transition_ms"] = value(i64::from(clean.transition_ms));
            let mut layers = ArrayOfTables::new();
            for layer in clean.layers {
                let mut entry = Table::new();
                entry["path"] = value(layer.path);
                entry["depth"] = value(f64::from(layer.depth));
                layers.push(entry);
            }
            table["layer"] = Item::ArrayOfTables(layers);
        }
    }
}

/// Replace the complete `[input]` profile (touchpad, mouse, keyboard) while
/// preserving comments and unrelated keys.
fn apply_input(
    document: &mut DocumentMut,
    touchpad: &TouchpadConfig,
    mouse: tessera_primitives::input::MouseConfig,
    keyboard: tessera_primitives::input::KeyboardConfig,
    mappings: &[tessera_primitives::input::InputMapping],
) {
    if !document.get("input").is_some_and(toml_edit::Item::is_table) {
        document["input"] = toml_edit::Item::Table(toml_edit::Table::new());
    }
    for table in ["touchpad", "mouse", "keyboard"] {
        if !document["input"]
            .get(table)
            .is_some_and(toml_edit::Item::is_table)
        {
            document["input"][table] = toml_edit::Item::Table(toml_edit::Table::new());
        }
    }

    let touchpad_table = &mut document["input"]["touchpad"];
    touchpad_table["natural_scroll"] = toml_edit::value(touchpad.natural_scroll);
    touchpad_table["tap_to_click"] = toml_edit::value(touchpad.tap_to_click);
    touchpad_table["tap_and_drag"] = toml_edit::value(touchpad.tap_and_drag);
    touchpad_table["drag_lock"] = toml_edit::value(touchpad.drag_lock);
    touchpad_table["disable_while_typing"] = toml_edit::value(touchpad.disable_while_typing);
    touchpad_table["pointer_speed"] = toml_edit::value(f64::from(touchpad.pointer_speed));
    touchpad_table["scroll_speed"] = toml_edit::value(f64::from(touchpad.scroll_speed));
    touchpad_table["scroll_method"] = toml_edit::value(match touchpad.scroll_method {
        TouchpadScrollMethod::TwoFinger => "two-finger",
        TouchpadScrollMethod::Edge => "edge",
    });

    let mouse_table = &mut document["input"]["mouse"];
    mouse_table["natural_scroll"] = toml_edit::value(mouse.natural_scroll);
    mouse_table["pointer_speed"] = toml_edit::value(f64::from(mouse.pointer_speed));
    mouse_table["scroll_speed"] = toml_edit::value(f64::from(mouse.scroll_speed));

    let keyboard_table = &mut document["input"]["keyboard"];
    keyboard_table["repeat_rate"] = toml_edit::value(i64::from(keyboard.repeat_rate));
    keyboard_table["repeat_delay_ms"] = toml_edit::value(i64::from(keyboard.repeat_delay_ms));

    // The mapping array is part of the complete Input profile. Rebuild it in
    // place so comments on the three device tables survive while removed
    // bindings cannot linger as stale array entries.
    let mut table = toml_edit::ArrayOfTables::new();
    for mapping in mappings {
        let mut entry = toml_edit::Table::new();
        entry["device"] = toml_edit::value(mapping.device.clone());
        entry["output"] = toml_edit::value(mapping.output.clone());
        table.push(entry);
    }
    if let Some(input) = document["input"].as_table_mut() {
        if table.is_empty() {
            input.remove("mapping");
        } else {
            input["mapping"] = toml_edit::Item::ArrayOfTables(table);
        }
    }
}

fn apply_output(document: &mut DocumentMut, settings: tessera_desktop::settings::DisplaySettings) {
    let tessera_desktop::settings::DisplaySettings {
        connector,
        role,
        mode,
        scale,
        position,
        primary,
        vrr,
        tentative: _,
    } = settings;
    let mirror_source = role
        .as_ref()
        .and_then(tessera_desktop::output::OutputRole::mirror_source)
        .map(str::to_owned);
    if !document
        .get("output")
        .is_some_and(toml_edit::Item::is_array_of_tables)
    {
        document["output"] = toml_edit::Item::ArrayOfTables(toml_edit::ArrayOfTables::new());
    }
    let Some(outputs) = document["output"].as_array_of_tables_mut() else {
        return;
    };

    if primary {
        for table in outputs.iter_mut() {
            if table.get("connector").and_then(toml_edit::Item::as_str) != Some(connector.as_str())
            {
                table.remove("primary");
            }
        }
        for index in (0..outputs.len()).rev() {
            if outputs
                .get(index)
                .is_some_and(|table| !output_table_has_override(table))
            {
                outputs.remove(index);
            }
        }
    }

    let index = (0..outputs.len())
        .rev()
        .find(|index| {
            outputs.get(*index).is_some_and(|table| {
                table.get("connector").and_then(toml_edit::Item::as_str) == Some(connector.as_str())
            })
        })
        .unwrap_or_else(|| {
            let mut table = toml_edit::Table::new();
            table["connector"] = toml_edit::value(connector.as_str());
            outputs.push(table);
            outputs.len() - 1
        });
    let Some(output) = outputs.get_mut(index) else {
        return;
    };
    output["connector"] = toml_edit::value(connector);
    match mirror_source {
        Some(source) => {
            output["role"] = toml_edit::value("mirror");
            output["mirror_of"] = toml_edit::value(source);
            match mode {
                Some(mode) => output["mode"] = toml_edit::value(format_mode_spec(mode)),
                None => {
                    output.remove("mode");
                }
            }
            output.remove("scale");
            output.remove("position");
            output.remove("primary");
        }
        None => {
            match role {
                Some(tessera_desktop::output::OutputRole::Extend) => {
                    output["role"] = toml_edit::value("extend");
                }
                _ => {
                    output.remove("role");
                }
            }
            output.remove("mirror_of");
            match mode {
                Some(mode) => output["mode"] = toml_edit::value(format_mode_spec(mode)),
                None => {
                    output.remove("mode");
                }
            }
            match scale {
                Some(scale) => output["scale"] = toml_edit::value(scale),
                None => {
                    output.remove("scale");
                }
            }
            match position {
                Some(position) => {
                    let mut position_table = toml_edit::InlineTable::new();
                    position_table.insert("x", toml_edit::Value::from(i64::from(position.x)));
                    position_table.insert("y", toml_edit::Value::from(i64::from(position.y)));
                    output["position"] =
                        toml_edit::Item::Value(toml_edit::Value::InlineTable(position_table));
                }
                None => {
                    output.remove("position");
                }
            }
            if primary {
                output["primary"] = toml_edit::value(true);
            } else {
                output.remove("primary");
            }
        }
    }
    if let Some(vrr) = vrr {
        match vrr {
            tessera_desktop::output::VrrMode::Off => {
                output.remove("vrr");
            }
            tessera_desktop::output::VrrMode::On => {
                output["vrr"] = toml_edit::value("on");
            }
            tessera_desktop::output::VrrMode::Automatic => {
                output["vrr"] = toml_edit::value("auto");
            }
        }
    }
    // An Automatic edit that clears the last override must not leave an
    // entry that the schema rejects as "has no effect".
    let keep = output_table_has_override(output);
    if !keep {
        outputs.remove(index);
    }
}

fn apply_display_topology(
    document: &mut DocumentMut,
    topology: tessera_desktop::output::DisplayTopology,
) {
    if !document
        .get("display")
        .is_some_and(toml_edit::Item::is_table)
    {
        document["display"] = toml_edit::Item::Table(toml_edit::Table::new());
    }
    let name = match topology {
        tessera_desktop::output::DisplayTopology::Auto => "auto",
        tessera_desktop::output::DisplayTopology::Extend => "extend",
        tessera_desktop::output::DisplayTopology::Mirror => "mirror",
    };
    document["display"]["topology"] = toml_edit::value(name);
}

fn editable_document(path: &Path) -> Result<DocumentMut, LoadError> {
    match read_config_text(path) {
        Ok(text) => text
            .parse::<DocumentMut>()
            .map_err(|error| LoadError::Invalid {
                path: path.into(),
                diagnostics: vec![Diagnostic::new(None, format!("existing file: {error}"))],
            }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let mut document = DocumentMut::new();
            document["schema_version"] = toml_edit::value(i64::from(SUPPORTED_SCHEMA_VERSION));
            Ok(document)
        }
        Err(source) => Err(LoadError::Read {
            path: path.into(),
            source,
        }),
    }
}

fn output_table_has_override(table: &toml_edit::Table) -> bool {
    [
        "scale",
        "mode",
        "position",
        "transform",
        "role",
        "mirror_of",
        "vrr",
        "sdr_white_nits",
        "icc_profile",
    ]
    .iter()
    .any(|key| table.contains_key(key))
        || table
            .get("primary")
            .and_then(toml_edit::Item::as_bool)
            .unwrap_or(false)
        || table
            .get("hdr")
            .and_then(toml_edit::Item::as_bool)
            .unwrap_or(false)
        || table
            .get("deep_color")
            .and_then(toml_edit::Item::as_bool)
            .unwrap_or(false)
}

fn format_mode_spec(mode: tessera_desktop::output::ModeSpec) -> String {
    match mode.refresh_hz {
        Some(refresh) => format!("{}x{}@{refresh}", mode.width, mode.height),
        None => format!("{}x{}", mode.width, mode.height),
    }
}

pub(crate) fn write_document_atomic(
    path: &Path,
    contents: &str,
    expected: Option<&ReloadWatcher>,
) -> Result<(FileStamp, std::io::Result<()>), LoadError> {
    let Some(parent) = path.parent() else {
        return Err(LoadError::Write {
            path: path.into(),
            source: std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "configuration path has no parent directory",
            ),
        });
    };
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    std::fs::create_dir_all(parent).map_err(|source| LoadError::Write {
        path: path.into(),
        source,
    })?;
    let directory = std::fs::File::open(parent).map_err(|source| LoadError::Write {
        path: path.into(),
        source,
    })?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("config.toml");
    let mut temporary = None;
    for attempt in 0..32_u32 {
        let candidate = parent.join(format!(
            ".{file_name}.tessera-{}-{attempt}.tmp",
            std::process::id()
        ));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => {
                temporary = Some((candidate, file));
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(source) => {
                return Err(LoadError::Write {
                    path: path.into(),
                    source,
                });
            }
        }
    }
    let Some((temporary_path, mut file)) = temporary else {
        return Err(LoadError::Write {
            path: path.into(),
            source: std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "could not allocate a temporary configuration file",
            ),
        });
    };
    let write_result = (|| -> std::io::Result<FileStamp> {
        file.write_all(contents.as_bytes())?;
        file.sync_all()?;
        let stamp = FileStamp::read(file.metadata()?)?;
        drop(file);
        if expected.is_some_and(|baseline| !baseline.is_current(path)) {
            return Err(std::io::Error::other(
                "display configuration changed on disk",
            ));
        }
        std::fs::rename(&temporary_path, path)?;
        Ok(stamp)
    })();
    let stamp = write_result.map_err(|source| {
        let _ = std::fs::remove_file(&temporary_path);
        LoadError::Write {
            path: path.into(),
            source,
        }
    })?;
    Ok((stamp, directory.sync_all()))
}

/// The default config path: `$XDG_CONFIG_HOME/tessera/config.toml`, falling back
/// to `~/.config/tessera/config.toml` (ADR-0208). `None` when the home directory cannot be determined.
pub fn default_path() -> Option<PathBuf> {
    xdg_config_dir().map(|d| d.join("tessera").join("config.toml"))
}

/// Convert a byte offset into a 1-based source line by counting newlines
/// before it. Used only to enrich parse-error diagnostics; never panics.
pub(crate) fn byte_to_line(text: &str, offset: usize) -> usize {
    let upto = offset.min(text.len());
    1 + text[..upto].bytes().filter(|&b| b == b'\n').count()
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct FileStamp {
    device: u64,
    inode: u64,
    length: u64,
    modified: std::time::SystemTime,
}

impl FileStamp {
    fn read(metadata: std::fs::Metadata) -> std::io::Result<Self> {
        use std::os::unix::fs::MetadataExt;
        Ok(Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            length: metadata.len(),
            modified: metadata.modified()?,
        })
    }

    fn at(path: &Path) -> Option<Self> {
        std::fs::metadata(path).and_then(Self::read).ok()
    }
}

/// File identity and modification tracker for a configuration worker.
#[derive(Debug)]
pub struct ReloadWatcher {
    last: Option<FileStamp>,
    theme: Option<(PathBuf, Option<FileStamp>)>,
}

impl ReloadWatcher {
    /// Sample each file before reading it. Replacements during startup or
    /// reload then invalidate this baseline on the next probe. Even an
    /// invalid document gets a baseline so diagnostics fire once per edit.
    pub fn load(path: &Path) -> (Self, Result<Option<Config>, LoadError>) {
        let (watcher, document) = Self::capture(path);
        (
            watcher,
            document.map(|cfg| cfg.map(|cfg| theme::resolve(path, cfg))),
        )
    }

    /// Capture a baseline without decoding the external palette.
    pub fn at(path: &Path) -> Self {
        Self::capture(path).0
    }

    fn capture(path: &Path) -> (Self, Result<Option<Config>, LoadError>) {
        let last = FileStamp::at(path);
        let document = parse::read_document(path);
        let name = document
            .as_ref()
            .ok()
            .and_then(Option::as_ref)
            .and_then(|cfg| cfg.appearance.theme.as_deref());
        (Self::new(path, last, name), document)
    }

    fn new(path: &Path, last: Option<FileStamp>, name: Option<&str>) -> Self {
        let theme = name
            .filter(|name| tessera_theme::builtin(name).is_none())
            .map(|name| {
                let file = theme::path(path, name);
                let stamp = FileStamp::at(&file);
                (file, stamp)
            });
        Self { last, theme }
    }

    /// Check whether a prepared operation still refers to the tracked file.
    pub fn is_current(&self, path: &Path) -> bool {
        FileStamp::at(path) == self.last
            && self
                .theme
                .as_ref()
                .is_none_or(|(file, last)| FileStamp::at(file) == *last)
    }

    /// Consume a create, modify, replace, or delete transition.
    pub fn changed(&mut self, path: &Path) -> bool {
        if FileStamp::at(path) != self.last {
            *self = Self::at(path);
            return true;
        }
        if let Some((file, last)) = &mut self.theme {
            let current = FileStamp::at(file);
            if *last != current {
                *last = current;
                return true;
            }
        }
        false
    }
}
