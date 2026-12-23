//! Component intents leave the shell here (ADR-0297): domain operations go to
//! the compositor over IPC under the `tessera-shell` scope, session
//! transitions over the panel protocol, and presentation-only intents stay
//! inside this process.

use tessera_desktop::system::SystemAction;
use tessera_protocol::Command;
use tessera_shell::Shell;
use tessera_shell::component::WindowAction;

use crate::link::EntryDispatch;
use crate::protocol::tessera_shell_panel_v1::{Builtin, SessionAction};

/// Where one drained intent goes.
#[derive(Debug, Clone, PartialEq)]
pub enum Intent {
    Entry(EntryDispatch),
    Copy(String),
    Session(SessionAction),
    /// A compositor-owned application to present.
    OpenBuiltin(Builtin),
    /// Dismissed locally right away; the compositor's history follows.
    DismissLocally(u64),
}

/// Drain every intent the components emitted since the last call, in a
/// stable order.
pub fn drain(shell: &mut Shell) -> Vec<Intent> {
    let mut intents = Vec::new();
    let mut command =
        |command: Command| intents.push(Intent::Entry(EntryDispatch::command(command)));

    if let Some(id) = shell.take_clicked_window() {
        command(Command::Focus { id, reveal: true });
    }
    for action in shell.take_window_actions() {
        command(window_command(action));
    }
    if let Some(id) = shell.take_switch_workspace() {
        command(Command::SwitchWorkspaceTo { id });
    }
    if shell.take_toggle_vista() {
        command(Command::ToggleVista);
    }
    let builtin = shell.take_open_builtin().map(|app| match app {
        tessera_desktop::app::BuiltInApplication::Aperture => Builtin::ScreenshotSelector,
    });
    if let Some(entry) = shell.take_spawn() {
        command(Command::LaunchApp {
            desktop_id: entry.id,
            placement: None,
        });
    }
    let mut session = Vec::new();
    for action in shell.take_system_actions() {
        match power_transition(&action) {
            Some(transition) => session.push(transition),
            None => command(Command::System { action }),
        }
    }
    let dismissed = shell.take_dismissed_notifications();
    for id in &dismissed {
        command(Command::DismissNotification { id: *id });
    }
    for (expected_revision, action) in shell.take_settings_actions() {
        intents.push(Intent::Entry(EntryDispatch::settings(
            expected_revision,
            action,
        )));
    }
    for (id, params_json) in shell.take_entry_invocations() {
        match serde_json::from_str::<serde_json::Value>(&params_json)
            .map_err(|e| e.to_string())
            .and_then(|params| tessera_protocol::decode_entry(&id, params))
        {
            Ok(call) => intents.push(Intent::Entry(EntryDispatch {
                call,
                expected_revision: None,
            })),
            Err(err) => log::warn!("shell: ignoring invalid Pivot entry '{id}': {err}"),
        }
    }
    intents.extend(dismissed.into_iter().map(Intent::DismissLocally));
    if shell.take_lock() {
        session.push(SessionAction::Lock);
    }
    intents.extend(session.into_iter().map(Intent::Session));
    intents.extend(builtin.map(Intent::OpenBuiltin));
    // Presentation-only intents never leave the process.
    if shell.take_toggle_pivot() {
        shell.toggle_pivot();
    }
    if shell.take_open_control_center() {
        shell.open_control_center();
    }
    if let Some(text) = shell.take_clipboard_copy() {
        intents.push(Intent::Copy(text));
    }
    intents
}

fn window_command(action: WindowAction) -> Command {
    match action {
        WindowAction::Focus(id) => Command::Focus { id, reveal: true },
        WindowAction::Minimize(id) => Command::Minimize { id },
        WindowAction::SetMaximized(id, maximized) => Command::SetMaximized { id, maximized },
        WindowAction::SetAlwaysOnTop(id, on_top) => Command::SetAlwaysOnTop { id, on_top },
        WindowAction::Close(id) => Command::Close { id },
    }
}

/// Power transitions pass the compositor's own consent prompt; they travel
/// over the panel protocol, never as an IPC system command.
fn power_transition(action: &SystemAction) -> Option<SessionAction> {
    match action {
        SystemAction::Suspend => Some(SessionAction::Suspend),
        SystemAction::Reboot => Some(SessionAction::Reboot),
        SystemAction::PowerOff => Some(SessionAction::PowerOff),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn power_transitions_use_the_panel_and_everything_else_uses_ipc() {
        assert_eq!(
            power_transition(&SystemAction::PowerOff),
            Some(SessionAction::PowerOff)
        );
        assert_eq!(
            power_transition(&SystemAction::Suspend),
            Some(SessionAction::Suspend)
        );
        assert_eq!(power_transition(&SystemAction::ToggleMute), None);
    }

    #[test]
    fn window_actions_map_one_to_one() {
        let id = tessera_desktop::window::WindowId(4);
        assert_eq!(
            window_command(WindowAction::SetMaximized(id, true)),
            Command::SetMaximized {
                id,
                maximized: true
            }
        );
        assert_eq!(
            window_command(WindowAction::Close(id)),
            Command::Close { id }
        );
    }

    #[test]
    fn an_idle_shell_emits_nothing() {
        let mut shell = Shell::headless().unwrap();
        assert!(drain(&mut shell).is_empty());
    }

    #[test]
    fn pivot_desktop_entry_invocations_decode_to_unified_entry_dispatch() {
        let call =
            tessera_protocol::decode_entry("dnd.set", serde_json::json!({ "enabled": true }))
                .unwrap();
        let dispatch = EntryDispatch {
            call,
            expected_revision: None,
        };
        assert_eq!(dispatch.call.id(), "dnd.set");
    }
}
