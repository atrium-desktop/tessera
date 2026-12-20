//! The settings-module contract and its registry.
//!
//! A module owns one settings domain: its page, its local draft state, and the
//! typed intents it emits. The host — the Settings application — owns
//! discovery, navigation, search, and the transport that carries intents to the
//! compositor. Modules never read configuration, probe hardware, call system
//! services, or pick a transport.
//!
//! Modules are linked statically. Rust has no stable dynamic-library ABI, so a
//! future third-party module boundary is a versioned process protocol, never an
//! in-process `.so`; the metadata and state model here are what such a
//! protocol would carry.

use optics_ui::{Frame, IconId};
use tessera_desktop::settings::{SettingsAction, SettingsSnapshot};
use tessera_i18n::{Localizer, Message};

pub use crate::kit::{Kit, PageTint};

/// Stable identifier for a settings module; also the deep-link segment
/// (`tessera-settings display`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ModuleId(&'static str);

impl ModuleId {
    pub const fn new(id: &'static str) -> Self {
        Self(id)
    }

    pub const fn as_str(self) -> &'static str {
        self.0
    }
}

/// Sidebar group. Categories are presentation metadata, never owners of
/// settings or persistence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModuleCategory {
    Hardware,
    Personalization,
    System,
}

impl ModuleCategory {
    /// Sidebar order.
    pub const ALL: [ModuleCategory; 3] = [
        ModuleCategory::Hardware,
        ModuleCategory::Personalization,
        ModuleCategory::System,
    ];

    pub fn title(self) -> Message {
        match self {
            ModuleCategory::Hardware => Message::SettingsCategoryHardware,
            ModuleCategory::Personalization => Message::SettingsCategoryPersonalization,
            ModuleCategory::System => Message::SettingsCategorySystem,
        }
    }
}

/// Whether edits take effect as the user changes a control or only after an
/// explicit apply inside the module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplyPolicy {
    Instant,
    Explicit,
    /// Local data and actions independent of compositor IPC.
    Local,
}

/// The state of an explicit-apply module's local draft, which drives the
/// window's apply bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftState {
    /// Nothing to apply.
    Clean,
    /// Edited and ready to apply.
    Dirty,
    /// Edited, but the draft cannot be applied as it stands; the message
    /// says what to fix.
    Invalid(Message),
}

/// Immutable discovery metadata owned by one module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModuleMetadata {
    pub id: ModuleId,
    pub title: Message,
    /// One sentence under the page title saying what the page governs.
    pub summary: Message,
    pub icon: IconId,
    /// Identity hue of the page's icon tile.
    pub tint: PageTint,
    pub category: ModuleCategory,
    /// Lower-case search terms beyond the localized title.
    pub keywords: &'static [&'static str],
    pub apply_policy: ApplyPolicy,
}

impl ModuleMetadata {
    /// Whether this module answers a search query. Matching is a
    /// case-insensitive substring test over the localized title, the stable
    /// id, and the keywords; an empty query matches everything.
    pub fn matches(&self, query: &str, i18n: &Localizer) -> bool {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return true;
        }
        i18n.text(self.title).to_lowercase().contains(&query)
            || self.id.as_str().contains(&query)
            || self.keywords.iter().any(|keyword| keyword.contains(&query))
    }
}

/// Typed intents emitted by a settings page during one frame. The host
/// decides how they travel; modules never touch a transport.
#[derive(Debug, Default)]
pub struct ModuleEvents {
    pub actions: Vec<SettingsAction>,
}

/// One independently stateful settings page.
pub trait SettingsModule {
    fn metadata(&self) -> ModuleMetadata;

    /// Build the page body. The host has already drawn the page header from
    /// [`ModuleMetadata`]; the module adds its groups through `kit`.
    fn render(&mut self, frame: &mut Frame, kit: &Kit, out: &mut ModuleEvents);

    /// Replace the module's authoritative snapshot. Modules keep local editor
    /// state only while it is dirty; each decides how a newer snapshot
    /// reconciles with its draft.
    fn update_settings(&mut self, snapshot: &SettingsSnapshot);

    /// Optional local appearance preview, scoped to the visible page.
    fn preview_design(&self) -> Option<&tessera_design::Design> {
        None
    }

    /// The draft behind the apply bar. Only [`ApplyPolicy::Explicit`]
    /// modules hold drafts; instant modules keep the default.
    fn draft_state(&self) -> DraftState {
        DraftState::Clean
    }

    /// Emit the draft as intents. Called by the host's apply bar only while
    /// [`Self::draft_state`] is [`DraftState::Dirty`].
    fn apply(&mut self, _out: &mut ModuleEvents) {}

    /// Discard the draft and return to the authoritative settings.
    fn revert(&mut self) {}
}

/// Ordered module registry used for navigation, search, and deep links.
#[derive(Default)]
pub struct ModuleRegistry {
    modules: Vec<Box<dyn SettingsModule>>,
}

impl ModuleRegistry {
    /// Register a module. A second module claiming an id that is already
    /// registered is refused (and logged) rather than shadowing the first:
    /// deep links and navigation must resolve to exactly one page.
    pub fn register(&mut self, module: impl SettingsModule + 'static) -> bool {
        let id = module.metadata().id;
        if self.contains(id) {
            log::error!("settings: duplicate module id {:?} refused", id.as_str());
            return false;
        }
        self.modules.push(Box::new(module));
        true
    }

    pub fn len(&self) -> usize {
        self.modules.len()
    }

    pub fn is_empty(&self) -> bool {
        self.modules.is_empty()
    }

    pub fn metadata(&self) -> impl Iterator<Item = ModuleMetadata> + '_ {
        self.modules.iter().map(|module| module.metadata())
    }

    pub fn get(&self, id: ModuleId) -> Option<ModuleMetadata> {
        self.metadata().find(|module| module.id == id)
    }

    pub fn contains(&self, id: ModuleId) -> bool {
        self.get(id).is_some()
    }

    /// Resolve a deep-link segment, case-insensitively.
    pub fn resolve(&self, id: &str) -> Option<ModuleId> {
        let id = id.trim();
        self.metadata()
            .find(|module| module.id.as_str().eq_ignore_ascii_case(id))
            .map(|module| module.id)
    }

    /// The module registered under `id`.
    pub fn module_mut(&mut self, id: ModuleId) -> Option<&mut (dyn SettingsModule + 'static)> {
        self.modules
            .iter_mut()
            .find(|module| module.metadata().id == id)
            .map(|module| &mut **module)
    }

    pub(crate) fn preview_design(&self, id: ModuleId) -> Option<&tessera_design::Design> {
        self.modules
            .iter()
            .find(|module| module.metadata().id == id)?
            .preview_design()
    }

    /// The draft state of the module registered under `id`.
    pub fn draft_state(&self, id: ModuleId) -> DraftState {
        self.modules
            .iter()
            .find(|module| module.metadata().id == id)
            .map_or(DraftState::Clean, |module| module.draft_state())
    }

    pub fn update_settings(&mut self, snapshot: &SettingsSnapshot) {
        for module in &mut self.modules {
            module.update_settings(snapshot);
        }
    }
}
