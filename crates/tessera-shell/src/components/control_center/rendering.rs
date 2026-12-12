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

/// Icon-only preference buttons use a single tonal surface.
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
    f.set_theme(themes::hud(&hud).with_fg(if active { hud.accent } else { hud.text_muted }));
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
            ..Default::default()
        })
        .id_label(id, title)
        .show(|f| {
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
        (hud.selection_surface, hud.accent)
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
            ..Default::default()
        })
        .id_label(id, title)
        .show(|f| {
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
            let (chev_resp, _) = f
                .row()
                .with_opts(&LayoutOpts {
                    width: 28.0,
                    height: 36.0,
                    corner_radii: optics_ui::CornerRadii::uniform(8.0),
                    cross: Align::Center,
                    ..Default::default()
                })
                .id_label(&chevron_id, "Expand")
                .show(|f| {
                    f.flex(1.0);
                    f.spacer(0.0);
                    f.set_theme(themes::hud(&hud).with_fg(icon_fg));
                    f.icon(Icon::ChevronRight, 16.0);
                    f.flex(1.0);
                    f.spacer(0.0);
                });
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

fn level_value(f: &mut Frame, value: Option<u8>, type_scale: TypeScale) {
    let text = value.map_or_else(|| "—".to_owned(), |v| format!("{v}%"));
    f.row()
        .width(LEVEL_VALUE)
        .height(LEVEL_ICON)
        .align(Align::End)
        .cross(Align::Center)
        .show(|f| display_label(f, &text, type_scale.footnote));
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
            f.set_theme(theme.with_fg(color));
            let (response, _) = f
                .row()
                .width(LEVEL_ICON)
                .height(LEVEL_ICON)
                .id_label(&format!("{id}-icon-btn"), label)
                .show(|f| f.centered(LEVEL_ICON, LEVEL_ICON, |f| f.icon(icon, 19.0)));
            outcome.icon_clicked = response.clicked;
            outcome.icon_hovered = response.hovered.then_some(response.rect);
            f.set_theme(theme);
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
        level_value(f, outcome.level.or(value), type_scale);
        if let Some(name) = disclosure {
            outcome.expand_clicked = f
                .row()
                .width(LEVEL_DISCLOSURE)
                .height(LEVEL_ICON)
                .id_label(&format!("{id}-expand-btn"), name)
                .show(|f| {
                    f.centered(LEVEL_DISCLOSURE, LEVEL_ICON, |f| {
                        f.icon(Icon::ChevronRight, 16.0)
                    })
                })
                .0
                .clicked;
        }
    });
    f.set_theme(original);
    outcome
}

/// Discrete backlights get one mark per hardware step and one live reading.
pub(super) fn render_kbd_backlight_tiers(
    f: &mut Frame,
    id: &str,
    tiers: &[Tier],
    active: usize,
    indicator: &TieredIndicator,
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
        level_value(f, tiers.get(reading).map(|t| t.value), type_scale);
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
