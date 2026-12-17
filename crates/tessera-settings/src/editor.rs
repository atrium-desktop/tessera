//! UI-side draft. Only the preview worker owns the live model and its files.
use crate::kit::{self, ControlState, Kit, Panel, SliderSpec};
use optics_ui::{Frame, TextBuf};
use tessera_avatar::persona::{
    MotionInfo, MotionKind, VrmCamera,
    portrait::{Binding, Presentation},
};
use tessera_i18n::Message;

pub(crate) enum Command {
    Select(usize),
    Import(Option<MotionKind>, Option<String>),
    Play(String),
    Save,
    Cancel,
}

pub(crate) struct Editor {
    pub models: Vec<(String, bool)>,
    pub selected: usize,
    pub clips: Vec<MotionInfo>,
    pub settings: Presentation,
    pub busy: bool,
    pub playing: bool,
    pub error: bool,
    pub ready: bool,
    section: usize,
    clip: usize,
    path: TextBuf,
    manual: bool,
}

impl Editor {
    pub fn new(playing: bool) -> Self {
        Self {
            models: Vec::new(),
            selected: 0,
            clips: Vec::new(),
            settings: Presentation::default(),
            busy: true,
            playing,
            error: false,
            ready: false,
            section: 0,
            clip: 0,
            path: TextBuf::new(4096, ""),
            manual: false,
        }
    }

    pub fn imported(&mut self) {
        self.clip = 0;
        self.path = TextBuf::new(4096, "");
        self.manual = false;
    }

    pub fn render(&mut self, f: &mut Frame, k: &Kit) {
        use Message::*;
        let i = k.i18n();
        let mut cmd = None;
        let disabled = self.busy || !self.ready;
        let node = k.group(f, "avatar-editor", Some(i.text(AvatarEdit)), None, |g| {
            let (node, _) = g.canvas(AvatarEdit, g.inner_width().min(212.));
            if self.busy {
                g.note(None, i.text(AccountLoading));
            }
            if self.error {
                g.note(Some(kit::Tone::Warning), i.text(AvatarError));
                self.manual = true;
            }
            if self.ready {
                g.segmented(
                    "avatar-section",
                    i.text(AccountVrm),
                    None,
                    &mut self.section,
                    &[
                        i.text(AvatarView),
                        i.text(AvatarActions),
                        i.text(AvatarModel),
                    ],
                );
            }
            g.custom(|f, k| {
                f.row()
                    .with_opts(&optics_ui::LayoutOpts {
                        gap: kit::metrics().space_sm,
                        ..Default::default()
                    })
                    .show(|f| {
                        if kit::button(f, k, i.text(AvatarCancel), false, false) {
                            cmd = Some(Command::Cancel);
                        }
                        if kit::button(f, k, i.text(AvatarSave), true, disabled) {
                            cmd = Some(Command::Save);
                        }
                    });
            });
            node
        });
        if self.ready && self.section == 0 {
            k.group(f, "avatar-camera", Some(i.text(AvatarView)), None, |g| {
                if g.row(
                    i.text(AvatarView),
                    Some(i.text(AvatarHint)),
                    true,
                    k.scaled(152.),
                    |f, k| kit::button(f, k, i.text(AvatarReset), false, disabled),
                ) {
                    self.settings.camera = VrmCamera::default();
                }
                let c = &mut self.settings.camera;
                g.custom(|f, k| {
                    f.row()
                        .with_opts(&optics_ui::LayoutOpts {
                            gap: kit::metrics().space_sm,
                            ..Default::default()
                        })
                        .show(|f| {
                            for (label, ratio) in
                                [(AvatarHead, 0.25), (AvatarBust, 0.56), (AvatarFull, 1.14)]
                            {
                                if kit::button(f, k, i.text(label), false, self.busy) {
                                    *c = VrmCamera::new(28., ratio, 0.48, 0.);
                                }
                            }
                        });
                });
                for (id, label, value, range) in [
                    (
                        "height",
                        AvatarZoom,
                        &mut c.visible_height_ratio,
                        (0.12, 1.5),
                    ),
                    ("yaw", AvatarYaw, &mut c.yaw, (-180., 180.)),
                    ("pitch", AvatarPitch, &mut c.pitch, (-75., 75.)),
                ] {
                    let text = if label == AvatarZoom {
                        format!("{:.0}%", *value * 100.)
                    } else {
                        format!("{:.0}°", *value)
                    };
                    g.slider(
                        &SliderSpec {
                            id,
                            title: i.text(label),
                            value_text: &text,
                            range,
                            ends: None,
                            state: ControlState::enabled_if(!self.busy),
                        },
                        value,
                    );
                }
            });
        } else if self.ready && self.section == 1 {
            k.group(
                f,
                "avatar-bindings",
                Some(i.text(AvatarActions)),
                None,
                |g| {
                    if !self.clips.is_empty() {
                        let clips: Vec<_> = self.clips.iter().map(|m| m.name.as_str()).collect();
                        self.clip = self.clip.min(clips.len() - 1);
                        if g.choice(
                            "preview-clip",
                            i.text(AvatarPreview),
                            None,
                            &mut self.clip,
                            &clips,
                            !self.busy,
                        ) {
                            self.playing = true;
                            cmd = Some(Command::Play(clips[self.clip].into()));
                        }
                        g.custom(|f, k| {
                            f.row()
                                .with_opts(&optics_ui::LayoutOpts {
                                    gap: kit::metrics().space_sm,
                                    ..Default::default()
                                })
                                .show(|f| {
                                    if kit::button(
                                        f,
                                        k,
                                        i.text(if self.playing {
                                            AvatarPause
                                        } else {
                                            AvatarPlay
                                        }),
                                        false,
                                        self.busy,
                                    ) {
                                        self.playing = !self.playing;
                                    }
                                    if kit::button(f, k, i.text(AvatarReplay), false, self.busy) {
                                        self.playing = true;
                                        cmd = Some(Command::Play(clips[self.clip].into()));
                                    }
                                });
                        });
                    }
                    for (id, label, role, binding) in [
                        (
                            "idle",
                            AvatarIdle,
                            MotionKind::Idle,
                            &mut self.settings.idle,
                        ),
                        (
                            "lock",
                            AvatarLock,
                            MotionKind::Action,
                            &mut self.settings.lock,
                        ),
                        (
                            "controls",
                            ControlCenter,
                            MotionKind::Action,
                            &mut self.settings.controls,
                        ),
                    ] {
                        let mut options = vec![i.text(Automatic), i.text(Off)];
                        options.extend(
                            self.clips
                                .iter()
                                .filter(|c| c.kind == role)
                                .map(|c| c.name.as_str()),
                        );
                        let mut selected = match binding {
                            Binding::Automatic => 0,
                            Binding::Off => 1,
                            Binding::Clip(name) => options[2..]
                                .iter()
                                .position(|n| *n == name)
                                .map_or(0, |n| n + 2),
                        };
                        if g.choice(id, i.text(label), None, &mut selected, &options, !self.busy) {
                            *binding = match selected {
                                0 => Binding::Automatic,
                                1 => Binding::Off,
                                n => {
                                    let name = options[n];
                                    self.playing = true;
                                    self.clip = self
                                        .clips
                                        .iter()
                                        .position(|c| c.name == name)
                                        .unwrap_or_default();
                                    cmd = Some(Command::Play(name.into()));
                                    Binding::Clip(name.into())
                                }
                            };
                        }
                    }
                },
            );
        } else {
            k.group(f, "avatar-files", Some(i.text(AvatarModel)), None, |g| {
                if !self.models.is_empty() {
                    let names: Vec<_> = self
                        .models
                        .iter()
                        .map(|(name, saved)| {
                            if *saved {
                                format!("{} · {}", name, i.text(AvatarSaved))
                            } else {
                                name.clone()
                            }
                        })
                        .collect();
                    let labels: Vec<_> = names.iter().map(String::as_str).collect();
                    let mut choice = self.selected;
                    if g.choice(
                        "model",
                        i.text(AvatarModel),
                        Some(i.text(AvatarSelectHint)),
                        &mut choice,
                        &labels,
                        !self.busy,
                    ) {
                        cmd = Some(Command::Select(choice))
                    }
                }

                if self.manual {
                    g.field(
                        "asset-path",
                        i.text(AvatarPath),
                        Some(i.text(AvatarFileHint)),
                        &mut self.path,
                        Some("/…/avatar.vrm"),
                    );
                }
                for (label, kind) in [
                    (AvatarImport, None),
                    (AvatarImportIdle, Some(MotionKind::Idle)),
                    (AvatarImportAction, Some(MotionKind::Action)),
                ] {
                    if g.custom(|f, k| {
                        kit::button(
                            f,
                            k,
                            i.text(label),
                            false,
                            self.busy || (!self.ready && kind.is_some()),
                        )
                    }) {
                        let input = self.path.as_str();
                        let path = input.trim();
                        cmd = Some(Command::Import(
                            kind,
                            (!path.is_empty()).then(|| path.into()),
                        ));
                    }
                }
            });
        }
        k.panel.set(Some((node, Panel::Editor(cmd))));
    }
}

#[cfg(test)]
#[test]
fn editor_controls_have_unique_ids_and_escape_discards_draft() {
    use crate::SettingsHost;
    use optics_ui::{Input, Ui};
    use tessera_i18n::Localizer;
    for locale in ["en-US", "zh-CN"] {
        let i = Localizer::new(locale);
        for size in [(1080., 760.), (480., 640.)] {
            let mut host = SettingsHost::new(Some("users"));
            let mut ui = Ui::headless().unwrap();
            let mut e = Editor::new(false);
            e.ready = true;
            e.busy = false;
            e.models = vec![("example".into(), false), ("example".into(), true)];
            e.clips = vec![MotionInfo {
                name: "wave".into(),
                kind: MotionKind::Action,
                duration_seconds: 2.,
            }];
            host.editor = Some(e.into());
            for section in 0..3 {
                host.editor.as_mut().unwrap().get_mut().section = section;
                let input = Input::new(size, 0.016);
                ui.frame(&input, |f| host.render(f, size, &i));
                assert!(matches!(host.panel, Some((_, Panel::Editor(None)))));
                assert_eq!(
                    ui.stats().duplicate_count,
                    0,
                    "duplicate identity on editor tab {section}"
                );
            }
            assert!(host.escape());
            assert!(host.editor.is_none());
            assert!(host.take_outbox().is_empty());
        }
    }
}
