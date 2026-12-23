//! Bluetooth detail page: header, sectioned two-line device list, and inline
//! action drawer — sharing the same detail-page primitives as Wi-Fi.

use super::detail::{
    ColumnMeasure, DETAIL_ACTION_BAR_H, DETAIL_BADGE_SIZE, DETAIL_EMPTY_H, DETAIL_HEADER_H,
    DETAIL_LIST_GAP, DETAIL_MORE_BTN, DETAIL_ROW_H, DETAIL_ROW_PAD_X, DETAIL_ROW_PADDING,
    DETAIL_SECTION_GAP, DETAIL_SECTION_HEADING_H, DETAIL_SECTION_SPACER, DetailHeaderOpts,
    render_action_pill, render_detail_empty_state, render_detail_header, render_disclosure_btn,
    render_leading_badge, render_section_heading,
};
use super::*;
use tessera_design::icons::Glyph;
use tessera_desktop::system::{BluetoothDevice, BluetoothKind};

const PAIR_PILL_W: f32 = 54.0;

impl ControlCenter {
    /// Measure the exact inner height of the Bluetooth detail page (excluding
    /// outer card padding) so the sheet auto-collapses to fit its live list.
    pub(in crate::components::control_center) fn bluetooth_content_height(&self) -> f32 {
        let bt_active = self.status.bluetooth_enabled.unwrap_or(false);
        let body_h = if !bt_active || self.status.bluetooth_devices.is_empty() {
            DETAIL_EMPTY_H
        } else {
            let mut connected = Vec::new();
            let mut paired = Vec::new();
            let mut nearby = Vec::new();
            for device in &self.status.bluetooth_devices {
                if device.connected {
                    connected.push(device);
                } else if device.paired {
                    paired.push(device);
                } else {
                    nearby.push(device);
                }
            }
            let expanded = self.bluetooth_expanded_address.as_deref();
            let mut col = ColumnMeasure::default();
            let push_device = |col: &mut ColumnMeasure, device: &BluetoothDevice| {
                col.push(DETAIL_ROW_H, DETAIL_LIST_GAP);
                if (device.connected || device.paired) && expanded == Some(device.address.as_str())
                {
                    col.push(DETAIL_ACTION_BAR_H, DETAIL_LIST_GAP);
                }
            };
            for device in &connected {
                push_device(&mut col, device);
            }
            if !paired.is_empty() {
                if !connected.is_empty() {
                    col.push(DETAIL_SECTION_SPACER, DETAIL_LIST_GAP);
                }
                col.push(DETAIL_SECTION_HEADING_H, DETAIL_LIST_GAP);
                for device in &paired {
                    push_device(&mut col, device);
                }
            }
            if !nearby.is_empty() {
                if !connected.is_empty() || !paired.is_empty() {
                    col.push(DETAIL_SECTION_SPACER, DETAIL_LIST_GAP);
                }
                col.push(DETAIL_SECTION_HEADING_H, DETAIL_LIST_GAP);
                for device in &nearby {
                    push_device(&mut col, device);
                }
            }
            col.total()
        };
        DETAIL_HEADER_H + DETAIL_SECTION_GAP + body_h
    }

    /// Expanded Bluetooth detail view (ADR-0175): the paired/known peripherals
    /// and the in-range ones, with per-device connect/disconnect/pair/forget
    /// actions — the parity of [`Self::render_wifi_detail_view`].
    pub(crate) fn render_bluetooth_detail_view(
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
        let bt_active = status.bluetooth_enabled.unwrap_or(false);

        let scan = self.scan_button(f, "tessera-bluetooth-refresh-btn", bt_active);
        let is_scanning = scan.scanning;
        if !bt_active {
            self.bluetooth_expanded_address = None;
        } else if let Some(ref target) = self.bluetooth_expanded_address
            && !status
                .bluetooth_devices
                .iter()
                .any(|d| &d.address == target)
        {
            self.bluetooth_expanded_address = None;
        }

        f.set_theme(themes::hud(&hud));
        f.place(
            "tessera-hud-bluetooth-detail",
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
                                back_id: "tessera-bluetooth-back-btn",
                                back_label: i18n.text(Message::Back),
                                title: i18n.text(Message::Bluetooth),
                                refresh: Some(scan),
                                power: status.bluetooth_enabled.map(|_| {
                                    ("tessera-bluetooth-power-btn", self.power_switch_progress())
                                }),
                            },
                            &hud,
                            type_scale,
                        );
                        if header.back_clicked {
                            self.show_page(Page::Main, out);
                        }
                        if header.refresh_clicked && bt_active {
                            out.system_actions.push(SystemAction::ScanBluetooth);
                        }
                        if header.toggle_clicked {
                            if bt_active {
                                self.bluetooth_expanded_address = None;
                            }
                            out.system_actions.push(SystemAction::SetBluetooth {
                                enabled: !bt_active,
                            });
                        }

                        let list_h = (area.h - DETAIL_HEADER_H - DETAIL_SECTION_GAP).max(1.0);
                        if status.bluetooth_enabled.is_none() {
                            render_detail_empty_state(
                                f,
                                area.w,
                                list_h,
                                Glyph::BluetoothOff.id(),
                                "Bluetooth unavailable",
                                &hud,
                                type_scale,
                            );
                        } else if !bt_active {
                            render_detail_empty_state(
                                f,
                                area.w,
                                list_h,
                                Glyph::BluetoothOff.id(),
                                i18n.text(Message::BluetoothTurnedOff),
                                &hud,
                                type_scale,
                            );
                        } else if status.bluetooth_devices.is_empty() {
                            let message = if is_scanning {
                                i18n.text(Message::BluetoothScanning)
                            } else {
                                i18n.text(Message::BluetoothNoDevices)
                            };
                            render_detail_empty_state(
                                f,
                                area.w,
                                list_h,
                                Glyph::Bluetooth.id(),
                                message,
                                &hud,
                                type_scale,
                            );
                        } else {
                            let scrolls = self.page_scrolls(self.bluetooth_content_height());
                            let list_w = if scrolls {
                                (area.w - SCROLL_GUTTER).max(1.0)
                            } else {
                                area.w
                            };
                            self.render_bluetooth_sections(
                                f, list_w, scrolls, &status, &hud, type_scale, i18n, out,
                            );
                        }
                    });
            },
        );
        f.set_theme(original);
    }

    fn render_bluetooth_sections(
        &mut self,
        f: &mut Frame,
        width: f32,
        scrolls: bool,
        status: &SystemStatus,
        hud: &ControlCenterColors,
        type_scale: TypeScale,
        i18n: &Localizer,
        out: &mut ChromeEvents,
    ) {
        let mut connected: Vec<&BluetoothDevice> = Vec::new();
        let mut paired: Vec<&BluetoothDevice> = Vec::new();
        let mut nearby: Vec<&BluetoothDevice> = Vec::new();

        for device in &status.bluetooth_devices {
            if device.connected {
                connected.push(device);
            } else if device.paired {
                paired.push(device);
            } else {
                nearby.push(device);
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
                    if !connected.is_empty() {
                        f.for_each(
                            &connected,
                            |d| d.address.as_str(),
                            |f, device| {
                                self.render_device_item(
                                    f, width, device, hud, type_scale, i18n, out,
                                );
                            },
                        );
                    }

                    if !paired.is_empty() {
                        if !connected.is_empty() {
                            f.spacer(DETAIL_SECTION_SPACER);
                        }
                        render_section_heading(
                            f,
                            width,
                            i18n.text(Message::MyDevices),
                            hud,
                            type_scale,
                        );
                        f.for_each(
                            &paired,
                            |d| d.address.as_str(),
                            |f, device| {
                                self.render_device_item(
                                    f, width, device, hud, type_scale, i18n, out,
                                );
                            },
                        );
                    }

                    if !nearby.is_empty() {
                        if !connected.is_empty() || !paired.is_empty() {
                            f.spacer(DETAIL_SECTION_SPACER);
                        }
                        render_section_heading(
                            f,
                            width,
                            i18n.text(Message::OtherDevices),
                            hud,
                            type_scale,
                        );
                        f.for_each(
                            &nearby,
                            |d| d.address.as_str(),
                            |f, device| {
                                self.render_device_item(
                                    f, width, device, hud, type_scale, i18n, out,
                                );
                            },
                        );
                    }
                });
        };
        f.flex(1.0);
        if scrolls {
            f.scroll("tessera-bluetooth-devices-scroll", render_list);
        } else {
            render_list(f);
        }
    }

    fn render_device_item(
        &mut self,
        f: &mut Frame,
        width: f32,
        device: &BluetoothDevice,
        hud: &ControlCenterColors,
        type_scale: TypeScale,
        i18n: &Localizer,
        out: &mut ChromeEvents,
    ) {
        let has_drawer = device.connected || device.paired;
        // Connected rows toggle their action drawer on row click directly;
        // paired-but-disconnected rows keep a separate disclosure button so
        // clicking the row still connects.
        let show_disclosure = !device.connected && device.paired;
        let is_expanded = self.bluetooth_expanded_address.as_deref() == Some(&device.address);
        let title = if device.name.is_empty() {
            device.address.as_str()
        } else {
            device.name.as_str()
        };
        let subtitle = device_subtitle(device);
        let trailing_space = if show_disclosure {
            DETAIL_MORE_BTN + 10.0
        } else if !has_drawer {
            PAIR_PILL_W + 10.0
        } else {
            0.0
        };
        let label_w =
            (width - DETAIL_ROW_PAD_X - DETAIL_BADGE_SIZE - 10.0 - trailing_space).max(48.0);

        let card_bg = if device.connected {
            hud.selection_surface
        } else {
            hud.surface_recessed
        };
        let (card_border, card_border_w) = hud.tile_border(device.connected);

        let mut drawer_toggled = false;
        let mut pair_clicked = false;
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
            .id_label("tessera-bluetooth-device", title)
            .show(|f| {
                render_leading_badge(f, device_kind_icon(device.kind), device.connected, hud);

                let name_text = ellipsize(f, title, type_scale.body, label_w);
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
                        display_label(f, &name_text, type_scale.body);
                        f.set_theme(themes::hud(hud).with_fg(if device.connected {
                            hud.accent_text
                        } else {
                            hud.text_muted
                        }));
                        secondary_label(f, &sub_text, type_scale.footnote);
                        f.flex(1.0);
                        f.spacer(0.0);
                    });

                if show_disclosure {
                    if render_disclosure_btn(
                        f,
                        "tessera-bluetooth-more-btn",
                        "Device options",
                        is_expanded,
                        hud,
                    ) {
                        drawer_toggled = true;
                    }
                } else if !has_drawer
                    && render_action_pill(
                        f,
                        "tessera-bluetooth-pair",
                        i18n.text(Message::Pair),
                        PAIR_PILL_W,
                        hud.surface,
                        hud.text,
                        hud,
                        type_scale,
                    )
                {
                    pair_clicked = true;
                }
            });

        if drawer_toggled || (row_resp.clicked && device.connected) {
            self.bluetooth_expanded_address = if is_expanded {
                None
            } else {
                Some(device.address.clone())
            };
        } else if pair_clicked || (row_resp.clicked && !device.paired) {
            self.bluetooth_expanded_address = None;
            out.system_actions.push(SystemAction::PairBluetooth {
                address: device.address.clone(),
            });
        } else if row_resp.clicked {
            self.bluetooth_expanded_address = None;
            out.system_actions.push(SystemAction::ConnectBluetooth {
                address: device.address.clone(),
            });
        }

        if has_drawer && self.bluetooth_expanded_address.as_deref() == Some(&device.address) {
            self.render_device_action_drawer(f, width, device, hud, type_scale, i18n, out);
        }
    }

    fn render_device_action_drawer(
        &mut self,
        f: &mut Frame,
        width: f32,
        device: &BluetoothDevice,
        hud: &ControlCenterColors,
        type_scale: TypeScale,
        i18n: &Localizer,
        out: &mut ChromeEvents,
    ) {
        let mut action_count = 0usize;
        if device.connected {
            action_count += 1;
        }
        if device.paired {
            action_count += 1;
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
                if device.connected
                    && render_action_pill(
                        f,
                        "tessera-bluetooth-disconnect",
                        i18n.text(Message::Disconnect),
                        btn_w,
                        hud.surface_recessed,
                        hud.text,
                        hud,
                        type_scale,
                    )
                {
                    self.bluetooth_expanded_address = None;
                    out.system_actions.push(SystemAction::DisconnectBluetooth {
                        address: device.address.clone(),
                    });
                }

                if device.paired
                    && render_action_pill(
                        f,
                        "tessera-bluetooth-forget",
                        i18n.text(Message::Forget),
                        btn_w,
                        hud.surface_recessed,
                        hud.text_muted,
                        hud,
                        type_scale,
                    )
                {
                    self.bluetooth_expanded_address = None;
                    out.system_actions.push(SystemAction::ForgetBluetooth {
                        address: device.address.clone(),
                    });
                }
            });
    }
}

fn device_kind_icon(kind: BluetoothKind) -> IconId {
    match kind {
        BluetoothKind::Audio => Glyph::Headphones.id(),
        BluetoothKind::Input => Glyph::MousePointer.id(),
        BluetoothKind::Computer => Glyph::Monitor.id(),
        _ => Glyph::Bluetooth.id(),
    }
}

fn device_subtitle(device: &BluetoothDevice) -> String {
    let status = if device.connected {
        "Connected"
    } else if device.paired {
        "Paired"
    } else {
        "Not paired"
    };
    let kind = match device.kind {
        BluetoothKind::Audio => Some("Audio"),
        BluetoothKind::Input => Some("Input"),
        BluetoothKind::Phone => Some("Phone"),
        BluetoothKind::Computer => Some("Computer"),
        BluetoothKind::Imaging => Some("Imaging"),
        BluetoothKind::Wearable => Some("Wearable"),
        BluetoothKind::Other => None,
    };
    match kind {
        Some(k) => format!("{status} · {k}"),
        None => status.to_owned(),
    }
}
