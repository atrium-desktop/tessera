//! Compositor wallpaper for tessera.
//!
//! Renders image, short-video, glTF, or multi-plane pointer-parallax scenes as
//! the bottom-most frame layers. Multi-frame sources (animated GIF/WebP and
//! video) and parallax transitions advance inside [`Wallpaper::draw`].
//!
//! The crate owns decode, GPU scene-resource, and animation state, but it does
//! not retain the gfx device or canvas. Each frame the main loop calls
//! [`Wallpaper::draw`] with the current device, canvas, and output size. See
//! ADR-0018 and ADR-0092 for the design.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

#[path = "model.rs"]
mod model;
#[path = "parallax.rs"]
mod parallax;
#[path = "still.rs"]
mod still;
#[path = "video.rs"]
mod video;

use model::ModelLayer;
pub use parallax::{ParallaxLayerSpec, ParallaxOptions};
use parallax::{ParallaxScene, PreparedParallax};
use still::StillSource;
use video::VideoSource;

fn check_regular_file(path: &Path) -> Result<(), Error> {
    let metadata =
        std::fs::metadata(path).map_err(|error| Error::Open(path.to_path_buf(), error))?;
    if metadata.is_file() {
        Ok(())
    } else {
        Err(Error::Open(
            path.to_path_buf(),
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "wallpaper source is not a regular file",
            ),
        ))
    }
}

/// Errors raised while loading or advancing a wallpaper source.
#[derive(Debug)]
pub enum Error {
    Open(PathBuf, std::io::Error),
    Decode(PathBuf, String),
    UnsupportedFormat(PathBuf, Option<String>),
    FfmpegSpawn(std::io::Error),
    FfmpegEmpty(PathBuf),
    Cancelled,
    Gltf(PathBuf, tessera_scene::Error),
    GltfBounds(PathBuf),
    Gfx(optics_gfx::Error),
    Parallax(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Open(path, err) => write!(f, "wallpaper: open {path:?}: {err}"),
            Self::Decode(path, msg) => write!(f, "wallpaper: decode {path:?}: {msg}"),
            Self::UnsupportedFormat(path, hint) => {
                write!(
                    f,
                    "wallpaper: no decoder matched {path:?} (format hint: {hint:?})"
                )
            }
            Self::FfmpegSpawn(err) => {
                write!(f, "wallpaper: ffmpeg missing or failed to spawn: {err}")
            }
            Self::FfmpegEmpty(path) => {
                write!(f, "wallpaper: ffmpeg produced no frames for {path:?}")
            }
            Self::Cancelled => f.write_str("wallpaper loading was cancelled"),
            Self::Gltf(path, err) => write!(f, "wallpaper: glTF model {path:?}: {err}"),
            Self::GltfBounds(path) => {
                write!(f, "wallpaper: glTF model {path:?} has no measurable bounds")
            }
            Self::Gfx(err) => write!(f, "wallpaper: render resource: {err}"),
            Self::Parallax(msg) => write!(f, "wallpaper: parallax configuration: {msg}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Open(_, err) | Self::FfmpegSpawn(err) => Some(err),
            Self::Gltf(_, err) => Some(err),
            Self::Gfx(err) => Some(err),
            _ => None,
        }
    }
}

impl From<optics_gfx::Error> for Error {
    fn from(err: optics_gfx::Error) -> Self {
        Self::Gfx(err)
    }
}

/// Per-source decode + pacing state. Each implementation owns its pixels
/// and exposes them via [`Source::poll`], which advances internal pacing
/// using wall-clock time and returns the current frame alongside a
/// generation counter. The wrapper re-uploads only when the generation
/// changes.
trait Source {
    /// Decoded pixel dimensions (post any internal scaling).
    fn dimensions(&self) -> (u32, u32);
    /// Advance pacing and return `(current_pixels, generation)`. The
    /// generation must change whenever the returned pixels differ from
    /// the previous call.
    fn poll(&mut self, now: Instant) -> (&[u8], u64);
    /// Number of decoded frames; 0 for live sources such as video.
    fn frame_count(&self) -> usize;
    /// Delay after which the source's visible frame changes and it wants
    /// to be polled again, or `None` for single-frame sources. Lets an
    /// otherwise idle compositor wake in time for the next animation frame
    /// instead of pacing it with a fixed timer.
    fn next_frame_in(&self) -> Option<Duration>;
}

enum SourceKind {
    Still(StillSource),
    Video(VideoSource),
}

impl SourceKind {
    fn poll(&mut self, now: Instant) -> (&[u8], u64) {
        match self {
            Self::Still(source) => source.poll(now),
            Self::Video(source) => source.poll(now),
        }
    }
}

/// An exclusively owned sampled image. Its first upload can be produced by
/// the wallpaper worker and handed off through the completion channel.
struct MediaTexture {
    image: optics_gfx::Image,
    generation: u64,
    opaque: bool,
}

// SAFETY: Optics permits image creation and release on any thread and
// serializes queue submission on the device. Ownership, including the sole
// Rust handle, moves through the channel. No frame or canvas crosses it.
unsafe impl Send for MediaTexture {}

impl MediaTexture {
    fn belongs_to(&self, device: &optics_gfx::Device) -> bool {
        // SAFETY: the image retains its creating device for its lifetime.
        unsafe { optics_gfx::sys::optics_gfx_image_device(self.image.as_raw()) == device.as_raw() }
    }
}

fn upload_bgra(
    device: &optics_gfx::Device,
    width: u32,
    height: u32,
    pixels: &[u8],
) -> Result<optics_gfx::Image, optics_gfx::Error> {
    optics_gfx::Image::from_bytes(
        device,
        width,
        height,
        optics_gfx::Format::Bgra8Unorm,
        pixels,
    )
}

fn update_texture(
    texture: &mut Option<MediaTexture>,
    device: &optics_gfx::Device,
    width: u32,
    height: u32,
    (pixels, generation): (&[u8], u64),
    upload: impl FnOnce(
        &optics_gfx::Device,
        u32,
        u32,
        &[u8],
    ) -> Result<optics_gfx::Image, optics_gfx::Error>,
) -> Result<(), optics_gfx::Error> {
    if texture
        .as_ref()
        .is_none_or(|t| t.generation != generation || !t.belongs_to(device))
    {
        let opaque = pixels.chunks_exact(4).all(|px| px[3] == 255);
        let image = upload(device, width, height, pixels)?;
        *texture = Some(MediaTexture {
            image,
            generation,
            opaque,
        });
    }
    Ok(())
}

/// A compositor wallpaper. Owns decode state (and, for video, the ffmpeg
/// child) and the most recently uploaded gfx texture.
///
/// Construction decodes the source to pixels; per-frame rendering is
/// [`Wallpaper::draw`], which the main loop calls before any client
/// surfaces are composited.
pub struct Wallpaper {
    source: SourceKind,
    width: u32,
    height: u32,
    texture: Option<MediaTexture>,
    /// Optional depth-tested model layer drawn between the media background
    /// and compositor client surfaces.
    model: Option<ModelLayer>,
    /// A parallax scene replaces the single 2D source while retaining the
    /// same bottom-layer draw contract.
    parallax: Option<ParallaxScene>,
    paused: bool,
    reduced_motion: bool,
}

/// Options for a video decoder started during wallpaper preparation.
#[derive(Clone, Copy, Default)]
pub struct VideoOptions<'a> {
    pub on_worker_start: Option<fn()>,
    /// Cancellation of the wait for the first frame.
    pub cancelled: Option<&'a AtomicBool>,
}

/// Decoded wallpaper content, optionally with its sampled images uploaded.
/// Surface-dependent model resources are activated by the frame owner.
pub struct PreparedWallpaper {
    source: SourceKind,
    width: u32,
    height: u32,
    texture: Option<MediaTexture>,
    model: Option<(tessera_scene::ParsedScene, PathBuf)>,
    parallax: Option<PreparedParallax>,
}

/// A retired media source whose decoder and pixels can be released off-thread.
pub struct RetiredWallpaper {
    _source: SourceKind,
    _parallax: Vec<StillSource>,
}

impl PreparedWallpaper {
    /// Load a wallpaper from `path`. Image decode is tried first; on
    /// failure the file is handed to `ffmpeg` as a short-video source.
    ///
    /// `target_w` and `target_h` set the decode resolution for video
    /// (ffmpeg scales the source to fit); images decode at their native
    /// size. On either path the final frame is GPU-scaled to whatever
    /// destination size [`Wallpaper::draw`] is given.
    pub fn from_path(path: impl AsRef<Path>, target_w: u32, target_h: u32) -> Result<Self, Error> {
        Self::from_path_with_video_options(path, target_w, target_h, VideoOptions::default())
    }

    /// Load an image or video wallpaper, invoking `on_worker_start` on any
    /// background decode thread spawned for video playback.
    pub fn from_path_with_video_options(
        path: impl AsRef<Path>,
        target_w: u32,
        target_h: u32,
        options: VideoOptions<'_>,
    ) -> Result<Self, Error> {
        let path = path.as_ref();
        log::debug!("wallpaper: loading {path:?}");

        check_regular_file(path)?;

        // All native still-image formats are identified within 12 bytes.
        // Probe before decoding so an ordinary video is never read into RAM.
        let mut header = Vec::with_capacity(12);
        std::fs::File::open(path)
            .and_then(|file| file.take(12).read_to_end(&mut header))
            .map_err(|error| Error::Open(path.to_path_buf(), error))?;
        if tessera_image::detect_format(&header).is_some()
            && let Ok(still) = StillSource::load(path)
        {
            let (w, h) = still.dimensions();
            let count = still.frame_count();
            log::info!("wallpaper: image loaded {path:?} ({w}x{h}, {count} frame(s))");
            return Ok(Self {
                source: SourceKind::Still(still),
                width: w,
                height: h,
                texture: None,
                model: None,
                parallax: None,
            });
        }

        log::debug!("wallpaper: not an image, trying ffmpeg");
        let video = VideoSource::open(path, target_w, target_h, options)?;
        let (w, h) = video.dimensions();
        log::info!("wallpaper: video loaded {path:?} ({w}x{h}, via ffmpeg)");
        Ok(Self {
            source: SourceKind::Video(video),
            width: w,
            height: h,
            texture: None,
            model: None,
            parallax: None,
        })
    }

    /// Load only an image source. Unlike [`Self::from_path`], this does
    /// not fall back to ffmpeg when image decoding fails.
    pub fn from_image_path(path: impl AsRef<Path>) -> Result<Self, Error> {
        let path = path.as_ref();
        check_regular_file(path)?;
        let still = StillSource::load(path)?;
        let (width, height) = still.dimensions();
        log::info!("wallpaper: image loaded {path:?} ({width}x{height})");
        Ok(Self {
            source: SourceKind::Still(still),
            width,
            height,
            texture: None,
            model: None,
            parallax: None,
        })
    }

    /// Load only a video source through ffmpeg.
    pub fn from_video_path(
        path: impl AsRef<Path>,
        target_w: u32,
        target_h: u32,
    ) -> Result<Self, Error> {
        Self::from_video_path_with_options(path, target_w, target_h, VideoOptions::default())
    }

    /// Load only a video source through ffmpeg, invoking `on_worker_start` on
    /// the spawned decode thread.
    pub fn from_video_path_with_options(
        path: impl AsRef<Path>,
        target_w: u32,
        target_h: u32,
        options: VideoOptions<'_>,
    ) -> Result<Self, Error> {
        let path = path.as_ref();
        check_regular_file(path)?;
        let video = VideoSource::open(path, target_w, target_h, options)?;
        let (width, height) = video.dimensions();
        log::info!("wallpaper: video loaded {path:?} ({width}x{height})");
        Ok(Self {
            source: SourceKind::Video(video),
            width,
            height,
            texture: None,
            model: None,
            parallax: None,
        })
    }

    /// Decode a bundled static image without depending on a build-tree path at
    /// runtime. `label` is used only in diagnostics.
    pub fn from_static_image_bytes(bytes: &[u8], label: impl Into<PathBuf>) -> Result<Self, Error> {
        let label = label.into();
        let still = StillSource::load_static_bytes(bytes, &label)?;
        let (w, h) = still.dimensions();
        log::info!("wallpaper: bundled image loaded ({w}x{h})");
        Ok(Self {
            source: SourceKind::Still(still),
            width: w,
            height: h,
            texture: None,
            model: None,
            parallax: None,
        })
    }

    pub fn model_only() -> Self {
        Self {
            source: SourceKind::Still(StillSource::transparent_pixel()),
            width: 1,
            height: 1,
            texture: None,
            model: None,
            parallax: None,
        }
    }

    pub fn from_parallax_layers(
        layers: &[ParallaxLayerSpec],
        options: ParallaxOptions,
    ) -> Result<Self, Error> {
        Ok(Self {
            parallax: Some(PreparedParallax::load(layers, options)?),
            ..Self::model_only()
        })
    }

    pub fn set_model_from_gltf(&mut self, path: impl AsRef<Path>) -> Result<(), Error> {
        let path = path.as_ref();
        check_regular_file(path)?;
        let bytes = std::fs::read(path).map_err(|error| Error::Open(path.to_path_buf(), error))?;
        self.parse_model(&bytes, path.to_path_buf())
    }

    pub fn set_builtin_model(&mut self) -> Result<(), Error> {
        self.parse_model(
            &model::procedural_knot_glb(),
            PathBuf::from("<built-in procedural knot>"),
        )
    }

    fn parse_model(&mut self, bytes: &[u8], label: PathBuf) -> Result<(), Error> {
        let parsed = tessera_scene::ParsedScene::from_glb(bytes)
            .map_err(|error| Error::Gltf(label.clone(), error))?;
        self.model = Some((parsed, label));
        Ok(())
    }

    /// Upload initial pixels without borrowing a surface or recording a frame.
    /// The creating call orders the managed copy before subsequent draws on
    /// the same device. Leave render-thread consumers only an ownership swap.
    pub fn upload_images(
        &mut self,
        device: &optics_gfx::Device,
        mut upload: impl FnMut(
            &optics_gfx::Device,
            u32,
            u32,
            &[u8],
        ) -> Result<optics_gfx::Image, optics_gfx::Error>,
    ) -> Result<(), optics_gfx::Error> {
        if let Some(parallax) = &mut self.parallax {
            return parallax.upload_initial(device, &mut upload);
        }
        if self.texture.as_ref().is_none_or(|t| !t.belongs_to(device)) {
            if let SourceKind::Still(still) = &mut self.source {
                still.ensure_pixels_loaded();
            }
            update_texture(
                &mut self.texture,
                device,
                self.width,
                self.height,
                self.source.poll(Instant::now()),
                upload,
            )?;
            if let SourceKind::Still(still) = &mut self.source {
                still.release_static_pixels();
            }
        }
        Ok(())
    }

    /// Activate device-owned resources. On failure return the media for
    /// off-thread retirement, since it may own a live decoder.
    pub fn activate(
        mut self,
        device: &optics_gfx::Device,
        surface: &optics_gfx::Surface,
    ) -> Result<Wallpaper, Box<(Error, RetiredWallpaper)>> {
        if let Err(error) = self.upload_images(device, upload_bgra) {
            return Err(Box::new((error.into(), self.into_wallpaper(None).retire())));
        }
        let model = match self.model.take() {
            Some((parsed, path)) => match ModelLayer::build(device, surface, parsed, &path) {
                Ok(model) => Some(model),
                Err(error) => return Err(Box::new((error, self.into_wallpaper(None).retire()))),
            },
            None => None,
        };
        Ok(self.into_wallpaper(model))
    }

    fn into_wallpaper(self, model: Option<ModelLayer>) -> Wallpaper {
        let parallax = self.parallax.map(PreparedParallax::activate);
        let (width, height) = parallax
            .as_ref()
            .map_or((self.width, self.height), ParallaxScene::dimensions);
        Wallpaper {
            source: self.source,
            width,
            height,
            texture: self.texture,
            model,
            parallax,
            paused: false,
            reduced_motion: false,
        }
    }
}

impl Wallpaper {
    pub fn from_image_path(path: impl AsRef<Path>) -> Result<Self, Error> {
        Ok(PreparedWallpaper::from_image_path(path)?.into_wallpaper(None))
    }

    pub fn from_static_image_bytes(bytes: &[u8], label: impl Into<PathBuf>) -> Result<Self, Error> {
        Ok(PreparedWallpaper::from_static_image_bytes(bytes, label)?.into_wallpaper(None))
    }

    /// Release device-owned resources here and return media for worker cleanup.
    pub fn retire(self) -> RetiredWallpaper {
        RetiredWallpaper {
            _source: self.source,
            _parallax: self.parallax.map_or_else(Vec::new, ParallaxScene::retire),
        }
    }

    pub fn has_model(&self) -> bool {
        self.model.is_some()
    }

    /// Whether the 3D model layer is currently animating (i.e. present and
    /// neither paused nor frozen by reduced motion).
    pub fn has_active_model(&self) -> bool {
        self.model.is_some() && !self.paused && !self.reduced_motion
    }

    pub fn has_parallax(&self) -> bool {
        self.parallax.is_some()
    }

    /// Update parallax motion parameters and per-layer depths in-place without
    /// re-decoding images or re-uploading GPU textures.
    pub fn update_parallax_tuning(&mut self, options: ParallaxOptions, depths: &[f32]) -> bool {
        self.parallax
            .as_mut()
            .is_some_and(|parallax| parallax.update_tuning(options, depths))
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    pub fn is_video(&self) -> bool {
        matches!(self.source, SourceKind::Video(_))
    }

    pub fn is_static_image(&self) -> bool {
        self.model.is_none()
            && self.parallax.is_none()
            && matches!(&self.source, SourceKind::Still(source) if source.frame_count() == 1)
    }

    /// Whether an exposed-wallpaper pointer sample currently drives the
    /// parallax target. Callers use this to avoid taking a cursor-plane-only
    /// presentation path when the wallpaper itself must redraw.
    pub fn parallax_pointer_active(&self) -> bool {
        self.parallax
            .as_ref()
            .is_some_and(ParallaxScene::pointer_active)
    }

    /// Update the parallax target from a logical-output pointer sample.
    /// `None` means the pointer is over a client/chrome surface or outside the
    /// output; the last target is retained and any existing transition can
    /// settle normally.
    pub fn set_pointer_position(&mut self, position: Option<(f32, f32)>, viewport: (f32, f32)) {
        if let Some(parallax) = self.parallax.as_mut() {
            parallax.set_pointer(position, viewport);
        }
    }

    /// Apply the desktop-wide accessibility motion policy.
    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.reduced_motion = reduced;
        if let Some(parallax) = self.parallax.as_mut() {
            parallax.set_reduced_motion(reduced);
        }
        if let SourceKind::Video(video) = &mut self.source {
            video.set_reduced_motion(reduced);
        }
        if let Some(model) = self.model.as_mut() {
            model.set_paused(self.paused || self.reduced_motion);
        }
    }

    /// Pause or resume animated wallpaper decoding and motion (e.g. while
    /// locked, occluded by a fullscreen surface, or conserving battery power).
    pub fn set_paused(&mut self, paused: bool) {
        if self.paused == paused {
            return;
        }
        self.paused = paused;
        if let Some(parallax) = self.parallax.as_mut() {
            parallax.set_paused(paused);
        }
        match &mut self.source {
            SourceKind::Still(still) => still.set_paused(paused),
            SourceKind::Video(video) => video.set_paused(paused),
        }
        if let Some(model) = self.model.as_mut() {
            model.set_paused(self.paused || self.reduced_motion);
        }
    }

    /// Delay after which the wallpaper's visible frame changes, if the
    /// source animates (video or multi-frame image). `None` for single-frame
    /// sources; the 3D model layer is paced by the caller's animation tick
    /// and does not count here.
    pub fn next_frame_in(&self) -> Option<Duration> {
        if let Some(parallax) = self.parallax.as_ref() {
            return parallax.next_frame_in();
        }
        match &self.source {
            SourceKind::Still(s) => s.next_frame_in(),
            SourceKind::Video(v) => v.next_frame_in(),
        }
    }

    /// Draw the optional 3D model into its own depth-tested pass. The caller
    /// must end any canvas pass first and may begin another canvas pass with
    /// load semantics afterward.
    pub fn draw_model(&mut self, device: &optics_gfx::Device, frame: &mut optics_gfx::Frame<'_>) {
        self.draw_model_into(device, frame, None);
    }

    /// Draw the optional 3D model into a sampleable offscreen color target.
    /// The target's existing 2D background is loaded and preserved.
    pub fn draw_model_to(
        &mut self,
        device: &optics_gfx::Device,
        frame: &mut optics_gfx::Frame<'_>,
        target: &optics_gfx::Image,
    ) {
        self.draw_model_into(device, frame, Some(target));
    }

    fn draw_model_into(
        &mut self,
        device: &optics_gfx::Device,
        frame: &mut optics_gfx::Frame<'_>,
        target: Option<&optics_gfx::Image>,
    ) {
        let Some(model) = self.model.as_mut() else {
            return;
        };
        if let Err(error) = model.draw(device, frame, target) {
            log::warn!("wallpaper: disabling 3D model after render failure: {error}");
            self.model = None;
        }
    }

    /// Decoded source dimensions (not the destination size passed to
    /// `draw`).
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Composite the wallpaper into `canvas` at `(0, 0)` scaled to
    /// `(dst_w, dst_h)`. Call once per frame, before any client surfaces
    /// are drawn. For animated/video sources the per-source pacing is
    /// advanced here using wall-clock time.
    pub fn draw(
        &mut self,
        device: &optics_gfx::Device,
        canvas: &optics_gfx::CanvasCommands<'_>,
        dst_w: f32,
        dst_h: f32,
    ) {
        self.draw_fitted(device, canvas, dst_w, dst_h, false);
    }

    /// Composite the wallpaper with centered cover scaling. This preserves
    /// source aspect ratio and crops overflow instead of stretching artwork.
    pub fn draw_cover(
        &mut self,
        device: &optics_gfx::Device,
        canvas: &optics_gfx::CanvasCommands<'_>,
        dst_w: f32,
        dst_h: f32,
    ) {
        self.draw_fitted(device, canvas, dst_w, dst_h, true);
    }

    /// Reuse the current 2D frame in a small rounded viewport. This does
    /// not poll the decoder, advance parallax or submit a second model pass.
    /// When no 2D frame exists, leave the caller's fallback visible.
    pub fn draw_cover_preview(
        &self,
        canvas: &optics_gfx::CanvasCommands<'_>,
        bounds: (f32, f32, f32, f32),
        radius: f32,
        opacity: f32,
    ) {
        let Some(texture) = &self.texture else { return };
        let (_, _, w, h) = bounds;
        let src = cover_uv((self.width as f32, self.height as f32), (w, h));
        canvas.draw_image_with(
            &texture.image,
            bounds,
            &optics_gfx::ImageDrawOpts {
                src: Some(src),
                clip: Some(bounds),
                clip_radii: optics_gfx::CornerRadii::uniform(radius),
                opacity,
                ..Default::default()
            },
        );
    }

    fn draw_fitted(
        &mut self,
        device: &optics_gfx::Device,
        canvas: &optics_gfx::CanvasCommands<'_>,
        dst_w: f32,
        dst_h: f32,
        cover: bool,
    ) {
        if let Some(parallax) = self.parallax.as_mut() {
            parallax.draw(device, canvas, dst_w, dst_h);
            return;
        }
        if let Err(error) = self.poll_and_upload(device) {
            log::warn!("wallpaper: upload failed: {error}");
        }

        if let Some(texture) = &self.texture {
            let img = &texture.image;
            canvas.draw_image_with(
                img,
                (0.0, 0.0, dst_w, dst_h),
                &optics_gfx::ImageDrawOpts {
                    src: cover
                        .then(|| cover_uv((self.width as f32, self.height as f32), (dst_w, dst_h))),
                    opaque_only: cover && texture.opaque,
                    ..Default::default()
                },
            );
        }
    }
    fn poll_and_upload(&mut self, device: &optics_gfx::Device) -> Result<(), optics_gfx::Error> {
        let needs_reload = self.texture.as_ref().is_none_or(|t| !t.belongs_to(device));
        if needs_reload && let SourceKind::Still(still) = &mut self.source {
            still.ensure_pixels_loaded();
        }
        let result = update_texture(
            &mut self.texture,
            device,
            self.width,
            self.height,
            self.source.poll(Instant::now()),
            upload_bgra,
        );
        if result.is_ok()
            && let SourceKind::Still(still) = &mut self.source
        {
            still.release_static_pixels();
        }
        result
    }
}

/// Crop in texture space so the destination stays exactly on viewport
/// edges even when the cover crop falls between pixels. The desktop and
/// rounded rail preview can both use the image pipeline.
fn cover_uv(source: (f32, f32), destination: (f32, f32)) -> (f32, f32, f32, f32) {
    let ratio =
        (destination.0.max(1.0) * source.1.max(1.0)) / (destination.1.max(1.0) * source.0.max(1.0));
    let w = ratio.min(1.0);
    let h = ratio.recip().min(1.0);
    ((1.0 - w) * 0.5, (1.0 - h) * 0.5, w, h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_pixels_cross_the_worker_boundary_once_per_device() {
        let device = std::sync::Arc::new(optics_gfx::Device::new(true, &[], &[], 2).unwrap());
        let worker_device = device.clone();
        let mut prepared = std::thread::spawn(move || {
            let mut source = PreparedWallpaper::model_only();
            source.upload_images(&worker_device, upload_bgra).unwrap();
            source
        })
        .join()
        .unwrap();
        let original = prepared.texture.as_ref().unwrap().image.as_raw();
        prepared
            .upload_images(&device, |_, _, _, _| panic!("duplicate upload"))
            .unwrap();
        let surface = optics_gfx::Surface::offscreen(&device, 8, 8).unwrap();
        let mut active = prepared
            .activate(&device, &surface)
            .unwrap_or_else(|_| panic!("activation failed"));
        active.poll_and_upload(&device).unwrap();
        assert_eq!(active.texture.as_ref().unwrap().image.as_raw(), original);

        let other = optics_gfx::Device::new(true, &[], &[], 2).unwrap();
        active.poll_and_upload(&other).unwrap();
        assert!(active.texture.as_ref().unwrap().belongs_to(&other));
    }

    #[test]
    fn missing_path_fails_before_video_fallback() {
        let path = std::env::temp_dir().join(format!(
            "tessera-wallpaper-missing-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let result = PreparedWallpaper::from_path(&path, 1920, 1080);
        assert!(matches!(result, Err(Error::Open(failed, _)) if failed == path));
    }

    #[test]
    fn cover_uv_crops_only_the_longer_axis_and_keeps_the_center() {
        let square = (1000.0, 1000.0);
        assert_eq!(cover_uv(square, square), (0.0, 0.0, 1.0, 1.0));
        assert_eq!(
            cover_uv((1600.0, 900.0), square),
            (0.21875, 0.0, 0.5625, 1.0)
        );
        assert_eq!(
            cover_uv((900.0, 1600.0), square),
            (0.0, 0.21875, 1.0, 0.5625)
        );
    }
}
