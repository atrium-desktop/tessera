//! Standalone interactive Wayland & offline PNG preview for the Pivot
//! unified intent launcher and search palette (ADR-0278, ADR-0349).

use std::process::ExitCode;

use tessera_launch_services::DesktopEntrySpec;
use tessera_shell_pivot::Pivot;
use tessera_shell_preview::{
    CliAction, Control, ControlEvent, ExtraFlagOutcome, HostState, KeyMods, Keysym, PreviewApp,
    PreviewKeyEvent, PreviewMeta, parse_cli, run_preview,
};

const META: PreviewMeta = PreviewMeta {
    example: "pivot-preview",
    package: "tessera-shell-pivot",
    app_id: "dev.tessera.PivotPreview",
    title: "Tessera Pivot Preview",
    summary: "Standalone interactive preview of the Pivot launcher and command palette",
    default_size: (760, 600),
    extra_help: "\
COMPONENT OPTIONS:
  --no-entries           Omit sample Unified Desktop Entries (apps-only search)

COMPONENT SHORTCUTS:
  Type                   Filter apps, evaluate math, or search desktop actions
  Ctrl+R                 Reopen Pivot after closing with Escape",
};

#[derive(Debug, Clone)]
struct PivotPreview {
    include_entries: bool,
}

impl Default for PivotPreview {
    fn default() -> Self {
        Self {
            include_entries: true,
        }
    }
}

impl PivotPreview {
    fn parse_flag(&mut self, flag: &str) -> ExtraFlagOutcome {
        match flag {
            "--no-entries" => {
                self.include_entries = false;
                ExtraFlagOutcome::Handled
            }
            _ => ExtraFlagOutcome::Unhandled,
        }
    }
}

fn sample_desktop_entries() -> Vec<DesktopEntrySpec> {
    vec![
        DesktopEntrySpec {
            id: "dnd.set".into(),
            domain: "notifications".into(),
            title: "Enable Do Not Disturb".into(),
            summary: "Silence incoming notification banners".into(),
            params_json: r#"{"enabled":true}"#.into(),
        },
        DesktopEntrySpec {
            id: "network.set_wifi".into(),
            domain: "network".into(),
            title: "Disable Wi-Fi".into(),
            summary: "Turn off wireless networking".into(),
            params_json: r#"{"enabled":false}"#.into(),
        },
        DesktopEntrySpec {
            id: "bluetooth.set_enabled".into(),
            domain: "bluetooth".into(),
            title: "Disable Bluetooth".into(),
            summary: "Turn off Bluetooth radio".into(),
            params_json: r#"{"enabled":false}"#.into(),
        },
        DesktopEntrySpec {
            id: "workspace.switch_relative".into(),
            domain: "workspace".into(),
            title: "Next Workspace".into(),
            summary: "Switch to the next workspace on the focused output".into(),
            params_json: r#"{"direction":"next"}"#.into(),
        },
    ]
}

impl PreviewApp for PivotPreview {
    fn meta(&self) -> PreviewMeta {
        META
    }

    fn mount(&mut self, host: &mut HostState) {
        host.shell.add(Box::new(Pivot::new()));
        if self.include_entries {
            let entries = sample_desktop_entries();
            host.shell
                .with_component_mut::<Pivot, _>(|pivot| pivot.set_desktop_entries(&entries));
        }
        host.shell.with_component_mut::<Pivot, _>(Pivot::open);
    }

    fn reopen(&mut self, host: &mut HostState) {
        host.shell.with_component_mut::<Pivot, _>(Pivot::open);
    }

    fn controls(&self, host: &HostState) -> Vec<Control> {
        let open = host
            .shell
            .component::<Pivot>()
            .is_some_and(Pivot::is_active);
        vec![
            Control::Section("Launcher"),
            Control::Action {
                id: "toggle",
                label: if open { "Close Pivot" } else { "Open Pivot" },
                accent: !open,
            },
            Control::Toggle {
                id: "entries",
                label: "Include Desktop Entries",
                active: self.include_entries,
            },
            Control::Action {
                id: "spawn",
                label: "Add Mock Window",
                accent: false,
            },
        ]
    }

    fn apply_control(&mut self, event: ControlEvent, host: &mut HostState) {
        match event {
            ControlEvent::Action("toggle") => {
                host.shell.with_component_mut::<Pivot, _>(Pivot::toggle);
            }
            ControlEvent::Toggle("entries", enabled) => {
                self.include_entries = enabled;
                let entries = if enabled {
                    sample_desktop_entries()
                } else {
                    Vec::new()
                };
                host.shell
                    .with_component_mut::<Pivot, _>(|pivot| pivot.set_desktop_entries(&entries));
            }
            ControlEvent::Action("spawn") => {
                host.spawn_mock_window("org.tessera.Browser", "Release Notes — Browser");
            }
            _ => {}
        }
    }

    fn drain_actions(&mut self, host: &mut HostState) {
        let invoked = host
            .shell
            .component_mut::<Pivot>()
            .map(Pivot::take_entry_invocations)
            .unwrap_or_default();
        for (id, params) in invoked {
            eprintln!("pivot-preview: invoked entry '{id}' with {params}");
        }
    }

    fn handle_key(&mut self, event: &PreviewKeyEvent, mods: KeyMods, host: &mut HostState) -> bool {
        if mods.has(KeyMods::CTRL)
            && (event.keysym.raw() == Keysym::r.raw() || event.keysym.raw() == Keysym::R.raw())
        {
            host.shell.with_component_mut::<Pivot, _>(Pivot::open);
            host.dirty = true;
            return true;
        }
        false
    }
}

fn main() -> ExitCode {
    let mut app = PivotPreview::default();
    match parse_cli(META, std::env::args().skip(1), |flag, _| {
        app.parse_flag(flag)
    }) {
        CliAction::Run(common) => run_preview(app, common),
        CliAction::ExitSuccess => ExitCode::SUCCESS,
        CliAction::ExitFailure(msg) => {
            eprintln!("pivot-preview: {msg}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_no_entries_flag() {
        let mut app = PivotPreview::default();
        let action = parse_cli(
            META,
            ["--no-entries"].into_iter().map(String::from),
            |f, _| app.parse_flag(f),
        );
        assert!(matches!(action, CliAction::Run(_)));
        assert!(!app.include_entries);
    }

    #[test]
    fn headless_mount_opens_pivot_and_captures_keyboard() {
        let mut app = PivotPreview::default();
        let mut host = HostState::new(true, 1.0).unwrap();
        host.reduced_motion = true;
        host.sync_design();
        app.mount(&mut host);
        let input = tessera_shell::Input::new((860.0, 560.0), 0.016);
        host.shell.prepare_frame(&input);
        assert!(host.shell.requires_composition());
        assert!(host.shell.captures_keyboard());
    }
}
