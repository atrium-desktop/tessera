//! Standalone interactive Wayland & offline PNG preview for the Reel
//! Super+Tab window preview strip (ADR-0278, ADR-0349).

use std::process::ExitCode;

use tessera_desktop::window::{Window, WindowId};
use tessera_primitives::Rect;
use tessera_shell_compositor::Reel;
use tessera_shell_preview::{
    CliAction, Control, ControlEvent, ExtraFlagOutcome, HostState, KeyMods, Keysym, PreviewApp,
    PreviewKeyEvent, PreviewMeta, parse_cli, run_preview,
};

const META: PreviewMeta = PreviewMeta {
    example: "reel-preview",
    package: "tessera-shell-compositor",
    app_id: "dev.tessera.ReelPreview",
    title: "Tessera Reel Preview",
    summary: "Standalone interactive preview of the Reel Super+Tab window switcher chrome",
    default_size: (960, 380),
    extra_help: "\
COMPONENT OPTIONS:
  --windows <N>          Number of mock windows (1..=12, default: 5; <=4 Fixed, >=5 Carousel)

COMPONENT SHORTCUTS:
  Tab / Right            Select next window
  Left                   Select previous window
  R                      Reopen Reel after dismissing",
};

#[derive(Debug, Clone)]
struct ReelPreview {
    window_count: usize,
    selected_idx: usize,
}

impl Default for ReelPreview {
    fn default() -> Self {
        Self {
            window_count: 5,
            selected_idx: 0,
        }
    }
}

impl ReelPreview {
    fn parse_flag(
        &mut self,
        flag: &str,
        rest: &mut dyn Iterator<Item = String>,
    ) -> ExtraFlagOutcome {
        match flag {
            "--windows" => match rest.next().and_then(|v| v.parse::<usize>().ok()) {
                Some(n) if (1..=12).contains(&n) => {
                    self.window_count = n;
                    ExtraFlagOutcome::Handled
                }
                _ => ExtraFlagOutcome::Error("--windows requires an integer in 1..=12".into()),
            },
            _ => ExtraFlagOutcome::Unhandled,
        }
    }

    fn build_windows(count: usize) -> Vec<Window> {
        const TITLES: &[(&str, &str)] = &[
            ("org.tessera.Terminal", "zsh — ~/projects/tessera"),
            ("org.tessera.Browser", "Tessera Architecture — Browser"),
            ("org.tessera.Code", "reel.rs — Code"),
            ("org.tessera.Files", "Downloads — Files"),
            ("org.tessera.Music", "Studio Session — Music"),
            ("com.hihusky.Tessera.Settings", "Display — Settings"),
        ];
        (0..count)
            .map(|idx| {
                let (app_id, title) = TITLES[idx % TITLES.len()];
                let mut w = Window::new(WindowId((idx + 1) as u64));
                w.app_id = Some(app_id.to_string());
                w.title = Some(format!("{title} #{}", idx + 1));
                w
            })
            .collect()
    }
}

impl PreviewApp for ReelPreview {
    fn meta(&self) -> PreviewMeta {
        META
    }

    fn mount(&mut self, host: &mut HostState) {
        host.windows = Self::build_windows(self.window_count);
        host.sync_windows();
        host.shell.add(Box::new(Reel::new()));
        host.shell.with_component_mut::<Reel, _>(Reel::start);
    }

    fn reopen(&mut self, host: &mut HostState) {
        host.shell.with_component_mut::<Reel, _>(Reel::start);
    }

    fn controls(&self, host: &HostState) -> Vec<Control> {
        let open = host.shell.component::<Reel>().is_some_and(Reel::is_active);
        vec![
            Control::Section("Reel Switcher"),
            Control::Action {
                id: "next",
                label: "Next Window (Tab)",
                accent: true,
            },
            Control::Action {
                id: "prev",
                label: "Previous Window",
                accent: false,
            },
            Control::Stepper {
                id: "windows",
                label: "Windows",
                value: self.window_count as i32,
                min: 1,
                max: 12,
                step: 1,
                unit: "",
            },
            Control::Action {
                id: "toggle",
                label: if open { "Release / Close" } else { "Open Reel" },
                accent: false,
            },
        ]
    }

    fn apply_control(&mut self, event: ControlEvent, host: &mut HostState) {
        let count = host.windows.len().max(1);
        match event {
            ControlEvent::Action("next") => {
                self.selected_idx = (self.selected_idx + 1) % count;
            }
            ControlEvent::Action("prev") => {
                self.selected_idx = (self.selected_idx + count - 1) % count;
            }
            ControlEvent::Stepper("windows", n) => {
                self.window_count = n.clamp(1, 12) as usize;
                self.selected_idx %= self.window_count;
                host.windows = Self::build_windows(self.window_count);
                host.sync_windows();
                host.shell.with_component_mut::<Reel, _>(Reel::finish);
                host.shell.with_component_mut::<Reel, _>(Reel::start);
            }
            ControlEvent::Action("toggle") => {
                if host.shell.component::<Reel>().is_some_and(Reel::is_active) {
                    host.shell.with_component_mut::<Reel, _>(Reel::finish);
                } else {
                    host.shell.with_component_mut::<Reel, _>(Reel::start);
                }
            }
            _ => {}
        }
    }

    fn before_frame(&mut self, host: &mut HostState, input: &tessera_shell::Input) {
        let (w, h) = input.display_size();
        let display = Rect::new(0, 0, w.max(1.0) as i32, h.max(1.0) as i32);
        let order: Vec<WindowId> = host.windows.iter().map(|win| win.id).collect();
        let selected = order.get(self.selected_idx % order.len().max(1)).copied();
        let windows = host.windows.clone();
        if let Some(reel) = host.shell.component_mut::<Reel>() {
            let _ = reel.prepare(input, display, &windows, &order, selected);
        }
    }

    fn drain_actions(&mut self, host: &mut HostState) {
        if let Some(reel) = host.shell.component_mut::<Reel>() {
            if let Some(win) = reel.take_pick() {
                eprintln!("reel-preview: picked window {win:?}");
            }
            if reel.take_cancel() {
                eprintln!("reel-preview: cancelled");
            }
        }
    }

    fn handle_key(&mut self, event: &PreviewKeyEvent, mods: KeyMods, host: &mut HostState) -> bool {
        if mods.has(KeyMods::CTRL) || mods.has(KeyMods::ALT) {
            return false;
        }
        let raw = event.keysym.raw();
        let count = host.windows.len().max(1);
        if raw == Keysym::Tab.raw() || raw == Keysym::Right.raw() {
            self.selected_idx = (self.selected_idx + 1) % count;
            host.dirty = true;
            return true;
        }
        if raw == Keysym::Left.raw() {
            self.selected_idx = (self.selected_idx + count - 1) % count;
            host.dirty = true;
            return true;
        }
        if raw == Keysym::r.raw() || raw == Keysym::R.raw() {
            host.shell.with_component_mut::<Reel, _>(Reel::start);
            host.dirty = true;
            return true;
        }
        false
    }
}

fn main() -> ExitCode {
    let mut app = ReelPreview::default();
    match parse_cli(META, std::env::args().skip(1), |flag, rest| {
        app.parse_flag(flag, rest)
    }) {
        CliAction::Run(common) => run_preview(app, common),
        CliAction::ExitSuccess => ExitCode::SUCCESS,
        CliAction::ExitFailure(msg) => {
            eprintln!("reel-preview: {msg}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_window_count_flag() {
        let mut app = ReelPreview::default();
        let action = parse_cli(
            META,
            ["--windows", "3"].into_iter().map(String::from),
            |f, r| app.parse_flag(f, r),
        );
        assert!(matches!(action, CliAction::Run(_)));
        assert_eq!(app.window_count, 3);
    }

    #[test]
    fn headless_mount_and_prepare_renders_reel() {
        let mut app = ReelPreview::default();
        let mut host = HostState::new(true, 1.0).unwrap();
        host.reduced_motion = true;
        host.sync_design();
        app.mount(&mut host);
        let input = tessera_shell::Input::new((1280.0, 480.0), 0.016);
        app.before_frame(&mut host, &input);
        host.shell.prepare_frame(&input);
        assert!(host.shell.requires_composition());
    }
}
