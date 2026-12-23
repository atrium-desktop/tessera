//! Presentation rendering for Pivot (ADR-0151, ADR-0174).
//!
//! Zero-line minimalist row layout guided by Gestalt proximity, left-to-right
//! visual balance, and figure-ground contrast: no divider hairlines, no boxed
//! badges, and concentric rounded washes.

use std::ffi::c_void;

use optics_ui::{Align, Color, CornerRadii, Frame, IconId, Insets, LabelOpts, LayoutOpts, Rect};
use tessera_design::icons::Glyph;
use tessera_design::materials::{chrome_place, sized_fill, surface_layout};
use tessera_design::{Design, materials};
use tessera_i18n::{Localizer, Message};
use tessera_launch_services::{IntentItem, IntentKind, QueryMode, SystemCmd};

use crate::component::{IconSet, ellipsize};
use crate::widgets::geom::contains;
use crate::widgets::motion::smoothstep;

use super::motion::PivotMotion;
use super::state::{PivotAction, PivotState};

pub const PANEL_MAX_WIDTH: f32 = 540.0;
pub const PANEL_SIDE_MARGIN: f32 = 20.0;
pub const PANEL_TOP_MIN: f32 = 72.0;
pub const PANEL_TOP_FRACTION: f32 = 0.16;
pub const PANEL_INSET_X: f32 = 10.0;
pub const PANEL_INSET_BOTTOM: f32 = 10.0;
pub const SEARCH_HEIGHT: f32 = 54.0;
pub const SEARCH_LIST_GAP: f32 = 4.0;
pub const ROW_HEIGHT: f32 = 42.0;
pub const MATH_ROW_HEIGHT: f32 = 54.0;
pub const ROW_GAP: f32 = 2.0;
pub const GROUP_GAP: f32 = 8.0;
pub const EMPTY_HEIGHT: f32 = 68.0;
pub const MAX_VISIBLE_RESULTS: usize = 7;
pub const ICON_SIZE: f32 = 24.0;
pub const REVEAL_SLIDE_PX: f32 = 10.0;

const CLEAR_BTN_SIZE: f32 = 28.0;

/// Icon presentation representation.
pub enum ItemIcon {
    App(Option<*mut c_void>),
    Glyph(IconId),
    Math,
    Agent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowGroup {
    Math,
    Window,
    App,
    System,
    Agent,
}

fn row_group(kind: &IntentKind) -> RowGroup {
    match kind {
        IntentKind::Math => RowGroup::Math,
        IntentKind::Window { .. } => RowGroup::Window,
        IntentKind::App { .. } => RowGroup::App,
        IntentKind::System(_) | IntentKind::DesktopEntry { .. } => RowGroup::System,
        IntentKind::Agent => RowGroup::Agent,
    }
}

fn row_height_for(kind: &IntentKind) -> f32 {
    match kind {
        IntentKind::Math => MATH_ROW_HEIGHT,
        _ => ROW_HEIGHT,
    }
}

/// Compute `(y_offset, height)` for every item in `items` relative to the list
/// content origin, plus total content height. Distinct groups separate via
/// Gestalt proximity (a subtle extra gap) rather than divider lines.
pub(super) fn list_layout(items: &[IntentItem]) -> (Vec<(f32, f32)>, f32) {
    let mut rows = Vec::with_capacity(items.len());
    let mut y = 0.0;
    let mut prev_group: Option<RowGroup> = None;

    for (idx, item) in items.iter().enumerate() {
        let group = row_group(&item.kind);
        if idx > 0 {
            y += if prev_group.is_some_and(|prev| prev != group) {
                GROUP_GAP
            } else {
                ROW_GAP
            };
        }
        let h = row_height_for(&item.kind);
        rows.push((y, h));
        y += h;
        prev_group = Some(group);
    }
    (rows, y)
}

/// Natural height of the visible list viewport (capped to `MAX_VISIBLE_RESULTS` rows).
#[must_use]
pub(super) fn list_viewport_height(items: &[IntentItem]) -> f32 {
    if items.is_empty() {
        return 0.0;
    }
    let visible_count = items.len().min(MAX_VISIBLE_RESULTS);
    let (_, h) = list_layout(&items[..visible_count]);
    h
}

/// Maximum list viewport height that fits on `display` once panel chrome is reserved.
#[must_use]
pub(super) fn max_list_viewport_height(display: (f32, f32)) -> f32 {
    let max_panel_h = (display.1 - top(display) - PANEL_SIDE_MARGIN).max(1.0);
    (max_panel_h - SEARCH_HEIGHT - SEARCH_LIST_GAP - PANEL_INSET_BOTTOM).max(0.0)
}

#[must_use]
pub fn top(display: (f32, f32)) -> f32 {
    (display.1 * PANEL_TOP_FRACTION)
        .max(PANEL_TOP_MIN)
        .min((display.1 - SEARCH_HEIGHT - PANEL_SIDE_MARGIN).max(PANEL_SIDE_MARGIN))
}

#[must_use]
pub(super) fn target_panel_height(state: &PivotState, display: (f32, f32)) -> f32 {
    let max_h = (display.1 - top(display) - PANEL_SIDE_MARGIN).max(1.0);
    let total = if !state.items.is_empty() {
        SEARCH_HEIGHT + SEARCH_LIST_GAP + list_viewport_height(&state.items) + PANEL_INSET_BOTTOM
    } else if !state.query().trim().is_empty() {
        SEARCH_HEIGHT + EMPTY_HEIGHT
    } else {
        SEARCH_HEIGHT
    };
    total.min(max_h)
}

/// Target `(y_offset, height)` for the gliding selection pill in list content coordinates.
#[must_use]
pub(super) fn target_selection_geometry(state: &PivotState) -> Option<(f32, f32)> {
    if state.items.is_empty() {
        return None;
    }
    let (rows, _) = list_layout(&state.items);
    rows.get(state.search_selection).copied()
}

/// Panel placement rect for an explicit animated height and reveal progress.
#[must_use]
pub(super) fn panel_rect_with_height(display: (f32, f32), height: f32, progress: f32) -> Rect {
    let width = PANEL_MAX_WIDTH.min((display.0 - PANEL_SIDE_MARGIN * 2.0).max(1.0));
    let max_h = (display.1 - top(display) - PANEL_SIDE_MARGIN).max(1.0);
    Rect {
        x: (display.0 - width) * 0.5,
        y: top(display) - (1.0 - progress.clamp(0.0, 1.0)) * REVEAL_SLIDE_PX,
        w: width,
        h: height.clamp(SEARCH_HEIGHT.min(max_h), max_h),
    }
}

/// Maximum possible panel bounds (conservative superset for pointer damage regions).
#[must_use]
pub(super) fn max_panel_rect(display: (f32, f32)) -> Rect {
    let max_list_h =
        MATH_ROW_HEIGHT + (MAX_VISIBLE_RESULTS.saturating_sub(1) as f32) * (ROW_HEIGHT + GROUP_GAP);
    let height = SEARCH_HEIGHT + SEARCH_LIST_GAP + max_list_h + PANEL_INSET_BOTTOM;
    panel_rect_with_height(display, height, 1.0)
}

#[must_use]
pub(super) fn clear_button_rect(panel: Rect) -> Rect {
    Rect {
        x: panel.x + panel.w - 14.0 - CLEAR_BTN_SIZE,
        y: panel.y + (SEARCH_HEIGHT - CLEAR_BTN_SIZE) * 0.5,
        w: CLEAR_BTN_SIZE,
        h: CLEAR_BTN_SIZE,
    }
}

#[must_use]
pub(super) fn list_origin_y(panel: Rect) -> f32 {
    panel.y + SEARCH_HEIGHT + SEARCH_LIST_GAP
}

/// The glyph for a system command in the Pivot surface.
pub fn cmd_to_icon(cmd: SystemCmd) -> ItemIcon {
    match cmd {
        SystemCmd::Lock => ItemIcon::Glyph(Glyph::Lock.id()),
        SystemCmd::Aperture => ItemIcon::Glyph(Glyph::Crop.id()),
        SystemCmd::Suspend => ItemIcon::Glyph(Glyph::Moon.id()),
        SystemCmd::Restart => ItemIcon::Glyph(Glyph::RefreshCw.id()),
        SystemCmd::PowerOff => ItemIcon::Glyph(Glyph::Power.id()),
    }
}

pub fn app_icon_by_id(icons: &IconSet, app_id: &str) -> Option<*mut c_void> {
    icons.for_app(app_id).or_else(|| icons.default_icon())
}

fn item_icon(kind: &IntentKind, icons: &IconSet) -> ItemIcon {
    match kind {
        IntentKind::App { app_id } | IntentKind::Window { app_id, .. } => {
            ItemIcon::App(app_icon_by_id(icons, app_id))
        }
        IntentKind::System(cmd) => cmd_to_icon(*cmd),
        IntentKind::DesktopEntry { .. } => ItemIcon::Glyph(Glyph::Sliders.id()),
        IntentKind::Math => ItemIcon::Math,
        IntentKind::Agent => ItemIcon::Agent,
    }
}

fn mode_glyph(mode: QueryMode) -> IconId {
    match mode {
        QueryMode::Unified => Glyph::Search.id(),
        QueryMode::Command => Glyph::Zap.id(),
        QueryMode::Window => Glyph::AppWindow.id(),
        QueryMode::Math => Glyph::Sliders.id(),
        QueryMode::Agent => Glyph::Zap.id(),
    }
}

fn action_whisper<'a>(item: &IntentItem, i18n: &'a Localizer) -> &'a str {
    let msg = match &item.action {
        PivotAction::LaunchApp(_) => {
            if item.is_running {
                Message::PivotActionFocus
            } else {
                Message::PivotActionOpen
            }
        }
        PivotAction::FocusWindow(_) => Message::PivotActionSwitch,
        PivotAction::SystemCommand(_) | PivotAction::DesktopEntry { .. } => Message::PivotActionRun,
        PivotAction::CopyCalculation(_) => Message::PivotActionCopy,
        PivotAction::AskAgent(_) => Message::PivotActionAsk,
    };
    i18n.text(msg)
}

/// Concise right-aligned context label for unselected rows, balancing visual
/// weight across the full horizontal width of the row.
fn right_context<'a>(item: &'a IntentItem, i18n: &'a Localizer) -> Option<&'a str> {
    item.subtitle
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(match item.kind {
            IntentKind::Window { .. } => Some(i18n.text(Message::PivotKindWindow)),
            IntentKind::System(_) | IntentKind::DesktopEntry { .. } => {
                Some(i18n.text(Message::PivotKindCommand))
            }
            _ => None,
        })
}

/// Outcome of a single frame's pointer interaction inside Pivot.
pub(super) enum RenderOutcome {
    None,
    ClearQuery,
    Activate(PivotAction),
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_pivot(
    state: &mut PivotState,
    motion: &PivotMotion,
    icons: &IconSet,
    design: &Design,
    frame: &mut Frame,
    panel: Rect,
    cursor: (f32, f32),
    pressed: bool,
    down: bool,
    i18n: &Localizer,
) -> RenderOutcome {
    let progress = motion.visibility.clamp(0.0, 1.0);
    let focused = state.is_open();
    let type_scale = design.typography;
    let muted = design.colors.menu_text_heading;

    // 1. Floating panel body (ProminentPanel, zero internal divider lines).
    let panel_mat = materials::surface(design, tessera_design::SurfaceRole::ProminentPanel);
    materials::place_floating(
        frame,
        "tessera-pivot-panel",
        tessera_design::SurfaceRole::ProminentPanel,
        design,
        panel,
        progress,
        panel_mat,
        |_| {},
    );

    // Harmonized interior opacity: slightly delayed fade-in so text never pops
    // ahead of the floating surface.
    let content_opacity = smoothstep(((progress - 0.12) / 0.88).clamp(0.0, 1.0));
    if content_opacity <= 0.001 {
        return RenderOutcome::None;
    }
    frame.set_opacity(content_opacity);

    let mut outcome = RenderOutcome::None;

    // 2. Search bar (clean leading glyph + TextField + quiet clear button).
    let search_rect = Rect {
        x: panel.x,
        y: panel.y,
        w: panel.w,
        h: SEARCH_HEIGHT,
    };
    let icon_rect = Rect {
        x: panel.x + 20.0,
        y: panel.y + (SEARCH_HEIGHT - 18.0) * 0.5,
        w: 18.0,
        h: 18.0,
    };
    let lead_glyph = mode_glyph(state.query_mode());
    frame.place(
        "tessera-pivot-search-icon",
        &chrome_place(
            icon_rect,
            LayoutOpts {
                padding: Insets::ZERO,
                ..Default::default()
            },
        ),
        |f| {
            f.push_style(optics_ui::Style::new().with_fg(muted));
            f.icon(lead_glyph, 18.0);
            f.pop_style();
        },
    );

    let has_query = !state.query().is_empty();
    let right_reserve = if has_query {
        CLEAR_BTN_SIZE + 22.0
    } else {
        20.0
    };
    let field = Rect {
        x: search_rect.x + 48.0,
        w: (search_rect.w - 48.0 - right_reserve).max(0.0),
        ..search_rect
    };
    frame.push_id("tessera-pivot-search");
    state.field.show(
        frame,
        field,
        i18n.text(Message::SearchApplications),
        design,
        type_scale.title,
        focused,
        cursor,
        pressed,
        down,
    );
    frame.pop_id();

    if has_query {
        let clear_rect = clear_button_rect(panel);
        let clear_hover = focused && contains(clear_rect, cursor.0, cursor.1);
        if pressed && clear_hover {
            outcome = RenderOutcome::ClearQuery;
        }
        frame.place(
            "tessera-pivot-clear",
            &chrome_place(
                clear_rect,
                LayoutOpts {
                    bg: if clear_hover {
                        design.selection.hover_tint
                    } else {
                        Color::TRANSPARENT
                    },
                    corner_radii: CornerRadii::uniform(CLEAR_BTN_SIZE * 0.5),
                    padding: Insets::ZERO,
                    cross: Align::Center,
                    ..surface_layout()
                },
            ),
            |f| {
                f.centered(clear_rect.w, clear_rect.h, |f| {
                    f.push_style(optics_ui::Style::new().with_fg(muted));
                    f.icon(Glyph::X.id(), 14.0);
                    f.pop_style();
                });
            },
        );
    }

    // 3. Unified smooth-scrolling row list (clipped to the morphing panel body).
    let list_y = list_origin_y(panel);
    let list_h = (panel.y + panel.h - PANEL_INSET_BOTTOM - list_y).max(0.0);
    let list_clip = Rect {
        x: panel.x,
        y: list_y,
        w: panel.w,
        h: list_h,
    };

    if list_clip.h > 1.0 {
        frame.clip_begin(list_clip);

        if state.items.is_empty() {
            if !state.query().trim().is_empty() {
                frame.place(
                    "tessera-pivot-empty",
                    &chrome_place(
                        list_clip,
                        LayoutOpts {
                            bg: Color::TRANSPARENT,
                            padding: Insets::ZERO,
                            cross: Align::Center,
                            ..surface_layout()
                        },
                    ),
                    |f| {
                        f.centered(list_clip.w, list_clip.h, |f| {
                            f.push_style(optics_ui::Style::new().with_fg(muted));
                            f.label_with(
                                i18n.text(Message::NoApplicationsFound),
                                &LabelOpts {
                                    size: type_scale.body,
                                    ..Default::default()
                                },
                            );
                            f.pop_style();
                        });
                    },
                );
            }
        } else {
            let (row_geos, total_h) = list_layout(&state.items);
            let scroll_px = motion.current_scroll();
            let row_x = panel.x + PANEL_INSET_X;
            let row_w = (panel.w - PANEL_INSET_X * 2.0).max(1.0);
            let row_radius = CornerRadii::uniform(design.radii.control);

            // 3a. Gliding neutral selection pill behind rows (zero border, pure luminance).
            if let Some((_, sel_h)) = target_selection_geometry(state) {
                let pill_rect = Rect {
                    x: row_x,
                    y: list_y + motion.current_selection_y() - scroll_px,
                    w: row_w,
                    h: sel_h,
                };
                if pill_rect.y + pill_rect.h > list_y && pill_rect.y < list_y + list_h {
                    let mut place = chrome_place(
                        pill_rect,
                        LayoutOpts {
                            bg: design.colors.menu_surface_hover,
                            corner_radii: row_radius,
                            padding: Insets::ZERO,
                            ..surface_layout()
                        },
                    );
                    place.unclamped = true;
                    frame.place("tessera-pivot-selection", &place, |_| {});
                }
            }

            // 3b. Visible rows only (culled to the clipped viewport).
            let clip_top = list_y;
            let clip_bottom = list_y + list_h;
            let expr_trimmed = state.query().trim().trim_start_matches('=').trim();

            for (idx, (item, &(y_off, h))) in state.items.iter().zip(&row_geos).enumerate() {
                let screen_y = list_y + y_off - scroll_px;
                if screen_y + h <= clip_top || screen_y >= clip_bottom {
                    continue;
                }
                let row = Rect {
                    x: row_x,
                    y: screen_y,
                    w: row_w,
                    h,
                };
                let selected = idx == state.search_selection;
                let hovered = focused
                    && contains(list_clip, cursor.0, cursor.1)
                    && contains(row, cursor.0, cursor.1);
                if pressed && hovered && matches!(outcome, RenderOutcome::None) {
                    outcome = RenderOutcome::Activate(item.action.clone());
                }

                let is_math = matches!(item.kind, IntentKind::Math);

                // Balanced single-line horizontal layout:
                // Left = icon + identity | Center = calm breathing space | Right = context / whisper.
                // Reserve exact padding (10 + 12), icon (24), three row gaps (3 * 12), and any
                // trailing glyph/dot so `left_budget + right_budget` never overflows `row.w`.
                let trailing_extra = if is_math && selected {
                    24.0
                } else if item.is_running && !selected {
                    17.0
                } else {
                    0.0
                };
                let text_budget = (row.w - 22.0 - ICON_SIZE - 36.0 - trailing_extra).max(60.0);
                let left_budget = text_budget * 0.62;
                let right_budget = text_budget * 0.38;

                let (left_text, right_text) = if is_math {
                    (
                        ellipsize(frame, expr_trimmed, type_scale.body, left_budget),
                        Some(ellipsize(
                            frame,
                            &item.title,
                            type_scale.title,
                            right_budget,
                        )),
                    )
                } else {
                    let left = ellipsize(frame, &item.title, type_scale.body, left_budget);
                    let right = if selected {
                        Some(action_whisper(item, i18n).to_owned())
                    } else {
                        right_context(item, i18n)
                            .map(|ctx| ellipsize(frame, ctx, type_scale.footnote, right_budget))
                    };
                    (left, right)
                };

                let mut row_place = chrome_place(
                    row,
                    LayoutOpts {
                        bg: if hovered && !selected {
                            design.selection.hover_tint
                        } else {
                            Color::TRANSPARENT
                        },
                        corner_radii: row_radius,
                        padding: Insets::ZERO,
                        ..surface_layout()
                    },
                );
                row_place.unclamped = true;
                frame.place(&format!("tessera-pivot-row-{idx}"), &row_place, |f| {
                    f.row()
                        .with_opts(&LayoutOpts {
                            width: row.w,
                            height: row.h,
                            gap: 12.0,
                            padding: Insets {
                                top: 0.0,
                                right: 12.0,
                                bottom: 0.0,
                                left: 10.0,
                            },
                            cross: Align::Center,
                            ..Default::default()
                        })
                        .show(|f| {
                            match &item_icon(&item.kind, icons) {
                                ItemIcon::App(ptr) => render_icon(f, *ptr),
                                ItemIcon::Glyph(id) => render_glyph(f, *id, muted),
                                ItemIcon::Math => render_glyph(f, Glyph::Sliders.id(), muted),
                                ItemIcon::Agent => render_glyph(f, Glyph::Zap.id(), muted),
                            }

                            if is_math {
                                f.push_style(optics_ui::Style::new().with_fg(muted));
                                f.label_with(
                                    &left_text,
                                    &LabelOpts {
                                        size: type_scale.body,
                                        ..Default::default()
                                    },
                                );
                                f.pop_style();
                            } else {
                                f.label_with(
                                    &left_text,
                                    &LabelOpts {
                                        size: type_scale.body,
                                        ..Default::default()
                                    },
                                );
                            }

                            f.flex(1.0);
                            f.spacer(0.0);

                            // Balanced right-side context / answer / whisper.
                            if is_math {
                                if let Some(ans) = &right_text {
                                    f.label_with(
                                        ans,
                                        &LabelOpts {
                                            size: type_scale.title,
                                            ..Default::default()
                                        },
                                    );
                                }
                                if selected {
                                    f.push_style(optics_ui::Style::new().with_fg(muted));
                                    f.label_with(
                                        "↵",
                                        &LabelOpts {
                                            size: type_scale.caption,
                                            ..Default::default()
                                        },
                                    );
                                    f.pop_style();
                                }
                            } else {
                                if let Some(right) = &right_text {
                                    f.push_style(optics_ui::Style::new().with_fg(muted));
                                    f.label_with(
                                        right,
                                        &LabelOpts {
                                            size: if selected {
                                                type_scale.caption
                                            } else {
                                                type_scale.footnote
                                            },
                                            ..Default::default()
                                        },
                                    );
                                    f.pop_style();
                                }
                                if item.is_running && !selected {
                                    let dot_color = muted.with_alpha(150);
                                    f.row()
                                        .with_opts(&sized_fill(5.0, 5.0, dot_color, 2.5))
                                        .show(|_| {});
                                }
                            }
                        });
                });
            }

            // 3c. Whisper-thin continuous scroll indicator when content overflows (no track).
            let max_scroll = (total_h - list_h).max(0.0);
            if max_scroll > 1.0 && list_h > 16.0 {
                let ratio = (list_h / total_h).clamp(0.12, 1.0);
                let thumb_h = (list_h * ratio).max(20.0);
                let frac = (scroll_px / max_scroll).clamp(0.0, 1.0);
                let thumb_rect = Rect {
                    x: panel.x + panel.w - 5.5,
                    y: list_y + frac * (list_h - thumb_h),
                    w: 3.0,
                    h: thumb_h,
                };
                frame.place(
                    "tessera-pivot-scroll-thumb",
                    &chrome_place(
                        thumb_rect,
                        LayoutOpts {
                            bg: muted.with_alpha(72),
                            corner_radii: CornerRadii::uniform(1.5),
                            padding: Insets::ZERO,
                            ..surface_layout()
                        },
                    ),
                    |_| {},
                );
            }
        }

        frame.clip_end();
    }

    frame.set_opacity(1.0);
    outcome
}

fn render_glyph(frame: &mut Frame, id: IconId, color: Color) {
    frame.centered(ICON_SIZE, ICON_SIZE, |f| {
        f.push_style(optics_ui::Style::new().with_fg(color));
        f.icon(id, 18.0);
        f.pop_style();
    });
}

pub fn render_icon(frame: &mut Frame, icon: Option<*mut c_void>) {
    frame.centered(ICON_SIZE, ICON_SIZE, |frame| match icon {
        Some(pointer) => unsafe {
            frame.image(
                pointer as *mut optics_ui::sys::optics_gfx_image,
                ICON_SIZE,
                ICON_SIZE,
            );
        },
        None => {
            frame.spacer(0.0);
        }
    });
}
