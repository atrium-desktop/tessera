use super::{Error, PortraitConfig, mask::circle_mask_premultiplied};
use tessera_image::RgbaImage;

const SIZE: u32 = 256;

impl PortraitConfig {
    /// Circular RGBA pixels ready for upload, including the default portrait.
    pub fn pixels(&self) -> RgbaImage {
        self.try_pixels().unwrap_or_else(|_| default_portrait())
    }

    pub(super) fn try_pixels(&self) -> Result<RgbaImage, Error> {
        let mut invalid = false;
        if let Some(bytes) = self.selected_png() {
            if let Ok(image) = tessera_image::decode_memory(&bytes) {
                return Ok(Self::photo_pixels(&image));
            }
            invalid = true;
        }
        for path in self.candidates().iter().filter(|path| path.is_file()) {
            if let Ok(image) = tessera_image::decode_file(path) {
                return Ok(Self::photo_pixels(&image));
            }
            invalid = true;
        }
        if invalid {
            Err(Error::NoUsableSource)
        } else {
            Ok(default_portrait())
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

/// A soft blue disc with a high-contrast silhouette readable at 40px.
fn default_portrait() -> RgbaImage {
    let mut image = RgbaImage::new(SIZE, SIZE);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = x as f32 - 127.5;
            let head = dx.hypot(y as f32 - 94.) - 45.;
            let shoulders = dx.hypot((y as f32 - 235.) * 1.22) - 94.;
            let coverage = (0.5 - head.min(shoulders)).clamp(0., 1.);
            let t = (x + 2 * y) as f32 / (3 * SIZE) as f32;
            let channel = |top: f32, bottom: f32, ink: f32| {
                let base = top + (bottom - top) * t;
                (base + (ink - base) * coverage).round() as u8
            };
            image.put_pixel(
                x,
                y,
                [
                    channel(100., 49., 235.),
                    channel(174., 77., 245.),
                    channel(226., 158., 255.),
                    255,
                ],
            );
        }
    }
    circle_mask_premultiplied(&image)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obsolete_selection_does_not_hide_photos_or_prevent_deletion() {
        let dir = tempfile::tempdir().unwrap();
        let config = PortraitConfig::from_roots(dir.path().into(), None);
        std::fs::write(dir.path().join("selected-portrait"), b"obsolete preference").unwrap();
        let face = dir.path().join("face.png");
        let png = tessera_image::encode_png_rgba(1, 1, &[255, 0, 0, 255], false).unwrap();
        std::fs::write(&face, png).unwrap();
        assert_eq!(
            config.try_pixels().unwrap().get_pixel(128, 128),
            [255, 0, 0, 255]
        );
        std::fs::remove_file(face).unwrap();
        assert_eq!(
            config.try_pixels().unwrap().as_raw(),
            default_portrait().as_raw()
        );
    }

    #[test]
    fn photo_overrides_default_and_reset_restores_it() {
        let dir = tempfile::tempdir().unwrap();
        let config = PortraitConfig::from_roots(dir.path().into(), None);
        let original = config.try_pixels().unwrap();
        assert_eq!(original.get_pixel(0, 0)[3], 0);
        assert_eq!(original.get_pixel(128, 94)[3], 255);
        assert_ne!(original.get_pixel(128, 94), original.get_pixel(128, 150));
        config.save_photo(&RgbaImage::new(16, 8)).unwrap();
        assert_ne!(config.pixels().as_raw(), original.as_raw());
        std::fs::write(dir.path().join("selected-portrait"), b"\x89PNG\r\n\x1a\n").unwrap();
        assert!(matches!(config.try_pixels(), Err(Error::NoUsableSource)));
        assert_eq!(config.pixels().as_raw(), original.as_raw());
        config.reset_selection().unwrap();
        assert_eq!(config.try_pixels().unwrap().as_raw(), original.as_raw());
    }
}
