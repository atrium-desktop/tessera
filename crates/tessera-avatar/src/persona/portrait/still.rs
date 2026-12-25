use super::{Error, PortraitConfig, mask::circle_mask_premultiplied};
use tessera_image::RgbaImage;

const SIZE: u32 = 256;

/// sRGB colors for the built-in default portrait silhouette.
///
/// Supplied by the caller's design system so `tessera-avatar` stays
/// theme-agnostic while every surface renders a cohesive default avatar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DefaultPortraitPalette {
    pub background_top: [u8; 3],
    pub background_bottom: [u8; 3],
    pub foreground: [u8; 3],
}

impl From<([u8; 3], [u8; 3], [u8; 3])> for DefaultPortraitPalette {
    fn from((background_top, background_bottom, foreground): ([u8; 3], [u8; 3], [u8; 3])) -> Self {
        Self {
            background_top,
            background_bottom,
            foreground,
        }
    }
}

impl PortraitConfig {
    /// Circular RGBA pixels ready for upload, falling back to a styled default
    /// silhouette when no user photo is configured or decodable.
    pub fn pixels_with_palette(&self, palette: DefaultPortraitPalette) -> RgbaImage {
        match self.try_user_pixels() {
            Ok(Some(pixels)) => pixels,
            Ok(None) | Err(_) => default_portrait_pixels(palette),
        }
    }

    /// Resolve only user-provided portrait sources (`selected-portrait` or
    /// `candidates`).
    ///
    /// - `Ok(Some(img))`: a user photo was decoded.
    /// - `Ok(None)`: no user portrait files exist.
    /// - `Err(Error::NoUsableSource)`: user files exist, but none could be
    ///   decoded (for example during a partial write).
    pub fn try_user_pixels(&self) -> Result<Option<RgbaImage>, Error> {
        let mut invalid = false;
        if let Some(bytes) = self.selected_png() {
            if let Ok(image) = tessera_image::decode_memory(&bytes) {
                return Ok(Some(Self::photo_pixels(&image)));
            }
            invalid = true;
        }
        for path in self.candidates().iter().filter(|path| path.is_file()) {
            if let Ok(image) = tessera_image::decode_file(path) {
                return Ok(Some(Self::photo_pixels(&image)));
            }
            invalid = true;
        }
        if invalid {
            Err(Error::NoUsableSource)
        } else {
            Ok(None)
        }
    }

    pub fn photo_pixels(image: &RgbaImage) -> RgbaImage {
        circle_mask_premultiplied(&tessera_image::resize_to_fill(
            image,
            SIZE,
            SIZE,
            tessera_image::Filter::Lanczos3,
        ))
    }
}

/// Procedural circular silhouette rendered in the caller's semantic palette.
pub fn default_portrait_pixels(palette: DefaultPortraitPalette) -> RgbaImage {
    let mut image = RgbaImage::new(SIZE, SIZE);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = x as f32 - 127.5;
            let head = dx.hypot(y as f32 - 94.) - 45.;
            let shoulders = dx.hypot((y as f32 - 235.) * 1.22) - 94.;
            let coverage = (0.5 - head.min(shoulders)).clamp(0., 1.);
            let t = (x + 2 * y) as f32 / (3 * SIZE) as f32;
            let channel = |idx: usize| {
                let top = f32::from(palette.background_top[idx]);
                let bottom = f32::from(palette.background_bottom[idx]);
                let ink = f32::from(palette.foreground[idx]);
                let base = top + (bottom - top) * t;
                (base + (ink - base) * coverage).round() as u8
            };
            image.put_pixel(x, y, [channel(0), channel(1), channel(2), 255]);
        }
    }
    circle_mask_premultiplied(&image)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DARK_TEST_PALETTE: DefaultPortraitPalette = DefaultPortraitPalette {
        background_top: [44, 56, 82],
        background_bottom: [34, 40, 56],
        foreground: [138, 180, 248],
    };

    const LIGHT_TEST_PALETTE: DefaultPortraitPalette = DefaultPortraitPalette {
        background_top: [232, 240, 254],
        background_bottom: [210, 227, 252],
        foreground: [26, 86, 219],
    };

    #[test]
    fn default_portrait_respects_supplied_palette() {
        let dark = default_portrait_pixels(DARK_TEST_PALETTE);
        let light = default_portrait_pixels(LIGHT_TEST_PALETTE);
        assert_eq!(dark.get_pixel(0, 0)[3], 0);
        assert_eq!(dark.get_pixel(128, 94), [138, 180, 248, 255]);
        assert_eq!(light.get_pixel(128, 94), [26, 86, 219, 255]);
        assert_ne!(dark.as_raw(), light.as_raw());
    }

    #[test]
    fn obsolete_selection_does_not_hide_photos_or_prevent_deletion() {
        let dir = tempfile::tempdir().unwrap();
        let config = PortraitConfig::from_roots(dir.path().into(), None);
        std::fs::write(dir.path().join("selected-portrait"), b"obsolete preference").unwrap();
        let face = dir.path().join("face.png");
        let png = tessera_image::encode_png_rgba(1, 1, &[255, 0, 0, 255], false).unwrap();
        std::fs::write(&face, png).unwrap();
        assert_eq!(
            config
                .try_user_pixels()
                .unwrap()
                .unwrap()
                .get_pixel(128, 128),
            [255, 0, 0, 255]
        );
        std::fs::remove_file(face).unwrap();
        assert!(config.try_user_pixels().unwrap().is_none());
        assert_eq!(
            config.pixels_with_palette(DARK_TEST_PALETTE).as_raw(),
            default_portrait_pixels(DARK_TEST_PALETTE).as_raw()
        );
    }

    #[test]
    fn photo_overrides_default_and_reset_restores_it() {
        let dir = tempfile::tempdir().unwrap();
        let config = PortraitConfig::from_roots(dir.path().into(), None);
        assert!(config.try_user_pixels().unwrap().is_none());
        let default_img = config.pixels_with_palette(DARK_TEST_PALETTE);
        assert_eq!(default_img.get_pixel(0, 0)[3], 0);
        assert_eq!(default_img.get_pixel(128, 94)[3], 255);
        assert_ne!(
            default_img.get_pixel(128, 94),
            default_img.get_pixel(128, 150)
        );

        config.save_photo(&RgbaImage::new(16, 8)).unwrap();
        assert!(config.try_user_pixels().unwrap().is_some());
        assert_ne!(
            config.pixels_with_palette(DARK_TEST_PALETTE).as_raw(),
            default_img.as_raw()
        );

        std::fs::write(dir.path().join("selected-portrait"), b"\x89PNG\r\n\x1a\n").unwrap();
        assert!(matches!(
            config.try_user_pixels(),
            Err(Error::NoUsableSource)
        ));
        assert_eq!(
            config.pixels_with_palette(DARK_TEST_PALETTE).as_raw(),
            default_img.as_raw()
        );

        config.reset_selection().unwrap();
        assert!(config.try_user_pixels().unwrap().is_none());
    }
}
