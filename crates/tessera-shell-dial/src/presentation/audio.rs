//! Separate Sound and Microphone pages: which device playback goes to, and which microphone captures
//! (ADR-0215, ADR-0216).
//!
//! The sound server already picks sensible defaults — it moves to a headset when
//! one connects — but "sensible for me" is not "sensible right now". A user
//! demonstrating something to the room wants the built-in speakers while a
//! Bluetooth headset is still connected; a user on a call wants the headset
//! microphone even though the webcam's array has a higher priority. In both
//! cases the only way to say so is to name the device.
//!
//! Each page renders the server's own inventories verbatim
//! ([`SystemStatus::audio_outputs`], [`SystemStatus::audio_inputs`]): it never
//! enumerates hardware, guesses a transport, or remembers a preference. Every
//! row is one [`SystemAction::SetAudioOutput`] or
//! [`SystemAction::SetAudioInput`] naming the server's node name; the default
//! marker then moves where the *server* says it moved. A picked device that the
//! server refuses leaves the marker where it was, and the next snapshot shows
//! that — chrome does not optimistically claim the switch.
//!
//! The input half additionally carries a **capture indicator**: when any client
//! holds a live link from a microphone, that is reported here, in the page and
//! by the highlighted microphone icon on the main page. It is drawn from
//! [`SystemStatus::microphone_active`], an observation of the server's link
//! graph, so it is true for a browser tab or an agent session alike — chrome
//! never infers it from its own bookkeeping.

use super::detail::{
    DETAIL_BADGE_SIZE, DETAIL_HEADER_H, DETAIL_ROW_H, DETAIL_ROW_PAD_X, DETAIL_ROW_PADDING,
    DetailHeaderOpts, render_detail_header, render_leading_badge,
};
use super::*;
use tessera_design::icons::Glyph;
use tessera_desktop::system::{AudioDevice, AudioInputKind, AudioOutputKind};

const SECTION_GAP: f32 = 10.0;
const DEVICE_GAP: f32 = 8.0;
const EMPTY_NOTE_H: f32 = 44.0;
const PROFILE_HEADER_H: f32 = 20.0;
const PROFILE_SECTION_GAP: f32 = 6.0;

fn device_list_height(count: usize) -> f32 {
    count as f32 * DETAIL_ROW_H + count.saturating_sub(1) as f32 * DEVICE_GAP
}

fn profile_sections_height(devices: &[AudioDevice]) -> f32 {
    let mut total = 0.0;
    for device in devices {
        if device.profiles.is_empty() {
            continue;
        }
        total += SECTION_GAP
            + PROFILE_HEADER_H
            + PROFILE_SECTION_GAP
            + device_list_height(device.profiles.len());
    }
    total
}

impl Dial {
    /// Measure the same visible sections used by the audio column. The sheet
    /// owns outer padding and clamps this request to the available work area.
    pub(crate) fn audio_content_height(&self) -> f32 {
        self.audio_content_height_for(self.page == Page::Microphone)
    }

    pub(crate) fn audio_content_height_for(&self, input: bool) -> f32 {
        let status = &self.status;
        let (level, devices) = if input {
            (status.microphone_volume, status.audio_inputs.len())
        } else {
            (status.volume, status.audio_outputs.len())
        };
        let mut height = DETAIL_HEADER_H;
        if input && status.microphone_active {
            height += SECTION_GAP + CAPTURE_BANNER_H;
        }
        if level.is_some() {
            height += SECTION_GAP + FADER_H;
        }
        height
            + SECTION_GAP
            + if devices == 0 {
                EMPTY_NOTE_H
            } else {
                device_list_height(devices)
            }
            + if input {
                0.0
            } else {
                profile_sections_height(&status.audio_devices)
            }
    }

    pub(crate) fn render_audio_detail_view(
        &mut self,
        f: &mut Frame,
        input: bool,
        area: Rect,
        i18n: &Localizer,
        out: &mut ChromeEvents,
    ) {
        let hud = self.panel_colors();
        let type_scale = self.design.typography;
        let original = f.theme();
        let status = self.status.clone();
        let scrolls = self.page_scrolls(self.audio_content_height_for(input));

        f.set_theme(themes::hud(&hud));
        f.place(
            if input {
                "tessera-hud-microphone-detail"
            } else {
                "tessera-hud-audio-detail"
            },
            &chrome_place(area, transparent()),
            |f| {
                f.column()
                    .with_opts(&LayoutOpts {
                        width: area.w,
                        height: area.h,
                        gap: SECTION_GAP,
                        cross: Align::Stretch,
                        ..Default::default()
                    })
                    .show(|f| {
                        self.render_audio_detail_header(
                            f, input, area, i18n, &hud, type_scale, out,
                        );
                        // The capture indicator sits directly under the header,
                        // above every control, because it is the one reading on
                        // this page the user did not ask for and must not have
                        // to hunt for (ADR-0216).
                        if input && status.microphone_active {
                            render_capture_banner(
                                f,
                                area.w,
                                i18n,
                                &hud,
                                type_scale,
                                self.design.colors.critical,
                            );
                        }

                        let list_w = if scrolls {
                            (area.w - SCROLL_GUTTER).max(1.0)
                        } else {
                            area.w
                        };
                        let mut render_list = |f: &mut Frame| {
                            f.column()
                                .with_opts(&LayoutOpts {
                                    width: list_w,
                                    gap: SECTION_GAP,
                                    cross: Align::Stretch,
                                    ..Default::default()
                                })
                                .show(|f| {
                                    if input {
                                        self.render_microphone_section(
                                            f, list_w, i18n, &hud, type_scale, &status, out,
                                        );
                                        return;
                                    }
                                    self.render_output_fader(
                                        f, list_w, i18n, &hud, type_scale, &status, out,
                                    );
                                    render_audio_device_rows(
                                        f,
                                        list_w,
                                        i18n,
                                        &hud,
                                        type_scale,
                                        &status.audio_outputs,
                                        "tessera-audio-output",
                                        |d| d.name.as_str(),
                                        |d| d.description.as_str(),
                                        |d| d.is_default,
                                        |d| audio_output_icon(d.kind),
                                        Dial::audio_output_intent,
                                        out,
                                    );
                                    if !status.audio_devices.is_empty() {
                                        render_audio_profile_sections(
                                            f,
                                            list_w,
                                            i18n,
                                            &hud,
                                            type_scale,
                                            &status.audio_devices,
                                            out,
                                        );
                                    }
                                });
                        };
                        f.flex(1.0);
                        if scrolls {
                            f.scroll("tessera-audio-scroll", render_list);
                        } else {
                            render_list(f);
                        }
                    });
            },
        );
        f.set_theme(original);
    }

    fn render_audio_detail_header(
        &mut self,
        f: &mut Frame,
        input: bool,
        area: Rect,
        i18n: &Localizer,
        hud: &DialColors,
        type_scale: TypeScale,
        out: &mut ChromeEvents,
    ) {
        let header = render_detail_header(
            f,
            area.w,
            DetailHeaderOpts {
                back_id: "tessera-audio-back-btn",
                back_label: i18n.text(Message::Back),
                title: i18n.text(if input {
                    Message::Microphone
                } else {
                    Message::Sound
                }),
                refresh: None,
                power: None,
            },
            hud,
            type_scale,
        );
        if header.back_clicked {
            self.show_page(Page::Main, out);
        }
    }

    /// The playback fader: level and mute for the default output device.
    fn render_output_fader(
        &mut self,
        f: &mut Frame,
        width: f32,
        i18n: &Localizer,
        hud: &DialColors,
        type_scale: TypeScale,
        status: &SystemStatus,
        out: &mut ChromeEvents,
    ) {
        if status.volume.is_none() {
            return;
        }
        let sound = render_horizontal_fader(
            f,
            "tessera-hud-audio-output",
            i18n.text(if status.muted {
                Message::Muted
            } else {
                Message::Sound
            }),
            super::super::rendering::volume_icon(status),
            Some(hud.text),
            status.volume,
            (0, 100),
            width,
            if status.muted {
                hud.text_muted
            } else {
                hud.accent_text
            },
            *hud,
            type_scale,
            None,
        );
        if let Some(rect) = sound.icon_hovered {
            self.hover_tip(Tip::Sound, rect);
        }
        if sound.icon_clicked {
            out.system_actions.push(SystemAction::ToggleMute);
        }
        if let Some(level) = sound.level {
            out.system_actions.push(SystemAction::SetVolume { level });
        }
    }

    fn render_microphone_section(
        &mut self,
        f: &mut Frame,
        width: f32,
        i18n: &Localizer,
        hud: &DialColors,
        type_scale: TypeScale,
        status: &SystemStatus,
        out: &mut ChromeEvents,
    ) {
        if status.microphone_volume.is_some() {
            let microphone = render_horizontal_fader(
                f,
                "tessera-hud-audio-mic",
                i18n.text(Message::Microphone),
                super::super::rendering::microphone_icon(status),
                Some(if status.microphone_active {
                    self.design.colors.critical
                } else {
                    hud.text
                }),
                status.microphone_volume,
                (0, 100),
                width,
                if status.microphone_muted {
                    hud.text_muted
                } else {
                    hud.accent_text
                },
                *hud,
                type_scale,
                None,
            );
            if let Some(rect) = microphone.icon_hovered {
                self.hover_tip(Tip::Microphone, rect);
            }
            if microphone.icon_clicked {
                out.system_actions.push(SystemAction::ToggleMicrophoneMute);
            }
            if let Some(level) = microphone.level {
                out.system_actions
                    .push(SystemAction::SetMicrophoneVolume { level });
            }
        }
        render_audio_device_rows(
            f,
            width,
            i18n,
            hud,
            type_scale,
            &status.audio_inputs,
            "tessera-audio-input",
            |d| d.name.as_str(),
            |d| d.description.as_str(),
            |d| d.is_default,
            |d| audio_input_icon(d.kind),
            Dial::audio_input_intent,
            out,
        );
    }
}

/// The capture banner's height, stated once so the scroll body's reservation and
/// the painted band cannot disagree.
const CAPTURE_BANNER_H: f32 = 30.0;

/// The one-line capture banner: a marker that the machine is listening.
///
/// Non-interactive by construction. An indicator a click can dismiss is a
/// promise the desktop cannot keep, and this one reports the server's link
/// graph, not a preference (ADR-0216). It is a flow row rather than a placed
/// surface, so the list beneath it cannot be painted over.
fn render_capture_banner(
    f: &mut Frame,
    width: f32,
    i18n: &Localizer,
    hud: &DialColors,
    type_scale: TypeScale,
    emphasis: Color,
) {
    let (border, border_width) = hud.tile_border(false);
    f.set_theme(themes::hud(hud).with_fg(emphasis));
    f.row()
        .with_opts(&LayoutOpts {
            width,
            height: CAPTURE_BANNER_H,
            corner_radii: optics_ui::CornerRadii::uniform(10.0),
            bg: hud.surface_recessed,
            border,
            border_width,
            padding: optics_ui::Insets::all(8.0),
            cross: Align::Center,
            gap: 6.0,
            ..Default::default()
        })
        .show(|f| {
            f.icon(Glyph::Mic.id(), 16.0);
            display_label(f, i18n.text(Message::MicrophoneInUse), type_scale.footnote);
        });
}

/// Render a playback-device (ADR-0215) or capture-device (ADR-0216) list.
fn render_audio_device_rows<T>(
    f: &mut Frame,
    width: f32,
    i18n: &Localizer,
    hud: &DialColors,
    type_scale: TypeScale,
    devices: &[T],
    id_prefix: &str,
    key_of: impl Fn(&T) -> &str,
    description_of: impl Fn(&T) -> &str,
    is_default_of: impl Fn(&T) -> bool,
    icon_of: impl Fn(&T) -> optics_ui::IconId,
    intent_of: impl Fn(&T) -> Option<SystemAction>,
    out: &mut ChromeEvents,
) {
    if devices.is_empty() {
        // No inventory is not "no hardware": it means no sound server answered.
        // Saying so keeps the empty page honest instead of implying the machine
        // has no speakers or microphones.
        render_empty_note(f, width, i18n, hud, type_scale);
        return;
    }
    f.column()
        .with_opts(&LayoutOpts {
            width,
            gap: DEVICE_GAP,
            cross: Align::Stretch,
            ..Default::default()
        })
        .show(|f| {
            f.for_each(
                devices,
                |d| key_of(d),
                |f, device| {
                    let is_default = is_default_of(device);
                    let description = description_of(device);
                    let (border, border_width) = hud.tile_border(is_default);
                    let (row, _) = f
                        .row()
                        .with_opts(&LayoutOpts {
                            width,
                            height: DETAIL_ROW_H,
                            padding: DETAIL_ROW_PADDING,
                            corner_radii: optics_ui::CornerRadii::uniform(12.0),
                            bg: if is_default {
                                hud.selection_surface
                            } else {
                                hud.surface_recessed
                            },
                            border,
                            border_width,
                            cross: Align::Center,
                            gap: SECTION_GAP,
                            ..Default::default()
                        })
                        .id_label(id_prefix, description)
                        .show(|f| {
                            render_leading_badge(f, icon_of(device), is_default, hud);
                            f.set_theme(themes::hud(hud).with_fg(hud.text));
                            let label_w =
                                (width - DETAIL_ROW_PAD_X - DETAIL_BADGE_SIZE - 10.0).max(48.0);
                            let desc = ellipsize(f, description, type_scale.body, label_w);
                            display_label(f, &desc, type_scale.body);
                        });
                    if row.clicked
                        && let Some(action) = intent_of(device)
                    {
                        out.system_actions.push(action);
                    }
                },
            );
        });
}

/// Render selectable device-profile sections (e.g. Bluetooth A2DP vs HFP/HSP)
/// below the playback output list.
fn render_audio_profile_sections(
    f: &mut Frame,
    width: f32,
    i18n: &Localizer,
    hud: &DialColors,
    type_scale: TypeScale,
    devices: &[AudioDevice],
    out: &mut ChromeEvents,
) {
    for device in devices {
        if device.profiles.is_empty() {
            continue;
        }
        f.column()
            .with_opts(&LayoutOpts {
                width,
                gap: PROFILE_SECTION_GAP,
                cross: Align::Stretch,
                ..Default::default()
            })
            .show(|f| {
                f.set_theme(themes::hud(hud).with_fg(hud.text_muted));
                let title = format!(
                    "{} · {}",
                    device.description,
                    i18n.text(Message::AudioProfile)
                );
                let title = ellipsize(f, &title, type_scale.footnote, width);
                f.row()
                    .with_opts(&LayoutOpts {
                        width,
                        height: PROFILE_HEADER_H,
                        cross: Align::Center,
                        ..Default::default()
                    })
                    .show(|f| {
                        display_label(f, &title, type_scale.footnote);
                    });

                let device_name = device.name.as_str();
                let icon = audio_output_icon(device.kind);
                f.column()
                    .with_opts(&LayoutOpts {
                        width,
                        gap: DEVICE_GAP,
                        cross: Align::Stretch,
                        ..Default::default()
                    })
                    .show(|f| {
                        f.for_each(
                            &device.profiles,
                            |p| p.name.as_str(),
                            |f, profile| {
                                let is_active = profile.is_active;
                                let (border, border_width) = hud.tile_border(is_active);
                                let id_key = format!("{device_name}:{}", profile.name);
                                let (row, _) = f
                                    .row()
                                    .with_opts(&LayoutOpts {
                                        width,
                                        height: DETAIL_ROW_H,
                                        padding: DETAIL_ROW_PADDING,
                                        corner_radii: optics_ui::CornerRadii::uniform(12.0),
                                        bg: if is_active {
                                            hud.selection_surface
                                        } else {
                                            hud.surface_recessed
                                        },
                                        border,
                                        border_width,
                                        cross: Align::Center,
                                        gap: SECTION_GAP,
                                        ..Default::default()
                                    })
                                    .id_label("tessera-audio-profile", &id_key)
                                    .show(|f| {
                                        render_leading_badge(f, icon, is_active, hud);
                                        f.set_theme(themes::hud(hud).with_fg(hud.text));
                                        let label_w =
                                            (width - DETAIL_ROW_PAD_X - DETAIL_BADGE_SIZE - 10.0)
                                                .max(48.0);
                                        let desc = ellipsize(
                                            f,
                                            &profile.description,
                                            type_scale.body,
                                            label_w,
                                        );
                                        display_label(f, &desc, type_scale.body);
                                    });
                                if row.clicked
                                    && let Some(action) =
                                        Dial::audio_profile_intent(device_name, profile)
                                {
                                    out.system_actions.push(action);
                                }
                            },
                        );
                    });
            });
    }
}

/// The single "no sound server answered" note, shared by both lists so they
/// cannot word the same absence two different ways.
fn render_empty_note(
    f: &mut Frame,
    width: f32,
    i18n: &Localizer,
    hud: &DialColors,
    type_scale: TypeScale,
) {
    f.set_theme(themes::hud(hud).with_fg(hud.text_muted));
    f.column()
        .with_opts(&LayoutOpts {
            width,
            height: EMPTY_NOTE_H,
            cross: Align::Center,
            ..Default::default()
        })
        .show(|f| {
            f.flex(1.0);
            f.spacer(0.0);
            display_label(f, i18n.text(Message::Unavailable), type_scale.body);
            f.flex(1.0);
            f.spacer(0.0);
        });
}

/// The glyph for one output transport. Purely presentational: the transport is
/// already decided in `tessera-desktop`, and an unrecognized one still gets a
/// speaker rather than no icon at all.
fn audio_output_icon(kind: AudioOutputKind) -> IconId {
    match kind {
        AudioOutputKind::Bluetooth => Glyph::Bluetooth.id(),
        AudioOutputKind::Wired => Glyph::Headphones.id(),
        AudioOutputKind::Hdmi => Glyph::Monitor.id(),
        AudioOutputKind::Usb | AudioOutputKind::Speaker | AudioOutputKind::Other => {
            Glyph::Speaker.id()
        }
    }
}

/// The glyph for one input transport, by the same discipline as
/// [`audio_output_icon`]: the transport is already decided, and an
/// unrecognized one still reads as a microphone.
fn audio_input_icon(kind: AudioInputKind) -> IconId {
    match kind {
        AudioInputKind::Bluetooth => Glyph::Bluetooth.id(),
        AudioInputKind::Headset => Glyph::Headphones.id(),
        AudioInputKind::BuiltIn | AudioInputKind::Usb | AudioInputKind::Other => Glyph::Mic.id(),
    }
}
