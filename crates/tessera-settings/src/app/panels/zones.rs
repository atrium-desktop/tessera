use super::*;
use tessera_desktop::hot_zone::{
    EdgePosition as Position, HotZonePolicy, HotZoneSlot as Slot, HotZoneTarget as Target,
};

fn screen(w: f32, h: f32, (dw, dh): (f32, f32)) -> Rect {
    let ratio = ((w - 28.) / dw.max(1.)).min((h - 28.) / dh.max(1.)).max(0.);
    let (sw, sh) = (ratio * dw, ratio * dh);
    Rect {
        x: (w - sw) * 0.5,
        y: (h - sh) * 0.5,
        w: sw,
        h: sh,
    }
}

pub(super) fn markers(w: f32, h: f32, display: (f32, f32), mut emit: impl FnMut(Zone, f32, f32)) {
    let r = screen(w, h, display);
    for slot in Slot::ALL {
        let horizontal = matches!(slot, Slot::Top | Slot::Bottom);
        for p in Position::ALL {
            let (u, v) = if slot.is_corner() {
                if p != Position::Center {
                    continue;
                }
                (
                    if matches!(slot, Slot::TopLeft | Slot::BottomLeft) {
                        0.
                    } else {
                        1.
                    },
                    if matches!(slot, Slot::TopLeft | Slot::TopRight) {
                        0.
                    } else {
                        1.
                    },
                )
            } else {
                let Some(t) = p.fraction(if horizontal { display.0 } else { display.1 }) else {
                    continue;
                };
                match slot {
                    Slot::Top => (t, 0.),
                    Slot::Bottom => (t, 1.),
                    Slot::Left => (0., t),
                    _ => (1., t),
                }
            };
            emit((slot, p), r.x + r.w * u, r.y + r.h * v);
        }
    }
}

pub(super) fn paint(
    c: &CanvasCommands<'_>,
    r: Rect,
    display: (f32, f32),
    selected: Zone,
    policy: &HotZonePolicy,
    image: Option<&Image>,
) {
    let s = screen(r.w, r.h, display);
    let white = rgba(245, 249, 255, 255);
    let dark = rgba(26, 34, 53, 255);
    background(c, s, image);
    c.stroke_rrect(s.x, s.y, s.w, s.h, 10., 0., dark, 2.);
    markers(r.w, r.h, display, |zone, x, y| {
        let binding = policy.binding_for(zone.0, zone.1);
        let active = zone == selected;
        let radius = if active {
            10.
        } else if binding.is_some() {
            9.
        } else {
            5.
        };
        let color = if active {
            rgba(40, 113, 240, 255)
        } else {
            dark
        };
        c.fill_rrect(
            x - radius,
            y - radius,
            2. * radius,
            2. * radius,
            radius,
            0.,
            color,
        );
        c.stroke_rrect(
            x - radius,
            y - radius,
            2. * radius,
            2. * radius,
            radius,
            0.,
            white,
            1.5,
        );
        if let Some(b) = binding {
            symbol(c, x, y, b.target, white);
            if b.secondary.is_some() {
                c.fill_rrect(x + 5., y - 10., 6., 6., 3., 0., rgba(255, 183, 72, 255));
            }
        } else if active {
            c.fill_rect(x - 4., y - 1., 8., 2., white);
            c.fill_rect(x - 1., y - 4., 2., 8., white);
        }
    });
}

fn symbol(c: &CanvasCommands<'_>, x: f32, y: f32, target: Target, ink: u32) {
    let mark = |a: f32, b: f32, w: f32, h: f32| c.fill_rrect(x + a, y + b, w, h, 1., 0., ink);
    match target {
        Target::Dock => {
            for i in [-4., -1., 2.] {
                mark(i, 0., 2., 3.);
            }
            mark(-5., 4., 10., 1.);
        }
        Target::ControlCenter => {
            for i in [-3., 2.] {
                mark(-5., i, 10., 1.5);
                mark(i - 1., i - 1., 3., 3.5);
            }
        }
        Target::Notifications => {
            mark(-3., -4., 6., 6.);
            mark(-5., 1., 10., 2.);
            mark(-1., 4., 2., 1.);
        }
        Target::GlanceHud => {
            mark(-5., -3., 10., 2.);
            mark(-5., 1., 6., 2.);
        }
        Target::ShowDesktop => c.stroke_rrect(x - 5., y - 3., 10., 7., 1., 0., ink, 1.5),
        Target::Overview => {
            mark(-5., -4., 4., 8.);
            mark(0., -4., 5., 3.);
            mark(0., 1., 5., 3.);
        }
        Target::Pivot => {
            for i in [-4., 1.] {
                for j in [-4., 1.] {
                    mark(i, j, 3., 3.);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn marker_centres_pick_the_same_slot_on_landscape_and_portrait_screens() {
        for display in [(1920., 1080.), (1080., 1920.), (480., 360.)] {
            let mut panels = Panels::default();
            markers(290., 190., display, |z, x, y| {
                panels.targets.push((z, x, y))
            });
            assert_eq!(
                panels.targets.len(),
                4 + 2 * (Position::capacity(display.0) + Position::capacity(display.1))
            );
            for &(zone, x, y) in &panels.targets {
                let mut input = Input::new((290., 190.), 0.016);
                input.set_cursor(x, y);
                assert_eq!(panels.pick(&input), Some(zone));
            }
        }
    }
}
