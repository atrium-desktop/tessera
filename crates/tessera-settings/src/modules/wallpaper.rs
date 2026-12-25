use optics_ui::{Align, Frame, LayoutOpts, TextBuf};
use tessera_design::icons::Glyph;
use tessera_desktop::settings::{
    SettingsAction, SettingsSnapshot, WallpaperMode, WallpaperSettings,
};
use tessera_i18n::Message;

use crate::kit::{self, Panel, Tone, WallpaperPreviewStatus, metrics};
use crate::module::{
    ApplyPolicy, DraftState, Kit, ModuleCategory, ModuleEvents, ModuleId, ModuleMetadata, PageTint,
    SettingsModule,
};

pub(crate) const WALLPAPER_MODULE_ID: ModuleId = ModuleId::new("wallpaper");

/// Dedicated Wallpaper page with live WYSIWYG preview (image and video),
/// file chooser integration, and power policy.
pub(crate) struct WallpaperModule {
    authoritative: WallpaperSettings,
    mode: WallpaperMode,
    source: TextBuf,
    pause_on_battery: bool,
    touched: bool,
}

impl WallpaperModule {
    pub(crate) fn new() -> Self {
        let authoritative = WallpaperSettings::default();
        let mut module = Self {
            mode: authoritative.mode,
            source: TextBuf::new(1024, ""),
            pause_on_battery: authoritative.pause_on_battery,
            authoritative,
            touched: false,
        };
        module.reset_editor();
        module
    }

    fn reset_editor(&mut self) {
        self.mode = self.authoritative.mode;
        self.source
            .set(self.authoritative.source.as_deref().unwrap_or(""));
        self.pause_on_battery = self.authoritative.pause_on_battery;
        self.touched = false;
    }

    fn candidate(&self) -> WallpaperSettings {
        WallpaperSettings {
            mode: self.mode,
            source: match self.source.as_str().trim() {
                "" => None,
                s => Some(s.to_owned()),
            },
            pause_on_battery: self.pause_on_battery,
        }
        .normalized()
    }

    fn edited(&self) -> bool {
        self.touched && self.candidate() != self.authoritative.normalized()
    }
}

impl Default for WallpaperModule {
    fn default() -> Self {
        Self::new()
    }
}

impl SettingsModule for WallpaperModule {
    fn metadata(&self) -> ModuleMetadata {
        ModuleMetadata {
            id: WALLPAPER_MODULE_ID,
            title: Message::Wallpaper,
            summary: Message::WallpaperDescription,
            icon: Glyph::Image.id(),
            tint: PageTint::Indigo,
            category: ModuleCategory::Personalization,
            keywords: &["wallpaper", "background", "video", "image"],
            apply_policy: ApplyPolicy::Explicit,
        }
    }

    fn render(&mut self, frame: &mut Frame, kit: &Kit, _out: &mut ModuleEvents) {
        let i18n = kit.i18n();
        let mut edited = false;
        let mut pick = false;

        if let Some(path) = &kit.wallpaper_picked {
            self.source.set(path);
            edited = true;
        }

        // 1. Live 16:9 WYSIWYG Preview Card
        let preview_node = kit.group(
            frame,
            "wallpaper-preview",
            Some(i18n.text(Message::WallpaperPreview)),
            None,
            |group| {
                let preview_h = (group.inner_width() * 0.5625).clamp(180.0, 320.0);
                let (node, _clicked) = group.canvas(Message::WallpaperPreview, preview_h);
                match kit.wallpaper_status {
                    Some(WallpaperPreviewStatus::Loading) => {
                        group.note(
                            Some(Tone::Info),
                            i18n.text(Message::WallpaperPreviewLoading),
                        );
                    }
                    Some(WallpaperPreviewStatus::Failed) => {
                        group.note(
                            Some(Tone::Warning),
                            i18n.text(Message::WallpaperPreviewError),
                        );
                    }
                    _ => {
                        group.note(None, i18n.text(Message::WallpaperPreviewHint));
                    }
                }
                node
            },
        );

        // 2. Mode & Source Card
        kit.group(
            frame,
            "wallpaper-mode-source",
            Some(i18n.text(Message::WallpaperMode)),
            None,
            |group| {
                let mut selected = WallpaperMode::ALL
                    .iter()
                    .position(|m| *m == self.mode)
                    .unwrap_or(0);
                if group.segmented(
                    "wallpaper-mode",
                    i18n.text(Message::WallpaperMode),
                    None,
                    &mut selected,
                    &[
                        i18n.text(Message::WallpaperModeImage),
                        i18n.text(Message::WallpaperModeVideo),
                    ],
                ) {
                    self.mode = WallpaperMode::ALL[selected.min(WallpaperMode::ALL.len() - 1)];
                    edited = true;
                }

                edited |= group.field(
                    "wallpaper-source",
                    i18n.text(Message::WallpaperSource),
                    None,
                    &mut self.source,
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
                                i18n.text(Message::WallpaperChooseFile),
                                true,
                                false,
                            ) {
                                pick = true;
                            }
                            if self.mode == WallpaperMode::Image
                                && kit::button(
                                    f,
                                    kit,
                                    i18n.text(Message::WallpaperDefault),
                                    false,
                                    false,
                                )
                            {
                                self.source.set("");
                                edited = true;
                            }
                        });
                });
            },
        );

        // 3. Performance & Power Card
        kit.group(
            frame,
            "wallpaper-performance",
            Some(i18n.text(Message::WallpaperPerformance)),
            None,
            |group| {
                edited |= group.switch(
                    "wallpaper-pause-on-battery",
                    i18n.text(Message::WallpaperPauseOnBattery),
                    Some(i18n.text(Message::WallpaperPauseOnBatteryDescription)),
                    &mut self.pause_on_battery,
                    true,
                );
            },
        );

        kit.footnote(frame, i18n.text(Message::WallpaperApplyHint));
        self.touched |= edited;

        kit.panel.set(Some((
            preview_node,
            Panel::Wallpaper {
                draft: self.candidate(),
                pick,
            },
        )));
    }

    fn draft_state(&self) -> DraftState {
        if !self.edited() {
            DraftState::Clean
        } else if self.candidate().validate().is_err() {
            DraftState::Invalid(Message::WallpaperInvalid)
        } else {
            DraftState::Dirty
        }
    }

    fn apply(&mut self, out: &mut ModuleEvents) {
        if self.draft_state() != DraftState::Dirty {
            return;
        }
        let candidate = self.candidate();
        if candidate.validate().is_err() {
            return;
        }
        out.actions.push(SettingsAction::SetWallpaper {
            settings: candidate.clone(),
        });
        self.authoritative = candidate;
        self.touched = false;
    }

    fn revert(&mut self) {
        self.reset_editor();
    }

    fn update_settings(&mut self, snapshot: &SettingsSnapshot) {
        let pending = self.edited();
        self.authoritative = snapshot.wallpaper.clone();
        if !pending {
            self.reset_editor();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_to_video_requires_source_before_apply() {
        let mut module = WallpaperModule::new();
        module.mode = WallpaperMode::Video;
        module.touched = true;
        assert_eq!(
            module.draft_state(),
            DraftState::Invalid(Message::WallpaperInvalid)
        );
        module.source.set("/tmp/ambient.mp4");
        assert_eq!(module.draft_state(), DraftState::Dirty);
        let mut out = ModuleEvents::default();
        module.apply(&mut out);
        assert_eq!(out.actions.len(), 1);
        assert_eq!(module.draft_state(), DraftState::Clean);
    }

    #[test]
    fn image_mode_accepts_empty_source_for_builtin_wallpaper() {
        let mut module = WallpaperModule::new();
        module.authoritative = WallpaperSettings {
            mode: WallpaperMode::Video,
            source: Some("/tmp/ambient.mp4".into()),
            pause_on_battery: true,
        };
        module.reset_editor();
        module.mode = WallpaperMode::Image;
        module.source.set("");
        module.touched = true;
        assert_eq!(module.draft_state(), DraftState::Dirty);
    }

    #[test]
    fn pause_on_battery_toggle_reaches_transaction() {
        let mut module = WallpaperModule::new();
        assert!(module.pause_on_battery);
        module.pause_on_battery = false;
        module.touched = true;
        assert_eq!(module.draft_state(), DraftState::Dirty);
        let mut out = ModuleEvents::default();
        module.apply(&mut out);
        assert!(matches!(
            out.actions.as_slice(),
            [SettingsAction::SetWallpaper { settings }] if !settings.pause_on_battery
        ));
    }
}
