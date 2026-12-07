use optics_ui::Frame;
use tessera_design::icons::Glyph;
use tessera_desktop::settings::{DesktopPreferences, SettingsAction, SettingsSnapshot};
use tessera_i18n::Message;

use crate::module::{
    ApplyPolicy, Kit, ModuleAvailability, ModuleCategory, ModuleEvents, ModuleId, ModuleMetadata,
    PageTint, SettingsModule,
};

pub(crate) const ACCESSIBILITY_MODULE_ID: ModuleId = ModuleId::new("accessibility");

/// Accessibility settings module governing visual, hearing, and typing aids.
pub(crate) struct AccessibilityModule {
    preferences: DesktopPreferences,
}

impl AccessibilityModule {
    pub(crate) fn new() -> Self {
        Self {
            preferences: DesktopPreferences::default(),
        }
    }
}

impl Default for AccessibilityModule {
    fn default() -> Self {
        Self::new()
    }
}

impl SettingsModule for AccessibilityModule {
    fn metadata(&self) -> ModuleMetadata {
        ModuleMetadata {
            id: ACCESSIBILITY_MODULE_ID,
            title: Message::Accessibility,
            summary: Message::AccessibilityDescription,
            icon: Glyph::Eye.id(),
            tint: PageTint::Teal,
            category: ModuleCategory::Personalization,
            keywords: &[
                "accessibility",
                "zoom",
                "magnifier",
                "screen reader",
                "orca",
                "contrast",
                "sticky keys",
                "slow keys",
                "bounce keys",
                "daltonism",
            ],
            apply_policy: ApplyPolicy::Instant,
            availability: ModuleAvailability::Available,
        }
    }

    fn render(&mut self, frame: &mut Frame, kit: &Kit, out: &mut ModuleEvents) {
        let i18n = kit.i18n();
        let mut preferences = self.preferences.clone();
        let mut changed = false;

        kit.group(
            frame,
            "a11y-vision",
            Some(i18n.text(Message::AccessibilityVision)),
            None,
            |group| {
                changed |= group.switch(
                    "a11y-invert-colors",
                    i18n.text(Message::InvertColors),
                    Some(i18n.text(Message::InvertColorsDescription)),
                    &mut preferences.accessibility.visual.invert_colors,
                    true,
                );
                changed |= group.switch(
                    "a11y-high-contrast",
                    i18n.text(Message::IncreaseContrast),
                    Some(i18n.text(Message::IncreaseContrastDescription)),
                    &mut preferences.accessibility.visual.high_contrast,
                    true,
                );
            },
        );

        kit.group(
            frame,
            "a11y-typing",
            Some(i18n.text(Message::AccessibilityTyping)),
            None,
            |group| {
                changed |= group.switch(
                    "a11y-sticky-keys",
                    i18n.text(Message::StickyKeys),
                    Some(i18n.text(Message::StickyKeysDescription)),
                    &mut preferences.accessibility.keyboard.sticky_keys,
                    true,
                );
            },
        );

        kit.group(
            frame,
            "a11y-screen-reader",
            Some(i18n.text(Message::AccessibilityScreenReader)),
            None,
            |group| {
                changed |= group.switch(
                    "a11y-screen-reader",
                    i18n.text(Message::ScreenReaderBus),
                    Some(i18n.text(Message::ScreenReaderBusDescription)),
                    &mut preferences.accessibility.screen_reader.enabled,
                    true,
                );
            },
        );

        if changed {
            self.preferences = preferences.clone();
            out.actions
                .push(SettingsAction::SetDesktopPreferences { preferences });
        }
    }

    fn update_settings(&mut self, snapshot: &SettingsSnapshot) {
        self.preferences = snapshot.preferences.clone();
    }
}
