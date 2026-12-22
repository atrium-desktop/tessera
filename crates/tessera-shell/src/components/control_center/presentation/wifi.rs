//! Wi-Fi detail page: header, sectioned two-line network list, inline action
//! drawer, and passphrase entry.

use super::detail::{
    DETAIL_ACTION_BAR_H, DETAIL_BADGE_SIZE, DETAIL_HEADER_H, DETAIL_MORE_BTN, DETAIL_ROW_H,
    DETAIL_ROW_PAD_X, DETAIL_ROW_PADDING, DetailHeaderOpts, render_action_pill,
    render_detail_empty_state, render_detail_header, render_disclosure_btn, render_leading_badge,
    render_section_heading,
};
use super::*;
use tessera_design::icons::Glyph;
use tessera_desktop::system::{WifiLinkState, WifiNetwork, WifiSecurity};

const SIGNAL_W: f32 = 16.0;
const LOCK_W: f32 = 13.0;

impl ControlCenter {
    /// Expanded Wi-Fi networks detail view (ADR-0162).
    pub(crate) fn render_wifi_detail_view(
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
        let wifi_active = status.wifi_enabled.unwrap_or(false) || status.wifi_ssid.is_some();
        let is_scanning = status.wifi_state == WifiLinkState::Scanning;

        // Reconcile transient UI latches with live inventory so an invisible
        // passphrase prompt can never keep swallowing keyboard input.
        if !wifi_active {
            self.wifi_input_ssid = None;
            self.wifi_input_passphrase.clear();
            self.wifi_expanded_ssid = None;
        } else {
            if let Some(ref target) = self.wifi_input_ssid
                && !status.wifi_networks.iter().any(|n| &n.ssid == target)
            {
                self.wifi_input_ssid = None;
                self.wifi_input_passphrase.clear();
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
                        gap: 10.0,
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
                                refresh: Some(("tessera-wifi-refresh-btn", is_scanning)),
                                power: Some(("tessera-wifi-power-btn", wifi_active)),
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
                                self.wifi_input_ssid = None;
                                self.wifi_input_passphrase.clear();
                                self.wifi_expanded_ssid = None;
                            }
                            out.system_actions.push(SystemAction::SetWifi {
                                enabled: !wifi_active,
                            });
                        }

                        let list_h = (area.h - DETAIL_HEADER_H - 10.0).max(1.0);
                        if !wifi_active {
                            render_detail_empty_state(
                                f,
                                area.w,
                                list_h,
                                Glyph::Wifi.id(),
                                "Wi-Fi is turned off",
                                &hud,
                                type_scale,
                            );
                        } else if status.wifi_networks.is_empty() {
                            let message = if is_scanning {
                                "Scanning for networks…"
                            } else {
                                "No networks found"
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
                            let list_w = (area.w - SCROLL_GUTTER).max(1.0);
                            self.render_wifi_sections(f, list_w, &status, &hud, type_scale, out);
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
        status: &SystemStatus,
        hud: &ControlCenterColors,
        type_scale: TypeScale,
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

        f.flex(1.0);
        f.scroll("tessera-wifi-networks-scroll", |f| {
            f.column()
                .with_opts(&LayoutOpts {
                    width,
                    gap: 6.0,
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
                                    net,
                                    true,
                                    status.wifi_state == WifiLinkState::Connecting,
                                    hud,
                                    type_scale,
                                    out,
                                );
                            },
                        );
                    }

                    if !saved_nets.is_empty() {
                        if !active_nets.is_empty() {
                            f.spacer(4.0);
                        }
                        render_section_heading(f, width, "Known Networks", hud, type_scale);
                        f.for_each(
                            &saved_nets,
                            |net| net.ssid.as_str(),
                            |f, net| {
                                self.render_network_item(
                                    f, width, net, false, false, hud, type_scale, out,
                                );
                            },
                        );
                    }

                    if !other_nets.is_empty() {
                        if !active_nets.is_empty() || !saved_nets.is_empty() {
                            f.spacer(4.0);
                        }
                        render_section_heading(f, width, "Other Networks", hud, type_scale);
                        f.for_each(
                            &other_nets,
                            |net| net.ssid.as_str(),
                            |f, net| {
                                self.render_network_item(
                                    f, width, net, false, false, hud, type_scale, out,
                                );
                            },
                        );
                    }
                });
        });
    }

    fn render_network_item(
        &mut self,
        f: &mut Frame,
        width: f32,
        net: &WifiNetwork,
        is_curr: bool,
        is_connecting: bool,
        hud: &ControlCenterColors,
        type_scale: TypeScale,
        out: &mut ChromeEvents,
    ) {
        let is_secured = net.security != WifiSecurity::Open;
        let has_drawer = is_curr || net.is_saved;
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
            trailing_w += LOCK_W + 6.0;
        }
        if has_drawer {
            trailing_w += DETAIL_MORE_BTN + 6.0;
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
                        gap: 6.0,
                        ..Default::default()
                    })
                    .show(|f| {
                        if is_secured {
                            f.set_theme(themes::hud(hud).with_fg(hud.text_muted));
                            f.icon(Glyph::Lock.id(), LOCK_W);
                        }

                        render_signal_bars(f, net.signal_bars, is_curr, hud);

                        if has_drawer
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

        if drawer_toggled {
            if is_expanded {
                self.wifi_expanded_ssid = None;
            } else {
                self.wifi_expanded_ssid = Some(net.ssid.clone());
                self.wifi_input_ssid = None;
                self.wifi_input_passphrase.clear();
            }
        } else if row_resp.clicked {
            if is_curr {
                self.wifi_expanded_ssid = if is_expanded {
                    None
                } else {
                    Some(net.ssid.clone())
                };
            } else if net.security == WifiSecurity::Open || net.is_saved {
                self.wifi_expanded_ssid = None;
                self.wifi_input_ssid = None;
                out.system_actions.push(SystemAction::ConnectWifi {
                    ssid: net.ssid.clone(),
                    passphrase: None,
                });
            } else if is_passphrase_open {
                self.wifi_input_ssid = None;
                self.wifi_input_passphrase.clear();
            } else {
                self.wifi_expanded_ssid = None;
                self.wifi_input_ssid = Some(net.ssid.clone());
                self.wifi_input_passphrase.clear();
            }
        }

        if has_drawer && self.wifi_expanded_ssid.as_deref() == Some(&net.ssid) {
            self.render_network_action_drawer(f, width, net, is_curr, hud, type_scale, out);
        }

        if self.wifi_input_ssid.as_deref() == Some(&net.ssid) {
            self.render_passphrase_drawer(f, width, net, hud, type_scale, out);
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
                        "Disconnect",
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
                        "Auto-join",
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
                        "Forget",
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
        net: &WifiNetwork,
        hud: &ControlCenterColors,
        type_scale: TypeScale,
        out: &mut ChromeEvents,
    ) {
        let inner_w = (width - 20.0).max(80.0);
        let masked: String = "•".repeat(self.wifi_input_passphrase.chars().count());
        let field_text = if masked.is_empty() {
            "Enter password…".to_string()
        } else {
            format!("{masked}|")
        };

        f.column()
            .with_opts(&LayoutOpts {
                width,
                padding: optics_ui::Insets::all(10.0),
                corner_radii: optics_ui::CornerRadii::uniform(12.0),
                bg: hud.surface_recessed,
                gap: 8.0,
                cross: Align::Stretch,
                ..Default::default()
            })
            .show(|f| {
                let field_label_w = (inner_w - 38.0).max(40.0);
                let field_display = ellipsize(f, &field_text, type_scale.body, field_label_w);
                f.row()
                    .with_opts(&LayoutOpts {
                        width: inner_w,
                        height: 34.0,
                        padding: optics_ui::Insets::xy(10.0, 0.0),
                        corner_radii: optics_ui::CornerRadii::uniform(8.0),
                        bg: hud.surface,
                        cross: Align::Center,
                        gap: 8.0,
                        ..Default::default()
                    })
                    .show(|f| {
                        f.set_theme(themes::hud(hud).with_fg(hud.accent_text));
                        f.icon(Glyph::Lock.id(), 14.0);
                        f.set_theme(themes::hud(hud).with_fg(
                            if self.wifi_input_passphrase.is_empty() {
                                hud.text_muted
                            } else {
                                hud.text
                            },
                        ));
                        display_label(f, &field_display, type_scale.body);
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
                            "Cancel",
                            68.0,
                            hud.surface,
                            hud.text_muted,
                            hud,
                            type_scale,
                        ) {
                            self.wifi_input_ssid = None;
                            self.wifi_input_passphrase.clear();
                        }

                        if render_action_pill(
                            f,
                            "tessera-wifi-conn-btn",
                            "Connect",
                            76.0,
                            hud.accent,
                            hud.accent_foreground,
                            hud,
                            type_scale,
                        ) {
                            let pass = (!self.wifi_input_passphrase.is_empty())
                                .then(|| std::mem::take(&mut self.wifi_input_passphrase));
                            out.system_actions.push(SystemAction::ConnectWifi {
                                ssid: net.ssid.clone(),
                                passphrase: pass,
                            });
                            self.wifi_input_ssid = None;
                            self.wifi_input_passphrase.clear();
                        }
                    });
            });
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
    let heights = [4.0f32, 7.0, 10.0, 13.0];

    f.row()
        .with_opts(&LayoutOpts {
            width: SIGNAL_W,
            height: 14.0,
            gap: 2.0,
            cross: Align::End,
            ..Default::default()
        })
        .show(|f| {
            for (idx, h) in heights.into_iter().enumerate() {
                let is_lit = (idx as u8) < filled;
                f.row()
                    .with_opts(&LayoutOpts {
                        width: 2.5,
                        height: h,
                        corner_radii: optics_ui::CornerRadii::uniform(1.25),
                        bg: if is_lit { active_color } else { dim_color },
                        ..Default::default()
                    })
                    .empty();
            }
        });
}

impl ControlCenter {
    /// Typing into the Wi-Fi passphrase prompt. Returns whether the key was
    /// consumed: Escape cancels the prompt, Return connects, Backspace
    /// deletes, printable characters append.
    pub(crate) fn wifi_key_char(&mut self, kc: &KeyChar, out: &mut ChromeEvents) -> bool {
        let Some(ssid) = self.wifi_input_ssid.clone() else {
            return false;
        };
        match kc.keysym {
            tessera_primitives::input::XKB_KEY_Escape => {
                self.wifi_input_ssid = None;
                self.wifi_input_passphrase.clear();
            }
            tessera_primitives::input::XKB_KEY_Return => {
                let passphrase = (!self.wifi_input_passphrase.is_empty())
                    .then(|| std::mem::take(&mut self.wifi_input_passphrase));
                out.system_actions
                    .push(SystemAction::ConnectWifi { ssid, passphrase });
                self.wifi_input_ssid = None;
                self.wifi_input_passphrase.clear();
            }
            tessera_primitives::input::XKB_KEY_BackSpace => {
                self.wifi_input_passphrase.pop();
            }
            _ => match kc.ch {
                Some(c) if !c.is_control() => self.wifi_input_passphrase.push(c),
                _ => return false,
            },
        }
        true
    }
}
