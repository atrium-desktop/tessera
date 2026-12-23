//! Wi-Fi detail page: header, sectioned two-line network list, inline action
//! drawer, and passphrase entry.

use super::detail::{
    ColumnMeasure, DETAIL_ACTION_BAR_H, DETAIL_BADGE_SIZE, DETAIL_EMPTY_H, DETAIL_HEADER_H,
    DETAIL_LIST_GAP, DETAIL_MORE_BTN, DETAIL_ROW_H, DETAIL_ROW_PAD_X, DETAIL_ROW_PADDING,
    DETAIL_SECTION_GAP, DETAIL_SECTION_HEADING_H, DETAIL_SECTION_SPACER, DetailHeaderOpts,
    render_action_pill, render_detail_empty_state, render_detail_header, render_disclosure_btn,
    render_leading_badge, render_section_heading,
};
use super::*;
use tessera_design::icons::Glyph;
use tessera_desktop::system::{WifiLinkState, WifiNetwork, WifiSecurity};
use unicode_segmentation::UnicodeSegmentation;

const SIGNAL_HEIGHTS: [f32; 4] = [4.0, 6.0, 8.0, 10.0];
const BAR_W: f32 = 2.0;
const BAR_GAP: f32 = 2.0;
const SIGNAL_W: f32 = 4.0 * BAR_W + 3.0 * BAR_GAP;
const LOCK_W: f32 = 14.0;
// The disclosure button already provides ~10px of inset beside the bars.
const LOCK_GAP: f32 = 8.0;
const PASSPHRASE_FIELD_H: f32 = 34.0;
const EYE_BTN_SIZE: f32 = 26.0;
const PASSPHRASE_DRAWER_H: f32 = 10.0 + PASSPHRASE_FIELD_H + 8.0 + 28.0 + 10.0;
pub(in crate::components::control_center) const WIFI_CARET_BLINK_PERIOD: f32 = 1.06;

/// Smoothly ease the passphrase caret opacity across one blink period.
/// Holds solid after any interaction (`phase == 0.0`), fades gently out and
/// back in, and stays solid under reduced motion.
pub(in crate::components::control_center) fn wifi_caret_alpha(
    phase: f32,
    reduced_motion: bool,
) -> f32 {
    if reduced_motion {
        return 1.0;
    }
    let t = phase.rem_euclid(WIFI_CARET_BLINK_PERIOD);
    if t < 0.45 {
        1.0
    } else if t < 0.61 {
        1.0 - crate::widgets::motion::smoothstep((t - 0.45) / 0.16)
    } else if t < 0.90 {
        0.0
    } else {
        crate::widgets::motion::smoothstep((t - 0.90) / 0.16)
    }
}

impl ControlCenter {
    /// Measure the exact inner height of the Wi-Fi detail page (excluding outer
    /// card padding) so the sheet auto-collapses to fit its live network list.
    pub(in crate::components::control_center) fn wifi_content_height(&self) -> f32 {
        let wifi_active =
            self.status.wifi_enabled.unwrap_or(false) || self.status.wifi_ssid.is_some();
        let body_h = if !wifi_active || self.status.wifi_networks.is_empty() {
            DETAIL_EMPTY_H
        } else {
            let mut active_nets = Vec::new();
            let mut saved_nets = Vec::new();
            let mut other_nets = Vec::new();
            for net in &self.status.wifi_networks {
                let is_curr =
                    net.is_connected || self.status.wifi_ssid.as_deref() == Some(&net.ssid);
                if is_curr {
                    active_nets.push((net, true));
                } else if net.is_saved {
                    saved_nets.push((net, false));
                } else {
                    other_nets.push((net, false));
                }
            }
            let expanded = self.wifi_expanded_ssid.as_deref();
            let input_ssid = self.wifi_input_ssid.as_deref();
            let mut col = ColumnMeasure::default();
            let push_net = |col: &mut ColumnMeasure, net: &WifiNetwork, is_curr: bool| {
                col.push(DETAIL_ROW_H, DETAIL_LIST_GAP);
                if (is_curr || net.is_saved) && expanded == Some(net.ssid.as_str()) {
                    col.push(DETAIL_ACTION_BAR_H, DETAIL_LIST_GAP);
                }
                if input_ssid == Some(net.ssid.as_str()) {
                    col.push(PASSPHRASE_DRAWER_H, DETAIL_LIST_GAP);
                }
            };
            for &(net, is_curr) in &active_nets {
                push_net(&mut col, net, is_curr);
            }
            if !saved_nets.is_empty() {
                if !active_nets.is_empty() {
                    col.push(DETAIL_SECTION_SPACER, DETAIL_LIST_GAP);
                }
                col.push(DETAIL_SECTION_HEADING_H, DETAIL_LIST_GAP);
                for &(net, is_curr) in &saved_nets {
                    push_net(&mut col, net, is_curr);
                }
            }
            if !other_nets.is_empty() {
                if !active_nets.is_empty() || !saved_nets.is_empty() {
                    col.push(DETAIL_SECTION_SPACER, DETAIL_LIST_GAP);
                }
                col.push(DETAIL_SECTION_HEADING_H, DETAIL_LIST_GAP);
                for &(net, is_curr) in &other_nets {
                    push_net(&mut col, net, is_curr);
                }
            }
            col.total()
        };
        DETAIL_HEADER_H + DETAIL_SECTION_GAP + body_h
    }

    /// Expanded Wi-Fi networks detail view (ADR-0162).
    pub(crate) fn render_wifi_detail_view(
        &mut self,
        f: &mut Frame,
        area: Rect,
        cursor: (f32, f32),
        mouse_down: bool,
        i18n: &Localizer,
        out: &mut ChromeEvents,
    ) {
        let hud = self.panel_colors();
        let type_scale = self.design.typography;
        let original = f.theme();
        let status = self.status.clone();
        let wifi_active = status.wifi_enabled.unwrap_or(false) || status.wifi_ssid.is_some();
        let scan = self.scan_button(f, "tessera-wifi-refresh-btn", wifi_active);
        let is_scanning = scan.scanning;

        // Reconcile transient UI latches with live inventory so an invisible
        // passphrase prompt can never keep swallowing keyboard input.
        if !wifi_active {
            self.clear_wifi_passphrase();
            self.wifi_expanded_ssid = None;
        } else {
            if let Some(ref target) = self.wifi_input_ssid
                && !status.wifi_networks.iter().any(|n| &n.ssid == target)
            {
                self.clear_wifi_passphrase();
            }
            if let Some(ref target) = self.wifi_expanded_ssid
                && !status.wifi_networks.iter().any(|n| &n.ssid == target)
            {
                self.wifi_expanded_ssid = None;
            }
        }

        f.set_theme(themes::hud(&hud));
        f.place(
            "tessera-hud-wifi-detail",
            &chrome_place(area, transparent()),
            |f| {
                f.column()
                    .with_opts(&LayoutOpts {
                        width: area.w,
                        height: area.h,
                        gap: DETAIL_SECTION_GAP,
                        cross: Align::Stretch,
                        ..Default::default()
                    })
                    .show(|f| {
                        let header = render_detail_header(
                            f,
                            area.w,
                            DetailHeaderOpts {
                                back_id: "tessera-wifi-back-btn",
                                back_label: i18n.text(Message::Back),
                                title: i18n.text(Message::Wifi),
                                refresh: Some(scan),
                                power: Some((
                                    "tessera-wifi-power-btn",
                                    self.power_switch_progress(),
                                )),
                            },
                            &hud,
                            type_scale,
                        );
                        if header.back_clicked {
                            self.show_page(Page::Main, out);
                        }
                        if header.refresh_clicked && wifi_active {
                            out.system_actions.push(SystemAction::ScanWifi);
                        }
                        if header.toggle_clicked {
                            if wifi_active {
                                self.clear_wifi_passphrase();
                                self.wifi_expanded_ssid = None;
                            }
                            out.system_actions.push(SystemAction::SetWifi {
                                enabled: !wifi_active,
                            });
                        }

                        let list_h = (area.h - DETAIL_HEADER_H - DETAIL_SECTION_GAP).max(1.0);
                        if !wifi_active {
                            render_detail_empty_state(
                                f,
                                area.w,
                                list_h,
                                Glyph::Wifi.id(),
                                i18n.text(Message::WifiTurnedOff),
                                &hud,
                                type_scale,
                            );
                        } else if status.wifi_networks.is_empty() {
                            let message = if is_scanning {
                                i18n.text(Message::WifiScanning)
                            } else {
                                i18n.text(Message::WifiNoNetworks)
                            };
                            render_detail_empty_state(
                                f,
                                area.w,
                                list_h,
                                Glyph::Wifi.id(),
                                message,
                                &hud,
                                type_scale,
                            );
                        } else {
                            let scrolls = self.page_scrolls(self.wifi_content_height());
                            let list_w = if scrolls {
                                (area.w - SCROLL_GUTTER).max(1.0)
                            } else {
                                area.w
                            };
                            self.render_wifi_sections(
                                f, list_w, scrolls, cursor, mouse_down, &status, &hud, type_scale,
                                i18n, out,
                            );
                        }
                    });
            },
        );
        f.set_theme(original);
    }

    fn render_wifi_sections(
        &mut self,
        f: &mut Frame,
        width: f32,
        scrolls: bool,
        cursor: (f32, f32),
        mouse_down: bool,
        status: &SystemStatus,
        hud: &ControlCenterColors,
        type_scale: TypeScale,
        i18n: &Localizer,
        out: &mut ChromeEvents,
    ) {
        let mut active_nets: Vec<&WifiNetwork> = Vec::new();
        let mut saved_nets: Vec<&WifiNetwork> = Vec::new();
        let mut other_nets: Vec<&WifiNetwork> = Vec::new();

        for net in &status.wifi_networks {
            let is_curr = net.is_connected || status.wifi_ssid.as_deref() == Some(&net.ssid);
            if is_curr {
                active_nets.push(net);
            } else if net.is_saved {
                saved_nets.push(net);
            } else {
                other_nets.push(net);
            }
        }

        let mut render_list = |f: &mut Frame| {
            f.column()
                .with_opts(&LayoutOpts {
                    width,
                    gap: DETAIL_LIST_GAP,
                    cross: Align::Stretch,
                    ..Default::default()
                })
                .show(|f| {
                    if !active_nets.is_empty() {
                        f.for_each(
                            &active_nets,
                            |net| net.ssid.as_str(),
                            |f, net| {
                                self.render_network_item(
                                    f,
                                    width,
                                    cursor,
                                    mouse_down,
                                    net,
                                    true,
                                    status.wifi_state == WifiLinkState::Connecting,
                                    hud,
                                    type_scale,
                                    i18n,
                                    out,
                                );
                            },
                        );
                    }

                    if !saved_nets.is_empty() {
                        if !active_nets.is_empty() {
                            f.spacer(DETAIL_SECTION_SPACER);
                        }
                        render_section_heading(
                            f,
                            width,
                            i18n.text(Message::KnownNetworks),
                            hud,
                            type_scale,
                        );
                        f.for_each(
                            &saved_nets,
                            |net| net.ssid.as_str(),
                            |f, net| {
                                self.render_network_item(
                                    f, width, cursor, mouse_down, net, false, false, hud,
                                    type_scale, i18n, out,
                                );
                            },
                        );
                    }

                    if !other_nets.is_empty() {
                        if !active_nets.is_empty() || !saved_nets.is_empty() {
                            f.spacer(DETAIL_SECTION_SPACER);
                        }
                        render_section_heading(
                            f,
                            width,
                            i18n.text(Message::OtherNetworks),
                            hud,
                            type_scale,
                        );
                        f.for_each(
                            &other_nets,
                            |net| net.ssid.as_str(),
                            |f, net| {
                                self.render_network_item(
                                    f, width, cursor, mouse_down, net, false, false, hud,
                                    type_scale, i18n, out,
                                );
                            },
                        );
                    }
                });
        };
        f.flex(1.0);
        if scrolls {
            f.scroll("tessera-wifi-networks-scroll", render_list);
        } else {
            render_list(f);
        }
    }

    fn render_network_item(
        &mut self,
        f: &mut Frame,
        width: f32,
        cursor: (f32, f32),
        mouse_down: bool,
        net: &WifiNetwork,
        is_curr: bool,
        is_connecting: bool,
        hud: &ControlCenterColors,
        type_scale: TypeScale,
        i18n: &Localizer,
        out: &mut ChromeEvents,
    ) {
        let is_secured = net.security != WifiSecurity::Open;
        let has_drawer = is_curr || net.is_saved;
        // Connected rows toggle their action drawer on row click directly;
        // saved-but-disconnected rows keep a separate disclosure button so
        // clicking the row still connects.
        let show_disclosure = !is_curr && net.is_saved;
        let is_expanded = self.wifi_expanded_ssid.as_deref() == Some(&net.ssid);
        let is_passphrase_open = self.wifi_input_ssid.as_deref() == Some(&net.ssid);

        let card_bg = if is_curr {
            hud.selection_surface
        } else {
            hud.surface_recessed
        };
        let (card_border, card_border_w) = hud.tile_border(is_curr);

        // Compute exact trailing width so the center text column never overflows.
        let mut trailing_w = SIGNAL_W;
        if is_secured {
            trailing_w += LOCK_W + LOCK_GAP;
        }
        if show_disclosure {
            trailing_w += DETAIL_MORE_BTN;
        }
        let label_w =
            (width - DETAIL_ROW_PAD_X - DETAIL_BADGE_SIZE - 10.0 - trailing_w - 10.0).max(48.0);
        let subtitle = network_subtitle(net, is_curr, is_connecting);

        let mut drawer_toggled = false;
        let (row_resp, _) = f
            .row()
            .with_opts(&LayoutOpts {
                width,
                height: DETAIL_ROW_H,
                padding: DETAIL_ROW_PADDING,
                corner_radii: optics_ui::CornerRadii::uniform(12.0),
                bg: card_bg,
                border: card_border,
                border_width: card_border_w,
                cross: Align::Center,
                gap: 10.0,
                ..Default::default()
            })
            .id_label("tessera-wifi-net", &net.ssid)
            .show(|f| {
                render_leading_badge(f, Glyph::Wifi.id(), is_curr, hud);

                let ssid_text = ellipsize(f, &net.ssid, type_scale.body, label_w);
                let sub_text = ellipsize(f, &subtitle, type_scale.footnote, label_w);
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
                        display_label(f, &ssid_text, type_scale.body);
                        f.set_theme(themes::hud(hud).with_fg(if is_curr || is_connecting {
                            hud.accent_text
                        } else {
                            hud.text_muted
                        }));
                        secondary_label(f, &sub_text, type_scale.footnote);
                        f.flex(1.0);
                        f.spacer(0.0);
                    });

                f.row()
                    .with_opts(&LayoutOpts {
                        cross: Align::Center,
                        gap: 0.0,
                        ..Default::default()
                    })
                    .show(|f| {
                        if is_secured {
                            f.set_theme(themes::hud(hud).with_fg(hud.text_muted));
                            f.icon(Glyph::NetworkLock.id(), LOCK_W);
                            f.spacer(LOCK_GAP);
                        }

                        render_signal_bars(f, net.signal_bars, is_curr, hud);

                        if show_disclosure
                            && render_disclosure_btn(
                                f,
                                "tessera-wifi-more-btn",
                                "Network options",
                                is_expanded,
                                hud,
                            )
                        {
                            drawer_toggled = true;
                        }
                    });
            });

        if drawer_toggled || (row_resp.clicked && is_curr) {
            if is_expanded {
                self.wifi_expanded_ssid = None;
            } else {
                self.wifi_expanded_ssid = Some(net.ssid.clone());
                self.clear_wifi_passphrase();
            }
        } else if row_resp.clicked {
            if net.security == WifiSecurity::Open || net.is_saved {
                self.wifi_expanded_ssid = None;
                self.clear_wifi_passphrase();
                out.system_actions.push(SystemAction::ConnectWifi {
                    ssid: net.ssid.clone(),
                    passphrase: None,
                });
            } else if is_passphrase_open {
                self.clear_wifi_passphrase();
            } else {
                self.open_wifi_passphrase(net.ssid.clone());
            }
        }

        if has_drawer && self.wifi_expanded_ssid.as_deref() == Some(&net.ssid) {
            self.render_network_action_drawer(f, width, net, is_curr, hud, type_scale, i18n, out);
        }

        if self.wifi_input_ssid.as_deref() == Some(&net.ssid) {
            self.render_passphrase_drawer(
                f, width, cursor, mouse_down, net, hud, type_scale, i18n, out,
            );
        }
    }

    fn render_network_action_drawer(
        &mut self,
        f: &mut Frame,
        width: f32,
        net: &WifiNetwork,
        is_curr: bool,
        hud: &ControlCenterColors,
        type_scale: TypeScale,
        i18n: &Localizer,
        out: &mut ChromeEvents,
    ) {
        let mut action_count = 0usize;
        if is_curr {
            action_count += 1;
        }
        if net.is_saved {
            action_count += 2;
        }
        if action_count == 0 {
            return;
        }

        let gap = 6.0;
        let inner_w = (width - 16.0).max(60.0);
        let btn_w = ((inner_w - gap * (action_count.saturating_sub(1) as f32))
            / action_count as f32)
            .max(48.0);

        f.row()
            .with_opts(&LayoutOpts {
                width,
                height: DETAIL_ACTION_BAR_H,
                padding: optics_ui::Insets::xy(8.0, 5.0),
                corner_radii: optics_ui::CornerRadii::uniform(10.0),
                bg: hud.surface,
                cross: Align::Center,
                gap,
                ..Default::default()
            })
            .show(|f| {
                if is_curr
                    && render_action_pill(
                        f,
                        "tessera-wifi-disconn",
                        i18n.text(Message::Disconnect),
                        btn_w,
                        hud.surface_recessed,
                        hud.text,
                        hud,
                        type_scale,
                    )
                {
                    self.wifi_expanded_ssid = None;
                    out.system_actions.push(SystemAction::DisconnectWifi);
                }

                if net.is_saved {
                    let (bg, fg) = if net.auto_connect {
                        (hud.selection_surface, hud.accent_text)
                    } else {
                        (hud.surface_recessed, hud.text_muted)
                    };
                    if render_action_pill(
                        f,
                        "tessera-wifi-autoconn",
                        i18n.text(Message::AutoJoin),
                        btn_w,
                        bg,
                        fg,
                        hud,
                        type_scale,
                    ) {
                        out.system_actions.push(SystemAction::SetWifiAutoConnect {
                            ssid: net.ssid.clone(),
                            auto_connect: !net.auto_connect,
                        });
                    }

                    if render_action_pill(
                        f,
                        "tessera-wifi-forget",
                        i18n.text(Message::Forget),
                        btn_w,
                        hud.surface_recessed,
                        hud.text_muted,
                        hud,
                        type_scale,
                    ) {
                        self.wifi_expanded_ssid = None;
                        out.system_actions.push(SystemAction::ForgetWifi {
                            ssid: net.ssid.clone(),
                        });
                    }
                }
            });
    }

    fn render_passphrase_drawer(
        &mut self,
        f: &mut Frame,
        width: f32,
        cursor: (f32, f32),
        mouse_down: bool,
        net: &WifiNetwork,
        hud: &ControlCenterColors,
        type_scale: TypeScale,
        i18n: &Localizer,
        out: &mut ChromeEvents,
    ) {
        let inner_w = (width - 20.0).max(80.0);
        // Padding: left 10, right 6; lock 14 + gap 8; gap 6 + eye button 26.
        let text_area_w = (inner_w - 10.0 - 6.0 - 14.0 - 8.0 - 6.0 - EYE_BTN_SIZE).max(40.0);
        let available = (text_area_w - 3.0).max(1.0);
        let font_size = type_scale.body;

        let raw = self.wifi_input_field.text().to_owned();
        let raw_sel = self.wifi_input_field.selection_range();
        let raw_cursor = self.wifi_input_field.cursor_byte();
        let preedit = self.wifi_input_field.preedit_text().map(str::to_owned);
        let show_plain = self.wifi_show_password;

        let PassphraseDisplay {
            text: display,
            cursor: disp_cursor,
            selection: disp_sel,
            preedit: disp_preedit,
        } = build_passphrase_display(&raw, raw_cursor, raw_sel, preedit.as_deref(), show_plain);

        // Maintain a grapheme-aligned horizontal scroll window so overflowing
        // passphrases never clip into the trailing eye toggle and the caret
        // stays in view.
        let prev_vis_start = self.wifi_input_scroll_byte;
        let mut vis_start = self
            .wifi_input_scroll_byte
            .min(disp_cursor)
            .min(display.len());
        vis_start = floor_grapheme_boundary(&display, vis_start);
        while vis_start < disp_cursor
            && f.measure_text(&display[vis_start..disp_cursor], font_size)
                .width
                > available
        {
            let step = display[vis_start..]
                .graphemes(true)
                .next()
                .map_or(1, str::len);
            vis_start = (vis_start + step).min(disp_cursor);
        }
        while vis_start > 0 {
            let prev = display[..vis_start]
                .grapheme_indices(true)
                .next_back()
                .map_or(0, |(i, _)| i);
            if f.measure_text(&display[prev..], font_size).width <= available {
                vis_start = prev;
            } else {
                break;
            }
        }
        let mut vis_end = disp_cursor;
        for (i, g) in display[disp_cursor..].grapheme_indices(true) {
            let candidate = disp_cursor + i + g.len();
            if f.measure_text(&display[vis_start..candidate], font_size)
                .width
                <= available
            {
                vis_end = candidate;
            } else {
                break;
            }
        }
        self.wifi_input_scroll_byte = vis_start;

        let visible_text = &display[vis_start..vis_end];
        let target_caret_x = f
            .measure_text(&display[vis_start..disp_cursor], font_size)
            .width
            .clamp(0.0, available);
        self.wifi_caret_target_x = target_caret_x;
        if self.wifi_caret_snap || self.reduced_motion || vis_start != prev_vis_start {
            self.wifi_caret_x = target_caret_x;
            self.wifi_caret_snap = false;
        }
        let caret_x = self.wifi_caret_x.clamp(0.0, available);
        let caret_h = (font_size * 1.25).clamp(14.0, 20.0);
        let caret_alpha = wifi_caret_alpha(self.wifi_caret_phase, self.reduced_motion);

        // Compute spans via prefix differences so kerning never drifts.
        let measure_span = |f: &Frame, range: std::ops::Range<usize>| -> Option<(f32, f32)> {
            let s = range.start.clamp(vis_start, vis_end);
            let e = range.end.clamp(vis_start, vis_end);
            if e > s {
                let sx = f.measure_text(&display[vis_start..s], font_size).width;
                let ex = f.measure_text(&display[vis_start..e], font_size).width;
                let sw = (ex - sx).max(0.0);
                (sw > 0.0).then_some((sx, sw))
            } else {
                None
            }
        };
        let sel_span = (!disp_sel.is_empty())
            .then(|| measure_span(f, disp_sel.clone()))
            .flatten();
        let preedit_span = disp_preedit.and_then(|r| measure_span(f, r));
        let show_caret = disp_sel.is_empty() && caret_alpha > 0.01;

        let mut toggle_clicked = false;
        let mut field_rect = Rect {
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
        };
        let mut field_pressed = false;
        let mut field_hovered = false;

        f.column()
            .with_opts(&LayoutOpts {
                width,
                height: PASSPHRASE_DRAWER_H,
                padding: optics_ui::Insets::all(10.0),
                corner_radii: optics_ui::CornerRadii::uniform(12.0),
                bg: hud.surface_recessed,
                gap: 8.0,
                cross: Align::Stretch,
                ..Default::default()
            })
            .show(|f| {
                f.row()
                    .with_opts(&LayoutOpts {
                        width: inner_w,
                        height: PASSPHRASE_FIELD_H,
                        padding: optics_ui::Insets::trbl(0.0, 6.0, 0.0, 10.0),
                        corner_radii: optics_ui::CornerRadii::uniform(8.0),
                        bg: hud.surface,
                        border: hud.accent.with_alpha(150),
                        border_width: 1.5,
                        cross: Align::Center,
                        gap: 0.0,
                        ..Default::default()
                    })
                    .show(|f| {
                        f.set_theme(themes::hud(hud).with_fg(hud.accent_text));
                        f.icon(Glyph::NetworkLock.id(), 14.0);
                        f.spacer(8.0);

                        let (resp, _) = f
                            .row()
                            .with_opts(&LayoutOpts {
                                width: text_area_w,
                                height: PASSPHRASE_FIELD_H - 4.0,
                                cross: Align::Center,
                                style: optics_ui::Style::new()
                                    .with_bg_hover(Color::TRANSPARENT)
                                    .with_bg_pressed(Color::TRANSPARENT),
                                ..Default::default()
                            })
                            .id_label(
                                "tessera-wifi-passphrase-field",
                                i18n.text(Message::WifiPassword),
                            )
                            .show(|f| {
                                let viewport_h = PASSPHRASE_FIELD_H - 4.0;
                                f.stack().width(text_area_w).height(viewport_h).show(|f| {
                                    if let Some((sx, sw)) = sel_span {
                                        f.row()
                                            .with_opts(&LayoutOpts {
                                                width: text_area_w,
                                                height: viewport_h,
                                                cross: Align::Center,
                                                ..Default::default()
                                            })
                                            .show(|f| {
                                                if sx > 0.1 {
                                                    f.spacer(sx);
                                                }
                                                f.row()
                                                    .with_opts(&LayoutOpts {
                                                        width: sw.min(text_area_w - sx),
                                                        height: caret_h,
                                                        corner_radii:
                                                            optics_ui::CornerRadii::uniform(3.0),
                                                        bg: hud.selection_surface,
                                                        ..Default::default()
                                                    })
                                                    .empty();
                                            });
                                    }

                                    f.row()
                                        .with_opts(&LayoutOpts {
                                            width: text_area_w,
                                            height: viewport_h,
                                            cross: Align::Center,
                                            ..Default::default()
                                        })
                                        .show(|f| {
                                            if display.is_empty() {
                                                f.set_theme(
                                                    themes::hud(hud).with_fg(hud.text_muted),
                                                );
                                                secondary_label(
                                                    f,
                                                    i18n.text(Message::EnterPasswordPlaceholder),
                                                    font_size,
                                                );
                                            } else {
                                                f.set_theme(themes::hud(hud).with_fg(hud.text));
                                                secondary_label(f, visible_text, font_size);
                                            }
                                        });

                                    if let Some((px, pw)) = preedit_span {
                                        f.column()
                                            .with_opts(&LayoutOpts {
                                                width: text_area_w,
                                                height: viewport_h,
                                                ..Default::default()
                                            })
                                            .show(|f| {
                                                let top = ((viewport_h + caret_h) * 0.5)
                                                    .min(viewport_h - 1.5);
                                                if top > 0.1 {
                                                    f.spacer(top);
                                                }
                                                f.row()
                                                    .with_opts(&LayoutOpts {
                                                        width: text_area_w,
                                                        height: 1.5,
                                                        ..Default::default()
                                                    })
                                                    .show(|f| {
                                                        if px > 0.1 {
                                                            f.spacer(px);
                                                        }
                                                        f.row()
                                                            .with_opts(&LayoutOpts {
                                                                width: pw.min(
                                                                    (text_area_w - px).max(0.0),
                                                                ),
                                                                height: 1.5,
                                                                bg: hud.accent_text,
                                                                ..Default::default()
                                                            })
                                                            .empty();
                                                    });
                                            });
                                    }

                                    if show_caret {
                                        f.row()
                                            .with_opts(&LayoutOpts {
                                                width: text_area_w,
                                                height: viewport_h,
                                                cross: Align::Center,
                                                ..Default::default()
                                            })
                                            .show(|f| {
                                                if caret_x > 0.1 {
                                                    f.spacer(caret_x);
                                                }
                                                f.row()
                                                    .with_opts(&LayoutOpts {
                                                        width: 1.75,
                                                        height: caret_h,
                                                        corner_radii:
                                                            optics_ui::CornerRadii::uniform(0.9),
                                                        bg: hud.accent_text.with_alpha(
                                                            (caret_alpha * 255.0).round() as u8,
                                                        ),
                                                        ..Default::default()
                                                    })
                                                    .empty();
                                            });
                                    }
                                });
                            });
                        field_rect = resp.rect;
                        field_pressed = resp.pressed;
                        field_hovered = resp.hovered;

                        f.spacer(6.0);

                        toggle_clicked = inline_action(
                            f,
                            "tessera-wifi-toggle-password-btn",
                            if show_plain {
                                i18n.text(Message::HidePassword)
                            } else {
                                i18n.text(Message::ShowPassword)
                            },
                            LayoutOpts {
                                width: EYE_BTN_SIZE,
                                height: EYE_BTN_SIZE,
                                corner_radii: optics_ui::CornerRadii::uniform(6.0),
                                cross: Align::Center,
                                align: Align::Center,
                                ..Default::default()
                            },
                            if show_plain {
                                hud.accent_text
                            } else {
                                hud.text_muted
                            },
                            if show_plain {
                                hud.accent_text
                            } else {
                                hud.text
                            },
                            |f| {
                                let glyph = if show_plain {
                                    Glyph::EyeOff
                                } else {
                                    Glyph::Eye
                                };
                                f.icon(glyph.id(), 14.0);
                            },
                        )
                        .clicked;
                    });

                f.row()
                    .with_opts(&LayoutOpts {
                        width: inner_w,
                        height: 28.0,
                        cross: Align::Center,
                        gap: 8.0,
                        ..Default::default()
                    })
                    .show(|f| {
                        f.flex(1.0);
                        f.spacer(0.0);

                        if render_action_pill(
                            f,
                            "tessera-wifi-cancel-btn",
                            i18n.text(Message::Cancel),
                            68.0,
                            hud.surface,
                            hud.text_muted,
                            hud,
                            type_scale,
                        ) {
                            self.clear_wifi_passphrase();
                        }

                        if render_action_pill(
                            f,
                            "tessera-wifi-conn-btn",
                            i18n.text(Message::Connect),
                            76.0,
                            hud.accent,
                            hud.accent_foreground,
                            hud,
                            type_scale,
                        ) {
                            let pass = (!self.wifi_input_field.is_empty())
                                .then(|| self.wifi_input_field.take_text());
                            out.system_actions.push(SystemAction::ConnectWifi {
                                ssid: net.ssid.clone(),
                                passphrase: pass,
                            });
                            self.clear_wifi_passphrase();
                        }
                    });
            });

        if field_hovered || self.wifi_input_dragging {
            f.set_cursor_hint(optics_ui::CursorHint::Text);
        }

        if field_rect.w > 0.0 {
            let caret_screen_x = (field_rect.x + caret_x).round() as i32;
            let caret_screen_y = (field_rect.y + (field_rect.h - caret_h) * 0.5).round() as i32;
            self.wifi_input_field.set_caret_rect(Some((
                caret_screen_x,
                caret_screen_y,
                2,
                caret_h.ceil() as i32,
            )));
        }

        if toggle_clicked {
            self.wifi_show_password = !self.wifi_show_password;
            self.wifi_caret_phase = 0.0;
            self.wifi_caret_snap = true;
            self.wifi_input_scroll_byte = 0;
            self.wifi_input_dragging = false;
            self.wifi_last_click = None;
        } else if field_pressed {
            let now = std::time::Instant::now();
            let local_x = (cursor.0 - field_rect.x).max(0.0);
            let is_double_click = self.wifi_last_click.is_some_and(|(at, prev_x)| {
                now.duration_since(at) <= std::time::Duration::from_millis(400)
                    && (local_x - prev_x).abs() <= 6.0
            });
            self.wifi_caret_phase = 0.0;
            self.wifi_caret_snap = true;
            if is_double_click && !raw.is_empty() {
                self.wifi_input_field.select_all();
                self.wifi_input_dragging = false;
                self.wifi_last_click = None;
            } else {
                self.wifi_last_click = Some((now, local_x));
                self.wifi_input_dragging = true;
                if preedit.is_some() {
                    self.wifi_input_field.clear_preedit();
                } else {
                    let raw_pos = hit_test_passphrase(
                        &raw,
                        visible_text,
                        vis_start,
                        show_plain,
                        local_x,
                        |s| f.measure_text(s, font_size).width,
                    );
                    self.wifi_input_field.set_cursor(raw_pos, false);
                }
            }
        } else if self.wifi_input_dragging && mouse_down {
            self.wifi_caret_phase = 0.0;
            self.wifi_caret_snap = true;
            if preedit.is_none() {
                let local_x = (cursor.0 - field_rect.x).max(0.0);
                let raw_pos =
                    hit_test_passphrase(&raw, visible_text, vis_start, show_plain, local_x, |s| {
                        f.measure_text(s, font_size).width
                    });
                self.wifi_input_field.set_cursor(raw_pos, true);
            }
        }
        self.wifi_input_dragging &= mouse_down;
    }
}

fn network_subtitle(net: &WifiNetwork, is_curr: bool, is_connecting: bool) -> String {
    let band = net.frequency_mhz.map(|mhz| {
        if mhz >= 5900 {
            "6 GHz"
        } else if mhz >= 5000 {
            "5 GHz"
        } else {
            "2.4 GHz"
        }
    });
    let mut parts: Vec<&str> = Vec::with_capacity(3);
    if is_connecting {
        parts.push("Connecting…");
    } else if is_curr {
        parts.push("Connected");
    } else if net.is_saved {
        parts.push("Saved");
    }
    if let Some(band) = band {
        parts.push(band);
    } else if !is_curr && !is_connecting && !net.is_saved {
        parts.push(if net.security == WifiSecurity::Open {
            "Open"
        } else {
            "Secured"
        });
    }
    parts.join(" · ")
}

/// Four-bar ascending signal-strength meter drawn from pure layout primitives.
fn render_signal_bars(f: &mut Frame, bars: u8, active: bool, hud: &ControlCenterColors) {
    let filled = bars.clamp(1, 4);
    let active_color = if active { hud.accent_text } else { hud.text };
    let dim_color = hud.text_muted.with_alpha(75);

    f.row()
        .with_opts(&LayoutOpts {
            width: SIGNAL_W,
            height: SIGNAL_HEIGHTS[3],
            gap: BAR_GAP,
            cross: Align::End,
            ..Default::default()
        })
        .show(|f| {
            for (idx, h) in SIGNAL_HEIGHTS.into_iter().enumerate() {
                let is_lit = (idx as u8) < filled;
                f.row()
                    .with_opts(&LayoutOpts {
                        width: BAR_W,
                        height: h,
                        corner_radii: optics_ui::CornerRadii::uniform(BAR_W * 0.5),
                        bg: if is_lit { active_color } else { dim_color },
                        ..Default::default()
                    })
                    .empty();
            }
        });
}

impl ControlCenter {
    pub(in crate::components::control_center) fn open_wifi_passphrase(&mut self, ssid: String) {
        self.wifi_expanded_ssid = None;
        self.wifi_input_ssid = Some(ssid);
        self.wifi_input_field.clear();
        self.wifi_show_password = false;
        self.wifi_caret_phase = 0.0;
        self.wifi_caret_x = 0.0;
        self.wifi_caret_target_x = 0.0;
        self.wifi_caret_snap = true;
        self.wifi_input_dragging = false;
        self.wifi_input_scroll_byte = 0;
        self.wifi_last_click = None;
    }

    pub(in crate::components::control_center) fn clear_wifi_passphrase(&mut self) {
        self.wifi_input_ssid = None;
        self.wifi_input_field.clear();
        self.wifi_show_password = false;
        self.wifi_caret_phase = 0.0;
        self.wifi_caret_x = 0.0;
        self.wifi_caret_target_x = 0.0;
        self.wifi_caret_snap = true;
        self.wifi_input_dragging = false;
        self.wifi_input_scroll_byte = 0;
        self.wifi_last_click = None;
    }

    pub(in crate::components::control_center) fn wifi_passphrase_active(&self) -> bool {
        self.open
            && self.surface == Sheet::Controls
            && self.page == Page::Wifi
            && self.wifi_input_ssid.is_some()
    }

    pub(in crate::components::control_center) fn advance_wifi_caret(
        &mut self,
        dt: f32,
        reduced: bool,
    ) {
        if self.wifi_passphrase_active() {
            if reduced {
                self.wifi_caret_phase = 0.0;
                self.wifi_caret_x = self.wifi_caret_target_x;
            } else {
                self.wifi_caret_phase = (self.wifi_caret_phase + dt) % WIFI_CARET_BLINK_PERIOD;
                self.wifi_caret_x = crate::widgets::motion::approach(
                    self.wifi_caret_x,
                    self.wifi_caret_target_x,
                    45.0,
                    dt,
                    false,
                );
                if (self.wifi_caret_x - self.wifi_caret_target_x).abs() < 0.25 {
                    self.wifi_caret_x = self.wifi_caret_target_x;
                }
            }
        } else {
            self.wifi_caret_phase = 0.0;
            self.wifi_input_dragging = false;
        }
    }

    /// Typing into the Wi-Fi passphrase prompt. Returns whether the key was
    /// consumed: Escape cancels the prompt (or active IME preedit), Return
    /// connects, and editing/navigation keys delegate to `TextField`.
    pub(crate) fn wifi_key_char(&mut self, kc: &KeyChar, out: &mut ChromeEvents) -> bool {
        const KP_ENTER: u32 = 0xff8d;
        const HOME: u32 = 0xff50;
        const END: u32 = 0xff57;
        const DELETE: u32 = 0xffff;
        let Some(ssid) = self.wifi_input_ssid.clone() else {
            return false;
        };
        match kc.keysym {
            tessera_primitives::input::XKB_KEY_Escape => {
                if self.wifi_input_field.composing() {
                    self.wifi_input_field.key(kc);
                    self.wifi_caret_phase = 0.0;
                } else {
                    self.clear_wifi_passphrase();
                }
                true
            }
            tessera_primitives::input::XKB_KEY_Return | KP_ENTER
                if !self.wifi_input_field.composing() =>
            {
                let passphrase =
                    (!self.wifi_input_field.is_empty()).then(|| self.wifi_input_field.take_text());
                out.system_actions
                    .push(SystemAction::ConnectWifi { ssid, passphrase });
                self.clear_wifi_passphrase();
                true
            }
            _ => {
                let before_cursor = self.wifi_input_field.cursor_byte();
                let before_sel = self.wifi_input_field.selection_range();
                let changed = self.wifi_input_field.key(kc);
                let moved = self.wifi_input_field.cursor_byte() != before_cursor
                    || self.wifi_input_field.selection_range() != before_sel;
                let ctrl = kc.mods.has(tessera_primitives::input::Mods::CTRL);
                let nav_or_edit = matches!(
                    kc.keysym,
                    tessera_primitives::input::XKB_KEY_BackSpace
                        | tessera_primitives::input::XKB_KEY_Left
                        | tessera_primitives::input::XKB_KEY_Right
                        | HOME
                        | END
                        | DELETE
                ) || (ctrl
                    && matches!(kc.keysym, 0x61 | 0x41 | 0x75 | 0x55 | 0x77 | 0x57));
                if changed || moved || nav_or_edit {
                    self.wifi_caret_phase = 0.0;
                    true
                } else {
                    false
                }
            }
        }
    }
}

fn floor_grapheme_boundary(text: &str, byte: usize) -> usize {
    let clamped = byte.min(text.len());
    text.grapheme_indices(true)
        .map(|(i, _)| i)
        .take_while(|&i| i <= clamped)
        .last()
        .unwrap_or(0)
}

struct PassphraseDisplay {
    text: String,
    cursor: usize,
    selection: std::ops::Range<usize>,
    preedit: Option<std::ops::Range<usize>>,
}

fn build_passphrase_display(
    raw: &str,
    raw_cursor: usize,
    raw_sel: std::ops::Range<usize>,
    preedit: Option<&str>,
    show_plain: bool,
) -> PassphraseDisplay {
    if show_plain {
        if let Some(p) = preedit {
            let mut shown = raw.to_owned();
            shown.replace_range(raw_sel.clone(), p);
            let start = raw_sel.start;
            let end = start + p.len();
            PassphraseDisplay {
                text: shown,
                cursor: end,
                selection: end..end,
                preedit: Some(start..end),
            }
        } else {
            PassphraseDisplay {
                text: raw.to_owned(),
                cursor: raw_cursor,
                selection: raw_sel,
                preedit: None,
            }
        }
    } else {
        const DOT: char = '•';
        let dot_len = DOT.len_utf8();
        let to_disp = |b: usize| raw[..b.min(raw.len())].graphemes(true).count() * dot_len;
        if let Some(p) = preedit {
            let prefix_g = raw[..raw_sel.start].graphemes(true).count();
            let preedit_g = p.graphemes(true).count();
            let suffix_g = raw[raw_sel.end..].graphemes(true).count();
            let total_g = prefix_g + preedit_g + suffix_g;
            let start = prefix_g * dot_len;
            let end = (prefix_g + preedit_g) * dot_len;
            PassphraseDisplay {
                text: DOT.to_string().repeat(total_g),
                cursor: end,
                selection: end..end,
                preedit: Some(start..end),
            }
        } else {
            let total_g = raw.graphemes(true).count();
            PassphraseDisplay {
                text: DOT.to_string().repeat(total_g),
                cursor: to_disp(raw_cursor),
                selection: to_disp(raw_sel.start)..to_disp(raw_sel.end),
                preedit: None,
            }
        }
    }
}

fn hit_test_passphrase(
    raw: &str,
    visible_text: &str,
    vis_start: usize,
    show_plain: bool,
    local_x: f32,
    width: impl Fn(&str) -> f32,
) -> usize {
    let stops: Vec<usize> = visible_text
        .grapheme_indices(true)
        .map(|(i, _)| i)
        .chain([visible_text.len()])
        .collect();
    let right = stops.partition_point(|&i| width(&visible_text[..i]) < local_x);
    let local_byte = if right == 0 {
        0
    } else if right == stops.len() {
        visible_text.len()
    } else {
        let (a, b) = (stops[right - 1], stops[right]);
        if local_x - width(&visible_text[..a]) < width(&visible_text[..b]) - local_x {
            a
        } else {
            b
        }
    };
    let disp_byte = vis_start + local_byte;
    if show_plain {
        disp_byte.min(raw.len())
    } else {
        let grapheme_idx = disp_byte / '•'.len_utf8();
        raw.grapheme_indices(true)
            .nth(grapheme_idx)
            .map_or(raw.len(), |(i, _)| i)
    }
}
