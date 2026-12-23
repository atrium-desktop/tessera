//! Shared presentation primitives for Control Center detail pages
//! (`Page::Wifi`, `Page::Bluetooth`, `Page::Cast`, `Page::Sound`, `Page::Microphone`).
//!
//! Keeping the header chrome, section headings, empty states, leading badges,
//! disclosure toggles, and action pills in one place guarantees visual and
//! geometric parity across every drill-down surface.

use super::scan::ScanButton;
use super::*;

pub(super) const DETAIL_HEADER_H: f32 = 36.0;
pub(super) const DETAIL_SECTION_GAP: f32 = 10.0;
pub(super) const DETAIL_LIST_GAP: f32 = 6.0;
pub(super) const DETAIL_SECTION_SPACER: f32 = 4.0;
pub(super) const DETAIL_SECTION_HEADING_H: f32 = 20.0;
pub(super) const DETAIL_EMPTY_H: f32 = 140.0;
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
pub(super) const DETAIL_ACTION_PILL_H: f32 = 28.0;

/// Exact height accumulator for a `column` with uniform `gap`, ensuring
/// natural-height measurement matches rendered children without drift.
#[derive(Default)]
pub(super) struct ColumnMeasure {
    height: f32,
    count: usize,
}

impl ColumnMeasure {
    pub(super) fn push(&mut self, item_h: f32, gap: f32) {
        if self.count > 0 {
            self.height += gap;
        }
        self.height += item_h;
        self.count += 1;
    }

    pub(super) fn total(self) -> f32 {
        self.height
    }
}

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
    /// Discovery state for pages with a scan action.
    pub(super) refresh: Option<ScanButton>,
    /// Optional `(id, progress)` (`0.0` = off, `1.0` = on) for the trailing
    /// sliding-thumb power switch.
    pub(super) power: Option<(&'a str, f32)>,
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
            let button = LayoutOpts {
                width: DETAIL_ICON_BTN,
                height: DETAIL_ICON_BTN,
                corner_radii: optics_ui::CornerRadii::uniform(DETAIL_ICON_BTN * 0.5),
                cross: Align::Center,
                align: Align::Center,
                ..Default::default()
            };
            f.set_theme(themes::hud(hud));
            result.back_clicked = inline_action(
                f,
                opts.back_id,
                opts.back_label,
                button,
                hud.text_muted,
                hud.text,
                |f| f.icon(Icon::ChevronLeft, 16.0),
            )
            .clicked;
            display_label(f, opts.title, type_scale.headline);

            f.flex(1.0);
            f.spacer(0.0);

            if let Some(scan) = opts.refresh {
                let fg = if scan.scanning {
                    hud.accent_text
                } else if scan.enabled {
                    hud.text_muted
                } else {
                    hud.text_muted.with_alpha(90)
                };
                result.refresh_clicked = inline_action(
                    f,
                    scan.id,
                    "Scan",
                    LayoutOpts {
                        disabled: !scan.enabled,
                        ..button
                    },
                    fg,
                    if scan.scanning {
                        hud.accent_text
                    } else {
                        hud.text
                    },
                    |f| f.icon(scan.icon, 16.0),
                )
                .clicked;
            }

            if let Some((power_id, progress)) = opts.power {
                let t = progress.clamp(0.0, 1.0);
                let is_on = t >= 0.5;
                let pad = (DETAIL_SWITCH_H - DETAIL_SWITCH_KNOB) * 0.5;
                let travel = (DETAIL_SWITCH_W - DETAIL_SWITCH_KNOB - pad * 2.0).max(0.0);
                let (border, border_width) = hud.tile_border(is_on);
                let (toggle_resp, _) = f
                    .row()
                    .with_opts(&LayoutOpts {
                        width: DETAIL_SWITCH_W,
                        height: DETAIL_SWITCH_H,
                        padding: optics_ui::Insets::all(pad),
                        corner_radii: optics_ui::CornerRadii::uniform(DETAIL_SWITCH_H * 0.5),
                        cross: Align::Center,
                        bg: hud.surface_recessed.lerp(hud.accent, t),
                        border,
                        border_width,
                        style: tile_still_style(),
                        ..Default::default()
                    })
                    .id_label(power_id, "Power")
                    .show(|f| {
                        let state = f.response();
                        let off_knob = hud.text_muted.lerp(hud.text, state.hover_t * 0.45);
                        let lead = t * travel;
                        if lead > 0.01 {
                            f.spacer(lead);
                        }
                        f.row()
                            .with_opts(&LayoutOpts {
                                width: DETAIL_SWITCH_KNOB,
                                height: DETAIL_SWITCH_KNOB,
                                corner_radii: optics_ui::CornerRadii::uniform(
                                    DETAIL_SWITCH_KNOB * 0.5,
                                ),
                                bg: off_knob.lerp(hud.accent_foreground, t),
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
            height: DETAIL_SECTION_HEADING_H,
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
    inline_action(
        f,
        id,
        label,
        LayoutOpts {
            width: DETAIL_MORE_BTN,
            height: DETAIL_MORE_BTN,
            corner_radii: optics_ui::CornerRadii::uniform(DETAIL_MORE_BTN * 0.5),
            cross: Align::Center,
            align: Align::Center,
            ..Default::default()
        },
        hud.text_muted,
        hud.text,
        |f| {
            f.icon(
                if expanded {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronRight
                },
                18.0,
            )
        },
    )
    .clicked
}

fn pill_hover_fg(fg: Color, bg: Color, hud: &ControlCenterColors) -> Color {
    if fg == hud.text_muted {
        hud.text
    } else if fg == hud.accent_foreground {
        fg.lerp(bg, 0.16)
    } else if fg == hud.accent_text {
        fg.lerp(hud.text, 0.35)
    } else if fg == hud.text {
        hud.accent_text
    } else {
        fg.lerp(hud.text, 0.35)
    }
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
    let original = f.theme();
    let text = ellipsize(f, label, type_scale.footnote, (width - 12.0).max(20.0));
    let hover_fg = pill_hover_fg(fg, bg, hud);
    let (resp, _) = f
        .row()
        .with_opts(&LayoutOpts {
            width,
            height: DETAIL_ACTION_PILL_H,
            corner_radii: optics_ui::CornerRadii::uniform(8.0),
            bg,
            cross: Align::Center,
            style: tile_still_style(),
            ..Default::default()
        })
        .id_label(id, label)
        .show(|f| {
            let state = f.response();
            let ink = fg.lerp(hover_fg, state.hover_t);
            let alpha = (f32::from(ink.a()) * (1.0 - 0.18 * state.active_t)).round() as u8;
            f.flex(1.0);
            f.spacer(0.0);
            f.set_theme(themes::hud(hud).with_fg(ink.with_alpha(alpha)));
            display_label(f, &text, type_scale.footnote);
            f.flex(1.0);
            f.spacer(0.0);
        });
    f.set_theme(original);
    resp.clicked
}
