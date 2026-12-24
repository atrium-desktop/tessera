//! Live WYSIWYG wallpaper preview (image, video, 3D, parallax) and portal file
//! chooser for the Settings Wallpaper page.
//!
//! Decoding and video startup run on a background thread at a bounded 16:9
//! preview resolution (`640x360`), keeping Settings responsive and lightweight.
//! Parallax tuning (`max_shift`, `transition_ms`, layer depths) updates in-place
//! with zero disk I/O or texture re-uploads. Leaving the page waits for GPU
//! idle, cancels any in-flight load, and drops the active preview (reaping any
//! preview `ffmpeg` child).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use optics_gfx::{Canvas, CanvasPassOptions, Device, Format, Frame, Image, ImageTarget, Surface};
use tessera_desktop::settings::{WallpaperMode, WallpaperSettings};
use tessera_i18n::{Localizer, Message};
use tessera_wallpaper::{ParallaxLayerSpec, ParallaxOptions, PreparedWallpaper, VideoOptions};
use tessera_wl_client::{WakeReceiver, WakeSender, WakeSignal, wake_channel};

use super::chooser::FileFilter;
use crate::SettingsHost;
use crate::kit::{Panel, WallpaperPickTarget, WallpaperPreviewStatus};

const PREVIEW_W: u32 = 640;
const PREVIEW_H: u32 = 360;

type LoadResult = (u64, Result<PreparedWallpaper, String>);
type PickResult = (WallpaperPickTarget, Option<String>);

/// Asset identity that requires re-decoding/re-uploading when changed.
/// Pure tuning fields (`max_shift`, `transition_ms`, layer depths,
/// `pause_on_battery`) are excluded so sliders update in-place at 60 FPS.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AssetKey {
    mode: WallpaperMode,
    source: Option<String>,
    background: Option<String>,
    layer_paths: Vec<String>,
}

impl AssetKey {
    fn from_settings(settings: &WallpaperSettings) -> Self {
        let clean = settings.normalized();
        Self {
            mode: clean.mode,
            source: clean.source,
            background: clean.background,
            layer_paths: clean.layers.into_iter().map(|l| l.path).collect(),
        }
    }
}

pub(super) struct WallpaperPreview {
    requested_assets: Option<AssetKey>,
    generation: u64,
    cancel: Option<Arc<AtomicBool>>,
    active: Option<tessera_wallpaper::Wallpaper>,
    target: Option<Image>,
    picking: bool,
    load_tx: WakeSender<LoadResult>,
    load_rx: WakeReceiver<LoadResult>,
    pick_tx: WakeSender<PickResult>,
    pick_rx: WakeReceiver<PickResult>,
}

impl WallpaperPreview {
    pub(super) fn new(wake: WakeSignal) -> Self {
        let (load_tx, load_rx) = wake_channel(wake.clone());
        let (pick_tx, pick_rx) = wake_channel(wake);
        Self {
            requested_assets: None,
            generation: 0,
            cancel: None,
            active: None,
            target: None,
            picking: false,
            load_tx,
            load_rx,
            pick_tx,
            pick_rx,
        }
    }

    fn retire_active(&mut self, device: &Device) -> Result<(), optics_gfx::Error> {
        if self.active.is_some() {
            device.wait_idle()?;
            if let Some(old) = self.active.take() {
                let retired = old.retire();
                std::thread::spawn(move || drop(retired));
            }
        }
        Ok(())
    }

    /// Cancel any in-flight decode, synchronize the GPU, and release the live
    /// preview (and any preview `ffmpeg` subprocess) when leaving the page.
    pub(super) fn clear(&mut self, device: &Device, host: &mut SettingsHost) {
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        if let Err(error) = self.retire_active(device) {
            log::error!("GPU wait failed clearing wallpaper preview: {error}");
            host.wallpaper_status = Some(WallpaperPreviewStatus::Failed);
            return;
        }
        self.target = None;
        self.requested_assets = None;
        host.wallpaper_status = None;
    }

    /// React to the current frame's `Panel::Wallpaper` draft and any file-picker
    /// button click.
    pub(super) fn step(
        &mut self,
        device: &Device,
        host: &mut SettingsHost,
        i18n: &Localizer,
    ) -> bool {
        let Some((_, Panel::Wallpaper { draft, pick })) = &mut host.panel else {
            if self.requested_assets.is_some() || self.active.is_some() || self.target.is_some() {
                self.clear(device, host);
            }
            return false;
        };

        let mut animating = false;
        if let Some(target) = pick.take()
            && !self.picking
        {
            self.picking = true;
            let tx = self.pick_tx.clone();
            let title = i18n.text(Message::WallpaperChooseFile).to_owned();
            let filter = filter_for_pick(draft.mode, target);
            std::thread::spawn(move || {
                let picked = super::chooser::choose_filtered(&title, filter)
                    .ok()
                    .flatten();
                let _ = tx.send((target, picked));
            });
            animating = true;
        }

        let clean = draft.normalized();
        let assets = AssetKey::from_settings(&clean);

        // Fast path: assets unchanged — update parallax tuning in-place with
        // zero disk I/O and zero GPU re-uploads.
        if self.requested_assets.as_ref() == Some(&assets) {
            if clean.mode == WallpaperMode::Parallax
                && let Some(active) = self.active.as_mut()
            {
                let depths: Vec<f32> = clean.layers.iter().map(|l| l.depth).collect();
                let opts = ParallaxOptions {
                    max_shift: clean.max_shift,
                    transition: Duration::from_millis(clean.transition_ms.into()),
                };
                if active.update_parallax_tuning(opts, &depths) {
                    host.wallpaper_status = Some(WallpaperPreviewStatus::Ready);
                } else {
                    host.wallpaper_status = Some(WallpaperPreviewStatus::Failed);
                }
            }
            return animating;
        }

        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.requested_assets = Some(assets);

        if clean.validate().is_err() {
            if let Err(error) = self.retire_active(device) {
                log::error!("GPU wait failed retiring wallpaper preview: {error}");
            }
            host.wallpaper_status = Some(WallpaperPreviewStatus::Failed);
            return animating;
        }

        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(Arc::clone(&cancel));
        host.wallpaper_status = Some(WallpaperPreviewStatus::Loading);
        let tx = self.load_tx.clone();
        std::thread::spawn(move || {
            let result = prepare_preview(&clean, &cancel);
            let _ = tx.send((generation, result));
        });
        animating = true;

        animating
    }

    /// Drain completed background loads and file-chooser selections.
    pub(super) fn receive(
        &mut self,
        device: &Device,
        surface: &Surface,
        host: &mut SettingsHost,
    ) -> bool {
        let mut updated = false;
        while let Ok((target, picked)) = self.pick_rx.try_recv() {
            self.picking = false;
            if let Some(path) = picked {
                host.wallpaper_picked = Some((target, path));
                updated = true;
            }
        }
        while let Ok((generation, result)) = self.load_rx.try_recv() {
            if generation != self.generation {
                if let Ok(prepared) = result {
                    std::thread::spawn(move || drop(prepared));
                }
                continue;
            }
            self.cancel = None;
            match result {
                Ok(prepared) => match prepared.activate(device, surface) {
                    Ok(mut wallpaper) => {
                        wallpaper.set_reduced_motion(host.reduced_motion());
                        if let Err(error) = self.retire_active(device) {
                            log::error!("GPU wait failed replacing wallpaper preview: {error}");
                            host.wallpaper_status = Some(WallpaperPreviewStatus::Failed);
                            updated = true;
                            continue;
                        }
                        self.active = Some(wallpaper);
                        host.wallpaper_status = Some(WallpaperPreviewStatus::Ready);
                    }
                    Err(failure) => {
                        let (_err, retired) = *failure;
                        std::thread::spawn(move || drop(retired));
                        host.wallpaper_status = Some(WallpaperPreviewStatus::Failed);
                    }
                },
                Err(_) => {
                    host.wallpaper_status = Some(WallpaperPreviewStatus::Failed);
                }
            }
            updated = true;
        }
        updated
    }

    /// Render the active wallpaper (2D/video/parallax + optional 3D model) into
    /// our offscreen preview texture before the main UI canvas pass begins.
    pub(super) fn prepare_frame(
        &mut self,
        device: &Device,
        canvas: &mut Canvas,
        frame: &mut Frame<'_>,
        surface_format: Format,
        reduced_motion: bool,
    ) {
        let Some(wallpaper) = self.active.as_mut() else {
            return;
        };
        wallpaper.set_reduced_motion(reduced_motion);
        if self.target.is_none() {
            match Image::render_target(device, PREVIEW_W, PREVIEW_H, surface_format) {
                Ok(image) => self.target = Some(image),
                Err(error) => {
                    log::warn!("settings: wallpaper preview target failed: {error}");
                    return;
                }
            }
        }
        let Some(target) = self.target.as_mut() else {
            return;
        };
        if let Ok(session) = canvas.begin_session(
            ImageTarget {
                frame,
                image: target,
            },
            CanvasPassOptions {
                clear: Some(optics_gfx::rgba(14, 18, 28, 255)),
                ..Default::default()
            },
        ) {
            wallpaper.draw_cover(device, &session, PREVIEW_W as f32, PREVIEW_H as f32);
            let _ = session.end();
        }
        if wallpaper.has_model() {
            wallpaper.draw_model_to(device, frame, target);
        }
    }

    pub(super) fn set_pointer(&mut self, pos: Option<(f32, f32)>, viewport: (f32, f32)) {
        if let Some(wallpaper) = self.active.as_mut() {
            wallpaper.set_pointer_position(pos, viewport);
        }
    }

    pub(super) fn target(&self) -> Option<&Image> {
        self.active.as_ref().and(self.target.as_ref())
    }

    /// Exact time until the preview's next visual frame is due (`None` for
    /// static images and settled parallax, ~41 ms for 24 fps video, ~16 ms for
    /// 3D models). Drives poll timeout so 24 fps video does not spin at 120+ Hz.
    pub(super) fn next_wakeup(&self) -> Option<Duration> {
        let wallpaper = self.active.as_ref()?;
        let media = wallpaper.next_frame_in();
        let model = wallpaper
            .has_active_model()
            .then_some(Duration::from_millis(16));
        match (media, model) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(v), None) | (None, Some(v)) => Some(v),
            (None, None) => None,
        }
    }

    /// Whether the preview needs an immediate next frame right now (active 3D
    /// model or a media/parallax deadline already due).
    pub(super) fn needs_immediate_frame(&self) -> bool {
        self.active.as_ref().is_some_and(|w| {
            w.has_active_model()
                || w.next_frame_in()
                    .is_some_and(|delay| delay <= Duration::from_millis(2))
        })
    }
}

impl Drop for WallpaperPreview {
    fn drop(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        if let Some(old) = self.active.take() {
            drop(old.retire());
        }
    }
}

fn filter_for_pick(mode: WallpaperMode, target: WallpaperPickTarget) -> FileFilter {
    match target {
        WallpaperPickTarget::Background => FileFilter::ImageOrVideo,
        WallpaperPickTarget::Layer(_) => FileFilter::Image,
        WallpaperPickTarget::Source => match mode {
            WallpaperMode::Image | WallpaperMode::Parallax => FileFilter::Image,
            WallpaperMode::Video => FileFilter::Video,
            WallpaperMode::ThreeD => FileFilter::Model3d,
        },
    }
}

fn config_base_dir() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(xdg).join("tessera"));
    }
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(|home| PathBuf::from(home).join(".config/tessera"))
}

pub(super) fn resolve_path(raw: &str) -> PathBuf {
    let path = Path::new(raw);
    if path.is_absolute() {
        return path.to_path_buf();
    }
    config_base_dir()
        .map(|dir| dir.join(path))
        .unwrap_or_else(|| path.to_path_buf())
}

fn prepare_preview(
    settings: &WallpaperSettings,
    cancelled: &AtomicBool,
) -> Result<PreparedWallpaper, String> {
    let options = VideoOptions {
        on_worker_start: None,
        cancelled: Some(cancelled),
    };
    match settings.mode {
        WallpaperMode::Image => match settings.source.as_deref() {
            Some(src) => {
                PreparedWallpaper::from_image_path(resolve_path(src)).map_err(|e| e.to_string())
            }
            None => PreparedWallpaper::from_static_image_bytes(
                tessera_wallpaper::DEFAULT_WALLPAPER_BYTES,
                "bundled procedural-generation.png",
            )
            .map_err(|e| e.to_string()),
        },
        WallpaperMode::Video => {
            let src = settings
                .source
                .as_deref()
                .ok_or_else(|| "missing video source".to_owned())?;
            PreparedWallpaper::from_video_path_with_options(
                resolve_path(src),
                PREVIEW_W,
                PREVIEW_H,
                options,
            )
            .map_err(|e| e.to_string())
        }
        WallpaperMode::ThreeD => {
            let mut prepared = match settings.background.as_deref() {
                Some(bg) => PreparedWallpaper::from_path_with_video_options(
                    resolve_path(bg),
                    PREVIEW_W,
                    PREVIEW_H,
                    options,
                )
                .map_err(|e| e.to_string())?,
                None => PreparedWallpaper::model_only(),
            };
            let src = settings
                .source
                .as_deref()
                .ok_or_else(|| "missing 3D model source".to_owned())?;
            if src == "builtin" {
                prepared.set_builtin_model().map_err(|e| e.to_string())?;
            } else {
                prepared
                    .set_model_from_gltf(resolve_path(src))
                    .map_err(|e| e.to_string())?;
            }
            Ok(prepared)
        }
        WallpaperMode::Parallax => {
            let specs: Vec<_> = settings
                .layers
                .iter()
                .map(|l| ParallaxLayerSpec::new(resolve_path(&l.path), l.depth))
                .collect();
            PreparedWallpaper::from_parallax_layers(
                &specs,
                ParallaxOptions {
                    max_shift: settings.max_shift,
                    transition: Duration::from_millis(settings.transition_ms.into()),
                },
            )
            .map_err(|e| e.to_string())
        }
    }
}
