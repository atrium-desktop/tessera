//! Sound page: which device playback goes to, and which microphone captures
//! (ADR-0215, ADR-0216).
//!
//! The sound server already picks sensible defaults — it moves to a headset when
//! one connects — but "sensible for me" is not "sensible right now". A user
//! demonstrating something to the room wants the built-in speakers while a
//! Bluetooth headset is still connected; a user on a call wants the headset
//! microphone even though the webcam's array has a higher priority. In both
//! cases the only way to say so is to name the device.
//!
//! This page renders the server's own inventories verbatim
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
    DETAIL_BADGE_SIZE, DETAIL_ROW_H, DetailHeaderOpts, render_detail_header, render_leading_badge,
    render_section_heading,
};
use super::*;
use tessera_design::icons::Glyph;
use tessera_desktop::system::{AudioInputKind, AudioOutputKind};

impl ControlCenter {
    /// The Sound page: live capture state, the input fader, then both device
    /// lists.
    pub(crate) fn render_audio_detail_view(
        &mut self,
        f: &mut Frame,
        area: Rect,
        i18n: &Localizer,
        out: &mut ChromeEvents,
    ) {
        let hud = self.panel_colors();
        let type_scale = self.design.typography;
        let original = f.theme();
        let status = self.status.clone();

        f.set_theme(themes::hud(&hud));
        f.place(
            "tessera-hud-audio-detail",
            &chrome_place(area, transparent()),
            |f| {
                f.column()
                    .with_opts(&LayoutOpts {
                        width: area.w,
                        height: area.h,
                        gap: 12.0,
                        cross: Align::Stretch,
                        ..Default::default()
                    })
                    .show(|f| {
                        self.render_audio_detail_header(f, area, i18n, &hud, type_scale, out);
                        // The capture indicator sits directly under the header,
                        // above every control, because it is the one reading on
                        // this page the user did not ask for and must not have
                        // to hunt for (ADR-0216).
                        if status.microphone_active {
                            render_capture_banner(
                                f,
                                area.w,
                                i18n,
                                &hud,
                                type_scale,
                                self.design.colors.critical,
                            );
                        }
                        f.flex(1.0);
                        f.scroll("tessera-audio-scroll", |f| {
                            f.column()
                                .with_opts(&LayoutOpts {
                                    gap: 10.0,
                                    cross: Align::Stretch,
                                    ..Default::default()
                                })
                                .show(|f| {
                                    self.render_microphone_fader(
                                        f, area, i18n, &hud, type_scale, &status, out,
                                    );
                                    render_section_heading(
                                        f,
                                        area.w,
                                        i18n.text(Message::Output),
                                        &hud,
                                        type_scale,
                                    );
                                    render_audio_device_rows(
                                        f,
                                        area,
                                        i18n,
                                        &hud,
                                        type_scale,
                                        &status.audio_outputs,
                                        "tessera-audio-output",
                                        |d| d.name.as_str(),
                                        |d| d.description.as_str(),
                                        |d| d.is_default,
                                        |d| audio_output_icon(d.kind),
                                        ControlCenter::audio_output_intent,
                                        out,
                                    );
                                    // The input list is only worth a heading of
                                    // its own when there is a choice to make;
                                    // with one microphone the fader above
                                    // already names it.
                                    if status.has_audio_input_choice() {
                                        render_section_heading(
                                            f,
                                            area.w,
                                            i18n.text(Message::Inputs),
                                            &hud,
                                            type_scale,
                                        );
                                        render_audio_device_rows(
                                            f,
                                            area,
                                            i18n,
                                            &hud,
                                            type_scale,
                                            &status.audio_inputs,
                                            "tessera-audio-input",
                                            |d| d.name.as_str(),
                                            |d| d.description.as_str(),
                                            |d| d.is_default,
                                            |d| audio_input_icon(d.kind),
                                            ControlCenter::audio_input_intent,
                                            out,
                                        );
                                    }
                                });
                        });
                    });
            },
        );
        f.set_theme(original);
    }

    fn render_audio_detail_header(
        &mut self,
        f: &mut Frame,
        area: Rect,
        i18n: &Localizer,
        hud: &ControlCenterColors,
        type_scale: TypeScale,
        out: &mut ChromeEvents,
    ) {
        let header = render_detail_header(
            f,
            area.w,
            DetailHeaderOpts {
                back_id: "tessera-audio-back-btn",
                back_label: i18n.text(Message::Back),
                title: i18n.text(Message::Sound),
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

    /// The capture fader: level, mute, and the microphone currently in use.
    ///
    /// Muting is its own pressable icon rather than a shared control with the
    /// playback fader, because silencing a microphone is a privacy action and
    /// must never be one misclick away from silencing playback (ADR-0216).
    fn render_microphone_fader(
        &mut self,
        f: &mut Frame,
        area: Rect,
        i18n: &Localizer,
        hud: &ControlCenterColors,
        type_scale: TypeScale,
        status: &SystemStatus,
        out: &mut ChromeEvents,
    ) {
        if status.audio_inputs.is_empty() && status.microphone_volume.is_none() {
            // No server answered. Saying nothing is honest: the output section
            // below reports the same absence, and a microphone fader pinned to
            // zero would claim the machine has no microphone.
            return;
        }
        if let Some(input) = status.default_audio_input() {
            let name = ellipsize(f, &input.description, type_scale.footnote, area.w);
            render_section_heading(f, area.w, &name, hud, type_scale);
        }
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
            area.w,
            if status.microphone_muted {
                hud.text_muted
            } else {
                hud.accent_text
            },
            *hud,
            type_scale,
            None,
        );
        if microphone.icon_clicked {
            out.system_actions.push(SystemAction::ToggleMicrophoneMute);
        }
        if let Some(level) = microphone.level {
            out.system_actions
                .push(SystemAction::SetMicrophoneVolume { level });
        }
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
    hud: &ControlCenterColors,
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
    area: Rect,
    i18n: &Localizer,
    hud: &ControlCenterColors,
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
        render_empty_note(f, area, i18n, hud, type_scale);
        return;
    }
    f.column()
        .with_opts(&LayoutOpts {
            width: area.w,
            gap: 8.0,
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
                            width: area.w,
                            height: DETAIL_ROW_H,
                            padding: optics_ui::Insets::xy(10.0, 7.0),
                            corner_radii: optics_ui::CornerRadii::uniform(12.0),
                            bg: if is_default {
                                hud.selection_surface
                            } else {
                                hud.surface_recessed
                            },
                            border,
                            border_width,
                            cross: Align::Center,
                            gap: 10.0,
                            ..Default::default()
                        })
                        .id_label(id_prefix, description)
                        .show(|f| {
                            render_leading_badge(f, icon_of(device), is_default, hud);
                            f.set_theme(themes::hud(hud).with_fg(hud.text));
                            let label_w = (area.w
                                - 20.0
                                - DETAIL_BADGE_SIZE
                                - 10.0
                                - if is_default { 26.0 } else { 0.0 })
                            .max(48.0);
                            let desc = ellipsize(f, description, type_scale.body, label_w);
                            display_label(f, &desc, type_scale.body);
                            f.flex(1.0);
                            f.spacer(0.0);
                            if is_default {
                                // The marker is the server's statement, not a
                                // cached click.
                                f.set_theme(themes::hud(hud).with_fg(hud.accent_text));
                                f.icon(optics_ui::Icon::Check, 16.0);
                            }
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

/// The single "no sound server answered" note, shared by both lists so they
/// cannot word the same absence two different ways.
fn render_empty_note(
    f: &mut Frame,
    area: Rect,
    i18n: &Localizer,
    hud: &ControlCenterColors,
    type_scale: TypeScale,
) {
    f.set_theme(themes::hud(hud).with_fg(hud.text_muted));
    f.column()
        .with_opts(&LayoutOpts {
            width: area.w,
            height: 44.0,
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
