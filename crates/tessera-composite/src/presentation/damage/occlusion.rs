//! Subtract only pixels guaranteed to be covered in the final desktop pass.
//! Input rectangles are in desktop logical coordinates. Damage for texture
//! uploads, unmapped previews and capture streams never passes through here.

use super::{MAX_FRAME_DAMAGE_RECTS, Rect, SurfaceDmabuf, SurfaceGeometry, SurfacePixels};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Layer {
    rank: usize,
    opaque: Option<Rect>,
}

/// A bounded proof of stacking and opacity from the same frame lists as the
/// renderer. An empty proof leaves every commit intact.
#[derive(Default)]
pub struct DesktopOcclusion {
    layers: Vec<(usize, Layer)>,
}

impl DesktopOcclusion {
    pub fn from_stack(
        order: &[usize],
        shm: &[SurfacePixels<'_>],
        dmabuf: &[SurfaceDmabuf],
    ) -> Self {
        if !(2..=MAX_FRAME_DAMAGE_RECTS).contains(&order.len())
            || order.len() != shm.len() + dmabuf.len()
        {
            return Self::default();
        }

        let mut layers = Vec::with_capacity(order.len());
        for (rank, &id) in order.iter().enumerate() {
            if layers.iter().any(|&(seen, _)| seen == id) {
                return Self::default();
            }
            let opaque = if let Some(f) = shm.iter().find(|f| f.id == id) {
                opaque_interior(
                    &f.geometry,
                    f.width,
                    f.height,
                    f.format_opaque,
                    f.opaque_region,
                )
            } else if let Some(f) = dmabuf.iter().find(|f| f.id == id) {
                opaque_interior(
                    &f.geometry,
                    f.width,
                    f.height,
                    tessera_primitives::dmabuf::is_format_opaque(f.drm_format),
                    f.opaque_region.as_deref(),
                )
            } else {
                return Self::default();
            };
            layers.push((id, Layer { rank, opaque }));
        }
        Self { layers }
    }

    pub(super) fn layer(&self, id: usize) -> Option<Layer> {
        self.layers
            .iter()
            .find(|(key, _)| *key == id)
            .map(|(_, layer)| *layer)
    }

    pub(super) fn visible(&self, layer: Option<Layer>, damage: Vec<Rect>) -> Vec<Rect> {
        let Some(layer) = layer else { return damage };
        let above = &self.layers[layer.rank + 1..];
        if damage.is_empty() || damage.len() > MAX_FRAME_DAMAGE_RECTS || above.is_empty() {
            return damage;
        }
        let mut pieces = damage;
        for cover in above.iter().rev().filter_map(|(_, higher)| higher.opaque) {
            let mut i = 0;
            while i < pieces.len() {
                let rect = pieces[i];
                // Extreme client coordinates cannot safely be split in i32.
                if rect.origin.x.checked_add(rect.size.w).is_none()
                    || rect.origin.y.checked_add(rect.size.h).is_none()
                    || rect.intersect(cover).is_none()
                {
                    i += 1;
                    continue;
                }
                let fragments = rect.subtract(cover);
                if pieces.len() - 1 + fragments.len() > MAX_FRAME_DAMAGE_RECTS {
                    // Retain the unsplit rect and all unprocessed damage.
                    return pieces;
                }
                pieces.swap_remove(i);
                pieces.extend(fragments);
            }
        }
        pieces
    }
}

/// Use one proven interior per surface. Never union opaque islands into a
/// bounding box. The one logical pixel guard preserves the filtered boundary
/// at fractional scales and at the edge of a viewport.
fn opaque_interior(
    geometry: &SurfaceGeometry,
    width: i32,
    height: i32,
    format_opaque: bool,
    declared: Option<&[Rect]>,
) -> Option<Rect> {
    if width <= 0
        || height <= 0
        || geometry.transition_size.is_some()
        || geometry.transition_opacity.is_some()
        || geometry.minimize_warp.is_some()
        || geometry.output_clip.is_some()
    {
        return None;
    }
    let (w, h) = geometry.surface_extent(width, height);
    let local = if format_opaque {
        Rect::new(0, 0, w, h)
    } else {
        crate::surface_math::largest_opaque_rect((w, h), declared)?
    };
    if local.size.w <= 2 || local.size.h <= 2 {
        return None;
    }
    let x = geometry.position.x.checked_add(local.origin.x)?;
    let y = geometry.position.y.checked_add(local.origin.y)?;
    x.checked_add(local.size.w)?;
    y.checked_add(local.size.h)?;
    Some(Rect::new(x + 1, y + 1, local.size.w - 2, local.size.h - 2))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presentation::{ClientDamage, ClientDamageTracker, FrameDamage, SurfaceDamageFrame};
    use proptest::prelude::*;
    use tessera_primitives::{Point, Size};

    fn surface(id: usize, rect: Rect) -> SurfacePixels<'static> {
        SurfacePixels {
            id,
            window: None,
            width: rect.size.w,
            height: rect.size.h,
            generation: 1,
            pixels: tessera_primitives::SurfaceBytes::Cpu(&[]),
            format_opaque: true,
            geometry: SurfaceGeometry {
                position: rect.origin,
                ..Default::default()
            },
            damage: &[],
            damage_full: true,
            opaque_region: None,
            color: None,
        }
    }

    fn assess(
        tracker: &mut ClientDamageTracker,
        frames: &[SurfacePixels<'_>],
        order: &[usize],
    ) -> ClientDamage {
        let stack = DesktopOcclusion::from_stack(order, frames, &[]);
        let split = tracker.assess_scene(
            frames.iter().map(|f| f as &dyn SurfaceDamageFrame),
            &[],
            &stack,
        );
        assert_eq!(split.primary_only, split.total);
        split.total
    }

    #[test]
    fn assessments_advance_even_without_a_draw() {
        let mut tracker = ClientDamageTracker::default();
        let frames = [surface(1, Rect::new(0, 0, 100, 80))];
        assess(&mut tracker, &frames, &[1]);
        let first = tracker.assessment_sequence();
        assert_eq!(assess(&mut tracker, &frames, &[1]), ClientDamage::None);
        assert_eq!(tracker.assessment_sequence(), first + 1);
    }

    #[test]
    fn large_terminal_removes_only_the_hidden_video_interior() {
        let mut tracker = ClientDamageTracker::default();
        let mut frames = [
            surface(2, Rect::new(29, 26, 1467, 897)),
            surface(1, Rect::new(0, 0, 1536, 960)),
        ];
        let order = [1, 2];
        assess(&mut tracker, &frames, &order);
        frames[1].generation += 1;
        let frame = assess(&mut tracker, &frames, &order).into_frame_damage(2.0, (3072, 1920));
        let FrameDamage::Area(rects) = frame else {
            panic!("expected a ring")
        };
        assert_eq!(rects.len(), 4);
        assert_eq!(
            rects.iter().map(|r| r.size.w * r.size.h).sum::<i32>(),
            3072 * 1920 - 2930 * 1790
        );
        frames[0].damage_full = false;
        let changed = [Rect::new(80, 50, 8, 16)];
        frames[0].damage = &changed;
        frames[0].generation += 1;
        frames[1].generation += 1;
        let ClientDamage::Area(rects) = assess(&mut tracker, &frames, &order) else {
            panic!()
        };
        assert!(rects.contains(&Rect::new(109, 76, 8, 16)));
    }

    #[test]
    fn hidden_updates_and_exposure_follow_opacity_geometry_and_order() {
        for event in ["fade", "move", "remove", "restack", "lost-proof"] {
            let mut tracker = ClientDamageTracker::default();
            let mut frames = [
                surface(1, Rect::new(0, 0, 100, 100)),
                surface(2, Rect::new(20, 20, 50, 50)),
            ];
            assess(&mut tracker, &frames, &[1, 2]);
            frames[0].damage_full = false;
            let changed = [Rect::new(30, 30, 5, 5)];
            frames[0].damage = &changed;
            frames[0].generation += 1;
            assert_eq!(assess(&mut tracker, &frames, &[1, 2]), ClientDamage::None);
            let mut order = &[1, 2][..];
            let mut count = 2;
            match event {
                "fade" => frames[1].geometry.transition_opacity = Some(0.4),
                "move" => frames[1].geometry.position.x = 70,
                "remove" => {
                    count = 1;
                    order = &[1];
                }
                "restack" => order = &[2, 1],
                _ => order = &[],
            }
            let ClientDamage::Area(rects) = assess(&mut tracker, &frames[..count], order) else {
                panic!("{event}")
            };
            assert!(Rect::new(30, 30, 5, 5).fully_covered_by(&rects), "{event}");
        }
    }

    #[test]
    fn declared_islands_are_clipped_and_transforms_cannot_invent_coverage() {
        let mut g = SurfaceGeometry {
            position: Point { x: 5, y: 8 },
            viewport_dst: Some(Size { w: 40, h: 30 }),
            ..Default::default()
        };
        let regions = [Rect::new(0, 0, 9, 30), Rect::new(20, 0, i32::MAX, i32::MAX)];
        let proof = |g: &SurfaceGeometry| opaque_interior(g, 80, 60, false, Some(&regions));
        assert_eq!(proof(&g), Some(Rect::new(26, 9, 18, 28)));
        assert_eq!(opaque_interior(&g, 80, 60, false, None), None);
        g.output_clip = Some(Rect::new(0, 0, 1, 1));
        assert_eq!(proof(&g), None);
        g.output_clip = None;
        g.transition_size = Some(Size { w: 100, h: 100 });
        assert_eq!(proof(&g), None);
    }

    #[test]
    fn missing_duplicate_or_excessive_order_fails_open_for_damage() {
        let frames = [
            surface(1, Rect::new(0, 0, 80, 60)),
            surface(2, Rect::new(20, 20, 40, 40)),
        ];
        for order in [&[1, 1][..], &[1, 3], &[2], &[1; 65]] {
            assert!(
                DesktopOcclusion::from_stack(order, &frames, &[])
                    .layers
                    .is_empty()
            );
        }
    }

    #[test]
    fn a_split_over_budget_preserves_the_tail_of_the_input() {
        let frames = [
            surface(1, Rect::new(0, 0, 200, 100)),
            surface(2, Rect::new(20, 20, 50, 50)),
        ];
        let stack = DesktopOcclusion::from_stack(&[1, 2], &frames, &[]);
        let mut damage = vec![Rect::new(0, 0, 100, 100)];
        damage.extend((1..MAX_FRAME_DAMAGE_RECTS).map(|i| Rect::new(100 + i as i32, 0, 1, 1)));
        assert_eq!(stack.visible(stack.layer(1), damage.clone()), damage);
    }

    proptest! {
        #[test]
        fn subtraction_never_drops_a_visible_pixel(
            covers in prop::collection::vec((0..20i32, 0..20i32, 1..10i32, 1..10i32), 0..40)
        ) {
            let mut stack = DesktopOcclusion {
                layers: vec![(0, Layer { rank: 0, opaque: None })],
            };
            for (x, y, w, h) in covers {
                let rank = stack.layers.len();
                let opaque = Some(Rect::new(x, y, w, h));
                stack.layers.push((rank, Layer { rank, opaque }));
            }
            let pieces = stack.visible(stack.layer(0), vec![Rect::new(0, 0, 20, 20)]);
            prop_assert!(pieces.len() <= MAX_FRAME_DAMAGE_RECTS);
            for y in 0..20 {
                for x in 0..20 {
                    let p = Point { x, y };
                    let visible = pieces.iter().any(|r| r.contains(p));
                    let covered = stack.layers.iter().any(|(_, layer)|
                        layer.opaque.is_some_and(|r| r.contains(p)));
                    prop_assert!(visible || covered);
                }
            }
        }
    }
}
