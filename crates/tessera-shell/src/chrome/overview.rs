//! The overview chrome (M9): a modal window/workspace picker in the GNOME
//! Activities mold. The compositor's main loop draws the live window
//! thumbnails onto the grid computed by the shared `crate::layout::overview`
//! geometry; this component draws the cell frames, labels, and the workspace
//! rail, and owns interaction: hover, click-to-focus, workspace switching,
//! and dismissal. It is a view mode over the same snapshots every other
//! component reads — it never mutates the window model itself.

use std::collections::HashMap;

use optics_ui::{Align, Color, CornerRadii, Frame, Input, Insets, LayoutOpts, Rect};
use tessera_design::materials::{chrome_place, place_floating, surface_layout};
use tessera_design::{Design, SurfaceRole};

use crate::component::{
    Chrome, ChromeCommand, ChromeEvents, ChromeUpdate, CursorShape, IconSet,
    InteractionDomainIntent, Localizer, Message, ellipsize,
};
use crate::layout::overview as geom;
use tessera_authority::interaction_domain::InteractionDomain;
use tessera_authority::interaction_domain::InteractionDomainId;
use tessera_authority::interaction_domain::InteractionDomainKind;
use tessera_authority::interaction_domain::InteractionDomainSnapshot;
use tessera_authority::interaction_domain::InteractionDomainState;
use tessera_desktop::window::Window;
use tessera_desktop::workspace::WorkspaceSnapshot;
use tessera_primitives::input::{KeyAction, KeyChar, Mods, XKB_KEY_ISO_Left_Tab, key_action};

/// Reveal/fade speed (per second, exponential approach).
const FADE_RATE: f32 = 14.0;
/// Hover/selection emphasis transition speed (per second).
const EMPHASIS_RATE: f32 = 18.0;
/// Floating title pill height under a thumbnail, in logical pixels.
const LABEL_PILL_H: i32 = 26;
/// Gap between thumbnail bottom edge and its floating title pill.
const LABEL_PILL_GAP: i32 = 8;
/// App icon size inside the floating title pill.
const LABEL_ICON_SIZE: f32 = 16.0;
/// Horizontal padding inside the floating title pill.
const LABEL_PILL_PAD_X: f32 = 10.0;
/// Gap between app icon and title text inside the pill.
const LABEL_ICON_GAP: f32 = 6.0;
/// Pointer travel before a press becomes a drag instead of a click.
const DRAG_THRESHOLD: f32 = 8.0;

/// The overview chrome component.
pub struct Overview {
    open: bool,
    /// Reveal fade: 0 = hidden, 1 = fully open.
    visibility: f32,
    anim_active: bool,
    /// Grid cell index under the cursor this frame.
    hovered: Option<usize>,
    /// Keyboard-selected window id (arrow keys / Tab), synced cleanly with pointer moves.
    selected: Option<tessera_desktop::window::WindowId>,
    /// Selectable target cells from the latest frame, used by `key_char` for
    /// 2D spatial navigation and `Tab` cycling.
    nav_cells: Vec<(tessera_desktop::window::WindowId, tessera_primitives::Rect)>,
    /// Focused window from the latest frame, used as the starting anchor when
    /// keyboard navigation begins with no active selection.
    focused_window: Option<tessera_desktop::window::WindowId>,
    /// Last pointer position so a stationary cursor does not override keyboard
    /// navigation.
    last_cursor: Option<(f32, f32)>,
    /// Per-window animated emphasis (`0.0` calm -> `1.0` hovered/selected),
    /// driving smooth ring transitions and waking quiescent frames on keyboard nav.
    emphasis: HashMap<tessera_desktop::window::WindowId, f32>,
    /// Set when keyboard selection changes so the next frame always repaints
    /// even if the compositor was quiescent.
    selection_dirty: bool,
    /// Decoded application icons for floating window title pills.
    icons: IconSet,
    /// Workspace rail tile index under the cursor this frame.
    rail_hovered: Option<usize>,
    /// Left button level last frame, so a click fires once on the press edge.
    prev_down: bool,
    /// Complete authority snapshot supplied by the compositor.
    interaction_domains: InteractionDomainSnapshot,
    /// Pressed window that may become a drag after crossing the threshold.
    drag_candidate: Option<tessera_desktop::window::WindowId>,
    drag_origin: Option<(f32, f32)>,
    dragging: bool,
    interaction_domain_hovered: Option<InteractionDomainId>,
    reduced_motion: bool,
    /// The design snapshot the overview paints from, from
    /// [`ChromeUpdate::Appearance`]. Seeded on registration by
    /// [`crate::Shell::add`] and refreshed when the desktop color scheme
    /// changes; defaults to the dark appearance until the first update arrives.
    design: Design,
}

impl Default for Overview {
    fn default() -> Overview {
        Overview::new()
    }
}

impl Overview {
    pub fn new() -> Overview {
        Overview {
            open: false,
            visibility: 0.0,
            anim_active: false,
            hovered: None,
            selected: None,
            nav_cells: Vec::new(),
            focused_window: None,
            last_cursor: None,
            emphasis: HashMap::new(),
            selection_dirty: false,
            icons: IconSet::default(),
            rail_hovered: None,
            prev_down: false,
            interaction_domains:
                tessera_authority::interaction_domain::InteractionDomainModel::new().snapshot(),
            drag_candidate: None,
            drag_origin: None,
            dragging: false,
            interaction_domain_hovered: None,
            reduced_motion: false,
            design: Design::dark(),
        }
    }

    fn advance(&mut self, dt: f32) {
        let target = if self.open { 1.0 } else { 0.0 };
        self.visibility = crate::widgets::motion::approach(
            self.visibility,
            target,
            FADE_RATE,
            dt,
            self.reduced_motion,
        );
        self.anim_active = (self.visibility - target).abs() > 0.002;
        if !self.anim_active {
            self.visibility = target;
        }
    }

    fn live_interaction_domains(&self) -> Vec<InteractionDomain> {
        self.interaction_domains
            .interaction_domains
            .iter()
            .filter(|interaction_domain| {
                interaction_domain.state != InteractionDomainState::Revoked
            })
            .filter(|interaction_domain| {
                interaction_domain.kind == InteractionDomainKind::Human
                    || (interaction_domain.kind == InteractionDomainKind::Agent
                        && self
                            .interaction_domains
                            .interaction_domains
                            .iter()
                            .any(|candidate| candidate.kind == InteractionDomainKind::Agent))
            })
            .cloned()
            .collect()
    }

    fn control_interaction_domain_for_window(
        &self,
        window: tessera_desktop::window::WindowId,
    ) -> Option<InteractionDomainId> {
        self.interaction_domains
            .interaction_groups
            .iter()
            .find(|group| group.windows.contains(&window))
            .map(|group| group.control_interaction_domain)
    }

    fn reset_drag(&mut self) {
        self.drag_candidate = None;
        self.drag_origin = None;
        self.dragging = false;
        self.interaction_domain_hovered = None;
    }

    fn select_step(&mut self, dir: Option<geom::NavDirection>, reverse_tab: bool) {
        if self.nav_cells.is_empty() {
            self.selected = None;
            return;
        }
        let order = geom::reading_order(&self.nav_cells);
        if order.is_empty() {
            self.selected = None;
            return;
        }

        // If nothing is selected yet, start from the currently focused window
        // (when present in the selectable set) or the first/last cell in reading order.
        let Some(current) = self
            .selected
            .filter(|id| self.nav_cells.iter().any(|(cid, _)| cid == id))
        else {
            let anchor = self
                .focused_window
                .filter(|id| self.nav_cells.iter().any(|(cid, _)| cid == id));
            self.selected = match (dir, anchor) {
                (Some(d), Some(cur)) => {
                    geom::navigate_spatial(&self.nav_cells, cur, d).or(Some(cur))
                }
                (None, Some(cur)) => {
                    let pos = order.iter().position(|id| *id == cur).unwrap_or(0);
                    let next = if reverse_tab {
                        (pos + order.len() - 1) % order.len()
                    } else {
                        (pos + 1) % order.len()
                    };
                    Some(order[next])
                }
                (_, None) => {
                    if reverse_tab {
                        order.last().copied()
                    } else {
                        order.first().copied()
                    }
                }
            };
            self.selection_dirty = true;
            return;
        };

        if let Some(d) = dir {
            if let Some(next) = geom::navigate_spatial(&self.nav_cells, current, d) {
                self.selected = Some(next);
            }
        } else if let Some(pos) = order.iter().position(|id| *id == current) {
            let next = if reverse_tab {
                (pos + order.len() - 1) % order.len()
            } else {
                (pos + 1) % order.len()
            };
            self.selected = Some(order[next]);
        }
        self.selection_dirty = true;
    }

    fn advance_emphasis(&mut self, windows: &[Window], dt: f32) {
        self.emphasis
            .retain(|id, _| windows.iter().any(|w| w.id == *id));
        let mut any_moving = false;
        for (i, w) in windows.iter().enumerate() {
            let active = self.hovered == Some(i) || self.selected == Some(w.id);
            let target = if active { 1.0 } else { 0.0 };
            let entry = self.emphasis.entry(w.id).or_insert(0.0);
            *entry = crate::widgets::motion::approach(
                *entry,
                target,
                EMPHASIS_RATE,
                dt,
                self.reduced_motion,
            );
            if (*entry - target).abs() > 0.005 {
                any_moving = true;
            } else {
                *entry = target;
            }
        }
        if any_moving {
            self.anim_active = true;
        }
        self.selection_dirty = false;
    }
}

impl Chrome for Overview {
    fn hot_zone_capability(&self) -> Option<tessera_desktop::hot_zone::HotZoneCapability> {
        Some(tessera_desktop::hot_zone::HotZoneTarget::Overview.capability())
    }
    fn render(
        &mut self,
        frame: &mut Frame,
        input: &Input,
        windows: &[Window],
        workspaces: &WorkspaceSnapshot,
        i18n: &Localizer,
        out: &mut ChromeEvents,
    ) {
        let raw = input.as_raw();
        let display = tessera_primitives::Rect::new(
            0,
            0,
            raw.display_size.x as i32,
            raw.display_size.y as i32,
        );
        let cursor = raw.cursor;
        let down = raw.mouse_down.first().copied().unwrap_or(false);
        let pressed = down && !self.prev_down;
        let released =
            raw.mouse_released.first().copied().unwrap_or(false) || (!down && self.prev_down);

        // Geometry tracks the compositor's thumbnail pass, which sampled
        // `overview_progress` at the start of this frame — i.e. the
        // visibility left by last frame's advance. Capture it before
        // advancing so cell frames stay glued to their flying thumbnails;
        // alpha below uses the freshly advanced visibility.
        let frame_t = self.visibility;
        self.advance(raw.dt_seconds.max(0.0));
        self.prev_down = down;
        if self.visibility <= 0.001 && !self.open {
            self.hovered = None;
            self.selected = None;
            self.nav_cells.clear();
            self.focused_window = None;
            self.last_cursor = None;
            self.emphasis.clear();
            self.selection_dirty = false;
            self.rail_hovered = None;
            self.reset_drag();
            return;
        }

        // The rail appears whenever the focused output owns more than one
        // workspace — the same condition the thumbnail pass uses.
        let rail_tiles: Vec<(tessera_desktop::workspace::WorkspaceId, bool)> = workspaces
            .outputs
            .first()
            .map(|o| {
                o.workspaces
                    .iter()
                    .map(|w| (w.id, Some(w.id) == o.current))
                    .collect()
            })
            .unwrap_or_default();
        let has_rail = rail_tiles.len() > 1;
        let live_interaction_domains = self.live_interaction_domains();
        let has_interaction_domain_shelf = live_interaction_domains
            .iter()
            .any(|interaction_domain| interaction_domain.kind == InteractionDomainKind::Agent);
        let area = geom::grid_area_with_interaction_domain_shelf(
            display,
            has_rail,
            has_interaction_domain_shelf,
        );
        // Mission Control proportional packed layout: the same geometry the
        // compositor's thumbnail pass computes, so hover, keyboard navigation,
        // and clicks land on the exact cell the user sees.
        let window_rects: Vec<(tessera_desktop::window::WindowId, tessera_primitives::Rect)> =
            windows
                .iter()
                .map(|w| {
                    (
                        w.id,
                        tessera_primitives::Rect {
                            origin: w.position,
                            size: w.size,
                        },
                    )
                })
                .collect();
        let targets: Vec<tessera_primitives::Rect> =
            geom::mission_control_layout(area, &window_rects)
                .into_iter()
                .map(|(_, target)| target)
                .collect();
        self.nav_cells = windows
            .iter()
            .zip(targets.iter())
            .filter(|(w, _)| !w.read_only)
            .map(|(w, target)| (w.id, *target))
            .collect();
        self.focused_window = windows.iter().find(|w| w.state.activated).map(|w| w.id);
        if let Some(sel) = self.selected
            && !self.nav_cells.iter().any(|(id, _)| *id == sel)
        {
            self.selected = None;
        }
        let cursor_moved = self
            .last_cursor
            .is_none_or(|(lx, ly)| (cursor.x - lx).abs() > 0.5 || (cursor.y - ly).abs() > 0.5);
        self.last_cursor = Some((cursor.x, cursor.y));

        let tiles = geom::rail(display, rail_tiles.len());
        let interaction_domain_tiles = if has_interaction_domain_shelf {
            geom::interaction_domain_shelf(display, live_interaction_domains.len())
        } else {
            Vec::new()
        };

        // Capture pre-advance emphasis so hit-testing, focus rings, and pills
        // stay glued to the compositor's micro-lifted thumbnails this frame.
        let frame_emphasis = self.emphasis.clone();

        // Hover and drag-source resolution over the exact lifted cells the
        // texture pass draws. A click focuses; crossing the threshold starts an
        // authority drag.
        self.hovered = None;
        self.rail_hovered = None;
        self.interaction_domain_hovered = None;
        for (i, (target, window)) in targets.iter().zip(windows.iter()).enumerate() {
            let w_emph = frame_emphasis.get(&window.id).copied().unwrap_or(0.0);
            let cell = geom::lifted_cell(animated_cell(*target, window, frame_t), w_emph);
            if contains_rect(cell, cursor.x, cursor.y) {
                self.hovered = Some(i);
                if cursor_moved && !window.read_only {
                    self.selected = Some(window.id);
                }
                if pressed {
                    self.drag_candidate = Some(window.id);
                    self.drag_origin = Some((cursor.x, cursor.y));
                }
            }
        }
        if down
            && self.drag_candidate.is_some()
            && self.drag_origin.is_some_and(|origin| {
                (cursor.x - origin.0).hypot(cursor.y - origin.1) >= DRAG_THRESHOLD
            })
        {
            self.dragging = true;
        }
        for (i, tile) in tiles.iter().enumerate() {
            if contains_rect(*tile, cursor.x, cursor.y) {
                self.rail_hovered = Some(i);
                if pressed && self.drag_candidate.is_none() {
                    out.overview_switch = Some(rail_tiles[i].0);
                    // Stay open: the refreshed window set animates in.
                }
            }
        }
        if self.dragging {
            for (interaction_domain, tile) in live_interaction_domains
                .iter()
                .zip(interaction_domain_tiles.iter())
            {
                if contains_rect(*tile, cursor.x, cursor.y)
                    && interaction_domain.state == InteractionDomainState::Active
                {
                    self.interaction_domain_hovered = Some(interaction_domain.id);
                }
            }
        }

        if released {
            if let Some(window) = self.drag_candidate {
                if self.dragging {
                    if let Some(target) = self.interaction_domain_hovered
                        && self.control_interaction_domain_for_window(window) != Some(target)
                    {
                        out.interaction_domain_intents.push(
                            InteractionDomainIntent::TransferWindow {
                                window,
                                target,
                                retain_source_as_observer: true,
                                expected_revision: self.interaction_domains.revision,
                            },
                        );
                    }
                } else if self
                    .hovered
                    .and_then(|index| windows.get(index))
                    .is_some_and(|candidate| candidate.id == window && !candidate.read_only)
                {
                    out.overview_pick = Some(window);
                    self.open = false;
                    self.anim_active = true;
                }
            }
            self.reset_drag();
        }
        // A press that lands on neither a cell nor the rail dismisses the
        // overview (GNOME-style click-away). Keep painting this frame so the
        // exit fade begins without a 1-frame blank flash.
        if pressed
            && self.hovered.is_none()
            && self.rail_hovered.is_none()
            && !interaction_domain_tiles
                .iter()
                .any(|tile| contains_rect(*tile, cursor.x, cursor.y))
        {
            self.open = false;
            self.anim_active = true;
            self.reset_drag();
        }

        // Advance per-window hover/selection emphasis for the next frame.
        self.advance_emphasis(windows, raw.dt_seconds.max(0.0));

        // One frame-scoped switch fades the whole overview uniformly —
        // frames, labels, and any future imagery — stamped per node at
        // build time. Restored at the end of render; optics-ui also resets it
        // every frame begin.
        frame.set_opacity(self.visibility);

        // Workspace rail ("Spaces" bar): the translucent top shelf and outer
        // tile shadows are drawn by the compositor *beneath* the live workspace
        // miniatures; chrome adds only the crisp frame, active accent ring, and
        // centered workspace number caption.
        let design = self.design;
        let colors = design.colors;
        let radii = design.radii;
        let typography = design.typography;
        let panel_style = design.surfaces.for_role(SurfaceRole::FloatingPanel);
        if has_rail {
            for (i, tile) in tiles.iter().enumerate() {
                let (_, current) = rail_tiles[i];
                let hovered = self.rail_hovered == Some(i);
                let bg = if current {
                    colors.application_accent.with_alpha(38)
                } else if hovered {
                    design.selection.hover_tint
                } else {
                    Color::TRANSPARENT
                };
                let border = if current {
                    colors.application_accent.with_alpha(255)
                } else if hovered {
                    colors.application_accent.with_alpha(190)
                } else {
                    panel_style.border
                };
                let tile_ui = to_ui(*tile);
                frame.place(
                    &format!("tessera-overview-ws-{i}"),
                    &chrome_place(
                        tile_ui,
                        LayoutOpts {
                            bg,
                            border,
                            border_width: if current {
                                2.0
                            } else {
                                design.strokes.hairline
                            },
                            corner_radii: CornerRadii::uniform(radii.control),
                            padding: Insets::ZERO,
                            ..surface_layout()
                        },
                    ),
                    |_| {},
                );
                let caption = Rect {
                    x: tile.origin.x as f32,
                    y: (tile.origin.y + tile.size.h - geom::RAIL_LABEL_H) as f32,
                    w: tile.size.w as f32,
                    h: geom::RAIL_LABEL_H as f32,
                };
                frame.place(
                    &format!("tessera-overview-ws-label-{i}"),
                    &chrome_place(caption, surface_layout()),
                    move |frame| {
                        frame.centered(caption.w, caption.h, move |frame| {
                            frame.label_with(
                                &format!("{}", i + 1),
                                &optics_ui::LabelOpts {
                                    size: typography.caption,
                                    ..Default::default()
                                },
                            );
                        });
                    },
                );
            }
        }

        // Interaction Domain shelf: active targets accept a dragged interaction group.
        // Paused targets remain visible for state awareness but fail closed as
        // transfer destinations.
        if has_interaction_domain_shelf {
            for (i, (interaction_domain, tile)) in live_interaction_domains
                .iter()
                .zip(interaction_domain_tiles.iter())
                .enumerate()
            {
                let hovered = self.interaction_domain_hovered == Some(interaction_domain.id);
                let active = interaction_domain.state == InteractionDomainState::Active;
                let bg = if hovered {
                    colors.application_accent.with_alpha(235)
                } else if active {
                    colors.application_surface.with_alpha(225)
                } else {
                    colors.application_surface.with_alpha(190)
                };
                let label = interaction_domain.label.clone();
                let status = match interaction_domain.state {
                    InteractionDomainState::Active => i18n.text(Message::InteractionDomainActive),
                    InteractionDomainState::Paused => i18n.text(Message::InteractionDomainPaused),
                    InteractionDomainState::Revoked => i18n.text(Message::InteractionDomainRevoked),
                };
                let hint = if interaction_domain.kind == InteractionDomainKind::Human {
                    i18n.text(Message::PhysicalDesktop)
                } else if active {
                    i18n.text(Message::DropWindowHere)
                } else {
                    i18n.text(Message::InteractionDomainPaused)
                };
                frame.place(
                    &format!("tessera-overview-interaction_domain-{i}"),
                    &chrome_place(
                        to_ui(*tile),
                        LayoutOpts {
                            bg,
                            border: if hovered {
                                colors.application_accent.with_alpha(255)
                            } else {
                                colors.application_border.with_alpha(150)
                            },
                            border_width: if hovered { 2.0 } else { 1.0 },
                            corner_radii: optics_ui::CornerRadii::uniform(radii.control),
                            ..surface_layout()
                        },
                    ),
                    move |frame| {
                        frame
                            .column()
                            .with_opts(&LayoutOpts {
                                width: tile.size.w as f32,
                                height: tile.size.h as f32,
                                gap: 3.0,
                                padding: optics_ui::Insets::all(10.0),
                                cross: Align::Start,
                                ..Default::default()
                            })
                            .show(move |frame| {
                                frame.heading(&label, 3);
                                frame.label_with(
                                    status,
                                    &optics_ui::LabelOpts {
                                        size: typography.caption,
                                        ..Default::default()
                                    },
                                );
                                frame.label_with(
                                    hint,
                                    &optics_ui::LabelOpts {
                                        size: typography.caption,
                                        ..Default::default()
                                    },
                                );
                            });
                    },
                );
            }
        }

        // Empty workspace state: render a calm, centered floating workspace
        // capsule so opening Overview on an empty workspace feels intentional.
        if windows.is_empty() && !rail_tiles.is_empty() {
            let current_idx = rail_tiles
                .iter()
                .position(|(_, current)| *current)
                .map(|i| i + 1)
                .unwrap_or(1);
            let hint = i18n.glance_workspace_position(current_idx, rail_tiles.len());
            let text_w = frame.measure_text(&hint, typography.label).width;
            let pill_w = (text_w + 28.0).clamp(110.0, (area.size.w - 32).max(110) as f32);
            let pill_h = 34.0_f32;
            let pill_rect = Rect {
                x: area.origin.x as f32 + (area.size.w as f32 - pill_w) * 0.5,
                y: area.origin.y as f32 + (area.size.h as f32 - pill_h) * 0.5,
                w: pill_w,
                h: pill_h,
            };
            place_floating(
                frame,
                "tessera-overview-empty-state",
                SurfaceRole::FloatingPanel,
                &design,
                pill_rect,
                self.visibility,
                LayoutOpts {
                    bg: panel_style
                        .body
                        .with_alpha((f32::from(panel_style.body.a()) * 0.88).round() as u8),
                    border: panel_style.border,
                    border_width: panel_style.border_width,
                    corner_radii: CornerRadii::uniform(radii.chip),
                    padding: Insets::ZERO,
                    ..surface_layout()
                },
                move |frame| {
                    frame.centered(pill_rect.w, pill_rect.h, move |frame| {
                        frame.label_with(
                            &hint,
                            &optics_ui::LabelOpts {
                                size: typography.label,
                                ..Default::default()
                            },
                        );
                    });
                },
            );
        }

        // Cell focus rings + floating capsule title pills over the compositor's
        // shadowed, rounded-clipped live thumbnails. Paint emphasized cells
        // last to match the compositor's Z-order.
        let fallback_title = i18n.text(Message::UntitledWindow);
        let cell_radius = (geom::CELL_CORNER_RADIUS * frame_t).max(radii.menu_item * frame_t);
        let mut draw_order: Vec<usize> = (0..windows.len()).collect();
        draw_order.sort_by(|&a, &b| {
            let ea = frame_emphasis.get(&windows[a].id).copied().unwrap_or(0.0);
            let eb = frame_emphasis.get(&windows[b].id).copied().unwrap_or(0.0);
            ea.total_cmp(&eb).then_with(|| a.cmp(&b))
        });
        for i in draw_order {
            let target = &targets[i];
            let window = &windows[i];
            let w_emph = frame_emphasis.get(&window.id).copied().unwrap_or(0.0);
            let cell = geom::lifted_cell(animated_cell(*target, window, frame_t), w_emph);
            let cell_ui = to_ui(cell);
            let is_active = w_emph > 0.5;
            let calm_border = if window.read_only {
                // Intentional content color: the amber read-only warning is
                // content styling, not a scheme-token role.
                Color::rgba(192, 157, 86, 190)
            } else {
                panel_style.border
            };
            let active_border = if window.read_only {
                Color::rgba(192, 157, 86, 255)
            } else {
                colors.application_accent.with_alpha(255)
            };
            let border = calm_border.lerp(active_border, w_emph);
            let border_width = design.strokes.hairline + (2.5 - design.strokes.hairline) * w_emph;
            frame.place(
                &format!("tessera-overview-cell-{i}"),
                &chrome_place(
                    cell_ui,
                    LayoutOpts {
                        bg: Color::TRANSPARENT,
                        border,
                        border_width,
                        corner_radii: CornerRadii::uniform(cell_radius),
                        padding: Insets::ZERO,
                        ..surface_layout()
                    },
                ),
                |_| {},
            );

            let mut full_title = resolve_overview_hierarchy_title(window, windows);
            if full_title.is_empty() {
                full_title.push_str(fallback_title);
            }
            if window.read_only {
                full_title.push_str(" · ");
                full_title.push_str(i18n.text(Message::ReadOnlyMirror));
            }

            let icon = window
                .app_id
                .as_deref()
                .and_then(|app_id| self.icons.get(&app_id.to_ascii_lowercase()))
                .or_else(|| self.icons.default_icon());
            let icon_footprint = if icon.is_some() {
                LABEL_ICON_SIZE + LABEL_ICON_GAP
            } else {
                0.0
            };
            let max_pill_w = (cell.size.w as f32)
                .max(168.0)
                .min((display.size.w - 32).max(80) as f32);
            let max_text_w = (max_pill_w - 2.0 * LABEL_PILL_PAD_X - icon_footprint).max(0.0);
            let fitted_label = ellipsize(frame, &full_title, typography.label, max_text_w);
            let text_w = if fitted_label.is_empty() {
                0.0
            } else {
                frame.measure_text(&fitted_label, typography.label).width
            };
            let pill_w = (2.0 * LABEL_PILL_PAD_X + icon_footprint + text_w)
                .min(max_pill_w)
                .max(36.0);
            let pill_x = (cell.origin.x as f32 + (cell.size.w as f32 - pill_w) * 0.5)
                .clamp(16.0, (display.size.w as f32 - pill_w - 16.0).max(16.0));
            let pill_rect = Rect {
                x: pill_x,
                y: (cell.origin.y + cell.size.h + LABEL_PILL_GAP) as f32,
                w: pill_w,
                h: LABEL_PILL_H as f32,
            };
            let pill_bg = panel_style
                .body
                .with_alpha((f32::from(panel_style.body.a()) * 0.88).round() as u8)
                .lerp(colors.application_accent.with_alpha(230), w_emph);
            let (pill_border, pill_border_width) = if panel_style.border_width > 0.0 {
                (
                    panel_style
                        .border
                        .lerp(colors.application_accent.with_alpha(255), w_emph),
                    panel_style.border_width,
                )
            } else if w_emph > 0.001 {
                (
                    colors
                        .application_accent
                        .with_alpha((255.0 * w_emph).round() as u8),
                    design.strokes.hairline,
                )
            } else {
                (Color::TRANSPARENT, 0.0)
            };
            let icon_tint = if is_active {
                colors.application_text
            } else {
                colors.application_text.with_alpha(230)
            };
            place_floating(
                frame,
                &format!("tessera-overview-label-{i}"),
                SurfaceRole::FloatingPanel,
                &design,
                pill_rect,
                self.visibility,
                LayoutOpts {
                    bg: pill_bg,
                    border: pill_border,
                    border_width: pill_border_width,
                    corner_radii: CornerRadii::uniform(radii.chip),
                    padding: Insets::ZERO,
                    ..surface_layout()
                },
                move |frame| {
                    frame
                        .row()
                        .with_opts(&LayoutOpts {
                            width: pill_rect.w,
                            height: pill_rect.h,
                            gap: LABEL_ICON_GAP,
                            padding: Insets {
                                top: 0.0,
                                right: LABEL_PILL_PAD_X,
                                bottom: 0.0,
                                left: LABEL_PILL_PAD_X,
                            },
                            cross: Align::Center,
                            ..Default::default()
                        })
                        .show(move |frame| {
                            if let Some(icon) = icon {
                                unsafe {
                                    frame.image_tinted(
                                        icon as *mut optics_ui::sys::optics_gfx_image,
                                        LABEL_ICON_SIZE,
                                        LABEL_ICON_SIZE,
                                        icon_tint,
                                    );
                                }
                            }
                            if !fitted_label.is_empty() {
                                frame.label_with(
                                    &fitted_label,
                                    &optics_ui::LabelOpts {
                                        size: typography.label,
                                        ..Default::default()
                                    },
                                );
                            }
                        });
                },
            );
        }

        if self.dragging {
            let ghost = Rect {
                x: cursor.x - 66.0,
                y: cursor.y - 24.0,
                w: 132.0,
                h: 48.0,
            };
            frame.place(
                "tessera-overview-interaction_domain-drag-ghost",
                &chrome_place(
                    ghost,
                    LayoutOpts {
                        bg: colors.application_accent.with_alpha(230),
                        border: colors.application_accent.with_alpha(255),
                        border_width: 1.0,
                        corner_radii: optics_ui::CornerRadii::uniform(radii.control),
                        ..surface_layout()
                    },
                ),
                |frame| {
                    frame.centered(ghost.w, ghost.h, |frame| {
                        frame.label_with(
                            i18n.text(Message::MoveToInteractionDomain),
                            &optics_ui::LabelOpts {
                                size: typography.footnote,
                                ..Default::default()
                            },
                        )
                    });
                },
            );
        }

        frame.set_opacity(1.0);
    }

    fn captures_keyboard(&self) -> bool {
        self.open
    }

    fn captures_pointer(
        &self,
        _x: f32,
        _y: f32,
        _display: (f32, f32),
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
    ) -> bool {
        self.open || self.visibility > 0.01
    }

    fn modal_active(&self) -> bool {
        self.open || self.visibility > 0.01
    }

    fn requires_composition(&self) -> bool {
        self.open || self.visibility > 0.01
    }

    /// The overview renders while modal — it *is* the modal component.
    fn visible_during_modal(&self) -> bool {
        true
    }

    fn cursor_shape_at(
        &self,
        _x: f32,
        _y: f32,
        _display: (f32, f32),
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
    ) -> Option<CursorShape> {
        Some(if self.dragging {
            CursorShape::Grabbing
        } else {
            CursorShape::Default
        })
    }

    fn key_char(&mut self, key: &KeyChar, out: &mut ChromeEvents) {
        if key.keysym == XKB_KEY_ISO_Left_Tab {
            self.select_step(None, true);
            return;
        }
        match key_action(key.keysym, key.ch) {
            KeyAction::Escape => {
                self.open = false;
                self.anim_active = true;
                self.selected = None;
                self.reset_drag();
            }
            KeyAction::Left => self.select_step(Some(geom::NavDirection::Left), false),
            KeyAction::Right => self.select_step(Some(geom::NavDirection::Right), false),
            KeyAction::Up => self.select_step(Some(geom::NavDirection::Up), false),
            KeyAction::Down => self.select_step(Some(geom::NavDirection::Down), false),
            KeyAction::Tab => {
                self.select_step(None, key.mods.has(Mods::SHIFT));
            }
            KeyAction::Enter => {
                let pick = self
                    .selected
                    .filter(|id| self.nav_cells.iter().any(|(cid, _)| cid == id))
                    .or_else(|| {
                        self.focused_window
                            .filter(|id| self.nav_cells.iter().any(|(cid, _)| cid == id))
                    })
                    .or_else(|| self.nav_cells.first().map(|(id, _)| *id));
                if let Some(wid) = pick {
                    out.overview_pick = Some(wid);
                    self.open = false;
                    self.anim_active = true;
                    self.selected = None;
                    self.reset_drag();
                }
            }
            _ => {}
        }
    }

    fn command(&mut self, command: &ChromeCommand<'_>, _out: &mut ChromeEvents) {
        match command {
            ChromeCommand::ToggleOverview => {
                self.open = !self.open;
                self.selected = None;
                self.last_cursor = None;
                if self.open {
                    self.anim_active = true;
                }
            }
            ChromeCommand::CloseOverview | ChromeCommand::DismissModal if self.open => {
                self.open = false;
                self.selected = None;
                self.anim_active = true;
            }
            _ => {}
        }
    }

    fn overview_active(&self) -> bool {
        self.open
    }

    fn overview_progress(&self) -> f32 {
        self.visibility
    }

    fn overview_emphasis(&self) -> Vec<(tessera_desktop::window::WindowId, f32)> {
        self.emphasis.iter().map(|(&id, &w)| (id, w)).collect()
    }

    fn anim_pending(&self) -> bool {
        self.anim_active || self.selection_dirty
    }

    fn update(&mut self, update: ChromeUpdate<'_>) {
        match update {
            ChromeUpdate::ReducedMotion(reduced) => self.reduced_motion = reduced,
            ChromeUpdate::AppCatalog(catalog) => self.icons = catalog.icons.clone(),
            ChromeUpdate::InteractionDomains(snapshot) => {
                self.interaction_domains = snapshot.clone();
            }
            ChromeUpdate::Appearance(design) => self.design = *design,
            _ => {}
        }
    }
}

fn contains_rect(rect: tessera_primitives::Rect, x: f32, y: f32) -> bool {
    x >= rect.origin.x as f32
        && y >= rect.origin.y as f32
        && x < (rect.origin.x + rect.size.w) as f32
        && y < (rect.origin.y + rect.size.h) as f32
}

/// The cell a window's thumbnail occupies this frame: the shared fly-in
/// interpolation from the window's real geometry to its Mission Control target
/// rect, keyed on the same progress the compositor's thumbnail pass used.
fn animated_cell(
    target: tessera_primitives::Rect,
    window: &Window,
    t: f32,
) -> tessera_primitives::Rect {
    geom::animated_target(
        target,
        tessera_primitives::Rect {
            origin: window.position,
            size: window.size,
        },
        t,
    )
}

fn to_ui(rect: tessera_primitives::Rect) -> Rect {
    Rect {
        x: rect.origin.x as f32,
        y: rect.origin.y as f32,
        w: rect.size.w as f32,
        h: rect.size.h as f32,
    }
}

fn resolve_overview_hierarchy_title(window: &Window, windows: &[Window]) -> String {
    let mut chain = Vec::new();
    let mut current_id = window.parent_id;
    let mut depth = 0;
    while let Some(pid) = current_id {
        if depth >= 10 {
            break;
        }
        if let Some(parent) = windows.iter().find(|w| w.id == pid) {
            let p_title = parent
                .title
                .as_deref()
                .or(parent.app_id.as_deref())
                .unwrap_or_default();
            if !p_title.is_empty() {
                chain.push(p_title);
            }
            current_id = parent.parent_id;
            depth += 1;
        } else {
            break;
        }
    }
    let own_title = window
        .title
        .as_deref()
        .or(window.app_id.as_deref())
        .unwrap_or_default();

    if chain.is_empty() {
        if window.suspended_by_modal {
            format!("{own_title} ⧗")
        } else {
            own_title.to_string()
        }
    } else {
        chain.reverse();
        let mut full = chain.join(" › ");
        full.push_str(" › ");
        full.push_str(own_title);
        if window.suspended_by_modal {
            full.push_str(" ⧗");
        }
        full
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessera_desktop::window::Window;
    use tessera_desktop::window::WindowId;

    #[test]
    fn overview_hierarchy_title_resolves_breadcrumbs() {
        let parent = Window {
            id: WindowId(1),
            title: Some("Editor".into()),
            ..Default::default()
        };
        let dialog = Window {
            id: WindowId(2),
            title: Some("Find & Replace".into()),
            parent_id: Some(WindowId(1)),
            ..Default::default()
        };
        let windows = vec![parent.clone(), dialog.clone()];

        assert_eq!(
            resolve_overview_hierarchy_title(&parent, &windows),
            "Editor"
        );
        assert_eq!(
            resolve_overview_hierarchy_title(&dialog, &windows),
            "Editor › Find & Replace"
        );
    }

    #[test]
    fn keyboard_navigation_selects_and_confirms_window() {
        use tessera_primitives::input::{
            XKB_KEY_Down, XKB_KEY_Escape, XKB_KEY_Return, XKB_KEY_Right, XKB_KEY_Tab,
        };

        let mut ov = Overview::new();
        ov.open = true;
        ov.nav_cells = vec![
            (
                WindowId(1),
                tessera_primitives::Rect::new(100, 100, 300, 200),
            ),
            (
                WindowId(2),
                tessera_primitives::Rect::new(450, 100, 300, 200),
            ),
            (
                WindowId(3),
                tessera_primitives::Rect::new(100, 360, 300, 200),
            ),
        ];
        ov.focused_window = Some(WindowId(1));

        let mut out = ChromeEvents::default();
        // Right from focused window 1 moves to window 2.
        ov.key_char(
            &KeyChar {
                keysym: XKB_KEY_Right,
                ch: None,
                mods: Mods::NONE,
            },
            &mut out,
        );
        assert_eq!(ov.selected, Some(WindowId(2)));
        assert!(ov.anim_pending());

        // Shift+Tab steps back to window 1.
        ov.key_char(
            &KeyChar {
                keysym: XKB_KEY_ISO_Left_Tab,
                ch: None,
                mods: Mods::SHIFT,
            },
            &mut out,
        );
        assert_eq!(ov.selected, Some(WindowId(1)));

        // Down from window 1 moves to window 3.
        ov.key_char(
            &KeyChar {
                keysym: XKB_KEY_Down,
                ch: None,
                mods: Mods::NONE,
            },
            &mut out,
        );
        assert_eq!(ov.selected, Some(WindowId(3)));

        // Tab wraps around from window 3 to window 1.
        ov.key_char(
            &KeyChar {
                keysym: XKB_KEY_Tab,
                ch: None,
                mods: Mods::NONE,
            },
            &mut out,
        );
        assert_eq!(ov.selected, Some(WindowId(1)));

        // Enter confirms window 1 and closes overview.
        ov.key_char(
            &KeyChar {
                keysym: XKB_KEY_Return,
                ch: None,
                mods: Mods::NONE,
            },
            &mut out,
        );
        assert_eq!(out.overview_pick, Some(WindowId(1)));
        assert!(!ov.open);

        // Escape dismisses without picking.
        ov.open = true;
        ov.selected = Some(WindowId(2));
        let mut out2 = ChromeEvents::default();
        ov.key_char(
            &KeyChar {
                keysym: XKB_KEY_Escape,
                ch: None,
                mods: Mods::NONE,
            },
            &mut out2,
        );
        assert_eq!(out2.overview_pick, None);
        assert!(!ov.open);
        assert_eq!(ov.selected, None);
    }
}
