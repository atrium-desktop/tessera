//! Motion dynamics for Pivot (ADR-0172, ADR-0174).
//!
//! Pure critically-damped spring dynamics:
//! - Reveal & dismiss: quiet vertical settle and opacity fade (faster on close).
//! - Panel height: smooth vertical morphing as the list grows or shrinks.
//! - List scroll: buttery pixel-level spring scrolling for wheel and trackpad.
//! - Selection highlight: fluid vertical glide between rows.

use tessera_design::motion::{DISMISS, EXPAND, GLIDE, REVEAL, SCROLL};
use tessera_shell::widgets::motion::Spring;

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
        let response = if target > 0.0 { REVEAL } else { DISMISS };
        response.advance(&mut self.reveal, target, dt, reduced_motion);
        let reveal_settled = response.settled(&self.reveal, target);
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
        EXPAND.advance(&mut self.panel_height, target_height, dt, reduced_motion);
        self.anim_active |= !EXPAND.settled(&self.panel_height, target_height);
        self.panel_height.value.max(1.0)
    }

    /// Advance the smooth pixel scroll offset towards `target_scroll`.
    pub fn advance_scroll(&mut self, target_scroll: f32, dt: f32, reduced_motion: bool) -> f32 {
        if !self.scroll_initialized || reduced_motion {
            self.scroll_offset.snap_to(target_scroll);
            self.scroll_initialized = true;
            return target_scroll;
        }
        SCROLL.advance(&mut self.scroll_offset, target_scroll, dt, reduced_motion);
        self.anim_active |= !SCROLL.settled(&self.scroll_offset, target_scroll);
        self.scroll_offset.value.max(0.0)
    }

    /// Advance the gliding selection highlight towards `target_y` (in list content coordinates).
    pub fn advance_selection(&mut self, target_y: f32, dt: f32, reduced_motion: bool) -> f32 {
        if !self.selection_initialized || reduced_motion {
            self.selection_y.snap_to(target_y);
            self.selection_initialized = true;
            return target_y;
        }
        GLIDE.advance(&mut self.selection_y, target_y, dt, reduced_motion);
        self.anim_active |= !GLIDE.settled(&self.selection_y, target_y);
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
        *self = Self::new();
    }
}
