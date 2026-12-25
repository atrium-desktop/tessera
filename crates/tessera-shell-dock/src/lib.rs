//! Pure application Dock: a rounded translucent bar anchored to any of the
//! four screen edges (`Top`/`Bottom` horizontal, `Left`/`Right` vertical)
//! holding Launchpad, pinned `.desktop` entries, and transient running apps
//! (ADR-0254, ADR-0255, ADR-0256).
//!
//! Follows the Model-Motion-View (MMV) architecture (ADR-0174):
//! - [`state`]: Headless state machine (apps, drag-reorder, four-edge layout, autohide).
//! - [`motion`]: Motion dynamics powered by `optics_ui::motion` (slide/fade & magnification springs).
//! - The private `rendering` module draws the Dock, callouts and shadows.

mod app_menu;
mod hover_preview;
pub mod interaction;
pub mod motion;
mod rendering;
pub mod state;

#[cfg(test)]
pub mod tests;

pub use app_menu::AppMenu;

use std::cell::{Ref, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::hash::Hasher;

pub(crate) use optics_ui::{Align, Color, Frame, Input, LayoutOpts, Rect};
pub(crate) use tessera_design::materials::{chrome_place, surface_layout};
pub(crate) use tessera_design::{Design, SurfaceRole, materials};

pub(crate) use tessera_desktop::app::Entry;
pub(crate) use tessera_desktop::dock::DockPosition;
pub(crate) use tessera_desktop::window::{SpaceUse, Window};
pub(crate) use tessera_desktop::workspace::WorkspaceSnapshot;
pub(crate) use tessera_primitives::input::{KeyAction, KeyChar, key_action};
pub(crate) use tessera_shell::component::{
    AppCatalog, Chrome, ChromeEvents, ChromeUpdate, CursorShape, IconSet, Localizer, Message,
    PinAction, PopupSide, Reserved, ellipsize,
};

pub use motion::{
    AUTOHIDE_IDLE_TIMEOUT, AUTOHIDE_QUICK_DISMISS_TIMEOUT, DOCK_BASELINE_INSET, DOCK_DOT,
    DOCK_DOT_STADIUM, DOCK_EDGE_MARGIN, DOCK_PAD, DOCK_PANEL_HEIGHT, DOCK_REVEAL_SLIDE_OFFSET,
    DOCK_SECTION_GAP, DOCK_TILE, DOCK_TILE_BIRTH, DOCK_TILE_GAP, DOCK_TILE_MAX, DRAG_LIFT_SCALE,
    DRAG_REMOVE_ENTER_DISTANCE, DRAG_REMOVE_EXIT_DISTANCE, DRAG_REMOVE_ICON_OPACITY,
    DRAG_THRESHOLD, DockMotion, EDGE_DRAG_PROXIMITY, HIT_HYSTERESIS_PX, HOVER_DRAIN_FRAMES,
    MAGNIFY_RADIUS_TILES, SPRING_OVERSHOOT_MARGIN, TOOLTIP_BAND, TOOLTIP_BEAK_HEIGHT,
    TOOLTIP_BEAK_WIDTH, TOOLTIP_DWELL, TOOLTIP_GAP, TOOLTIP_HEIGHT, detect_cursor_retreat,
};
pub use state::{DockApp, DockState, DropSection, PressState, PressTarget};

pub(crate) type SpringState = tessera_shell::widgets::motion::Spring;

/// One resolved tile for the current frame: a pinned app or a transient
/// running application.
#[derive(Clone)]
pub(crate) struct Tile {
    pub(crate) key: String,
    pub(crate) icon: Option<*mut c_void>,
    pub(crate) running: bool,
    pub(crate) activated: bool,
    pub(crate) focus: Option<tessera_desktop::window::WindowId>,
    pub(crate) windows: Vec<tessera_desktop::window::WindowId>,
    pub(crate) app: Option<usize>,
    pub(crate) spawn: Option<usize>,
    pub(crate) label: String,
    pub(crate) launchpad: bool,
    pub(crate) pinned: bool,
    pub(crate) pin_entry: Option<String>,
}

impl Tile {
    fn launchpad(label: &str) -> Tile {
        Tile {
            key: "launchpad".to_string(),
            icon: None,
            running: false,
            activated: false,
            focus: None,
            windows: Vec::new(),
            app: None,
            spawn: None,
            label: label.to_string(),
            launchpad: true,
            pinned: true,
            pin_entry: None,
        }
    }
}

struct TransientGroup {
    key: String,
    app_id: Option<String>,
    entry: Option<usize>,
    windows: Vec<usize>,
}

pub(crate) struct TileCache {
    signature: Option<u64>,
    label: String,
    window_order: Vec<tessera_desktop::window::WindowId>,
    tiles: Vec<Tile>,
}

/// The pure application Dock component.
pub struct Dock {
    /// Pinned launchable apps, in dock order.
    pub apps: Vec<DockApp>,
    /// The complete enumerated application catalog, refreshed with every rescan.
    pub all_apps: Vec<Entry>,
    /// Catalog revision counter bumped when app order changes.
    pub catalog_revision: u64,
    /// Pending optimistic reorder list to commit through [`ChromeEvents`].
    pub pending_order: Option<Vec<String>>,
    /// Active press or drag state.
    pub press: Option<PressState>,
    /// Inactivity timer tracking elapsed seconds since pointer left the dock.
    pub autohide_idle: f32,
    /// Whether user engaged with dock during current reveal session.
    pub dock_interacted: bool,
    /// Anti-rebound latch preventing re-opening while an explicit dismiss is in flight.
    pub dismiss_latched: bool,
    /// Whether a visible window intersects the resting dock footprint.
    pub dock_obscured: bool,
    /// Whether dock hide must complete uninterrupted before re-triggering.
    pub collapse_pending: bool,
    /// Space utilization of windows.
    pub space_use: SpaceUse,
    /// Configured dock screen edge (`Top`, `Bottom`, `Left`, `Right`).
    pub position: DockPosition,
    /// Previous frame's cursor position.
    pub last_cursor: Option<(f32, f32)>,
    /// Most recently rendered logical display size.
    pub last_display: Option<(f32, f32)>,
    /// Motion dynamics state (`optics_ui::motion` reveal spring and drain ring).
    pub motion: DockMotion,
    /// Per-tile size springs keyed by tile key.
    pub sizes: HashMap<String, SpringState>,
    /// Whether autohide was advanced during `prepare_frame` for the current frame.
    pub autohide_stepped_in_prepass: bool,
    /// Whether tile magnification springs were advanced during `prepare_frame` for the current frame.
    pub sizes_stepped_in_prepass: bool,
    /// Whether autohide was moving on the previous frame.
    pub was_autohide_animating: bool,
    /// Whether the tile magnification wave was moving on the previous frame.
    pub was_magnific_animating: bool,
    /// Whether any animation is currently in flight.
    pub anim_active: bool,
    /// Previous left mouse button state.
    pub prev_down: bool,
    /// Previous right mouse button state.
    pub prev_right_down: bool,
    /// Application / single-window context menu.
    pub app_menu: AppMenu,
    pub menu_tile: Option<String>,
    pub hovered_tile: Option<String>,
    pub hover_elapsed: f32,
    pub tooltip_tile: Option<String>,
    pub hover_surface_bounds: Option<Rect>,
    /// Retained damage footprint for active or recently dismissed hover tooltips.
    pub hover_damage_rect: Option<tessera_primitives::Rect>,
    /// Damage footprint of the context menu (union across retirement frames).
    pub menu_damage_rect: Option<tessera_primitives::Rect>,
    /// Exact live context-menu envelope from the most recent render, used to
    /// shrink `menu_damage_rect` cleanly after retirement frames drain.
    pub menu_last_envelope: Option<tessera_primitives::Rect>,
    /// Ring slots still holding a dismissed or shrunk context menu (ADR-0227).
    pub menu_retire_frames: u8,
    /// Swapchain ring drain frames remaining after a hover surface closes or moves.
    pub hover_drain_frames: u8,
    /// Ring slots still holding a finished or cancelled floating tile drag (ADR-0227).
    pub drag_retire_frames: u8,
    /// Smooth fade `[0.0, 1.0]` for the macOS drag-away-to-remove icon translucency
    /// and floating `"Remove"` G2 callout bubble.
    pub drag_remove_progress: f32,
    /// Whether an immersive modal or overlay owns the output.
    pub launcher_active: bool,
    pub reduced_motion: bool,
    pub(crate) tile_cache: RefCell<TileCache>,
    pub all_windows: Vec<Window>,
    pub icons: IconSet,
    pub scale: f32,
    pub design: Design,
    pending_reorder: Option<Vec<String>>,
    pending_position: Option<DockPosition>,
    pending_toggle_pivot: bool,
}

impl Default for Dock {
    fn default() -> Self {
        Self::new()
    }
}

impl Dock {
    /// Drain ordered pin/unpin mutations requested by the dock's context menu.
    pub fn take_pin_actions(&mut self) -> Vec<PinAction> {
        self.app_menu.take_pin_actions()
    }

    /// Drain the pinned order committed by a tile drag, if any.
    pub fn take_reorder(&mut self) -> Option<Vec<String>> {
        self.pending_reorder.take()
    }

    /// Drain the screen edge the user dragged the dock to, if any.
    pub fn take_position(&mut self) -> Option<DockPosition> {
        self.pending_position.take()
    }

    /// Whether the user clicked the dock's Pivot/Launchpad tile this frame.
    pub fn take_toggle_pivot(&mut self) -> bool {
        std::mem::take(&mut self.pending_toggle_pivot)
    }

    /// Whether the user chose "Show All Windows" from a dock context menu.
    pub fn take_toggle_vista(&mut self) -> bool {
        self.app_menu.take_toggle_vista()
    }
    /// Current reveal progress in `[0.0, 1.0]`, owned by [`DockMotion`].
    #[must_use]
    pub fn autohide_reveal(&self) -> f32 {
        self.motion.reveal_value()
    }

    /// Create a new pure application Dock with default configuration.
    #[must_use]
    pub fn new() -> Self {
        let motion = DockMotion::new();
        Self {
            apps: Vec::new(),
            all_apps: Vec::new(),
            catalog_revision: 0,
            pending_order: None,
            press: None,
            autohide_idle: 0.0,
            dock_interacted: false,
            dismiss_latched: false,
            dock_obscured: false,
            collapse_pending: false,
            space_use: SpaceUse::Available,
            position: DockPosition::Bottom,
            last_cursor: None,
            last_display: None,
            motion,
            sizes: HashMap::new(),
            autohide_stepped_in_prepass: false,
            sizes_stepped_in_prepass: false,
            was_autohide_animating: false,
            was_magnific_animating: false,
            anim_active: false,
            prev_down: false,
            prev_right_down: false,
            app_menu: AppMenu::new("tessera-dock-context-menu", true),
            menu_tile: None,
            hovered_tile: None,
            hover_elapsed: 0.0,
            tooltip_tile: None,
            hover_surface_bounds: None,
            hover_damage_rect: None,
            menu_damage_rect: None,
            menu_last_envelope: None,
            menu_retire_frames: 0,
            hover_drain_frames: 0,
            drag_retire_frames: 0,
            drag_remove_progress: 0.0,
            launcher_active: false,
            reduced_motion: false,
            tile_cache: RefCell::new(TileCache {
                signature: None,
                label: String::new(),
                window_order: Vec::new(),
                tiles: Vec::new(),
            }),
            all_windows: Vec::new(),
            icons: IconSet::default(),
            scale: 1.0,
            design: Design::dark(),
            pending_reorder: None,
            pending_position: None,
            pending_toggle_pivot: false,
        }
    }

    /// Summon the Dock from its bound Hot Zone (ADR-0254).
    pub fn summon(&mut self, position: Option<DockPosition>) {
        if self.fullscreen_locked() || self.launcher_active {
            return;
        }
        if let Some(pos) = position {
            self.set_position(pos);
        }
        self.collapse_pending = false;
        self.dismiss_latched = false;
        self.autohide_idle = 0.0;
        self.anim_active = true;
    }

    /// Move the panel to a different screen edge (`Top`, `Bottom`, `Left`, `Right`).
    pub fn set_position(&mut self, position: DockPosition) {
        if position == self.position {
            return;
        }
        self.position = position;
        self.app_menu.set_side(Self::popup_side_for(position));
        self.anim_active = true;
    }

    /// Update window layout space utilization (Available, Maximized, Fullscreen).
    pub fn set_space_use(&mut self, space_use: SpaceUse) {
        if space_use == self.space_use {
            return;
        }
        let previous = self.space_use;
        self.space_use = space_use;
        if space_use == SpaceUse::Maximized && previous != SpaceUse::Maximized {
            self.dismiss_transient_ui();
            self.autohide_idle = AUTOHIDE_IDLE_TIMEOUT;
            self.collapse_pending = true;
            self.dismiss_latched = true;
            self.anim_active = true;
        } else if space_use == SpaceUse::Available
            && previous != SpaceUse::Available
            && !self.dock_obscured
        {
            self.collapse_pending = false;
            self.dismiss_latched = false;
            self.anim_active = true;
            self.autohide_idle = 0.0;
        }
    }

    /// Update window obscuration status.
    pub fn set_dock_obscured(&mut self, obscured: bool) {
        if obscured == self.dock_obscured {
            return;
        }
        self.dock_obscured = obscured;
        self.anim_active = true;
        if obscured {
            self.dismiss_transient_ui();
            self.autohide_idle = AUTOHIDE_IDLE_TIMEOUT;
            self.collapse_pending = true;
            self.dismiss_latched = true;
        } else {
            self.collapse_pending = false;
            self.dismiss_latched = false;
            if !self.effective_autohide() && !self.fullscreen_locked() {
                self.autohide_idle = 0.0;
            }
        }
    }

    /// Request explicit dock dismissal (Escape or click outside).
    pub fn request_dismiss(&mut self) {
        self.dismiss_latched = true;
        self.autohide_idle = AUTOHIDE_IDLE_TIMEOUT;
        if self.press.as_ref().is_some_and(|p| p.dragging) {
            self.drag_retire_frames = 5;
        }
        self.press = None;
        self.drag_remove_progress = 0.0;
    }

    /// Whether the dock adaptively hides (when a window is maximized or overlaps the dock).
    #[inline]
    #[must_use]
    pub fn effective_autohide(&self) -> bool {
        self.space_use == SpaceUse::Maximized || self.dock_obscured
    }

    /// Fullscreen owns the complete output: exposes no Dock chrome.
    #[inline]
    #[must_use]
    pub fn fullscreen_locked(&self) -> bool {
        self.space_use == SpaceUse::Fullscreen
    }

    /// The side of a tile its context menu and hover callout open toward.
    #[must_use]
    pub fn popup_side_for(position: DockPosition) -> PopupSide {
        match position {
            DockPosition::Top => PopupSide::Below,
            DockPosition::Bottom => PopupSide::Above,
            DockPosition::Left => PopupSide::Right,
            DockPosition::Right => PopupSide::Left,
        }
    }

    #[inline]
    #[must_use]
    pub fn magnify_factor(dx: f32) -> f32 {
        motion::magnify_factor(dx)
    }

    #[inline]
    #[must_use]
    pub fn smoothstep(progress: f32) -> f32 {
        motion::smoothstep_progress(progress)
    }

    /// The resting bar for `tile_count` pure application icons.
    pub fn rest_bounds(
        tile_count: usize,
        pinned_count: usize,
        position: DockPosition,
        display: (f32, f32),
    ) -> Rect {
        DockState::rest_bounds(tile_count, pinned_count, position, display)
    }

    #[inline]
    #[must_use]
    pub fn revealed_panel_rect(
        position: DockPosition,
        display: (f32, f32),
        bar_len: f32,
        reveal: f32,
    ) -> Rect {
        DockState::revealed_panel_rect(position, display, bar_len, reveal)
    }

    #[inline]
    #[must_use]
    pub fn expanded_trigger_contains(
        position: DockPosition,
        cursor: (f32, f32),
        rest_bounds: Rect,
        display: (f32, f32),
    ) -> bool {
        DockState::expanded_trigger_contains(position, cursor, rest_bounds, display)
    }

    #[inline]
    #[must_use]
    pub fn live_panel_contains(
        position: DockPosition,
        cursor: (f32, f32),
        current_panel: Rect,
        display: (f32, f32),
    ) -> bool {
        DockState::live_panel_contains(position, cursor, current_panel, display)
    }

    #[inline]
    #[must_use]
    pub fn pointer_keeps_revealed(
        effective_autohide: bool,
        reveal: f32,
        cursor: (f32, f32),
        current_panel: Rect,
        rest_bounds: Rect,
        position: DockPosition,
        display: (f32, f32),
    ) -> bool {
        DockState::default().pointer_keeps_revealed(
            effective_autohide,
            reveal,
            cursor,
            current_panel,
            rest_bounds,
            position,
            display,
        )
    }

    #[inline]
    #[must_use]
    pub fn window_overlaps_bounds(window: &Window, bounds: Rect) -> bool {
        DockState::window_overlaps_bounds(window, bounds)
    }

    #[inline]
    #[must_use]
    pub fn rest_centre_estimate(i: usize, n: usize, pinned_count: usize, axis_len: f32) -> f32 {
        DockState::rest_centre_estimate(i, n, pinned_count, axis_len)
    }

    #[inline]
    #[must_use]
    pub fn section_extra(pinned_count: usize, n: usize) -> f32 {
        DockState::section_extra(pinned_count, n)
    }

    #[inline]
    #[must_use]
    pub fn panel_rect_for(position: DockPosition, bar_len: f32, display: (f32, f32)) -> Rect {
        DockState::panel_rect_for(position, bar_len, display)
    }

    #[inline]
    pub fn move_element<T>(items: &mut Vec<T>, from: usize, to: usize) -> bool {
        DockState::move_element(items, from, to)
    }

    #[inline]
    #[must_use]
    pub fn drag_threshold_exceeded(origin: (f32, f32), cursor: (f32, f32)) -> bool {
        DockState::drag_threshold_exceeded(origin, cursor)
    }

    #[inline]
    #[must_use]
    pub fn drop_insert_index(pinned_centres: &[f32], cursor_axis: f32) -> usize {
        DockState::drop_insert_index(pinned_centres, cursor_axis)
    }

    #[inline]
    #[must_use]
    pub fn edge_drag_target(cursor: (f32, f32), display: (f32, f32)) -> Option<DockPosition> {
        DockState::edge_drag_target(cursor, display)
    }

    #[inline]
    pub fn spring(state: &mut SpringState, target: f32, dt: f32, reduced_motion: bool) -> f32 {
        DockMotion::advance_tile_spring(state, target, dt, reduced_motion)
    }

    /// Strip section under cursor: pinned or transient.
    pub(crate) fn drop_section_at(
        cursor_axis: f32,
        n: usize,
        pinned_count: usize,
        axis_len: f32,
    ) -> DropSection {
        let divider_centre = Self::section_boundary_axis(n, pinned_count, axis_len);
        if cursor_axis < divider_centre {
            DropSection::Pinned
        } else {
            DropSection::Transient
        }
    }

    /// Strip-axis position of section divider under resting geometry.
    pub(crate) fn section_boundary_axis(n: usize, pinned_count: usize, axis_len: f32) -> f32 {
        Self::rest_centre_estimate(pinned_count - 1, n, pinned_count, axis_len)
            + DOCK_TILE * 0.5
            + DOCK_SECTION_GAP * 0.5
    }

    /// Magnification target size for a tile given its centre and active axis.
    pub(crate) fn magnification_target(in_band: bool, magnify_axis: f32, tile_centre: f32) -> f32 {
        let factor = if in_band {
            Self::magnify_factor(magnify_axis - tile_centre)
        } else {
            0.0
        };
        DOCK_TILE + (DOCK_TILE_MAX - DOCK_TILE) * factor
    }

    /// Stable pointer hit bounds of the resting dock.
    #[must_use]
    pub fn pointer_bounds(&self, display: (f32, f32)) -> Rect {
        let tiles = Self::frame_tiles(
            &self.tile_cache,
            &self.apps,
            &self.all_apps,
            &self.icons,
            self.catalog_revision,
            &self.all_windows,
            None,
        );
        let pinned_count = tiles.iter().filter(|tile| tile.pinned).count();
        Self::rest_bounds(tiles.len(), pinned_count, self.position, display)
    }

    /// Bounds of the animated panel material.
    #[must_use]
    pub fn visual_panel_bounds(&self, display: (f32, f32)) -> Rect {
        let tiles = Self::frame_tiles(
            &self.tile_cache,
            &self.apps,
            &self.all_apps,
            &self.icons,
            self.catalog_revision,
            &self.all_windows,
            None,
        );
        let pinned_count = tiles.iter().filter(|tile| tile.pinned).count();
        let widths = tiles.iter().map(|tile| {
            self.sizes
                .get(&tile.key)
                .map_or(DOCK_TILE, |state| state.value.max(DOCK_TILE))
        });
        let bar_len = DockState::strip_length(widths, DOCK_TILE_GAP, DOCK_PAD)
            + Self::section_extra(pinned_count, tiles.len());
        Self::revealed_panel_rect(self.position, display, bar_len, self.autohide_reveal())
    }

    /// Single authoritative interactive rectangle for the live Dock bar
    /// (ADR-0298): covers the live (potentially magnified/widened) panel, any
    /// inward tile magnification overshoot above the bar, the anchored edge
    /// bezel gap, and — while expanding — the resting destination corridor so
    /// moving into the incoming Dock never triggers a premature pointer leave.
    #[must_use]
    pub fn live_interactive_bounds(&self, display: (f32, f32)) -> Rect {
        let tiles = Self::frame_tiles(
            &self.tile_cache,
            &self.apps,
            &self.all_apps,
            &self.icons,
            self.catalog_revision,
            &self.all_windows,
            None,
        );
        let n = tiles.len();
        let pinned_count = tiles.iter().filter(|tile| tile.pinned).count();
        let mut max_tile = DOCK_TILE;
        let widths = tiles.iter().map(|tile| {
            let size = self
                .sizes
                .get(&tile.key)
                .map_or(DOCK_TILE, |state| state.value.max(DOCK_TILE));
            max_tile = max_tile.max(size);
            size
        });
        let bar_len = DockState::strip_length(widths, DOCK_TILE_GAP, DOCK_PAD)
            + Self::section_extra(pinned_count, n);
        let effective_autohide = self.effective_autohide();
        let reveal = self.autohide_reveal();
        let live_panel = if effective_autohide {
            Self::revealed_panel_rect(self.position, display, bar_len, reveal)
        } else {
            Self::panel_rect_for(self.position, bar_len, display)
        };
        let overshoot = (max_tile - (DOCK_PANEL_HEIGHT - DOCK_BASELINE_INSET)).max(0.0);
        let mut interactive =
            extend_panel_with_overshoot(self.position, live_panel, overshoot, display);

        let idle_timeout = if self.dock_interacted {
            AUTOHIDE_IDLE_TIMEOUT
        } else {
            AUTOHIDE_QUICK_DISMISS_TIMEOUT
        };
        let expanding = effective_autohide
            && reveal > 0.001
            && self.autohide_idle < idle_timeout
            && !self.collapse_pending
            && !self.dismiss_latched;
        if expanding {
            let rest = Self::rest_bounds(n, pinned_count, self.position, display);
            let rest_region = DockState::live_panel_region(self.position, rest, display);
            interactive = union_rect(interactive, rest_region);
        }
        interactive
    }

    /// Animation-stable damage envelope of the panel's painted body.
    #[must_use]
    pub fn capture_footprint(&self, display: (f32, f32)) -> Rect {
        let tiles = Self::frame_tiles(
            &self.tile_cache,
            &self.apps,
            &self.all_apps,
            &self.icons,
            self.catalog_revision,
            &self.all_windows,
            None,
        );
        let pinned_count = tiles.iter().filter(|tile| tile.pinned).count();
        let max_widths = std::iter::repeat_n(DOCK_TILE_MAX * SPRING_OVERSHOOT_MARGIN, tiles.len());
        let max_len = DockState::strip_length(max_widths, DOCK_TILE_GAP, DOCK_PAD)
            + Self::section_extra(pinned_count, tiles.len());
        let panel = Self::panel_rect_for(self.position, max_len, display);
        let max_tile = DOCK_TILE_MAX * SPRING_OVERSHOOT_MARGIN;
        let overshoot = (max_tile - (DOCK_PANEL_HEIGHT - DOCK_BASELINE_INSET)).max(0.0);
        match self.position {
            DockPosition::Top => Rect {
                y: 0.0,
                h: panel.y + panel.h + overshoot,
                ..panel
            },
            DockPosition::Bottom => {
                let y = (panel.y - overshoot).max(0.0);
                Rect {
                    y,
                    h: (display.1 - y).max(panel.h + (panel.y - y)),
                    ..panel
                }
            }
            DockPosition::Left => Rect {
                x: 0.0,
                w: panel.x + panel.w + overshoot,
                ..panel
            },
            DockPosition::Right => {
                let x = (panel.x - overshoot).max(0.0);
                Rect {
                    x,
                    w: (display.0 - x).max(panel.w + (panel.x - x)),
                    ..panel
                }
            }
        }
    }

    /// Whether a visible window overlaps the resting dock rectangle.
    #[must_use]
    pub fn obscured_by_windows(&self, windows: &[Window], display: (f32, f32)) -> bool {
        let bounds = self.pointer_bounds(display);
        windows
            .iter()
            .any(|window| Self::window_overlaps_bounds(window, bounds))
    }

    /// Retain workspace windows.
    pub fn update_windows(&mut self, windows: &[Window]) {
        let Some(display) = self.last_display else {
            return;
        };
        let obscured = !self.fullscreen_locked() && self.obscured_by_windows(windows, display);
        self.set_dock_obscured(obscured);
    }

    /// Adopt the server-resolved space use (ADR-0183).
    pub fn apply_space_use(&mut self, space_use: SpaceUse) {
        self.set_space_use(space_use);
        if space_use == SpaceUse::Fullscreen {
            self.dismiss_transient_ui();
            self.motion.reveal = SpringState::new(0.0);
            self.motion.settled_this_frame = false;
            self.autohide_idle = AUTOHIDE_IDLE_TIMEOUT;
            self.collapse_pending = false;
            self.anim_active = false;
        }
    }

    /// Retain all windows across all workspaces.
    pub fn update_all_windows(&mut self, windows: &[Window]) {
        self.all_windows = windows.to_vec();
        if !self.app_menu.is_open() {
            self.menu_tile = None;
        }
    }

    #[must_use]
    pub fn tooltip_alpha(&self) -> f32 {
        self.motion.tooltip_alpha
    }

    pub fn reset_tooltip_fade(&mut self) {
        self.motion.tooltip_alpha = 0.0;
    }

    /// Dismiss popups, active drags, and hover callouts.
    pub fn dismiss_transient_ui(&mut self) {
        if self.app_menu.is_open() {
            if let Some(disp) = self.last_display
                && let Some(envelope) = self.app_menu.damage_bounds(disp)
            {
                Self::record_menu_damage(&mut self.menu_damage_rect, envelope);
            }
            self.menu_retire_frames = 5;
        }
        if self.press.as_ref().is_some_and(|p| p.dragging) {
            self.drag_retire_frames = 5;
        }
        self.app_menu.dismiss();
        self.menu_tile = None;
        self.menu_last_envelope = None;
        self.press = None;
        self.drag_remove_progress = 0.0;
        self.hovered_tile = None;
        self.hover_elapsed = 0.0;
        self.tooltip_tile = None;
        self.reset_tooltip_fade();
        self.dismiss_hover_surface();
    }

    pub(crate) fn push_damage(regions: &mut Vec<optics_ui::Rect>, x: f32, y: f32, w: f32, h: f32) {
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let x0 = x.floor();
        let y0 = y.floor();
        let rect = optics_ui::Rect {
            x: x0,
            y: y0,
            w: (x + w).ceil() - x0,
            h: (y + h).ceil() - y0,
        };
        if !regions.contains(&rect) {
            regions.push(rect);
        }
    }

    pub(crate) fn envelope_to_damage_rect(bounds: Rect) -> tessera_primitives::Rect {
        let x0 = bounds.x.floor();
        let y0 = bounds.y.floor();
        let x1 = (bounds.x + bounds.w).ceil();
        let y1 = (bounds.y + bounds.h).ceil();
        tessera_primitives::Rect::new(
            x0 as i32,
            y0 as i32,
            (x1 - x0).max(1.0) as i32,
            (y1 - y0).max(1.0) as i32,
        )
    }

    pub(crate) fn record_menu_damage(
        menu_damage_rect: &mut Option<tessera_primitives::Rect>,
        bounds: Rect,
    ) {
        let padded = Self::envelope_to_damage_rect(bounds);
        *menu_damage_rect = Some(match *menu_damage_rect {
            Some(existing) => existing.union(padded),
            None => padded,
        });
    }

    pub(crate) fn record_hover_surface_damage(
        hover_damage_rect: &mut Option<tessera_primitives::Rect>,
        hover_drain_frames: &mut u8,
        bounds: Rect,
    ) {
        let pad = 48;
        let padded = tessera_primitives::Rect::new(
            (bounds.x.floor() as i32 - pad).max(0),
            (bounds.y.floor() as i32 - pad).max(0),
            bounds.w.ceil().max(1.0) as i32 + pad * 2,
            bounds.h.ceil().max(1.0) as i32 + pad * 2,
        );
        *hover_damage_rect = Some(match *hover_damage_rect {
            Some(existing) if *hover_drain_frames > 0 => existing.union(padded),
            _ => padded,
        });
        *hover_drain_frames = HOVER_DRAIN_FRAMES;
    }

    /// Dismiss active hover tooltip and record its vacated damage footprint.
    pub fn dismiss_hover_surface(&mut self) {
        if let Some(bounds) = self.hover_surface_bounds.take() {
            Self::record_hover_surface_damage(
                &mut self.hover_damage_rect,
                &mut self.hover_drain_frames,
                bounds,
            );
        }
    }

    /// The current frame's tile strip.
    pub(crate) fn frame_tiles<'a>(
        tile_cache: &'a RefCell<TileCache>,
        apps: &[DockApp],
        all_apps: &[Entry],
        icons: &IconSet,
        catalog_revision: u64,
        windows: &[Window],
        application_label: Option<&str>,
    ) -> Ref<'a, Vec<Tile>> {
        let signature = Self::tile_signature(catalog_revision, windows);
        let stale = {
            let cache = tile_cache.borrow();
            cache.signature != Some(signature)
                || application_label.is_some_and(|label| label != cache.label)
        };
        if stale {
            let label = application_label
                .map(str::to_string)
                .unwrap_or_else(|| tile_cache.borrow().label.clone());
            let mut cache = tile_cache.borrow_mut();
            cache
                .window_order
                .retain(|id| windows.iter().any(|window| window.id == *id));
            for window in windows {
                if !cache.window_order.contains(&window.id) {
                    cache.window_order.push(window.id);
                }
            }
            cache.tiles =
                Self::build_tiles(apps, all_apps, icons, windows, &cache.window_order, &label);
            cache.signature = Some(signature);
            cache.label = label;
        }
        Ref::map(tile_cache.borrow(), |cache| &cache.tiles)
    }

    fn tile_signature(catalog_revision: u64, windows: &[Window]) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        hasher.write_u64(catalog_revision);
        for w in windows {
            hasher.write_u64(w.id.0);
            match &w.app_id {
                Some(app_id) => {
                    hasher.write_u8(1);
                    hasher.write(app_id.as_bytes());
                }
                None => hasher.write_u8(0),
            }
            match &w.title {
                Some(title) => {
                    hasher.write_u8(1);
                    hasher.write(title.as_bytes());
                }
                None => hasher.write_u8(0),
            }
            hasher.write_u8(w.state.activated as u8);
            hasher.write_u8(w.read_only as u8);
            hasher.write_u8(w.always_on_top as u8);
        }
        hasher.finish()
    }

    fn build_tiles(
        apps: &[DockApp],
        all_apps: &[Entry],
        icons: &IconSet,
        windows: &[Window],
        window_order: &[tessera_desktop::window::WindowId],
        application_label: &str,
    ) -> Vec<Tile> {
        let win_appid: Vec<Option<String>> = windows
            .iter()
            .map(|w| w.app_id.as_ref().map(|a| a.to_ascii_lowercase()))
            .collect();
        let mut claimed = vec![false; windows.len()];
        let mut tiles = Vec::with_capacity(apps.len() + windows.len() + 1);
        tiles.push(Tile::launchpad(application_label));

        for (i, app) in apps.iter().enumerate() {
            let mut running = false;
            let mut activated = false;
            let mut focus = None;
            let mut window_ids = Vec::new();
            for (wi, w) in windows.iter().enumerate() {
                let Some(a) = &win_appid[wi] else { continue };
                if app.keys.iter().any(|k| k == a) {
                    claimed[wi] = true;
                    running = true;
                    if w.state.activated {
                        window_ids.insert(0, w.id);
                    } else {
                        window_ids.push(w.id);
                    }
                    if !w.read_only && w.state.activated {
                        activated = true;
                        focus = Some(w.id);
                    } else if !w.read_only && focus.is_none() {
                        focus = Some(w.id);
                    }
                }
            }
            let icon = app
                .keys
                .iter()
                .find_map(|k| icons.get(k))
                .or_else(|| icons.default_icon());
            tiles.push(Tile {
                key: format!("app:{}", app.entry.id),
                icon,
                running,
                activated,
                focus,
                windows: window_ids,
                app: Some(i),
                spawn: if running { None } else { Some(i) },
                label: app.entry.name.clone(),
                launchpad: false,
                pinned: true,
                pin_entry: None,
            });
        }

        let mut groups: Vec<TransientGroup> = Vec::new();
        for window_id in window_order {
            let Some((wi, w)) = windows
                .iter()
                .enumerate()
                .find(|(_, window)| window.id == *window_id)
            else {
                continue;
            };
            if claimed[wi] {
                continue;
            }
            let app_id = win_appid[wi].clone();
            let entry = app_id.as_ref().and_then(|a| {
                all_apps
                    .iter()
                    .position(|entry| rendering::entry_matches_app_id(entry, a))
            });
            let key = match (entry, &app_id) {
                (Some(i), _) => format!("transient:{}", all_apps[i].id),
                (None, Some(a)) => format!("transient:{a}"),
                (None, None) => format!("win:{}", w.id.0),
            };
            match groups.iter_mut().find(|group| group.key == key) {
                Some(group) => group.windows.push(wi),
                None => groups.push(TransientGroup {
                    key,
                    app_id,
                    entry,
                    windows: vec![wi],
                }),
            }
        }

        for group in groups {
            let mut activated = false;
            let mut focus = None;
            let mut window_ids = Vec::new();
            for &wi in &group.windows {
                let w = &windows[wi];
                if w.state.activated {
                    window_ids.insert(0, w.id);
                } else {
                    window_ids.push(w.id);
                }
                if !w.read_only && w.state.activated {
                    activated = true;
                    focus = Some(w.id);
                } else if !w.read_only && focus.is_none() {
                    focus = Some(w.id);
                }
            }
            let first = &windows[group.windows[0]];
            let icon = group
                .app_id
                .as_ref()
                .and_then(|a| icons.get(a))
                .or_else(|| icons.default_icon());
            let label = match group.entry {
                Some(i) => all_apps[i].name.clone(),
                None if group.windows.len() == 1 => first
                    .title
                    .clone()
                    .or_else(|| first.app_id.clone())
                    .unwrap_or_else(|| application_label.to_string()),
                None => first
                    .app_id
                    .clone()
                    .or_else(|| first.title.clone())
                    .unwrap_or_else(|| application_label.to_string()),
            };
            tiles.push(Tile {
                key: group.key,
                icon,
                running: true,
                activated,
                focus,
                windows: window_ids,
                app: None,
                spawn: None,
                label,
                launchpad: false,
                pinned: false,
                pin_entry: group.entry.map(|i| all_apps[i].id.clone()),
            });
        }
        tiles
    }

    #[cfg(test)]
    pub(crate) fn tiles(&self, windows: &[Window]) -> Vec<Tile> {
        Self::frame_tiles(
            &self.tile_cache,
            &self.apps,
            &self.all_apps,
            &self.icons,
            self.catalog_revision,
            windows,
            None,
        )
        .iter()
        .skip(1)
        .cloned()
        .collect()
    }

    /// Minimization targets in output coordinates.
    pub fn minimize_targets(
        &self,
        display: (f32, f32),
    ) -> Vec<(tessera_desktop::window::WindowId, tessera_primitives::Rect)> {
        let tiles = Self::frame_tiles(
            &self.tile_cache,
            &self.apps,
            &self.all_apps,
            &self.icons,
            self.catalog_revision,
            &self.all_windows,
            None,
        );
        let n = tiles.len();
        let pinned_count = tiles.iter().filter(|tile| tile.pinned).count();
        let axis_len = if self.position.is_vertical() {
            display.1
        } else {
            display.0
        };
        let mut out = Vec::new();
        for (i, tile) in tiles.iter().enumerate() {
            if tile.launchpad || tile.windows.is_empty() {
                continue;
            }
            let centre = Self::rest_centre_estimate(i, n, pinned_count, axis_len);
            let rect = self.minimize_target(centre, display);
            for &window in &tile.windows {
                out.push((window, rect));
            }
        }
        out
    }

    fn minimize_target(&self, centre: f32, display: (f32, f32)) -> tessera_primitives::Rect {
        let s = DOCK_TILE;
        let rect = match self.position {
            DockPosition::Top => Rect {
                x: centre - s * 0.5,
                y: DOCK_EDGE_MARGIN + DOCK_BASELINE_INSET,
                w: s,
                h: s,
            },
            DockPosition::Bottom => Rect {
                x: centre - s * 0.5,
                y: display.1 - DOCK_EDGE_MARGIN - DOCK_BASELINE_INSET - s,
                w: s,
                h: s,
            },
            DockPosition::Left => Rect {
                x: DOCK_EDGE_MARGIN + DOCK_BASELINE_INSET,
                y: centre - s * 0.5,
                w: s,
                h: s,
            },
            DockPosition::Right => Rect {
                x: display.0 - DOCK_EDGE_MARGIN - DOCK_BASELINE_INSET - s,
                y: centre - s * 0.5,
                w: s,
                h: s,
            },
        };
        tessera_primitives::Rect::new(
            rect.x.round() as i32,
            rect.y.round() as i32,
            rect.w.round() as i32,
            rect.h.round() as i32,
        )
    }

    /// Update catalog with newly pushed entries.
    pub fn update_app_catalog(&mut self, catalog: &AppCatalog) {
        self.app_menu.dismiss();
        self.menu_tile = None;
        self.dismiss_hover_surface();
        self.apps = catalog
            .pinned
            .iter()
            .map(|entry| DockApp {
                keys: entry.match_keys(),
                entry: entry.clone(),
            })
            .collect();
        self.all_apps = catalog.apps.clone();
        self.icons = catalog.icons.clone();
        self.pending_order = None;
        self.catalog_revision = self.catalog_revision.wrapping_add(1);
        if !self
            .press
            .as_ref()
            .is_some_and(|press| press.dragging && matches!(press.target, PressTarget::Panel))
        {
            self.set_position(catalog.position);
        }
    }
}

/// Extend a panel rectangle to its anchored screen edge and inward by
/// `overshoot` to cover magnified tile protrusion.
fn extend_panel_with_overshoot(
    position: DockPosition,
    panel: Rect,
    overshoot: f32,
    display: (f32, f32),
) -> Rect {
    match position {
        DockPosition::Top => Rect {
            x: panel.x,
            y: 0.0,
            w: panel.w,
            h: (panel.y + panel.h + overshoot).min(display.1).max(0.0),
        },
        DockPosition::Bottom => {
            let y = (panel.y - overshoot).max(0.0);
            Rect {
                x: panel.x,
                y,
                w: panel.w,
                h: (display.1 - y).max(0.0),
            }
        }
        DockPosition::Left => Rect {
            x: 0.0,
            y: panel.y,
            w: (panel.x + panel.w + overshoot).min(display.0).max(0.0),
            h: panel.h,
        },
        DockPosition::Right => {
            let x = (panel.x - overshoot).max(0.0);
            Rect {
                x,
                y: panel.y,
                w: (display.0 - x).max(0.0),
                h: panel.h,
            }
        }
    }
}

fn union_rect(a: Rect, b: Rect) -> Rect {
    let x0 = a.x.min(b.x);
    let y0 = a.y.min(b.y);
    let x1 = (a.x + a.w).max(b.x + b.w);
    let y1 = (a.y + a.h).max(b.y + b.h);
    Rect {
        x: x0,
        y: y0,
        w: (x1 - x0).max(0.0),
        h: (y1 - y0).max(0.0),
    }
}

pub(crate) fn rect_contains_half_open(rect: Rect, point: (f32, f32)) -> bool {
    point.0 >= rect.x && point.1 >= rect.y && point.0 < rect.x + rect.w && point.1 < rect.y + rect.h
}
