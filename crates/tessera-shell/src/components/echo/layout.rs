//! Whole-card pagination and inset overflow layers.

use optics_ui::Rect;
use tessera_desktop::{
    dock::DockPosition,
    hot_zone::{EdgeOffset, SheetAnchor},
};

pub(super) fn grows_up(anchor: SheetAnchor) -> bool {
    match anchor.edge {
        DockPosition::Top => false,
        DockPosition::Bottom => true,
        DockPosition::Left | DockPosition::Right => anchor.at >= EdgeOffset::THREE_QUARTERS,
    }
}

pub(crate) const HEIGHT: f32 = 78.0;
pub(crate) const GAP: f32 = 8.0;
pub(crate) const MAX_VISIBLE: usize = 5;
pub(super) const PEEK: f32 = 7.0;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Stack {
    pub visible: usize,
    pub height: f32,
    pub(super) layers: usize,
}

impl Stack {
    /// Reserve space for the inset backs only when a full row would overflow.
    pub fn new(count: usize, available: f32) -> Self {
        let available = available.max(0.0);
        let mut visible = count.min(MAX_VISIBLE);
        loop {
            let layers = (count - visible).min(2);
            let height = visible as f32 * HEIGHT
                + visible.saturating_sub(1) as f32 * GAP
                + layers as f32 * PEEK;
            if height <= available || visible <= 1 {
                return Self {
                    visible,
                    height: height.min(available),
                    layers,
                };
            }
            visible -= 1;
        }
    }

    pub fn row(self, bounds: Rect, index: usize, upward: bool) -> Rect {
        let offset = index as f32 * (HEIGHT + GAP);
        let h = HEIGHT.min(self.height);
        Rect {
            y: if upward {
                bounds.y + bounds.h - h - offset
            } else {
                bounds.y + offset
            },
            h,
            ..bounds
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stack_fits_complete_cards_and_at_most_two_backs() {
        assert_eq!(Stack::new(0, 500.0).height, 0.0);
        let five = Stack::new(5, 500.0);
        assert_eq!(five.visible, 5);
        assert_eq!(Stack::new(6, 500.0).height, five.height + PEEK);
        assert_eq!(Stack::new(99, 500.0).height, five.height + 2.0 * PEEK);
        let two = HEIGHT * 2.0 + GAP;
        assert_eq!(Stack::new(2, two).visible, 2);
        assert_eq!(Stack::new(3, two).visible, 1);
        assert_eq!(Stack::new(3, two + PEEK).visible, 2);
    }
}
