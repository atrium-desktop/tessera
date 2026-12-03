use optics_ui::{Align, Frame, LayoutOpts, TextBuf};
use tessera_design::Design;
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
use tessera_i18n::{Localizer, Message};

use crate::module::{
    ApplyPolicy, ModuleAvailability, ModuleCategory, ModuleEvents, ModuleId, ModuleMetadata,
    SettingsModule,
};
use crate::widgets::{section_heading_layout, settings_card_layout};

pub(crate) const APPEARANCE_MODULE_ID: ModuleId = ModuleId::new("appearance");

/// Explicit-apply editor for the complete compositor-owned desktop preference
/// profile. Drafts remain local until the user applies them as one atomic IPC
/// settings transaction.
pub(crate) struct AppearanceModule {
    authoritative: DesktopPreferences,
    draft: DesktopPreferences,
    authoritative_wallpaper: tessera_desktop::settings::WallpaperSettings,
    draft_wallpaper_mode: i32,
    draft_wallpaper_source: TextBuf,
    accent_color: TextBuf,
    font_name: TextBuf,
    monospace_font_name: TextBuf,
    icon_theme: TextBuf,
    cursor_theme: TextBuf,
    /// What the shell draws right now, from the snapshot (ADR-0252). Live
    /// state: it is shown, never drafted.
    resolution: Option<ResolvedMaterial>,
    dirty: bool,
    invalid: bool,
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
            font_name: TextBuf::new(256, ""),
            monospace_font_name: TextBuf::new(256, ""),
            icon_theme: TextBuf::new(256, ""),
            cursor_theme: TextBuf::new(256, ""),
            resolution: None,
            dirty: false,
            invalid: false,
        };
        module.reset_editor();
        module
    }

    fn reset_editor(&mut self) {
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
        self.dirty = false;
        self.invalid = false;
    }

    fn reset_wallpaper(&mut self) {
        self.draft_wallpaper_mode = match self.authoritative_wallpaper.mode.as_str() {
            "3d" => 1,
            "video" => 2,
            "parallax" => 3,
            _ => 0,
        };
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

/// Dropdown row of `material`; rows follow [`Material::ALL`], cheapest first.
fn material_index(material: Material) -> i32 {
    Material::ALL
        .iter()
        .position(|candidate| *candidate == material)
        .map_or(0, |index| index as i32)
}

/// The material on dropdown row `index`; an out-of-range row is Opaque.
fn material_at(index: i32) -> Material {
    usize::try_from(index)
        .ok()
        .and_then(|index| Material::ALL.get(index).copied())
        .unwrap_or_default()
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
            icon: Glyph::Image.id(),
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
            availability: ModuleAvailability::Available,
        }
    }

    fn render(
        &mut self,
        frame: &mut Frame,
        i18n: &Localizer,
        design: &Design,
        out: &mut ModuleEvents,
    ) {
        frame.heading(i18n.text(Message::Appearance), 2);
        frame.label_with(
            i18n.text(Message::AppearanceDescription),
            &optics_ui::LabelOpts {
                size: design.typography.label,
                wrap: true,
                max_width: 560.0,
                ..Default::default()
            },
        );

        frame
            .column()
            .with_opts(&settings_card_layout(design))
            .show(|frame| {
                frame.heading(i18n.text(Message::AppearanceColorScheme), 3);
                frame
                    .row()
                    .with_opts(&section_heading_layout())
                    .show(|frame| {
                        frame.label_with(
                            i18n.text(Message::AppearanceColorScheme),
                            &optics_ui::LabelOpts {
                                size: design.typography.label,
                                ..Default::default()
                            },
                        );
                        frame.flex(1.0);
                        frame.spacer(0.0);
                        let mut selected = match self.draft.color_scheme {
                            ColorScheme::System => 0,
                            ColorScheme::Dark => 1,
                            ColorScheme::Light => 2,
                        };
                        frame.size_next(180.0, 30.0);
                        if frame.dropdown(
                            "##settings-color-scheme",
                            &mut selected,
                            &[
                                i18n.text(Message::SystemDefault),
                                i18n.text(Message::PreferDark),
                                i18n.text(Message::PreferLight),
                            ],
                        ) {
                            self.draft.color_scheme = match selected {
                                1 => ColorScheme::Dark,
                                2 => ColorScheme::Light,
                                _ => ColorScheme::System,
                            };
                            self.dirty = true;
                        }
                    });

                if text_field(
                    frame,
                    i18n.text(Message::AccentColor),
                    "##settings-accent-color",
                    &mut self.accent_color,
                    design,
                ) {
                    self.dirty = true;
                    self.invalid = false;
                }

                frame
                    .row()
                    .with_opts(&section_heading_layout())
                    .show(|frame| {
                        frame.label_with(
                            i18n.text(Message::Contrast),
                            &optics_ui::LabelOpts {
                                size: design.typography.label,
                                ..Default::default()
                            },
                        );
                        frame.flex(1.0);
                        frame.spacer(0.0);
                        let mut selected = i32::from(self.draft.contrast == Contrast::High);
                        frame.size_next(180.0, 30.0);
                        if frame.dropdown(
                            "##settings-contrast",
                            &mut selected,
                            &[
                                i18n.text(Message::NormalContrast),
                                i18n.text(Message::HighContrast),
                            ],
                        ) {
                            self.draft.contrast = if selected == 1 {
                                Contrast::High
                            } else {
                                Contrast::Normal
                            };
                            self.dirty = true;
                        }
                    });

                frame
                    .row()
                    .with_opts(&section_heading_layout())
                    .show(|frame| {
                        frame.label_with(
                            i18n.text(Message::Material),
                            &optics_ui::LabelOpts {
                                size: design.typography.label,
                                ..Default::default()
                            },
                        );
                        frame.flex(1.0);
                        frame.spacer(0.0);
                        let mut selected = material_index(self.draft.material);
                        frame.size_next(180.0, 30.0);
                        if frame.dropdown(
                            "##settings-material",
                            &mut selected,
                            &[
                                i18n.text(Message::MaterialOpaque),
                                i18n.text(Message::MaterialTranslucent),
                                i18n.text(Message::MaterialFrosted),
                                i18n.text(Message::MaterialLiquidGlass),
                            ],
                        ) {
                            self.draft.material = material_at(selected);
                            self.dirty = true;
                        }
                    });
                frame.label_with(
                    i18n.text(Message::MaterialDescription),
                    &optics_ui::LabelOpts {
                        size: design.typography.footnote,
                        wrap: true,
                        max_width: 560.0,
                        ..Default::default()
                    },
                );
                // The preference is what is edited; when a ceiling lowered it,
                // say what is drawn and why instead of letting the two differ
                // silently.
                if let Some(note) =
                    drawn_as_note(self.resolution, self.authoritative.material, i18n)
                {
                    frame.label_with(
                        &note,
                        &optics_ui::LabelOpts {
                            size: design.typography.footnote,
                            wrap: true,
                            max_width: 560.0,
                            ..Default::default()
                        },
                    );
                }

                frame
                    .row()
                    .with_opts(&section_heading_layout())
                    .show(|frame| {
                        frame.label_with(
                            i18n.text(Message::MaterialOnBattery),
                            &optics_ui::LabelOpts {
                                size: design.typography.label,
                                ..Default::default()
                            },
                        );
                        frame.flex(1.0);
                        frame.spacer(0.0);
                        let mut selected = material_index(self.draft.material_power.on_battery);
                        frame.size_next(180.0, 30.0);
                        if frame.dropdown(
                            "##settings-material-on-battery",
                            &mut selected,
                            &[
                                i18n.text(Message::MaterialOpaque),
                                i18n.text(Message::MaterialTranslucent),
                                i18n.text(Message::MaterialFrosted),
                                i18n.text(Message::MaterialNoLimit),
                            ],
                        ) {
                            self.draft.material_power.on_battery = material_at(selected);
                            self.dirty = true;
                        }
                    });
                frame.label_with(
                    i18n.text(Message::MaterialPowerDescription),
                    &optics_ui::LabelOpts {
                        size: design.typography.footnote,
                        wrap: true,
                        max_width: 560.0,
                        ..Default::default()
                    },
                );

                if frame
                    .setting_switch(
                        "settings-reduced-motion",
                        i18n.text(Message::ReducedMotion),
                        i18n.text(Message::ReducedMotionDescription),
                        &mut self.draft.reduced_motion,
                        false,
                    )
                    .changed
                {
                    self.dirty = true;
                }
            });

        frame
            .column()
            .with_opts(&settings_card_layout(design))
            .show(|frame| {
                frame.heading(i18n.text(Message::Wallpaper), 3);

                frame
                    .row()
                    .with_opts(&section_heading_layout())
                    .show(|frame| {
                        frame.label_with(
                            i18n.text(Message::WallpaperMode),
                            &optics_ui::LabelOpts {
                                size: design.typography.label,
                                ..Default::default()
                            },
                        );
                        frame.flex(1.0);
                        frame.spacer(0.0);
                        frame.size_next(180.0, 30.0);
                        if frame.dropdown(
                            "##settings-wallpaper-mode",
                            &mut self.draft_wallpaper_mode,
                            &[
                                i18n.text(Message::WallpaperModeImage),
                                i18n.text(Message::WallpaperMode3d),
                                i18n.text(Message::WallpaperModeVideo),
                                i18n.text(Message::WallpaperModeParallax),
                            ],
                        ) {
                            self.dirty = true;
                        }
                    });

                if text_field(
                    frame,
                    i18n.text(Message::WallpaperSource),
                    "##settings-wallpaper-source",
                    &mut self.draft_wallpaper_source,
                    design,
                ) {
                    self.dirty = true;
                    self.invalid = false;
                }

                frame
                    .row()
                    .with_opts(&LayoutOpts {
                        height: 28.0,
                        gap: 8.0,
                        cross: Align::Center,
                        ..Default::default()
                    })
                    .show(|frame| {
                        frame.size_next(90.0, 26.0);
                        if frame.button(i18n.text(Message::WallpaperBuiltin)) {
                            self.draft_wallpaper_mode = 1;
                            self.draft_wallpaper_source.set("builtin");
                            self.dirty = true;
                        }
                        frame.size_next(90.0, 26.0);
                        if frame.button("Default") {
                            self.draft_wallpaper_source.set("");
                            self.draft_wallpaper_mode = 0;
                            self.dirty = true;
                        }
                    });
            });

        frame
            .column()
            .with_opts(&settings_card_layout(design))
            .show(|frame| {
                frame.heading(i18n.text(Message::InterfaceFont), 3);
                if text_field(
                    frame,
                    i18n.text(Message::InterfaceFont),
                    "##settings-interface-font",
                    &mut self.font_name,
                    design,
                ) {
                    self.dirty = true;
                    self.invalid = false;
                }
                if text_field(
                    frame,
                    i18n.text(Message::MonospaceFont),
                    "##settings-monospace-font",
                    &mut self.monospace_font_name,
                    design,
                ) {
                    self.dirty = true;
                    self.invalid = false;
                }
                frame
                    .row()
                    .with_opts(&section_heading_layout())
                    .show(|frame| {
                        frame.label_with(
                            i18n.text(Message::TextScale),
                            &optics_ui::LabelOpts {
                                size: design.typography.label,
                                ..Default::default()
                            },
                        );
                        frame.flex(1.0);
                        frame.spacer(0.0);
                        frame.label_with(
                            &format!("{:.0}%", self.draft.text_scale * 100.0),
                            &optics_ui::LabelOpts {
                                size: design.typography.footnote,
                                ..Default::default()
                            },
                        );
                    });
                let mut scale = self.draft.text_scale as f32;
                if frame.slider("##settings-text-scale", &mut scale, 0.5, 3.0) {
                    self.draft.text_scale = f64::from((scale * 20.0).round() / 20.0);
                    self.dirty = true;
                }
            });

        frame
            .column()
            .with_opts(&settings_card_layout(design))
            .show(|frame| {
                frame.heading(i18n.text(Message::IconTheme), 3);
                if text_field(
                    frame,
                    i18n.text(Message::IconTheme),
                    "##settings-icon-theme",
                    &mut self.icon_theme,
                    design,
                ) {
                    self.dirty = true;
                    self.invalid = false;
                }
                if text_field(
                    frame,
                    i18n.text(Message::CursorTheme),
                    "##settings-cursor-theme",
                    &mut self.cursor_theme,
                    design,
                ) {
                    self.dirty = true;
                    self.invalid = false;
                }
                frame
                    .row()
                    .with_opts(&section_heading_layout())
                    .show(|frame| {
                        frame.label_with(
                            i18n.text(Message::CursorSize),
                            &optics_ui::LabelOpts {
                                size: design.typography.label,
                                ..Default::default()
                            },
                        );
                        frame.flex(1.0);
                        frame.spacer(0.0);
                        frame.label_with(
                            &format!("{} px", self.draft.cursor_size),
                            &optics_ui::LabelOpts {
                                size: design.typography.footnote,
                                ..Default::default()
                            },
                        );
                    });
                let mut size = self.draft.cursor_size as f32;
                if frame.slider("##settings-cursor-size", &mut size, 8.0, 128.0) {
                    self.draft.cursor_size = size.round() as u32;
                    self.dirty = true;
                }
            });

        if self.invalid {
            frame.label_with(
                i18n.text(Message::InvalidAppearanceSettings),
                &optics_ui::LabelOpts {
                    size: design.typography.footnote,
                    wrap: true,
                    max_width: 560.0,
                    ..Default::default()
                },
            );
        }
        frame.label_with(
            i18n.text(Message::AppearanceApplyHint),
            &optics_ui::LabelOpts {
                size: design.typography.footnote,
                wrap: true,
                max_width: 560.0,
                ..Default::default()
            },
        );
        frame
            .row()
            .with_opts(&LayoutOpts {
                height: 32.0,
                gap: 8.0,
                cross: Align::Center,
                ..Default::default()
            })
            .show(|frame| {
                frame.size_next(210.0, 30.0);
                if frame.button(i18n.text(Message::ApplyAppearanceSettings)) && self.dirty {
                    match self.candidate() {
                        Ok(preferences) => {
                            if preferences != self.authoritative {
                                out.actions
                                    .push(SettingsAction::SetDesktopPreferences { preferences });
                            }
                            let wallpaper_settings = tessera_desktop::settings::WallpaperSettings {
                                mode: match self.draft_wallpaper_mode {
                                    1 => "3d".into(),
                                    2 => "video".into(),
                                    3 => "parallax".into(),
                                    _ => "image".into(),
                                },
                                source: match self.draft_wallpaper_source.as_str().trim() {
                                    "" => None,
                                    val => Some(val.to_owned()),
                                },
                            };
                            if wallpaper_settings != self.authoritative_wallpaper {
                                out.actions.push(SettingsAction::SetWallpaper {
                                    settings: wallpaper_settings,
                                });
                            }
                            self.dirty = false;
                            self.invalid = false;
                        }
                        Err(_) => self.invalid = true,
                    }
                }
                frame.size_next(92.0, 30.0);
                if frame.button(i18n.text(Message::ResetAppearanceSettings)) {
                    self.reset_editor();
                }
            });
    }

    fn update_settings(&mut self, snapshot: &SettingsSnapshot) {
        self.authoritative = snapshot.preferences.clone();
        self.authoritative_wallpaper = snapshot.wallpaper.clone();
        self.resolution = snapshot.material;
        if !self.dirty {
            self.reset_editor();
        }
    }
}

fn text_field(
    frame: &mut Frame,
    label: &str,
    id: &str,
    buffer: &mut TextBuf,
    design: &Design,
) -> bool {
    let mut changed = false;
    frame
        .column()
        .with_opts(&LayoutOpts {
            gap: 4.0,
            cross: Align::Stretch,
            ..Default::default()
        })
        .show(|frame| {
            frame.label_with(
                label,
                &optics_ui::LabelOpts {
                    size: design.typography.footnote,
                    ..Default::default()
                },
            );
            let resp = frame.textedit(
                id,
                buffer,
                &optics_ui::TextEditOpts {
                    accept_tab: true,
                    select_all_on_focus: true,
                    ..Default::default()
                },
            );
            changed = resp.changed || resp.submitted;
        });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(material_at(-1), Material::Opaque);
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
