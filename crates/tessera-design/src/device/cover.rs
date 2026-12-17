//! Projected marks on the outside of the lid. The geometry is independent
//! of installed fonts and follows the same hinge transform as the cover.
use super::{Family, Paint, Plane, apple_mark, think_mark};

pub(super) fn paint(family: Family, p: &mut Paint, back: Plane, metal: u32, accent: u32) {
    use Family::*;
    let ink = 0x394452;
    let light = 0xe0e6ed;
    match family {
        ThinkPad => think_mark(p, back, -141., 55.),
        MacBook => apple_mark(p, back, 0., 105., metal),
        ThinkBook => {
            back.rect(p, 0x687586, -162., 128., 324., 83.);
            lettering(p, back, "THINKBOOK", (-77., 160.), 2.1, light);
        }
        Yoga => lettering(p, back, "YOGA", (-97., 47.), 3.5, ink),
        IdeaPad => {
            back.rect(p, 0x364152, -150., 22., 18., 60.);
            let badge = Plane {
                origin: back.at(-141., 52.),
                x: back.y,
                y: (-back.x.0, -back.x.1),
            };
            lettering(p, badge, "LENOVO", (0., 0.), 1.4, light);
        }
        Surface => {
            for x in [-25., 2.] {
                for y in [80., 107.] {
                    back.rect(p, 0x49585f, x, y, 23., 23.);
                }
            }
        }
        Legion => lettering(p, back, "LEGION", (-72., 45.), 3.5, light),
        Rog => {
            back.poly(
                p,
                0x414356,
                [
                    (-162., 172.),
                    (50., 0.),
                    (162., 0.),
                    (162., 211.),
                    (-162., 211.),
                ],
            );
            back.poly(
                p,
                accent,
                [
                    (-124., 57.),
                    (-55., 33.),
                    (-85., 71.),
                    (-110., 67.),
                    (-80., 49.),
                ],
            );
        }
        GamingBook => back.poly(p, accent, [(-42., 79.), (0., 108.), (42., 79.), (0., 137.)]),
        MateBook => lettering(p, back, "HUAWEI", (0., 105.), 3.4, ink),
        MagicBook => lettering(p, back, "HONOR", (0., 105.), 3.6, ink),
        MiBook => lettering(p, back, "MI", (0., 105.), 4., ink),
        AsusBook => lettering(p, back, "ASUS", (0., 105.), 4., light),
        HpBook => {
            for x in [-25., -12., 1., 14.] {
                let y = if x < 0. { 84. } else { 98. };
                let h = if x == -12. || x == 1. { 30. } else { 44. };
                back.poly(
                    p,
                    ink,
                    [(x, y + h), (x + 6., y + h), (x + 20., y), (x + 14., y)],
                );
            }
        }
        DellBook | Xps => {
            back.dot(p, ink, 0., 105., 32.);
            back.dot(p, metal, 0., 105., 29.);
            lettering(p, back, "DELL", (0., 105.), 2., ink);
        }
        Framework => {
            for i in 0..8 {
                let (s, c) = (std::f32::consts::FRAC_PI_4 * i as f32).sin_cos();
                back.dot(p, ink, c * 21., 105. + s * 21., 6.);
            }
            back.dot(p, ink, 0., 105., 21.);
            back.dot(p, metal, 0., 105., 11.);
        }
        _ => {}
    }
}

// A small single-stroke alphabet for the marks above. Each pair is a
// point on a 4 × 6 grid. Separate strokes with a space.
fn lettering(p: &mut Paint, plane: Plane, text: &str, center: (f32, f32), scale: f32, color: u32) {
    let origin = center.0 - (text.len() as f32 * 7. - 3.) * scale / 2.;
    for (index, ch) in text.chars().enumerate() {
        let strokes = match ch {
            'A' => "062046 1434",
            'B' => "00063645433404 003041423303",
            'D' => "00063645413000",
            'E' => "40000646 0333",
            'G' => "4010010516464323",
            'H' => "0006 4046 0343",
            'I' => "2026",
            'K' => "0006 400346",
            'L' => "000646",
            'M' => "0600234046",
            'N' => "06004640",
            'O' => "100105163645413010",
            'R' => "06003041423303 2346",
            'S' => "40100102133344453606",
            'T' => "0040 2026",
            'U' => "000516364540",
            'V' => "002640",
            'W' => "0006234640",
            'Y' => "002340 2326",
            _ => continue,
        };
        for stroke in strokes.split_whitespace() {
            let point = |xy: &[u8]| {
                (
                    origin + (index as f32 * 7. + f32::from(xy[0] - b'0')) * scale,
                    center.1 + (f32::from(xy[1] - b'0') - 3.) * scale,
                )
            };
            for pair in stroke.as_bytes().windows(4).step_by(2) {
                let (x, y) = point(pair);
                let (u, v) = point(&pair[2..]);
                let k = 0.67 * scale / (x - u).hypot(y - v);
                let (dx, dy) = ((u - x) * k, (v - y) * k);
                plane.poly(
                    p,
                    color,
                    [
                        (x - dx - dy, y - dy + dx),
                        (x - dx + dy, y - dy - dx),
                        (u + dx + dy, v + dy - dx),
                        (u + dx - dy, v + dy + dx),
                    ],
                );
            }
        }
    }
}
