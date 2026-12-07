use optics_ui::Frame;
use tessera_design::icons::Glyph;
use tessera_desktop::settings::SettingsSnapshot;
use tessera_i18n::Message;

use crate::module::{Kit, ModuleEvents, ModuleMetadata, SettingsModule};

/// A discoverable module whose ownership boundary is settled while its
/// authoritative backend is still absent. Keeping these pages honest makes
/// routes and navigation stable without presenting controls that cannot be
/// persisted or applied.
pub(crate) struct UnavailableModule {
    metadata: ModuleMetadata,
}

impl UnavailableModule {
    pub(crate) const fn new(metadata: ModuleMetadata) -> Self {
        Self { metadata }
    }
}

impl SettingsModule for UnavailableModule {
    fn metadata(&self) -> ModuleMetadata {
        self.metadata
    }

    fn render(&mut self, frame: &mut Frame, kit: &Kit, _out: &mut ModuleEvents) {
        let i18n = kit.i18n();
        kit.empty_state(
            frame,
            Glyph::Shield.id(),
            i18n.text(Message::SettingsBackendUnavailable),
            i18n.text(Message::SettingsBackendUnavailableDescription),
        );
    }

    fn update_settings(&mut self, _snapshot: &SettingsSnapshot) {}
}
