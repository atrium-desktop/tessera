//! Shared presentation primitives for Control Center detail pages
//! (`Page::Wifi`, `Page::Bluetooth`, `Page::Cast`, `Page::Sound`).
//!
//! Keeping the header chrome, section headings, empty states, leading badges,
//! disclosure toggles, and action pills in one place guarantees visual and
//! geometric parity across every drill-down surface.

use super::*;
use tessera_design::icons::Glyph;

pub(super) const DETAIL_HEADER_H: f32 = 36.0;
pub(super) const DETAIL_ICON_BTN: f32 = 32.0;
pub(super) const DETAIL_SWITCH_W: f32 = 44.0;
pub(super) const DETAIL_SWITCH_H: f32 = 26.0;
pub(super) const DETAIL_SWITCH_KNOB: f32 = 20.0;
pub(super) const DETAIL_ROW_H: f32 = 54.0;
pub(super) const DETAIL_ROW_PAD_LEFT: f32 = 10.0;
pub(super) const DETAIL_ROW_PAD_RIGHT: f32 = 14.0;
pub(super) const DETAIL_ROW_PAD_Y: f32 = 7.0;
pub(super) const DETAIL_ROW_PAD_X: f32 = DETAIL_ROW_PAD_LEFT + DETAIL_ROW_PAD_RIGHT;
pub(super) const DETAIL_ROW_PADDING: optics_ui::Insets = optics_ui::Insets {
    left: DETAIL_ROW_PAD_LEFT,
    right: DETAIL_ROW_PAD_RIGHT,
    top: DETAIL_ROW_PAD_Y,
    bottom: DETAIL_ROW_PAD_Y,
};
pub(super) const DETAIL_BADGE_SIZE: f32 = 32.0;
pub(super) const DETAIL_MORE_BTN: f32 = 26.0;
pub(super) const DETAIL_ACTION_BAR_H: f32 = 38.0;

#[derive(Debug, Default, Clone, Copy)]
pub(super) struct DetailHeaderResult {
    pub(super) back_clicked: bool,
    pub(super) refresh_clicked: bool,
    pub(super) toggle_clicked: bool,
}

pub(super) struct DetailHeaderOpts<'a> {
    pub(super) back_id: &'a str,
    pub(super) back_label: &'a str,
    pub(super) title: &'a str,
    /// Optional `(id, is_scanning)` for the circular refresh/scan button.
    pub(super) refresh: Option<(&'a str, bool)>,
    /// Optional `(id, is_on)` for the trailing pill toggle switch.
    pub(super) power: Option<(&'a str, bool)>,
}

/// Uniform detail-page top bar: circular back icon button, title, optional
/// refresh icon button, and optional sliding-thumb power switch.
pub(super) fn render_detail_header(
    f: &mut Frame,
    width: f32,
    opts: DetailHeaderOpts<'_>,
    hud: &ControlCenterColors,
    type_scale: TypeScale,
) -> DetailHeaderResult {
    let mut result = DetailHeaderResult::default();
    f.row()
        .with_opts(&LayoutOpts {
            width,
            height: DETAIL_HEADER_H,
            cross: Align::Center,
            gap: 8.0,
            ..Default::default()
        })
        .show(|f| {
            let (back_resp, _) = f
                .row()
                .with_opts(&LayoutOpts {
                    width: DETAIL_ICON_BTN,
                    height: DETAIL_ICON_BTN,
                    corner_radii: optics_ui::CornerRadii::uniform(DETAIL_ICON_BTN * 0.5),
                    bg: hud.surface_recessed,
                    cross: Align::Center,
                    ..Default::default()
                })
                .id_label(opts.back_id, opts.back_label)
                .show(|f| {
                    f.centered(DETAIL_ICON_BTN, DETAIL_ICON_BTN, |f| {
                        f.set_theme(themes::hud(hud).with_fg(hud.text));
                        f.icon(Icon::ChevronLeft, 16.0);
                    });
                });
            result.back_clicked = back_resp.clicked;

            f.set_theme(themes::hud(hud).with_fg(hud.text));
            display_label(f, opts.title, type_scale.headline);

            f.flex(1.0);
            f.spacer(0.0);

            if let Some((refresh_id, is_scanning)) = opts.refresh {
                let (refresh_resp, _) = f
                    .row()
                    .with_opts(&LayoutOpts {
                        width: DETAIL_ICON_BTN,
                        height: DETAIL_ICON_BTN,
                        corner_radii: optics_ui::CornerRadii::uniform(DETAIL_ICON_BTN * 0.5),
                        bg: if is_scanning {
                            hud.selection_surface
                        } else {
                            hud.surface_recessed
                        },
                        cross: Align::Center,
                        ..Default::default()
                    })
                    .id_label(refresh_id, "Scan")
                    .show(|f| {
                        f.centered(DETAIL_ICON_BTN, DETAIL_ICON_BTN, |f| {
                            f.set_theme(themes::hud(hud).with_fg(if is_scanning {
                                hud.accent_text
                            } else {
                                hud.text_muted
                            }));
                            f.icon(Glyph::RefreshCw.id(), 15.0);
                        });
                    });
                result.refresh_clicked = refresh_resp.clicked;
            }

            if let Some((power_id, is_on)) = opts.power {
                let (border, border_width) = hud.tile_border(is_on);
                let (toggle_resp, _) = f
                    .row()
                    .with_opts(&LayoutOpts {
                        width: DETAIL_SWITCH_W,
                        height: DETAIL_SWITCH_H,
                        padding: optics_ui::Insets::all(
                            (DETAIL_SWITCH_H - DETAIL_SWITCH_KNOB) * 0.5,
                        ),
                        corner_radii: optics_ui::CornerRadii::uniform(DETAIL_SWITCH_H * 0.5),
                        cross: Align::Center,
                        bg: if is_on {
                            hud.accent
                        } else {
                            hud.surface_recessed
                        },
                        border,
                        border_width,
                        ..Default::default()
                    })
                    .id_label(power_id, "Power")
                    .show(|f| {
                        if is_on {
                            f.flex(1.0);
                            f.spacer(0.0);
                        }
                        f.row()
                            .with_opts(&LayoutOpts {
                                width: DETAIL_SWITCH_KNOB,
                                height: DETAIL_SWITCH_KNOB,
                                corner_radii: optics_ui::CornerRadii::uniform(
                                    DETAIL_SWITCH_KNOB * 0.5,
                                ),
                                bg: if is_on {
                                    hud.accent_foreground
                                } else {
                                    hud.text_muted
                                },
                                ..Default::default()
                            })
                            .empty();
                    });
                result.toggle_clicked = toggle_resp.clicked;
            }
        });
    result
}

pub(super) fn render_section_heading(
    f: &mut Frame,
    width: f32,
    title: &str,
    hud: &ControlCenterColors,
    type_scale: TypeScale,
) {
    f.set_theme(themes::hud(hud).with_fg(hud.text_muted));
    f.row()
        .with_opts(&LayoutOpts {
            width,
            height: 20.0,
            padding: optics_ui::Insets::xy(4.0, 0.0),
            cross: Align::Center,
            ..Default::default()
        })
        .show(|f| {
            secondary_label(f, title, type_scale.footnote);
        });
}

pub(super) fn render_detail_empty_state(
    f: &mut Frame,
    width: f32,
    height: f32,
    icon: IconId,
    message: &str,
    hud: &ControlCenterColors,
    type_scale: TypeScale,
) {
    f.column()
        .with_opts(&LayoutOpts {
            width,
            height,
            gap: 10.0,
            cross: Align::Center,
            ..Default::default()
        })
        .show(|f| {
            f.flex(1.0);
            f.spacer(0.0);
            f.set_theme(themes::hud(hud).with_fg(hud.text_muted));
            f.icon(icon, 28.0);
            display_label(f, message, type_scale.body);
            f.flex(1.0);
            f.spacer(0.0);
        });
}

pub(super) fn render_leading_badge(
    f: &mut Frame,
    icon: IconId,
    active: bool,
    hud: &ControlCenterColors,
) {
    f.row()
        .with_opts(&LayoutOpts {
            width: DETAIL_BADGE_SIZE,
            height: DETAIL_BADGE_SIZE,
            corner_radii: optics_ui::CornerRadii::uniform(DETAIL_BADGE_SIZE * 0.5),
            bg: if active { hud.accent } else { hud.surface },
            cross: Align::Center,
            ..Default::default()
        })
        .show(|f| {
            f.centered(DETAIL_BADGE_SIZE, DETAIL_BADGE_SIZE, |f| {
                f.set_theme(themes::hud(hud).with_fg(if active {
                    hud.accent_foreground
                } else {
                    hud.text_muted
                }));
                f.icon(icon, 16.0);
            });
        });
}

pub(super) fn render_disclosure_btn(
    f: &mut Frame,
    id: &str,
    label: &str,
    expanded: bool,
    hud: &ControlCenterColors,
) -> bool {
    let (resp, _) = f
        .row()
        .with_opts(&LayoutOpts {
            width: DETAIL_MORE_BTN,
            height: DETAIL_MORE_BTN,
            corner_radii: optics_ui::CornerRadii::uniform(DETAIL_MORE_BTN * 0.5),
            bg: if expanded {
                hud.surface
            } else {
                Color::TRANSPARENT
            },
            cross: Align::Center,
            ..Default::default()
        })
        .id_label(id, label)
        .show(|f| {
            f.centered(DETAIL_MORE_BTN, DETAIL_MORE_BTN, |f| {
                f.set_theme(themes::hud(hud).with_fg(if expanded {
                    hud.text
                } else {
                    hud.text_muted
                }));
                f.icon(
                    if expanded {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronRight
                    },
                    14.0,
                );
            });
        });
    resp.clicked
}

pub(super) fn render_action_pill(
    f: &mut Frame,
    id: &str,
    label: &str,
    width: f32,
    bg: Color,
    fg: Color,
    hud: &ControlCenterColors,
    type_scale: TypeScale,
) -> bool {
    let text = ellipsize(f, label, type_scale.footnote, (width - 12.0).max(20.0));
    let (resp, _) = f
        .row()
        .with_opts(&LayoutOpts {
            width,
            height: 28.0,
            corner_radii: optics_ui::CornerRadii::uniform(8.0),
            bg,
            cross: Align::Center,
            ..Default::default()
        })
        .id_label(id, label)
        .show(|f| {
            f.flex(1.0);
            f.spacer(0.0);
            f.set_theme(themes::hud(hud).with_fg(fg));
            display_label(f, &text, type_scale.footnote);
            f.flex(1.0);
            f.spacer(0.0);
        });
    resp.clicked
}
