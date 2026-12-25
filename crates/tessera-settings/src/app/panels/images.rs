//! Decode wallpapers off the UI thread and upload the latest result once.
use super::*;
use crate::kit::PortraitChange;
use optics_gfx::Device;
use std::io::Read;
use std::path::Path;
use tessera_avatar::persona::{DefaultPortraitPalette, PortraitConfig, default_portrait_pixels};
use tessera_design::{AvatarRole, Design};
use tessera_i18n::Message;
use tessera_image::RgbaImage;
use tessera_wl_client::{WakeReceiver, WakeSender, WakeSignal, wake_channel};

struct Thumbnail {
    image: RgbaImage,
    is_default: bool,
    palette: DefaultPortraitPalette,
    status: Option<Message>,
}

fn portrait_palette(design: &Design) -> DefaultPortraitPalette {
    design
        .avatars
        .for_role(AvatarRole::PersonaHeader)
        .default_portrait
        .to_rgb_triples()
        .into()
}

type PhotoResult = Result<Thumbnail, Message>;
type ResultImage = (Option<String>, Option<RgbaImage>);
pub(in crate::app) struct Loader {
    pub(in crate::app) wake: WakeSignal,
    requested: Option<Option<String>>,
    tx: WakeSender<ResultImage>,
    rx: WakeReceiver<ResultImage>,
    photos: WakeSender<PhotoResult>,
    selected: WakeReceiver<PhotoResult>,
}

fn read_image(path: &str) -> Option<RgbaImage> {
    let p = Path::new(path);
    if !p.is_absolute() || !p.is_file() {
        return None;
    }
    const LIMIT: u64 = 32 * 1024 * 1024;
    let mut data = Vec::new();
    std::fs::File::open(p)
        .ok()?
        .take(LIMIT + 1)
        .read_to_end(&mut data)
        .ok()?;
    if data.len() as u64 > LIMIT {
        return None;
    }
    tessera_image::decode_memory_bounded(&data, 8192, 128 * 1024 * 1024).ok()
}

impl Loader {
    pub(in crate::app) fn new(wake: WakeSignal) -> Self {
        let (tx, rx) = wake_channel(wake.clone());
        let (photos, selected) = wake_channel(wake.clone());
        Self {
            requested: None,
            wake,
            tx,
            rx,
            photos,
            selected,
        }
    }
    pub(in crate::app) fn request(&mut self, host: &SettingsHost) {
        if !matches!(
            host.panel,
            Some((_, Panel::Zones { .. } | Panel::Dock { .. }))
        ) {
            return;
        }
        let source = host.snapshot().and_then(|s| {
            use tessera_desktop::settings::WallpaperMode;
            let raw = match s.wallpaper.mode {
                WallpaperMode::Image => s.wallpaper.source.as_deref(),
                WallpaperMode::Video => None,
            }?;
            let resolved = super::wallpaper::resolve_path(raw);
            resolved
                .is_absolute()
                .then(|| resolved.to_string_lossy().into_owned())
        });
        if self.requested.as_ref() == Some(&source) {
            return;
        }
        self.requested = Some(source.clone());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let image = source
                .as_deref()
                .and_then(read_image)
                .or_else(|| {
                    tessera_image::decode_memory(tessera_wallpaper::DEFAULT_WALLPAPER_BYTES).ok()
                })
                .map(|img| {
                    let factor = (960. / img.width().max(img.height()) as f32).min(1.);
                    tessera_image::resize(
                        &img,
                        (img.width() as f32 * factor).max(1.) as u32,
                        (img.height() as f32 * factor).max(1.) as u32,
                        tessera_image::Filter::Triangle,
                    )
                });
            let _ = tx.send((source, image));
        });
    }
    pub(in crate::app) fn receive(
        &self,
        device: &Device,
        panels: &mut Panels,
        host: &mut SettingsHost,
    ) -> bool {
        let mut updated = false;
        if let Ok(result) = self.selected.try_recv() {
            host.portrait_status = match result {
                Err(error) => Some(error),
                Ok(result) => {
                    let image = result.image;
                    let new_image = Image::from_bytes(
                        device,
                        image.width(),
                        image.height(),
                        optics_gfx::Format::Rgba8Unorm,
                        image.as_raw(),
                    );
                    match new_image {
                        Ok(texture) => {
                            panels.portrait = Some(texture);
                            panels.portrait_is_default = result.is_default;
                            panels.portrait_palette = Some(result.palette);
                            result.status
                        }
                        Err(_) => Some(Message::AccountFailed),
                    }
                }
            };
            updated = true;
        }
        while let Ok((source, Some(image))) = self.rx.try_recv() {
            if self.requested.as_ref() != Some(&source) {
                continue;
            }
            if let Ok(texture) = Image::from_bytes(
                device,
                image.width(),
                image.height(),
                optics_gfx::Format::Rgba8Unorm,
                image.as_raw(),
            ) {
                panels.wallpaper = Some(texture);
                return true;
            }
        }
        updated
    }
}

fn thumbnail(
    action: Option<PortraitChange>,
    preview: bool,
    title: &str,
    palette: DefaultPortraitPalette,
) -> PhotoResult {
    use Message::AccountFailed;

    let config = PortraitConfig::current();
    let status = action.as_ref().map(|_| {
        if preview {
            Message::AccountPreview
        } else {
            Message::AccountSaved
        }
    });
    let photo = if let Some(PortraitChange::Photo(path)) = &action {
        let path = match path {
            Some(path) => path.clone(),
            None => match super::chooser::choose_filtered(title, super::chooser::FileFilter::Image)
                .map_err(|_| AccountFailed)?
            {
                Some(path) => path,
                None => return Err(Message::AccountCancelled),
            },
        };
        let raw = read_image(&path).ok_or(AccountFailed)?;
        Some(tessera_image::resize_to_fill(
            &raw,
            512,
            512,
            tessera_image::Filter::Triangle,
        ))
    } else {
        None
    };
    let (image, is_default) = match &photo {
        Some(image) => (PortraitConfig::photo_pixels(image), false),
        None if matches!(action, Some(PortraitChange::Automatic)) => {
            match PortraitConfig::new(config.candidates().to_vec()).try_user_pixels() {
                Ok(Some(pixels)) => (pixels, false),
                Ok(None) | Err(_) => (default_portrait_pixels(palette), true),
            }
        }
        None => match config.try_user_pixels() {
            Ok(Some(pixels)) => (pixels, false),
            Ok(None) | Err(_) => (default_portrait_pixels(palette), true),
        },
    };
    if !preview {
        match action {
            Some(PortraitChange::Photo(_)) => {
                config.save_photo(photo.as_ref().ok_or(AccountFailed)?)
            }

            Some(PortraitChange::Automatic) => config.reset_selection(),
            None => Ok(()),
        }
        .map_err(|_| AccountFailed)?;
    }
    Ok(Thumbnail {
        image,
        is_default,
        palette,
        status,
    })
}

impl Panels {
    pub(in crate::app) fn portrait(
        &mut self,
        host: &mut SettingsHost,
        loader: &Loader,
        i18n: &tessera_i18n::Localizer,
    ) -> bool {
        let palette = portrait_palette(host.design());
        let Some((_, Panel::Portrait(request))) = &mut host.panel else {
            return false;
        };
        let busy = matches!(
            host.portrait_status,
            Some(Message::AccountChoosing | Message::AccountLoading)
        );
        if self.loaded && request.is_none() {
            if !busy && self.portrait_is_default && self.portrait_palette != Some(palette) {
                self.portrait_palette = Some(palette);
                let _ = loader.photos.send(Ok(Thumbnail {
                    image: default_portrait_pixels(palette),
                    is_default: true,
                    palette,
                    status: host.portrait_status,
                }));
                return true;
            }
            return false;
        }
        if self.loaded && busy {
            return false;
        }
        self.loaded = true;
        let action = request.take();
        let preview = host.preview_only;
        let tx = loader.photos.clone();
        let title = i18n.text(Message::AccountUsePhoto);
        host.portrait_status = Some(if matches!(action, Some(PortraitChange::Photo(None))) {
            Message::AccountChoosing
        } else {
            Message::AccountLoading
        });
        std::thread::spawn(move || {
            let _ = tx.send(thumbnail(action, preview, title, palette));
        });
        true
    }
}

#[cfg(test)]
#[test]
fn automatic_portrait_produces_a_masked_thumbnail_without_saving() {
    let dark = portrait_palette(&Design::dark());
    let light = portrait_palette(&Design::light());
    assert_ne!(dark, light);
    let result = thumbnail(Some(PortraitChange::Automatic), true, "", dark).unwrap();
    let image = result.image;
    assert_eq!(image.get_pixel(0, 0)[3], 0);
    assert!(
        image
            .as_raw()
            .chunks_exact(4)
            .filter(|p| p[3] > 128)
            .count()
            > 1000
    );
    assert_eq!(result.status, Some(Message::AccountPreview));
}
