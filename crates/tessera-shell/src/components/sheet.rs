//! Shared geometry and reveal motion for sheets and notification banners.

use crate::component::{Reserved, SCREEN_CORNER_INSET as EDGE_MARGIN};
use crate::widgets::motion::SpringParams;
use optics_ui::Rect;
use tessera_desktop::{
    dock::DockPosition,
    hot_zone::{EdgePosition, SheetAnchor},
};

const WIDTH: f32 = 396.0;
pub(super) const REVEAL_SPRING: SpringParams = SpringParams::critically_damped(480.0);
const REVEAL_SLIDE: f32 = 24.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct SheetLayout {
    pub card: Rect,
    pub anchor: SheetAnchor,
}

impl SheetLayout {
    #[cfg(any(test, feature = "chrome-control-center"))]
    pub fn contains(&self, x: f32, y: f32) -> bool {
        let r = self.card;
        x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h
    }

    pub fn shifted(self, reveal: f32) -> Self {
        let mut rect = self.card;
        let offset = (1.0 - reveal) * REVEAL_SLIDE;
        match self.anchor.edge {
            DockPosition::Top => rect.y -= offset,
            DockPosition::Bottom => rect.y += offset,
            DockPosition::Left => rect.x -= offset,
            DockPosition::Right => rect.x += offset,
        }
        Self { card: rect, ..self }
    }

    /// Cover both endpoints of the slide and round fractional pixels outward.
    pub fn footprint(self, halo: f32) -> Rect {
        let a = self.card;
        let b = self.shifted(0.0).card;
        let x = (a.x.min(b.x) - halo).floor();
        let y = (a.y.min(b.y) - halo).floor();
        Rect {
            x,
            y,
            w: (a.x.max(b.x) + a.w + halo).ceil() - x,
            h: (a.y.max(b.y) + a.h + halo).ceil() - y,
        }
    }
}

pub(super) fn sheet_layout(
    display: (f32, f32),
    reserved: Reserved,
    natural_h: f32,
    anchor: SheetAnchor,
) -> SheetLayout {
    let left = EDGE_MARGIN + reserved.left as f32;
    let right = (display.0 - EDGE_MARGIN - reserved.right as f32).max(left + 1.0);
    let top = EDGE_MARGIN + reserved.top as f32;
    let bottom = (display.1 - EDGE_MARGIN - reserved.bottom as f32).max(top + 1.0);
    let w = WIDTH.min(right - left);
    let h = natural_h.clamp(1.0, bottom - top);
    let align = |length: f32, start: f32, end: f32, size: f32| {
        if anchor.corner {
            match anchor.position {
                EdgePosition::Start => start,
                _ => end - size,
            }
        } else {
            (length * anchor.position.fraction(length).unwrap_or(0.5) - size * 0.5)
                .clamp(start, (end - size).max(start))
        }
    };
    let (x, y) = match anchor.edge {
        DockPosition::Top => (align(display.0, left, right, w), top),
        DockPosition::Bottom => (align(display.0, left, right, w), bottom - h),
        DockPosition::Left => (left, align(display.1, top, bottom, h)),
        DockPosition::Right => (right - w, align(display.1, top, bottom, h)),
    };
    SheetLayout {
        card: Rect { x, y, w, h },
        anchor,
    }
}

#[cfg(feature = "chrome-control-center")]
pub(super) const HEADER_BUTTON: f32 = 36.0;

#[cfg(feature = "chrome-control-center")]
pub(super) fn display_label(f: &mut optics_ui::Frame, text: &str, size: f32) {
    f.label_with(
        text,
        &optics_ui::LabelOpts {
            size,
            weight: 600.0,
            ..Default::default()
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_card_uses_the_full_available_space_even_on_short_outputs() {
        let reserved = Reserved {
            bottom: 78,
            right: 32,
            ..Reserved::default()
        };
        let corner = SheetAnchor {
            edge: DockPosition::Top,
            position: EdgePosition::End,
            corner: true,
        };
        for (w, h) in [(1920.0, 1080.0), (800.0, 700.0), (360.0, 320.0)] {
            let sheet = sheet_layout((w, h), reserved, 1200.0, corner);
            let card = sheet.card;
            assert_eq!(card.x + card.w, w - 32.0 - EDGE_MARGIN);
            assert_eq!(card.y + card.h, h - 78.0 - EDGE_MARGIN);
            assert!(card.x >= EDGE_MARGIN);
            assert!(sheet.contains(card.x, card.y));
            assert!(!sheet.contains(card.x - 1.0, card.y));
        }
    }

    #[test]
    fn footprint_covers_just_the_card_halo_and_slide() {
        let sheet = sheet_layout(
            (1500.5, 900.0),
            Reserved::default(),
            333.3,
            SheetAnchor::default(),
        );
        let card = sheet.card;
        assert_eq!(card.h, 333.3);
        let halo = 24.0;
        let rect = sheet.footprint(halo);
        assert_eq!(rect.x, (card.x - halo).floor());
        assert_eq!(rect.y, (card.y - REVEAL_SLIDE - halo).floor());
        assert_eq!(rect.x + rect.w, (card.x + card.w + halo).ceil());
        assert_eq!(rect.y + rect.h, (card.y + card.h + halo).ceil());
    }

    #[test]
    fn motion_enters_perpendicularly_and_respects_all_reserved_edges() {
        use DockPosition::*;
        let display = (1600., 1200.);
        let reserved = Reserved {
            left: 21,
            top: 25,
            right: 41,
            bottom: 50,
        };
        for (edge, x, y, dx, dy) in [
            (Top, 602., 37., 0., -24.),
            (Bottom, 602., 938., 0., 24.),
            (Left, 33., 500., -24., 0.),
            (Right, 1151., 500., 24., 0.),
        ] {
            let sheet = sheet_layout(
                display,
                reserved,
                200.,
                SheetAnchor {
                    edge,
                    position: EdgePosition::Center,
                    corner: false,
                },
            );
            let start = sheet.shifted(0.).card;
            assert_eq!((start.x, start.y), (x + dx, y + dy));
            assert_eq!((sheet.card.x, sheet.card.y), (x, y));
            assert_eq!(sheet.shifted(1.), sheet);
            let area = sheet.footprint(9.);
            for card in [start, sheet.card] {
                assert!(area.x <= card.x - 9. && area.y <= card.y - 9.);
                assert!(
                    area.x + area.w >= card.x + card.w + 9.
                        && area.y + area.h >= card.y + card.h + 9.
                );
            }
        }
    }

    #[test]
    fn inner_positions_follow_the_slot_and_dormant_shortcuts_stay_on_screen() {
        let anchor = SheetAnchor {
            edge: DockPosition::Top,
            position: EdgePosition::After,
            corner: false,
        };
        for (width, expected) in [(1800., 1125.), (1200., 800.), (1000., 500.), (320., 160.)] {
            let card = sheet_layout((width, 900.), Reserved::default(), 200., anchor).card;
            assert_eq!(card.x + 0.5 * card.w, expected);
        }
    }

    #[test]
    fn edge_start_and_end_center_on_their_slot_while_corners_hug_the_corner() {
        let display = (1920., 1080.);
        // Top-center is flush to top edge and centered horizontally.
        let top_center = sheet_layout(
            display,
            Reserved::default(),
            200.,
            SheetAnchor {
                edge: DockPosition::Top,
                position: EdgePosition::Center,
                corner: false,
            },
        );
        assert_eq!(top_center.card.y, EDGE_MARGIN);
        assert_eq!(top_center.card.x + top_center.card.w * 0.5, 960.0);
        assert_eq!(top_center.shifted(0.0).card.x, top_center.card.x);
        assert_eq!(
            top_center.shifted(0.0).card.y,
            top_center.card.y - REVEAL_SLIDE
        );

        // Edge End centers on 7/8 = 1680px rather than hugging the corner.
        let edge_end = sheet_layout(
            display,
            Reserved::default(),
            200.,
            SheetAnchor {
                edge: DockPosition::Top,
                position: EdgePosition::End,
                corner: false,
            },
        );
        assert_eq!(edge_end.card.x + edge_end.card.w * 0.5, 1680.0);

        // Corner TopRight hugs the top-right corner.
        let corner_tr = sheet_layout(
            display,
            Reserved::default(),
            200.,
            SheetAnchor {
                edge: DockPosition::Top,
                position: EdgePosition::End,
                corner: true,
            },
        );
        assert_eq!(corner_tr.card.x + corner_tr.card.w, 1920.0 - EDGE_MARGIN);
        assert_eq!(corner_tr.card.y, EDGE_MARGIN);
    }
}
