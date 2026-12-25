//! Standalone interactive Wayland & offline PNG preview for the Skylight HUD
//! card and transient OSD reading moments (ADR-0278, ADR-0349).

use std::process::ExitCode;

use tessera_shell_preview::{
    CliAction, Control, ControlEvent, ExtraFlagOutcome, HostState, KeyMods, Keysym, PreviewApp,
    PreviewKeyEvent, PreviewMeta, parse_cli, run_preview,
};
use tessera_shell_skylight::{OsdKind, OsdParams, Skylight};

const META: PreviewMeta = PreviewMeta {
    example: "skylight-preview",
    package: "tessera-shell-skylight",
    app_id: "dev.tessera.SkylightPreview",
    title: "Tessera Skylight Preview",
    summary: "Standalone interactive preview of the Skylight HUD card and OSD readings",
    default_size: (520, 520),
    extra_help: "\
COMPONENT OPTIONS:
  --mode <MODE>          Initial view: card | volume | brightness | wifi | bt |
                         battery | power-connected | power-disconnected
                         (default: card)
  --level <0..100>       OSD percentage level (default: 68)
  --charging             Start with battery charging (default: on)
  --discharging          Start with battery discharging
  --privacy              Enable active microphone capture indicator

COMPONENT SHORTCUTS:
  Space                  Toggle Skylight HUD card
  1..6                   Trigger Volume / Brightness / Wi-Fi / BT / Battery / Power OSD
  C                      Toggle battery charging state
  P                      Toggle microphone capture privacy state",
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Card,
    Osd(OsdKind),
}

#[derive(Debug, Clone)]
struct SkylightPreview {
    mode: Mode,
    level: u8,
    charging: bool,
    privacy: bool,
}

impl Default for SkylightPreview {
    fn default() -> Self {
        Self {
            mode: Mode::Card,
            level: 68,
            charging: true,
            privacy: false,
        }
    }
}

impl SkylightPreview {
    fn parse_flag(
        &mut self,
        flag: &str,
        rest: &mut dyn Iterator<Item = String>,
    ) -> ExtraFlagOutcome {
        match flag {
            "--mode" => match rest.next().as_deref() {
                Some("card") => {
                    self.mode = Mode::Card;
                    ExtraFlagOutcome::Handled
                }
                Some("volume") => {
                    self.mode = Mode::Osd(OsdKind::Volume);
                    ExtraFlagOutcome::Handled
                }
                Some("brightness") => {
                    self.mode = Mode::Osd(OsdKind::Brightness);
                    ExtraFlagOutcome::Handled
                }
                Some("wifi") => {
                    self.mode = Mode::Osd(OsdKind::Wireless);
                    ExtraFlagOutcome::Handled
                }
                Some("bt") => {
                    self.mode = Mode::Osd(OsdKind::Bluetooth);
                    ExtraFlagOutcome::Handled
                }
                Some("battery") => {
                    self.mode = Mode::Osd(OsdKind::Battery);
                    ExtraFlagOutcome::Handled
                }
                Some("power-connected") => {
                    self.mode = Mode::Osd(OsdKind::PowerConnected);
                    ExtraFlagOutcome::Handled
                }
                Some("power-disconnected") => {
                    self.mode = Mode::Osd(OsdKind::PowerDisconnected);
                    ExtraFlagOutcome::Handled
                }
                Some(other) => ExtraFlagOutcome::Error(format!("unknown --mode '{other}'")),
                None => ExtraFlagOutcome::Error("--mode requires a value".into()),
            },
            "--level" => match rest.next().and_then(|v| v.parse::<u8>().ok()) {
                Some(pct) if pct <= 100 => {
                    self.level = pct;
                    ExtraFlagOutcome::Handled
                }
                _ => ExtraFlagOutcome::Error("--level requires an integer in 0..=100".into()),
            },
            "--charging" => {
                self.charging = true;
                ExtraFlagOutcome::Handled
            }
            "--discharging" => {
                self.charging = false;
                ExtraFlagOutcome::Handled
            }
            "--privacy" => {
                self.privacy = true;
                ExtraFlagOutcome::Handled
            }
            _ => ExtraFlagOutcome::Unhandled,
        }
    }

    fn trigger_osd(&self, kind: OsdKind, host: &mut HostState) {
        let level = self.level;
        let params = match kind {
            OsdKind::Volume => OsdParams {
                kind,
                title: format!("Volume · {level}%"),
                detail: Some("Studio Headphones".into()),
                level: Some(level),
                critical: false,
            },
            OsdKind::Brightness => OsdParams {
                kind,
                title: format!("Brightness · {level}%"),
                detail: None,
                level: Some(level),
                critical: false,
            },
            OsdKind::Wireless => OsdParams {
                kind,
                title: "Wi-Fi · Studio-5G".into(),
                detail: Some("Connected".into()),
                level: None,
                critical: false,
            },
            OsdKind::Bluetooth => OsdParams {
                kind,
                title: "Bluetooth · On".into(),
                detail: Some("2 devices connected".into()),
                level: None,
                critical: false,
            },
            OsdKind::Battery => OsdParams {
                kind,
                title: format!("Battery · {level}%"),
                detail: Some("42 min remaining".into()),
                level: Some(level),
                critical: level <= 10,
            },
            OsdKind::PowerConnected => OsdParams {
                kind,
                title: "Power Connected".into(),
                detail: Some(format!("Charging · {level}%")),
                level: Some(level),
                critical: false,
            },
            OsdKind::PowerDisconnected => OsdParams {
                kind,
                title: "On Battery".into(),
                detail: Some(format!("{level}% remaining")),
                level: Some(level),
                critical: false,
            },
            OsdKind::Output => OsdParams {
                kind,
                title: "Display Output".into(),
                detail: Some("eDP-1".into()),
                level: None,
                critical: false,
            },
        };
        host.shell
            .with_component_mut::<Skylight, _>(|s| s.show_osd(params));
        host.dirty = true;
    }
}

impl PreviewApp for SkylightPreview {
    fn meta(&self) -> PreviewMeta {
        META
    }

    fn mount(&mut self, host: &mut HostState) {
        if let Some(battery) = host.status.battery.as_mut() {
            battery.charging = self.charging;
        }
        host.status.microphone_active = self.privacy;
        host.sync_status();
        host.shell.add(Box::new(Skylight::new()));
        match self.mode {
            Mode::Card => {
                host.shell.with_component_mut::<Skylight, _>(Skylight::open);
            }
            Mode::Osd(kind) => self.trigger_osd(kind, host),
        }
    }

    fn reopen(&mut self, host: &mut HostState) {
        match self.mode {
            Mode::Card => {
                host.shell.with_component_mut::<Skylight, _>(Skylight::open);
            }
            Mode::Osd(kind) => self.trigger_osd(kind, host),
        }
    }

    fn controls(&self, host: &HostState) -> Vec<Control> {
        let card_open = host
            .shell
            .component::<Skylight>()
            .is_some_and(Skylight::card_open);
        let charging = host.status.battery.as_ref().is_some_and(|b| b.charging);
        let selected_osd = match self.mode {
            Mode::Card => "card",
            Mode::Osd(OsdKind::Volume) => "volume",
            Mode::Osd(OsdKind::Brightness) => "brightness",
            Mode::Osd(OsdKind::Wireless) => "wifi",
            Mode::Osd(OsdKind::Bluetooth) => "bt",
            Mode::Osd(OsdKind::Battery) => "battery",
            Mode::Osd(OsdKind::PowerConnected | OsdKind::PowerDisconnected | OsdKind::Output) => {
                "power"
            }
        };
        vec![
            Control::Section("Skylight HUD"),
            Control::Action {
                id: "toggle_card",
                label: if card_open {
                    "Close HUD Card"
                } else {
                    "Open HUD Card"
                },
                accent: !card_open,
            },
            Control::Choice {
                id: "osd",
                label: "Trigger Reading",
                options: &[
                    ("volume", "Vol"),
                    ("brightness", "Bright"),
                    ("wifi", "Wi-Fi"),
                    ("bt", "BT"),
                    ("battery", "Batt"),
                    ("power", "Power"),
                ],
                selected: selected_osd,
            },
            Control::Stepper {
                id: "level",
                label: "OSD Level",
                value: i32::from(self.level),
                min: 0,
                max: 100,
                step: 10,
                unit: "%",
            },
            Control::Section("System Status"),
            Control::Toggle {
                id: "charging",
                label: "Battery Charging",
                active: charging,
            },
            Control::Toggle {
                id: "privacy",
                label: "Mic Capture Active",
                active: host.status.microphone_active,
            },
        ]
    }

    fn apply_control(&mut self, event: ControlEvent, host: &mut HostState) {
        match event {
            ControlEvent::Action("toggle_card") => {
                self.mode = Mode::Card;
                host.shell
                    .with_component_mut::<Skylight, _>(Skylight::toggle);
            }
            ControlEvent::Choice("osd", val) => {
                let kind = match val {
                    "brightness" => OsdKind::Brightness,
                    "wifi" => OsdKind::Wireless,
                    "bt" => OsdKind::Bluetooth,
                    "battery" => OsdKind::Battery,
                    "power" => OsdKind::PowerConnected,
                    _ => OsdKind::Volume,
                };
                self.mode = Mode::Osd(kind);
                self.trigger_osd(kind, host);
            }
            ControlEvent::Stepper("level", val) => {
                self.level = val.clamp(0, 100) as u8;
                if let Mode::Osd(kind) = self.mode {
                    self.trigger_osd(kind, host);
                }
            }
            ControlEvent::Toggle("charging", charging) => {
                self.charging = charging;
                if let Some(b) = host.status.battery.as_mut() {
                    b.charging = charging;
                }
                host.sync_status();
            }
            ControlEvent::Toggle("privacy", active) => {
                self.privacy = active;
                host.status.microphone_active = active;
                host.sync_status();
            }
            _ => {}
        }
    }

    fn drain_actions(&mut self, host: &mut HostState) {
        if host
            .shell
            .component_mut::<Skylight>()
            .is_some_and(Skylight::take_open_dial)
        {
            eprintln!("skylight-preview: requested OpenDial");
        }
    }

    fn handle_key(&mut self, event: &PreviewKeyEvent, mods: KeyMods, host: &mut HostState) -> bool {
        if mods.has(KeyMods::CTRL) || mods.has(KeyMods::ALT) {
            return false;
        }
        let raw = event.keysym.raw();
        if raw == Keysym::space.raw() {
            host.shell
                .with_component_mut::<Skylight, _>(Skylight::toggle);
            host.dirty = true;
            return true;
        }
        if raw == Keysym::_1.raw() {
            self.trigger_osd(OsdKind::Volume, host);
            return true;
        }
        if raw == Keysym::_2.raw() {
            self.trigger_osd(OsdKind::Brightness, host);
            return true;
        }
        if raw == Keysym::_3.raw() {
            self.trigger_osd(OsdKind::Wireless, host);
            return true;
        }
        if raw == Keysym::_4.raw() {
            self.trigger_osd(OsdKind::Bluetooth, host);
            return true;
        }
        if raw == Keysym::_5.raw() {
            self.trigger_osd(OsdKind::Battery, host);
            return true;
        }
        if raw == Keysym::_6.raw() {
            self.trigger_osd(OsdKind::PowerConnected, host);
            return true;
        }
        if raw == Keysym::c.raw() || raw == Keysym::C.raw() {
            if let Some(battery) = host.status.battery.as_mut() {
                battery.charging = !battery.charging;
            }
            host.sync_status();
            return true;
        }
        if raw == Keysym::p.raw() || raw == Keysym::P.raw() {
            host.status.microphone_active = !host.status.microphone_active;
            host.sync_status();
            return true;
        }
        false
    }
}

fn main() -> ExitCode {
    let mut app = SkylightPreview::default();
    match parse_cli(META, std::env::args().skip(1), |flag, rest| {
        app.parse_flag(flag, rest)
    }) {
        CliAction::Run(common) => run_preview(app, common),
        CliAction::ExitSuccess => ExitCode::SUCCESS,
        CliAction::ExitFailure(msg) => {
            eprintln!("skylight-preview: {msg}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mode_and_level_flags() {
        let mut app = SkylightPreview::default();
        let action = parse_cli(
            META,
            [
                "--mode",
                "volume",
                "--level",
                "85",
                "--discharging",
                "--privacy",
            ]
            .into_iter()
            .map(String::from),
            |f, r| app.parse_flag(f, r),
        );
        assert!(matches!(action, CliAction::Run(_)));
        assert_eq!(app.mode, Mode::Osd(OsdKind::Volume));
        assert_eq!(app.level, 85);
        assert!(!app.charging);
        assert!(app.privacy);
    }

    #[test]
    fn headless_mount_renders_card_and_osd() {
        for mode in [Mode::Card, Mode::Osd(OsdKind::Volume)] {
            let mut app = SkylightPreview {
                mode,
                ..Default::default()
            };
            let mut host = HostState::new(true, 1.0).unwrap();
            host.reduced_motion = true;
            host.sync_design();
            app.mount(&mut host);
            let input = tessera_shell::Input::new((560.0, 420.0), 0.016);
            host.shell.prepare_frame(&input);
            assert!(host.shell.requires_composition());
        }
    }
}
