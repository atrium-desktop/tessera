use super::*;
use tessera_design::icons::Glyph;

/// A deferred row click captured during the menu frame's column closure.
pub(super) enum MenuRowAction {
    Back,
    Descend(i32),
    Click(i32),
}

pub(super) use crate::widgets::geom::contains;
pub(super) use crate::widgets::icons::keyboard_backlight as kbd_backlight_icon;
pub(super) use crate::widgets::motion::ease_out_cubic;
pub(super) use crate::widgets::shapes::render_disc;
pub(super) use crate::widgets::shapes::render_ring;
pub(super) use crate::widgets::tiered::{Tier, TieredIndicator, TieredOutcome, tiered_control};

pub(super) fn volume_icon_raw(status: &SystemStatus) -> optics_ui::sys::optics_ui_icon_id {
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
pub(super) fn microphone_icon_raw(status: &SystemStatus) -> optics_ui::sys::optics_ui_icon_id {
    if status.microphone_muted || status.microphone_volume == Some(0) {
        Glyph::MicOff.id()
    } else {
        Glyph::Mic.id()
    }
}

/// A high-density compact quick toggle tile (1 column wide in a 4-column Bento grid).
/// Used by simple boolean switches like Dark Mode and Do Not Disturb, keeping
/// spatial efficiency high without dominating valuable control center real estate.
#[allow(clippy::too_many_arguments)]
pub(super) fn render_compact_quick_toggle_tile(
    f: &mut Frame,
    id: &str,
    title: &str,
    subtitle: Option<&str>,
    icon: optics_ui::sys::optics_ui_icon_id,
    active: bool,
    size: (f32, f32),
    hud: ControlCenterColors,
    type_scale: TypeScale,
) -> optics_ui::Response {
    let original = f.theme();
    // A tile too narrow for its label shows only its glyph; the label stays
    // its accessible name and the caller shows it as a tooltip.
    let label_w = (size.0 - 16.0 - 32.0 - 8.0).max(0.0);
    let icon_only = f.measure_text(title, type_scale.label).width > label_w;
    let (bg, border, border_width, icon_bg, icon_fg, text_fg, sub_fg) = if active {
        (
            hud.selection_surface,
            hud.accent.with_alpha(80),
            1.0,
            hud.accent,
            Color::rgba(255, 255, 255, 255),
            hud.text,
            hud.accent,
        )
    } else {
        (
            hud.surface_recessed,
            hud.border,
            1.0,
            hud.surface,
            hud.text_muted,
            hud.text,
            hud.text_muted,
        )
    };

    f.set_theme(themes::hud(&hud).with_fg(text_fg));
    let (response, _) = f
        .row()
        .with_opts(&LayoutOpts {
            width: size.0,
            height: size.1,
            padding: optics_ui::Insets::all(8.0),
            corner_radii: optics_ui::CornerRadii::uniform(16.0),
            cross: Align::Center,
            gap: 8.0,
            bg,
            border,
            border_width,
            ..Default::default()
        })
        .id_label(id, title)
        .show(|f| {
            if icon_only {
                f.flex(1.0);
                f.spacer(0.0);
            }
            f.column()
                .with_opts(&LayoutOpts {
                    width: 32.0,
                    height: 32.0,
                    corner_radii: optics_ui::CornerRadii::uniform(16.0),
                    bg: icon_bg,
                    cross: Align::Center,
                    ..Default::default()
                })
                .show(|f| {
                    f.flex(1.0);
                    f.spacer(0.0);
                    f.set_theme(themes::hud(&hud).with_fg(icon_fg));
                    f.icon(icon, 16.0);
                    f.flex(1.0);
                    f.spacer(0.0);
                });
            if icon_only {
                f.flex(1.0);
                f.spacer(0.0);
                return;
            }
            f.column()
                .with_opts(&LayoutOpts {
                    width: label_w,
                    height: 34.0,
                    gap: 1.0,
                    cross: Align::Start,
                    ..Default::default()
                })
                .show(|f| {
                    f.flex(1.0);
                    f.spacer(0.0);
                    f.set_theme(themes::hud(&hud).with_fg(text_fg));
                    let fitted_title =
                        crate::component::ellipsize(f, title, type_scale.label, label_w);
                    display_label(f, &fitted_title, type_scale.label);
                    if let Some(sub) = subtitle {
                        f.set_theme(themes::hud(&hud).with_fg(sub_fg));
                        let fitted_sub =
                            crate::component::ellipsize(f, sub, type_scale.caption, label_w);
                        display_label(f, &fitted_sub, type_scale.caption);
                    }
                    f.flex(1.0);
                    f.spacer(0.0);
                });
        });
    f.set_theme(original);
    response
}

pub(super) fn render_expandable_quick_toggle_tile(
    f: &mut Frame,
    id: &str,
    title: &str,
    subtitle: &str,
    icon: optics_ui::sys::optics_ui_icon_id,
    active: bool,
    size: (f32, f32),
    hud: ControlCenterColors,
    type_scale: TypeScale,
) -> (bool, bool) {
    let original = f.theme();
    let (bg, border, border_width, icon_bg, icon_fg, text_fg, sub_fg) = if active {
        (
            hud.selection_surface,
            hud.accent.with_alpha(80),
            1.0,
            hud.accent,
            Color::rgba(255, 255, 255, 255),
            hud.text,
            hud.accent,
        )
    } else {
        (
            hud.surface_recessed,
            hud.border,
            1.0,
            hud.surface,
            hud.text_muted,
            hud.text,
            hud.text_muted,
        )
    };

    f.set_theme(themes::hud(&hud).with_fg(text_fg));
    let chevron_id = format!("{id}-chevron");
    let mut chevron_clicked = false;

    let (response, _) = f
        .row()
        .with_opts(&LayoutOpts {
            width: size.0,
            height: size.1,
            padding: optics_ui::Insets::all(10.0),
            corner_radii: optics_ui::CornerRadii::uniform(16.0),
            cross: Align::Center,
            gap: 8.0,
            bg,
            border,
            border_width,
            ..Default::default()
        })
        .id_label(id, title)
        .show(|f| {
            // Icon
            f.column()
                .with_opts(&LayoutOpts {
                    width: 36.0,
                    height: 36.0,
                    corner_radii: optics_ui::CornerRadii::uniform(18.0),
                    bg: icon_bg,
                    cross: Align::Center,
                    ..Default::default()
                })
                .show(|f| {
                    f.flex(1.0);
                    f.spacer(0.0);
                    f.set_theme(themes::hud(&hud).with_fg(icon_fg));
                    f.icon(icon, 18.0);
                    f.flex(1.0);
                    f.spacer(0.0);
                });

            // Labels
            let label_w = (size.0 - 20.0 - 36.0 - 8.0 - 28.0 - 8.0).max(1.0);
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
                    f.set_theme(themes::hud(&hud).with_fg(text_fg));
                    display_label(f, title, type_scale.body);
                    f.set_theme(themes::hud(&hud).with_fg(sub_fg));
                    display_label(f, subtitle, type_scale.footnote);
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
                    f.set_theme(themes::hud(&hud).with_fg(sub_fg));
                    f.icon(
                        optics_ui::sys::optics_ui_icon_id::OPTICS_UI_ICON_CHEVRON_RIGHT,
                        16.0,
                    );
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

/// The outcome of one [`render_horizontal_fader`] frame.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct FaderOutcome {
    /// A new level committed this frame (only when a slider drag moved).
    pub level: Option<u8>,
    /// The leading icon was pressed — the mute toggle on the sound fader.
    pub icon_clicked: bool,
    /// The trailing disclosure was pressed — "show me the outputs".
    pub expand_clicked: bool,
}

pub(super) fn render_horizontal_fader(
    f: &mut Frame,
    id: &str,
    label: &str,
    icon: optics_ui::sys::optics_ui_icon_id,
    icon_clickable: bool,
    value: Option<u8>,
    range: (u8, u8),
    size: (f32, f32),
    fill: Color,
    hud: ControlCenterColors,
    type_scale: TypeScale,
    // The accessible name of the disclosure, or `None` to omit it. A name
    // rather than a flag: the sound fader opens the output picker and the
    // microphone fader opens the same page for its input half, so a shared
    // "Output" name would misdescribe one of them to an assistive surface
    // (ADR-0216).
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
        .with_slider_track_thickness(10.0)
        .with_slider_knob_size(16.0);
    f.set_theme(theme);
    let mut changed = false;
    let mut icon_clicked = false;
    let mut expand_clicked = false;

    f.column()
        .with_opts(&LayoutOpts {
            width: size.0,
            height: size.1,
            // 8px between the title row and the trough. With the 10px pad the
            // card's content budget is 24 + 8 + 20 = 52px, which the caller's
            // height must cover (see `fader_h` in the Quick Controls grid). The
            // old 6px gap left the trough crowding the card's bottom rim.
            gap: 8.0,
            padding: optics_ui::Insets::all(10.0),
            corner_radii: optics_ui::CornerRadii::uniform(16.0),
            bg: hud.surface_recessed,
            border: hud.border,
            border_width: 1.0,
            cross: Align::Stretch,
            ..Default::default()
        })
        .show(|f| {
            f.row()
                .with_opts(&LayoutOpts {
                    width: (size.0 - 20.0).max(1.0),
                    height: 24.0,
                    cross: Align::Center,
                    gap: 8.0,
                    ..Default::default()
                })
                .show(|f| {
                    if icon_clickable {
                        let (resp, _) = f
                            .row()
                            .with_opts(&LayoutOpts {
                                width: 28.0,
                                height: 24.0,
                                cross: Align::Center,
                                corner_radii: optics_ui::CornerRadii::uniform(6.0),
                                bg: Color::TRANSPARENT,
                                ..Default::default()
                            })
                            .id_label(&format!("{id}-icon-btn"), label)
                            .show(|f| {
                                f.icon(icon, 18.0);
                            });
                        if resp.clicked {
                            icon_clicked = true;
                        }
                    } else {
                        f.icon(icon, 18.0);
                    }
                    display_label(f, label, type_scale.body);
                    f.flex(1.0);
                    f.spacer(0.0);
                    display_label(
                        f,
                        &value
                            .map(|v| format!("{v}%"))
                            .unwrap_or_else(|| "--".to_string()),
                        type_scale.footnote,
                    );
                    if let Some(disclosure) = disclosure {
                        // The disclosure is its own pressable region, so a
                        // click that opens the device list never also lands on
                        // the trough beneath it.
                        let (resp, _) = f
                            .row()
                            .with_opts(&LayoutOpts {
                                width: 28.0,
                                height: 24.0,
                                cross: Align::Center,
                                corner_radii: optics_ui::CornerRadii::uniform(6.0),
                                bg: Color::TRANSPARENT,
                                ..Default::default()
                            })
                            .id_label(
                                &format!("{id}-expand-btn"), // Distinct from the fader's own name: an assistive
                                // surface would otherwise read the card's label
                                // twice ("Sound, Sound").
                                disclosure,
                            )
                            .show(|f| {
                                f.flex(1.0);
                                f.spacer(0.0);
                                f.icon(
                                    optics_ui::sys::optics_ui_icon_id::OPTICS_UI_ICON_CHEVRON_RIGHT,
                                    16.0,
                                );
                                f.flex(1.0);
                                f.spacer(0.0);
                            });
                        if resp.clicked {
                            expand_clicked = true;
                        }
                    }
                });

            f.size_next((size.0 - 20.0).max(40.0), 20.0);
            changed = f.slider(
                &format!("##{id}"),
                &mut level,
                range.0 as f32,
                range.1 as f32,
            );
        });
    f.set_theme(original);
    FaderOutcome {
        level: (changed && enabled)
            .then(|| level.round().clamp(range.0 as f32, range.1 as f32) as u8),
        icon_clicked,
        expand_clicked,
    }
}

/// A tiered control card: the icon + label header shared with
/// [`render_horizontal_fader`], with a discrete segmented selector beneath it
/// instead of a continuous trough. Used for controls whose hardware exposes
/// fixed steps (keyboard backlight, ADR-0168).
///
/// Returns the frame's [`TieredOutcome`]: the caller decides whether to commit
/// (`clicked`), preview a drag (`dragging` + `hovered`), or ignore it.
#[allow(clippy::too_many_arguments)]
pub(super) fn render_kbd_backlight_tiers(
    f: &mut Frame,
    id: &str,
    label: &str,
    tiers: &[Tier],
    active: usize,
    indicator: &TieredIndicator,
    size: (f32, f32),
    hud: ControlCenterColors,
    type_scale: TypeScale,
) -> TieredOutcome {
    let original = f.theme();
    let pad = 10.0;
    let inner_w = (size.0 - pad * 2.0).max(1.0);
    let theme = themes::hud(&hud).with_fg(hud.text);
    f.set_theme(theme);
    let mut outcome = TieredOutcome::default();

    f.column()
        .with_opts(&LayoutOpts {
            width: size.0,
            height: size.1,
            gap: 8.0,
            padding: optics_ui::Insets::all(pad),
            corner_radii: optics_ui::CornerRadii::uniform(16.0),
            bg: hud.surface_recessed,
            border: hud.border,
            border_width: 1.0,
            cross: Align::Stretch,
            ..Default::default()
        })
        .show(|f| {
            f.row()
                .with_opts(&LayoutOpts {
                    width: inner_w,
                    height: 24.0,
                    cross: Align::Center,
                    gap: 8.0,
                    ..Default::default()
                })
                .show(|f| {
                    // The keyboard-backlight glyph (keyboard outline with three
                    // illumination rays); falls back to the built-in key icon if
                    // runtime SVG registration is unavailable.
                    let icon = kbd_backlight_icon().unwrap_or(Glyph::Key.id());
                    f.icon(icon, 18.0);
                    display_label(f, label, type_scale.body);
                    f.flex(1.0);
                    f.spacer(0.0);
                    display_label(
                        f,
                        &tiers
                            .get(active)
                            .map(|tier| tier.label.clone())
                            .unwrap_or_else(|| "--".to_string()),
                        type_scale.footnote,
                    );
                });

            outcome = tiered_control(
                f,
                id,
                tiers,
                active,
                indicator,
                hud,
                type_scale.footnote,
                (inner_w, 20.0),
            );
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

/// Weight of the panel's display typography. optics-ui draws text at the theme's
/// regular weight (`text_weight = 0`); the bold 600–700 range reads as the
/// game-HUD voice the panel wants for its labels.
pub(super) const DISPLAY_WEIGHT: f32 = 700.0;

/// A bold compact label: measures and draws at [`DISPLAY_WEIGHT`] in the
/// engine's default sans-serif family, so centered and right-aligned runs
/// stay geometrically exact. This is the panel's standard label call —
/// plain `label_compact_sized` inside the panel is a review flag.
pub(super) fn display_label(f: &mut Frame, text: &str, size: f32) {
    f.label_with(
        text,
        &optics_ui::LabelOpts {
            size,
            weight: DISPLAY_WEIGHT,
            ..Default::default()
        },
    );
}

// ---- network surface charts ----------------------------------------------
