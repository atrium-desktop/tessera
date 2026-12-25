//! Standalone interactive Wayland & offline PNG preview for trusted
//! compositor consent prompts: ConfirmPrompt, CapabilityPrompt, SecretPrompt,
//! and AppPicker (ADR-0278, ADR-0349).

use std::process::ExitCode;

use tessera_shell_compositor::{
    AppPickParams, AppPicker, CapabilityFamily, CapabilityGroup, CapabilityPickParams,
    CapabilityPrompt, ConfirmPickParams, ConfirmPickStyle, ConfirmPrompt, SecretPrompt,
    SecretPromptParams,
};
use tessera_shell_preview::{
    CliAction, Control, ControlEvent, ExtraFlagOutcome, HostState, KeyMods, Keysym, PreviewApp,
    PreviewKeyEvent, PreviewMeta, parse_cli, run_preview,
};

const META: PreviewMeta = PreviewMeta {
    example: "prompts-preview",
    package: "tessera-shell-compositor",
    app_id: "dev.tessera.PromptsPreview",
    title: "Tessera Trusted Prompts Preview",
    summary: "Standalone preview of Confirm, Grant, Desktop, Capability, Secret, and AppPicker prompts",
    default_size: (620, 540),
    extra_help: "\
COMPONENT OPTIONS:
  --kind <KIND>          Prompt kind: confirm | grant | desktop | capability |
                         secret | app-picker (default: confirm)

COMPONENT SHORTCUTS:
  Alt+1..Alt+6           Switch between Confirm / Grant / Desktop / Capability / Secret / AppPicker
  Alt+R                  Reopen the active prompt after dismissing",
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PromptKind {
    Confirm,
    Grant,
    Desktop,
    Capability,
    Secret,
    AppPicker,
}

#[derive(Debug, Clone)]
struct PromptsPreview {
    kind: PromptKind,
}

impl Default for PromptsPreview {
    fn default() -> Self {
        Self {
            kind: PromptKind::Confirm,
        }
    }
}

impl PromptsPreview {
    fn parse_flag(
        &mut self,
        flag: &str,
        rest: &mut dyn Iterator<Item = String>,
    ) -> ExtraFlagOutcome {
        match flag {
            "--kind" => match rest.next().as_deref() {
                Some("confirm") => {
                    self.kind = PromptKind::Confirm;
                    ExtraFlagOutcome::Handled
                }
                Some("grant") => {
                    self.kind = PromptKind::Grant;
                    ExtraFlagOutcome::Handled
                }
                Some("desktop") => {
                    self.kind = PromptKind::Desktop;
                    ExtraFlagOutcome::Handled
                }
                Some("capability") => {
                    self.kind = PromptKind::Capability;
                    ExtraFlagOutcome::Handled
                }
                Some("secret") => {
                    self.kind = PromptKind::Secret;
                    ExtraFlagOutcome::Handled
                }
                Some("app-picker") => {
                    self.kind = PromptKind::AppPicker;
                    ExtraFlagOutcome::Handled
                }
                Some(other) => ExtraFlagOutcome::Error(format!(
                    "unknown --kind '{other}' (expected confirm|grant|desktop|capability|secret|app-picker)"
                )),
                None => ExtraFlagOutcome::Error("--kind requires a value".into()),
            },
            _ => ExtraFlagOutcome::Unhandled,
        }
    }

    fn clear_all(host: &mut HostState) {
        host.shell
            .with_component_mut::<ConfirmPrompt, _>(ConfirmPrompt::force_cancel);
        host.shell
            .with_component_mut::<CapabilityPrompt, _>(CapabilityPrompt::force_cancel);
        host.shell
            .with_component_mut::<SecretPrompt, _>(SecretPrompt::force_cancel);
        host.shell
            .with_component_mut::<AppPicker, _>(AppPicker::force_cancel);
    }

    fn open_kind(&self, host: &mut HostState) {
        Self::clear_all(host);
        match self.kind {
            PromptKind::Confirm => {
                host.shell.with_component_mut::<ConfirmPrompt, _>(|prompt| {
                    prompt.start(ConfirmPickParams {
                        title: "Share Screen with Studio Meet".into(),
                        body: "Allow Studio Meet to capture display eDP-1 (2560x1600)?".into(),
                        accept_label: Some("Share".into()),
                        remember_label: Some("Remember this choice for this session".into()),
                        style: ConfirmPickStyle::YesNo,
                    });
                });
            }
            PromptKind::Grant => {
                host.shell
                    .with_component_mut::<ConfirmPrompt, _>(|prompt| {
                        prompt.start(ConfirmPickParams {
                            title: "Allow Agent Action".into(),
                            body: "Close focused window?\n\nAllow once: just this time.\nAlways: remembered for this agent.".into(),
                            accept_label: None,
                            remember_label: None,
                            style: ConfirmPickStyle::Grant,
                        });
                    });
            }
            PromptKind::Desktop => {
                host.shell.with_component_mut::<ConfirmPrompt, _>(|prompt| {
                    prompt.start(ConfirmPickParams {
                        title: "Allow Remote Desktop Input".into(),
                        body: "Grant full keyboard and pointer input to Remote Desktop?".into(),
                        accept_label: Some("Allow".into()),
                        remember_label: None,
                        style: ConfirmPickStyle::Desktop,
                    });
                });
            }
            PromptKind::Capability => {
                host.shell
                    .with_component_mut::<CapabilityPrompt, _>(|prompt| {
                        prompt.start(CapabilityPickParams {
                            title: "Pair Coding Assistant".into(),
                            warning: Some(
                                "Capabilities marked with a shield require explicit review.".into(),
                            ),
                            families: vec![
                                CapabilityFamily {
                                    key: "windows".into(),
                                    label: "Windows & Workspaces".into(),
                                    members: vec![
                                        CapabilityGroup {
                                            key: "Focus".into(),
                                            label: "Focus & switch windows".into(),
                                            gated: false,
                                            enabled: true,
                                        },
                                        CapabilityGroup {
                                            key: "Close".into(),
                                            label: "Close windows".into(),
                                            gated: true,
                                            enabled: true,
                                        },
                                    ],
                                },
                                CapabilityFamily {
                                    key: "capture".into(),
                                    label: "Screen Observation".into(),
                                    members: vec![CapabilityGroup {
                                        key: "CaptureWindow".into(),
                                        label: "Capture window pixels".into(),
                                        gated: true,
                                        enabled: true,
                                    }],
                                },
                            ],
                        });
                    });
            }
            PromptKind::Secret => {
                host.shell.with_component_mut::<SecretPrompt, _>(|prompt| {
                    prompt.start(SecretPromptParams {
                        title: "Unlock Session Keyring".into(),
                        reason: Some(
                            "Enter your passphrase to authorize credential access.".into(),
                        ),
                    });
                });
            }
            PromptKind::AppPicker => {
                host.shell.with_component_mut::<AppPicker, _>(|picker| {
                    picker.start(AppPickParams {
                        choices: vec![
                            "org.tessera.Browser".into(),
                            "org.tessera.Code".into(),
                            "org.tessera.Files".into(),
                            "org.tessera.Terminal".into(),
                        ],
                        subject: Some("Open link with application".into()),
                        last_choice: Some("org.tessera.Browser".into()),
                    });
                });
            }
        }
        host.dirty = true;
    }
}

impl PreviewApp for PromptsPreview {
    fn meta(&self) -> PreviewMeta {
        META
    }

    fn mount(&mut self, host: &mut HostState) {
        host.shell.add(Box::new(ConfirmPrompt::new()));
        host.shell.add(Box::new(CapabilityPrompt::new()));
        host.shell.add(Box::new(SecretPrompt::new()));
        host.shell.add(Box::new(AppPicker::new()));
        self.open_kind(host);
    }

    fn reopen(&mut self, host: &mut HostState) {
        self.open_kind(host);
    }

    fn controls(&self, _host: &HostState) -> Vec<Control> {
        let selected = match self.kind {
            PromptKind::Confirm => "confirm",
            PromptKind::Grant => "grant",
            PromptKind::Desktop => "desktop",
            PromptKind::Capability => "capability",
            PromptKind::Secret => "secret",
            PromptKind::AppPicker => "app-picker",
        };
        vec![
            Control::Section("Trusted Prompts"),
            Control::Choice {
                id: "kind",
                label: "Prompt Kind",
                options: &[
                    ("confirm", "Confirm"),
                    ("grant", "Grant"),
                    ("desktop", "Desktop"),
                    ("capability", "Caps"),
                    ("secret", "Secret"),
                    ("app-picker", "Apps"),
                ],
                selected,
            },
            Control::Action {
                id: "reopen",
                label: "Reopen Active Prompt",
                accent: true,
            },
        ]
    }

    fn apply_control(&mut self, event: ControlEvent, host: &mut HostState) {
        match event {
            ControlEvent::Choice("kind", val) => {
                self.kind = match val {
                    "grant" => PromptKind::Grant,
                    "desktop" => PromptKind::Desktop,
                    "capability" => PromptKind::Capability,
                    "secret" => PromptKind::Secret,
                    "app-picker" => PromptKind::AppPicker,
                    _ => PromptKind::Confirm,
                };
                self.open_kind(host);
            }
            ControlEvent::Action("reopen") => self.open_kind(host),
            _ => {}
        }
    }

    fn drain_actions(&mut self, host: &mut HostState) {
        if let Some(ans) = host
            .shell
            .component_mut::<ConfirmPrompt>()
            .and_then(ConfirmPrompt::take_answered)
        {
            eprintln!("prompts-preview: confirm answered: {ans:?}");
        }
        if let Some(ans) = host
            .shell
            .component_mut::<CapabilityPrompt>()
            .and_then(CapabilityPrompt::take_answered)
        {
            eprintln!("prompts-preview: capability answered: {ans:?}");
        }
        if let Some(prompt) = host.shell.component_mut::<SecretPrompt>() {
            if prompt.take_confirmed().is_some() {
                eprintln!("prompts-preview: secret confirmed (redacted)");
            }
            if prompt.take_cancelled() {
                eprintln!("prompts-preview: secret cancelled");
            }
        }
        if let Some(picker) = host.shell.component_mut::<AppPicker>() {
            if let Some(id) = picker.take_confirmed() {
                eprintln!("prompts-preview: app picked: {id}");
            }
            if picker.take_cancelled() {
                eprintln!("prompts-preview: app pick cancelled");
            }
        }
    }

    fn handle_key(&mut self, event: &PreviewKeyEvent, mods: KeyMods, host: &mut HostState) -> bool {
        if !mods.has(KeyMods::ALT) {
            return false;
        }
        let raw = event.keysym.raw();
        let next = if raw == Keysym::_1.raw() {
            Some(PromptKind::Confirm)
        } else if raw == Keysym::_2.raw() {
            Some(PromptKind::Grant)
        } else if raw == Keysym::_3.raw() {
            Some(PromptKind::Desktop)
        } else if raw == Keysym::_4.raw() {
            Some(PromptKind::Capability)
        } else if raw == Keysym::_5.raw() {
            Some(PromptKind::Secret)
        } else if raw == Keysym::_6.raw() {
            Some(PromptKind::AppPicker)
        } else {
            None
        };
        if let Some(kind) = next {
            self.kind = kind;
            self.open_kind(host);
            return true;
        }
        if raw == Keysym::r.raw() || raw == Keysym::R.raw() {
            self.open_kind(host);
            return true;
        }
        false
    }
}

fn main() -> ExitCode {
    let mut app = PromptsPreview::default();
    match parse_cli(META, std::env::args().skip(1), |flag, rest| {
        app.parse_flag(flag, rest)
    }) {
        CliAction::Run(common) => run_preview(app, common),
        CliAction::ExitSuccess => ExitCode::SUCCESS,
        CliAction::ExitFailure(msg) => {
            eprintln!("prompts-preview: {msg}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_prompt_kinds_and_rejects_unknown() {
        for (raw, expected) in [
            ("confirm", PromptKind::Confirm),
            ("grant", PromptKind::Grant),
            ("desktop", PromptKind::Desktop),
            ("capability", PromptKind::Capability),
            ("secret", PromptKind::Secret),
            ("app-picker", PromptKind::AppPicker),
        ] {
            let mut app = PromptsPreview::default();
            let action = parse_cli(
                META,
                ["--kind", raw].into_iter().map(String::from),
                |f, r| app.parse_flag(f, r),
            );
            assert!(matches!(action, CliAction::Run(_)));
            assert_eq!(app.kind, expected);
        }

        let mut bad = PromptsPreview::default();
        assert!(matches!(
            parse_cli(
                META,
                ["--kind", "unknown"].into_iter().map(String::from),
                |f, r| bad.parse_flag(f, r)
            ),
            CliAction::ExitFailure(_)
        ));
    }

    #[test]
    fn headless_mount_renders_every_prompt_kind() {
        for kind in [
            PromptKind::Confirm,
            PromptKind::Grant,
            PromptKind::Desktop,
            PromptKind::Capability,
            PromptKind::Secret,
            PromptKind::AppPicker,
        ] {
            let mut app = PromptsPreview { kind };
            let mut host = HostState::new(true, 1.0).unwrap();
            host.reduced_motion = true;
            host.sync_design();
            app.mount(&mut host);
            let input = tessera_shell::Input::new((720.0, 520.0), 0.016);
            host.shell.prepare_frame(&input);
            assert!(host.shell.requires_composition(), "{kind:?}");
        }
    }
}
