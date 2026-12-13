//! Headless state machine for Pivot (ADR-0157, ADR-0174).
//!
//! Maintains one result snapshot for geometry, navigation, paint and activation.
use super::rendering::{BROWSE_COLS, BROWSE_ROWS, MAX_VISIBLE_RESULTS};
use crate::component::ChromeEvents;
use crate::widgets::text_field::TextField;
use tessera_desktop::app::Entry;
use tessera_desktop::window::Window;
use tessera_i18n::{Localizer, Message};
use tessera_launch_services::{
    IntentAction, IntentEngine, IntentItem, SystemCmd, search::running_window,
};

/// Standard categories for visual application inventory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppCategory {
    All,
    Development,
    Office,
    Graphics,
    Media,
    Network,
    System,
    Utilities,
}

impl AppCategory {
    pub const ALL: [AppCategory; 8] = [
        AppCategory::All,
        AppCategory::Development,
        AppCategory::Office,
        AppCategory::Graphics,
        AppCategory::Media,
        AppCategory::Network,
        AppCategory::System,
        AppCategory::Utilities,
    ];

    #[must_use]
    pub const fn message(self) -> Message {
        match self {
            Self::All => Message::CategoryAll,
            Self::Development => Message::CategoryDevelopment,
            Self::Office => Message::CategoryOffice,
            Self::Graphics => Message::CategoryGraphics,
            Self::Media => Message::CategoryMedia,
            Self::Network => Message::CategoryNetwork,
            Self::System => Message::CategorySystem,
            Self::Utilities => Message::CategoryUtilities,
        }
    }

    #[must_use]
    pub fn matches(self, entry: &Entry) -> bool {
        if self == Self::All {
            return true;
        }
        let categories = &entry.categories;
        match self {
            Self::Development => categories.iter().any(|c| {
                let s = c.as_str();
                s.eq_ignore_ascii_case("development") || s.eq_ignore_ascii_case("ide")
            }),
            Self::Office => categories.iter().any(|c| {
                let s = c.as_str();
                s.eq_ignore_ascii_case("office") || s.eq_ignore_ascii_case("texteditor")
            }),
            Self::Graphics => categories.iter().any(|c| {
                let s = c.as_str();
                s.eq_ignore_ascii_case("graphics")
                    || s.eq_ignore_ascii_case("photography")
                    || s.eq_ignore_ascii_case("2dgraphics")
            }),
            Self::Media => categories.iter().any(|c| {
                let s = c.as_str();
                s.eq_ignore_ascii_case("audiovideo")
                    || s.eq_ignore_ascii_case("audio")
                    || s.eq_ignore_ascii_case("video")
                    || s.eq_ignore_ascii_case("player")
            }),
            Self::Network => categories.iter().any(|c| {
                let s = c.as_str();
                s.eq_ignore_ascii_case("network")
                    || s.eq_ignore_ascii_case("webbrowser")
                    || s.eq_ignore_ascii_case("email")
            }),
            Self::System => categories.iter().any(|c| {
                let s = c.as_str();
                s.eq_ignore_ascii_case("system")
                    || s.eq_ignore_ascii_case("settings")
                    || s.eq_ignore_ascii_case("filemanager")
            }),
            Self::Utilities => categories.iter().any(|c| {
                let s = c.as_str();
                s.eq_ignore_ascii_case("utility") || s.eq_ignore_ascii_case("accessories")
            }),
            Self::All => true,
        }
    }
}

/// Action to execute when a search item is activated.
pub type PivotAction = IntentAction;

/// Headless state for Pivot search, catalog, and action routing.
pub struct PivotState {
    open: bool,
    pub(super) field: TextField,
    pub(super) apps: Vec<Entry>,
    windows: Vec<Window>,
    i18n: Localizer,
    pub(super) items: Vec<IntentItem>,
    stale: bool,
    pub active_category: AppCategory,
    pub browse_selection: usize,
    pub browse_scroll_row: usize,
    pub search_selection: usize,
    pub search_scroll: usize,
}

impl Default for PivotState {
    fn default() -> Self {
        Self::new()
    }
}

impl PivotState {
    /// Construct a new empty Pivot state.
    #[must_use]
    pub fn new() -> Self {
        Self {
            open: false,
            field: TextField::default(),
            apps: Vec::new(),
            windows: Vec::new(),
            i18n: Localizer::default(),
            items: Vec::new(),
            stale: false,
            active_category: AppCategory::All,
            browse_selection: 0,
            browse_scroll_row: 0,
            search_selection: 0,
            search_scroll: 0,
        }
    }

    /// Toggle Pivot open or closed.
    pub fn toggle(&mut self) {
        if self.open {
            self.close();
        } else {
            self.open();
        }
    }

    /// Open Pivot and reset selection indices.
    pub fn open(&mut self) {
        self.open = true;
        self.clear();
        self.browse_selection = 0;
        self.browse_scroll_row = 0;
    }

    /// Close Pivot and reset selection indices.
    pub fn close(&mut self) {
        self.open = false;
        self.clear();
        self.browse_selection = 0;
        self.browse_scroll_row = 0;
    }

    /// Whether Pivot is currently logically open.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The current search query string.
    #[must_use]
    pub fn query(&self) -> &str {
        self.field.text()
    }

    /// Filtered indices for an application category.
    #[must_use]
    pub fn category_indices(&self, category: AppCategory) -> Vec<usize> {
        self.apps
            .iter()
            .enumerate()
            .filter(|(_, entry)| category.matches(entry))
            .map(|(idx, _)| idx)
            .collect()
    }

    pub(super) fn clear(&mut self) {
        self.field = TextField::default();
        self.query_changed();
    }

    pub(super) fn query_changed(&mut self) {
        self.search_selection = 0;
        self.search_scroll = 0;
        self.items.clear();
        self.stale = true;
    }

    pub fn update_apps(&mut self, apps: Vec<Entry>) {
        let selected = self
            .category_indices(self.active_category)
            .get(self.browse_selection)
            .map(|&index| self.apps[index].id.clone());
        self.apps = apps;
        self.browse_selection = selected
            .and_then(|id| {
                self.apps
                    .iter()
                    .filter(|app| self.active_category.matches(app))
                    .position(|app| app.id == id)
            })
            .unwrap_or(0);
        self.clamp_browse();
        self.stale = true;
    }

    pub(super) fn update_windows(&mut self, windows: &[Window]) {
        windows.clone_into(&mut self.windows);
        self.stale = true;
    }

    pub(super) fn set_locale(&mut self, i18n: Localizer) {
        self.stale |= self.i18n != i18n;
        self.i18n = i18n;
    }

    /// Coalesce edits until a consumer actually needs results. A changed
    /// catalog may reorder results, so preserve a selection by identity.
    pub(super) fn refresh(&mut self) {
        if !std::mem::take(&mut self.stale) {
            return;
        }
        let engine = IntentEngine {
            apps: &self.apps,
            windows: &self.windows,
            i18n: &self.i18n,
            // The panel has no agent submission contract.
            agent_available: false,
        };
        let items = engine.query(self.query());
        self.search_selection = self
            .items
            .get(self.search_selection)
            .and_then(|old| items.iter().position(|item| item.action == old.action))
            .unwrap_or(0);
        self.items = items;
        self.clamp_search();
    }

    fn clamp_search(&mut self) {
        self.search_selection = self
            .search_selection
            .min(self.items.len().saturating_sub(1));
        self.search_scroll = visible_start(
            self.search_scroll,
            self.search_selection,
            self.items.len(),
            MAX_VISIBLE_RESULTS,
        );
    }

    fn clamp_browse(&mut self) {
        let len = self
            .apps
            .iter()
            .filter(|app| self.active_category.matches(app))
            .count();
        self.browse_selection = self.browse_selection.min(len.saturating_sub(1));
        self.browse_scroll_row = visible_start(
            self.browse_scroll_row,
            self.browse_selection / BROWSE_COLS,
            len.div_ceil(BROWSE_COLS),
            BROWSE_ROWS,
        );
    }

    pub(super) fn choose_category(&mut self, category: AppCategory) {
        self.active_category = category;
        self.browse_selection = 0;
        self.browse_scroll_row = 0;
    }

    pub(super) fn cycle(&mut self, forward: bool) {
        let advance = |pos: usize, len: usize| {
            if forward {
                (pos + 1) % len
            } else {
                (pos + len - 1) % len
            }
        };
        if self.query().is_empty() {
            let cats = AppCategory::ALL;
            let pos = cats
                .iter()
                .position(|&cat| cat == self.active_category)
                .unwrap_or(0);
            self.choose_category(cats[advance(pos, cats.len())]);
        } else {
            self.refresh();
            if !self.items.is_empty() {
                self.search_selection = advance(self.search_selection, self.items.len());
                self.clamp_search();
            }
        }
    }

    pub(super) fn step_horizontal(&mut self, right: bool) {
        self.browse_selection =
            self.browse_selection
                .saturating_add_signed(if right { 1 } else { -1 });
        self.clamp_browse();
    }

    pub(super) fn step_vertical(&mut self, down: bool) {
        if self.query().is_empty() {
            let len = self.category_indices(self.active_category).len();
            if down && self.browse_selection / BROWSE_COLS + 1 < len.div_ceil(BROWSE_COLS) {
                self.browse_selection += BROWSE_COLS;
            } else if !down && self.browse_selection >= BROWSE_COLS {
                self.browse_selection -= BROWSE_COLS;
            }
            self.clamp_browse();
        } else {
            self.refresh();
            self.search_selection =
                self.search_selection
                    .saturating_add_signed(if down { 1 } else { -1 });
            self.clamp_search();
        }
    }

    pub(super) fn selected_action(&mut self) -> Option<PivotAction> {
        if self.query().is_empty() {
            let index = *self
                .category_indices(self.active_category)
                .get(self.browse_selection)?;
            return Some(PivotAction::LaunchApp(self.apps[index].id.clone()));
        }
        // Between a rescan and repaint, Enter still refers to the displayed
        // row. Resolve that identity against the new snapshot at dispatch.
        if self.items.is_empty() {
            self.refresh();
        }
        self.items
            .get(self.search_selection)
            .map(|item| item.action.clone())
    }

    /// Resolve the action against the current snapshot. A catalog index is
    /// meaningful only inside the frame that produced it.
    pub fn execute_action(&mut self, action: PivotAction, out: &mut ChromeEvents) {
        match action {
            PivotAction::LaunchApp(id) => {
                let Some(app) = self.apps.iter().find(|app| app.id == id) else {
                    return;
                };
                if let Some(window) = running_window(app, &self.windows) {
                    out.clicked = Some(window);
                } else {
                    out.activate_entry(app.clone());
                }
            }
            PivotAction::FocusWindow(window_id) => {
                if !self.windows.iter().any(|w| w.id == window_id) {
                    return;
                }
                out.clicked = Some(window_id);
            }
            PivotAction::SystemCommand(SystemCmd::Lock) => out.lock = true,
            PivotAction::SystemCommand(cmd) => {
                if let Some(action) = cmd.to_system_action() {
                    out.system_actions.push(action);
                } else {
                    out.open_builtin = cmd.to_builtin_app();
                }
            }
            PivotAction::CopyCalculation(res) => {
                out.clipboard_copy = Some(res);
            }
            PivotAction::AskAgent(_) => return,
        }
        self.close();
    }
}

fn visible_start(previous: usize, selected: usize, count: usize, capacity: usize) -> usize {
    previous
        .min(count.saturating_sub(capacity))
        .min(selected)
        .max((selected + 1).saturating_sub(capacity))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_app(id: &str, name: &str, cat: &[&str]) -> Entry {
        Entry {
            id: id.to_string(),
            name: name.to_string(),
            categories: cat.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn headless_state_lifecycle_and_category_filtering() {
        let mut state = PivotState::new();
        assert!(!state.is_open());

        state.toggle();
        assert!(state.is_open());

        state.update_apps(vec![
            make_app("editor.desktop", "Code Editor", &["Development"]),
            make_app("player.desktop", "Media Player", &["AudioVideo"]),
        ]);

        assert_eq!(state.category_indices(AppCategory::All).len(), 2);
        assert_eq!(state.category_indices(AppCategory::Development).len(), 1);
        assert_eq!(state.category_indices(AppCategory::Media).len(), 1);
        assert_eq!(state.category_indices(AppCategory::Network).len(), 0);

        state.close();
        assert!(!state.is_open());
    }

    #[test]
    fn headless_state_action_dispatch() {
        let mut state = PivotState::new();
        state.open();

        let mut events = ChromeEvents::default();
        state.execute_action(PivotAction::SystemCommand(SystemCmd::Lock), &mut events);
        assert!(events.lock);
        assert!(!state.is_open());

        state.open();
        state.execute_action(PivotAction::CopyCalculation("42".into()), &mut events);
        assert_eq!(events.clipboard_copy.as_deref(), Some("42"));
        assert!(!state.is_open());
    }
}
