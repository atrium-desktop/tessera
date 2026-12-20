use optics_ui::{Align, CornerRadii, Frame, LayoutOpts, TextBuf};
use tessera_design::icons::Glyph;
use tessera_desktop::settings::AccentColor;
use tessera_desktop::settings::ColorScheme;
use tessera_desktop::settings::Contrast;
use tessera_desktop::settings::DesktopPreferences;
use tessera_desktop::settings::Material;
use tessera_desktop::settings::MaterialCeilingReason;
use tessera_desktop::settings::ResolvedMaterial;
use tessera_desktop::settings::SettingsAction;
use tessera_desktop::settings::SettingsSnapshot;
use tessera_desktop::settings::WallpaperSettings;
use tessera_i18n::{Localizer, Message};

use crate::kit::{self, ControlState, Name, SliderSpec, Tone, metrics};
use crate::module::{
    ApplyPolicy, DraftState, Kit, ModuleCategory, ModuleEvents, ModuleId, ModuleMetadata, PageTint,
    SettingsModule,
};

/// Wallpaper modes, in the order the menu lists them, with their config
/// spelling.
const WALLPAPER_MODES: [&str; 4] = ["image", "3d", "video", "parallax"];

pub(crate) const APPEARANCE_MODULE_ID: ModuleId = ModuleId::new("appearance");

/// Explicit-apply editor for the complete compositor-owned desktop preference
/// profile. Drafts remain local until the user applies them as one atomic IPC
/// settings transaction.
pub(crate) struct AppearanceModule {
    authoritative: DesktopPreferences,
    draft: DesktopPreferences,
    authoritative_wallpaper: tessera_desktop::settings::WallpaperSettings,
    draft_wallpaper_mode: usize,
    draft_wallpaper_source: TextBuf,
    accent_color: TextBuf,
    preview: Option<tessera_design::Design>,
    loaded_theme: Option<tessera_desktop::settings::ColorTheme>,
    font_name: TextBuf,
    monospace_font_name: TextBuf,
    icon_theme: TextBuf,
    cursor_theme: TextBuf,
    /// What the shell draws right now, from the snapshot (ADR-0252). Live
    /// state: it is shown, never drafted.
    resolution: Option<ResolvedMaterial>,
    /// The user edited the draft since it was last reset; decides whether a
    /// newer snapshot may replace it. Whether anything is pending is a diff.
    touched: bool,
}

impl AppearanceModule {
    pub(crate) fn new() -> Self {
        let preferences = DesktopPreferences::default();
        let wallpaper = tessera_desktop::settings::WallpaperSettings::default();
        let mut module = Self {
            authoritative: preferences.clone(),
            draft: preferences,
            authoritative_wallpaper: wallpaper,
            draft_wallpaper_mode: 0,
            draft_wallpaper_source: TextBuf::new(1024, ""),
            accent_color: TextBuf::new(16, ""),
            preview: None,
            loaded_theme: None,
            font_name: TextBuf::new(256, ""),
            monospace_font_name: TextBuf::new(256, ""),
            icon_theme: TextBuf::new(256, ""),
            cursor_theme: TextBuf::new(256, ""),
            resolution: None,
            touched: false,
        };
        module.reset_editor();
        module
    }

    fn reset_editor(&mut self) {
        self.preview = None;
        self.draft = self.authoritative.clone();
        self.reset_wallpaper();
        self.accent_color.set(
            &self
                .authoritative
                .accent_color
                .map(AccentColor::to_hex)
                .unwrap_or_default(),
        );
        self.font_name.set(&self.authoritative.font_name);
        self.monospace_font_name
            .set(&self.authoritative.monospace_font_name);
        self.icon_theme.set(&self.authoritative.icon_theme);
        self.cursor_theme.set(&self.authoritative.cursor_theme);
        self.touched = false;
    }

    fn refresh_preview(&mut self) {
        // Leave the last valid preview in place while a hex value is incomplete.
        if let Ok(candidate) = self.candidate() {
            self.preview = (candidate != self.authoritative).then(|| {
                tessera_design::Design::from_theme(
                    &candidate,
                    if candidate.theme == self.authoritative.theme {
                        self.loaded_theme
                    } else {
                        None
                    },
                )
            });
        }
    }

    fn reset_wallpaper(&mut self) {
        self.draft_wallpaper_mode = WALLPAPER_MODES
            .iter()
            .position(|mode| *mode == self.authoritative_wallpaper.mode)
            .unwrap_or(0);
        self.draft_wallpaper_source
            .set(self.authoritative_wallpaper.source.as_deref().unwrap_or(""));
    }

    fn candidate(&self) -> Result<DesktopPreferences, &'static str> {
        let mut preferences = self.draft.clone();
        preferences.accent_color = match self.accent_color.as_str().trim() {
            "" => None,
            value => Some(AccentColor::parse_hex(value)?),
        };
        preferences.font_name = self.font_name.as_str().trim().to_owned();
        preferences.monospace_font_name = self.monospace_font_name.as_str().trim().to_owned();
        preferences.icon_theme = self.icon_theme.as_str().trim().to_owned();
        preferences.cursor_theme = self.cursor_theme.as_str().trim().to_owned();
        preferences.validate()?;
        Ok(preferences)
    }

    /// Whether the draft differs from the authoritative profile. A draft that
    /// does not parse is an edit by definition: it came from the user.
    fn edited(&self) -> bool {
        self.touched
            && (self.wallpaper_candidate() != self.authoritative_wallpaper
                || self
                    .candidate()
                    .map_or(true, |preferences| preferences != self.authoritative))
    }

    fn wallpaper_candidate(&self) -> WallpaperSettings {
        WallpaperSettings {
            mode: WALLPAPER_MODES[self.draft_wallpaper_mode.min(WALLPAPER_MODES.len() - 1)].into(),
            source: match self.draft_wallpaper_source.as_str().trim() {
                "" => None,
                source => Some(source.to_owned()),
            },
        }
    }
}

/// The localized name of `material`, as the dropdown lists it.
fn material_name(material: Material, i18n: &Localizer) -> &str {
    i18n.text(match material {
        Material::Opaque => Message::MaterialOpaque,
        Material::Translucent => Message::MaterialTranslucent,
        Material::Frosted => Message::MaterialFrosted,
        Material::LiquidGlass => Message::MaterialLiquidGlass,
    })
}

/// "Drawn as … right now: …" when the live resolution lowered the saved
/// preference. `None` while the preference is drawn as chosen, before the
/// compositor reported a resolution, or when the resolution belongs to a
/// different preference than the one shown (a just-applied edit).
fn drawn_as_note(
    resolution: Option<ResolvedMaterial>,
    preference: Material,
    i18n: &Localizer,
) -> Option<String> {
    let resolution = resolution?;
    let reason = resolution.limited_by?;
    if resolution.preferred != preference || resolution.effective == resolution.preferred {
        return None;
    }
    let why = i18n.text(match reason {
        MaterialCeilingReason::Renderer => Message::MaterialLimitRenderer,
        MaterialCeilingReason::HighContrast => Message::MaterialLimitHighContrast,
        MaterialCeilingReason::OnBattery => Message::MaterialLimitOnBattery,
        MaterialCeilingReason::LowBattery => Message::MaterialLimitLowBattery,
        MaterialCeilingReason::PowerSaver => Message::MaterialLimitPowerSaver,
    });
    Some(i18n.material_drawn_as(material_name(resolution.effective, i18n), why))
}

/// Menu row of `material`; rows follow [`Material::ALL`], cheapest first.
fn material_index(material: Material) -> usize {
    Material::ALL
        .iter()
        .position(|candidate| *candidate == material)
        .unwrap_or(0)
}

/// The material on menu row `index`; an out-of-range row is Opaque.
fn material_at(index: usize) -> Material {
    Material::ALL.get(index).copied().unwrap_or_default()
}

impl Default for AppearanceModule {
    fn default() -> Self {
        Self::new()
    }
}

impl SettingsModule for AppearanceModule {
    fn metadata(&self) -> ModuleMetadata {
        ModuleMetadata {
            id: APPEARANCE_MODULE_ID,
            title: Message::Appearance,
            summary: Message::AppearanceDescription,
            icon: Glyph::Image.id(),
            tint: PageTint::Indigo,
            category: ModuleCategory::Personalization,
            keywords: &[
                "theme",
                "appearance",
                "wallpaper",
                "background",
                "contrast",
                "material",
                "glass",
                "blur",
                "transparency",
                "icons",
                "fonts",
                "cursor",
                "motion",
            ],
            apply_policy: ApplyPolicy::Explicit,
        }
    }

    fn render(&mut self, frame: &mut Frame, kit: &Kit, _out: &mut ModuleEvents) {
        let i18n = kit.i18n();
        let mut edited = false;

        kit.group(
            frame,
            "appearance-theme",
            Some(i18n.text(Message::AppearanceTheme)),
            None,
            |group| {
                let presets = tessera_design::themes::PRESETS;
                let custom = self
                    .authoritative
                    .theme
                    .as_deref()
                    .filter(|s| *s != "default" && !presets.iter().any(|(id, _)| id == s));
                let mut labels = vec![i18n.text(Message::SystemDefault)];
                labels.extend(presets.iter().map(|(_, label)| *label));
                if let Some(name) = custom {
                    labels.push(name);
                }
                let mut selected = match self.draft.theme.as_deref() {
                    None | Some("default") => 0,
                    Some(id) => presets
                        .iter()
                        .position(|(name, _)| *name == id)
                        .map_or(labels.len() - 1, |i| i + 1),
                };
                if group.segmented(
                    "appearance-palette",
                    i18n.text(Message::AppearanceTheme),
                    None,
                    &mut selected,
                    &labels,
                ) {
                    self.draft.theme = selected
                        .checked_sub(1)
                        .and_then(|index| presets.get(index).map(|(id, _)| *id).or(custom))
                        .map(str::to_owned);
                    edited = true;
                }
                let mut scheme = match self.draft.color_scheme {
                    ColorScheme::System => 0,
                    ColorScheme::Dark => 1,
                    ColorScheme::Light => 2,
                };
                if group.segmented(
                    "appearance-color-scheme",
                    i18n.text(Message::AppearanceColorScheme),
                    None,
                    &mut scheme,
                    &[
                        i18n.text(Message::SystemDefault),
                        i18n.text(Message::PreferDark),
                        i18n.text(Message::PreferLight),
                    ],
                ) {
                    self.draft.color_scheme = match scheme {
                        1 => ColorScheme::Dark,
                        2 => ColorScheme::Light,
                        _ => ColorScheme::System,
                    };
                    edited = true;
                }

                // Show the resolved ink including contrast adjustment and fallback.
                let accent_title = i18n.text(Message::AccentColor);
                let field_w = group.choice_width(metrics().field_width);
                edited |= group.row(accent_title, None, true, field_w, |f, kit| {
                    let gap = metrics().space_sm;
                    let swatch_d = kit.scaled(22.0);
                    f.row()
                        .with_opts(&LayoutOpts {
                            gap,
                            cross: Align::Center,
                            ..Default::default()
                        })
                        .show(|f| {
                            let p = kit.palette();
                            f.row()
                                .with_opts(&LayoutOpts {
                                    width: swatch_d,
                                    height: swatch_d,
                                    bg: p.accent,
                                    border: p.control_border,
                                    border_width: kit.design.strokes.hairline,
                                    corner_radii: CornerRadii::uniform(swatch_d * 0.5),
                                    ..Default::default()
                                })
                                .show(|_| {});
                            kit::field(
                                f,
                                kit,
                                "appearance-accent-color",
                                Name {
                                    title: accent_title,
                                    description: None,
                                },
                                &mut self.accent_color,
                                Some(i18n.text(Message::AccentColorPlaceholder)),
                                field_w - swatch_d - gap,
                            )
                        })
                        .1
                });

                let mut contrast = usize::from(self.draft.contrast == Contrast::High);
                if group.segmented(
                    "appearance-contrast",
                    i18n.text(Message::Contrast),
                    None,
                    &mut contrast,
                    &[
                        i18n.text(Message::NormalContrast),
                        i18n.text(Message::HighContrast),
                    ],
                ) {
                    self.draft.contrast = if contrast == 1 {
                        Contrast::High
                    } else {
                        Contrast::Normal
                    };
                    edited = true;
                }

                edited |= group.switch(
                    "appearance-reduced-motion",
                    i18n.text(Message::ReducedMotion),
                    Some(i18n.text(Message::ReducedMotionDescription)),
                    &mut self.draft.reduced_motion,
                    true,
                );
            },
        );

        let materials = [
            i18n.text(Message::MaterialOpaque),
            i18n.text(Message::MaterialTranslucent),
            i18n.text(Message::MaterialFrosted),
            i18n.text(Message::MaterialLiquidGlass),
        ];
        kit.group(
            frame,
            "appearance-material",
            Some(i18n.text(Message::Material)),
            Some(i18n.text(Message::MaterialDescription)),
            |group| {
                let mut material = material_index(self.draft.material);
                if group.choice(
                    "appearance-material",
                    i18n.text(Message::Material),
                    None,
                    &mut material,
                    &materials,
                    true,
                ) {
                    self.draft.material = material_at(material);
                    edited = true;
                }
                // The preference is what is edited; when a ceiling lowered
                // it, say what is drawn and why instead of letting the two
                // differ silently.
                if let Some(note) =
                    drawn_as_note(self.resolution, self.authoritative.material, i18n)
                {
                    group.note(Some(Tone::Warning), &note);
                }
                let mut on_battery = material_index(self.draft.material_power.on_battery);
                if group.choice(
                    "appearance-material-on-battery",
                    i18n.text(Message::MaterialOnBattery),
                    Some(i18n.text(Message::MaterialPowerDescription)),
                    &mut on_battery,
                    &[
                        materials[0],
                        materials[1],
                        materials[2],
                        i18n.text(Message::MaterialNoLimit),
                    ],
                    true,
                ) {
                    self.draft.material_power.on_battery = material_at(on_battery);
                    edited = true;
                }
            },
        );

        kit.group(
            frame,
            "appearance-wallpaper",
            Some(i18n.text(Message::Wallpaper)),
            None,
            |group| {
                edited |= group.choice(
                    "appearance-wallpaper-mode",
                    i18n.text(Message::WallpaperMode),
                    None,
                    &mut self.draft_wallpaper_mode,
                    &[
                        i18n.text(Message::WallpaperModeImage),
                        i18n.text(Message::WallpaperMode3d),
                        i18n.text(Message::WallpaperModeVideo),
                        i18n.text(Message::WallpaperModeParallax),
                    ],
                    true,
                );
                edited |= group.field(
                    "appearance-wallpaper-source",
                    i18n.text(Message::WallpaperSource),
                    None,
                    &mut self.draft_wallpaper_source,
                    Some(i18n.text(Message::WallpaperSourcePlaceholder)),
                );
                group.custom(|f, kit| {
                    f.row()
                        .with_opts(&LayoutOpts {
                            gap: metrics().space_sm,
                            cross: Align::Center,
                            ..Default::default()
                        })
                        .show(|f| {
                            f.flex(1.0);
                            f.spacer(0.0);
                            if kit::button(
                                f,
                                kit,
                                i18n.text(Message::WallpaperDefault),
                                false,
                                false,
                            ) {
                                self.draft_wallpaper_source.set("");
                                self.draft_wallpaper_mode = 0;
                                edited = true;
                            }
                            if kit::button(
                                f,
                                kit,
                                i18n.text(Message::WallpaperBuiltin),
                                false,
                                false,
                            ) {
                                self.draft_wallpaper_mode = 1;
                                self.draft_wallpaper_source.set("builtin");
                                edited = true;
                            }
                        });
                });
            },
        );

        kit.group(
            frame,
            "appearance-fonts",
            Some(i18n.text(Message::AppearanceFonts)),
            None,
            |group| {
                edited |= group.field(
                    "appearance-interface-font",
                    i18n.text(Message::InterfaceFont),
                    None,
                    &mut self.font_name,
                    None,
                );
                edited |= group.field(
                    "appearance-monospace-font",
                    i18n.text(Message::MonospaceFont),
                    None,
                    &mut self.monospace_font_name,
                    None,
                );
                let mut scale = self.draft.text_scale as f32;
                let reading = format!("{:.0}%", self.draft.text_scale * 100.0);
                if group.slider(
                    &SliderSpec {
                        id: "appearance-text-scale",
                        title: i18n.text(Message::TextScale),
                        value_text: &reading,
                        range: (0.5, 3.0),
                        ends: Some(("50%", "300%")),
                        state: ControlState::Enabled,
                    },
                    &mut scale,
                ) {
                    self.draft.text_scale = f64::from((scale * 20.0).round() / 20.0);
                    edited = true;
                }
            },
        );

        kit.group(
            frame,
            "appearance-icons-cursor",
            Some(i18n.text(Message::AppearanceIconsAndCursor)),
            None,
            |group| {
                edited |= group.field(
                    "appearance-icon-theme",
                    i18n.text(Message::IconTheme),
                    None,
                    &mut self.icon_theme,
                    None,
                );
                edited |= group.field(
                    "appearance-cursor-theme",
                    i18n.text(Message::CursorTheme),
                    None,
                    &mut self.cursor_theme,
                    None,
                );
                let mut size = self.draft.cursor_size as f32;
                let reading = format!("{} px", self.draft.cursor_size);
                if group.slider(
                    &SliderSpec {
                        id: "appearance-cursor-size",
                        title: i18n.text(Message::CursorSize),
                        value_text: &reading,
                        range: (8.0, 128.0),
                        ends: None,
                        state: ControlState::Enabled,
                    },
                    &mut size,
                ) {
                    self.draft.cursor_size = size.round() as u32;
                    edited = true;
                }
            },
        );

        kit.footnote(frame, i18n.text(Message::AppearanceApplyHint));
        self.touched |= edited;
        if edited {
            self.refresh_preview();
        }
    }

    fn preview_design(&self) -> Option<&tessera_design::Design> {
        self.preview.as_ref()
    }

    fn draft_state(&self) -> DraftState {
        if !self.edited() {
            DraftState::Clean
        } else if self.candidate().is_err() {
            DraftState::Invalid(Message::InvalidAppearanceSettings)
        } else {
            DraftState::Dirty
        }
    }

    fn apply(&mut self, out: &mut ModuleEvents) {
        if self.draft_state() != DraftState::Dirty {
            return;
        }
        let Ok(preferences) = self.candidate() else {
            return;
        };
        if preferences != self.authoritative {
            out.actions.push(SettingsAction::SetDesktopPreferences {
                preferences: preferences.clone(),
            });
        }
        let wallpaper = self.wallpaper_candidate();
        if wallpaper != self.authoritative_wallpaper {
            out.actions.push(SettingsAction::SetWallpaper {
                settings: wallpaper.clone(),
            });
        }
        // The draft is now what the compositor holds; the confirming
        // snapshot (or a rejection's fresh one) replaces it.
        // The loaded palette belongs to the previous identifier. Until
        // confirmation, resolve the new preset directly from the catalog.
        if preferences.theme != self.authoritative.theme {
            self.loaded_theme = None;
        }
        self.authoritative = preferences;
        self.authoritative_wallpaper = wallpaper;
        self.touched = false;
    }

    fn revert(&mut self) {
        self.reset_editor();
    }

    fn update_settings(&mut self, snapshot: &SettingsSnapshot) {
        // Decide against the profile the draft was edited from: an untouched
        // draft, or one edited back to where it started, follows the new
        // snapshot; a pending edit survives it.
        let pending = self.edited();
        self.authoritative = snapshot.preferences.clone();
        self.loaded_theme = snapshot.color_theme;
        self.authoritative_wallpaper = snapshot.wallpaper.clone();
        self.resolution = snapshot.material;
        if pending {
            self.refresh_preview();
        } else {
            self.reset_editor();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_is_local_until_apply_and_revert_restores_the_snapshot() {
        let mut module = AppearanceModule::new();
        module.accent_color.set("#FFEE00");
        module.touched = true;
        module.refresh_preview();
        let preview = *module.preview_design().unwrap();
        assert_eq!(
            preview.colors.application_accent.components(),
            (255, 238, 0, 255)
        );
        assert_eq!(module.authoritative.accent_color, None);
        module.accent_color.set("#F");
        module.refresh_preview();
        assert_eq!(module.preview_design(), Some(&preview));
        module.revert();
        assert!(module.preview_design().is_none());
        assert_eq!(module.draft_state(), DraftState::Clean);
    }

    #[test]
    fn edits_before_apply_confirmation_use_the_new_preset() {
        let mut module = AppearanceModule::new();
        let mut snapshot = SettingsSnapshot::default();
        snapshot.preferences.theme = Some("custom".into());
        snapshot.color_theme = Some(Default::default());
        module.update_settings(&snapshot);
        module.draft.theme = Some("forest".into());
        module.touched = true;
        module.refresh_preview();
        module.apply(&mut ModuleEvents::default());
        assert_eq!(module.authoritative.theme.as_deref(), Some("forest"));
        module.draft.color_scheme = ColorScheme::Light;
        module.touched = true;
        module.refresh_preview();
        let expected = tessera_design::Design::for_preferences(&module.candidate().unwrap());
        assert_eq!(module.preview_design(), Some(&expected));
    }

    #[test]
    fn candidate_parses_accent_and_trims_names() {
        let mut module = AppearanceModule::new();
        module.accent_color.set("#3366FF");
        module.icon_theme.set(" Papirus ");
        let preferences = module.candidate().unwrap();
        assert_eq!(preferences.accent_color.unwrap().to_hex(), "#3366FF");
        assert_eq!(preferences.icon_theme, "Papirus");
    }

    #[test]
    fn material_dropdown_rows_round_trip_every_material() {
        for material in Material::ALL {
            assert_eq!(material_at(material_index(material)), material);
        }
        assert_eq!(material_at(99), Material::Opaque);
    }

    #[test]
    fn a_ceiling_is_explained_and_an_unlimited_preference_is_not() {
        let i18n = Localizer::default();
        let limited = ResolvedMaterial {
            preferred: Material::Frosted,
            effective: Material::Translucent,
            limited_by: Some(MaterialCeilingReason::LowBattery),
        };
        let note = drawn_as_note(Some(limited), Material::Frosted, &i18n).expect("a note");
        assert!(
            note.contains("Translucent") && note.contains("battery is low"),
            "{note}"
        );
        let chosen = ResolvedMaterial {
            preferred: Material::Frosted,
            effective: Material::Frosted,
            limited_by: None,
        };
        assert_eq!(drawn_as_note(Some(chosen), Material::Frosted, &i18n), None);
        assert_eq!(drawn_as_note(None, Material::Frosted, &i18n), None);
        assert_eq!(
            drawn_as_note(Some(limited), Material::Opaque, &i18n),
            None,
            "a resolution of another preference is not shown against this one"
        );
    }

    #[test]
    fn the_on_battery_limit_reaches_the_transaction() {
        let mut module = AppearanceModule::new();
        module.draft.material_power.on_battery = Material::Translucent;
        assert_eq!(
            module.candidate().unwrap().material_power.on_battery,
            Material::Translucent
        );
    }

    #[test]
    fn a_material_choice_reaches_the_transaction() {
        let mut module = AppearanceModule::new();
        module.draft.material = Material::Frosted;
        assert_eq!(module.candidate().unwrap().material, Material::Frosted);
    }

    #[test]
    fn a_draft_with_a_partial_accent_is_reported_invalid_before_apply() {
        let mut module = AppearanceModule::new();
        assert_eq!(module.draft_state(), DraftState::Clean);
        module.accent_color.set("#33");
        module.touched = true;
        assert_eq!(
            module.draft_state(),
            DraftState::Invalid(Message::InvalidAppearanceSettings)
        );
        let mut out = ModuleEvents::default();
        module.apply(&mut out);
        assert!(out.actions.is_empty(), "an invalid draft never leaves");
        module.accent_color.set("#3366FF");
        assert_eq!(module.draft_state(), DraftState::Dirty);
        module.apply(&mut out);
        assert_eq!(out.actions.len(), 1);
        assert_eq!(module.draft_state(), DraftState::Clean);
    }

    #[test]
    fn toggling_a_setting_twice_leaves_nothing_to_apply() {
        let mut module = AppearanceModule::new();
        module.draft.reduced_motion = !module.draft.reduced_motion;
        module.touched = true;
        assert_eq!(module.draft_state(), DraftState::Dirty);
        module.draft.reduced_motion = !module.draft.reduced_motion;
        assert_eq!(module.draft_state(), DraftState::Clean);
    }

    #[test]
    fn a_snapshot_replaces_an_untouched_draft_and_spares_a_pending_one() {
        let mut module = AppearanceModule::new();
        let mut external = SettingsSnapshot::default();
        external.preferences.reduced_motion = !external.preferences.reduced_motion;
        module.update_settings(&external);
        assert_eq!(
            module.draft.reduced_motion, external.preferences.reduced_motion,
            "an untouched draft follows the desktop"
        );
        assert_eq!(module.draft_state(), DraftState::Clean);

        module.icon_theme.set("Papirus");
        module.touched = true;
        let mut newer = external.clone();
        newer.revision += 1;
        newer.preferences.cursor_size += 8;
        module.update_settings(&newer);
        assert_eq!(
            module.icon_theme.as_str(),
            "Papirus",
            "a pending edit survives"
        );
        assert_eq!(module.draft_state(), DraftState::Dirty);
    }

    #[test]
    fn wallpaper_modes_round_trip_through_the_menu() {
        let mut module = AppearanceModule::new();
        for (index, mode) in WALLPAPER_MODES.iter().enumerate() {
            module.authoritative_wallpaper.mode = (*mode).into();
            module.reset_wallpaper();
            assert_eq!(module.draft_wallpaper_mode, index);
            assert_eq!(module.wallpaper_candidate().mode, *mode);
        }
    }

    #[test]
    fn invalid_accent_does_not_form_a_transaction() {
        let mut module = AppearanceModule::new();
        module.accent_color.set("blue");
        assert!(module.candidate().is_err());
    }

    #[test]
    fn wallpaper_editor_initializes_and_resets() {
        let mut module = AppearanceModule::new();
        assert_eq!(module.draft_wallpaper_mode, 0);
        assert_eq!(module.draft_wallpaper_source.as_str(), "");
        module.draft_wallpaper_mode = 1;
        module.draft_wallpaper_source.set("builtin");
        module.reset_editor();
        assert_eq!(module.draft_wallpaper_mode, 0);
        assert_eq!(module.draft_wallpaper_source.as_str(), "");
    }
}
