//! The controls card: header, toggles, faders, now playing, and
//! the tray row — or, below the header, one detail page.

use super::*;
use tessera_design::icons::Glyph;

impl ControlCenter {
    pub(crate) fn render_controls_card(
        &mut self,
        f: &mut Frame,
        rect: Rect,
        cursor: (f32, f32),
        i18n: &Localizer,
        out: &mut ChromeEvents,
    ) {
        let hud = self.panel_colors();
        let design = self.design;
        let body = materials::canvas_panel(&design, &hud);
        materials::place_floating(
            f,
            "control-center-controls",
            SurfaceRole::Sheet,
            &design,
            rect,
            f.opacity(),
            body,
            |f| {
                f.column().with_opts(&sized(rect.w, rect.h)).show(|_| {});
            },
        );

        let inner = Rect {
            x: rect.x + layout::CARD_PAD,
            y: rect.y + layout::CARD_PAD,
            w: (rect.w - layout::CARD_PAD * 2.0).max(1.0),
            h: (rect.h - layout::CARD_PAD * 2.0).max(1.0),
        };
        let mut y = inner.y;
        let mut remaining_h = inner.h;
        self.render_header(
            f,
            Rect {
                h: HEADER_H,
                ..inner
            },
            cursor,
            i18n,
            out,
        );
        if !self.open {
            return;
        }
        let header_step = HEADER_H + layout::SECTION_GAP;
        y += header_step;
        remaining_h -= header_step;
        if self.session_open {
            self.render_session_strip(
                f,
                Rect {
                    y,
                    h: SESSION_STRIP_H,
                    ..inner
                },
                i18n,
                out,
            );
            let strip_step = SESSION_STRIP_H + layout::SECTION_GAP;
            y += strip_step;
            remaining_h -= strip_step;
        }
        let body = Rect {
            y,
            h: remaining_h.max(1.0),
            ..inner
        };
        match self.page {
            Page::Main => self.render_main_page(f, body, cursor, i18n, out),
            Page::Wifi => self.render_wifi_detail_view(f, body, i18n, out),
            Page::Bluetooth => self.render_bluetooth_detail_view(f, body, i18n, out),
            Page::Sound => self.render_audio_detail_view(f, body, i18n, out),
            Page::Profiles => self.render_profiles(f, body, i18n, out),
            Page::Cast => self.render_cast_detail_view(f, body, i18n, out),
        }
    }

    fn render_profiles(
        &mut self,
        f: &mut Frame,
        area: Rect,
        i18n: &Localizer,
        out: &mut ChromeEvents,
    ) {
        use super::detail::{DetailHeaderOpts, render_action_pill, render_detail_header};
        let hud = self.panel_colors();
        let scale = self.design.typography;
        let original = f.theme();
        f.set_theme(themes::hud(&hud));
        f.place(
            "control-center-profiles-detail",
            &chrome_place(area, transparent()),
            |f| {
                f.column()
                    .with_opts(&LayoutOpts {
                        width: area.w,
                        height: area.h,
                        gap: 10.,
                        cross: Align::Stretch,
                        ..Default::default()
                    })
                    .show(|f| {
                        let header = render_detail_header(
                            f,
                            area.w,
                            DetailHeaderOpts {
                                back_id: "profiles-back",
                                back_label: i18n.text(Message::Back),
                                title: i18n.text(Message::PowerSession),
                                refresh: None,
                                power: None,
                            },
                            &hud,
                            scale,
                        );
                        if header.back_clicked {
                            self.show_page(Page::Main, out);
                        }
                        f.flex(1.);
                        let list_w = (area.w - SCROLL_GUTTER).max(1.0);
                        f.scroll("power-profiles-scroll", |f| {
                            f.column()
                                .with_opts(&LayoutOpts {
                                    width: list_w,
                                    gap: 6.,
                                    ..Default::default()
                                })
                                .show(|f| {
                                    let profile = &self.status.power_profile;
                                    for (index, name) in profile.available.iter().enumerate() {
                                        let active = *name == profile.name;
                                        if render_action_pill(
                                            f,
                                            &format!("profile-{index}"),
                                            name,
                                            list_w,
                                            if active {
                                                hud.selection_surface
                                            } else {
                                                hud.surface_recessed
                                            },
                                            if active { hud.accent_text } else { hud.text },
                                            &hud,
                                            scale,
                                        ) && !active
                                        {
                                            out.system_actions.push(
                                                SystemAction::SetPowerProfile {
                                                    name: name.clone(),
                                                },
                                            );
                                        }
                                    }
                                });
                        });
                    });
            },
        );
        f.set_theme(original);
    }

    /// The main page. Toggles, faders, and now playing scroll when a short
    /// output caps the card below its natural height, so no control is ever
    /// clipped out of reach. Only the tray stays pinned for stable menu anchors.
    fn render_main_page(
        &mut self,
        f: &mut Frame,
        area: Rect,
        cursor: (f32, f32),
        i18n: &Localizer,
        out: &mut ChromeEvents,
    ) {
        let hud = self.panel_colors();
        let type_scale = self.design.typography;
        let cells = self.sni_cells();
        let (content, tray) = split_tray_row(area, !cells.is_empty());
        let original = f.theme();
        f.set_theme(themes::hud(&hud));
        // A capped card scrolls; its column then leaves a gutter so the
        // scrollbar never sits on top of a tile's disclosure.
        let scrolls = self.controls_natural_height() > self.sheet.card.h + 0.5;
        let column_w = if scrolls {
            (content.w - SCROLL_GUTTER).max(1.0)
        } else {
            content.w
        };
        let render_sections = |this: &mut Self, f: &mut Frame, out: &mut ChromeEvents| {
            f.column()
                .with_opts(&LayoutOpts {
                    width: column_w,
                    gap: layout::SECTION_GAP,
                    cross: Align::Stretch,
                    ..Default::default()
                })
                .show(|f| {
                    this.render_toggle_grid(f, column_w, i18n, out);
                    this.render_faders(f, column_w, hud, type_scale, i18n, out);
                    if this.now_playing.available {
                        this.render_bento_media_card(f, column_w, hud, type_scale, i18n);
                    }
                });
        };
        f.place(
            "control-center-main",
            &chrome_place(content, transparent()),
            |f| {
                if scrolls {
                    f.column()
                        .with_opts(&sized(content.w, content.h))
                        .show(|f| {
                            f.flex(1.0);
                            f.scroll("control-center-main-scroll", |f| {
                                render_sections(self, f, out);
                            });
                        });
                } else {
                    render_sections(self, f, out);
                }
            },
        );
        f.set_theme(original);
        match tray {
            Some(anchor) => self.render_tray_shelf_cells(f, anchor, &cells, 1.0, cursor, i18n),
            None => {
                if let Some(key) = self.menu_open_for.take() {
                    self.close_menu(key);
                }
                self.tray_shelf = None;
                self.tray_page = 0;
            }
        }
    }

    /// Whether the Control Center shows the Cast tile (ADR-0188, ADR-0338).
    ///
    /// Shown only when the optional cast service is reachable or a cast/virtual
    /// display stream is active; default builds without Miracast omit the tile.
    pub(crate) fn show_cast_tile(status: &SystemStatus) -> bool {
        status.cast.service == tessera_desktop::system::CastServiceState::Available
            || status.cast.is_casting()
            || status.cast_streams > 0
            || status.virtual_displays > 0
    }

    /// The second row pairs Cast (when available or active) with three compact
    /// switches. When Cast is absent, the three switches share the row evenly.
    fn render_toggle_grid(
        &mut self,
        f: &mut Frame,
        width: f32,
        i18n: &Localizer,
        out: &mut ChromeEvents,
    ) {
        let hud = self.panel_colors();
        let type_scale = self.design.typography;
        let status = self.status.clone();
        let half = ((width - TILE_GAP) * 0.5).max(1.0);
        let show_cast = Self::show_cast_tile(&status);
        let compact_cast = show_cast && half < 3.0 * 44.0 + 2.0 * TILE_GAP;
        let span = if !show_cast {
            4
        } else if compact_cast {
            3
        } else {
            2
        };
        let compact = if !show_cast {
            (width - TILE_GAP * 2.0) / 3.0
        } else if compact_cast {
            (width - TILE_GAP * 3.0) / 4.0
        } else {
            (half - TILE_GAP * 2.0) / 3.0
        }
        .max(1.0);

        let wifi_on = status.wifi_enabled.unwrap_or(false) || status.wifi_ssid.is_some();
        let wifi_sub = match status.wifi_ssid.as_deref() {
            Some(ssid) => ssid.to_owned(),
            None => i18n
                .text(if wifi_on { Message::On } else { Message::Off })
                .to_owned(),
        };
        let bt_on = status.bluetooth_enabled.unwrap_or(false);
        let bt_sub = Self::bluetooth_tile_subtitle(&status, i18n);
        let dnd_on = status.do_not_disturb;
        let dark_on = !self.design.is_light();
        let dnd_action = if dnd_on {
            Message::DisableDnd
        } else {
            Message::EnableDnd
        };
        let theme_action = if dark_on {
            Message::SwitchToLight
        } else {
            Message::SwitchToDark
        };

        let mut next_page: Option<Page> = None;
        let mut hovered: Option<(Tip, Rect)> = None;
        f.grid(12)
            .width(width)
            .col_gap(TILE_GAP)
            .row_gap(TILE_GAP)
            .show(|f| {
                f.col_span(6);
                let (toggle, expand) = render_expandable_quick_toggle_tile(
                    f,
                    "control-center-wifi",
                    i18n.text(Message::Wifi),
                    &wifi_sub,
                    Glyph::Wifi.id(),
                    wifi_on,
                    (half, TILE_H),
                    hud,
                    type_scale,
                );
                if toggle {
                    out.system_actions
                        .push(SystemAction::SetWifi { enabled: !wifi_on });
                }
                if expand {
                    next_page = Some(Page::Wifi);
                }

                f.col_span(6);
                let (toggle, expand) = render_expandable_quick_toggle_tile(
                    f,
                    "control-center-bluetooth",
                    i18n.text(Message::Bluetooth),
                    &bt_sub,
                    Glyph::bluetooth(bt_on).id(),
                    bt_on,
                    (half, TILE_H),
                    hud,
                    type_scale,
                );
                if toggle {
                    out.system_actions
                        .push(SystemAction::SetBluetooth { enabled: !bt_on });
                }
                if expand {
                    next_page = Some(Page::Bluetooth);
                }

                if show_cast {
                    let cast_on = status.cast_streams > 0
                        || status.virtual_displays > 0
                        || status.cast.is_casting();
                    if compact_cast {
                        f.col_span(span);
                        let cast = render_compact_quick_toggle_tile(
                            f,
                            "control-center-cast",
                            i18n.text(Message::Cast),
                            Glyph::Cast.id(),
                            cast_on,
                            (compact, TILE_H),
                            hud,
                        );
                        if cast.clicked {
                            next_page = Some(Page::Cast);
                        }
                        if cast.hovered {
                            hovered = Some((Tip::Cast, cast.rect));
                        }
                    } else {
                        let cast_sub = Self::cast_tile_subtitle(&status, i18n);
                        f.col_span(6);
                        let (toggle, expand) = render_expandable_quick_toggle_tile(
                            f,
                            "control-center-cast",
                            i18n.text(Message::Cast),
                            &cast_sub,
                            Glyph::Cast.id(),
                            cast_on,
                            (half, TILE_H),
                            hud,
                            type_scale,
                        );
                        if toggle || expand {
                            next_page = Some(Page::Cast);
                        }
                    }
                }
                f.col_span(span);
                let profiles = render_compact_quick_toggle_tile(
                    f,
                    "control-center-profiles",
                    i18n.text(Message::PowerProfile),
                    Glyph::BatteryCharging.id(),
                    false,
                    (compact, TILE_H),
                    hud,
                );
                if profiles.clicked {
                    next_page = Some(Page::Profiles);
                }
                if profiles.hovered {
                    hovered = Some((Tip::Profiles, profiles.rect));
                }

                f.col_span(span);
                let dnd = render_compact_quick_toggle_tile(
                    f,
                    "control-center-dnd",
                    i18n.text(dnd_action),
                    Glyph::Moon.id(),
                    dnd_on,
                    (compact, TILE_H),
                    hud,
                );
                if dnd.clicked {
                    out.system_actions
                        .push(SystemAction::SetDoNotDisturb { enabled: !dnd_on });
                }
                if dnd.hovered {
                    hovered = Some((Tip::Action(dnd_action), dnd.rect));
                }

                f.col_span(span);
                let dark = render_compact_quick_toggle_tile(
                    f,
                    "control-center-dark-mode",
                    i18n.text(theme_action),
                    Glyph::Appearance.id(),
                    dark_on,
                    (compact, TILE_H),
                    hud,
                );
                if dark.clicked
                    && let Some(action) = self.color_scheme_toggle(dark_on)
                {
                    out.settings_actions.push((None, action));
                }
                if dark.hovered {
                    hovered = Some((Tip::Action(theme_action), dark.rect));
                }
            });
        if let Some((tip, anchor)) = hovered {
            self.hover_tip(tip, anchor);
        }
        if let Some(page) = next_page {
            self.show_page(page, out);
        }
    }

    /// The color-scheme flip as a complete preferences transaction, or `None`
    /// before the first settings snapshot (flipping from defaults would reset
    /// the user's other preferences).
    pub(crate) fn color_scheme_toggle(
        &self,
        dark_on: bool,
    ) -> Option<tessera_desktop::settings::SettingsAction> {
        let mut preferences = self.preferences.clone()?;
        preferences.color_scheme = if dark_on {
            tessera_desktop::settings::ColorScheme::Light
        } else {
            tessera_desktop::settings::ColorScheme::Dark
        };
        Some(tessera_desktop::settings::SettingsAction::SetDesktopPreferences { preferences })
    }

    /// Sound, brightness, microphone, and keyboard backlight. A row exists only
    /// when its hardware or service answered: a fader pinned at zero would
    /// claim the machine lacks a device it has (ADR-0216).
    fn render_faders(
        &mut self,
        f: &mut Frame,
        width: f32,
        hud: ControlCenterColors,
        type_scale: TypeScale,
        i18n: &Localizer,
        out: &mut ChromeEvents,
    ) {
        let status = self.status.clone();
        let disclosure = self.has_audio_disclosure();
        if status.volume.is_none()
            && status.brightness.is_none()
            && !self.microphone_visible()
            && status.kbd_brightness.is_none()
        {
            return;
        }
        let mut open_sound = false;
        let (border, border_width) = hud.tile_border(false);
        f.column()
            .with_opts(&LayoutOpts {
                width,
                padding: optics_ui::Insets::xy(0.0, FADER_PAD),
                bg: hud.surface_recessed,
                corner_radii: optics_ui::CornerRadii::uniform(20.0),
                border,
                border_width,
                cross: Align::Stretch,
                ..Default::default()
            })
            .show(|f| {
                if status.volume.is_some() {
                    let sound = render_horizontal_fader(
                        f,
                        "control-center-volume",
                        i18n.text(if status.muted {
                            Message::Muted
                        } else {
                            Message::Sound
                        }),
                        volume_icon(&status),
                        Some(hud.text),
                        status.volume,
                        (0, 100),
                        width,
                        if status.muted {
                            hud.text_muted
                        } else {
                            hud.accent_text
                        },
                        hud,
                        type_scale,
                        disclosure.then_some(i18n.text(Message::Output)),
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
                    open_sound |= sound.expand_clicked;
                }

                // The capture fader is its own row with its own mute: silencing
                // a microphone is a privacy action, never one misclick from
                // silencing playback (ADR-0216).
                if self.microphone_visible() {
                    let label = if status.microphone_active {
                        i18n.text(Message::MicrophoneInUse)
                    } else {
                        status
                            .default_audio_input()
                            .map(|input| input.description.as_str())
                            .unwrap_or_else(|| i18n.text(Message::Microphone))
                    };
                    let mic = render_horizontal_fader(
                        f,
                        "control-center-microphone",
                        label,
                        microphone_icon(&status),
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
                        hud,
                        type_scale,
                        disclosure.then_some(i18n.text(Message::Inputs)),
                    );
                    if let Some(rect) = mic.icon_hovered {
                        self.hover_tip(Tip::Microphone, rect);
                    }
                    if mic.icon_clicked {
                        out.system_actions.push(SystemAction::ToggleMicrophoneMute);
                    }
                    if let Some(level) = mic.level {
                        out.system_actions
                            .push(SystemAction::SetMicrophoneVolume { level });
                    }
                    open_sound |= mic.expand_clicked;
                }

                let width = backlight_width(width, disclosure);
                let paired = self.pair_backlights();
                let mut backlights = |f: &mut Frame| {
                    let width = if paired {
                        (width - TILE_GAP) * 0.5
                    } else {
                        width
                    };
                    if status.brightness.is_some() {
                        let brightness = render_horizontal_fader(
                            f,
                            "control-center-brightness",
                            i18n.text(Message::Brightness),
                            Glyph::Sun.id(),
                            None,
                            status.brightness,
                            (1, 100),
                            width,
                            hud.text,
                            hud,
                            type_scale,
                            None,
                        );
                        if let Some(level) = brightness.level {
                            out.system_actions
                                .push(SystemAction::SetBrightness { level });
                        }
                    }

                    // The keyboard backlight follows the hardware's granularity
                    // (ADR-0168): stepped hardware gets tiers, a fine dimmer a
                    // fader.
                    if let Some(level) = status.kbd_brightness {
                        if let Some(tiers) = status.kbd_brightness_tiers() {
                            let tiers: Vec<Tier> = tiers
                                .iter()
                                .enumerate()
                                .map(|(index, level)| {
                                    Tier::new(
                                        format!(
                                            "{} · {}",
                                            i18n.text(Message::Keyboard),
                                            i18n.text(backlight_label(index, tiers.len()))
                                        ),
                                        *level,
                                    )
                                })
                                .collect();
                            let outcome = render_kbd_backlight_tiers(
                                f,
                                "control-center-kbd-backlight",
                                &tiers,
                                // A preview can already be under the pointer on release.
                                // Only the confirmed hardware step is a no-op.
                                status.kbd_brightness_tier_index(),
                                &self.kbd_backlight_indicator,
                                i18n,
                                width,
                                hud,
                                type_scale,
                            );
                            // A held press scrubs the highlight; releasing off the
                            // control cancels the preview.
                            self.kbd_backlight_preview = if outcome.dragging {
                                outcome.hovered
                            } else {
                                None
                            };
                            if let Some(index) = outcome.clicked
                                && let Some(level) = tiers.get(index).map(|tier| tier.value)
                            {
                                out.system_actions
                                    .push(SystemAction::SetKeyboardBrightness { level });
                            }
                        } else {
                            let kbd = render_horizontal_fader(
                                f,
                                "control-center-kbd-backlight",
                                i18n.text(Message::Keyboard),
                                Glyph::KeyboardBacklight.id(),
                                None,
                                Some(level),
                                (0, 100),
                                width,
                                hud.text,
                                hud,
                                type_scale,
                                None,
                            );
                            if let Some(level) = kbd.level {
                                out.system_actions
                                    .push(SystemAction::SetKeyboardBrightness { level });
                            }
                        }
                    }
                };
                if paired {
                    f.row()
                        .with_opts(&LayoutOpts {
                            width,
                            height: FADER_H,
                            gap: TILE_GAP,
                            ..Default::default()
                        })
                        .show(backlights);
                } else {
                    backlights(f);
                }
            });
        if open_sound {
            self.show_page(Page::Sound, out);
        }
    }
}

/// Split the main page's area into the scrolling content and, when the tray
/// has items, the tray row pinned to the bottom edge.
pub(crate) fn split_tray_row(area: Rect, has_tray: bool) -> (Rect, Option<Rect>) {
    if !has_tray {
        return (area, None);
    }
    let tray_h = TRAY_ROW_H.min(area.h);
    let content_h = (area.h - tray_h - layout::SECTION_GAP).max(1.0);
    (
        Rect {
            h: content_h,
            ..area
        },
        Some(Rect {
            y: area.y + area.h - tray_h,
            h: tray_h,
            ..area
        }),
    )
}
