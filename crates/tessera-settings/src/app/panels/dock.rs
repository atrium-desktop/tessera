use super::*;
use optics_gfx::{Arena, Brush, FillRule, Path};
use tessera_desktop::{
    dock::MinimizeAnimationStyle as Style,
    transition::{WindowTransition, minimize_target_rect},
};
use tessera_primitives::Rect as BoxRect;

#[derive(Default)]
pub(super) struct Demo {
    style: Option<Style>,
    elapsed: f32,
    arena: Option<Arena>,
}

fn transition(style: Style) -> WindowTransition {
    WindowTransition::minimize(BoxRect::new(116, 32, 308, 164), 0, style, icon())
}
fn icon() -> BoxRect {
    BoxRect::new(345, 230, 32, 32)
}
const HOLD: f32 = 170.;

impl Demo {
    pub(super) fn advance(&mut self, style: Style, replay: bool, dt: f32, reduced: bool) -> bool {
        let end = transition(style).duration_ms as f32 * 2. + HOLD;
        self.elapsed = if reduced {
            end
        } else if replay || self.style != Some(style) {
            0.
        } else {
            (self.elapsed + dt * 1000.).min(end)
        };
        self.style = Some(style);
        self.elapsed < end
    }

    pub(super) fn paint(
        &mut self,
        c: &CanvasCommands<'_>,
        r: Rect,
        style: Style,
        image: Option<&Image>,
    ) {
        background(c, Rect { x: 0., y: 0., ..r }, image);
        let scale = (r.w / 540.).min(r.h / 280.);
        c.save();
        c.translate((r.w - 540. * scale) * 0.5, (r.h - 280. * scale) * 0.5);
        c.scale(scale, scale);
        c.fill_rrect(149., 221., 242., 50., 17., 0., rgba(25, 34, 58, 238));
        for (i, color) in [
            rgba(96, 170, 255, 255),
            rgba(255, 157, 83, 255),
            rgba(123, 106, 232, 255),
            rgba(38, 191, 145, 255),
            rgba(73, 136, 241, 255),
        ]
        .into_iter()
        .enumerate()
        {
            let x = 163. + 45.5 * i as f32;
            c.fill_rrect(x, 230., 32., 32., 8., 0., color);
            c.fill_rrect(x + 7., 238., 18., 16., 4., 0., rgba(246, 250, 255, 255));
            c.fill_rect(x + 10., 242., 12., 3., color);
            c.fill_rect(x + 10., 248., 8., 2., color);
        }
        let tr = transition(style);
        let end = tr.duration_ms as f32;
        let ms = self
            .elapsed
            .min(2. * end + HOLD - self.elapsed)
            .clamp(0., end) as u64;
        if let Some(rect) = tr.rect_at(minimize_target_rect(style, icon()), ms) {
            let (x, y, w, h) = (
                rect.origin.x as f32,
                rect.origin.y as f32,
                rect.size.w as f32,
                rect.size.h as f32,
            );
            let t = tr.progress_at(ms).unwrap_or(1.);
            let warp = if style == Style::Genie { t } else { 0. };
            if warp > 0. && self.arena.is_none() {
                self.arena = Arena::with_capacity(8192).ok();
            }
            let target = icon().origin.x + icon().size.w / 2;
            let centre = (target as f32 - x) * 308. / w.max(1.);
            c.save();
            c.translate(x, y);
            c.scale(w / 308., h / 164.);
            window(c, self.arena.as_mut(), warp, centre);
            c.restore();
        }
        c.restore();
    }
}

// Apply the compositor's height-dependent pinch to vector control points.
// Every edge stays continuous even at fractional scales.
fn window(c: &CanvasCommands<'_>, mut arena: Option<&mut Arena>, warp: f32, centre: f32) {
    let project = |x: f32, y: f32| x + (centre - x) * warp * y / 164.;
    let mut tile = |x: f32, y: f32, w: f32, h: f32, r: f32, color: u32| {
        if warp > 0.
            && let Some(scratch) = arena.as_deref_mut()
        {
            scratch.reset();
            if let Ok(path) = Path::new(scratch) {
                let right = x + w;
                let bottom = y + h;
                path.move_to(project(x + r, y), y)
                    .line_to(project(right - r, y), y)
                    .quad_to(project(right, y), y, project(right, y + r), y + r)
                    .line_to(project(right, bottom - r), bottom - r)
                    .quad_to(
                        project(right, bottom),
                        bottom,
                        project(right - r, bottom),
                        bottom,
                    )
                    .line_to(project(x + r, bottom), bottom)
                    .quad_to(
                        project(x, bottom),
                        bottom,
                        project(x, bottom - r),
                        bottom - r,
                    )
                    .line_to(project(x, y + r), y + r)
                    .quad_to(project(x, y), y, project(x + r, y), y)
                    .close();
                c.fill_path(&path, FillRule::NonZero, &Brush::solid(color));
                return;
            }
        }
        c.fill_rrect(x, y, w, h, r, 0., color);
    };
    tile(0., 0., 308., 164., 12., rgba(245, 248, 254, 255));
    tile(8., 8., 80., 148., 7., rgba(220, 230, 246, 255));
    for i in 0..3 {
        tile(
            16. + 13. * i as f32,
            16.,
            8.,
            8.,
            4.,
            rgba(113, 141, 184, 255),
        );
    }
    for i in 0..4 {
        tile(
            17.,
            44. + i as f32 * 20.,
            57.,
            6.,
            3.,
            rgba(143, 165, 199, 255),
        );
    }
    tile(107., 23., 92., 10., 5., rgba(60, 80, 124, 255));
    for i in 0..3 {
        let top = 51. + i as f32 * 34.;
        tile(107., top, 174., 23., 6., rgba(218, 229, 248, 255));
        tile(114., top + 7., 9., 9., 4., rgba(65, 129, 245, 255));
        tile(134., top + 9., 91., 5., 2., rgba(108, 136, 179, 255));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn playback_stops_restarts_and_respects_reduced_motion() {
        let mut demo = Demo::default();
        for style in [Style::Genie, Style::Scale, Style::Suck] {
            assert!(demo.advance(style, false, 0.016, false));
            assert!(!demo.advance(style, false, 1., false));
            assert!(demo.advance(style, true, 0.016, false));
            assert!(!demo.advance(style, true, 0.016, true));
        }
    }
}
