//! The controls card's header: account, battery and session-level
//! actions — open Settings, lock, and the power menu — plus the session strip
//! the power button discloses.

use super::*;
use tessera_design::icons::Glyph;

/// One icon-only header action.
#[derive(Clone, Copy)]
enum HeaderAction {
    Settings,
    Lock,
    Power,
}

impl Dial {
    /// The header row: a compact persona (portrait, display name, account and
    /// host), a read-only battery gauge and three right-aligned actions.
    pub(crate) fn render_header(
        &mut self,
        f: &mut Frame,
        rect: Rect,
        cursor: (f32, f32),
        i18n: &Localizer,
        out: &mut ChromeEvents,
    ) {
        let hud = self.panel_colors();
        let type_scale = self.design.typography;
        let base = themes::hud(&hud);
        let muted = themes::hud_muted(base, &hud);
        let original = f.theme();

        self.render_avatar(f, Self::avatar_center(rect));

        let buttons_w = HEADER_BUTTON * 3.0 + 6.0 * 2.0;
        let text_x = rect.x + AVATAR_SLOT + 12.0;
        let available = (rect.x + rect.w - buttons_w - 12.0 - text_x).max(1.0);
        let mut text_w = available;
        let mut show_account = true;
        if let Some(battery) = self.status.battery {
            let percent = format!("{}%", battery.percent);
            let width = 26.5 + measure(f, "100%", type_scale.footnote).ceil();
            if available >= width {
                // Fold the gauge onto the second line before squeezing the name.
                show_account = available >= width + 12.0 + 88.0;
                if show_account {
                    text_w -= width + 12.0;
                }
                let gauge = Rect {
                    x: if show_account {
                        text_x + available - width
                    } else {
                        text_x
                    },
                    y: rect.y
                        + if show_account {
                            (rect.h - 20.0) * 0.5
                        } else {
                            rect.h - 22.0
                        },
                    w: width,
                    h: 20.0,
                };
                let color = if self.status.power.power_saver {
                    hud.accent_text
                } else {
                    hud.text_muted
                };
                let fill_color = if battery.charging {
                    self.design.colors.validation
                } else {
                    color
                };
                f.set_theme(base.with_fg(color));
                f.place("dial-battery", &chrome_place(gauge, transparent()), |f| {
                    f.row()
                        .width(width)
                        .height(gauge.h)
                        .cross(Align::Center)
                        .show(|f| {
                            battery::battery_gauge(f, battery, color, fill_color);
                            f.spacer(6.0);
                            f.set_theme(muted);
                            secondary_label(f, &percent, type_scale.footnote);
                        });
                });
                if battery.charging {
                    battery::battery_charging_bolt(
                        f,
                        (gauge.x, gauge.y),
                        gauge.h,
                        hud.surface,
                        hud.text,
                    );
                }
                if contains(gauge, cursor.0, cursor.1) {
                    self.hover_tip(Tip::Battery, gauge);
                }
            }
        }
        let name = ellipsize(f, &self.profile.display_name, type_scale.headline, text_w);
        let mut account = format!("@{}", self.profile.username);
        if !self.profile.hostname.is_empty() {
            account.push_str(" · ");
            account.push_str(&self.profile.hostname);
        }
        let account = ellipsize(f, &account, type_scale.footnote, text_w);
        f.set_theme(base);
        f.place(
            "dial-persona",
            &chrome_place(
                Rect {
                    x: text_x,
                    y: rect.y,
                    w: text_w,
                    h: rect.h,
                },
                transparent(),
            ),
            |f| {
                f.column()
                    .with_opts(&LayoutOpts {
                        width: text_w,
                        height: rect.h,
                        gap: 2.0,
                        ..Default::default()
                    })
                    .show(|f| {
                        f.flex(1.0);
                        f.spacer(0.0);
                        display_label(f, &name, type_scale.headline);
                        if show_account {
                            f.set_theme(muted);
                            f.label_with(
                                &account,
                                &optics_ui::LabelOpts {
                                    size: type_scale.footnote,
                                    ..Default::default()
                                },
                            );
                        } else {
                            f.spacer(20.0);
                        }
                        f.flex(1.0);
                        f.spacer(0.0);
                    });
            },
        );

        let mut clicked: Option<HeaderAction> = None;
        let mut hovered: Option<(Tip, Rect)> = None;
        let buttons = [
            (
                HeaderAction::Settings,
                Tip::Settings,
                Glyph::Settings.id(),
                i18n.text(Message::Settings),
            ),
            (
                HeaderAction::Lock,
                Tip::Lock,
                // A padlock, not a shield: this locks the session; it does not
                // vouch for security posture (ADR-0080).
                Glyph::Lock.id(),
                i18n.text(Message::LockNow),
            ),
            (
                HeaderAction::Power,
                Tip::Power,
                Glyph::Power.id(),
                i18n.text(Message::PowerAndSession),
            ),
        ];
        let buttons_x = rect.x + rect.w - buttons_w;
        let button_y = rect.y + (rect.h - HEADER_BUTTON) * 0.5;
        for (index, (action, tip, icon, label)) in buttons.into_iter().enumerate() {
            let button = Rect {
                x: buttons_x + index as f32 * (HEADER_BUTTON + 6.0),
                y: button_y,
                w: HEADER_BUTTON,
                h: HEADER_BUTTON,
            };
            let active = matches!(action, HeaderAction::Power) && self.session_open;
            let fg = if active {
                hud.accent_text
            } else {
                hud.text_muted
            };
            f.set_theme(base);
            f.place(
                &format!("dial-header-action-{index}"),
                &chrome_place(button, transparent()),
                |f| {
                    let response = inline_action(
                        f,
                        &format!("dial-header-button-{index}"),
                        label,
                        LayoutOpts {
                            width: button.w,
                            height: button.h,
                            corner_radii: optics_ui::CornerRadii::uniform(button.h * 0.5),
                            cross: Align::Center,
                            align: Align::Center,
                            ..Default::default()
                        },
                        fg,
                        hud.text,
                        |f| f.icon(icon, 18.0),
                    );
                    if response.clicked {
                        clicked = Some(action);
                    }
                    if response.hovered {
                        hovered = Some((tip, button));
                    }
                },
            );
        }
        f.set_theme(original);

        if let Some((tip, anchor)) = hovered {
            self.hover_tip(tip, anchor);
        }
        match clicked {
            Some(HeaderAction::Settings) => {
                out.spawn = Some(tessera_desktop::app::settings_app::entry(None));
                self.close(out);
            }
            Some(HeaderAction::Lock) => {
                out.lock = true;
                self.close(out);
            }
            Some(HeaderAction::Power) => self.session_open = !self.session_open,
            None => {}
        }
    }

    /// Center of the header avatar inside `header_rect`, reserving the full
    /// outer-ring footprint (`AVATAR_SLOT`) so the ring and its stroke stay
    /// inside the card's `inner` clip rect.
    pub(crate) fn avatar_center(header_rect: Rect) -> (f32, f32) {
        (
            header_rect.x + AVATAR_SLOT * 0.5,
            header_rect.y + header_rect.h * 0.5,
        )
    }

    /// User photo or built-in portrait inside a thin accent ring.
    fn render_avatar(&self, f: &mut Frame, center: (f32, f32)) {
        let hud = self.panel_colors();
        let style = self.design.avatars.for_role(AvatarRole::PersonaHeader);
        render_ring(
            f,
            "dial-avatar-ring",
            center,
            AVATAR_RING_SIZE,
            style.ring,
            style.ring_width,
        );
        let inner = AVATAR_SIZE - 2.0;
        let rect = Rect {
            x: center.0 - inner * 0.5,
            y: center.1 - inner * 0.5,
            w: inner,
            h: inner,
        };
        match &self.avatar {
            Some(avatar) => {
                let texture = avatar.texture().as_raw();
                f.place("dial-avatar", &chrome_place(rect, transparent()), |f| {
                    f.row().with_opts(&sized(inner, inner)).show(|f| {
                        // SAFETY: the portrait owns the texture for the
                        // panel's lifetime and is replaced only between
                        // frames (`reload_avatar_if_ready`). The portrait
                        // texture is already circle-masked; clipping avoids
                        // square corners without drawing a second disc
                        // underneath that would fringe its AA rim.
                        unsafe { f.image_rounded(texture, inner, inner, inner * 0.5) };
                    });
                });
            }
            None => {
                render_disc(f, "dial-avatar-disc", center, inner, style.fallback_surface);
                let original = f.theme();
                f.set_theme(themes::hud(&hud).with_fg(style.fallback_foreground));
                f.place(
                    "dial-avatar-initials",
                    &chrome_place(rect, transparent()),
                    |f| {
                        f.centered(inner, inner, |f| {
                            display_label(f, &self.profile.initials, inner * style.initials_scale);
                        });
                    },
                );
                f.set_theme(original);
            }
        }
    }

    /// Suspend · Restart · Power off. Every action leaves through the
    /// system-level confirmation; the sheet never performs one itself.
    pub(crate) fn render_session_strip(
        &mut self,
        f: &mut Frame,
        rect: Rect,
        i18n: &Localizer,
        out: &mut ChromeEvents,
    ) {
        let hud = self.panel_colors();
        let type_scale = self.design.typography;
        let original = f.theme();
        let actions = [
            (
                SystemAction::Suspend,
                Glyph::Moon.id(),
                i18n.text(Message::Suspend),
            ),
            (
                SystemAction::Reboot,
                Glyph::RotateCw.id(),
                i18n.text(Message::Restart),
            ),
            (
                SystemAction::PowerOff,
                Glyph::Power.id(),
                i18n.text(Message::PowerOff),
            ),
        ];
        let gap = 8.0;
        let button_w = ((rect.w - gap * 2.0) / 3.0).max(1.0);
        let mut chosen: Option<SystemAction> = None;
        f.set_theme(themes::hud(&hud));
        f.place(
            "dial-session-strip",
            &chrome_place(rect, transparent()),
            |f| {
                f.row()
                    .with_opts(&LayoutOpts {
                        width: rect.w,
                        height: rect.h,
                        gap,
                        cross: Align::Center,
                        ..Default::default()
                    })
                    .show(|f| {
                        f.for_each(
                            actions.into_iter().enumerate(),
                            |(index, _)| *index,
                            |f, (_index, (action, icon, label))| {
                                let destructive = matches!(action, SystemAction::PowerOff);
                                let (response, _) = f
                                    .row()
                                    .with_opts(&LayoutOpts {
                                        width: button_w,
                                        height: rect.h,
                                        corner_radii: optics_ui::CornerRadii::uniform(10.0),
                                        gap: 6.0,
                                        padding: optics_ui::Insets::all(8.0),
                                        cross: Align::Center,
                                        bg: if destructive {
                                            hud.selection_surface
                                        } else {
                                            hud.surface_recessed
                                        },
                                        style: tile_still_style(),
                                        ..Default::default()
                                    })
                                    .id_label("dial-session", label)
                                    .show(|f| {
                                        let state = f.response();
                                        let ink = hud.text.lerp(hud.accent_text, state.hover_t);
                                        let alpha = (f32::from(ink.a())
                                            * (1.0 - 0.18 * state.active_t))
                                            .round()
                                            as u8;
                                        f.set_theme(
                                            themes::hud(&hud).with_fg(ink.with_alpha(alpha)),
                                        );
                                        f.flex(1.0);
                                        f.spacer(0.0);
                                        f.icon(icon, 16.0);
                                        display_label(f, label, type_scale.footnote);
                                        f.flex(1.0);
                                        f.spacer(0.0);
                                        f.set_theme(themes::hud(&hud));
                                    });
                                if response.clicked {
                                    chosen = Some(action);
                                }
                            },
                        );
                    });
            },
        );
        f.set_theme(original);
        if let Some(action) = chosen {
            self.request_system_confirm(action, out);
        }
    }
}
