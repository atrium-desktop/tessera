//! Decode wallpapers off the UI thread and upload the latest result once.
use super::*;
use crate::kit::PortraitChange;
use optics_gfx::Device;
use std::io::Read;
use std::path::Path;
use tessera_avatar::persona::{Portrait, PortraitConfig, VrmCamera};
use tessera_i18n::Message;
use tessera_image::RgbaImage;
use tessera_wl_client::{WakeReceiver, WakeSender, WakeSignal, wake_channel};

struct Thumbnail {
    image: Option<RgbaImage>,
    status: Option<Message>,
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
                WallpaperMode::ThreeD => s.wallpaper.background.as_deref(),
                WallpaperMode::Parallax => s.wallpaper.layers.first().map(|l| l.path.as_str()),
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
        let mut updated = panels.receive_editor(device, host);
        if let Ok(result) = self.selected.try_recv() {
            host.portrait_status = match result {
                Err(error) => Some(error),
                Ok(result) => {
                    let new_image = result
                        .image
                        .map(|image| {
                            Image::from_bytes(
                                device,
                                image.width(),
                                image.height(),
                                optics_gfx::Format::Rgba8Unorm,
                                image.as_raw(),
                            )
                        })
                        .transpose();
                    match new_image {
                        Ok(texture) => {
                            if panels.portrait.is_some() {
                                device.wait_idle();
                            }
                            panels.portrait = texture;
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
                if panels.wallpaper.is_some() {
                    device.wait_idle();
                }
                panels.wallpaper = Some(texture);
                return true;
            }
        }
        updated
    }
}

// The VRM runtime owns device-local resources. A one-off offscreen render
// on this worker avoids blocking the window or sharing its Vulkan queue.
// Only the small premultiplied portrait crosses the thread boundary.
fn thumbnail(action: Option<PortraitChange>, preview: bool, title: &str) -> PhotoResult {
    use Message::AccountFailed;
    use optics_gfx::{Canvas, CanvasPassOptions, Surface};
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
            None => match super::chooser::choose(title).map_err(|_| AccountFailed)? {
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
    let device = Device::new(true, &[], &[], 1).map_err(|_| AccountFailed)?;
    let portrait = if let Some(image) = &photo {
        Some(Portrait::from_image(&device, image).map_err(|_| AccountFailed)?)
    } else {
        let custom;
        let sources = match action {
            Some(PortraitChange::Automatic) => {
                custom = PortraitConfig::new(config.candidates().to_vec());
                &custom
            }
            _ => &config,
        };
        let loaded = Portrait::load(&device, sources, VrmCamera::default());
        loaded.map_err(|_| AccountFailed)?
    };
    let image = if let Some(portrait) = portrait {
        let (w, h) = portrait.texture().size();
        let surface = Surface::offscreen_readback(&device, w, h).map_err(|_| AccountFailed)?;
        let mut canvas = Canvas::new(&surface).map_err(|_| AccountFailed)?;
        let mut frame = surface.begin_frame().map_err(|_| AccountFailed)?;
        let session = canvas
            .begin_session(
                &mut frame,
                CanvasPassOptions {
                    clear: Some(0),
                    ..Default::default()
                },
            )
            .map_err(|_| AccountFailed)?;
        session.draw_image(portrait.texture(), 0., 0., w as f32, h as f32);
        session.end().map_err(|_| AccountFailed)?;
        frame
            .submit()
            .and_then(optics_gfx::SubmittedFrame::present)
            .map_err(|_| AccountFailed)?;
        let mut pixels = vec![0; (w * h * 4) as usize];
        surface
            .read_pixels(&mut pixels)
            .map_err(|_| AccountFailed)?;
        Some(RgbaImage::from_raw(w, h, pixels).ok_or(AccountFailed)?)
    } else {
        None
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
    Ok(Thumbnail { image, status })
}

impl Panels {
    pub(in crate::app) fn portrait(
        &mut self,
        host: &mut SettingsHost,
        loader: &Loader,
        i18n: &tessera_i18n::Localizer,
    ) -> bool {
        let Some((_, Panel::Portrait(request))) = &mut host.panel else {
            return false;
        };
        if self.loaded
            && (request.is_none()
                || matches!(
                    host.portrait_status,
                    Some(Message::AccountChoosing | Message::AccountLoading)
                ))
        {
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
            let _ = tx.send(thumbnail(action, preview, title));
        });
        true
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires Vulkan and a locally installed avatar.vrm"]
fn installed_vrm_produces_a_masked_thumbnail_without_saving() {
    let result = thumbnail(Some(PortraitChange::Automatic), true, "").unwrap();
    let image = result.image.unwrap();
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
