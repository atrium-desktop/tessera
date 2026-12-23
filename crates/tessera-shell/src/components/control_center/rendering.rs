use super::*;
use optics_ui::{Icon, IconId};
use tessera_design::icons::Glyph;

/// A deferred row click captured during the menu frame's column closure.
pub(super) enum MenuRowAction {
    Back,
    Descend(i32),
    Click(i32),
}

pub(super) use crate::widgets::geom::contains;
pub(super) use crate::widgets::shapes::render_disc;
pub(super) use crate::widgets::shapes::render_ring;
pub(super) use crate::widgets::tiered::{Tier, TieredIndicator, TieredOutcome, tiered_level};

pub(super) fn volume_icon(status: &SystemStatus) -> IconId {
    if status.muted || status.volume.unwrap_or(0) == 0 {
        Glyph::VolumeX.id()
    } else if status.volume.unwrap_or(0) < 55 {
        Glyph::Volume1.id()
    } else {
        Glyph::Volume2.id()
    }
}

/// The microphone fader's glyph (ADR-0216).
///
/// Two states, not three: a capture device is either being listened to or it is
/// not. There is no "quiet microphone" the way there is a quiet speaker, and a
/// graduated glyph would imply one.
pub(super) fn microphone_icon(status: &SystemStatus) -> IconId {
    if status.microphone_muted || status.microphone_volume == Some(0) {
        Glyph::MicOff.id()
    } else {
        Glyph::Mic.id()
    }
}

pub(super) fn inline_style() -> optics_ui::Style {
    optics_ui::Style::new()
        .with_bg_hover(Color::TRANSPARENT)
        .with_bg_pressed(Color::TRANSPARENT)
}

/// Keep the full hit box and Optics keyboard ring without painting a hover
/// plate behind inline icon controls. Read the pressable's response before any
/// child (even a spacer) replaces the last response.
pub(super) fn inline_action(
    f: &mut Frame,
    id: &str,
    label: &str,
    mut layout: LayoutOpts,
    rest: Color,
    hover: Color,
    draw: impl FnOnce(&mut Frame),
) -> optics_ui::Response {
    let base = f.theme();
    layout.style = inline_style();
    let (response, ()) = f.row().with_opts(&layout).id_label(id, label).show(|f| {
        let state = f.response();
        let fg = rest.lerp(hover, state.hover_t);
        let alpha = (f32::from(fg.a()) * (1.0 - 0.28 * state.active_t)).round() as u8;
        f.set_theme(base.with_fg(fg.with_alpha(alpha)));
        draw(f);
        f.set_theme(base);
    });
    response
}

fn level_button(width: f32) -> LayoutOpts {
    LayoutOpts {
        width,
        height: LEVEL_ICON,
        corner_radii: optics_ui::CornerRadii::uniform(width.min(LEVEL_ICON) * 0.5),
        ..Default::default()
    }
}

/// Quick-toggle tiles keep their tonal surface still on hover (avoiding a loud
/// fill wash over dark surfaces) while inheriting pressed feedback and keyboard
/// focus rings from `control_center_feedback`.
pub(super) fn tile_still_style() -> optics_ui::Style {
    optics_ui::Style::new().with_bg_hover(Color::TRANSPARENT)
}

/// Icon-only preference buttons keep their tonal surface still on hover and
/// respond purely through smooth foreground ink wake-up.
pub(super) fn render_compact_quick_toggle_tile(
    f: &mut Frame,
    id: &str,
    title: &str,
    icon: IconId,
    active: bool,
    size: (f32, f32),
    hud: ControlCenterColors,
) -> optics_ui::Response {
    let original = f.theme();
    let (border, border_width) = hud.tile_border(active);
    let rest_fg = if active {
        hud.accent_text
    } else {
        hud.text_muted
    };
    let hover_fg = if active {
        hud.accent_text.lerp(hud.text, 0.35)
    } else {
        hud.text
    };
    let (response, _) = f
        .row()
        .with_opts(&LayoutOpts {
            width: size.0,
            height: size.1,
            corner_radii: optics_ui::CornerRadii::uniform(20.0),
            bg: if active {
                hud.selection_surface
            } else {
                hud.surface_recessed
            },
            border,
            border_width,
            style: tile_still_style(),
            ..Default::default()
        })
        .id_label(id, title)
        .show(|f| {
            let state = f.response();
            let fg = rest_fg.lerp(hover_fg, state.hover_t);
            let alpha = (f32::from(fg.a()) * (1.0 - 0.18 * state.active_t)).round() as u8;
            f.set_theme(themes::hud(&hud).with_fg(fg.with_alpha(alpha)));
            f.centered(size.0, size.1, |f| f.icon(icon, 22.0));
        });
    f.set_theme(original);
    response
}

pub(super) fn render_expandable_quick_toggle_tile(
    f: &mut Frame,
    id: &str,
    title: &str,
    subtitle: &str,
    icon: IconId,
    active: bool,
    size: (f32, f32),
    hud: ControlCenterColors,
    type_scale: TypeScale,
) -> (bool, bool) {
    let original = f.theme();
    let (border, border_width) = hud.tile_border(active);
    let (bg, icon_fg) = if active {
        (hud.selection_surface, hud.accent_text)
    } else {
        (hud.surface_recessed, hud.text_muted)
    };
    f.set_theme(themes::hud(&hud).with_fg(icon_fg));
    let chevron_id = format!("{id}-chevron");
    let mut chevron_clicked = false;

    let (response, _) = f
        .row()
        .with_opts(&LayoutOpts {
            width: size.0,
            height: size.1,
            padding: optics_ui::Insets::all(10.0),
            corner_radii: optics_ui::CornerRadii::uniform(20.0),
            cross: Align::Center,
            gap: 8.0,
            bg,
            border,
            border_width,
            style: tile_still_style(),
            ..Default::default()
        })
        .id_label(id, title)
        .show(|f| {
            let state = f.response();
            let rest_icon = icon_fg;
            let hover_icon = if active {
                hud.accent_text.lerp(hud.text, 0.35)
            } else {
                hud.text
            };
            f.set_theme(themes::hud(&hud).with_fg(rest_icon.lerp(hover_icon, state.hover_t)));
            f.icon(icon, 22.0);
            let label_w = (size.0 - 20.0 - 22.0 - 8.0 - 28.0 - 8.0).max(1.0);
            let title = ellipsize(f, title, type_scale.body, label_w);
            let subtitle = ellipsize(f, subtitle, type_scale.footnote, label_w);
            f.column()
                .with_opts(&LayoutOpts {
                    width: label_w,
                    height: 36.0,
                    gap: 1.0,
                    cross: Align::Start,
                    ..Default::default()
                })
                .show(|f| {
                    f.flex(1.0);
                    f.spacer(0.0);
                    f.set_theme(themes::hud(&hud).with_fg(hud.text));
                    display_label(f, &title, type_scale.body);
                    f.set_theme(themes::hud(&hud).with_fg(if active {
                        hud.text
                    } else {
                        hud.text_muted
                    }));
                    secondary_label(f, &subtitle, type_scale.footnote);
                    f.flex(1.0);
                    f.spacer(0.0);
                });

            // Chevron expand button
            let chev_resp = inline_action(
                f,
                &chevron_id,
                "Expand",
                LayoutOpts {
                    width: 28.0,
                    height: 36.0,
                    corner_radii: optics_ui::CornerRadii::uniform(14.0),
                    cross: Align::Center,
                    align: Align::Center,
                    ..Default::default()
                },
                hud.text_muted,
                hud.text,
                |f| f.icon(Icon::ChevronRight, 16.0),
            );
            if chev_resp.clicked {
                chevron_clicked = true;
            }
        });
    f.set_theme(original);

    let toggle_clicked = response.clicked && !chevron_clicked;
    (toggle_clicked, chevron_clicked)
}

/// Inline level controls share the same leading icon and fixed value column.
/// The track keeps its width when the reading changes from 9% to 100%.
const LEVEL_ICON: f32 = 30.0;
const LEVEL_PAD: f32 = 7.0;
const LEVEL_GAP: f32 = 6.0;
const LEVEL_VALUE: f32 = 34.0;
const LEVEL_DISCLOSURE: f32 = 26.0;

/// Keep every reading on the same right edge. Backlights have their own
/// card inset, so reserve just the extra space occupied by the audio arrow.
pub(super) fn backlight_width(width: f32, disclosure: bool) -> f32 {
    if disclosure {
        (width - (LEVEL_GAP + LEVEL_DISCLOSURE + LEVEL_PAD - layout::CARD_PAD)).max(1.0)
    } else {
        width
    }
}

/// The chevron has space inside its hit target. A percentage at the end
/// of a row needs the full inset to sit clear of the rounded corner.
fn level_row(width: f32, disclosure: bool) -> (LayoutOpts, f32) {
    let padding = optics_ui::Insets {
        left: LEVEL_PAD,
        right: if disclosure {
            LEVEL_PAD
        } else {
            layout::CARD_PAD
        },
        top: 0.0,
        bottom: 0.0,
    };
    let trailing = if disclosure {
        LEVEL_GAP + LEVEL_DISCLOSURE
    } else {
        0.0
    };
    let fixed =
        padding.left + padding.right + LEVEL_ICON + LEVEL_VALUE + LEVEL_GAP * 2.0 + trailing;
    let row = LayoutOpts {
        width,
        height: FADER_H,
        padding,
        gap: LEVEL_GAP,
        cross: Align::Center,
        ..Default::default()
    };
    (row, (width - fixed).max(1.0))
}

#[test]
fn end_of_row_percentages_keep_the_card_inset_at_compact_widths() {
    for width in [160.0, 178.0, 364.0] {
        let (row, track) = level_row(width, false);
        let value_end = row.padding.left + LEVEL_ICON + row.gap + track + row.gap + LEVEL_VALUE;
        assert_eq!(width - value_end, layout::CARD_PAD);
        assert_eq!(width - value_end, row.padding.right);
        assert!(track >= 60.0);
    }
}

#[test]
fn backlight_and_audio_readings_share_the_same_right_edge() {
    for width in [288.0, 364.0] {
        let reading_end = |width, picker| {
            let (row, track) = level_row(width, picker);
            row.padding.left + LEVEL_ICON + row.gap * 2.0 + track + LEVEL_VALUE
        };
        let audio = reading_end(width, true);
        assert_eq!(audio, reading_end(backlight_width(width, true), false));
        assert_eq!(backlight_width(width, false), width);
    }
}

#[test]
fn physical_steps_have_distinct_labels_in_hardware_order() {
    use Message::{BacklightHigh, BacklightLow, BacklightMax, BacklightMid, Off, On};
    for labels in [
        &[Off, On][..],
        &[Off, BacklightLow, BacklightHigh],
        &[Off, BacklightLow, BacklightMid, BacklightHigh],
        &[Off, BacklightLow, BacklightMid, BacklightHigh, BacklightMax],
    ] {
        for (step, label) in labels.iter().enumerate() {
            assert_eq!(backlight_label(step, labels.len()), *label);
        }
    }
}

fn level_value(f: &mut Frame, text: &str, type_scale: TypeScale) {
    f.row()
        .width(LEVEL_VALUE)
        .height(LEVEL_ICON)
        .align(Align::End)
        .cross(Align::Center)
        .show(|f| display_label(f, text, type_scale.footnote));
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct FaderOutcome {
    pub level: Option<u8>,
    pub icon_clicked: bool,
    pub icon_hovered: Option<Rect>,
    pub expand_clicked: bool,
}

pub(super) fn render_horizontal_fader(
    f: &mut Frame,
    id: &str,
    label: &str,
    icon: IconId,
    // Only audio controls have a mute button. Its colour also signals live capture.
    mute_button: Option<Color>,
    value: Option<u8>,
    range: (u8, u8),
    width: f32,
    fill: Color,
    hud: ControlCenterColors,
    type_scale: TypeScale,
    disclosure: Option<&str>,
) -> FaderOutcome {
    let original = f.theme();
    let enabled = value.is_some();
    let mut level = value.unwrap_or(range.0) as f32;
    let theme = themes::hud(&hud)
        .with_fg(if enabled { hud.text } else { hud.text_muted })
        .with_slider_track_color(hud.control_track)
        .with_slider_fill_color(if enabled { fill } else { hud.text_muted })
        .with_slider_knob_color(if enabled {
            hud.control_knob
        } else {
            hud.text_muted
        })
        .with_slider_track_thickness(6.0)
        .with_slider_knob_size(16.0);
    f.set_theme(theme);
    let mut outcome = FaderOutcome::default();
    let (row, track_width) = level_row(width, disclosure.is_some());
    f.row().with_opts(&row).show(|f| {
        if let Some(color) = mute_button {
            // Preserve the capture indicator even under the pointer.
            let hover = if color == hud.text {
                hud.accent_text
            } else {
                color.lerp(hud.text, 0.35)
            };
            let response = inline_action(
                f,
                &format!("{id}-icon-btn"),
                label,
                level_button(LEVEL_ICON),
                color,
                hover,
                |f| f.centered(LEVEL_ICON, LEVEL_ICON, |f| f.icon(icon, 19.0)),
            );
            outcome.icon_clicked = response.clicked;
            outcome.icon_hovered = response.hovered.then_some(response.rect);
        } else {
            f.centered(LEVEL_ICON, LEVEL_ICON, |f| f.icon(icon, 19.0));
        }

        // Optics uses the prefix as the slider's accessible name. Its skin
        // paints just the track and thumb.
        f.size_next(track_width, LEVEL_ICON);
        if f.slider(
            &format!("{label}##{id}"),
            &mut level,
            range.0 as f32,
            range.1 as f32,
        ) && enabled
        {
            outcome.level = Some(level.round().clamp(range.0 as f32, range.1 as f32) as u8);
        }
        let text = outcome
            .level
            .or(value)
            .map_or_else(|| "—".to_owned(), |v| format!("{v}%"));
        level_value(f, &text, type_scale);
        if let Some(name) = disclosure {
            outcome.expand_clicked = inline_action(
                f,
                &format!("{id}-expand-btn"),
                name,
                LayoutOpts {
                    cross: Align::Center,
                    align: Align::Center,
                    ..level_button(LEVEL_DISCLOSURE)
                },
                hud.text_muted,
                hud.text,
                |f| {
                    f.centered(LEVEL_DISCLOSURE, LEVEL_ICON, |f| {
                        f.icon(Icon::ChevronRight, 16.0)
                    })
                },
            )
            .clicked;
        }
    });
    f.set_theme(original);
    outcome
}

/// Name each physical step. Percentage values stay in the hardware protocol.
pub(super) fn backlight_label(index: usize, count: usize) -> Message {
    match (count, index) {
        (_, 0) => Message::Off,
        (2, _) => Message::On,
        (_, 1) => Message::BacklightLow,
        (3, 2) | (_, 3) => Message::BacklightHigh,
        (_, 2) => Message::BacklightMid,
        _ => Message::BacklightMax,
    }
}

/// Discrete backlights get one mark per hardware step and one live reading.
pub(super) fn render_kbd_backlight_tiers(
    f: &mut Frame,
    id: &str,
    tiers: &[Tier],
    active: usize,
    indicator: &TieredIndicator,
    i18n: &Localizer,
    width: f32,
    hud: ControlCenterColors,
    type_scale: TypeScale,
) -> TieredOutcome {
    let original = f.theme();
    let theme = themes::hud(&hud);
    f.set_theme(theme);
    let (row, track_width) = level_row(width, false);
    let (_, outcome) = f.row().with_opts(&row).show(|f| {
        f.centered(LEVEL_ICON, LEVEL_ICON, |f| {
            f.icon(Glyph::KeyboardBacklight.id(), 19.0)
        });
        let outcome = tiered_level(
            f,
            id,
            tiers,
            active,
            indicator,
            hud,
            (track_width, LEVEL_ICON),
        );
        f.set_theme(theme);
        let reading = if outcome.dragging {
            outcome.hovered.unwrap_or(active)
        } else {
            outcome.clicked.unwrap_or(active)
        };
        level_value(
            f,
            i18n.text(backlight_label(reading, tiers.len())),
            type_scale,
        );
        outcome
    });
    f.set_theme(original);
    outcome
}

// ---- dbusmenu popover helpers -------------------------------------------

/// Decorate a row label with a toggle glyph (when present) and a submenu
/// chevron suffix (when the row opens a submenu).
pub(super) fn menu_row_label(row: &MenuNode) -> String {
    let mut label = row.label.clone();
    if row.toggle.is_on() {
        let glyph = match row.toggle {
            tray::MenuToggle::Checkmark(_) => "✓ ",
            tray::MenuToggle::Radio(_) => "● ",
            _ => "",
        };
        label.insert_str(0, glyph);
    }
    if row.has_submenu {
        label.push(' ');
        label.push('▸');
    }
    label
}

/// Compute the visible popover bounds from the owner cell rect, the visible
/// rows (already truncated to the current `menu_path`), and the display. The
/// height counts every visible row + separator and the optional Back header.
/// The popover opens above the tray owner: the tray row is the controls
/// card's footer, so above is toward the card's content and away from the
/// output's bottom edge.
pub(super) fn menu_bounds(owner: Rect, visible: &[MenuNode], display: (f32, f32)) -> Rect {
    let separator_count = visible
        .iter()
        .filter(|row| row.visible && row.kind == tray::MenuEntryKind::Separator)
        .count();
    let row_count = visible
        .iter()
        .filter(|row| row.visible && row.kind != tray::MenuEntryKind::Separator)
        .count();
    // Overestimating is safe: this is used for click-away hit-testing, and
    // the render pass recomputes the exact height from the same rows.
    let height = MENU_PAD * 2.0
        + MENU_HEADER_HEIGHT
        + row_count as f32 * MENU_ROW_HEIGHT
        + separator_count as f32 * MENU_SEPARATOR_HEIGHT;
    place_popup_side(owner, (MENU_WIDTH, height), display, PopupSide::Above)
}

// ---- display typography (ADR-0080 refresh) -------------------------------

pub(super) fn secondary_label(f: &mut Frame, text: &str, size: f32) {
    f.label_with(
        text,
        &optics_ui::LabelOpts {
            size,
            ..Default::default()
        },
    );
}
