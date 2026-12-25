//! Static portraits shared by Settings, Dial and the lock screen.
mod mask;
mod source;
mod still;
mod watch;

pub use source::PortraitConfig;
pub use still::{DefaultPortraitPalette, default_portrait_pixels};
pub use watch::{PortraitWatcher, WatchError};

use optics_gfx::{Device, Format, Image};
use tessera_image::RgbaImage;

#[derive(Debug)]
pub enum Error {
    Gfx(optics_gfx::Error),
    NoUsableSource,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Gfx(err) => write!(f, "portrait texture upload failed: {err}"),
            Self::NoUsableSource => f.write_str("no configured portrait could be decoded"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Gfx(err) => Some(err),
            Self::NoUsableSource => None,
        }
    }
}

pub struct Portrait {
    texture: Image,
    is_default: bool,
}

impl Portrait {
    /// First load always succeeds with a styled default silhouette when no
    /// valid user photo is available.
    pub fn load(
        device: &Device,
        config: &PortraitConfig,
        palette: DefaultPortraitPalette,
    ) -> Result<Self, Error> {
        match config.try_user_pixels() {
            Ok(Some(pixels)) => Self::upload(device, &pixels, false),
            Ok(None) | Err(_) => Self::default_styled(device, palette),
        }
    }

    /// On reload keep the previous texture during a partial write. Deleting
    /// all photos intentionally restores the styled default portrait.
    pub fn load_transactional(
        device: &Device,
        config: &PortraitConfig,
        palette: DefaultPortraitPalette,
    ) -> Result<Self, Error> {
        match config.try_user_pixels()? {
            Some(pixels) => Self::upload(device, &pixels, false),
            None => Self::default_styled(device, palette),
        }
    }

    /// Upload the built-in default silhouette using the given semantic palette.
    pub fn default_styled(device: &Device, palette: DefaultPortraitPalette) -> Result<Self, Error> {
        Self::upload(device, &default_portrait_pixels(palette), true)
    }

    fn upload(device: &Device, pixels: &RgbaImage, is_default: bool) -> Result<Self, Error> {
        Image::from_bytes(
            device,
            pixels.width(),
            pixels.height(),
            Format::Rgba8Unorm,
            pixels.as_raw(),
        )
        .map(|texture| Self {
            texture,
            is_default,
        })
        .map_err(Error::Gfx)
    }

    /// Whether this portrait is the procedural default silhouette rather than a
    /// user-supplied photo. Callers use this to re-tint on theme changes
    /// without touching user photos.
    #[must_use]
    pub fn is_default(&self) -> bool {
        self.is_default
    }

    #[must_use]
    pub fn texture(&self) -> &Image {
        &self.texture
    }
}
