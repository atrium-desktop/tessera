//! Standalone interactive Wayland & offline PNG preview for the Echo
//! transient notification toast stack (ADR-0278, ADR-0349).

use std::process::ExitCode;

use tessera_shell_echo::EchoToast;
use tessera_shell_preview::{
    CliAction, Control, ControlEvent, ExtraFlagOutcome, HostState, KeyMods, Keysym, PreviewApp,
    PreviewKeyEvent, PreviewMeta, parse_cli, run_preview,
};

const META: PreviewMeta = PreviewMeta {
    example: "echo-preview",
    package: "tessera-shell-echo",
    app_id: "dev.tessera.EchoPreview",
    title: "Tessera Echo Toast Preview",
    summary: "Standalone interactive preview of Echo notification toast banners",
    default_size: (460, 560),
    extra_help: "\
COMPONENT OPTIONS:
  --count <N>            Initial toast count to post (default: 2)
  --dnd                  Start with Do Not Disturb enabled

COMPONENT SHORTCUTS:
  N                      Post a sample notification banner
  C                      Clear all active notifications
  D                      Toggle Do Not Disturb",
};

#[derive(Debug, Clone)]
struct EchoPreview {
    count: usize,
    dnd: bool,
}

impl Default for EchoPreview {
    fn default() -> Self {
        Self {
            count: 2,
            dnd: false,
        }
    }
}

impl EchoPreview {
    fn parse_flag(
        &mut self,
        flag: &str,
        rest: &mut dyn Iterator<Item = String>,
    ) -> ExtraFlagOutcome {
        match flag {
            "--count" => match rest.next().and_then(|v| v.parse::<usize>().ok()) {
                Some(n) if n <= 16 => {
                    self.count = n;
                    ExtraFlagOutcome::Handled
                }
                _ => ExtraFlagOutcome::Error("--count requires an integer in 0..=16".into()),
            },
            "--dnd" => {
                self.dnd = true;
                ExtraFlagOutcome::Handled
            }
            _ => ExtraFlagOutcome::Unhandled,
        }
    }
}

impl PreviewApp for EchoPreview {
    fn meta(&self) -> PreviewMeta {
        META
    }

    fn mount(&mut self, host: &mut HostState) {
        host.status.do_not_disturb = self.dnd;
        host.sync_status();
        host.shell.add(Box::new(EchoToast::new()));
        for _ in 0..self.count {
            let _ = host.post_sample_notification();
        }
    }

    fn reopen(&mut self, host: &mut HostState) {
        if host.status.do_not_disturb {
            host.status.do_not_disturb = false;
            host.sync_status();
        }
        let _ = host.post_sample_notification();
    }

    fn controls(&self, host: &HostState) -> Vec<Control> {
        vec![
            Control::Section("Notifications"),
            Control::Action {
                id: "post",
                label: "Post Sample Banner",
                accent: true,
            },
            Control::Action {
                id: "clear",
                label: "Clear All",
                accent: false,
            },
            Control::Toggle {
                id: "dnd",
                label: "Do Not Disturb",
                active: host.status.do_not_disturb,
            },
        ]
    }

    fn apply_control(&mut self, event: ControlEvent, host: &mut HostState) {
        match event {
            ControlEvent::Action("post") => {
                let _ = host.post_sample_notification();
            }
            ControlEvent::Action("clear") => {
                host.clear_notifications();
            }
            ControlEvent::Toggle("dnd", enabled) => {
                self.dnd = enabled;
                host.status.do_not_disturb = enabled;
                host.sync_status();
            }
            _ => {}
        }
    }

    fn handle_key(&mut self, event: &PreviewKeyEvent, mods: KeyMods, host: &mut HostState) -> bool {
        if mods.has(KeyMods::CTRL) || mods.has(KeyMods::ALT) {
            return false;
        }
        let raw = event.keysym.raw();
        if raw == Keysym::n.raw() || raw == Keysym::N.raw() {
            let _ = host.post_sample_notification();
            return true;
        }
        if raw == Keysym::c.raw() || raw == Keysym::C.raw() {
            host.clear_notifications();
            return true;
        }
        if raw == Keysym::d.raw() || raw == Keysym::D.raw() {
            host.status.do_not_disturb = !host.status.do_not_disturb;
            host.sync_status();
            return true;
        }
        false
    }
}

fn main() -> ExitCode {
    let mut app = EchoPreview::default();
    match parse_cli(META, std::env::args().skip(1), |flag, rest| {
        app.parse_flag(flag, rest)
    }) {
        CliAction::Run(common) => run_preview(app, common),
        CliAction::ExitSuccess => ExitCode::SUCCESS,
        CliAction::ExitFailure(msg) => {
            eprintln!("echo-preview: {msg}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_count_and_dnd_flags() {
        let mut app = EchoPreview::default();
        let action = parse_cli(
            META,
            ["--count", "4", "--dnd"].into_iter().map(String::from),
            |f, r| app.parse_flag(f, r),
        );
        assert!(matches!(action, CliAction::Run(_)));
        assert_eq!(app.count, 4);
        assert!(app.dnd);

        let mut bad = EchoPreview::default();
        assert!(matches!(
            parse_cli(
                META,
                ["--count", "99"].into_iter().map(String::from),
                |f, r| bad.parse_flag(f, r)
            ),
            CliAction::ExitFailure(_)
        ));
    }

    #[test]
    fn headless_mount_renders_posted_toasts() {
        let mut app = EchoPreview::default();
        let mut host = HostState::new(true, 1.0).unwrap();
        host.reduced_motion = true;
        host.sync_design();
        app.mount(&mut host);
        let input = tessera_shell::Input::new((520.0, 420.0), 0.016);
        host.shell.prepare_frame(&input);
        assert!(host.shell.requires_composition());
    }
}
