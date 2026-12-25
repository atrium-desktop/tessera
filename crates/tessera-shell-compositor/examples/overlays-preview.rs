//! Standalone interactive Wayland & offline PNG preview for compositor
//! overlay chrome surfaces: PrivacyIndicator, ControlledWindowGuard, HotZones,
//! and AgentFeedback (ADR-0278, ADR-0349).

use std::process::ExitCode;

use tessera_authority::interaction_domain::{InteractionDomainId, InteractionDomainModel};
use tessera_desktop::hot_zone::HotZonePolicy;
use tessera_desktop::window::{Window, WindowId};
use tessera_primitives::{Point, Size};
use tessera_shell_compositor::{
    AgentActivity, AgentFeedback, AgentInputKind, ControlledWindowGuard, HotZones, PrivacyIndicator,
};
use tessera_shell_preview::{
    CliAction, Control, ControlEvent, ExtraFlagOutcome, HostState, KeyMods, Keysym, PreviewApp,
    PreviewKeyEvent, PreviewMeta, parse_cli, run_preview,
};

const META: PreviewMeta = PreviewMeta {
    example: "overlays-preview",
    package: "tessera-shell-compositor",
    app_id: "dev.tessera.OverlaysPreview",
    title: "Tessera Compositor Overlays Preview",
    summary: "Standalone preview of PrivacyIndicator, ControlledWindowGuard, HotZones, and AgentFeedback",
    default_size: (680, 520),
    extra_help: "\
COMPONENT OPTIONS:
  --no-guard             Start without a guarded read-only window
  --no-mic               Start with microphone capture inactive
  --no-screen            Start with screen capture inactive
  --desktop-control      Start with AI desktop-control indicator active

COMPONENT SHORTCUTS:
  Alt+M                  Toggle microphone capture indicator
  Alt+S                  Toggle screen capture indicator
  Alt+D                  Toggle AI desktop-control chip
  Alt+G                  Toggle guarded read-only mirror window
  Alt+A                  Trigger simulated Agent click feedback",
};

#[derive(Debug, Clone)]
struct OverlaysPreview {
    mic_active: bool,
    screen_capture: bool,
    desktop_control: bool,
    show_guard: bool,
    agent_seq: u64,
}

impl Default for OverlaysPreview {
    fn default() -> Self {
        Self {
            mic_active: true,
            screen_capture: true,
            desktop_control: false,
            show_guard: true,
            agent_seq: 0,
        }
    }
}

impl OverlaysPreview {
    fn parse_flag(
        &mut self,
        flag: &str,
        _rest: &mut dyn Iterator<Item = String>,
    ) -> ExtraFlagOutcome {
        match flag {
            "--no-guard" => {
                self.show_guard = false;
                ExtraFlagOutcome::Handled
            }
            "--no-mic" => {
                self.mic_active = false;
                ExtraFlagOutcome::Handled
            }
            "--no-screen" => {
                self.screen_capture = false;
                ExtraFlagOutcome::Handled
            }
            "--desktop-control" => {
                self.desktop_control = true;
                ExtraFlagOutcome::Handled
            }
            _ => ExtraFlagOutcome::Unhandled,
        }
    }

    fn guarded_window() -> Window {
        let mut w = Window::new(WindowId(42));
        w.title = Some("Agent-Controlled Browser".into());
        w.app_id = Some("org.tessera.Browser".into());
        w.read_only = true;
        w.position = Point { x: 110, y: 120 };
        w.size = Size { w: 460, h: 280 };
        w
    }

    fn sync_state(&self, host: &mut HostState) {
        host.status.microphone_active = self.mic_active;
        host.status.capture_streams = u32::from(self.screen_capture);
        host.sync_status();
        host.shell.set_desktop_control(self.desktop_control);
        host.windows = if self.show_guard {
            vec![Self::guarded_window()]
        } else {
            Vec::new()
        };
        host.sync_windows();
    }

    fn simulate_agent_click(&mut self, host: &mut HostState) {
        if !self.show_guard {
            self.show_guard = true;
            self.sync_state(host);
        }
        self.agent_seq += 1;
        let offset = ((self.agent_seq % 4) as i32) * 32;
        let activity = AgentActivity {
            sequence: self.agent_seq,
            interaction_domain: InteractionDomainId(1),
            interaction_domain_label: "Coding Agent".into(),
            window: WindowId(42),
            position: Some(Point {
                x: 240 + offset,
                y: 230 + (offset / 2),
            }),
            kind: AgentInputKind::Click { button: 0x110 },
            cursor_shape: None,
        };
        host.shell
            .with_component_mut::<AgentFeedback, _>(|fb| fb.report_activity(&activity));
        host.dirty = true;
    }
}

impl PreviewApp for OverlaysPreview {
    fn meta(&self) -> PreviewMeta {
        META
    }

    fn mount(&mut self, host: &mut HostState) {
        host.shell.add(Box::new(ControlledWindowGuard::new()));
        host.shell
            .add(Box::new(HotZones::new(HotZonePolicy::default())));
        host.shell.add(Box::new(AgentFeedback::headless()));
        host.shell.add(Box::new(PrivacyIndicator::new()));
        host.shell
            .set_interaction_domains(InteractionDomainModel::new().snapshot());
        self.sync_state(host);
    }

    fn reopen(&mut self, host: &mut HostState) {
        self.mic_active = true;
        self.screen_capture = true;
        self.show_guard = true;
        self.sync_state(host);
    }

    fn controls(&self, _host: &HostState) -> Vec<Control> {
        vec![
            Control::Section("Privacy Indicator"),
            Control::Toggle {
                id: "mic",
                label: "Microphone Active",
                active: self.mic_active,
            },
            Control::Toggle {
                id: "screen",
                label: "Screen Capture",
                active: self.screen_capture,
            },
            Control::Toggle {
                id: "desktop_control",
                label: "AI Desktop Control",
                active: self.desktop_control,
            },
            Control::Section("Guarded Window & Agent"),
            Control::Toggle {
                id: "guard",
                label: "Read-Only Mirror Guard",
                active: self.show_guard,
            },
            Control::Action {
                id: "agent_click",
                label: "Simulate Agent Click",
                accent: false,
            },
        ]
    }

    fn apply_control(&mut self, event: ControlEvent, host: &mut HostState) {
        match event {
            ControlEvent::Toggle("mic", active) => {
                self.mic_active = active;
                self.sync_state(host);
            }
            ControlEvent::Toggle("screen", active) => {
                self.screen_capture = active;
                self.sync_state(host);
            }
            ControlEvent::Toggle("desktop_control", active) => {
                self.desktop_control = active;
                self.sync_state(host);
            }
            ControlEvent::Toggle("guard", active) => {
                self.show_guard = active;
                self.sync_state(host);
            }
            ControlEvent::Action("agent_click") => {
                self.simulate_agent_click(host);
            }
            _ => {}
        }
    }

    fn drain_actions(&mut self, host: &mut HostState) {
        if let Some(mv) = host
            .shell
            .component_mut::<ControlledWindowGuard>()
            .and_then(ControlledWindowGuard::take_mirror_move)
        {
            eprintln!("overlays-preview: mirror move requested: {mv:?}");
        }
        if let Some((place, target)) = host
            .shell
            .component_mut::<HotZones>()
            .and_then(HotZones::take_summon)
        {
            eprintln!("overlays-preview: hot zone summon: {place:?} -> {target:?}");
        }
    }

    fn handle_key(&mut self, event: &PreviewKeyEvent, mods: KeyMods, host: &mut HostState) -> bool {
        if !mods.has(KeyMods::ALT) {
            return false;
        }
        let raw = event.keysym.raw();
        if raw == Keysym::m.raw() || raw == Keysym::M.raw() {
            self.mic_active = !self.mic_active;
            self.sync_state(host);
            return true;
        }
        if raw == Keysym::s.raw() || raw == Keysym::S.raw() {
            self.screen_capture = !self.screen_capture;
            self.sync_state(host);
            return true;
        }
        if raw == Keysym::d.raw() || raw == Keysym::D.raw() {
            self.desktop_control = !self.desktop_control;
            self.sync_state(host);
            return true;
        }
        if raw == Keysym::g.raw() || raw == Keysym::G.raw() {
            self.show_guard = !self.show_guard;
            self.sync_state(host);
            return true;
        }
        if raw == Keysym::a.raw() || raw == Keysym::A.raw() {
            self.simulate_agent_click(host);
            return true;
        }
        false
    }
}

fn main() -> ExitCode {
    let mut app = OverlaysPreview::default();
    match parse_cli(META, std::env::args().skip(1), |flag, rest| {
        app.parse_flag(flag, rest)
    }) {
        CliAction::Run(common) => run_preview(app, common),
        CliAction::ExitSuccess => ExitCode::SUCCESS,
        CliAction::ExitFailure(msg) => {
            eprintln!("overlays-preview: {msg}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_overlay_flags() {
        let mut app = OverlaysPreview::default();
        let action = parse_cli(
            META,
            ["--no-guard", "--no-mic", "--desktop-control"]
                .into_iter()
                .map(String::from),
            |f, r| app.parse_flag(f, r),
        );
        assert!(matches!(action, CliAction::Run(_)));
        assert!(!app.show_guard);
        assert!(!app.mic_active);
        assert!(app.screen_capture);
        assert!(app.desktop_control);
    }

    #[test]
    fn headless_mount_renders_privacy_and_guard_overlays() {
        let mut app = OverlaysPreview::default();
        let mut host = HostState::new(true, 1.0).unwrap();
        host.reduced_motion = true;
        host.sync_design();
        app.mount(&mut host);
        let input = tessera_shell::Input::new((680.0, 520.0), 0.016);
        host.shell.prepare_frame(&input);
        assert!(host.shell.requires_composition());
    }
}
