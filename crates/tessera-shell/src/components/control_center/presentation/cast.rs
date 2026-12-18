//! Wireless display and casting detail page (ADR-0188, ADR-0192).
//!
//! Renders the out-of-process cast service's `CastStatus` verbatim: the service
//! state, its live sessions, and the sinks it discovered with the reason each one
//! is or is not castable. Chrome never infers a session from a `connected` flag.

use super::detail::{
    DETAIL_BADGE_SIZE, DETAIL_ROW_H, DetailHeaderOpts, render_action_pill, render_detail_header,
    render_leading_badge, render_section_heading,
};
use super::*;
use tessera_design::icons::Glyph;
use tessera_desktop::system::{CastCapability, CastDiscovery, CastServiceState, CastSessionState};

const STOP_PILL_W: f32 = 64.0;
const CONNECT_PILL_W: f32 = 72.0;

impl ControlCenter {
    /// Expanded Cast detail view.
    pub(crate) fn render_cast_detail_view(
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
        if status.cast.discovery != CastDiscovery::Scanning {
            self.cast_scanning = false;
        }
        let is_scanning = status.cast.discovery == CastDiscovery::Scanning || self.cast_scanning;
        let service_available = status.cast.service == CastServiceState::Available;

        f.set_theme(themes::hud(&hud));
        f.place(
            "tessera-hud-cast-detail",
            &chrome_place(area, transparent()),
            |f| {
                f.column()
                    .with_opts(&LayoutOpts {
                        width: area.w,
                        height: area.h,
                        gap: 10.0,
                        cross: Align::Stretch,
                        ..Default::default()
                    })
                    .show(|f| {
                        let header = render_detail_header(
                            f,
                            area.w,
                            DetailHeaderOpts {
                                back_id: "tessera-cast-back-btn",
                                back_label: i18n.text(Message::Back),
                                title: i18n.text(Message::Cast),
                                refresh: Some(("tessera-cast-refresh-btn", is_scanning)),
                                power: None,
                            },
                            &hud,
                            type_scale,
                        );
                        if header.back_clicked {
                            self.show_page(Page::Main, out);
                        }
                        if header.refresh_clicked {
                            self.cast_scanning = true;
                            out.system_actions.push(SystemAction::ScanCast);
                        }

                        f.flex(1.0);
                        f.scroll("tessera-cast-scroll", |f| {
                            f.column()
                                .with_opts(&LayoutOpts {
                                    width: area.w,
                                    gap: 6.0,
                                    cross: Align::Stretch,
                                    ..Default::default()
                                })
                                .show(|f| {
                                    render_service_status_card(
                                        f,
                                        area.w,
                                        service_available,
                                        status.cast.discovery,
                                        status.cast.last_error.as_deref(),
                                        &hud,
                                        type_scale,
                                    );

                                    if !status.cast.sessions.is_empty() {
                                        f.spacer(4.0);
                                        render_section_heading(
                                            f,
                                            area.w,
                                            "Current Session",
                                            &hud,
                                            type_scale,
                                        );
                                        f.for_each(
                                            &status.cast.sessions,
                                            |session| session.id,
                                            |f, session| {
                                                render_cast_session_row(
                                                    f, area.w, session, &hud, type_scale, out,
                                                );
                                            },
                                        );
                                    }

                                    f.spacer(4.0);
                                    render_section_heading(
                                        f,
                                        area.w,
                                        "Nearby Displays",
                                        &hud,
                                        type_scale,
                                    );

                                    if is_scanning && status.cast.sinks.is_empty() {
                                        render_cast_note_card(
                                            f,
                                            area.w,
                                            Glyph::RefreshCw.id(),
                                            "Searching for displays…",
                                            "Advertising Miracast source over Wi-Fi Direct.",
                                            &hud,
                                            type_scale,
                                        );
                                    } else if status.cast.sinks.is_empty() {
                                        render_cast_note_card(
                                            f,
                                            area.w,
                                            Glyph::Monitor.id(),
                                            "No wireless displays found",
                                            "Enable Screen Mirroring on your TV, then press Scan.",
                                            &hud,
                                            type_scale,
                                        );
                                    } else {
                                        f.for_each(
                                            &status.cast.sinks,
                                            |sink| sink.id.as_str(),
                                            |f, sink| {
                                                render_cast_sink_row(
                                                    f,
                                                    area.w,
                                                    sink,
                                                    service_available,
                                                    &hud,
                                                    type_scale,
                                                    out,
                                                );
                                            },
                                        );
                                    }
                                });
                        });
                    });
            },
        );
        f.set_theme(original);
    }
}

fn render_service_status_card(
    f: &mut Frame,
    width: f32,
    service_available: bool,
    discovery: CastDiscovery,
    last_error: Option<&str>,
    hud: &ControlCenterColors,
    type_scale: TypeScale,
) {
    let (title, detail) = if service_available {
        (
            "Cast service ready",
            match discovery {
                CastDiscovery::Scanning => "Discovering nearby displays…",
                CastDiscovery::Failed => "Last discovery pass failed.",
                CastDiscovery::Idle => "Press Scan to discover displays.",
            },
        )
    } else {
        ("Cast service unavailable", "Cast daemon is not running.")
    };
    let text_w = (width - 20.0 - DETAIL_BADGE_SIZE - 10.0).max(48.0);
    let title_text = ellipsize(f, title, type_scale.body, text_w);
    let sub_src = last_error.unwrap_or(detail);
    let sub_text = ellipsize(f, sub_src, type_scale.footnote, text_w);

    f.row()
        .with_opts(&LayoutOpts {
            width,
            height: DETAIL_ROW_H,
            padding: optics_ui::Insets::xy(10.0, 7.0),
            corner_radii: optics_ui::CornerRadii::uniform(12.0),
            bg: hud.surface_recessed,
            border: hud.tile_border(false).0,
            border_width: hud.tile_border(false).1,
            cross: Align::Center,
            gap: 10.0,
            ..Default::default()
        })
        .show(|f| {
            render_leading_badge(f, Glyph::Cast.id(), service_available, hud);
            f.column()
                .with_opts(&LayoutOpts {
                    width: text_w,
                    height: DETAIL_ROW_H - 14.0,
                    gap: 2.0,
                    cross: Align::Start,
                    ..Default::default()
                })
                .show(|f| {
                    f.flex(1.0);
                    f.spacer(0.0);
                    f.set_theme(themes::hud(hud).with_fg(hud.text));
                    display_label(f, &title_text, type_scale.body);
                    f.set_theme(themes::hud(hud).with_fg(hud.text_muted));
                    secondary_label(f, &sub_text, type_scale.footnote);
                    f.flex(1.0);
                    f.spacer(0.0);
                });
        });
}

fn render_cast_session_row(
    f: &mut Frame,
    width: f32,
    session: &tessera_desktop::system::CastSession,
    hud: &ControlCenterColors,
    type_scale: TypeScale,
    out: &mut ChromeEvents,
) {
    let can_stop = session.state != CastSessionState::Failed;
    let trailing_w = if can_stop { STOP_PILL_W + 10.0 } else { 0.0 };
    let label_w = (width - 20.0 - DETAIL_BADGE_SIZE - 10.0 - trailing_w).max(48.0);

    let mut line = cast_session_label(session.state).to_owned();
    if session.frames_sent > 0 {
        line.push_str(&format!(" · {} frames", session.frames_sent));
    }
    if let Some(audio) = &session.audio {
        line.push_str(" · ");
        line.push_str(audio);
    }
    if let Some(failure) = &session.failure {
        line.push_str(" · ");
        line.push_str(failure);
    }

    let name_text = ellipsize(f, &session.sink_name, type_scale.body, label_w);
    let sub_text = ellipsize(f, &line, type_scale.footnote, label_w);

    f.row()
        .with_opts(&LayoutOpts {
            width,
            height: DETAIL_ROW_H,
            padding: optics_ui::Insets::xy(10.0, 7.0),
            corner_radii: optics_ui::CornerRadii::uniform(12.0),
            bg: hud.selection_surface,
            border: hud.tile_border(true).0,
            border_width: hud.tile_border(true).1,
            cross: Align::Center,
            gap: 10.0,
            ..Default::default()
        })
        .id_label("tessera-cast-session", &session.sink_name)
        .show(|f| {
            render_leading_badge(f, Glyph::Monitor.id(), true, hud);
            f.column()
                .with_opts(&LayoutOpts {
                    width: label_w,
                    height: DETAIL_ROW_H - 14.0,
                    gap: 2.0,
                    cross: Align::Start,
                    ..Default::default()
                })
                .show(|f| {
                    f.flex(1.0);
                    f.spacer(0.0);
                    f.set_theme(themes::hud(hud).with_fg(hud.text));
                    display_label(f, &name_text, type_scale.body);
                    f.set_theme(themes::hud(hud).with_fg(hud.accent));
                    secondary_label(f, &sub_text, type_scale.footnote);
                    f.flex(1.0);
                    f.spacer(0.0);
                });

            f.flex(1.0);
            f.spacer(0.0);

            if can_stop
                && render_action_pill(
                    f,
                    "tessera-cast-stop",
                    "Stop",
                    STOP_PILL_W,
                    hud.surface,
                    hud.text,
                    hud,
                    type_scale,
                )
            {
                out.system_actions.push(SystemAction::DisconnectCast {
                    session: session.id,
                });
            }
        });
}

fn render_cast_sink_row(
    f: &mut Frame,
    width: f32,
    sink: &tessera_desktop::system::CastSink,
    service_available: bool,
    hud: &ControlCenterColors,
    type_scale: TypeScale,
    out: &mut ChromeEvents,
) {
    let castable = sink.blocker.is_none() && service_available;
    let trailing_w = if castable { CONNECT_PILL_W + 10.0 } else { 0.0 };
    let label_w = (width - 20.0 - DETAIL_BADGE_SIZE - 10.0 - trailing_w).max(48.0);

    let subtitle = if let Some(blocker) = &sink.blocker {
        blocker.clone()
    } else {
        let caps = sink
            .capabilities
            .iter()
            .map(|c| cast_capability_label(*c))
            .collect::<Vec<_>>()
            .join(" · ");
        if caps.is_empty() {
            "Miracast".to_owned()
        } else {
            format!("Miracast · {caps}")
        }
    };

    let name_text = ellipsize(f, &sink.name, type_scale.body, label_w);
    let sub_text = ellipsize(f, &subtitle, type_scale.footnote, label_w);

    let mut connect_clicked = false;
    let (row, _) = f
        .row()
        .with_opts(&LayoutOpts {
            width,
            height: DETAIL_ROW_H,
            padding: optics_ui::Insets::xy(10.0, 7.0),
            corner_radii: optics_ui::CornerRadii::uniform(12.0),
            bg: hud.surface_recessed,
            border: hud.tile_border(false).0,
            border_width: hud.tile_border(false).1,
            cross: Align::Center,
            gap: 10.0,
            ..Default::default()
        })
        .id_label("tessera-cast-device", &sink.name)
        .show(|f| {
            render_leading_badge(f, Glyph::Monitor.id(), false, hud);
            f.column()
                .with_opts(&LayoutOpts {
                    width: label_w,
                    height: DETAIL_ROW_H - 14.0,
                    gap: 2.0,
                    cross: Align::Start,
                    ..Default::default()
                })
                .show(|f| {
                    f.flex(1.0);
                    f.spacer(0.0);
                    f.set_theme(themes::hud(hud).with_fg(hud.text));
                    display_label(f, &name_text, type_scale.body);
                    f.set_theme(themes::hud(hud).with_fg(hud.text_muted));
                    secondary_label(f, &sub_text, type_scale.footnote);
                    f.flex(1.0);
                    f.spacer(0.0);
                });

            f.flex(1.0);
            f.spacer(0.0);

            if castable
                && render_action_pill(
                    f,
                    "tessera-cast-connect-sink",
                    "Connect",
                    CONNECT_PILL_W,
                    hud.accent,
                    Color::rgba(255, 255, 255, 255),
                    hud,
                    type_scale,
                )
            {
                connect_clicked = true;
            }
        });

    if castable && (connect_clicked || row.clicked) {
        out.system_actions.push(SystemAction::ConnectCast {
            sink: sink.id.clone(),
        });
    }
}

fn render_cast_note_card(
    f: &mut Frame,
    width: f32,
    icon: IconId,
    title: &str,
    detail: &str,
    hud: &ControlCenterColors,
    type_scale: TypeScale,
) {
    let text_w = (width - 24.0).max(60.0);
    let title_text = ellipsize(f, title, type_scale.body, text_w);
    let detail_text = ellipsize(f, detail, type_scale.footnote, text_w);
    f.column()
        .with_opts(&LayoutOpts {
            width,
            padding: optics_ui::Insets::all(14.0),
            corner_radii: optics_ui::CornerRadii::uniform(12.0),
            bg: hud.surface_recessed,
            border: hud.tile_border(false).0,
            border_width: hud.tile_border(false).1,
            cross: Align::Center,
            gap: 6.0,
            ..Default::default()
        })
        .show(|f| {
            f.set_theme(themes::hud(hud).with_fg(hud.text_muted));
            f.icon(icon, 22.0);
            f.set_theme(themes::hud(hud).with_fg(hud.text));
            display_label(f, &title_text, type_scale.body);
            f.set_theme(themes::hud(hud).with_fg(hud.text_muted));
            secondary_label(f, &detail_text, type_scale.footnote);
        });
}

fn cast_session_label(state: CastSessionState) -> &'static str {
    match state {
        CastSessionState::Connecting => "Connecting",
        CastSessionState::Negotiating => "Negotiating",
        CastSessionState::Streaming => "Streaming",
        CastSessionState::Stopping => "Stopping",
        CastSessionState::Failed => "Failed",
    }
}

fn cast_capability_label(capability: CastCapability) -> &'static str {
    match capability {
        CastCapability::ScreenMirroring => "Screen mirroring",
        CastCapability::Audio => "Audio",
        CastCapability::InputBackchannel => "Input",
        CastCapability::ContentProtection => "HDCP",
    }
}
