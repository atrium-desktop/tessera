//! Standalone interactive Wayland & offline PNG preview for the Aperture
//! screenshot region selector and pixel loupe (ADR-0278, ADR-0349).

use std::process::ExitCode;

use tessera_shell_compositor::{Aperture, PickerMode};
use tessera_shell_preview::{
    CliAction, Control, ControlEvent, ExtraFlagOutcome, HostState, KeyMods, Keysym, PreviewApp,
    PreviewKeyEvent, PreviewMeta, parse_cli, run_preview,
};

const META: PreviewMeta = PreviewMeta {
    example: "aperture-preview",
    package: "tessera-shell-compositor",
    app_id: "dev.tessera.AperturePreview",
    title: "Tessera Aperture Preview",
    summary: "Standalone interactive preview of Aperture region selection and pixel loupe",
    default_size: (960, 640),
    extra_help: "\
COMPONENT OPTIONS:
  --mode region|pixel    Picker mode (default: region)

COMPONENT SHORTCUTS:
  Alt+1                  Region selection mode
  Alt+2                  Pixel loupe mode
  Alt+R                  Restart Aperture after confirming or cancelling",
};

#[derive(Debug, Clone)]
struct AperturePreview {
    mode: PickerMode,
}

impl Default for AperturePreview {
    fn default() -> Self {
        Self {
            mode: PickerMode::Region,
        }
    }
}

impl AperturePreview {
    fn parse_flag(
        &mut self,
        flag: &str,
        rest: &mut dyn Iterator<Item = String>,
    ) -> ExtraFlagOutcome {
        match flag {
            "--mode" => match rest.next().as_deref() {
                Some("region") => {
                    self.mode = PickerMode::Region;
                    ExtraFlagOutcome::Handled
                }
                Some("pixel") => {
                    self.mode = PickerMode::Pixel;
                    ExtraFlagOutcome::Handled
                }
                Some(other) => ExtraFlagOutcome::Error(format!(
                    "unknown --mode '{other}' (expected region|pixel)"
                )),
                None => ExtraFlagOutcome::Error("--mode requires 'region' or 'pixel'".into()),
            },
            _ => ExtraFlagOutcome::Unhandled,
        }
    }

    fn activate(&self, host: &mut HostState) {
        let mode = self.mode;
        host.shell
            .with_component_mut::<Aperture, _>(|aperture| aperture.start_pick(mode));
        host.dirty = true;
    }
}

impl PreviewApp for AperturePreview {
    fn meta(&self) -> PreviewMeta {
        META
    }

    fn mount(&mut self, host: &mut HostState) {
        host.shell.add(Box::new(Aperture::new()));
        self.activate(host);
    }

    fn reopen(&mut self, host: &mut HostState) {
        self.activate(host);
    }

    fn controls(&self, host: &HostState) -> Vec<Control> {
        let active = host
            .shell
            .component::<Aperture>()
            .is_some_and(Aperture::is_active);
        let selected = if !active {
            "off"
        } else {
            match self.mode {
                PickerMode::Region => "region",
                PickerMode::Pixel => "pixel",
            }
        };
        vec![
            Control::Section("Aperture Capture"),
            Control::Choice {
                id: "mode",
                label: "Mode",
                options: &[("region", "Region"), ("pixel", "Pixel")],
                selected,
            },
            Control::Action {
                id: "restart",
                label: "Restart Picker",
                accent: !active,
            },
        ]
    }

    fn apply_control(&mut self, event: ControlEvent, host: &mut HostState) {
        match event {
            ControlEvent::Choice("mode", val) => {
                self.mode = match val {
                    "pixel" => PickerMode::Pixel,
                    _ => PickerMode::Region,
                };
                self.activate(host);
            }
            ControlEvent::Action("restart") => self.activate(host),
            _ => {}
        }
    }

    fn drain_actions(&mut self, host: &mut HostState) {
        if let Some(aperture) = host.shell.component_mut::<Aperture>() {
            if let Some(rect) = aperture.take_region() {
                eprintln!("aperture-preview: selected region {rect:?}");
            }
            if let Some(pt) = aperture.take_picked_point() {
                eprintln!("aperture-preview: picked pixel {pt:?}");
            }
            if aperture.take_pick_cancelled() {
                eprintln!("aperture-preview: cancelled");
            }
        }
    }

    fn handle_key(&mut self, event: &PreviewKeyEvent, mods: KeyMods, host: &mut HostState) -> bool {
        if !mods.has(KeyMods::ALT) {
            return false;
        }
        let raw = event.keysym.raw();
        if raw == Keysym::_1.raw() {
            self.mode = PickerMode::Region;
            self.activate(host);
            return true;
        }
        if raw == Keysym::_2.raw() {
            self.mode = PickerMode::Pixel;
            self.activate(host);
            return true;
        }
        if raw == Keysym::r.raw() || raw == Keysym::R.raw() {
            self.activate(host);
            return true;
        }
        false
    }
}

fn main() -> ExitCode {
    let mut app = AperturePreview::default();
    match parse_cli(META, std::env::args().skip(1), |flag, rest| {
        app.parse_flag(flag, rest)
    }) {
        CliAction::Run(common) => run_preview(app, common),
        CliAction::ExitSuccess => ExitCode::SUCCESS,
        CliAction::ExitFailure(msg) => {
            eprintln!("aperture-preview: {msg}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mode_flag() {
        let mut app = AperturePreview::default();
        let action = parse_cli(
            META,
            ["--mode", "pixel"].into_iter().map(String::from),
            |f, r| app.parse_flag(f, r),
        );
        assert!(matches!(action, CliAction::Run(_)));
        assert_eq!(app.mode, PickerMode::Pixel);
    }

    #[test]
    fn headless_mount_renders_both_modes() {
        for mode in [PickerMode::Region, PickerMode::Pixel] {
            let mut app = AperturePreview { mode };
            let mut host = HostState::new(true, 1.0).unwrap();
            host.reduced_motion = true;
            host.sync_design();
            app.mount(&mut host);
            let input = tessera_shell::Input::new((1280.0, 760.0), 0.016);
            host.shell.prepare_frame(&input);
            assert!(host.shell.requires_composition(), "{mode:?}");
        }
    }
}
