//! The vista chrome (M9): a modal window/workspace picker in the GNOME
//! Activities mold. The compositor's main loop draws the live window
//! thumbnails onto the grid computed by the shared `crate::layout::vista`
//! geometry; this component draws the cell frames, labels, and the workspace
//! rail, and owns interaction: hover, click-to-focus, workspace switching,
//! and dismissal. It is a view mode over the same snapshots every other
//! component reads — it never mutates the window model itself.

use std::sync::Arc;

use optics_ui::{Align, Color, CornerRadii, Frame, Input, Insets, LayoutOpts, Rect};
use tessera_design::Design;
use tessera_design::materials::{chrome_place, surface_layout};

use crate::layout::vista as geom;
use crate::types::{InteractionDomainIntent, VistaPickMode};
use tessera_authority::interaction_domain::InteractionDomain;
use tessera_authority::interaction_domain::InteractionDomainId;
use tessera_authority::interaction_domain::InteractionDomainKind;
use tessera_authority::interaction_domain::InteractionDomainSnapshot;
use tessera_authority::interaction_domain::InteractionDomainState;
use tessera_desktop::window::Window;
use tessera_desktop::workspace::WorkspaceSnapshot;
use tessera_primitives::input::{KeyAction, KeyChar, Mods, XKB_KEY_ISO_Left_Tab, key_action};
use tessera_shell::component::{
    Chrome, ChromeCommand, ChromeEvents, ChromeUpdate, CursorShape, IconSet, Localizer, Message,
    ellipsize, fit_line, window_title,
};

const LABEL_ICON_SIZE: f32 = 16.0;
/// Gap between app icon and title text in the caption.
const LABEL_ICON_GAP: f32 = 6.0;
/// Pointer travel before a press becomes a drag instead of a click.
const DRAG_THRESHOLD: f32 = 8.0;
/// Bottom floating action bar geometry in ScreenCast pick mode.
const PICK_BAR_HEIGHT: f32 = 60.0;
const PICK_BAR_MARGIN: f32 = 24.0;
const PICK_BAR_RESERVE: f32 = 96.0;
const PICK_BAR_PAD_X: f32 = 18.0;
const PICK_PILL_HEIGHT: f32 = 34.0;
const PICK_PILL_PAD_X: f32 = 14.0;
const PICK_PILL_GAP: f32 = 8.0;

#[derive(Debug, Clone)]
enum PickBarAction {
    Workspace(tessera_desktop::workspace::WorkspaceId),
    Output(Option<String>),
    Cancel,
}

struct PickPill {
    label: String,
    action: PickBarAction,
    rect: Rect,
}

/// The vista chrome component.
pub struct Vista {
    open: bool,
    /// Reveal fade: 0 = hidden, 1 = fully open.
    visibility: f32,
    /// Reveal at gesture takeover, even when a previous transition is settling.
    swipe_start: Option<f32>,
    anim_active: bool,
    /// Grid cell index under the cursor this frame.
    hovered: Option<usize>,
    /// Keyboard selection takes priority until the pointer moves.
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
    layout: Arc<geom::VistaLayout>,
    /// Set when keyboard selection changes so the next frame always repaints
    /// even if the compositor was quiescent.
    selection_dirty: bool,
    /// Decoded application icons for window captions.
    icons: IconSet,
    /// Workspace rail tile index under the cursor this frame.
    rail_hovered: Option<usize>,
    /// Whether the hovered rail tile is a clickable switch target (unfocused).
    rail_hovered_clickable: bool,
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
    /// When `Some`, Vista is hosting a live three-tier ScreenCast target pick
    /// instead of normal browse/focus mode.
    pick_mode: Option<VistaPickMode>,
    /// Live outputs from [`ChromeUpdate::SystemStatus`] for output selection pills.
    outputs: Vec<tessera_desktop::output::OutputInfo>,
    /// Currently viewed workspace in Vista (used by keyboard confirm in workspace pick mode).
    current_workspace: Option<tessera_desktop::workspace::WorkspaceId>,
    /// Whether the pointer is currently over a clickable pick-bar pill.
    pick_pill_hovered: bool,
    /// The design snapshot the vista paints from, from
    /// [`ChromeUpdate::Appearance`]. Seeded on registration by
    /// [`tessera_shell::Shell::add`] and refreshed when the desktop color scheme
    /// changes; defaults to the dark appearance until the first update arrives.
    design: Design,
    pending_pick: Option<tessera_desktop::window::WindowId>,
    pending_switch: Option<tessera_desktop::workspace::WorkspaceId>,
    pending_picked_window: Option<tessera_desktop::window::WindowId>,
    pending_picked_workspace: Option<tessera_desktop::workspace::WorkspaceId>,
    pending_pick_output: bool,
    pending_picked_output: Option<String>,
    pending_pick_cancelled: bool,
    pending_interaction_domain_intents: Vec<InteractionDomainIntent>,
}

impl Default for Vista {
    fn default() -> Vista {
        Vista::new()
    }
}

impl Vista {
    pub fn new() -> Vista {
        Vista {
            open: false,
            visibility: 0.0,
            swipe_start: None,
            anim_active: false,
            hovered: None,
            selected: None,
            nav_cells: Vec::new(),
            focused_window: None,
            last_cursor: None,
            layout: Arc::default(),
            selection_dirty: false,
            icons: IconSet::default(),
            rail_hovered: None,
            rail_hovered_clickable: false,
            prev_down: false,
            interaction_domains:
                tessera_authority::interaction_domain::InteractionDomainModel::new().snapshot(),
            drag_candidate: None,
            drag_origin: None,
            dragging: false,
            interaction_domain_hovered: None,
            reduced_motion: false,
            pick_mode: None,
            outputs: Vec::new(),
            current_workspace: None,
            pick_pill_hovered: false,
            design: Design::dark(),
            pending_pick: None,
            pending_switch: None,
            pending_picked_window: None,
            pending_picked_workspace: None,
            pending_pick_output: false,
            pending_picked_output: None,
            pending_pick_cancelled: false,
            pending_interaction_domain_intents: Vec::new(),
        }
    }

    /// Toggle Vista overview open or closed.
    pub fn toggle(&mut self) {
        self.pick_mode = None;
        self.open = !self.open;
        self.selected = None;
        self.last_cursor = None;
        self.swipe_start = None;
        self.reset_drag();
        self.anim_active = true;
    }

    /// Signed normalized gesture travel toward open; `None` releases the gesture.
    pub fn swipe(&mut self, travel: Option<f32>) {
        if !self.open {
            return;
        }
        if let Some(distance) = travel {
            let start = *self.swipe_start.get_or_insert(self.visibility);
            if !self.reduced_motion {
                self.visibility = (start + distance).clamp(0.0, 1.0);
            }
        } else {
            self.swipe_start = None;
        }
        self.anim_active = true;
    }

    /// Open Vista in live three-tier ScreenCast pick mode.
    pub fn start_pick(&mut self, mode: VistaPickMode) {
        self.pick_mode = Some(mode);
        self.open = true;
        self.selected = None;
        self.last_cursor = None;
        self.swipe_start = None;
        self.reset_drag();
        self.anim_active = true;
    }

    /// Force-close any active ScreenCast pick mode.
    pub fn cancel_pick(&mut self) {
        if self.pick_mode.is_some() {
            self.finish_pick();
        }
    }

    /// Whether Vista is currently open.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.open
    }

    /// Reveal value while open or fading out (`None` when fully hidden).
    #[must_use]
    pub fn reveal(&self) -> Option<f32> {
        let progress = self.progress();
        (self.open || progress > 0.001).then_some(progress)
    }

    /// Shared cell positions and shadow strengths for the prepared Vista pass.
    #[must_use]
    pub fn layout(&self) -> Arc<geom::VistaLayout> {
        self.layout.clone()
    }

    pub fn take_pick(&mut self) -> Option<tessera_desktop::window::WindowId> {
        self.pending_pick.take()
    }

    pub fn take_switch(&mut self) -> Option<tessera_desktop::workspace::WorkspaceId> {
        self.pending_switch.take()
    }

    pub fn take_picked_window(&mut self) -> Option<tessera_desktop::window::WindowId> {
        self.pending_picked_window.take()
    }

    pub fn take_picked_workspace(&mut self) -> Option<tessera_desktop::workspace::WorkspaceId> {
        self.pending_picked_workspace.take()
    }

    pub fn take_pick_output(&mut self) -> bool {
        std::mem::take(&mut self.pending_pick_output)
    }

    pub fn take_picked_output(&mut self) -> Option<String> {
        self.pending_picked_output.take()
    }

    pub fn take_pick_cancelled(&mut self) -> bool {
        std::mem::take(&mut self.pending_pick_cancelled)
    }

    pub fn take_interaction_domain_intents(&mut self) -> Vec<InteractionDomainIntent> {
        std::mem::take(&mut self.pending_interaction_domain_intents)
    }

    fn close(&mut self) {
        self.swipe_start = None;
        self.open = false;
        self.anim_active = true;
        self.reset_drag();
    }

    fn finish_pick(&mut self) {
        self.pick_mode = None;
        self.pick_pill_hovered = false;
        self.selected = None;
        self.close();
    }

    fn default_output_connector(&self) -> Option<String> {
        self.outputs
            .iter()
            .find(|o| o.kind.is_physical())
            .map(|o| o.connector.clone())
    }

    fn build_pick_bar(
        &self,
        frame: &Frame,
        display: tessera_primitives::Rect,
        mode: VistaPickMode,
        current_workspace: Option<tessera_desktop::workspace::WorkspaceId>,
        rail_tiles: &[tessera_desktop::workspace::WorkspaceEntry],
        i18n: &Localizer,
    ) -> (Rect, String, String, f32, Vec<PickPill>) {
        let display_w = display.size.w as f32;
        let display_h = display.size.h as f32;
        let display_x = display.origin.x as f32;
        let display_y = display.origin.y as f32;
        let title = i18n.text(Message::VistaPickTitle).to_owned();
        let subtitle = i18n
            .text(match mode {
                VistaPickMode::Window => Message::VistaPickSubtitleWindow,
                VistaPickMode::Output => Message::VistaPickSubtitleOutput,
                VistaPickMode::Workspace => Message::VistaPickSubtitleWorkspace,
            })
            .to_owned();
        let raw_header_w = frame
            .measure_text(&title, self.design.typography.body)
            .width
            .max(
                frame
                    .measure_text(&subtitle, self.design.typography.caption)
                    .width,
            )
            .ceil();

        let mut items: Vec<(String, PickBarAction)> = Vec::new();
        if matches!(mode, VistaPickMode::Window | VistaPickMode::Workspace)
            && let Some(ws_id) = current_workspace
        {
            let label = if rail_tiles.len() > 1
                && let Some(idx) = rail_tiles.iter().position(|w| w.id == ws_id)
            {
                i18n.text(Message::VistaPickWorkspaceN)
                    .replace("{index}", &(idx + 1).to_string())
            } else {
                i18n.text(Message::VistaPickThisWorkspace).to_owned()
            };
            items.push((label, PickBarAction::Workspace(ws_id)));
        }
        if matches!(mode, VistaPickMode::Window | VistaPickMode::Output) {
            let physical: Vec<&tessera_desktop::output::OutputInfo> = self
                .outputs
                .iter()
                .filter(|o| o.kind.is_physical())
                .collect();
            if physical.len() > 1 {
                for output in physical {
                    items.push((
                        output.connector.clone(),
                        PickBarAction::Output(Some(output.connector.clone())),
                    ));
                }
            } else {
                items.push((
                    i18n.text(Message::VistaPickEntireScreen).to_owned(),
                    PickBarAction::Output(physical.first().map(|o| o.connector.clone())),
                ));
            }
        }
        items.push((
            i18n.text(Message::VistaPickCancel).to_owned(),
            PickBarAction::Cancel,
        ));

        let pill_widths: Vec<f32> = items
            .iter()
            .map(|(label, _)| {
                frame
                    .measure_text(label, self.design.typography.label)
                    .width
                    .ceil()
                    + PICK_PILL_PAD_X * 2.0
            })
            .collect();
        let pills_total_w: f32 = pill_widths.iter().sum::<f32>()
            + PICK_PILL_GAP * pill_widths.len().saturating_sub(1) as f32;
        let title_gap = 20.0;
        let max_bar_w = (display_w - PICK_BAR_MARGIN * 2.0).max(200.0);
        let available_header_w =
            (max_bar_w - PICK_BAR_PAD_X * 2.0 - pills_total_w - title_gap).max(0.0);
        let header_w = raw_header_w.min(available_header_w);
        let title = if header_w > 16.0 {
            ellipsize(frame, &title, self.design.typography.body, header_w)
        } else {
            String::new()
        };
        let subtitle = if header_w > 16.0 {
            ellipsize(frame, &subtitle, self.design.typography.caption, header_w)
        } else {
            String::new()
        };
        let used_header_w = if title.is_empty() {
            0.0
        } else {
            header_w + title_gap
        };
        let bar_w = (PICK_BAR_PAD_X * 2.0 + used_header_w + pills_total_w).min(max_bar_w);
        let bar_rect = Rect {
            x: display_x + ((display_w - bar_w) * 0.5).max(PICK_BAR_MARGIN),
            y: display_y + (display_h - PICK_BAR_MARGIN - PICK_BAR_HEIGHT).max(0.0),
            w: bar_w,
            h: PICK_BAR_HEIGHT,
        };

        let pill_y = bar_rect.y + (PICK_BAR_HEIGHT - PICK_PILL_HEIGHT) * 0.5;
        let mut cursor_x = bar_rect.x + bar_rect.w - PICK_BAR_PAD_X - pills_total_w;
        let pills = items
            .into_iter()
            .zip(pill_widths)
            .map(|((label, action), w)| {
                let rect = Rect {
                    x: cursor_x,
                    y: pill_y,
                    w,
                    h: PICK_PILL_HEIGHT,
                };
                cursor_x += w + PICK_PILL_GAP;
                PickPill {
                    label,
                    action,
                    rect,
                }
            })
            .collect();

        (bar_rect, title, subtitle, header_w, pills)
    }

    fn apply_pick_bar_action(&mut self, action: PickBarAction, _out: &mut ChromeEvents) {
        match action {
            PickBarAction::Workspace(id) => self.pending_picked_workspace = Some(id),
            PickBarAction::Output(Some(connector)) => self.pending_picked_output = Some(connector),
            PickBarAction::Output(None) => self.pending_pick_output = true,
            PickBarAction::Cancel => self.pending_pick_cancelled = true,
        }
        self.finish_pick();
    }

    fn advance(&mut self, dt: f32) {
        if self.swipe_start.is_some() {
            self.anim_active = false;
            return;
        }
        let previous = self.visibility;
        self.visibility =
            tessera_design::motion::spatial(previous, self.open, dt, self.reduced_motion);
        // Schedule the final geometry even on a one-frame landing.
        let target = if self.open { 1.0 } else { 0.0 };
        self.anim_active = previous != target;
    }

    fn progress(&self) -> f32 {
        tessera_shell::widgets::motion::smoothstep(self.visibility)
    }

    fn live_focus(&self) -> Option<tessera_desktop::window::WindowId> {
        self.selected
            .or(self.focused_window)
            .filter(|id| self.nav_cells.iter().any(|(wid, _)| wid == id))
            .or_else(|| self.nav_cells.first().map(|(id, _)| *id))
    }

    fn live_interaction_domains(&self) -> Vec<InteractionDomain> {
        self.interaction_domains
            .interaction_domains
            .iter()
            .filter(|interaction_domain| {
                interaction_domain.state != InteractionDomainState::Revoked
            })
            .filter(|domain| {
                matches!(
                    domain.kind,
                    InteractionDomainKind::Human | InteractionDomainKind::Agent
                )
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
        let layout = Arc::make_mut(&mut self.layout);
        let mut any_moving = false;
        for (i, w) in windows.iter().enumerate() {
            let active = self.hovered == Some(i);
            let target = if active { 1.0 } else { 0.0 };
            let Some(entry) = layout.emphasis(w.id) else {
                continue;
            };
            any_moving |= *entry != target;
            *entry = tessera_design::motion::EMPHASIS.unit(*entry, target, dt, self.reduced_motion);
        }
        if any_moving {
            self.anim_active = true;
        }
        self.selection_dirty = false;
    }
}

impl Chrome for Vista {
    fn layer(&self) -> tessera_shell::ChromeLayer {
        tessera_shell::ChromeLayer::Modal
    }

    fn hot_zone_capability(&self) -> Option<tessera_desktop::hot_zone::HotZoneCapability> {
        Some(tessera_desktop::hot_zone::HotZoneTarget::Vista.capability())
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
        let (display_w, display_h) = input.display_size();
        let display = tessera_primitives::Rect::new(0, 0, display_w as i32, display_h as i32);
        let cursor = input.cursor();
        let down = input.mouse_down(optics_ui::MouseButton::Left);
        // A complete click can arrive between two paints.
        let pressed = self.open
            && (input.mouse_pressed(optics_ui::MouseButton::Left) || (down && !self.prev_down));
        let released =
            input.mouse_released(optics_ui::MouseButton::Left) || (!down && self.prev_down);

        let dt = input.dt().max(0.0);
        self.advance(dt);
        let frame_t = self.progress();
        self.prev_down = down;
        if self.visibility <= 0.001 && !self.open {
            self.hovered = None;
            self.selected = None;
            self.nav_cells.clear();
            self.focused_window = None;
            self.last_cursor = None;
            self.layout = Arc::default();
            self.selection_dirty = false;
            self.rail_hovered = None;
            self.rail_hovered_clickable = false;
            self.reset_drag();
            return;
        }

        // The rail appears whenever the focused output owns more than one
        // workspace — the same condition the thumbnail pass uses.
        let output = workspaces.outputs.first();
        let current_workspace = output.and_then(|o| o.current);
        self.current_workspace = current_workspace;
        let rail_tiles = output.map(|o| o.workspaces.as_slice()).unwrap_or_default();
        let has_rail = rail_tiles.len() > 1;
        let pick_mode = self.pick_mode;
        let live_interaction_domains = if pick_mode.is_some() {
            Vec::new()
        } else {
            self.live_interaction_domains()
        };
        let has_interaction_domain_shelf = live_interaction_domains
            .iter()
            .any(|interaction_domain| interaction_domain.kind == InteractionDomainKind::Agent);
        let mut area = geom::grid_area_with_interaction_domain_shelf(
            display,
            has_rail,
            has_interaction_domain_shelf,
        );
        if pick_mode.is_some() {
            area.size.h = (area.size.h - PICK_BAR_RESERVE as i32).max(64);
        }
        let targets = Arc::make_mut(&mut self.layout).update(
            display,
            area,
            windows,
            frame_t,
            dt,
            self.reduced_motion,
        );
        self.anim_active |= self.layout.moving();
        self.nav_cells = windows
            .iter()
            .zip(targets.iter())
            .filter(|(w, _)| !w.read_only)
            .map(|(w, target)| (w.id, target.target))
            .collect();
        self.focused_window = windows.iter().find(|w| w.state.activated).map(|w| w.id);
        if let Some(sel) = self.selected
            && !self.nav_cells.iter().any(|(id, _)| *id == sel)
        {
            self.selected = None;
        }
        let cursor_moved = self
            .last_cursor
            .is_none_or(|(lx, ly)| (cursor.0 - lx).abs() > 0.5 || (cursor.1 - ly).abs() > 0.5);
        self.last_cursor = Some(cursor);

        let tiles = geom::rail(display, rail_tiles.len());
        let interaction_domain_tiles = if has_interaction_domain_shelf {
            geom::interaction_domain_shelf(display, live_interaction_domains.len())
        } else {
            Vec::new()
        };

        let pick_bar = pick_mode.map(|mode| {
            self.build_pick_bar(frame, display, mode, current_workspace, rail_tiles, i18n)
        });
        let pick_bar_hovered = pick_bar
            .as_ref()
            .is_some_and(|(bar_rect, _, _, _, _)| contains_ui_rect(*bar_rect, cursor.0, cursor.1));
        let pick_pill_hovered = pick_bar.as_ref().and_then(|(_, _, _, _, pills)| {
            pills
                .iter()
                .position(|pill| contains_ui_rect(pill.rect, cursor.0, cursor.1))
        });
        self.pick_pill_hovered = pick_pill_hovered.is_some();
        if pressed
            && let Some(pill_idx) = pick_pill_hovered
            && let Some((_, _, _, _, pills)) = &pick_bar
            && let Some(pill) = pills.get(pill_idx)
        {
            self.apply_pick_bar_action(pill.action.clone(), out);
        }

        // Resolve overlaps in compositor stacking order during transitions.
        self.hovered = None;
        self.rail_hovered = None;
        self.rail_hovered_clickable = false;
        self.interaction_domain_hovered = None;
        let chrome_opacity = ((frame_t - 0.65) / 0.35).clamp(0.0, 1.0);
        let allow_window_pick = pick_mode.is_none() || pick_mode == Some(VistaPickMode::Window);
        if self.open && !pick_bar_hovered && allow_window_pick {
            // Flying captions must never steal a hit from live client pixels.
            self.hovered = targets
                .iter()
                .rposition(|cell| contains_rect(cell.visible, cursor.0, cursor.1))
                .or_else(|| {
                    targets.iter().rposition(|cell| {
                        contains_rect(cell.hit_rect(chrome_opacity > 0.0), cursor.0, cursor.1)
                    })
                });
        }
        if let Some(i) = self.hovered {
            let window = &windows[i];
            if cursor_moved && !window.read_only {
                self.selected = Some(window.id);
            }
            if pressed && !window.read_only {
                self.drag_candidate = Some(window.id);
                self.drag_origin = Some(cursor);
            }
        }
        if down
            && pick_mode.is_none()
            && self.drag_candidate.is_some()
            && self.drag_origin.is_some_and(|origin| {
                (cursor.0 - origin.0).hypot(cursor.1 - origin.1) >= DRAG_THRESHOLD
            })
        {
            self.dragging = true;
        }
        for (i, tile) in tiles.iter().enumerate() {
            if self.open && contains_rect(*tile, cursor.0, cursor.1) {
                self.rail_hovered = Some(i);
                let is_current = Some(rail_tiles[i].id) == current_workspace;
                self.rail_hovered_clickable = !is_current;
                if pressed && self.drag_candidate.is_none() && !is_current {
                    self.pending_switch = Some(rail_tiles[i].id);
                    // Keep the vista open on the destination workspace.
                }
            }
        }
        if self.dragging {
            for (interaction_domain, tile) in live_interaction_domains
                .iter()
                .zip(interaction_domain_tiles.iter())
            {
                if contains_rect(*tile, cursor.0, cursor.1)
                    && interaction_domain.state == InteractionDomainState::Active
                {
                    self.interaction_domain_hovered = Some(interaction_domain.id);
                }
            }
        }

        if released && self.open {
            if let Some(window) = self.drag_candidate {
                if self.dragging {
                    if let Some(target) = self.interaction_domain_hovered
                        && self.control_interaction_domain_for_window(window) != Some(target)
                    {
                        self.pending_interaction_domain_intents.push(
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
                    if pick_mode == Some(VistaPickMode::Window) {
                        self.pending_picked_window = Some(window);
                        self.finish_pick();
                    } else if pick_mode.is_none() {
                        self.pending_pick = Some(window);
                        self.close();
                    }
                }
            }
            self.reset_drag();
        }
        // A press that lands on neither a cell, the rail, nor the pick bar
        // dismisses Vista (GNOME-style click-away; cancels an active pick).
        if pressed
            && self.open
            && !pick_bar_hovered
            && self.hovered.is_none()
            && self.rail_hovered.is_none()
            && !interaction_domain_tiles
                .iter()
                .any(|tile| contains_rect(*tile, cursor.0, cursor.1))
        {
            if pick_mode.is_some() {
                self.pending_pick_cancelled = true;
                self.finish_pick();
            } else {
                self.close();
            }
        }

        // Publish shadow emphasis with the same geometry as the captions.
        self.advance_emphasis(windows, dt);

        // The reveal still needs positions and input while chrome is
        // transparent. Avoid building and shaping an invisible caption tree.
        if chrome_opacity == 0.0 {
            return;
        }
        // Fade captions late so they never fly across neighbouring content.
        let frame = &mut *tessera_design::materials::fade(frame, chrome_opacity);
        let design = self.design;
        let colors = design.colors;
        let radii = design.radii;
        let typography = design.typography;
        for (i, tile) in tiles.iter().enumerate() {
            let current = Some(rail_tiles[i].id) == current_workspace;
            let hovered = self.rail_hovered == Some(i);
            let content = to_ui(geom::tile_content(*tile));
            let style = rail_tile_style(current, hovered, &design);
            let overlay_label = if style.show_overlay_label {
                let raw = rail_tiles[i]
                    .label
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map_or_else(|| (i + 1).to_string(), str::to_owned);
                let size = rail_overlay_font_size(&raw, content.h, &design);
                let pad_x = (content.w * 0.14).min(12.0);
                let max_w = (content.w - pad_x).max(1.0);
                let text = ellipsize(frame, &raw, size, max_w);
                Some((text, size))
            } else {
                None
            };
            let text_color = style.text;
            frame.place(
                &format!("tessera-vista-ws-{i}"),
                &chrome_place(
                    content,
                    LayoutOpts {
                        bg: style.bg,
                        border: style.border,
                        border_width: style.border_width,
                        corner_radii: CornerRadii::uniform(radii.menu_item),
                        ..surface_layout()
                    },
                ),
                move |frame| {
                    if let Some((label, size)) = overlay_label {
                        frame.centered(content.w, content.h, move |frame| {
                            frame.push_style(optics_ui::Style::new().with_fg(text_color));
                            frame.label_with(
                                &label,
                                &optics_ui::LabelOpts {
                                    size,
                                    weight: 600.0,
                                    ..Default::default()
                                },
                            );
                            frame.pop_style();
                        });
                    }
                },
            );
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
                    &format!("tessera-vista-interaction_domain-{i}"),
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
                                if hovered {
                                    frame.push_style(
                                        optics_ui::Style::new().with_fg(colors.on_accent),
                                    );
                                }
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
                                if hovered {
                                    frame.pop_style();
                                }
                            });
                    },
                );
            }
        }

        if windows.is_empty() && !rail_tiles.is_empty() {
            let current = rail_tiles
                .iter()
                .position(|entry| Some(entry.id) == current_workspace)
                .unwrap_or(0)
                + 1;
            let hint = i18n.skylight_workspace_position(current, rail_tiles.len());
            let rect = to_ui(area);
            frame.place(
                "tessera-vista-empty-state",
                &chrome_place(rect, LayoutOpts::default()),
                move |frame| {
                    frame.centered(rect.w, rect.h, move |frame| {
                        frame.label_with(
                            &hint,
                            &optics_ui::LabelOpts {
                                size: typography.body,
                                ..Default::default()
                            },
                        )
                    });
                },
            );
        }

        let focus = self.live_focus();
        let fallback_title = i18n.text(Message::UntitledWindow);
        for (i, (window, cell)) in windows.iter().zip(&targets).enumerate() {
            let cell = &cell.visible;
            let active = focus == Some(window.id) && !self.dragging;
            let high = design.contrast == tessera_desktop::settings::Contrast::High;
            if active || high || window.read_only {
                let mut rect = to_ui(*cell);
                let outset = if active { 4.0 } else { 0.0 };
                rect.x -= outset;
                rect.y -= outset;
                rect.w += 2.0 * outset;
                rect.h += 2.0 * outset;
                let border = if window.read_only && !high {
                    colors.read_only_border
                } else if high {
                    colors.application_text
                } else {
                    colors.application_accent
                };
                frame.place(
                    &format!("tessera-vista-cell-{i}"),
                    &chrome_place(
                        rect,
                        LayoutOpts {
                            bg: Color::TRANSPARENT,
                            border,
                            border_width: if active { 2.0 } else { design.strokes.hairline },
                            corner_radii: CornerRadii::uniform(radii.control * frame_t + outset),
                            ..surface_layout()
                        },
                    ),
                    |_| {},
                );
            }

            let mut full_title = window_title(window, windows, fallback_title);
            if window.read_only {
                let full_title = full_title.to_mut();
                full_title.push_str(" · ");
                full_title.push_str(i18n.text(Message::ReadOnlyMirror));
            }

            let width = cell.size.w as f32;
            let icon = window
                .app_id
                .as_deref()
                .and_then(|id| self.icons.for_app(id))
                .filter(|_| width >= 48.0);
            let footprint = if icon.is_some() {
                LABEL_ICON_SIZE + LABEL_ICON_GAP
            } else {
                0.0
            };
            let (label, advance) = fit_line(frame, &full_title, typography.body, width - footprint);
            if label.is_empty() && icon.is_none() {
                continue;
            }
            let w = (advance + footprint).min(width);
            let rect = Rect {
                x: cell.origin.x as f32 + (width - w) * 0.5,
                y: (cell.origin.y + cell.size.h + geom::LABEL_GAP) as f32,
                w,
                h: geom::LABEL_HEIGHT as f32,
            };
            let full_title = full_title.as_ref();
            frame.place(
                &format!("tessera-vista-label-{i}"),
                &chrome_place(rect, LayoutOpts::default()),
                move |frame| {
                    let id = format!("vista-caption-{}", window.id.0);
                    let row = frame.row().id_label(&id, full_title);
                    let row = if label != full_title {
                        row.tooltip(full_title)
                    } else {
                        row
                    };
                    row.with_opts(&LayoutOpts {
                        width: w,
                        height: rect.h,
                        gap: LABEL_ICON_GAP,
                        padding: Insets::ZERO,
                        cross: Align::Center,
                        ..Default::default()
                    })
                    .show(move |frame| {
                        if let Some(icon) = icon {
                            // SAFETY: the catalog retains the texture for the entire frame.
                            unsafe {
                                frame.image(
                                    icon as *mut optics_ui::sys::optics_gfx_image,
                                    LABEL_ICON_SIZE,
                                    LABEL_ICON_SIZE,
                                );
                            }
                        }
                        frame.label_with(
                            &label,
                            &optics_ui::LabelOpts {
                                size: typography.body,
                                ..Default::default()
                            },
                        );
                    });
                },
            );
        }

        if self.dragging {
            let ghost = Rect {
                x: cursor.0 - 66.0,
                y: cursor.1 - 24.0,
                w: 132.0,
                h: 48.0,
            };
            frame.place(
                "tessera-vista-interaction_domain-drag-ghost",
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
                        frame.push_style(optics_ui::Style::new().with_fg(colors.on_accent));
                        frame.label_with(
                            i18n.text(Message::MoveToInteractionDomain),
                            &optics_ui::LabelOpts {
                                size: typography.footnote,
                                ..Default::default()
                            },
                        );
                        frame.pop_style();
                    });
                },
            );
        }

        if let Some((bar_rect, title, subtitle, header_w, pills)) = pick_bar {
            let mut bar_material = tessera_design::materials::surface(
                &design,
                tessera_design::SurfaceRole::FloatingPanel,
            );
            bar_material.corner_radii = CornerRadii::uniform(bar_rect.h * 0.5);
            tessera_design::materials::place_floating(
                frame,
                "tessera-vista-pick-bar",
                tessera_design::SurfaceRole::FloatingPanel,
                &design,
                bar_rect,
                bar_material,
                |_| {},
            );
            let orig_theme = frame.theme();
            frame.set_theme(orig_theme.with_fg(design.floating_foreground.primary));
            if !title.is_empty() {
                let header_rect = Rect {
                    x: bar_rect.x + PICK_BAR_PAD_X,
                    y: bar_rect.y,
                    w: header_w + 4.0,
                    h: bar_rect.h,
                };
                frame.place(
                    "tessera-vista-pick-title",
                    &chrome_place(header_rect, surface_layout()),
                    |frame| {
                        frame
                            .column()
                            .with_opts(&LayoutOpts {
                                width: header_rect.w,
                                height: header_rect.h,
                                padding: Insets::xy(0.0, 10.0),
                                gap: 2.0,
                                ..Default::default()
                            })
                            .show(|frame| {
                                frame.label_with(
                                    &title,
                                    &optics_ui::LabelOpts {
                                        size: typography.body,
                                        ..Default::default()
                                    },
                                );
                                if !subtitle.is_empty() {
                                    frame.set_theme(orig_theme.with_fg(
                                        design.floating_foreground.primary.with_alpha(180),
                                    ));
                                    frame.label_with(
                                        &subtitle,
                                        &optics_ui::LabelOpts {
                                            size: typography.caption,
                                            ..Default::default()
                                        },
                                    );
                                    frame.set_theme(
                                        orig_theme.with_fg(design.floating_foreground.primary),
                                    );
                                }
                            });
                    },
                );
            }
            for (idx, pill) in pills.iter().enumerate() {
                let hovered = pick_pill_hovered == Some(idx);
                let mut pill_mat = tessera_design::materials::selection(&design, hovered);
                pill_mat.corner_radii = CornerRadii::uniform(pill.rect.h * 0.5);
                frame.place(
                    &format!("tessera-vista-pick-pill-{idx}"),
                    &chrome_place(pill.rect, pill_mat),
                    |frame| {
                        frame
                            .row()
                            .with_opts(&LayoutOpts {
                                width: pill.rect.w,
                                height: pill.rect.h,
                                padding: Insets::xy(PICK_PILL_PAD_X, 0.0),
                                cross: Align::Center,
                                ..Default::default()
                            })
                            .show(|frame| {
                                frame.label_with(
                                    &pill.label,
                                    &optics_ui::LabelOpts {
                                        size: typography.label,
                                        ..Default::default()
                                    },
                                );
                            });
                    },
                );
            }
            frame.set_theme(orig_theme);
        }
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

    /// The vista renders while modal — it *is* the modal component.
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
        } else if self.pick_pill_hovered
            || self.rail_hovered_clickable
            || (self.pick_mode.is_some() && (self.hovered.is_some() || self.rail_hovered.is_some()))
        {
            CursorShape::Pointer
        } else {
            CursorShape::Default
        })
    }

    fn key_char(&mut self, key: &KeyChar, _out: &mut ChromeEvents) {
        if key.keysym == XKB_KEY_ISO_Left_Tab {
            self.select_step(None, true);
            return;
        }
        match key_action(key.keysym, key.ch) {
            KeyAction::Escape => {
                if self.pick_mode.is_some() {
                    self.pending_pick_cancelled = true;
                    self.finish_pick();
                } else {
                    self.close();
                    self.selected = None;
                }
            }
            KeyAction::Left => self.select_step(Some(geom::NavDirection::Left), false),
            KeyAction::Right => self.select_step(Some(geom::NavDirection::Right), false),
            KeyAction::Up => self.select_step(Some(geom::NavDirection::Up), false),
            KeyAction::Down => self.select_step(Some(geom::NavDirection::Down), false),
            KeyAction::Tab => {
                self.select_step(None, key.mods.has(Mods::SHIFT));
            }
            KeyAction::Enter => match self.pick_mode {
                Some(VistaPickMode::Window) => {
                    if let Some(wid) = self.live_focus() {
                        self.pending_picked_window = Some(wid);
                    } else if let Some(conn) = self.default_output_connector() {
                        self.pending_picked_output = Some(conn);
                    } else {
                        self.pending_pick_output = true;
                    }
                    self.finish_pick();
                }
                Some(VistaPickMode::Output) => {
                    if let Some(conn) = self.default_output_connector() {
                        self.pending_picked_output = Some(conn);
                    } else {
                        self.pending_pick_output = true;
                    }
                    self.finish_pick();
                }
                Some(VistaPickMode::Workspace) => {
                    if let Some(ws) = self.current_workspace {
                        self.pending_picked_workspace = Some(ws);
                    } else {
                        self.pending_pick_cancelled = true;
                    }
                    self.finish_pick();
                }
                None => {
                    let pick = self.live_focus();
                    if let Some(wid) = pick {
                        self.pending_pick = Some(wid);
                        self.close();
                        self.selected = None;
                    }
                }
            },
            _ => {}
        }
    }

    fn command(&mut self, command: ChromeCommand, _out: &mut ChromeEvents) {
        match command {
            ChromeCommand::CloseImmersive | ChromeCommand::DismissModal if self.open => {
                if self.pick_mode.is_some() {
                    self.finish_pick();
                } else {
                    self.close();
                    self.selected = None;
                }
            }
            _ => {}
        }
    }

    fn immersive_active(&self) -> bool {
        self.open
    }

    fn uses_app_catalog(&self) -> bool {
        self.open || self.progress() > 0.0
    }

    fn invalidates_on_window_move(&self) -> bool {
        self.open || self.progress() > 0.0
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
            ChromeUpdate::SystemStatus(status) => {
                self.outputs = status.display.outputs.clone();
            }
            _ => {}
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct RailTileStyle {
    bg: Color,
    border: Color,
    border_width: f32,
    text: Color,
    show_overlay_label: bool,
}

fn rail_tile_style(current: bool, hovered: bool, design: &Design) -> RailTileStyle {
    let colors = design.colors;
    let high = design.contrast == tessera_desktop::settings::Contrast::High;
    if current {
        RailTileStyle {
            bg: Color::TRANSPARENT,
            border: if high {
                colors.application_text
            } else {
                colors.application_accent
            },
            border_width: 2.0,
            text: colors.modal_scrim_text,
            show_overlay_label: false,
        }
    } else {
        RailTileStyle {
            bg: colors.modal_scrim.with_alpha(match (hovered, high) {
                (true, true) => 112,
                (true, false) => 64,
                (false, true) => 168,
                (false, false) => 120,
            }),
            border: colors.application_text.with_alpha(if high {
                255
            } else if hovered {
                150
            } else {
                48
            }),
            border_width: design.strokes.hairline,
            text: colors.modal_scrim_text,
            show_overlay_label: true,
        }
    }
}

fn rail_overlay_font_size(raw: &str, tile_h: f32, design: &Design) -> f32 {
    let typography = design.typography;
    if raw.chars().count() <= 2 {
        if tile_h >= 40.0 {
            typography.title
        } else if tile_h >= 28.0 {
            typography.headline
        } else {
            typography.label
        }
    } else {
        typography.label
    }
}

fn contains_rect(rect: tessera_primitives::Rect, x: f32, y: f32) -> bool {
    x >= rect.origin.x as f32
        && y >= rect.origin.y as f32
        && x < (rect.origin.x + rect.size.w) as f32
        && y < (rect.origin.y + rect.size.h) as f32
}

fn contains_ui_rect(rect: Rect, x: f32, y: f32) -> bool {
    x >= rect.x && y >= rect.y && x < rect.x + rect.w && y < rect.y + rect.h
}

fn to_ui(rect: tessera_primitives::Rect) -> Rect {
    Rect {
        x: rect.origin.x as f32,
        y: rect.origin.y as f32,
        w: rect.size.w as f32,
        h: rect.size.h as f32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessera_desktop::window::Window;
    use tessera_desktop::window::WindowId;

    #[test]
    fn vista_hierarchy_title_resolves_breadcrumbs() {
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

        assert_eq!(window_title(&parent, &windows, ""), "Editor");
        assert_eq!(
            window_title(&dialog, &windows, ""),
            "Editor › Find & Replace"
        );
    }

    #[test]
    fn swipe_can_reverse_and_release_and_close_reaches_the_desktop() {
        let mut ov = Vista::new();
        ov.toggle();
        for t in [0.75, 0.5, 0.25] {
            ov.swipe(Some(t));
            ov.advance(0.5);
            assert_eq!(ov.visibility, t);
        }
        ov.swipe(None);
        ov.advance(0.22);
        assert_eq!(ov.progress(), 1.0);
        ov.toggle();
        assert!(ov.anim_pending());
        ov.advance(0.09);
        assert!((ov.progress() - 0.5).abs() < 0.001);
        ov.advance(0.1);
        assert_eq!(ov.progress(), 0.0);
        ov.advance(0.1);
        assert!(!ov.anim_pending());
    }

    #[test]
    fn reversing_an_unfinished_reveal_starts_at_the_displayed_position() {
        for opening in [true, false] {
            let mut ov = Vista::new();
            ov.open = opening;
            ov.visibility = 0.4;
            if !opening {
                // The runtime opens the modal to claim an upward swipe.
                ov.toggle();
            }
            let sign = if opening { -1.0 } else { 1.0 };
            for distance in [0.125, 0.25, 0.125, 0.0] {
                ov.swipe(Some(sign * distance));
                ov.advance(0.25);
                assert!((ov.visibility - (0.4 + sign * distance)).abs() < 0.0001);
            }
            ov.swipe(None);
            ov.advance(0.3);
            assert_eq!(ov.progress(), 1.0);
        }
    }

    #[test]
    fn downward_swipe_uses_signed_travel_from_a_fully_open_vista() {
        let mut ov = Vista::new();
        ov.toggle();
        ov.advance(0.3);
        ov.swipe(Some(-0.5));
        ov.advance(1.0);
        assert_eq!(ov.progress(), 0.5);
        ov.swipe(None);
        ov.toggle();
        ov.advance(0.2);
        assert_eq!(ov.progress(), 0.0);
    }

    #[test]
    fn reduced_motion_never_exposes_intermediate_geometry() {
        let mut ov = Vista::new();
        ov.reduced_motion = true;
        ov.toggle();
        ov.swipe(Some(0.3));
        ov.advance(0.016);
        assert_eq!(ov.progress(), 0.0);
        ov.swipe(None);
        ov.advance(0.016);
        assert_eq!(ov.progress(), 1.0);
    }

    #[test]
    fn keyboard_navigation_selects_and_confirms_window() {
        use tessera_primitives::input::{
            XKB_KEY_Down, XKB_KEY_Escape, XKB_KEY_Return, XKB_KEY_Right, XKB_KEY_Tab,
        };

        let mut ov = Vista::new();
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

        // Enter confirms window 1 and closes vista.
        ov.key_char(
            &KeyChar {
                keysym: XKB_KEY_Return,
                ch: None,
                mods: Mods::NONE,
            },
            &mut out,
        );
        assert_eq!(ov.take_pick(), Some(WindowId(1)));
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
        assert_eq!(ov.take_pick(), None);
        assert!(!ov.open);
        assert_eq!(ov.selected, None);
    }

    #[test]
    fn vista_pick_mode_supports_window_workspace_output_and_cancel() {
        use tessera_desktop::workspace::WorkspaceId;
        use tessera_primitives::input::{XKB_KEY_Escape, XKB_KEY_Return};

        let mut vista = Vista::new();
        let mut out = ChromeEvents::default();

        // Start three-tier Window pick mode.
        vista.start_pick(VistaPickMode::Window);
        assert!(vista.open);
        assert_eq!(vista.pick_mode, Some(VistaPickMode::Window));

        // Enter with a focused window picks that window and closes pick mode.
        vista.nav_cells = vec![(WindowId(42), tessera_primitives::Rect::new(0, 0, 200, 150))];
        vista.focused_window = Some(WindowId(42));
        vista.key_char(
            &KeyChar {
                keysym: XKB_KEY_Return,
                ch: None,
                mods: Mods::NONE,
            },
            &mut out,
        );
        assert_eq!(vista.take_picked_window(), Some(WindowId(42)));
        assert!(!vista.open);
        assert_eq!(vista.pick_mode, None);

        // Workspace pick mode: Enter confirms current_workspace.
        let mut out_ws = ChromeEvents::default();
        vista.start_pick(VistaPickMode::Workspace);
        vista.current_workspace = Some(WorkspaceId(3));
        vista.key_char(
            &KeyChar {
                keysym: XKB_KEY_Return,
                ch: None,
                mods: Mods::NONE,
            },
            &mut out_ws,
        );
        assert_eq!(vista.take_picked_workspace(), Some(WorkspaceId(3)));
        assert!(!vista.open);

        // Output pick mode: Escape cancels with pick_cancelled = true.
        let mut out_cancel = ChromeEvents::default();
        vista.start_pick(VistaPickMode::Output);
        vista.key_char(
            &KeyChar {
                keysym: XKB_KEY_Escape,
                ch: None,
                mods: Mods::NONE,
            },
            &mut out_cancel,
        );
        assert!(vista.take_pick_cancelled());
        assert!(!vista.open);
        assert_eq!(vista.pick_mode, None);
    }

    #[test]
    fn rail_tile_style_hides_overlay_on_current_and_uses_dark_scrim_on_unfocused() {
        for design in [Design::dark(), Design::light()] {
            let focused = rail_tile_style(true, false, &design);
            assert_eq!(focused.bg, Color::TRANSPARENT);
            assert!(!focused.show_overlay_label);
            assert_eq!(focused.border, design.colors.application_accent);
            assert_eq!(focused.border_width, 2.0);

            let unfocused = rail_tile_style(false, false, &design);
            assert!(unfocused.show_overlay_label);
            let (r, g, b, a) = unfocused.bg.components();
            assert!(r < 80 && g < 80 && b < 100 && a == 120);
            let (tr, tg, tb, ta) = unfocused.text.components();
            assert!(tr > 220 && tg > 220 && tb > 220 && ta == 255);

            let hovered = rail_tile_style(false, true, &design);
            assert!(hovered.show_overlay_label);
            assert!(hovered.bg.components().3 < unfocused.bg.components().3);
            assert!(hovered.border.components().3 > unfocused.border.components().3);
        }

        let high = Design::dark().with_contrast(tessera_desktop::settings::Contrast::High);
        let focused_hc = rail_tile_style(true, false, &high);
        assert_eq!(focused_hc.border, high.colors.application_text);
        let unfocused_hc = rail_tile_style(false, false, &high);
        assert!(unfocused_hc.bg.components().3 > 120);
    }

    #[test]
    fn rail_overlay_font_size_scales_down_for_compact_tiles_and_long_labels() {
        let design = Design::dark();
        let t = design.typography;
        assert_eq!(rail_overlay_font_size("2", 68.0, &design), t.title);
        assert_eq!(rail_overlay_font_size("12", 50.0, &design), t.title);
        assert_eq!(rail_overlay_font_size("2", 34.0, &design), t.headline);
        assert_eq!(rail_overlay_font_size("2", 22.0, &design), t.label);
        assert_eq!(rail_overlay_font_size("Work", 68.0, &design), t.label);
    }
}
