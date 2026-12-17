use optics_ui::Frame;
use tessera_design::icons::Glyph;
use tessera_desktop::dock::MinimizeAnimationStyle;
use tessera_desktop::settings::DockSettings;
use tessera_desktop::settings::SettingsAction;
use tessera_desktop::settings::SettingsSnapshot;
use tessera_i18n::Message;

use crate::module::{
    ApplyPolicy, Kit, ModuleCategory, ModuleEvents, ModuleId, ModuleMetadata, PageTint,
    SettingsModule,
};

pub(crate) const DOCK_MODULE_ID: ModuleId = ModuleId::new("dock");

/// Minimize animations, in the order the control lists them.
const ANIMATIONS: [MinimizeAnimationStyle; 3] = [
    MinimizeAnimationStyle::Genie,
    MinimizeAnimationStyle::Scale,
    MinimizeAnimationStyle::Suck,
];

/// Dock presentation settings. Every control applies instantly, so the
/// module keeps no draft: it renders from the authoritative snapshot and
/// emits the full replacement on change.
pub(crate) struct DockModule {
    settings: DockSettings,
}

impl DockModule {
    pub(crate) fn new() -> Self {
        Self {
            settings: DockSettings::default(),
        }
    }
}

impl Default for DockModule {
    fn default() -> Self {
        Self::new()
    }
}

impl SettingsModule for DockModule {
    fn metadata(&self) -> ModuleMetadata {
        ModuleMetadata {
            id: DOCK_MODULE_ID,
            title: Message::Dock,
            summary: Message::DockDescription,
            icon: Glyph::Layout.id(),
            tint: PageTint::Purple,
            category: ModuleCategory::Personalization,
            keywords: &["dock", "minimize", "animation", "genie", "scale", "suck"],
            apply_policy: ApplyPolicy::Instant,
        }
    }

    fn render(&mut self, frame: &mut Frame, kit: &Kit, out: &mut ModuleEvents) {
        let i18n = kit.i18n();
        let mut selected = ANIMATIONS
            .iter()
            .position(|style| *style == self.settings.minimize_animation)
            .unwrap_or(0);
        let (node, replay, changed) = kit.group(frame, "dock-minimize", None, None, |group| {
            let (node, replay) = group.canvas(
                Message::DockReplay,
                (group.inner_width() * 0.52).clamp(160., 260.),
            );
            let changed = group.segmented(
                "dock-minimize-animation",
                i18n.text(Message::MinimizeAnimation),
                None,
                &mut selected,
                &[
                    i18n.text(Message::MinimizeAnimationGenie),
                    i18n.text(Message::MinimizeAnimationScale),
                    i18n.text(Message::MinimizeAnimationSuck),
                ],
            );
            group.note(None, i18n.text(Message::DockHint));
            (node, replay, changed)
        });
        if changed {
            self.settings.minimize_animation = ANIMATIONS[selected.min(ANIMATIONS.len() - 1)];
            out.actions.push(SettingsAction::SetDock {
                settings: self.settings,
            });
        }
        kit.panel.set(Some((
            node,
            crate::kit::Panel::Dock {
                style: self.settings.minimize_animation,
                replay: replay || changed,
            },
        )));
    }

    fn update_settings(&mut self, snapshot: &SettingsSnapshot) {
        self.settings = snapshot.dock;
    }
}
