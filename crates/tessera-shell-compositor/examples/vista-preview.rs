//! Standalone interactive Wayland & offline PNG preview for the Vista
//! workspace/window overview and ScreenCast pick chrome (ADR-0278, ADR-0349).

use std::process::ExitCode;

use tessera_shell_compositor::{Vista, VistaPickMode};
use tessera_shell_preview::{
    CliAction, Control, ControlEvent, ExtraFlagOutcome, HostState, KeyMods, Keysym, PreviewApp,
    PreviewKeyEvent, PreviewMeta, parse_cli, run_preview,
};

const META: PreviewMeta = PreviewMeta {
    example: "vista-preview",
    package: "tessera-shell-compositor",
    app_id: "dev.tessera.VistaPreview",
    title: "Tessera Vista Preview",
    summary: "Standalone interactive preview of Vista overview and ScreenCast pick chrome",
    default_size: (1040, 680),
    extra_help: "\
COMPONENT OPTIONS:
  --pick window|output|workspace  Open in three-tier ScreenCast pick mode

COMPONENT SHORTCUTS:
  Alt+V                  Toggle Vista overview
  Alt+1 / Alt+2 / Alt+3  Start Window / Output / Workspace ScreenCast pick mode",
};

#[derive(Debug, Clone, Default)]
struct VistaPreview {
    pick: Option<VistaPickMode>,
}

impl VistaPreview {
    fn parse_flag(
        &mut self,
        flag: &str,
        rest: &mut dyn Iterator<Item = String>,
    ) -> ExtraFlagOutcome {
        match flag {
            "--pick" => match rest.next().as_deref() {
                Some("window") => {
                    self.pick = Some(VistaPickMode::Window);
                    ExtraFlagOutcome::Handled
                }
                Some("output") => {
                    self.pick = Some(VistaPickMode::Output);
                    ExtraFlagOutcome::Handled
                }
                Some("workspace") => {
                    self.pick = Some(VistaPickMode::Workspace);
                    ExtraFlagOutcome::Handled
                }
                Some(other) => ExtraFlagOutcome::Error(format!(
                    "unknown --pick '{other}' (expected window|output|workspace)"
                )),
                None => ExtraFlagOutcome::Error("--pick requires window|output|workspace".into()),
            },
            _ => ExtraFlagOutcome::Unhandled,
        }
    }
}

impl PreviewApp for VistaPreview {
    fn meta(&self) -> PreviewMeta {
        META
    }

    fn mount(&mut self, host: &mut HostState) {
        host.shell.add(Box::new(Vista::new()));
        if let Some(mode) = self.pick {
            host.shell
                .with_component_mut::<Vista, _>(|v| v.start_pick(mode));
        } else {
            host.shell.with_component_mut::<Vista, _>(Vista::toggle);
        }
    }

    fn reopen(&mut self, host: &mut HostState) {
        if let Some(mode) = self.pick {
            host.shell
                .with_component_mut::<Vista, _>(|v| v.start_pick(mode));
        } else if !host
            .shell
            .component::<Vista>()
            .is_some_and(Vista::is_active)
        {
            host.shell.with_component_mut::<Vista, _>(Vista::toggle);
        }
    }

    fn controls(&self, host: &HostState) -> Vec<Control> {
        let open = host
            .shell
            .component::<Vista>()
            .is_some_and(Vista::is_active);
        let selected = if !open {
            "closed"
        } else {
            match self.pick {
                None => "overview",
                Some(VistaPickMode::Window) => "window",
                Some(VistaPickMode::Output) => "output",
                Some(VistaPickMode::Workspace) => "workspace",
            }
        };
        vec![
            Control::Section("Vista Overview"),
            Control::Choice {
                id: "mode",
                label: "Mode",
                options: &[
                    ("overview", "Grid"),
                    ("window", "Win"),
                    ("output", "Out"),
                    ("workspace", "WS"),
                ],
                selected,
            },
            Control::Action {
                id: "toggle",
                label: if open { "Close Vista" } else { "Open Vista" },
                accent: !open,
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
            ControlEvent::Choice("mode", val) => match val {
                "window" => {
                    self.pick = Some(VistaPickMode::Window);
                    host.shell
                        .with_component_mut::<Vista, _>(|v| v.start_pick(VistaPickMode::Window));
                }
                "output" => {
                    self.pick = Some(VistaPickMode::Output);
                    host.shell
                        .with_component_mut::<Vista, _>(|v| v.start_pick(VistaPickMode::Output));
                }
                "workspace" => {
                    self.pick = Some(VistaPickMode::Workspace);
                    host.shell
                        .with_component_mut::<Vista, _>(|v| v.start_pick(VistaPickMode::Workspace));
                }
                _ => {
                    self.pick = None;
                    if !host
                        .shell
                        .component::<Vista>()
                        .is_some_and(Vista::is_active)
                    {
                        host.shell.with_component_mut::<Vista, _>(Vista::toggle);
                    }
                }
            },
            ControlEvent::Action("toggle") => {
                self.pick = None;
                host.shell.with_component_mut::<Vista, _>(Vista::toggle);
            }
            ControlEvent::Action("spawn") => {
                host.spawn_mock_window("org.tessera.Code", "vista.rs — Code");
            }
            _ => {}
        }
    }

    fn drain_actions(&mut self, host: &mut HostState) {
        let mut switch_ws = None;
        if let Some(vista) = host.shell.component_mut::<Vista>() {
            if let Some(win) = vista.take_pick() {
                eprintln!("vista-preview: picked window {win:?}");
            }
            if let Some(ws) = vista.take_switch() {
                switch_ws = Some(ws.0);
            }
            if let Some(win) = vista.take_picked_window() {
                eprintln!("vista-preview: screencast picked window {win:?}");
            }
            if let Some(ws) = vista.take_picked_workspace() {
                eprintln!("vista-preview: screencast picked workspace {ws:?}");
            }
            if let Some(out) = vista.take_picked_output() {
                eprintln!("vista-preview: screencast picked output {out}");
            }
            let _ = vista.take_pick_output();
            let _ = vista.take_pick_cancelled();
            let _ = vista.take_interaction_domain_intents();
        }
        if let Some(ws) = switch_ws {
            host.workspace = ws;
            host.sync_workspaces();
        }
    }

    fn handle_key(&mut self, event: &PreviewKeyEvent, mods: KeyMods, host: &mut HostState) -> bool {
        if !mods.has(KeyMods::ALT) {
            return false;
        }
        let raw = event.keysym.raw();
        if raw == Keysym::v.raw() || raw == Keysym::V.raw() {
            host.shell.with_component_mut::<Vista, _>(Vista::toggle);
            host.dirty = true;
            return true;
        }
        if raw == Keysym::_1.raw() {
            host.shell
                .with_component_mut::<Vista, _>(|v| v.start_pick(VistaPickMode::Window));
            host.dirty = true;
            return true;
        }
        if raw == Keysym::_2.raw() {
            host.shell
                .with_component_mut::<Vista, _>(|v| v.start_pick(VistaPickMode::Output));
            host.dirty = true;
            return true;
        }
        if raw == Keysym::_3.raw() {
            host.shell
                .with_component_mut::<Vista, _>(|v| v.start_pick(VistaPickMode::Workspace));
            host.dirty = true;
            return true;
        }
        false
    }
}

fn main() -> ExitCode {
    let mut app = VistaPreview::default();
    match parse_cli(META, std::env::args().skip(1), |flag, rest| {
        app.parse_flag(flag, rest)
    }) {
        CliAction::Run(common) => run_preview(app, common),
        CliAction::ExitSuccess => ExitCode::SUCCESS,
        CliAction::ExitFailure(msg) => {
            eprintln!("vista-preview: {msg}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pick_mode_flag() {
        let mut app = VistaPreview::default();
        let action = parse_cli(
            META,
            ["--pick", "workspace"].into_iter().map(String::from),
            |f, r| app.parse_flag(f, r),
        );
        assert!(matches!(action, CliAction::Run(_)));
        assert_eq!(app.pick, Some(VistaPickMode::Workspace));
    }

    #[test]
    fn headless_mount_activates_vista() {
        let mut app = VistaPreview::default();
        let mut host = HostState::new(true, 1.0).unwrap();
        host.reduced_motion = true;
        host.sync_design();
        app.mount(&mut host);
        let input = tessera_shell::Input::new((1280.0, 760.0), 0.016);
        host.shell.prepare_frame(&input);
        assert!(host.shell.requires_composition());
    }
}
