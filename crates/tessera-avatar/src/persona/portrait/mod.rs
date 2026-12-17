//! Personalized portrait content shared by Tessera presentation surfaces.
//!
//! Every consumer uses the same [`PortraitConfig`], source precedence,
//! still-image normalization, VRM backend, and transactional watcher.
//! Presentation hosts own fallback visuals and surrounding chrome.

mod mask;
mod presentation;
pub use presentation::{Binding, Draft, ModelSource, Presentation};
#[derive(Clone, Copy)]
pub enum Trigger {
    Lock,
    Controls,
}

mod source;
mod still;
mod vrm;
mod watch;

pub use source::{PortraitCandidate, PortraitConfig};
pub use vrm::{
    AnimationSupport, CameraError, Error as VrmError, MotionInfo, MotionKind, VrmCamera,
};
pub use watch::{PortraitWatcher, WatchError};

use std::path::PathBuf;

use optics_gfx::{Device, Image};

/// Errors raised while resolving or preparing shared portrait content.
#[derive(Debug)]
pub enum Error {
    Decode(PathBuf, tessera_image::ImageError),
    Avatar(VrmError),
    Gfx(optics_gfx::Error),
    NoUsableSource,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Decode(path, _) => write!(f, "persona portrait: decode {path:?}"),
            Self::Avatar(err) => write!(f, "persona portrait: {err}"),
            Self::Gfx(err) => write!(f, "persona portrait: texture upload failed: {err}"),
            Self::NoUsableSource => {
                f.write_str("persona portrait: configured sources exist but none could be decoded")
            }
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Decode(_, err) => Some(err),
            Self::Avatar(err) => Some(err),
            Self::Gfx(err) => Some(err),
            Self::NoUsableSource => None,
        }
    }
}

impl From<VrmError> for Error {
    fn from(err: VrmError) -> Self {
        Self::Avatar(err)
    }
}

impl From<optics_gfx::Error> for Error {
    fn from(err: optics_gfx::Error) -> Self {
        Self::Gfx(err)
    }
}

/// Selected portrait representation after applying [`PortraitConfig`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortraitKind {
    Still,
    Vrm { animation: AnimationSupport },
}

enum Content {
    Still(Image),
    Vrm(Box<vrm::Avatar>),
}

/// Prepared portrait content selected through the shared persona contract.
pub struct Portrait {
    content: Content,
    presentation: Presentation,
}

impl Portrait {
    /// Upload the same validated pixels used for the saved portrait.
    pub fn from_image(device: &Device, image: &tessera_image::RgbaImage) -> Result<Self, Error> {
        Ok(Self {
            presentation: Presentation::default(),
            content: Content::Still(still::from_image(device, image)?),
        })
    }

    /// Resolve and build the first usable configured candidate.
    pub fn load(
        device: &Device,
        config: &PortraitConfig,
        camera: VrmCamera,
    ) -> Result<Option<Self>, Error> {
        for candidate in config.ordered().iter() {
            match candidate {
                PortraitCandidate::Still(path) => match still::build(device, path) {
                    Ok(texture) => {
                        return Ok(Some(Self {
                            presentation: Presentation::default(),
                            content: Content::Still(texture),
                        }));
                    }
                    Err(Error::Decode(error_path, _)) if error_path == *path => continue,
                    Err(error) => return Err(error),
                },
                PortraitCandidate::Vrm {
                    model,
                    legacy_motion,
                } => {
                    let legacy_motion = legacy_motion.is_file().then_some(legacy_motion.as_path());
                    let presentation = Presentation::for_model(model, camera);
                    match vrm::Avatar::load(device, model, legacy_motion, presentation.camera) {
                        Ok(mut avatar) => {
                            if presentation.idle != Binding::Automatic {
                                avatar.model.idle(&presentation.idle);
                                avatar.advance(0.)?;
                            }
                            return Ok(Some(Self {
                                content: Content::Vrm(Box::new(avatar)),
                                presentation,
                            }));
                        }
                        Err(vrm::Error::Io(path, _)) if path == *model => continue,
                        Err(vrm::Error::Gltf(path, _)) if path == *model => continue,
                        Err(error) => return Err(error.into()),
                    }
                }
            }
        }
        Ok(None)
    }

    /// Build a complete live-reload replacement while distinguishing a true
    /// deletion from a temporarily malformed configured source.
    pub fn load_transactional(
        device: &Device,
        config: &PortraitConfig,
        camera: VrmCamera,
    ) -> Result<Option<Self>, Error> {
        let loaded = Self::load(device, config, camera)?;
        if loaded.is_none() && config.has_existing_source() {
            Err(Error::NoUsableSource)
        } else {
            Ok(loaded)
        }
    }

    #[must_use]
    pub fn kind(&self) -> PortraitKind {
        match &self.content {
            Content::Still(_) => PortraitKind::Still,
            Content::Vrm(avatar) => PortraitKind::Vrm {
                animation: avatar.animation_support(),
            },
        }
    }

    #[must_use]
    pub fn texture(&self) -> &Image {
        match &self.content {
            Content::Still(texture) => texture,
            Content::Vrm(avatar) => avatar.texture(),
        }
    }

    pub fn set_camera(&mut self, camera: VrmCamera) -> Result<bool, Error> {
        match &mut self.content {
            Content::Still(_) => Ok(false),
            Content::Vrm(avatar) => avatar.set_camera(camera).map_err(Error::Avatar),
        }
    }

    pub fn advance(&mut self, delta_seconds: f32) -> Result<bool, Error> {
        match &mut self.content {
            Content::Still(_) => Ok(false),
            Content::Vrm(avatar) => avatar.advance(delta_seconds).map_err(Error::Avatar),
        }
    }

    #[must_use]
    pub fn is_animated(&self) -> bool {
        matches!(&self.content, Content::Vrm(avatar) if avatar.is_animated())
    }

    #[must_use]
    pub fn motions(&self) -> Vec<MotionInfo> {
        match &self.content {
            Content::Still(_) => Vec::new(),
            Content::Vrm(avatar) => avatar.motions(),
        }
    }

    #[must_use]
    pub fn current_motion(&self) -> Option<&str> {
        match &self.content {
            Content::Still(_) => None,
            Content::Vrm(avatar) => avatar.current_motion(),
        }
    }

    /// Sample both the new camera and animation time in one render pass.
    pub fn preview(&mut self, camera: VrmCamera, delta: f32) -> Result<bool, Error> {
        match &mut self.content {
            Content::Still(_) => Ok(false),
            Content::Vrm(avatar) => avatar.model.preview(camera, delta).map_err(Error::Avatar),
        }
    }
    pub fn bind_idle(&mut self, binding: &Binding) {
        if let Content::Vrm(avatar) = &mut self.content {
            avatar.model.idle(binding);
        }
    }
    pub fn trigger(&mut self, trigger: Trigger) -> Option<&str> {
        let binding = match trigger {
            Trigger::Lock => &self.presentation.lock,
            Trigger::Controls => &self.presentation.controls,
        };
        let Content::Vrm(avatar) = &mut self.content else {
            return None;
        };
        match binding {
            Binding::Off => None,
            Binding::Clip(name) if avatar.play_motion(name) => avatar.current_motion(),
            Binding::Automatic
                if matches!(trigger, Trigger::Lock) && avatar.play_motion("greeting") =>
            {
                avatar.current_motion()
            }
            _ => avatar.play_random_action(),
        }
    }
    pub fn play_motion(&mut self, name: &str) -> bool {
        match &mut self.content {
            Content::Still(_) => false,
            Content::Vrm(avatar) => avatar.play_motion(name),
        }
    }

    pub fn play_random_action(&mut self) -> Option<&str> {
        match &mut self.content {
            Content::Still(_) => None,
            Content::Vrm(avatar) => avatar.play_random_action(),
        }
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires Vulkan"]
fn bundled_greeting_returns_to_idle() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/avatars/default");
    let config = PortraitConfig::new(vec![PortraitCandidate::Vrm {
        model: root.join("avatar.vrm"),
        legacy_motion: root.join("avatar.vrma"),
    }]);
    let device = Device::new(true, &[], &[], 1).unwrap();
    let mut portrait = Portrait::load(&device, &config, VrmCamera::new(28., 0.25, 0.48, 0.))
        .unwrap()
        .unwrap();
    assert_eq!(portrait.current_motion(), Some("breathe"));
    assert!(portrait.play_motion("greeting"));
    assert!(portrait.advance(0.65).unwrap());
    assert_eq!(portrait.current_motion(), Some("greeting"));
    assert!(portrait.advance(0.8).unwrap());
    assert_eq!(portrait.current_motion(), Some("breathe"));
}
