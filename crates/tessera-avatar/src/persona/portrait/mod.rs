//! Static portraits shared by Settings, Control Center and the lock screen.
mod mask;
mod source;
mod still;
mod watch;

pub use source::PortraitConfig;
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

pub struct Portrait(Image);

impl Portrait {
    /// First load always has a static fallback, even for invalid user files.
    pub fn load(device: &Device, config: &PortraitConfig) -> Result<Self, Error> {
        Self::upload(device, &config.pixels())
    }

    /// On reload keep the previous texture during a partial write. Deleting
    /// all photos intentionally restores the built-in portrait.
    pub fn load_transactional(device: &Device, config: &PortraitConfig) -> Result<Self, Error> {
        Self::upload(device, &config.try_pixels()?)
    }

    fn upload(device: &Device, pixels: &RgbaImage) -> Result<Self, Error> {
        Image::from_bytes(
            device,
            pixels.width(),
            pixels.height(),
            Format::Rgba8Unorm,
            pixels.as_raw(),
        )
        .map(Self)
        .map_err(Error::Gfx)
    }

    #[must_use]
    pub fn texture(&self) -> &Image {
        &self.0
    }
}
