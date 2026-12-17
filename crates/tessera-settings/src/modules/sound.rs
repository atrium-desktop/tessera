//! Persistent desktop feedback. Device routing stays in Control Center.
use crate::kit::{ControlState, SliderSpec};
use crate::module::{
    ApplyPolicy, Kit, ModuleCategory, ModuleEvents, ModuleId, ModuleMetadata, PageTint,
    SettingsModule,
};
use optics_ui::Frame;
use tessera_design::icons::Glyph;
use tessera_desktop::settings::{SettingsAction, SettingsSnapshot, SoundConfig, SoundTheme};
use tessera_i18n::Message;

#[derive(Default)]
pub(crate) struct SoundModule(SoundConfig);

impl SettingsModule for SoundModule {
    fn metadata(&self) -> ModuleMetadata {
        ModuleMetadata {
            id: ModuleId::new("sound"),
            title: Message::Sound,
            summary: Message::SoundDescription,
            icon: Glyph::Volume2.id(),
            tint: PageTint::Teal,
            category: ModuleCategory::Personalization,
            keywords: &[
                "audio",
                "sound",
                "volume",
                "effects",
                "notifications",
                "声音",
                "音效",
                "音量",
            ],
            apply_policy: ApplyPolicy::Instant,
        }
    }

    fn render(&mut self, frame: &mut Frame, kit: &Kit, out: &mut ModuleEvents) {
        let i = kit.i18n();
        let mut s = self.0;
        kit.group(frame, "sound-design", None, None, |g| {
            g.switch(
                "sound-enabled",
                i.text(Message::SoundEffects),
                Some(i.text(Message::SoundHint)),
                &mut s.enabled,
                true,
            );
            let mut theme = usize::from(s.theme == SoundTheme::Soft);
            if g.segmented(
                "sound-theme",
                i.text(Message::SoundTheme),
                None,
                &mut theme,
                &[i.text(Message::SoundClassic), i.text(Message::SoundSoft)],
            ) {
                s.theme = if theme == 0 {
                    SoundTheme::Classic
                } else {
                    SoundTheme::Soft
                };
            }
            let mut gain = f32::from(s.volume);
            if g.slider(
                &SliderSpec {
                    id: "sound-volume",
                    title: i.text(Message::SoundGain),
                    value_text: &format!("{}%", s.volume),
                    range: (0., 100.),
                    ends: None,
                    state: ControlState::enabled_if(s.enabled),
                },
                &mut gain,
            ) {
                s.volume = gain.round().clamp(0., 100.) as u8;
            }
        });
        kit.group(
            frame,
            "sound-events",
            Some(i.text(Message::SoundEvents)),
            None,
            |g| {
                for (id, label, flag) in [
                    (
                        "sound-adjustments",
                        Message::SoundAdjustments,
                        &mut s.adjustments,
                    ),
                    ("sound-battery", Message::SoundBattery, &mut s.battery),
                    (
                        "sound-notifications",
                        Message::SoundNotifications,
                        &mut s.notifications,
                    ),
                    (
                        "sound-screenshots",
                        Message::SoundScreenshots,
                        &mut s.screenshots,
                    ),
                    (
                        "sound-workspaces",
                        Message::SoundWorkspaces,
                        &mut s.workspaces,
                    ),
                ] {
                    g.switch(id, i.text(label), None, flag, s.enabled);
                }
            },
        );
        if self.0 != s {
            self.0 = s;
            out.actions.push(SettingsAction::SetSounds { settings: s });
        }
    }

    fn update_settings(&mut self, snapshot: &SettingsSnapshot) {
        self.0 = snapshot.sounds;
    }
}
