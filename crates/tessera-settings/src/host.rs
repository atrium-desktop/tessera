//! The Settings window's model and layout, independent of Wayland, the GPU,
//! and the IPC transport.
//!
//! [`SettingsHost`] owns the module registry, the authoritative snapshot, the
//! navigation and search state, and the outbox of intents waiting to be sent.
//! The binary feeds it snapshots and transport outcomes and drains its outbox;
//! everything here is plain state, so it is exercised by unit tests without a
//! compositor.

mod layout;
mod navigation;
#[cfg(test)]
mod tests;

use optics_ui::{Align, Color, CornerRadii, Frame, Insets, LayoutOpts, Style, TextBuf};
use tessera_design::Design;
use tessera_design::icons::Glyph;
use tessera_desktop::settings::{Contrast, SettingsAction, SettingsSnapshot};
use tessera_i18n::{Localizer, Message};

use crate::catalog::builtin_modules;
use crate::kit::{self, Callout, Kit, Palette, Tone, metrics, weight};
use crate::module::{
    ApplyPolicy, DraftState, ModuleCategory, ModuleEvents, ModuleId, ModuleMetadata, ModuleRegistry,
};

/// Below this window width the sidebar becomes a top bar with a page menu.
pub const COMPACT_BREAKPOINT: f32 = metrics().compact_breakpoint;
/// Explicit widget id of the search field, also used by the host to focus it (Ctrl+F).
pub const SEARCH_FIELD_LABEL: &str = "settings-search";

/// Whether the compositor link is usable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Connection {
    /// The first snapshot has not arrived yet.
    Connecting,
    /// Snapshots arrive and intents are accepted.
    Connected,
    /// The link dropped; the worker is retrying. Edits are held, not lost.
    Lost { reason: String },
    /// Settings are readable but this executable may not change them (the
    /// compositor refused it the Settings scope).
    ReadOnly { reason: String },
}

/// A transient message above the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub detail: String,
}

/// One queued intent with the snapshot revision it was drafted against.
pub type Outgoing = (Option<u64>, SettingsAction);

pub struct SettingsHost {
    modules: ModuleRegistry,
    navigation: navigation::Navigation,
    snapshot: Option<SettingsSnapshot>,
    design: Design,
    selected: ModuleId,
    search: TextBuf,
    /// A Ctrl+F request waiting for the next sidebar build, where the search
    /// field's scoped optics-ui id is known.
    focus_search: bool,
    /// A menu or popover was open when the last frame finished building.
    pub(crate) overlay_open: bool,
    pub(crate) illustration: Option<kit::Illustration>,
    pub(crate) page_top: f32,
    pub(crate) panel: Option<(u64, kit::Panel)>,
    pub(crate) zone_event: Option<kit::ZoneEvent>,
    pub(crate) portrait_status: Option<Message>,
    pub(crate) editor: Option<std::cell::RefCell<crate::editor::Editor>>,
    pub(crate) preview_only: bool,
    connection: Connection,
    notice: Option<Notice>,
    outbox: Vec<Outgoing>,
}

impl SettingsHost {
    /// A host showing `initial` when it names a module, otherwise the first
    /// available one.
    pub fn new(initial: Option<&str>) -> Self {
        Self::with_modules(builtin_modules(), initial)
    }

    pub fn with_modules(modules: ModuleRegistry, initial: Option<&str>) -> Self {
        let fallback = modules
            .metadata()
            .next()
            .map_or(ModuleId::new(""), |module| module.id);
        let selected = initial
            .and_then(|id| modules.resolve(id))
            .unwrap_or(fallback);
        Self {
            modules,
            navigation: navigation::Navigation::default(),
            snapshot: None,
            design: Design::dark(),
            selected,
            search: TextBuf::new(128, ""),
            focus_search: false,
            overlay_open: false,
            illustration: None,
            page_top: 0.0,
            panel: None,
            zone_event: None,
            portrait_status: None,
            editor: None,
            preview_only: true,
            connection: Connection::Connecting,
            notice: None,
            outbox: Vec::new(),
        }
    }

    pub fn selected(&self) -> ModuleId {
        self.selected
    }

    /// Publish the page identity to every desktop window picker.
    pub fn window_title(&self, i18n: &Localizer) -> String {
        let app = i18n.text(Message::Settings);
        self.modules.get(self.selected).map_or_else(
            || app.to_owned(),
            |page| format!("{app} · {}", i18n.text(page.title)),
        )
    }

    pub fn design(&self) -> &Design {
        &self.design
    }

    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    pub fn notice(&self) -> Option<&Notice> {
        self.notice.as_ref()
    }

    pub fn snapshot(&self) -> Option<&SettingsSnapshot> {
        self.snapshot.as_ref()
    }

    /// Accessibility text scale from the authoritative preferences.
    pub fn text_scale(&self) -> f32 {
        self.snapshot
            .as_ref()
            .map_or(1.0, |snapshot| snapshot.preferences.text_scale as f32)
    }

    pub fn reduced_motion(&self) -> bool {
        self.snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.preferences.reduced_motion)
    }

    /// Navigate to a deep-link target. Returns whether it resolved.
    pub fn navigate(&mut self, id: &str) -> bool {
        match self.modules.resolve(id) {
            Some(id) => {
                self.select(id);
                true
            }
            None => false,
        }
    }

    fn select(&mut self, id: ModuleId) {
        if self.selected != id {
            self.selected = id;
            self.notice = None;
        }
    }

    /// Fold in a newer authoritative snapshot. Older or equal revisions are
    /// ignored so a late reply cannot roll the page back.
    pub fn apply_snapshot(&mut self, snapshot: SettingsSnapshot) {
        if self
            .snapshot
            .as_ref()
            .is_some_and(|current| current.revision > snapshot.revision)
        {
            return;
        }
        self.design = Design::for_scheme(snapshot.preferences.color_scheme);
        self.modules.update_settings(&snapshot);
        self.snapshot = Some(snapshot);
        if !matches!(self.connection, Connection::ReadOnly { .. }) {
            self.connection = Connection::Connected;
        }
    }

    /// A connection was (re-)established, writable or read-only.
    pub fn linked(&mut self, read_only: Option<String>) {
        self.connection = match read_only {
            Some(reason) => Connection::ReadOnly { reason },
            None => Connection::Connected,
        };
    }

    pub fn connection_lost(&mut self, reason: String) {
        self.connection = Connection::Lost { reason };
    }

    /// A sent intent was refused by the compositor. The worker follows up with
    /// a fresh snapshot, which resets the module's draft.
    pub fn rejected(&mut self, detail: String) {
        self.notice = Some(Notice { detail });
    }

    /// Queue an intent, keeping only the newest draft of each kind: instant
    /// controls emit one intent per change while a slider drags, and only the
    /// final value needs to travel.
    ///
    /// When a single UI commit emits multiple distinct actions (for example
    /// `SetDesktopPreferences` followed by `SetWallpaper`), each succeeding
    /// action expects the revision produced by the previous one so the batch
    /// applies cleanly instead of colliding on a stale revision.
    pub fn queue(&mut self, action: SettingsAction) {
        let base_revision = self.snapshot.as_ref().map(|snapshot| snapshot.revision);
        // Returning a pending gain drag to the original snapshot cancels
        // that draft. A previously sent write may still be in flight, so
        // never suppress a fresh standalone action on snapshot equality.
        let undo_drag = self.pending_sound_drag()
            && matches!(&action, SettingsAction::SetSounds { settings }
                if self.snapshot.as_ref().is_some_and(|s| s.sounds == *settings));
        if undo_drag {
            self.outbox.clear();
            return;
        }
        self.outbox.retain(|(_, queued)| {
            std::mem::discriminant(queued) != std::mem::discriminant(&action)
        });
        self.outbox.push((base_revision, action));
        if let Some(base) = base_revision {
            for (index, (expected, _)) in self.outbox.iter_mut().enumerate() {
                *expected = Some(base.saturating_add(index as u64));
            }
        }
    }

    /// Drain the intents to send. Nothing leaves while the link is down; the
    /// coalesced drafts wait for the reconnect. A read-only link still
    /// receives them, so each is refused visibly and its draft reset.
    pub fn take_outbox(&mut self) -> Vec<Outgoing> {
        match self.connection {
            Connection::Connected | Connection::ReadOnly { .. } => std::mem::take(&mut self.outbox),
            Connection::Connecting | Connection::Lost { .. } => Vec::new(),
        }
    }

    /// Keep updating the local slider during a drag. Commit one revision on
    /// release to avoid racing the next value against a pending disk write.
    pub(crate) fn pending_sound_drag(&self) -> bool {
        let [(Some(revision), SettingsAction::SetSounds { settings })] = self.outbox.as_slice()
        else {
            return false;
        };
        self.snapshot.as_ref().is_some_and(|snapshot| {
            snapshot.revision == *revision && snapshot.sounds.volume != settings.volume
        })
    }

    pub fn has_outbox(&self) -> bool {
        !self.outbox.is_empty()
    }

    /// Modules the sidebar lists for the current query, in registry order.
    pub fn visible_modules(&self, i18n: &Localizer) -> Vec<ModuleMetadata> {
        let query = self.search.as_str();
        self.modules
            .metadata()
            .filter(|module| module.matches(&query, i18n))
            .collect()
    }

    /// Select the first search result (Enter in the search field).
    pub fn activate_first_result(&mut self, i18n: &Localizer) -> bool {
        match self.visible_modules(i18n).first() {
            Some(module) => {
                self.select(module.id);
                true
            }
            None => false,
        }
    }

    /// Focus the search field on the next frame. The request is applied while
    /// the sidebar builds, because optics-ui widget ids are scoped to their
    /// container and cannot be resolved from outside the frame.
    pub fn focus_search(&mut self) {
        self.focus_search = true;
    }

    /// Escape, before the frame sees it. An open menu is the innermost
    /// transient and is dismissed first (by optics-ui, so the key passes
    /// through); otherwise Escape clears the search query. Returns whether
    /// the host consumed the key.
    pub fn escape(&mut self) -> bool {
        !self.overlay_open && (self.editor.take().is_some() || self.clear_search())
    }

    /// Clear the search query. Returns whether there was one.
    pub fn clear_search(&mut self) -> bool {
        if self.search.as_str().is_empty() {
            return false;
        }
        self.search.set("");
        true
    }

    #[cfg(test)]
    fn set_search(&mut self, query: &str) {
        self.search.set(query);
    }

    #[cfg(test)]
    fn search_query(&self) -> String {
        self.search.as_str().into_owned()
    }

    /// Whether the desktop asks for high contrast. The compositor honors
    /// either preference, so the Settings window does too.
    pub fn high_contrast(&self) -> bool {
        self.snapshot.as_ref().is_some_and(|snapshot| {
            snapshot.preferences.contrast == Contrast::High
                || snapshot.preferences.accessibility.visual.high_contrast
        })
    }

    fn palette(&self) -> Palette {
        let contrast = if self.high_contrast() {
            Contrast::High
        } else {
            Contrast::Normal
        };
        Palette::for_design(&self.design, contrast)
    }

    /// The window's canvas color, for the swapchain clear.
    pub fn background(&self) -> Color {
        self.palette().canvas
    }

    /// Apply the selected explicit page's draft (the apply bar's Apply).
    fn apply_selected(&mut self) {
        let mut events = ModuleEvents::default();
        if let Some(module) = self.modules.module_mut(self.selected) {
            module.apply(&mut events);
        }
        for action in events.actions {
            self.queue(action);
        }
    }

    /// Discard the selected explicit page's draft (the apply bar's Revert).
    fn revert_selected(&mut self) {
        if let Some(module) = self.modules.module_mut(self.selected) {
            module.revert();
        }
    }
}
