//! Standalone interactive Wayland & offline PNG preview for Dial + Echo sheet
//! (ADR-0278, ADR-0349).

use std::process::ExitCode;

use tessera_desktop::system::{BluetoothLinkState, NetworkState, WifiLinkState};
use tessera_shell_dial::Dial;
use tessera_shell_echo::EchoToast;
use tessera_shell_preview::{
    CliAction, Control, ControlEvent, ExtraFlagOutcome, HostState, KeyMods, Keysym, PreviewApp,
    PreviewKeyEvent, PreviewMeta, parse_cli, run_preview,
};

const META: PreviewMeta = PreviewMeta {
    example: "dial-preview",
    package: "tessera-shell-dial",
    app_id: "dev.tessera.DialPreview",
    title: "Tessera Dial Preview",
    summary: "Standalone interactive preview of Dial quick settings and Echo history sheet",
    default_size: (460, 740),
    extra_help: "\
COMPONENT OPTIONS:
  --tab dial|echo        Initial sheet tab (default: dial)
  --wifi on|off          Initial Wi-Fi radio state (default: on)
  --bt on|off            Initial Bluetooth radio state (default: on)
  --charging             Start with battery charging (default: on)
  --discharging          Start with battery discharging
  --battery <0..100>     Initial battery percentage (default: 64)
  --dnd                  Start with Do Not Disturb enabled

COMPONENT SHORTCUTS (when no text input has focus):
  Alt+D                  Toggle Dial tab
  Alt+E                  Toggle Echo notifications tab
  Alt+N                  Post a sample notification
  Alt+B                  Toggle battery charging state",
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Dial,
    Echo,
}

#[derive(Debug, Clone)]
struct DialPreview {
    tab: Tab,
    wifi: bool,
    bluetooth: bool,
    charging: bool,
    battery: u8,
    dnd: bool,
}

impl Default for DialPreview {
    fn default() -> Self {
        Self {
            tab: Tab::Dial,
            wifi: true,
            bluetooth: true,
            charging: true,
            battery: 64,
            dnd: false,
        }
    }
}

impl DialPreview {
    fn parse_flag(
        &mut self,
        flag: &str,
        rest: &mut dyn Iterator<Item = String>,
    ) -> ExtraFlagOutcome {
        match flag {
            "--tab" => match rest.next().as_deref() {
                Some("dial") => {
                    self.tab = Tab::Dial;
                    ExtraFlagOutcome::Handled
                }
                Some("echo") => {
                    self.tab = Tab::Echo;
                    ExtraFlagOutcome::Handled
                }
                Some(other) => {
                    ExtraFlagOutcome::Error(format!("unknown --tab '{other}' (expected dial|echo)"))
                }
                None => ExtraFlagOutcome::Error("--tab requires 'dial' or 'echo'".into()),
            },
            "--wifi" => match rest.next().as_deref() {
                Some("on") => {
                    self.wifi = true;
                    ExtraFlagOutcome::Handled
                }
                Some("off") => {
                    self.wifi = false;
                    ExtraFlagOutcome::Handled
                }
                Some(other) => {
                    ExtraFlagOutcome::Error(format!("unknown --wifi '{other}' (expected on|off)"))
                }
                None => ExtraFlagOutcome::Error("--wifi requires 'on' or 'off'".into()),
            },
            "--bt" => match rest.next().as_deref() {
                Some("on") => {
                    self.bluetooth = true;
                    ExtraFlagOutcome::Handled
                }
                Some("off") => {
                    self.bluetooth = false;
                    ExtraFlagOutcome::Handled
                }
                Some(other) => {
                    ExtraFlagOutcome::Error(format!("unknown --bt '{other}' (expected on|off)"))
                }
                None => ExtraFlagOutcome::Error("--bt requires 'on' or 'off'".into()),
            },
            "--charging" => {
                self.charging = true;
                ExtraFlagOutcome::Handled
            }
            "--discharging" => {
                self.charging = false;
                ExtraFlagOutcome::Handled
            }
            "--battery" => match rest.next().and_then(|v| v.parse::<u8>().ok()) {
                Some(pct) if pct <= 100 => {
                    self.battery = pct;
                    ExtraFlagOutcome::Handled
                }
                _ => ExtraFlagOutcome::Error("--battery requires an integer in 0..=100".into()),
            },
            "--dnd" => {
                self.dnd = true;
                ExtraFlagOutcome::Handled
            }
            _ => ExtraFlagOutcome::Unhandled,
        }
    }
}

impl PreviewApp for DialPreview {
    fn meta(&self) -> PreviewMeta {
        META
    }

    fn mount(&mut self, host: &mut HostState) {
        host.status.wifi_enabled = Some(self.wifi);
        host.status.wifi_state = if self.wifi {
            WifiLinkState::Connected
        } else {
            WifiLinkState::Disabled
        };
        host.status.network = if self.wifi {
            NetworkState::Wifi
        } else {
            NetworkState::Offline
        };
        host.status.bluetooth_enabled = Some(self.bluetooth);
        host.status.bluetooth_state = if self.bluetooth {
            BluetoothLinkState::Connected
        } else {
            BluetoothLinkState::Disabled
        };
        if let Some(battery) = host.status.battery.as_mut() {
            battery.percent = self.battery;
            battery.charging = self.charging;
        }
        host.status.do_not_disturb = self.dnd;
        host.sync_status();

        host.shell.add(Box::new(EchoToast::new()));
        host.shell
            .add(Box::new(Dial::headless(host.notifications.clone())));

        // Seed history so switching to Echo immediately shows live items.
        for _ in 0..3 {
            let _ = host.post_sample_notification();
        }
        match self.tab {
            Tab::Dial => {
                host.shell.with_component_events::<Dial, _>(Dial::open_dial);
            }
            Tab::Echo => {
                host.shell.with_component_events::<Dial, _>(Dial::open_echo);
            }
        }
        host.shell.dismiss_banners_if_suppressed();
    }

    fn reopen(&mut self, host: &mut HostState) {
        match self.tab {
            Tab::Dial => {
                host.shell.with_component_events::<Dial, _>(Dial::open_dial);
            }
            Tab::Echo => {
                host.shell.with_component_events::<Dial, _>(Dial::open_echo);
            }
        }
        host.shell.dismiss_banners_if_suppressed();
    }

    fn controls(&self, host: &HostState) -> Vec<Control> {
        let dial_open = host
            .shell
            .component::<Dial>()
            .is_some_and(Dial::is_dial_active);
        let echo_open = host
            .shell
            .component::<Dial>()
            .is_some_and(Dial::is_echo_active);
        let selected_tab = if echo_open {
            "echo"
        } else if dial_open {
            "dial"
        } else {
            "closed"
        };
        let wifi = host.status.wifi_enabled.unwrap_or(false);
        let bt = host.status.bluetooth_enabled.unwrap_or(false);
        let (battery, charging) = host
            .status
            .battery
            .as_ref()
            .map_or((64, false), |b| (i32::from(b.percent), b.charging));

        vec![
            Control::Section("Sheet"),
            Control::Choice {
                id: "tab",
                label: "Surface",
                options: &[("dial", "Dial"), ("echo", "Echo"), ("closed", "Close")],
                selected: selected_tab,
            },
            Control::Section("System State"),
            Control::Toggle {
                id: "wifi",
                label: "Wi-Fi",
                active: wifi,
            },
            Control::Toggle {
                id: "bt",
                label: "Bluetooth",
                active: bt,
            },
            Control::Toggle {
                id: "dnd",
                label: "Do Not Disturb",
                active: host.status.do_not_disturb,
            },
            Control::Toggle {
                id: "charging",
                label: "Battery Charging",
                active: charging,
            },
            Control::Stepper {
                id: "battery",
                label: "Battery",
                value: battery,
                min: 0,
                max: 100,
                step: 10,
                unit: "%",
            },
            Control::Toggle {
                id: "mic_active",
                label: "Mic Recording",
                active: host.status.microphone_active,
            },
            Control::Section("Notifications"),
            Control::Action {
                id: "post_notif",
                label: "Post Sample Notification",
                accent: false,
            },
            Control::Action {
                id: "clear_notif",
                label: "Clear Notifications",
                accent: false,
            },
        ]
    }

    fn apply_control(&mut self, event: ControlEvent, host: &mut HostState) {
        match event {
            ControlEvent::Choice("tab", "dial") => {
                self.tab = Tab::Dial;
                host.shell.with_component_events::<Dial, _>(Dial::open_dial);
                host.shell.dismiss_banners_if_suppressed();
            }
            ControlEvent::Choice("tab", "echo") => {
                self.tab = Tab::Echo;
                host.shell.with_component_events::<Dial, _>(Dial::open_echo);
                host.shell.dismiss_banners_if_suppressed();
            }
            ControlEvent::Choice("tab", "closed") => {
                host.shell
                    .with_component_events::<Dial, _>(Dial::close_sheet);
            }
            ControlEvent::Toggle("wifi", enabled) => {
                self.wifi = enabled;
                host.status.wifi_enabled = Some(enabled);
                host.status.wifi_state = if enabled {
                    WifiLinkState::Connected
                } else {
                    WifiLinkState::Disabled
                };
                host.status.network = if enabled {
                    NetworkState::Wifi
                } else {
                    NetworkState::Offline
                };
                host.sync_status();
            }
            ControlEvent::Toggle("bt", enabled) => {
                self.bluetooth = enabled;
                host.status.bluetooth_enabled = Some(enabled);
                host.status.bluetooth_state = if enabled {
                    BluetoothLinkState::Connected
                } else {
                    BluetoothLinkState::Disabled
                };
                host.sync_status();
            }
            ControlEvent::Toggle("dnd", enabled) => {
                self.dnd = enabled;
                host.status.do_not_disturb = enabled;
                host.sync_status();
            }
            ControlEvent::Toggle("charging", charging) => {
                self.charging = charging;
                if let Some(b) = host.status.battery.as_mut() {
                    b.charging = charging;
                }
                host.sync_status();
            }
            ControlEvent::Stepper("battery", pct) => {
                let pct = pct.clamp(0, 100) as u8;
                self.battery = pct;
                if let Some(b) = host.status.battery.as_mut() {
                    b.percent = pct;
                }
                host.sync_status();
            }
            ControlEvent::Toggle("mic_active", active) => {
                host.status.microphone_active = active;
                host.sync_status();
            }
            ControlEvent::Action("post_notif") => {
                let _ = host.post_sample_notification();
            }
            ControlEvent::Action("clear_notif") => {
                host.clear_notifications();
            }
            _ => {}
        }
    }

    fn drain_actions(&mut self, host: &mut HostState) {
        host.shell.dismiss_banners_if_suppressed();
    }

    fn handle_key(&mut self, event: &PreviewKeyEvent, mods: KeyMods, host: &mut HostState) -> bool {
        if !mods.has(KeyMods::ALT) {
            return false;
        }
        let raw = event.keysym.raw();
        if raw == Keysym::d.raw() || raw == Keysym::D.raw() {
            host.shell
                .with_component_events::<Dial, _>(Dial::toggle_dial);
            host.shell.dismiss_banners_if_suppressed();
            host.dirty = true;
            return true;
        }
        if raw == Keysym::e.raw() || raw == Keysym::E.raw() {
            host.shell
                .with_component_events::<Dial, _>(Dial::toggle_echo);
            host.shell.dismiss_banners_if_suppressed();
            host.dirty = true;
            return true;
        }
        if raw == Keysym::n.raw() || raw == Keysym::N.raw() {
            let _ = host.post_sample_notification();
            return true;
        }
        if raw == Keysym::b.raw() || raw == Keysym::B.raw() {
            if let Some(battery) = host.status.battery.as_mut() {
                battery.charging = !battery.charging;
            }
            host.sync_status();
            return true;
        }
        false
    }
}

fn main() -> ExitCode {
    let mut app = DialPreview::default();
    match parse_cli(META, std::env::args().skip(1), |flag, rest| {
        app.parse_flag(flag, rest)
    }) {
        CliAction::Run(common) => run_preview(app, common),
        CliAction::ExitSuccess => ExitCode::SUCCESS,
        CliAction::ExitFailure(msg) => {
            eprintln!("dial-preview: {msg}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_component_flags_and_rejects_invalid_values() {
        let mut app = DialPreview::default();
        let action = parse_cli(
            META,
            [
                "--tab",
                "echo",
                "--wifi",
                "off",
                "--bt",
                "off",
                "--discharging",
                "--battery",
                "42",
                "--dnd",
            ]
            .into_iter()
            .map(String::from),
            |f, r| app.parse_flag(f, r),
        );
        assert!(matches!(action, CliAction::Run(_)));
        assert_eq!(app.tab, Tab::Echo);
        assert!(!app.wifi);
        assert!(!app.bluetooth);
        assert!(!app.charging);
        assert_eq!(app.battery, 42);
        assert!(app.dnd);

        let mut bad = DialPreview::default();
        assert!(matches!(
            parse_cli(
                META,
                ["--tab", "invalid"].into_iter().map(String::from),
                |f, r| bad.parse_flag(f, r)
            ),
            CliAction::ExitFailure(_)
        ));
    }

    #[test]
    fn headless_mount_renders_dial_surface() {
        let mut app = DialPreview::default();
        let mut host = HostState::new(true, 1.0).unwrap();
        host.reduced_motion = true;
        host.sync_design();
        app.mount(&mut host);
        let input = tessera_shell::Input::new((480.0, 760.0), 0.016);
        host.shell.prepare_frame(&input);
        assert!(host.shell.requires_composition());
    }
}
