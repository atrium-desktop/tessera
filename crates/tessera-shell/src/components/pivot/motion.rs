//! Motion dynamics for Pivot (ADR-0172, ADR-0174).
//!
//! Pure critically-damped spring dynamics:
//! - Reveal & dismiss: quiet vertical settle and opacity fade (faster on close).
//! - Panel height: smooth vertical morphing as the list grows or shrinks.
//! - List scroll: buttery pixel-level spring scrolling for wheel and trackpad.
//! - Selection highlight: fluid vertical glide between rows.

use crate::widgets::motion::{Spring, SpringParams};

/// Opening reveal spring: critically damped (ζ = 1.0) for a calm, overshoot-free settle.
const REVEAL_OPEN_SPRING: SpringParams = SpringParams::critically_damped(520.0);
/// Closing dismiss spring: brisker than open so dismissal feels effortless.
const REVEAL_CLOSE_SPRING: SpringParams = SpringParams::critically_damped(780.0);
/// Panel height morph spring: smoothly adapts height across query changes.
const HEIGHT_SPRING: SpringParams = SpringParams::critically_damped(580.0);
/// Smooth list scroll spring: responsive, zero-overshoot pixel glide.
const SCROLL_SPRING: SpringParams = SpringParams::critically_damped(720.0);
/// Selection highlight glide spring: crisp, fluid tracking on row navigation.
const SELECTION_SPRING: SpringParams = SpringParams::critically_damped(960.0);

const VISIBILITY_EPS: f32 = 0.002;
const VELOCITY_EPS: f32 = 0.02;
const PIXEL_EPS: f32 = 0.25;
const PIXEL_VEL_EPS: f32 = 1.0;

/// Motion dynamics state for Pivot progressive disclosure.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PivotMotion {
    pub visibility: f32,
    pub anim_active: bool,
    reveal: Spring,
    panel_height: Spring,
    height_initialized: bool,
    scroll_offset: Spring,
    scroll_initialized: bool,
    selection_y: Spring,
    selection_initialized: bool,
}

impl Default for PivotMotion {
    fn default() -> Self {
        Self::new()
    }
}

impl PivotMotion {
    /// Construct a new idle motion state at zero visibility.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            visibility: 0.0,
            anim_active: false,
            reveal: Spring::new(0.0),
            panel_height: Spring::new(0.0),
            height_initialized: false,
            scroll_offset: Spring::new(0.0),
            scroll_initialized: false,
            selection_y: Spring::new(0.0),
            selection_initialized: false,
        }
    }

    /// Advance reveal visibility towards `target` given `dt` seconds and `reduced_motion`.
    pub fn advance(&mut self, target: f32, dt: f32, reduced_motion: bool) -> f32 {
        let params = if target >= self.reveal.value {
            REVEAL_OPEN_SPRING
        } else {
            REVEAL_CLOSE_SPRING
        };
        self.reveal.advance(target, params, dt, reduced_motion);
        let reveal_settled = self.reveal.settled(target, VISIBILITY_EPS, VELOCITY_EPS);
        if reveal_settled {
            self.reveal.snap_to(target);
        }
        self.visibility = self.reveal.value.clamp(0.0, 1.0);
        self.anim_active = !reveal_settled;
        if target <= 0.0 && reveal_settled {
            self.height_initialized = false;
            self.scroll_initialized = false;
            self.selection_initialized = false;
        }
        self.visibility
    }

    /// Advance the panel height spring towards `target_height`.
    pub fn advance_height(&mut self, target_height: f32, dt: f32, reduced_motion: bool) -> f32 {
        if !self.height_initialized || reduced_motion {
            self.panel_height.snap_to(target_height);
            self.height_initialized = true;
            return target_height;
        }
        self.panel_height
            .advance(target_height, HEIGHT_SPRING, dt, false);
        let settled = self
            .panel_height
            .settled(target_height, PIXEL_EPS, PIXEL_VEL_EPS);
        if settled {
            self.panel_height.snap_to(target_height);
        } else {
            self.anim_active = true;
        }
        self.panel_height.value.max(1.0)
    }

    /// Advance the smooth pixel scroll offset towards `target_scroll`.
    pub fn advance_scroll(&mut self, target_scroll: f32, dt: f32, reduced_motion: bool) -> f32 {
        if !self.scroll_initialized || reduced_motion {
            self.scroll_offset.snap_to(target_scroll);
            self.scroll_initialized = true;
            return target_scroll;
        }
        self.scroll_offset
            .advance(target_scroll, SCROLL_SPRING, dt, false);
        let settled = self
            .scroll_offset
            .settled(target_scroll, PIXEL_EPS, PIXEL_VEL_EPS);
        if settled {
            self.scroll_offset.snap_to(target_scroll);
        } else {
            self.anim_active = true;
        }
        self.scroll_offset.value.max(0.0)
    }

    /// Advance the gliding selection highlight towards `target_y` (in list content coordinates).
    pub fn advance_selection(&mut self, target_y: f32, dt: f32, reduced_motion: bool) -> f32 {
        if !self.selection_initialized || reduced_motion {
            self.selection_y.snap_to(target_y);
            self.selection_initialized = true;
            return target_y;
        }
        self.selection_y
            .advance(target_y, SELECTION_SPRING, dt, false);
        let settled = self.selection_y.settled(target_y, PIXEL_EPS, PIXEL_VEL_EPS);
        if settled {
            self.selection_y.snap_to(target_y);
        } else {
            self.anim_active = true;
        }
        self.selection_y.value
    }

    /// Snap the selection highlight immediately on the next frame (e.g. after a query change).
    pub fn snap_selection(&mut self) {
        self.selection_initialized = false;
    }

    /// Snap the scroll offset immediately on the next frame (e.g. after a query change).
    pub fn snap_scroll(&mut self) {
        self.scroll_initialized = false;
    }

    /// Current animated height if initialized.
    #[must_use]
    pub fn current_height(&self) -> Option<f32> {
        self.height_initialized.then_some(self.panel_height.value)
    }

    /// Current animated scroll offset in logical pixels.
    #[must_use]
    pub fn current_scroll(&self) -> f32 {
        self.scroll_offset.value.max(0.0)
    }

    /// Current animated selection y-offset in list content coordinates.
    #[must_use]
    pub fn current_selection_y(&self) -> f32 {
        self.selection_y.value
    }

    /// Reset all motion state immediately to zero.
    pub fn reset(&mut self) {
        self.visibility = 0.0;
        self.anim_active = false;
        self.reveal.snap_to(0.0);
        self.panel_height.snap_to(0.0);
        self.height_initialized = false;
        self.scroll_offset.snap_to(0.0);
        self.scroll_initialized = false;
        self.selection_y.snap_to(0.0);
        self.selection_initialized = false;
    }
}
