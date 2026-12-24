//! Independent SDR reference, including linear-light blending at half alpha.
use super::{Result, Session, control::Layout, synthetic::Phase};
use tessera_desktop::{output::OutputGeometry, window::Window};
use tessera_image::RgbaImage;

pub struct Reference {
    pub geometry: OutputGeometry,
    pub window: Window,
    pub layout: Layout,
}

impl Reference {
    fn verify(&self, image: &RgbaImage, phase: Phase, serial: u64) -> Result<()> {
        let pos = self.window.position;
        let (w, h) = (self.window.size.w, self.window.size.h);
        let child = matches!(self.layout, Layout::Child | Layout::Cropped);
        let (vw, vh) = if child { (320, 180) } else { (w, h) };
        let (left, top) = ((w - vw) / 2, (h - vh) / 2);
        let page = [32, 80, 200];
        let red = [255, 0, 0];
        let check = |x: i32, y: i32, expected: [u8; 3]| -> Result<()> {
            let (x, y) = self
                .geometry
                .logical_point_to_physical(((x + pos.x).into(), (y + pos.y).into()));
            let (x, y) = (x.round() as u32, y.round() as u32);
            if x >= image.width() || y >= image.height() {
                return Err("reference point outside capture".into());
            }
            let pixel = image.get_pixel(x, y);
            if pixel.iter().zip(expected).any(|(a, b)| a.abs_diff(b) > 6) {
                return Err(format!(
                    "{phase:?} pixel ({x},{y}) expected {expected:?}, got {pixel:?}"
                )
                .into());
            }
            Ok(())
        };
        let bright = ((serial - 1) % 8) as i32;
        let video = |i| {
            if phase == Phase::Removed {
                page
            } else if i == bright {
                [255; 3]
            } else {
                [0; 3]
            }
        };
        if child {
            check(26, h / 2, page)?;
        }
        let cropped = self.layout == Layout::Cropped;
        if cropped {
            // Both excluded red ends must expose the blue parent.
            check(left + 20, top + 12, page)?;
            check(left + 300, top + 12, page)?;
        }
        check(
            left + 60,
            top + 12,
            if phase == Phase::Removed { page } else { red },
        )?;
        for i in if cropped { 1..7 } else { 0..8 } {
            check(left + (2 * i + 1) * vw / 16, top + 48, video(i))?;
        }
        let control = match phase {
            Phase::Opaque => red,
            Phase::Alpha if bright == 3 => [255, 187, 187],
            Phase::Alpha => [188, 0, 0],
            _ => video(3),
        };
        check(w / 2 - 24, h / 2, control)
    }

    pub fn capture(&self, session: &mut Session, phase: Phase, serial: u64) -> Result<()> {
        self.verify(&session.image()?, phase, serial)
    }
}

#[test]
fn stale_bar_and_missing_controls_fail() {
    use tessera_primitives::{Point, Size};
    let window = Window {
        size: Size { w: 480, h: 300 },
        position: Point { x: 0, y: 0 },
        ..Default::default()
    };
    let reference = Reference {
        window,
        geometry: OutputGeometry::default(),
        layout: Layout::Child,
    };
    let mut image = RgbaImage::new(480, 300);
    image.put_pixel(26, 150, [32, 80, 200, 255]);
    image.put_pixel(140, 72, [255, 0, 0, 255]);
    image.put_pixel(220, 108, [255; 4]);
    image.put_pixel(216, 150, [255, 187, 187, 255]);
    assert!(reference.verify(&image, Phase::Alpha, 4).is_ok());
    assert!(reference.verify(&image, Phase::Alpha, 3).is_err());
    for phase in [Phase::Clear, Phase::Opaque, Phase::Removed] {
        assert!(reference.verify(&image, phase, 4).is_err());
    }
}

#[test]
fn cropped_strip_cannot_leak_past_either_edge() {
    let reference = Reference {
        window: Window {
            size: tessera_primitives::Size { w: 480, h: 300 },
            ..Default::default()
        },
        geometry: OutputGeometry::default(),
        layout: Layout::Cropped,
    };
    let mut image = RgbaImage::new(480, 300);
    let page = [32, 80, 200, 255];
    image.put_pixel(26, 150, page);
    image.put_pixel(140, 72, [255, 0, 0, 255]);
    image.put_pixel(100, 72, page);
    image.put_pixel(380, 72, page);
    // Serial 1 places the bright bar entirely in the excluded left strip.
    assert!(reference.verify(&image, Phase::Clear, 1).is_ok());
    for x in [100, 380] {
        image.put_pixel(x, 72, [255, 0, 0, 255]);
        assert!(reference.verify(&image, Phase::Clear, 1).is_err());
        image.put_pixel(x, 72, page);
    }
}
