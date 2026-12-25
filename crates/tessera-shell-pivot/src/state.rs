//! Headless state machine for Pivot (ADR-0157, ADR-0174).
//!
//! Maintains one unified result snapshot for geometry, navigation, smooth
//! pixel scrolling, paint, and activation across zero-query browsing and search.

use super::rendering::{MAX_VISIBLE_RESULTS, ROW_HEIGHT, list_layout, list_viewport_height};
use tessera_desktop::app::Entry;
use tessera_desktop::window::Window;
use tessera_i18n::{Localizer, Message};
use tessera_launch_services::{
    DesktopEntrySpec, IntentAction, IntentEngine, IntentItem, IntentKind, QueryMode, SystemCmd,
    search::running_window,
};
use tessera_shell::component::ChromeEvents;
use tessera_shell::widgets::text_field::TextField;

/// Action to execute when a search item is activated.
pub type PivotAction = IntentAction;

/// Multiplier applied to Wayland pixel scroll deltas so a single libinput
/// wheel notch (~15 logical px) advances smoothly by roughly one row.
const WHEEL_PIXEL_GAIN: f32 = 2.4;
/// Rows scrolled per discrete wheel detent when `input.scroll()` is used.
const WHEEL_DETENT_ROWS: f32 = 2.2;

/// Headless state for Pivot search, catalog, and action routing.
pub struct PivotState {
    open: bool,
    pub(super) field: TextField,
    pub(super) apps: Vec<Entry>,
    windows: Vec<Window>,
    entries: Vec<DesktopEntrySpec>,
    i18n: Localizer,
    pub(super) items: Vec<IntentItem>,
    stale: bool,
    pub search_selection: usize,
    pub(super) scroll_target: f32,
    viewport_height_cap: Option<f32>,
    entry_invocations: Vec<(String, String)>,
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
            entries: Vec::new(),
            i18n: Localizer::default(),
            items: Vec::new(),
            stale: true,
            search_selection: 0,
            scroll_target: 0.0,
            viewport_height_cap: None,
            entry_invocations: Vec::new(),
        }
    }

    /// Drain Unified Desktop Entry invocations emitted by Pivot (ADR-0340).
    pub fn take_entry_invocations(&mut self) -> Vec<(String, String)> {
        std::mem::take(&mut self.entry_invocations)
    }

    /// Toggle Pivot open or closed.
    pub fn toggle(&mut self) {
        if self.open {
            self.close();
        } else {
            self.open();
        }
    }

    /// Open Pivot with a clean query and reset selection.
    pub fn open(&mut self) {
        self.open = true;
        self.clear();
    }

    /// Close Pivot while preserving the last rendered snapshot during the
    /// closing fade-out; the next [`Self::open`] resets the query and list.
    pub fn close(&mut self) {
        self.open = false;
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

    /// Active lexical prefix mode for the current query.
    #[must_use]
    pub(super) fn query_mode(&self) -> QueryMode {
        QueryMode::parse_prefix(self.query()).0
    }

    pub(super) fn clear(&mut self) {
        self.field = TextField::default();
        self.query_changed();
    }

    pub(super) fn query_changed(&mut self) {
        self.search_selection = 0;
        self.scroll_target = 0.0;
        self.items.clear();
        self.stale = true;
    }

    pub fn update_apps(&mut self, apps: Vec<Entry>) {
        self.apps = apps;
        self.stale = true;
    }

    pub(super) fn update_windows(&mut self, windows: &[Window]) {
        windows.clone_into(&mut self.windows);
        self.stale = true;
    }

    pub(super) fn set_desktop_entries(&mut self, entries: &[DesktopEntrySpec]) {
        if self.entries.as_slice() != entries {
            self.entries = entries.to_vec();
            self.stale = true;
        }
    }

    pub(super) fn set_locale(&mut self, i18n: Localizer) {
        self.stale |= self.i18n != i18n;
        self.i18n = i18n;
    }

    /// Coalesce edits until a consumer actually needs results. A changed
    /// catalog may reorder results, so preserve a selection by identity.
    pub(super) fn refresh(&mut self) {
        if !self.open || !std::mem::take(&mut self.stale) {
            return;
        }
        let items = if self.query().trim().is_empty() {
            self.zero_query_items()
        } else {
            let engine = IntentEngine {
                apps: &self.apps,
                windows: &self.windows,
                entries: &self.entries,
                i18n: &self.i18n,
                // Pivot operates desktop behaviors directly via Unified Desktop Entries;
                // Nora's dedicated user-facing surface stays decoupled (ADR-0340, ADR-0341).
                agent_available: false,
            };
            engine.query(self.query())
        };
        self.search_selection = self
            .items
            .get(self.search_selection)
            .and_then(|old| items.iter().position(|item| item.action == old.action))
            .unwrap_or(0);
        self.items = items;
        self.clamp_search();
    }

    /// Zero-query unified row list: live windows first for immediate context
    /// switching, followed by installed applications.
    fn zero_query_items(&self) -> Vec<IntentItem> {
        let mut items = Vec::with_capacity(self.windows.len() + self.apps.len());
        for window in &self.windows {
            items.push(IntentItem {
                title: window
                    .title
                    .as_ref()
                    .or(window.app_id.as_ref())
                    .cloned()
                    .unwrap_or_else(|| self.i18n.text(Message::PivotKindWindow).to_owned()),
                subtitle: window.app_id.clone(),
                kind: IntentKind::Window {
                    window_id: window.id,
                    app_id: window.app_id.clone().unwrap_or_default(),
                },
                is_running: true,
                action: IntentAction::FocusWindow(window.id),
            });
        }
        for entry in &self.apps {
            items.push(IntentItem {
                title: entry.name.clone(),
                subtitle: entry.generic_name.clone().or_else(|| entry.comment.clone()),
                kind: IntentKind::App {
                    app_id: entry.id.clone(),
                },
                is_running: running_window(entry, &self.windows).is_some(),
                action: IntentAction::LaunchApp(entry.id.clone()),
            });
        }
        items
    }

    fn clamp_search(&mut self) {
        self.search_selection = self
            .search_selection
            .min(self.items.len().saturating_sub(1));
        self.sync_scroll_to_selection();
    }

    pub(super) fn set_viewport_height_cap(&mut self, cap: f32) {
        let cap = cap.max(0.0);
        if self
            .viewport_height_cap
            .is_some_and(|prev| (prev - cap).abs() <= 0.5)
        {
            return;
        }
        self.viewport_height_cap = Some(cap);
        self.sync_scroll_to_selection();
    }

    fn effective_viewport_height(&self) -> f32 {
        let natural = list_viewport_height(&self.items);
        match self.viewport_height_cap {
            Some(cap) => natural.min(cap),
            None => natural,
        }
    }

    fn sync_scroll_to_selection(&mut self) {
        let (rows, total_h) = list_layout(&self.items);
        let viewport_h = self.effective_viewport_height();
        let max_scroll = (total_h - viewport_h).max(0.0);
        let mut target = self.scroll_target.clamp(0.0, max_scroll);
        if let Some(&(y, h)) = rows.get(self.search_selection) {
            if y < target {
                target = y;
            } else if y + h > target + viewport_h {
                target = (y + h - viewport_h).max(0.0);
            }
        }
        self.scroll_target = target.clamp(0.0, max_scroll);
    }

    /// Scroll the list viewport smoothly using optics-ui scroll deltas
    /// (scrolling down is negative). Returns `true` when the scroll target moved.
    pub(super) fn scroll_by(&mut self, rows: f32, pixels: f32) -> bool {
        self.refresh();
        let (_, total_h) = list_layout(&self.items);
        let viewport_h = self.effective_viewport_height();
        let max_scroll = (total_h - viewport_h).max(0.0);
        if max_scroll <= 0.0 {
            self.scroll_target = 0.0;
            return false;
        }
        // Optics-ui convention: scrolling down produces negative deltas.
        let delta_px = -(rows * (ROW_HEIGHT * WHEEL_DETENT_ROWS) + pixels * WHEEL_PIXEL_GAIN);
        if delta_px.abs() <= 0.001 {
            return false;
        }
        let next = (self.scroll_target + delta_px).clamp(0.0, max_scroll);
        if (next - self.scroll_target).abs() <= 0.01 {
            return false;
        }
        self.scroll_target = next;
        true
    }

    pub(super) fn cycle(&mut self, forward: bool) {
        self.refresh();
        if self.items.is_empty() {
            return;
        }
        let len = self.items.len();
        self.search_selection = if forward {
            (self.search_selection + 1) % len
        } else {
            (self.search_selection + len - 1) % len
        };
        self.clamp_search();
    }

    pub(super) fn step_vertical(&mut self, down: bool) {
        self.refresh();
        self.search_selection =
            self.search_selection
                .saturating_add_signed(if down { 1 } else { -1 });
        self.clamp_search();
    }

    pub(super) fn step_page(&mut self, down: bool) {
        self.refresh();
        let step = MAX_VISIBLE_RESULTS as isize;
        self.search_selection =
            self.search_selection
                .saturating_add_signed(if down { step } else { -step });
        self.clamp_search();
    }

    pub(super) fn selected_action(&mut self) -> Option<PivotAction> {
        if self.items.is_empty() {
            self.refresh();
        }
        self.items
            .get(self.search_selection)
            .map(|item| item.action.clone())
    }

    /// Resolve the action against the current snapshot.
    pub fn execute_action(&mut self, action: PivotAction, out: &mut ChromeEvents) {
        self.execute_action_with_opts(action, false, out);
    }

    /// Resolve the action against the current snapshot, optionally forcing a
    /// new application instance instead of focusing an existing window.
    pub fn execute_action_with_opts(
        &mut self,
        action: PivotAction,
        force_new_instance: bool,
        out: &mut ChromeEvents,
    ) {
        match action {
            PivotAction::LaunchApp(id) => {
                let Some(app) = self.apps.iter().find(|app| app.id == id) else {
                    return;
                };
                if !force_new_instance && let Some(window) = running_window(app, &self.windows) {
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
            PivotAction::DesktopEntry { id, params_json } => {
                self.entry_invocations.push((id, params_json));
            }
            PivotAction::CopyCalculation(res) => {
                out.clipboard_copy = Some(res);
            }
            PivotAction::AskAgent(_) => return,
        }
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_app(id: &str, name: &str) -> Entry {
        Entry {
            id: id.to_string(),
            name: name.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn headless_state_lifecycle_and_zero_query_list() {
        let mut state = PivotState::new();
        assert!(!state.is_open());

        state.toggle();
        assert!(state.is_open());

        state.update_apps(vec![
            make_app("editor.desktop", "Code Editor"),
            make_app("player.desktop", "Media Player"),
        ]);
        state.refresh();
        assert_eq!(state.items.len(), 2);
        assert_eq!(
            state.items[0].action,
            PivotAction::LaunchApp("editor.desktop".into())
        );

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

        state.toggle();
        state.execute_action(
            PivotAction::DesktopEntry {
                id: "audio.toggle_mute".into(),
                params_json: "{}".into(),
            },
            &mut events,
        );
        assert!(!state.is_open());
        assert_eq!(
            state.take_entry_invocations(),
            vec![("audio.toggle_mute".to_string(), "{}".to_string())]
        );
        assert!(!state.is_open());
    }

    #[test]
    fn short_display_viewport_cap_scrolls_bottom_item_into_view() {
        let mut state = PivotState::new();
        let apps: Vec<Entry> = (0..6)
            .map(|i| make_app(&format!("app-{i}.desktop"), &format!("App {i}")))
            .collect();
        state.update_apps(apps);
        state.open();
        state.refresh();

        // A short display whose clamped list viewport fits fewer than 6 rows.
        let cap = super::super::rendering::max_list_viewport_height((800.0, 260.0));
        let (rows, total_h) = list_layout(&state.items);
        assert!(cap < total_h, "test requires viewport shorter than list");
        state.set_viewport_height_cap(cap);

        // Selecting the last row must scroll it fully inside the capped viewport.
        for _ in 0..5 {
            state.step_vertical(true);
        }
        let (last_y, last_h) = rows[5];
        assert!(
            state.scroll_target + cap >= last_y + last_h - 0.5,
            "last row ({last_y}..{}) must be visible within scroll={}..{}",
            last_y + last_h,
            state.scroll_target,
            state.scroll_target + cap
        );
    }
}
