//! Standalone interactive Wayland & offline PNG preview for the low-battery
//! modal barrier (ADR-0278, ADR-0349).

use std::process::ExitCode;

use tessera_shell_preview::{
    CliAction, Control, ControlEvent, ExtraFlagOutcome, HostState, KeyMods, Keysym, PreviewApp,
    PreviewKeyEvent, PreviewMeta, parse_cli, run_preview,
};
use tessera_shell_skylight::{BatteryAlert, BatteryAlertParams};

const META: PreviewMeta = PreviewMeta {
    example: "battery-alert-preview",
    package: "tessera-shell-skylight",
    app_id: "dev.tessera.BatteryAlertPreview",
    title: "Tessera Battery Alert Preview",
    summary: "Standalone interactive preview of the low-battery modal barrier",
    default_size: (560, 480),
    extra_help: "\
COMPONENT OPTIONS:
  --percent <0..100>     Battery percentage shown (default: 8)
  --critical             Render critical (imminent shutdown) severity

COMPONENT SHORTCUTS:
  C                      Toggle warning / critical severity
  R                      Reopen alert after dismissing",
};

#[derive(Debug, Clone)]
struct BatteryAlertPreview {
    percent: u8,
    critical: bool,
}

impl Default for BatteryAlertPreview {
    fn default() -> Self {
        Self {
            percent: 8,
            critical: false,
        }
    }
}

impl BatteryAlertPreview {
    fn parse_flag(
        &mut self,
        flag: &str,
        rest: &mut dyn Iterator<Item = String>,
    ) -> ExtraFlagOutcome {
        match flag {
            "--percent" => match rest.next().and_then(|v| v.parse::<u8>().ok()) {
                Some(pct) if pct <= 100 => {
                    self.percent = pct;
                    ExtraFlagOutcome::Handled
                }
                _ => ExtraFlagOutcome::Error("--percent requires an integer in 0..=100".into()),
            },
            "--critical" => {
                self.critical = true;
                ExtraFlagOutcome::Handled
            }
            _ => ExtraFlagOutcome::Unhandled,
        }
    }

    fn trigger(&self, host: &mut HostState) {
        let params = BatteryAlertParams {
            percent: self.percent,
            critical: self.critical,
        };
        host.shell
            .with_component_mut::<BatteryAlert, _>(|alert| alert.start(params));
        host.dirty = true;
    }
}

impl PreviewApp for BatteryAlertPreview {
    fn meta(&self) -> PreviewMeta {
        META
    }

    fn mount(&mut self, host: &mut HostState) {
        host.shell.add(Box::new(BatteryAlert::new()));
        self.trigger(host);
    }

    fn reopen(&mut self, host: &mut HostState) {
        self.trigger(host);
    }

    fn controls(&self, _host: &HostState) -> Vec<Control> {
        vec![
            Control::Section("Battery Alert"),
            Control::Action {
                id: "trigger",
                label: "Show Alert",
                accent: true,
            },
            Control::Toggle {
                id: "critical",
                label: "Critical Severity",
                active: self.critical,
            },
            Control::Stepper {
                id: "percent",
                label: "Battery",
                value: i32::from(self.percent),
                min: 1,
                max: 30,
                step: 2,
                unit: "%",
            },
        ]
    }

    fn apply_control(&mut self, event: ControlEvent, host: &mut HostState) {
        match event {
            ControlEvent::Action("trigger") => self.trigger(host),
            ControlEvent::Toggle("critical", critical) => {
                self.critical = critical;
                self.trigger(host);
            }
            ControlEvent::Stepper("percent", pct) => {
                self.percent = pct.clamp(1, 100) as u8;
                self.trigger(host);
            }
            _ => {}
        }
    }

    fn handle_key(&mut self, event: &PreviewKeyEvent, mods: KeyMods, host: &mut HostState) -> bool {
        if mods.has(KeyMods::CTRL) || mods.has(KeyMods::ALT) {
            return false;
        }
        let raw = event.keysym.raw();
        if raw == Keysym::c.raw() || raw == Keysym::C.raw() {
            self.critical = !self.critical;
            self.trigger(host);
            return true;
        }
        if raw == Keysym::r.raw() || raw == Keysym::R.raw() {
            self.trigger(host);
            return true;
        }
        false
    }
}

fn main() -> ExitCode {
    let mut app = BatteryAlertPreview::default();
    match parse_cli(META, std::env::args().skip(1), |flag, rest| {
        app.parse_flag(flag, rest)
    }) {
        CliAction::Run(common) => run_preview(app, common),
        CliAction::ExitSuccess => ExitCode::SUCCESS,
        CliAction::ExitFailure(msg) => {
            eprintln!("battery-alert-preview: {msg}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_percent_and_critical_flags() {
        let mut app = BatteryAlertPreview::default();
        let action = parse_cli(
            META,
            ["--percent", "4", "--critical"]
                .into_iter()
                .map(String::from),
            |f, r| app.parse_flag(f, r),
        );
        assert!(matches!(action, CliAction::Run(_)));
        assert_eq!(app.percent, 4);
        assert!(app.critical);
    }

    #[test]
    fn headless_mount_activates_modal_barrier() {
        let mut app = BatteryAlertPreview::default();
        let mut host = HostState::new(true, 1.0).unwrap();
        host.reduced_motion = true;
        host.sync_design();
        app.mount(&mut host);
        let input = tessera_shell::Input::new((640.0, 400.0), 0.016);
        host.shell.prepare_frame(&input);
        assert!(host.shell.requires_composition());
        assert!(host.shell.captures_keyboard());
    }
}
