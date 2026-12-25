//! Motion dynamics for the pure application Dock (ADR-0139, ADR-0174, ADR-0254, ADR-0256).
//!
//! Dock owns live springs and swapchain drain. Responses live in tessera-design.

use std::collections::HashMap;

use optics_ui::Rect;
use tessera_desktop::dock::DockPosition;

use tessera_design::motion::{AUTOHIDE, FEEDBACK, MAGNIFY};
use tessera_shell::widgets::motion::{Spring, smoothstep};

/// Visual thickness of the dock bar (height on Top/Bottom, width on Left/Right).
pub const DOCK_PANEL_HEIGHT: f32 = 74.0;
/// Gap between the expanded dock surface and the screen edge it is anchored to (ADR-0251).
pub const DOCK_EDGE_MARGIN: f32 = 4.0;
/// Slide travel distance (logical px) during hide/reveal transitions (ADR-0254).
pub const DOCK_REVEAL_SLIDE_OFFSET: f32 = 28.0;
/// Distance from the bar's anchored edge inward to the icon baseline.
pub const DOCK_BASELINE_INSET: f32 = 13.0;
/// Side length of a square dock tile at rest.
pub const DOCK_TILE: f32 = 56.0;
/// Side length of a square dock tile at full magnification (1.5× rest).
pub const DOCK_TILE_MAX: f32 = 84.0;
/// Envelope headroom for the underdamped magnification spring.
pub const SPRING_OVERSHOOT_MARGIN: f32 = 1.05;
/// How far (in rest-tile widths) the magnification reaches from the cursor.
pub const MAGNIFY_RADIUS_TILES: f32 = 2.0;
/// Side length a brand-new tile grows in from.
pub const DOCK_TILE_BIRTH: f32 = 6.0;
/// Gap between adjacent rest slots inside the bar.
pub const DOCK_TILE_GAP: f32 = 10.0;
/// Edge-to-edge gap between the pinned strip and the transient section.
pub const DOCK_SECTION_GAP: f32 = 2.0 * DOCK_TILE_GAP;
/// Padding between the bar's edge and the first/last rest slot.
pub const DOCK_PAD: f32 = 10.0;
/// Diameter of a single running-indicator dot.
pub const DOCK_DOT: f32 = 5.0;
/// Width of a running-indicator stadium (pill) for multiple instances.
pub const DOCK_DOT_STADIUM: f32 = 12.0;

/// Frames to retain vacated hover popovers outside the dock strip.
pub const HOVER_DRAIN_FRAMES: u8 = 3;

/// Inactivity timeout in seconds before an autohiding dock hides after interaction.
pub const AUTOHIDE_IDLE_TIMEOUT: f32 = 0.50;
/// Snappy inactivity timeout in seconds when cursor leaves without interacting.
pub const AUTOHIDE_QUICK_DISMISS_TIMEOUT: f32 = 0.15;

/// Pointer dwell before an application name callout appears (snappy macOS timing).
pub const TOOLTIP_DWELL: f32 = 0.06;
pub const TOOLTIP_HEIGHT: f32 = 28.0;
pub const TOOLTIP_BEAK_HEIGHT: f32 = 6.5;
pub const TOOLTIP_BEAK_WIDTH: f32 = 18.0;
pub const TOOLTIP_GAP: f32 = 4.0;
pub const TOOLTIP_BAND: f32 = TOOLTIP_HEIGHT + TOOLTIP_BEAK_HEIGHT + TOOLTIP_GAP;

/// Pointer travel (logical px) that promotes a held press into a drag.
pub const DRAG_THRESHOLD: f32 = 6.0;
/// Hysteresis margin preventing float-noise oscillation between adjacent tiles.
pub const HIT_HYSTERESIS_PX: f32 = 1.0;
/// Distance from a screen edge within which an edge drag snaps the dock there.
pub const EDGE_DRAG_PROXIMITY: f32 = 96.0;
pub const DRAG_LIFT_SCALE: f32 = 1.12;
/// Perpendicular distance (logical px) past the Dock panel's inner edge at
/// which dragging a pinned tile enters the macOS "Remove" tear-off state.
pub const DRAG_REMOVE_ENTER_DISTANCE: f32 = 100.0;
/// Hysteresis return distance (logical px) below which a torn-off tile snaps
/// back into Dock reorder mode.
pub const DRAG_REMOVE_EXIT_DISTANCE: f32 = 80.0;
/// Dragged tile opacity once pulled into the "Remove" tear-off state.
pub const DRAG_REMOVE_ICON_OPACITY: f32 = 0.48;
/// Motion dynamics state for the Dock.
#[derive(Debug, Clone, PartialEq)]
pub struct DockMotion {
    /// Reveal spring: 0.0 = hidden (0 pixels), 1.0 = fully revealed.
    pub reveal: Spring,
    /// Reveal or tile magnification reached its final geometry this frame.
    pub settled_this_frame: bool,
    /// Per-tile size springs keyed by tile key.
    pub sizes: HashMap<String, Spring>,
    /// Application name tooltip callout alpha in `[0.0, 1.0]`.
    pub tooltip_alpha: f32,
    /// Whether any animation (reveal, magnification wave, or tooltip fade) is active.
    pub anim_active: bool,
}

impl Default for DockMotion {
    fn default() -> Self {
        Self::new()
    }
}

impl DockMotion {
    /// Construct motion state with the dock initially visible (`reveal = 1.0`).
    #[must_use]
    pub fn new() -> Self {
        Self {
            reveal: Spring::new(1.0),
            settled_this_frame: false,
            sizes: HashMap::new(),
            tooltip_alpha: 0.0,
            anim_active: false,
        }
    }

    /// Current reveal value clamped to `[0.0, 1.0]`.
    #[inline]
    #[must_use]
    pub fn reveal_value(&self) -> f32 {
        self.reveal.value.clamp(0.0, 1.0)
    }

    /// Whether the reveal spring is currently traveling toward `target`.
    #[inline]
    #[must_use]
    pub fn reveal_animating(&self, target: f32) -> bool {
        !AUTOHIDE.settled(&self.reveal, target)
    }

    /// Advance the reveal spring toward `target` and start a new damage assessment.
    pub fn advance_reveal(&mut self, target: f32, dt: f32, reduced_motion: bool) {
        let was_animating = self.reveal_animating(target);
        AUTOHIDE.advance(&mut self.reveal, target, dt, reduced_motion);
        let is_settled = !self.reveal_animating(target);

        // Report the final strip once. Optics repairs missed damage when
        // each image is acquired, even if the next update is much later.
        self.settled_this_frame = was_animating && is_settled;
    }

    /// Advance one tile spring toward its target size.
    pub fn advance_tile_spring(
        spring: &mut Spring,
        target: f32,
        dt: f32,
        reduced_motion: bool,
    ) -> f32 {
        MAGNIFY.advance(spring, target, dt, reduced_motion)
    }

    /// Advance the tooltip callout fade towards `target` (`0.0` or `1.0`).
    pub fn advance_tooltip(&mut self, target: f32, dt: f32, reduced_motion: bool) {
        self.tooltip_alpha = FEEDBACK.unit(self.tooltip_alpha, target, dt, reduced_motion);
    }

    /// Whether any chrome animation is pending and requires another frame.
    #[must_use]
    pub fn anim_pending(&self, target_reveal: f32, drag_active: bool) -> bool {
        self.reveal_animating(target_reveal) || self.anim_active || drag_active
    }
}

/// Hermite smoothstep curve for reveal transitions.
#[inline]
#[must_use]
pub fn smoothstep_progress(progress: f32) -> f32 {
    smoothstep(progress)
}

/// Cosine-bell magnification factor in `[0, 1]` for a tile whose rest centre is `dx` px from cursor.
#[must_use]
pub fn magnify_factor(dx: f32) -> f32 {
    let radius = MAGNIFY_RADIUS_TILES * DOCK_TILE;
    let d = dx.abs();
    if d >= radius {
        return 0.0;
    }
    0.5 * (1.0 + (std::f32::consts::PI * d / radius).cos())
}

/// Check if cursor is retreating away from the anchored screen edge toward the client work area.
#[must_use]
pub fn detect_cursor_retreat(
    position: DockPosition,
    cursor: (f32, f32),
    last_cursor: Option<(f32, f32)>,
    rest_bounds: Rect,
) -> bool {
    let Some((last_x, last_y)) = last_cursor else {
        return false;
    };
    match position {
        DockPosition::Top => cursor.1 > rest_bounds.y + rest_bounds.h && cursor.1 > last_y,
        DockPosition::Bottom => cursor.1 < rest_bounds.y && cursor.1 < last_y,
        DockPosition::Left => cursor.0 > rest_bounds.x + rest_bounds.w && cursor.0 > last_x,
        DockPosition::Right => cursor.0 < rest_bounds.x && cursor.0 < last_x,
    }
}
