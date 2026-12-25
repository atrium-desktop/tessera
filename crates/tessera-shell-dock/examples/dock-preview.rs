//! Standalone interactive Wayland & offline PNG preview for the four-edge
//! adaptive Dock and application context menu (ADR-0278, ADR-0349).

use std::process::ExitCode;

use tessera_desktop::dock::DockPosition;
use tessera_desktop::window::SpaceUse;
use tessera_shell_dock::Dock;
use tessera_shell_preview::{
    CliAction, Control, ControlEvent, ExtraFlagOutcome, HostState, KeyMods, Keysym, PreviewApp,
    PreviewKeyEvent, PreviewMeta, parse_cli, run_preview,
};

const META: PreviewMeta = PreviewMeta {
    example: "dock-preview",
    package: "tessera-shell-dock",
    app_id: "dev.tessera.DockPreview",
    title: "Tessera Dock Preview",
    summary: "Standalone interactive preview of the four-edge adaptive Dock",
    default_size: (960, 320),
    extra_help: "\
COMPONENT OPTIONS:
  --edge bottom|top|left|right  Dock edge placement (default: bottom)
  --maximized                   Start under SpaceUse::Maximized and summon Dock
  --fullscreen                  Start under SpaceUse::Fullscreen

COMPONENT SHORTCUTS:
  1 / 2 / 3 / 4                 Switch edge: Bottom / Top / Left / Right
  S                             Summon Dock (auto-hide reveal)
  W                             Spawn a mock running window",
};

#[derive(Debug, Clone)]
struct DockPreview {
    edge: DockPosition,
    space_use: SpaceUse,
}

impl Default for DockPreview {
    fn default() -> Self {
        Self {
            edge: DockPosition::Bottom,
            space_use: SpaceUse::default(),
        }
    }
}

impl DockPreview {
    fn parse_flag(
        &mut self,
        flag: &str,
        rest: &mut dyn Iterator<Item = String>,
    ) -> ExtraFlagOutcome {
        match flag {
            "--edge" => match rest.next().as_deref() {
                Some("bottom") => {
                    self.edge = DockPosition::Bottom;
                    ExtraFlagOutcome::Handled
                }
                Some("top") => {
                    self.edge = DockPosition::Top;
                    ExtraFlagOutcome::Handled
                }
                Some("left") => {
                    self.edge = DockPosition::Left;
                    ExtraFlagOutcome::Handled
                }
                Some("right") => {
                    self.edge = DockPosition::Right;
                    ExtraFlagOutcome::Handled
                }
                Some(other) => ExtraFlagOutcome::Error(format!(
                    "unknown --edge '{other}' (expected bottom|top|left|right)"
                )),
                None => ExtraFlagOutcome::Error("--edge requires bottom|top|left|right".into()),
            },
            "--maximized" => {
                self.space_use = SpaceUse::Maximized;
                ExtraFlagOutcome::Handled
            }
            "--fullscreen" => {
                self.space_use = SpaceUse::Fullscreen;
                ExtraFlagOutcome::Handled
            }
            _ => ExtraFlagOutcome::Unhandled,
        }
    }

    fn set_edge(&mut self, edge: DockPosition, host: &mut HostState) {
        self.edge = edge;
        host.catalog.position = edge;
        host.sync_catalog();
    }
}

impl PreviewApp for DockPreview {
    fn meta(&self) -> PreviewMeta {
        let mut meta = META;
        if matches!(self.edge, DockPosition::Left | DockPosition::Right) {
            meta.default_size = (320, 760);
        }
        meta
    }

    fn mount(&mut self, host: &mut HostState) {
        host.catalog.position = self.edge;
        host.space_use = self.space_use;
        host.sync_catalog();
        host.sync_windows();
        host.shell.add(Box::new(Dock::new()));
        if self.space_use == SpaceUse::Maximized {
            let edge = self.edge;
            host.shell
                .with_component_mut::<Dock, _>(|dock| dock.summon(Some(edge)));
        }
    }

    fn reopen(&mut self, host: &mut HostState) {
        if host.space_use == SpaceUse::Fullscreen {
            self.space_use = SpaceUse::default();
            host.space_use = self.space_use;
            host.sync_windows();
        }
        let edge = self.edge;
        host.shell
            .with_component_mut::<Dock, _>(|dock| dock.summon(Some(edge)));
    }

    fn controls(&self, host: &HostState) -> Vec<Control> {
        let edge_id = match host.catalog.position {
            DockPosition::Bottom => "bottom",
            DockPosition::Top => "top",
            DockPosition::Left => "left",
            DockPosition::Right => "right",
        };
        let space_id = match host.space_use {
            SpaceUse::Maximized => "maximized",
            SpaceUse::Fullscreen => "fullscreen",
            _ => "normal",
        };
        vec![
            Control::Section("Placement & Mode"),
            Control::Choice {
                id: "edge",
                label: "Dock Edge",
                options: &[
                    ("bottom", "Bottom"),
                    ("top", "Top"),
                    ("left", "Left"),
                    ("right", "Right"),
                ],
                selected: edge_id,
            },
            Control::Choice {
                id: "space",
                label: "Window Space",
                options: &[
                    ("normal", "Normal"),
                    ("maximized", "Max"),
                    ("fullscreen", "Full"),
                ],
                selected: space_id,
            },
            Control::Section("Actions"),
            Control::Action {
                id: "summon",
                label: "Summon Dock",
                accent: true,
            },
            Control::Action {
                id: "spawn",
                label: "Spawn Mock Window",
                accent: false,
            },
            Control::Action {
                id: "close_window",
                label: "Close Last Window",
                accent: false,
            },
        ]
    }

    fn apply_control(&mut self, event: ControlEvent, host: &mut HostState) {
        match event {
            ControlEvent::Choice("edge", val) => {
                let pos = match val {
                    "top" => DockPosition::Top,
                    "left" => DockPosition::Left,
                    "right" => DockPosition::Right,
                    _ => DockPosition::Bottom,
                };
                self.set_edge(pos, host);
            }
            ControlEvent::Choice("space", val) => {
                self.space_use = match val {
                    "maximized" => SpaceUse::Maximized,
                    "fullscreen" => SpaceUse::Fullscreen,
                    _ => SpaceUse::default(),
                };
                host.space_use = self.space_use;
                host.sync_windows();
            }
            ControlEvent::Action("summon") => {
                let edge = self.edge;
                host.shell
                    .with_component_mut::<Dock, _>(|dock| dock.summon(Some(edge)));
            }
            ControlEvent::Action("spawn") => {
                host.spawn_mock_window("org.tessera.Files", "Documents — Files");
            }
            ControlEvent::Action("close_window") => {
                host.windows.pop();
                host.sync_windows();
            }
            _ => {}
        }
    }

    fn drain_actions(&mut self, host: &mut HostState) {
        let pins = host
            .shell
            .component_mut::<Dock>()
            .map(Dock::take_pin_actions)
            .unwrap_or_default();
        host.apply_pin_actions(&pins);

        if let Some(order) = host
            .shell
            .component_mut::<Dock>()
            .and_then(Dock::take_reorder)
        {
            host.apply_dock_reorder(&order);
        }
        if let Some(pos) = host
            .shell
            .component_mut::<Dock>()
            .and_then(Dock::take_position)
        {
            self.set_edge(pos, host);
        }
        if let Some(dock) = host.shell.component_mut::<Dock>() {
            let _ = dock.take_toggle_pivot();
            let _ = dock.take_toggle_vista();
        }
    }

    fn handle_key(&mut self, event: &PreviewKeyEvent, mods: KeyMods, host: &mut HostState) -> bool {
        if mods.has(KeyMods::CTRL) || mods.has(KeyMods::ALT) {
            return false;
        }
        let raw = event.keysym.raw();
        if raw == Keysym::_1.raw() {
            self.set_edge(DockPosition::Bottom, host);
            return true;
        }
        if raw == Keysym::_2.raw() {
            self.set_edge(DockPosition::Top, host);
            return true;
        }
        if raw == Keysym::_3.raw() {
            self.set_edge(DockPosition::Left, host);
            return true;
        }
        if raw == Keysym::_4.raw() {
            self.set_edge(DockPosition::Right, host);
            return true;
        }
        if raw == Keysym::s.raw() || raw == Keysym::S.raw() {
            let edge = self.edge;
            host.shell
                .with_component_mut::<Dock, _>(|dock| dock.summon(Some(edge)));
            host.dirty = true;
            return true;
        }
        if raw == Keysym::w.raw() || raw == Keysym::W.raw() {
            host.spawn_mock_window("org.tessera.Files", "Documents — Files");
            return true;
        }
        false
    }
}

fn main() -> ExitCode {
    let mut app = DockPreview::default();
    match parse_cli(META, std::env::args().skip(1), |flag, rest| {
        app.parse_flag(flag, rest)
    }) {
        CliAction::Run(common) => run_preview(app, common),
        CliAction::ExitSuccess => ExitCode::SUCCESS,
        CliAction::ExitFailure(msg) => {
            eprintln!("dock-preview: {msg}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_edge_and_space_use_flags() {
        let mut app = DockPreview::default();
        let action = parse_cli(
            META,
            ["--edge", "left", "--maximized"]
                .into_iter()
                .map(String::from),
            |f, r| app.parse_flag(f, r),
        );
        assert!(matches!(action, CliAction::Run(_)));
        assert_eq!(app.edge, DockPosition::Left);
        assert_eq!(app.space_use, SpaceUse::Maximized);
        assert_eq!(app.meta().default_size, (320, 760));

        let mut bad = DockPreview::default();
        assert!(matches!(
            parse_cli(
                META,
                ["--edge", "center"].into_iter().map(String::from),
                |f, r| bad.parse_flag(f, r)
            ),
            CliAction::ExitFailure(_)
        ));
    }

    #[test]
    fn headless_mount_renders_dock_surface() {
        let mut app = DockPreview::default();
        let mut host = HostState::new(true, 1.0).unwrap();
        host.reduced_motion = true;
        host.sync_design();
        app.mount(&mut host);
        let input = tessera_shell::Input::new((1280.0, 260.0), 0.016);
        host.shell.prepare_frame(&input);
        assert!(host.shell.requires_composition());
    }
}
