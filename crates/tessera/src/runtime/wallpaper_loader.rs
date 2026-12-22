use super::{
    CompositorRuntime, DEFAULT_WALLPAPER, capture::signal_completion,
    config::configured_asset_path, sched, wallpaper,
};
use std::{
    os::fd::OwnedFd,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use tessera_config::{WallpaperConfig, WallpaperMode};
use tessera_platform::Backend;
use wallpaper::{PreparedWallpaper, RetiredWallpaper, VideoOptions};

fn wallpaper_trace_target() -> &'static str {
    if log::log_enabled!(target: "tessera::wallpaper", log::Level::Trace) {
        "tessera::wallpaper"
    } else {
        super::gpu_timing::CPU_TARGET
    }
}

pub(super) const WALLPAPER_REQUEST_TIMEOUT: Duration = Duration::from_secs(25);

pub(super) struct WallpaperControlRequest {
    pub path: PathBuf,
    pub reply: super::frame_mailbox::MutationReply<()>,
}

enum Source {
    Configured {
        config: WallpaperConfig,
        path: Option<PathBuf>,
    },
    Ipc(WallpaperControlRequest),
}

struct Load {
    source: Source,
    size: (u32, u32),
}

impl Load {
    fn finish(self, result: Result<(), String>) {
        match self.source {
            Source::Ipc(request) => {
                request.reply.send(result);
            }
            Source::Configured { .. } => {
                if let Err(error) = result {
                    log::warn!("wallpaper: {error}");
                }
            }
        }
    }

    fn rejection(&self, locked: bool) -> Option<&'static str> {
        match &self.source {
            Source::Ipc(request) if request.reply.expired() => {
                Some("wallpaper operation timed out")
            }
            Source::Ipc(_) if locked => Some("session is locked or inactive"),
            _ => None,
        }
    }
}

enum Work {
    Load(Load, Arc<AtomicBool>),
    Retire(RetiredWallpaper),
    Discard(PreparedWallpaper),
    Stop,
}

struct Completion {
    load: Load,
    result: Result<(PreparedWallpaper, String), wallpaper::Error>,
}

const WALLPAPER_QUEUE_CAPACITY: usize = 16;

/// The frame loop owns the latest pending request. Only one load can be
/// in flight and superseded results never enter the scene.
pub(super) struct WallpaperLoader {
    jobs: mpsc::SyncSender<Work>,
    completions: mpsc::Receiver<Completion>,
    pending: Option<Load>,
    in_flight: Option<Arc<AtomicBool>>,
    worker: Option<JoinHandle<()>>,
}

impl WallpaperLoader {
    pub(super) fn spawn(
        wake: Arc<OwnedFd>,
        device: Arc<optics_gfx::Device>,
    ) -> std::io::Result<Self> {
        Self::spawn_with(wake, move |load, cancelled| {
            let (mut prepared, label) = prepare(load, cancelled)?;
            if cancelled.load(Ordering::Relaxed) {
                return Err(wallpaper::Error::Cancelled);
            }
            let trace_start =
                log::log_enabled!(target: wallpaper_trace_target(), log::Level::Trace)
                    .then(tessera_wayland::monotonic_ns);
            let mut managed = 0usize;
            let result = prepared.upload_images(&device, |device, width, height, pixels| {
                // Upload desktop wallpapers into device-local optimal-tiled
                // storage (`VK_IMAGE_TILING_OPTIMAL`). Fully opaque images use
                // `Bgra8Srgb` so the sampler decodes sRGB->linear in hardware;
                // translucent images (e.g. parallax layers or transparent PNGs)
                // stay `Bgra8Unorm` so premultiplied sRGB decodes accurately.
                managed += 1;
                let format = if pixels.chunks_exact(4).all(|px| px[3] == 255) {
                    optics_gfx::Format::Bgra8Srgb
                } else {
                    optics_gfx::Format::Bgra8Unorm
                };
                optics_gfx::Image::from_bytes(device, width, height, format, pixels)
            });
            if let Some(start_ns) = trace_start {
                let end_ns = tessera_wayland::monotonic_ns();
                let transport = if managed > 0 { "managed" } else { "none" };
                log::trace!(target: wallpaper_trace_target(),
                    "stage=wallpaper_upload start_ns={start_ns} end_ns={end_ns} thread=worker transport={transport} imported=0 managed={managed} success={}", result.is_ok());
            }
            result?;
            Ok((prepared, label))
        })
    }

    fn spawn_with(
        wake: Arc<OwnedFd>,
        prepare: impl Fn(&Load, &AtomicBool) -> Result<(PreparedWallpaper, String), wallpaper::Error>
        + Send
        + 'static,
    ) -> std::io::Result<Self> {
        let (jobs, requests) = mpsc::sync_channel(WALLPAPER_QUEUE_CAPACITY);
        let (completed, completions) = mpsc::sync_channel(WALLPAPER_QUEUE_CAPACITY);
        let worker = std::thread::Builder::new()
            .name("tessera-wallpaper".into())
            .spawn(move || {
                sched::mark_background();
                while let Ok(work) = requests.recv() {
                    match work {
                        Work::Load(load, cancelled) => {
                            let start = Instant::now();
                            let result = prepare(&load, &cancelled);
                            log::debug!("wallpaper: preparation took {:?}", start.elapsed());
                            if completed.send(Completion { load, result }).is_err() {
                                return;
                            }
                            signal_completion(&wake);
                        }
                        Work::Retire(media) => drop(media),
                        Work::Discard(media) => drop(media),
                        Work::Stop => return,
                    }
                }
            })?;
        Ok(Self {
            jobs,
            completions,
            pending: None,
            in_flight: None,
            worker: Some(worker),
        })
    }

    pub(super) fn configure(
        &mut self,
        config: Option<&tessera_config::Config>,
        path: Option<&std::path::Path>,
        size: (u32, u32),
    ) {
        self.queue(Load {
            source: Source::Configured {
                config: config
                    .map_or_else(WallpaperConfig::default, |config| config.wallpaper.clone()),
                path: path.map(std::path::Path::to_path_buf),
            },
            size,
        });
    }

    fn queue(&mut self, load: Load) {
        if let Some(cancelled) = &self.in_flight {
            cancelled.store(true, Ordering::Relaxed);
        }
        if let Some(previous) = self.pending.replace(load)
            && matches!(&previous.source, Source::Ipc(_))
        {
            previous.finish(Err("wallpaper request superseded".into()));
        }
    }

    pub(super) fn start(&mut self, locked: bool) {
        if self.in_flight.is_some() {
            return;
        }
        if let Some(load) = self.pending.take() {
            if let Some(reason) = load.rejection(locked) {
                load.finish(Err(reason.into()));
                return;
            }
            let cancelled = Arc::new(AtomicBool::new(false));
            match self.jobs.send(Work::Load(load, Arc::clone(&cancelled))) {
                Ok(()) => self.in_flight = Some(cancelled),
                Err(error) => {
                    if let Work::Load(load, _) = error.0 {
                        load.finish(Err("wallpaper worker stopped".into()));
                    }
                }
            }
        }
    }
}

impl Drop for WallpaperLoader {
    fn drop(&mut self) {
        if let Some(cancelled) = &self.in_flight {
            cancelled.store(true, Ordering::Relaxed);
        }
        let _ = self.jobs.send(Work::Stop);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl CompositorRuntime<'_> {
    pub(super) fn advance_wallpaper(&mut self) {
        let locked = self.server.session_locked() || !self.host.is_active();
        for index in 0.. {
            let Some(request) = self.ingress.wallpaper_control_rx.take(index) else {
                break;
            };
            let load = Load {
                source: Source::Ipc(request),
                size: self.host.physical_size(),
            };
            if let Some(reason) = load.rejection(locked) {
                load.finish(Err(reason.into()));
            } else {
                self.wallpaper_loader.queue(load);
            }
        }

        match self.wallpaper_loader.completions.try_recv() {
            Ok(completion) => {
                self.wallpaper_loader.in_flight = None;
                self.finish_wallpaper(completion, locked);
            }
            Err(mpsc::TryRecvError::Disconnected) => self.wallpaper_loader.in_flight = None,
            Err(mpsc::TryRecvError::Empty) => {}
        }
        self.wallpaper_loader.start(locked);

        // Suspend animated wallpaper decoding and motion while locked,
        // occluded by a fullscreen surface, or conserving battery/power-saver
        // energy. Static wallpapers are unaffected.
        if let Some(wallpaper) = self.wallpaper.as_mut() {
            let pause_on_battery = self
                .config
                .as_ref()
                .is_none_or(|config| config.wallpaper.pause_on_battery);
            let power = self.probes.system_status.power;
            let power_paused = power.power_saver || (power.on_battery && pause_on_battery);
            let paused = locked || self.space_use.client_owns_output() || power_paused;
            wallpaper.set_paused(paused);
        }
    }

    fn finish_wallpaper(&mut self, completion: Completion, locked: bool) {
        let Completion { load, result } = completion;
        let rejection = load.rejection(locked).or_else(|| {
            self.wallpaper_loader
                .pending
                .as_ref()
                .map(|_| "wallpaper request superseded")
        });
        if let Some(reason) = rejection {
            if let Ok((prepared, _)) = result {
                let _ = self.wallpaper_loader.jobs.send(Work::Discard(prepared));
            }
            if matches!(&load.source, Source::Ipc(_)) {
                load.finish(Err(reason.into()));
            }
            return;
        }

        let activation = Instant::now();
        let trace_start = log::log_enabled!(target: wallpaper_trace_target(), log::Level::Trace)
            .then(tessera_wayland::monotonic_ns);
        let result = result
            .map_err(|error| error.to_string())
            .and_then(
                |(prepared, label)| match prepared.activate(self.device, self.surface) {
                    Ok(mut wallpaper) => {
                        if let Source::Ipc(request) = &load.source
                            && !request.reply.admit()
                        {
                            let _ = self
                                .wallpaper_loader
                                .jobs
                                .send(Work::Retire(wallpaper.retire()));
                            return Err("wallpaper request admission expired".into());
                        }
                        wallpaper.set_reduced_motion(
                            self.config
                                .as_ref()
                                .is_some_and(|config| config.ui.reduced_motion),
                        );
                        if let Some(old) = self.wallpaper.replace(wallpaper) {
                            let _ = self.wallpaper_loader.jobs.send(Work::Retire(old.retire()));
                        }
                        self.damage.startup_backdrop = None;
                        self.damage.force_full_redraw = true;
                        log::info!("wallpaper: installed ({label})");
                        Ok(label)
                    }
                    Err(failure) => {
                        let (error, retired) = *failure;
                        let _ = self.wallpaper_loader.jobs.send(Work::Retire(retired));
                        Err(error.to_string())
                    }
                },
            );
        if let Some(start_ns) = trace_start {
            let end_ns = tessera_wayland::monotonic_ns();
            let source = serde_json::to_string(&result.as_ref().ok()).unwrap_or_default();
            log::trace!(target: wallpaper_trace_target(),
                "stage=wallpaper_activate start_ns={start_ns} end_ns={end_ns} installed={} source={source}", result.is_ok());
        }
        log::debug!("wallpaper: activation took {:?}", activation.elapsed());
        load.finish(result.map(|_| ()));
    }
}

fn prepare(
    load: &Load,
    cancelled: &AtomicBool,
) -> Result<(PreparedWallpaper, String), wallpaper::Error> {
    if cancelled.load(Ordering::Relaxed) {
        return Err(wallpaper::Error::Cancelled);
    }
    let (width, height) = load.size;
    let options = VideoOptions {
        on_worker_start: Some(sched::mark_frame_feeder),
        cancelled: Some(cancelled),
    };
    let auto = |path: &std::path::Path| {
        PreparedWallpaper::from_path_with_video_options(path, width, height, options)
    };
    let (config, path) = match &load.source {
        Source::Ipc(request) => {
            return Ok((auto(&request.path)?, request.path.display().to_string()));
        }
        Source::Configured { config, path } => (config, path.as_deref()),
    };

    let source = super::config::nonempty_env("TESSERA_WALLPAPER");
    let model = super::config::nonempty_env("TESSERA_WALLPAPER_MODEL");
    if let Some(source) = source.as_deref() {
        let path = std::path::Path::new(source);
        let mut prepared = if is_glb(path) {
            let mut prepared = PreparedWallpaper::model_only();
            prepared.set_model_from_gltf(path)?;
            prepared
        } else {
            auto(path)?
        };
        if !is_glb(path)
            && let Some(model) = model.as_deref()
        {
            attach_model(&mut prepared, model, None)?;
        }
        return Ok((prepared, format!("environment source {source}")));
    }

    let configured_path = |value| configured_asset_path(path, value);
    let mut prepared = match config.mode {
        WallpaperMode::Image => match config.source.as_deref() {
            Some(source) => PreparedWallpaper::from_image_path(configured_path(source))?,
            None => PreparedWallpaper::from_static_image_bytes(
                DEFAULT_WALLPAPER,
                "bundled procedural-generation.png",
            )?,
        },
        WallpaperMode::Video => {
            let source = config.source.as_deref().ok_or_else(|| {
                wallpaper::Error::Open(
                    std::path::PathBuf::new(),
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "video wallpaper missing source path",
                    ),
                )
            })?;
            PreparedWallpaper::from_video_path_with_options(
                configured_path(source),
                width,
                height,
                options,
            )?
        }
        WallpaperMode::ThreeD => {
            let mut prepared = match config.background.as_deref() {
                Some(background) => auto(&configured_path(background))?,
                None => PreparedWallpaper::model_only(),
            };
            if model.is_none() {
                let source = config.source.as_deref().ok_or_else(|| {
                    wallpaper::Error::Open(
                        std::path::PathBuf::new(),
                        std::io::Error::new(
                            std::io::ErrorKind::InvalidInput,
                            "3D wallpaper missing model source path",
                        ),
                    )
                })?;
                attach_model(&mut prepared, source, path)?;
            }
            prepared
        }
        WallpaperMode::Parallax => {
            let layers: Vec<_> = config
                .layers
                .iter()
                .map(|layer| {
                    wallpaper::ParallaxLayerSpec::new(configured_path(&layer.path), layer.depth)
                })
                .collect();
            PreparedWallpaper::from_parallax_layers(
                &layers,
                wallpaper::ParallaxOptions {
                    max_shift: config.max_shift,
                    transition: Duration::from_millis(config.transition_ms.into()),
                },
            )?
        }
    };
    if let Some(model) = model.as_deref() {
        if config.mode == WallpaperMode::Parallax {
            log::warn!("wallpaper: TESSERA_WALLPAPER_MODEL ignored for explicit parallax mode");
        } else {
            attach_model(&mut prepared, model, None)?;
        }
    }
    Ok((
        prepared,
        config
            .source
            .clone()
            .unwrap_or_else(|| format!("{:?}", config.mode)),
    ))
}

fn attach_model(
    prepared: &mut PreparedWallpaper,
    model: &str,
    config_path: Option<&std::path::Path>,
) -> Result<(), wallpaper::Error> {
    if model == "builtin" {
        prepared.set_builtin_model()
    } else {
        let path = match config_path {
            Some(path) => configured_asset_path(Some(path), model),
            None => PathBuf::from(model),
        };
        prepared.set_model_from_gltf(path)
    }
}

pub(super) fn is_glb(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("glb"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::{AsRawFd, FromRawFd};

    fn loader() -> (WallpaperLoader, Arc<OwnedFd>) {
        let raw = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
        assert!(raw >= 0);
        let wake = Arc::new(unsafe { OwnedFd::from_raw_fd(raw) });
        (
            WallpaperLoader::spawn_with(Arc::clone(&wake), prepare).unwrap(),
            wake,
        )
    }

    fn ipc_load(deadline: Instant) -> (Load, super::super::frame_mailbox::MutationReceipt<()>) {
        let (reply, receipt) = super::super::frame_mailbox::mutation_receipt(deadline);
        (
            Load {
                source: Source::Ipc(WallpaperControlRequest {
                    path: PathBuf::new(),
                    reply,
                }),
                size: (320, 180),
            },
            receipt,
        )
    }

    #[test]
    fn prepared_wallpaper_wakes_an_idle_loop_without_a_gpu() {
        let (mut loader, wake) = loader();
        loader.configure(None, None, (320, 180));
        loader.start(false);

        let mut poll = libc::pollfd {
            fd: wake.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        assert_eq!(unsafe { libc::poll(&mut poll, 1, 5_000) }, 1);
        assert!(loader.completions.try_recv().unwrap().result.is_ok());
    }

    #[test]
    fn pending_requests_coalesce_and_cancel_the_current_decoder_wait() {
        let (mut loader, _) = loader();
        let cancelled = Arc::new(AtomicBool::new(false));
        loader.in_flight = Some(Arc::clone(&cancelled));
        let deadline = Instant::now() + Duration::from_secs(1);
        let (first, receipt) = ipc_load(deadline);
        loader.queue(first);
        loader.queue(ipc_load(deadline).0);

        assert!(cancelled.load(Ordering::Relaxed));
        assert_eq!(
            receipt.wait("wallpaper"),
            Err("wallpaper request superseded".into())
        );
        assert!(loader.pending.is_some());
    }

    #[test]
    fn expired_or_locked_ipc_requests_never_start_loading() {
        let (mut loader, _) = loader();
        for (deadline, locked, message) in [
            (Instant::now(), false, "wallpaper operation timed out"),
            (
                Instant::now() + Duration::from_secs(1),
                true,
                "session is locked or inactive",
            ),
        ] {
            let (load, receipt) = ipc_load(deadline);
            loader.queue(load);
            loader.start(locked);
            assert!(loader.in_flight.is_none());
            assert_eq!(receipt.wait("wallpaper"), Err(message.into()));
        }
    }
}
