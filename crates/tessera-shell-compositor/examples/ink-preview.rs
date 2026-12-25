//! Standalone interactive Wayland & offline PNG preview for the Ink
//! interactive screen annotation toolbar and overlay (ADR-0278, ADR-0349).

use std::process::ExitCode;

use tessera_shell_compositor::{Ink, InkAction, InkMode};
use tessera_shell_preview::{
    CliAction, Control, ControlEvent, ExtraFlagOutcome, HostState, KeyMods, Keysym, PreviewApp,
    PreviewKeyEvent, PreviewMeta, parse_cli, run_preview,
};

const META: PreviewMeta = PreviewMeta {
    example: "ink-preview",
    package: "tessera-shell-compositor",
    app_id: "dev.tessera.InkPreview",
    title: "Tessera Ink Preview",
    summary: "Standalone interactive preview of the Ink screen annotation overlay",
    default_size: (960, 640),
    extra_help: "\
COMPONENT OPTIONS:
  --pinned               Start in Pinned passthrough mode instead of Editing

COMPONENT SHORTCUTS:
  Alt+I                  Toggle Editing / Pinned mode
  Alt+C                  Clear strokes without destroying Ink",
};

#[derive(Debug, Clone, Default)]
struct InkPreview {
    pinned: bool,
}

impl InkPreview {
    fn parse_flag(&mut self, flag: &str) -> ExtraFlagOutcome {
        match flag {
            "--pinned" => {
                self.pinned = true;
                ExtraFlagOutcome::Handled
            }
            _ => ExtraFlagOutcome::Unhandled,
        }
    }
}

impl PreviewApp for InkPreview {
    fn meta(&self) -> PreviewMeta {
        META
    }

    fn mount(&mut self, host: &mut HostState) {
        host.shell.add(Box::new(Ink::new()));
        host.shell
            .with_component_mut::<Ink, _>(|ink| ink.apply(InkAction::Toggle));
        if self.pinned {
            host.shell
                .with_component_mut::<Ink, _>(|ink| ink.apply(InkAction::Toggle));
        }
    }

    fn reopen(&mut self, host: &mut HostState) {
        if host
            .shell
            .component::<Ink>()
            .is_some_and(|i| i.mode() == InkMode::Destroyed)
        {
            host.shell
                .with_component_mut::<Ink, _>(|ink| ink.apply(InkAction::Toggle));
        }
    }

    fn controls(&self, host: &HostState) -> Vec<Control> {
        let mode = host
            .shell
            .component::<Ink>()
            .map_or(InkMode::Destroyed, Ink::mode);
        let selected = match mode {
            InkMode::Editing => "editing",
            InkMode::Pinned => "pinned",
            InkMode::Destroyed => "off",
        };
        vec![
            Control::Section("Ink Overlay"),
            Control::Choice {
                id: "mode",
                label: "Mode",
                options: &[("editing", "Edit"), ("pinned", "Pin"), ("off", "Off")],
                selected,
            },
            Control::Action {
                id: "clear",
                label: "Clear Strokes",
                accent: false,
            },
        ]
    }

    fn apply_control(&mut self, event: ControlEvent, host: &mut HostState) {
        match event {
            ControlEvent::Choice("mode", target) => {
                let current = host
                    .shell
                    .component::<Ink>()
                    .map_or(InkMode::Destroyed, Ink::mode);
                match target {
                    "editing" => match current {
                        InkMode::Destroyed | InkMode::Pinned => {
                            host.shell
                                .with_component_mut::<Ink, _>(|ink| ink.apply(InkAction::Toggle));
                        }
                        InkMode::Editing => {}
                    },
                    "pinned" => match current {
                        InkMode::Destroyed => {
                            host.shell
                                .with_component_mut::<Ink, _>(|ink| ink.apply(InkAction::Toggle));
                            host.shell
                                .with_component_mut::<Ink, _>(|ink| ink.apply(InkAction::Toggle));
                        }
                        InkMode::Editing => {
                            host.shell
                                .with_component_mut::<Ink, _>(|ink| ink.apply(InkAction::Toggle));
                        }
                        InkMode::Pinned => {}
                    },
                    _ => {
                        host.shell
                            .with_component_mut::<Ink, _>(|ink| ink.apply(InkAction::Destroy));
                    }
                }
            }
            ControlEvent::Action("clear") => {
                host.shell
                    .with_component_mut::<Ink, _>(|ink| ink.apply(InkAction::Clear));
            }
            _ => {}
        }
    }

    fn handle_key(&mut self, event: &PreviewKeyEvent, mods: KeyMods, host: &mut HostState) -> bool {
        if !mods.has(KeyMods::ALT) {
            return false;
        }
        let raw = event.keysym.raw();
        if raw == Keysym::i.raw() || raw == Keysym::I.raw() {
            host.shell
                .with_component_mut::<Ink, _>(|ink| ink.apply(InkAction::Toggle));
            host.dirty = true;
            return true;
        }
        if raw == Keysym::c.raw() || raw == Keysym::C.raw() {
            host.shell
                .with_component_mut::<Ink, _>(|ink| ink.apply(InkAction::Clear));
            host.dirty = true;
            return true;
        }
        false
    }
}

fn main() -> ExitCode {
    let mut app = InkPreview::default();
    match parse_cli(META, std::env::args().skip(1), |flag, _| {
        app.parse_flag(flag)
    }) {
        CliAction::Run(common) => run_preview(app, common),
        CliAction::ExitSuccess => ExitCode::SUCCESS,
        CliAction::ExitFailure(msg) => {
            eprintln!("ink-preview: {msg}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pinned_flag() {
        let mut app = InkPreview::default();
        let action = parse_cli(META, ["--pinned"].into_iter().map(String::from), |f, _| {
            app.parse_flag(f)
        });
        assert!(matches!(action, CliAction::Run(_)));
        assert!(app.pinned);
    }

    #[test]
    fn headless_mount_activates_ink_editing() {
        let mut app = InkPreview::default();
        let mut host = HostState::new(true, 1.0).unwrap();
        host.reduced_motion = true;
        host.sync_design();
        app.mount(&mut host);
        let input = tessera_shell::Input::new((1280.0, 760.0), 0.016);
        host.shell.prepare_frame(&input);
        assert!(host.shell.requires_composition());
    }
}
