use super::rendering::*;
use super::*;

/// Resolve the name bubble once so the painted foreground and compositor
/// liquid-glass body use identical geometry on the following frame. The
/// bubble opens toward `side` of its owner: above a bottom dock's tile, or
/// into the output beside a side dock's tile.
pub(super) fn tooltip_rect(
    frame: &mut Frame,
    design: &Design,
    label: &str,
    owner: Rect,
    display: (f32, f32),
    _alpha: f32,
    side: PopupSide,
) -> Rect {
    let label = ellipsize(frame, label, design.typography.label, 224.0 - 22.0);
    let text = frame.measure_text(&label, design.typography.label);
    let width = (text.width + 22.0).clamp(54.0, 224.0);
    match side {
        PopupSide::Above => {
            let x = (owner.x + owner.w * 0.5 - width * 0.5)
                .clamp(8.0, (display.0 - width - 8.0).max(8.0));
            let y = (owner.y - TOOLTIP_GAP - TOOLTIP_HEIGHT).max(8.0);
            Rect {
                x,
                y,
                w: width,
                h: TOOLTIP_HEIGHT,
            }
        }
        PopupSide::Below => {
            let x = (owner.x + owner.w * 0.5 - width * 0.5)
                .clamp(8.0, (display.0 - width - 8.0).max(8.0));
            let y =
                (owner.y + owner.h + TOOLTIP_GAP).min((display.1 - TOOLTIP_HEIGHT - 8.0).max(8.0));
            Rect {
                x,
                y,
                w: width,
                h: TOOLTIP_HEIGHT,
            }
        }
        PopupSide::Right | PopupSide::Left => {
            let x = if side == PopupSide::Right {
                (owner.x + owner.w + TOOLTIP_GAP).min((display.0 - width - 8.0).max(8.0))
            } else {
                (owner.x - TOOLTIP_GAP - width).max(8.0)
            };
            let y = (owner.y + owner.h * 0.5 - TOOLTIP_HEIGHT * 0.5)
                .clamp(8.0, (display.1 - TOOLTIP_HEIGHT - 8.0).max(8.0));
            Rect {
                x,
                y,
                w: width,
                h: TOOLTIP_HEIGHT,
            }
        }
    }
}

/// A compact app-name bubble that follows the owning Dock icon. Its physical
/// body comes from the compositor's analytic glass pass; this foreground only
/// supplies a minimal tint and the text.
pub(super) fn render_tooltip(
    frame: &mut Frame,
    design: &Design,
    label: &str,
    rect: Rect,
    alpha: f32,
) {
    let label = ellipsize(
        frame,
        label,
        design.typography.label,
        (rect.w - 22.0).max(0.0),
    );
    let original = frame.theme();
    frame.set_theme(original.with_fg(design.colors.menu_text));
    frame.set_opacity(alpha);
    let mut material = materials::panel(design);
    // The bubble is one painted body: a rounded fill, a hairline, and the
    // elevation halo that lifts it off the desktop. The fade rides the optics-ui
    // opacity switch, so the halo drains with the body rather than popping.
    material.corner_radii = optics_ui::CornerRadii::uniform(TOOLTIP_HEIGHT * 0.5);
    materials::place_floating(
        frame,
        "tessera-dock-app-name",
        tessera_design::SurfaceRole::Tooltip,
        design,
        rect,
        alpha,
        material,
        |frame| {
            frame
                .row()
                .with_opts(&LayoutOpts {
                    height: TOOLTIP_HEIGHT,
                    cross: Align::Center,
                    ..Default::default()
                })
                .show(|frame| {
                    frame.label_with(
                        &label,
                        &optics_ui::LabelOpts {
                            size: design.typography.label,
                            ..Default::default()
                        },
                    )
                });
        },
    );
    frame.set_theme(original);
    frame.set_opacity(1.0);
}

/// Lay out every running window for one Dock application. Typical groups stay
/// in a single row; large groups wrap into a centred grid while preserving a
/// usable card width and staying inside the output margins. The panel opens
/// toward the output interior — above a bottom dock's owner tile, beside a
/// side dock's — and the dock's edge decides which axis bounds the cards.
pub(super) fn live_preview_layout(
    design: &Design,
    display: (f32, f32),
    owner: Rect,
    windows: &[tessera_desktop::window::WindowId],
    visibility: f32,
    position: DockPosition,
) -> LivePreviewPresentation {
    let count = windows.len().max(1);
    // Room for the panel along each axis. For a bottom dock the horizontal
    // room is the output width and the vertical room is the space above the
    // owner; for a side dock the panel sits beside the owner, so the roles
    // swap to the room toward the far edge and the full output height.
    let horizontal_room = match position {
        DockPosition::Top | DockPosition::Bottom => display.0 - PREVIEW_SCREEN_MARGIN * 2.0,
        DockPosition::Left => {
            display.0 - (owner.x + owner.w) - PREVIEW_PANEL_GAP - PREVIEW_SCREEN_MARGIN * 2.0
        }
        DockPosition::Right => owner.x - PREVIEW_PANEL_GAP - PREVIEW_SCREEN_MARGIN * 2.0,
    };
    let available_w = horizontal_room.max(1.0);
    let max_columns = (((available_w - PREVIEW_PANEL_PAD * 2.0 + PREVIEW_CARD_GAP)
        / (PREVIEW_CARD_MIN_WIDTH + PREVIEW_CARD_GAP))
        .floor() as usize)
        .clamp(1, count);
    let columns = count.min(max_columns);
    let rows = count.div_ceil(columns);
    let horizontal_width = (available_w
        - PREVIEW_PANEL_PAD * 2.0
        - PREVIEW_CARD_GAP * columns.saturating_sub(1) as f32)
        / columns as f32;
    let vertical_room = match position {
        DockPosition::Top => {
            display.1 - (owner.y + owner.h) - PREVIEW_PANEL_GAP - PREVIEW_SCREEN_MARGIN
        }
        DockPosition::Bottom => owner.y - PREVIEW_PANEL_GAP - PREVIEW_SCREEN_MARGIN,
        DockPosition::Left | DockPosition::Right => display.1 - PREVIEW_SCREEN_MARGIN * 2.0,
    };
    let vertical_space = (vertical_room
        - PREVIEW_PANEL_PAD * 2.0
        - PREVIEW_CARD_GAP * rows.saturating_sub(1) as f32)
        .max(1.0);
    let vertical_width =
        ((vertical_space / rows as f32 - PREVIEW_LABEL_HEIGHT) / PREVIEW_ASPECT).max(1.0);
    let card_w = PREVIEW_CARD_MAX_WIDTH
        .min(horizontal_width)
        .min(vertical_width)
        .max(56.0);
    let preview_h = (card_w * PREVIEW_ASPECT).max(44.0);
    let card_h = preview_h + PREVIEW_LABEL_HEIGHT;
    let panel_w = card_w * columns as f32
        + PREVIEW_CARD_GAP * columns.saturating_sub(1) as f32
        + PREVIEW_PANEL_PAD * 2.0;
    let panel_h = card_h * rows as f32
        + PREVIEW_CARD_GAP * rows.saturating_sub(1) as f32
        + PREVIEW_PANEL_PAD * 2.0;
    let panel_x = match position {
        DockPosition::Top | DockPosition::Bottom => (owner.x + owner.w * 0.5 - panel_w * 0.5)
            .clamp(
                PREVIEW_SCREEN_MARGIN,
                (display.0 - panel_w - PREVIEW_SCREEN_MARGIN).max(PREVIEW_SCREEN_MARGIN),
            ),
        DockPosition::Left => (owner.x + owner.w + PREVIEW_PANEL_GAP)
            .min((display.0 - panel_w - PREVIEW_SCREEN_MARGIN).max(PREVIEW_SCREEN_MARGIN)),
        DockPosition::Right => (owner.x - PREVIEW_PANEL_GAP - panel_w).max(PREVIEW_SCREEN_MARGIN),
    };
    let panel_y = match position {
        DockPosition::Top => (owner.y + owner.h + PREVIEW_PANEL_GAP)
            .min((display.1 - panel_h - PREVIEW_SCREEN_MARGIN).max(PREVIEW_SCREEN_MARGIN)),
        DockPosition::Bottom => (owner.y - PREVIEW_PANEL_GAP - panel_h).max(PREVIEW_SCREEN_MARGIN),
        DockPosition::Left | DockPosition::Right => (owner.y + owner.h * 0.5 - panel_h * 0.5)
            .clamp(
                PREVIEW_SCREEN_MARGIN,
                (display.1 - panel_h - PREVIEW_SCREEN_MARGIN).max(PREVIEW_SCREEN_MARGIN),
            ),
    };
    let panel = Rect {
        x: panel_x,
        y: panel_y,
        w: panel_w,
        h: panel_h,
    };

    let cards = windows
        .iter()
        .copied()
        .enumerate()
        .map(|(index, window)| {
            let row = index / columns;
            let column = index % columns;
            let row_count = windows.len().saturating_sub(row * columns).min(columns);
            let row_w =
                card_w * row_count as f32 + PREVIEW_CARD_GAP * row_count.saturating_sub(1) as f32;
            let row_x = panel.x + (panel.w - row_w) * 0.5;
            let x = row_x + column as f32 * (card_w + PREVIEW_CARD_GAP);
            let y = panel.y + PREVIEW_PANEL_PAD + row as f32 * (card_h + PREVIEW_CARD_GAP);
            PreviewCard {
                window,
                corner_radius: design.radii.control,
                geometry: crate::layout::window_switcher::Card {
                    outer: core_rect(Rect {
                        x,
                        y,
                        w: card_w,
                        h: card_h,
                    }),
                    preview: core_rect(Rect {
                        x,
                        y,
                        w: card_w,
                        h: preview_h,
                    }),
                    label: core_rect(Rect {
                        x,
                        y: y + preview_h,
                        w: card_w,
                        h: PREVIEW_LABEL_HEIGHT,
                    }),
                },
            }
        })
        .collect();
    LivePreviewPresentation {
        panel: core_rect(panel),
        cards,
        focused: None,
        inactive_content_brightness: design.preview.inactive_content_brightness,
        visibility: visibility.clamp(0.0, 1.0),
    }
}

pub(super) fn render_live_preview_chrome(
    frame: &mut Frame,
    design: &Design,
    presentation: &LivePreviewPresentation,
    windows: &[Window],
    hovered: Option<tessera_desktop::window::WindowId>,
) {
    let panel = to_ui_rect(presentation.panel);
    let material = preview::panel_material(design);
    // The whole popover fades through the optics-ui opacity switch; per-card
    // content dimming multiplies on top of it below.
    frame.set_opacity(presentation.visibility);
    materials::place_floating(
        frame,
        "tessera-dock-live-previews",
        tessera_design::SurfaceRole::FloatingPanel,
        design,
        panel,
        presentation.visibility,
        material,
        |frame| {
            frame
                .column()
                .with_opts(&sized(panel.w, panel.h))
                .show(|_| {});
        },
    );

    let original = frame.theme();
    frame.set_theme(original.with_fg(design.colors.menu_text));
    for (index, card) in presentation.cards.iter().enumerate() {
        let Some(window) = windows.iter().find(|window| window.id == card.window) else {
            continue;
        };
        let outer = to_ui_rect(card.geometry.outer);
        let is_hovered = hovered == Some(window.id) && !window.read_only;
        let content_brightness = preview::content_brightness(
            presentation.focused,
            window.id,
            presentation.inactive_content_brightness,
        );
        frame.set_opacity(presentation.visibility * content_brightness);
        frame.place(
            &format!("tessera-dock-live-preview-card-{index}"),
            &chrome_place(
                outer,
                preview::card_material(
                    design,
                    if is_hovered {
                        preview::PreviewCardState::Selected
                    } else {
                        preview::PreviewCardState::Rest
                    },
                    card.corner_radius,
                ),
            ),
            |frame| {
                frame
                    .column()
                    .with_opts(&sized(outer.w, outer.h))
                    .show(|_| {})
            },
        );

        let label_rect = to_ui_rect(card.geometry.label);
        let title = window
            .title
            .as_deref()
            .or(window.app_id.as_deref())
            .unwrap_or("Untitled");
        let label = ellipsize(
            frame,
            title,
            design.typography.label,
            (label_rect.w - 16.0).max(0.0),
        );
        frame.place(
            &format!("tessera-dock-live-preview-label-{index}"),
            &chrome_place(
                label_rect,
                LayoutOpts {
                    bg: Color::TRANSPARENT,
                    corner_radii: optics_ui::CornerRadii::uniform(design.radii.control),
                    padding: optics_ui::Insets::ZERO,
                    cross: Align::Center,
                    ..surface_layout()
                },
            ),
            |frame| {
                frame
                    .row()
                    .with_opts(&LayoutOpts {
                        width: label_rect.w,
                        height: label_rect.h,
                        padding: optics_ui::Insets::all(8.0),
                        cross: Align::Center,
                        ..Default::default()
                    })
                    .show(|frame| {
                        frame.label_with(
                            &label,
                            &optics_ui::LabelOpts {
                                size: design.typography.label,
                                ..Default::default()
                            },
                        )
                    });
            },
        );

        // ADR-0256: Window-level Pin (Always on Top) & Close controls on each
        // Live Preview card. A pinned window always displays its accented Pin
        // badge; unpinned Pin and Close buttons appear when the card is hovered.
        if !window.read_only && (is_hovered || window.always_on_top) {
            let pin_rect = preview_card_pin_rect(outer);
            let pin_bg = if window.always_on_top {
                design.colors.application_accent
            } else {
                design.surfaces.for_role(SurfaceRole::Chip).body
            };
            frame.place(
                &format!("tessera-dock-live-preview-pin-{index}"),
                &chrome_place(
                    pin_rect,
                    LayoutOpts {
                        bg: pin_bg,
                        corner_radii: optics_ui::CornerRadii::uniform(pin_rect.h * 0.5),
                        padding: optics_ui::Insets::ZERO,
                        cross: Align::Center,
                        ..surface_layout()
                    },
                ),
                |frame| {
                    frame
                        .row()
                        .with_opts(&LayoutOpts {
                            width: pin_rect.w,
                            height: pin_rect.h,
                            padding: optics_ui::Insets::ZERO,
                            cross: Align::Center,
                            ..Default::default()
                        })
                        .show(|frame| {
                            frame.label_with(
                                "▲",
                                &optics_ui::LabelOpts {
                                    size: design.typography.caption,
                                    ..Default::default()
                                },
                            )
                        });
                },
            );
        }
        if !window.read_only && is_hovered {
            let close_rect = preview_card_close_rect(outer);
            frame.place(
                &format!("tessera-dock-live-preview-close-{index}"),
                &chrome_place(
                    close_rect,
                    LayoutOpts {
                        bg: design.surfaces.for_role(SurfaceRole::Chip).body,
                        corner_radii: optics_ui::CornerRadii::uniform(close_rect.h * 0.5),
                        padding: optics_ui::Insets::ZERO,
                        cross: Align::Center,
                        ..surface_layout()
                    },
                ),
                |frame| {
                    frame
                        .row()
                        .with_opts(&LayoutOpts {
                            width: close_rect.w,
                            height: close_rect.h,
                            padding: optics_ui::Insets::ZERO,
                            cross: Align::Center,
                            ..Default::default()
                        })
                        .show(|frame| {
                            frame.label_with(
                                "×",
                                &optics_ui::LabelOpts {
                                    size: design.typography.caption,
                                    ..Default::default()
                                },
                            )
                        });
                },
            );
        }
    }
    frame.set_theme(original);
    frame.set_opacity(1.0);
}

const PREVIEW_ACTION_BTN: f32 = 22.0;
const PREVIEW_ACTION_INSET: f32 = 6.0;
const PREVIEW_ACTION_GAP: f32 = 4.0;

pub(super) fn preview_card_close_rect(card_outer: Rect) -> Rect {
    Rect {
        x: card_outer.x + card_outer.w - PREVIEW_ACTION_INSET - PREVIEW_ACTION_BTN,
        y: card_outer.y + PREVIEW_ACTION_INSET,
        w: PREVIEW_ACTION_BTN,
        h: PREVIEW_ACTION_BTN,
    }
}

pub(super) fn preview_card_pin_rect(card_outer: Rect) -> Rect {
    let close = preview_card_close_rect(card_outer);
    Rect {
        x: close.x - PREVIEW_ACTION_GAP - PREVIEW_ACTION_BTN,
        y: close.y,
        w: PREVIEW_ACTION_BTN,
        h: PREVIEW_ACTION_BTN,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PreviewCardAction {
    ToggleAlwaysOnTop(tessera_desktop::window::WindowId),
    Close(tessera_desktop::window::WindowId),
}

pub(super) fn preview_card_action_hit(
    presentation: &LivePreviewPresentation,
    x: f32,
    y: f32,
) -> Option<PreviewCardAction> {
    let contains = |r: Rect| x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h;
    for card in &presentation.cards {
        let outer = to_ui_rect(card.geometry.outer);
        if contains(preview_card_close_rect(outer)) {
            return Some(PreviewCardAction::Close(card.window));
        }
        if contains(preview_card_pin_rect(outer)) {
            return Some(PreviewCardAction::ToggleAlwaysOnTop(card.window));
        }
    }
    None
}

pub(super) fn live_preview_hit(
    presentation: &LivePreviewPresentation,
    x: f32,
    y: f32,
) -> Option<tessera_desktop::window::WindowId> {
    preview::hit_test(&presentation.cards, None, x, y)
}
