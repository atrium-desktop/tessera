//! Video wallpaper source backed by an external `ffmpeg` child process.
//!
//! `ffmpeg` decodes the source, loops seamlessly via `-stream_loop -1`, scales
//! with aspect-preserving cover crop via `-vf fps=...,scale=...,crop=...`, and
//! writes raw tightly-packed BGRA8 frames to stdout (one `width * height * 4`
//! byte frame per source tick). We spawn it once at load and pull the first
//! frame synchronously so callers always have valid pixels on return from
//! `open`.
//!
//! A background reader thread keeps the most recently decoded frame in a
//! shared slot and recycles previous frame buffers so steady-state playback
//! performs zero per-frame heap allocations. The compositor's main thread reads
//! the slot non-blocking on each `poll`. `Drop` flips a shutdown flag, kills
//! the active `ffmpeg` child immediately so `read` unblocks in microseconds,
//! and joins the reader thread so the child is always reaped cleanly.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use super::{Error, Source, VideoOptions};

/// Target frames-per-second fed to `ffmpeg`'s `-vf fps=`. Lowering this
/// saves CPU and memory bandwidth at the cost of smoothness; 24 fps
/// matches cinema and is well below typical display refresh rates.
const VIDEO_FPS: u32 = 24;
const VIDEO_FRAME_INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / VIDEO_FPS as u64);

/// Maximum decoded dimension along either axis for video wallpapers. Capping
/// decode at 2560 px keeps raw pipe bandwidth and CPU scaling bounded on
/// 4K/5K/8K displays while the GPU scales smoothly to the output surface.
const MAX_VIDEO_DIM: u32 = 2560;

/// Compute aspect-preserving, even-aligned decode dimensions bounded by
/// [`MAX_VIDEO_DIM`].
pub(super) fn capped_video_dimensions(target_w: u32, target_h: u32) -> (u32, u32) {
    let max_side = target_w.max(target_h);
    let (w, h) = if max_side > MAX_VIDEO_DIM {
        let scale = MAX_VIDEO_DIM as f64 / max_side as f64;
        (
            ((target_w as f64 * scale).round() as u32).max(2),
            ((target_h as f64 * scale).round() as u32).max(2),
        )
    } else {
        (target_w, target_h)
    };
    // Ensure even dimensions when >= 2 for YUV/hardware decoders.
    let even = |v: u32| if v >= 2 { v & !1 } else { v };
    (even(w), even(h))
}

/// How long `open` waits for the first frame before declaring ffmpeg
/// unusable for this source. High-resolution (e.g. 8K) videos may need a few
/// seconds to probe, decode, and scale the initial frame on slower CPUs.
const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(10);

/// Idle poll interval while waiting for the first frame.
const FIRST_FRAME_POLL: Duration = Duration::from_millis(20);

/// Shared state between the reader thread and the consumer.
struct Slot {
    /// Most recently decoded frame, or `None` until the first arrives.
    pixels: Option<Vec<u8>>,
    /// Recycled frame buffer returned by the consumer to avoid per-frame
    /// multi-megabyte allocations on the reader thread.
    recycled: Option<Vec<u8>>,
    /// Bumped on every successful publish so consumers can detect
    /// "new since last I looked" without comparing bytes.
    seq: u64,
}

pub(super) struct VideoSource {
    width: u32,
    height: u32,
    slot: Arc<Mutex<Slot>>,
    shutdown: Arc<AtomicBool>,
    suspended: Arc<AtomicBool>,
    active_child: Arc<Mutex<Option<Child>>>,
    /// Background decode reader thread; joined cleanly on `Drop`.
    reader: Option<thread::JoinHandle<()>>,
    /// Local copy of the most recently observed frame; updated in `poll`.
    current: Vec<u8>,
    /// `Slot::seq` value already copied into `current`.
    last_seen_seq: u64,
    /// Bumped each time `current` is refreshed.
    r#gen: u64,
    /// Next wall-clock assessment when no decoded frame is already waiting.
    /// Unrelated compositor redraws do not move this deadline.
    next_poll_at: Instant,
    /// Accessibility reduced-motion mode freezes playback on the current frame.
    reduced_motion: bool,
    /// External pause (session lock, fullscreen occlusion, power saving).
    paused: bool,
}

impl VideoSource {
    /// Spawn ffmpeg pointing at `path`, scaled to `target_w`×`target_h`,
    /// and block until the first frame lands in the slot.
    pub(super) fn open(
        path: &Path,
        target_w: u32,
        target_h: u32,
        options: VideoOptions<'_>,
    ) -> Result<Self, Error> {
        if target_w == 0 || target_h == 0 {
            return Err(Error::UnsupportedFormat(path.to_path_buf(), None));
        }
        let (target_w, target_h) = capped_video_dimensions(target_w, target_h);
        if options
            .cancelled
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
        {
            return Err(Error::Cancelled);
        }
        let slot = Arc::new(Mutex::new(Slot {
            pixels: None,
            recycled: None,
            seq: 0,
        }));
        let shutdown = Arc::new(AtomicBool::new(false));
        let suspended = Arc::new(AtomicBool::new(false));
        let active_child: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));

        let on_worker_start = options.on_worker_start;
        let reader = thread::Builder::new()
            .name("tessera-wallpaper-video".into())
            .spawn({
                let path = path.to_path_buf();
                let slot = slot.clone();
                let shutdown = shutdown.clone();
                let suspended = suspended.clone();
                let active_child = active_child.clone();
                move || {
                    if let Some(init) = on_worker_start {
                        init();
                    }
                    reader_loop(
                        path,
                        target_w,
                        target_h,
                        slot,
                        shutdown,
                        suspended,
                        active_child,
                    )
                }
            })
            .map_err(Error::FfmpegSpawn)?;

        // Wait for the first frame so callers have valid pixels on return.
        let deadline = Instant::now() + FIRST_FRAME_TIMEOUT;
        let (current, last_seen_seq) = loop {
            {
                let mut s = slot.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(pixels) = s.pixels.take() {
                    break (pixels, s.seq);
                }
            }
            let cancelled = options
                .cancelled
                .is_some_and(|flag| flag.load(Ordering::Relaxed));
            if cancelled || Instant::now() >= deadline {
                shutdown.store(true, Ordering::Release);
                if let Some(ref mut child) = *active_child.lock().unwrap_or_else(|e| e.into_inner())
                {
                    let _ = child.kill();
                }
                let _ = reader.join();
                return Err(if cancelled {
                    Error::Cancelled
                } else {
                    Error::FfmpegEmpty(path.to_path_buf())
                });
            }
            thread::sleep(FIRST_FRAME_POLL);
        };

        Ok(VideoSource {
            width: target_w,
            height: target_h,
            slot,
            shutdown,
            suspended,
            active_child,
            reader: Some(reader),
            current,
            last_seen_seq,
            r#gen: 1,
            next_poll_at: Instant::now(),
            reduced_motion: false,
            paused: false,
        })
    }

    pub(super) fn set_reduced_motion(&mut self, reduced: bool) {
        if self.reduced_motion != reduced {
            self.reduced_motion = reduced;
            self.sync_decoder_suspend();
        }
    }

    pub(super) fn set_paused(&mut self, paused: bool) {
        if self.paused != paused {
            self.paused = paused;
            self.sync_decoder_suspend();
        }
    }

    fn is_suspended(&self) -> bool {
        self.paused || self.reduced_motion
    }

    fn sync_decoder_suspend(&mut self) {
        let should_suspend = self.is_suspended();
        let prev = self.suspended.swap(should_suspend, Ordering::AcqRel);
        if prev == should_suspend {
            return;
        }
        if !should_suspend {
            self.next_poll_at = Instant::now();
        }
        let guard = self.active_child.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ref child) = *guard {
            let signal = if should_suspend {
                libc::SIGSTOP
            } else {
                libc::SIGCONT
            };
            // SAFETY: `child.id()` is the live child process spawned by this
            // `VideoSource`, guarded by `active_child` until reaped.
            unsafe {
                libc::kill(child.id() as libc::pid_t, signal);
            }
        }
    }
}

impl Drop for VideoSource {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        // Kill the active ffmpeg child while stdout is still held by the
        // reader thread so read() returns EOF immediately without pipe spam
        // and the reader reaps the child before join() returns.
        if let Some(ref mut child) = *self.active_child.lock().unwrap_or_else(|e| e.into_inner()) {
            let _ = child.kill();
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

fn reader_loop(
    path: PathBuf,
    w: u32,
    h: u32,
    slot: Arc<Mutex<Slot>>,
    shutdown: Arc<AtomicBool>,
    suspended: Arc<AtomicBool>,
    active_child: Arc<Mutex<Option<Child>>>,
) {
    let frame_size = (w as usize) * (h as usize) * 4;
    let mut buf = vec![0u8; frame_size];

    while !shutdown.load(Ordering::Acquire) {
        while suspended.load(Ordering::Acquire) {
            if shutdown.load(Ordering::Acquire) {
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
        let mut child = match spawn_ffmpeg(&path, w, h) {
            Ok(c) => c,
            Err(e) => {
                log::error!("wallpaper: ffmpeg spawn failed: {e}");
                // Avoid a tight respawn loop if ffmpeg is missing or
                // permanently rejecting this input, while remaining responsive
                // to shutdown.
                for _ in 0..20 {
                    if shutdown.load(Ordering::Acquire) {
                        return;
                    }
                    thread::sleep(Duration::from_millis(100));
                }
                continue;
            }
        };
        let Some(mut stdout) = child.stdout.take() else {
            log::warn!("wallpaper: video decoder child missing piped stdout");
            let _ = child.kill();
            let _ = child.wait();
            return;
        };
        {
            let mut guard = active_child.lock().unwrap_or_else(|e| e.into_inner());
            if shutdown.load(Ordering::Acquire) {
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
            if suspended.load(Ordering::Acquire) {
                // SAFETY: `child.id()` is the live child we just spawned.
                unsafe {
                    libc::kill(child.id() as libc::pid_t, libc::SIGSTOP);
                }
            }
            *guard = Some(child);
        }

        while !shutdown.load(Ordering::Acquire) {
            match read_exact_or_eof(&mut stdout, &mut buf) {
                Ok(true) => {
                    let mut s = slot.lock().unwrap_or_else(|e| e.into_inner());
                    // Publish the filled buffer by value and recycle an old
                    // buffer (either returned by the consumer or an unread
                    // frame we are superseding) to avoid allocating a fresh
                    // multi-megabyte Vec on every frame.
                    let next_buf = s
                        .recycled
                        .take()
                        .or_else(|| s.pixels.take())
                        .filter(|v| v.len() == frame_size)
                        .unwrap_or_else(|| vec![0u8; frame_size]);
                    let published = std::mem::replace(&mut buf, next_buf);
                    s.pixels = Some(published);
                    s.seq = s.seq.wrapping_add(1);
                }
                Ok(false) => break, // EOF or killed on shutdown.
                Err(e) => {
                    if !shutdown.load(Ordering::Acquire) {
                        log::warn!("wallpaper: ffmpeg read error: {e}");
                    }
                    break;
                }
            }
        }

        // Reap the child process before looping or exiting so no zombie
        // ffmpeg processes accumulate.
        let child = active_child
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(mut child) = child {
            // A closed or failed stdout cannot yield any more frames.
            // Terminate before waiting, even if shutdown races with retirement.
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn spawn_ffmpeg(path: &Path, w: u32, h: u32) -> Result<Child, std::io::Error> {
    let vf = format!(
        "fps={VIDEO_FPS},scale={w}:{h}:force_original_aspect_ratio=increase:flags=bilinear,crop={w}:{h}"
    );
    Command::new("ffmpeg")
        .arg("-nostdin")
        .arg("-loglevel")
        .arg("error")
        // Use hardware-accelerated decoding (VA-API / Vulkan / NVDEC / QSV)
        // when available, falling back seamlessly to CPU decode otherwise.
        .arg("-hwaccel")
        .arg("auto")
        // Loop seamlessly inside a single ffmpeg process so short videos do
        // not hitch while respawning the decoder at every loop boundary.
        .arg("-stream_loop")
        .arg("-1")
        // Without realtime input pacing ffmpeg decodes and loops as fast as
        // the CPU allows; the compositor would then sample arbitrary frames
        // and playback speed would depend on unrelated redraw traffic.
        .arg("-re")
        .arg("-i")
        .arg(path)
        .arg("-vf")
        .arg(&vf)
        .arg("-f")
        .arg("rawvideo")
        .arg("-pix_fmt")
        .arg("bgra")
        .arg("-an")
        .arg("-")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
}

/// Read exactly `buf.len()` bytes, or report clean EOF before any byte
/// of the next frame was seen. Partial reads accumulate across calls.
fn read_exact_or_eof(r: &mut impl Read, buf: &mut [u8]) -> std::io::Result<bool> {
    let mut filled = 0;
    while filled < buf.len() {
        let n = r.read(&mut buf[filled..])?;
        if n == 0 {
            return Ok(false);
        }
        filled += n;
    }
    Ok(true)
}

impl Source for VideoSource {
    fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn poll(&mut self, now: Instant) -> (&[u8], u64) {
        // Under reduced motion or pause, hold the current frame once at least
        // one frame has been decoded so the desktop still shows a valid image
        // without continuous motion or decoder traffic.
        if self.is_suspended() && !self.current.is_empty() {
            return (&self.current, self.r#gen);
        }

        let expected_len = (self.width as usize) * (self.height as usize) * 4;
        let newer = self.slot.try_lock().ok().and_then(|mut s| {
            if s.seq != self.last_seen_seq {
                self.last_seen_seq = s.seq;
                let taken = s.pixels.take();
                if taken.is_some() && self.current.len() == expected_len {
                    let old = std::mem::take(&mut self.current);
                    s.recycled = Some(old);
                }
                taken
            } else {
                None
            }
        });
        let refreshed = newer.is_some();
        if let Some(p) = newer {
            self.current = p;
            self.r#gen = self.r#gen.wrapping_add(1);
        }
        if refreshed || now >= self.next_poll_at {
            // If decode is late, move the retry forward instead of returning
            // a permanently expired deadline that would busy-loop the main
            // compositor thread.
            self.next_poll_at = now + VIDEO_FRAME_INTERVAL;
        }
        (&self.current, self.r#gen)
    }

    fn frame_count(&self) -> usize {
        0
    }

    fn next_frame_in(&self) -> Option<Duration> {
        if self.is_suspended() && !self.current.is_empty() {
            return None;
        }
        let frame_ready = self
            .slot
            .try_lock()
            .is_ok_and(|slot| slot.seq != self.last_seen_seq);
        Some(next_video_poll_in(
            frame_ready,
            self.next_poll_at,
            Instant::now(),
        ))
    }
}

fn next_video_poll_in(frame_ready: bool, next_poll_at: Instant, now: Instant) -> Duration {
    if frame_ready {
        Duration::ZERO
    } else {
        next_poll_at.saturating_duration_since(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capped_video_dimensions_bounds_high_dpi_and_aligns_even() {
        assert_eq!(capped_video_dimensions(1920, 1080), (1920, 1080));
        assert_eq!(capped_video_dimensions(2560, 1440), (2560, 1440));
        assert_eq!(capped_video_dimensions(3840, 2160), (2560, 1440));
        assert_eq!(capped_video_dimensions(5120, 2880), (2560, 1440));
        assert_eq!(capped_video_dimensions(1921, 1081), (1920, 1080));
    }

    #[test]
    fn decoded_frame_wakes_the_compositor_immediately() {
        let now = Instant::now();
        assert_eq!(
            next_video_poll_in(true, now + VIDEO_FRAME_INTERVAL, now),
            Duration::ZERO
        );
    }

    #[test]
    fn quiet_video_source_preserves_its_absolute_deadline() {
        let now = Instant::now();
        assert_eq!(
            next_video_poll_in(false, now + VIDEO_FRAME_INTERVAL, now),
            VIDEO_FRAME_INTERVAL
        );
        assert_eq!(
            next_video_poll_in(
                false,
                now + VIDEO_FRAME_INTERVAL,
                now + Duration::from_millis(10)
            ),
            VIDEO_FRAME_INTERVAL - Duration::from_millis(10)
        );
    }

    #[test]
    fn video_source_decodes_advances_respects_reduced_motion_and_drops_cleanly() {
        let sample = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/wallpapers/wallpaper.mp4");
        if !sample.is_file() {
            return;
        }
        if Command::new("ffmpeg")
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_err()
        {
            return;
        }
        let prepared = crate::PreparedWallpaper::from_path(&sample, 320, 180)
            .expect("automatic source selection should load the sample through ffmpeg");
        let super::super::SourceKind::Video(mut source) = prepared.source else {
            panic!("MP4 wallpaper should use the video source");
        };
        assert_eq!(source.dimensions(), (320, 180));

        let (pixels, first_gen) = source.poll(Instant::now());
        assert_eq!(pixels.len(), 320 * 180 * 4);
        assert!(
            pixels.iter().any(|&b| b != 0),
            "first decoded video frame should contain non-zero pixel data"
        );
        assert!(first_gen > 0);

        // The frame consumer can keep drawing even while the producer
        // owns the slot. Holding the lock here would deadlock a blocking poll.
        let slot = Arc::clone(&source.slot);
        let guard = slot.lock().unwrap();
        assert_eq!(source.poll(Instant::now()).1, first_gen);
        assert!(source.next_frame_in().is_some());
        drop(guard);

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut advanced_gen = first_gen;
        while Instant::now() < deadline {
            thread::sleep(Duration::from_millis(25));
            let (next_pixels, next_gen) = source.poll(Instant::now());
            if next_gen != first_gen {
                assert_eq!(next_pixels.len(), 320 * 180 * 4);
                advanced_gen = next_gen;
                break;
            }
        }
        assert_ne!(
            advanced_gen, first_gen,
            "video wallpaper should advance to subsequent frames"
        );

        // Reduced motion freezes playback on the current frame and stops
        // scheduling wakeups.
        source.set_reduced_motion(true);
        assert_eq!(source.next_frame_in(), None);
        thread::sleep(Duration::from_millis(80));
        let (_, frozen_gen) = source.poll(Instant::now());
        assert_eq!(frozen_gen, advanced_gen);

        // Turning reduced motion off resumes scheduling.
        source.set_reduced_motion(false);
        assert!(source.next_frame_in().is_some());

        // External pause (e.g. lock, occlusion, battery) suspends ffmpeg via
        // SIGSTOP and stops scheduling wakeups, then resumes cleanly.
        source.set_paused(true);
        assert_eq!(source.next_frame_in(), None);
        source.set_paused(false);
        assert!(source.next_frame_in().is_some());

        // Drop must kill ffmpeg and join the reader thread promptly.
        let drop_start = Instant::now();
        drop(source);
        assert!(
            drop_start.elapsed() < Duration::from_secs(1),
            "VideoSource::drop should terminate ffmpeg and join cleanly"
        );
    }
}
