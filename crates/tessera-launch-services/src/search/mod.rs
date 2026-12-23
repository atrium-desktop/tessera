//! Headless system intent and action dispatch engine (ADR-0157).
//!
//! Provides arithmetic calculation, system command palette resolution, live window
//! matching, application search aggregation, and natural language agent handoff
//! without requiring graphical rendering or UI context.

pub mod calc;
pub mod commands;

pub use calc::eval_math;
pub use commands::SystemCmd;

use tessera_desktop::app::Entry;
use tessera_desktop::window::Window;
use tessera_desktop::window::WindowId;
use tessera_i18n::Localizer;

/// Transport-neutral projection of a directly-invocable Unified Desktop Entry
/// (ADR-0340) supplied to [`IntentEngine`] by the live shell or CLI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopEntrySpec {
    pub id: String,
    pub domain: String,
    pub title: String,
    pub summary: String,
    pub params_json: String,
}

/// Concrete action triggered by an intent result item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IntentAction {
    LaunchApp(String),
    FocusWindow(WindowId),
    SystemCommand(SystemCmd),
    DesktopEntry { id: String, params_json: String },
    CopyCalculation(String),
    AskAgent(String),
}

/// Category/Domain of an intent item for icon and presentation mapping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IntentKind {
    App { app_id: String },
    Window { window_id: WindowId, app_id: String },
    System(SystemCmd),
    DesktopEntry { domain: String },
    Math,
    Agent,
}

/// Lexical prefix mode defining the search target scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryMode {
    /// Standard progressive disclosure matching across all sources.
    Unified,
    /// Prefix `>`: Dedicated command palette mode.
    Command,
    /// Prefix `=`: Dedicated mathematical evaluation mode.
    Math,
    /// Prefix `?` or `/`: Dedicated AI Agent prompt delegation mode.
    Agent,
    /// Prefix `@`: Dedicated live window switching mode.
    Window,
}

impl QueryMode {
    /// Parse query mode and stripped rest from raw input string.
    #[must_use]
    pub fn parse_prefix(raw: &str) -> (Self, &str) {
        let trimmed = raw.trim_start();
        if let Some(rest) = trimmed.strip_prefix('>') {
            (Self::Command, rest.trim())
        } else if let Some(rest) = trimmed.strip_prefix('=') {
            (Self::Math, rest.trim())
        } else if let Some(rest) = trimmed.strip_prefix('?') {
            (Self::Agent, rest.trim())
        } else if let Some(rest) = trimmed.strip_prefix('/') {
            (Self::Agent, rest.trim())
        } else if let Some(rest) = trimmed.strip_prefix('@') {
            (Self::Window, rest.trim())
        } else {
            (Self::Unified, trimmed)
        }
    }
}

/// Headless search result item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntentItem {
    pub title: String,
    pub subtitle: Option<String>,
    pub kind: IntentKind,
    pub is_running: bool,
    pub action: IntentAction,
}

/// The caller supplies snapshots, never a second, independently filtered query.
/// Results own their action identities and can outlive both snapshots.
pub struct IntentEngine<'a> {
    pub apps: &'a [Entry],
    pub windows: &'a [Window],
    pub entries: &'a [DesktopEntrySpec],
    pub i18n: &'a Localizer,
    /// Only offer agent actions to consumers that can handle or inspect them.
    pub agent_available: bool,
}

/// Prefer the active instance, then the topmost matching window. An icon name
/// alone never identifies a process. Built-ins always use their own action.
#[must_use]
pub fn running_window(entry: &Entry, windows: &[Window]) -> Option<WindowId> {
    if !matches!(
        entry.target,
        tessera_desktop::app::ApplicationTarget::External
    ) {
        return None;
    }
    let stem = entry.id.strip_suffix(".desktop").unwrap_or(&entry.id);
    windows
        .iter()
        .filter(|window| {
            window.app_id.as_deref().is_some_and(|id| {
                !id.is_empty()
                    && (id.eq_ignore_ascii_case(stem)
                        || entry
                            .startup_wm_class
                            .as_deref()
                            .is_some_and(|wm| wm.eq_ignore_ascii_case(id)))
            })
        })
        .max_by_key(|w| w.state.activated)
        .map(|w| w.id)
}

fn matches_app(entry: &Entry, needle: &str) -> bool {
    [&entry.name, &entry.id]
        .into_iter()
        .chain(&entry.generic_name)
        .chain(&entry.comment)
        .chain(&entry.keywords)
        .any(|field| field.to_lowercase().contains(needle))
}

impl IntentEngine<'_> {
    /// Keep provider order deterministic. Explicit prefixes restrict the same
    /// providers used for unified search, including their action semantics.
    #[must_use]
    pub fn query(&self, query: &str) -> Vec<IntentItem> {
        let (mode, q) = QueryMode::parse_prefix(query);
        let unified = mode == QueryMode::Unified;
        let mut items = Vec::new();
        if q.is_empty() && unified {
            return items;
        }
        if (unified || mode == QueryMode::Math)
            && let Some(res) = eval_math(q)
        {
            items.push(IntentItem {
                title: format!("= {res}"),
                subtitle: Some("Calculation result".into()),
                kind: IntentKind::Math,
                is_running: false,
                action: IntentAction::CopyCalculation(res),
            });
        }
        if unified || mode == QueryMode::Command {
            for cmd in SystemCmd::ALL {
                if q.is_empty() || cmd.matches(q) {
                    items.push(IntentItem {
                        title: cmd.title(self.i18n).into(),
                        subtitle: Some(cmd.subtitle(self.i18n).into()),
                        kind: IntentKind::System(cmd),
                        is_running: false,
                        action: IntentAction::SystemCommand(cmd),
                    });
                }
            }
            let needle = q.to_lowercase();
            for entry in self.entries {
                if needle.is_empty()
                    || entry.id.to_lowercase().contains(&needle)
                    || entry.domain.to_lowercase().contains(&needle)
                    || entry.title.to_lowercase().contains(&needle)
                    || entry.summary.to_lowercase().contains(&needle)
                {
                    items.push(IntentItem {
                        title: entry.title.clone(),
                        subtitle: Some(format!("{} · {}", entry.id, entry.summary)),
                        kind: IntentKind::DesktopEntry {
                            domain: entry.domain.clone(),
                        },
                        is_running: false,
                        action: IntentAction::DesktopEntry {
                            id: entry.id.clone(),
                            params_json: entry.params_json.clone(),
                        },
                    });
                }
            }
        }
        if unified || mode == QueryMode::Window {
            let needle = q.to_lowercase();
            for window in self.windows {
                if !needle.is_empty()
                    && !window
                        .title
                        .iter()
                        .chain(&window.app_id)
                        .any(|field| field.to_lowercase().contains(&needle))
                {
                    continue;
                }
                items.push(IntentItem {
                    title: window
                        .title
                        .as_ref()
                        .or(window.app_id.as_ref())
                        .cloned()
                        .unwrap_or_else(|| "Window".into()),
                    subtitle: Some(format!(
                        "Window · {}",
                        window.app_id.as_deref().unwrap_or("Toplevel")
                    )),
                    kind: IntentKind::Window {
                        window_id: window.id,
                        app_id: window.app_id.clone().unwrap_or_default(),
                    },
                    is_running: true,
                    action: IntentAction::FocusWindow(window.id),
                });
            }
            if unified {
                for entry in self.apps.iter().filter(|entry| matches_app(entry, &needle)) {
                    items.push(IntentItem {
                        title: entry.name.clone(),
                        subtitle: entry.generic_name.clone().or_else(|| entry.comment.clone()),
                        kind: IntentKind::App {
                            app_id: entry.id.clone(),
                        },
                        is_running: running_window(entry, self.windows).is_some(),
                        action: IntentAction::LaunchApp(entry.id.clone()),
                    });
                }
            }
        }
        if self.agent_available
            && ((unified && q.chars().nth(1).is_some())
                || (mode == QueryMode::Agent && !q.is_empty()))
        {
            items.push(IntentItem {
                title: format!("Ask Nora: \"{q}\""),
                subtitle: None,
                kind: IntentKind::Agent,
                is_running: false,
                action: IntentAction::AskAgent(q.to_owned()),
            });
        }
        items
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(q: &str, windows: &[Window], i18n: &Localizer) -> Vec<IntentItem> {
        IntentEngine {
            apps: &[],
            windows,
            entries: &[],
            i18n,
            agent_available: true,
        }
        .query(q)
    }

    #[test]
    fn query_math_intent() {
        let i18n = Localizer::from_env();
        let items = query("1920 * 1080", &[], &i18n);
        assert!(!items.is_empty());
        assert_eq!(items[0].kind, IntentKind::Math);
        assert_eq!(
            items[0].action,
            IntentAction::CopyCalculation("2073600".into())
        );
    }

    #[test]
    fn query_system_command_intent() {
        let i18n = Localizer::from_env();
        let items = query("lock", &[], &i18n);
        assert!(!items.is_empty());
        assert_eq!(items[0].kind, IntentKind::System(SystemCmd::Lock));
        assert_eq!(
            items[0].action,
            IntentAction::SystemCommand(SystemCmd::Lock)
        );
    }

    #[test]
    fn query_window_and_agent_intents() {
        let i18n = Localizer::from_env();
        let mut win = Window::new(WindowId(42));
        win.title = Some("Slack - general".into());
        win.app_id = Some("slack".into());

        let items = query("slack", &[win], &i18n);
        let win_item = items
            .iter()
            .find(|it| matches!(it.kind, IntentKind::Window { .. }));
        assert!(win_item.is_some());

        let agent_item = items.iter().find(|it| matches!(it.kind, IntentKind::Agent));
        assert!(agent_item.is_some());
    }

    #[test]
    fn prefix_routing_modes() {
        let i18n = Localizer::from_env();
        let win = Window::new(WindowId(1));

        // 1. Prefix `>` lists all commands when rest is empty
        let all_cmds = query(">", &[], &i18n);
        assert_eq!(all_cmds.len(), SystemCmd::ALL.len());

        // 2. Prefix `>` filters commands
        let filtered_cmd = query("> lock", &[], &i18n);
        assert_eq!(filtered_cmd.len(), 1);
        assert_eq!(filtered_cmd[0].kind, IntentKind::System(SystemCmd::Lock));

        // 3. Prefix `=` forces math mode
        let math_items = query("= 128 * 8", &[], &i18n);
        assert_eq!(math_items.len(), 1);
        assert_eq!(math_items[0].title, "= 1024");

        // 4. Prefix `?` forces agent mode
        let agent_items = query("? write a rust macro", &[], &i18n);
        assert_eq!(agent_items.len(), 1);
        assert_eq!(agent_items[0].kind, IntentKind::Agent);

        // 5. Prefix `@` lists all windows when rest is empty
        let all_wins = query("@", &[win], &i18n);
        assert_eq!(all_wins.len(), 1);
    }

    #[test]
    fn catalog_search_is_self_contained_and_keeps_desktop_identity() {
        let app = Entry {
            id: "org.Example.desktop".into(),
            name: "Editor".into(),
            generic_name: Some("Writer".into()),
            keywords: vec!["文档".into()],
            comment: Some("Notes".into()),
            ..Entry::default()
        };
        let apps = [app];
        let engine = IntentEngine {
            apps: &apps,
            windows: &[],
            entries: &[],
            i18n: &Localizer::default(),
            agent_available: false,
        };
        for q in ["  Edi", "ORG.", "write", "文档", "notes"] {
            let results = engine.query(q);
            assert_eq!(results.len(), 1);
            assert_eq!(
                results[0].action,
                IntentAction::LaunchApp(apps[0].id.clone())
            );
        }
        for q in [
            "",
            "   ",
            "?secret",
            "unrelated",
            "@editor",
            ">editor",
            "=editor",
        ] {
            assert!(engine.query(q).is_empty());
        }
    }

    #[test]
    fn activation_prefers_active_then_topmost_and_ignores_builtins() {
        let mut entry = Entry {
            id: "Example.desktop".into(),
            startup_wm_class: Some("WM".into()),
            ..Entry::default()
        };
        let mut windows = [Window::new(WindowId(5)), Window::new(WindowId(6))];
        windows[0].app_id = Some("wm".into());
        windows[1].app_id = Some("example".into());
        assert_eq!(running_window(&entry, &windows), Some(WindowId(6)));
        windows[0].state.activated = true;
        assert_eq!(running_window(&entry, &windows), Some(WindowId(5)));
        entry.target = tessera_desktop::app::ApplicationTarget::BuiltIn(
            tessera_desktop::app::BuiltInApplication::Aperture,
        );
        assert_eq!(running_window(&entry, &windows), None);
    }

    #[test]
    fn desktop_entries_match_in_unified_and_command_modes() {
        let i18n = Localizer::default();
        let entries = [DesktopEntrySpec {
            id: "audio.toggle_mute".into(),
            domain: "audio".into(),
            title: "Audio Toggle Mute".into(),
            summary: "Toggle output audio mute.".into(),
            params_json: "{}".into(),
        }];
        let engine = IntentEngine {
            apps: &[],
            windows: &[],
            entries: &entries,
            i18n: &i18n,
            agent_available: false,
        };
        let unified = engine.query("mute");
        assert_eq!(unified.len(), 1);
        assert_eq!(
            unified[0].action,
            IntentAction::DesktopEntry {
                id: "audio.toggle_mute".into(),
                params_json: "{}".into(),
            }
        );
        let cmd_mode = engine.query("> audio");
        assert!(cmd_mode.iter().any(|item| matches!(
            &item.action,
            IntentAction::DesktopEntry { id, .. } if id == "audio.toggle_mute"
        )));
    }
}
