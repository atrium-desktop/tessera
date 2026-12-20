//! Screen recording using the `ScreenCast` portal and hardware encoding.
//!
//! Shares the exact same `ScreenCastSession` and PipeWire stream substrate with
//! desktop casting (ADR-0192). Frames captured from PipeWire can be recorded
//! directly to an output file (e.g. MP4, MKV, TS), supporting both physical
//! monitor mirroring (`SOURCE_TYPE_MONITOR`) and session-scoped virtual extend
//! outputs (`SOURCE_TYPE_VIRTUAL`, ADR-0186).

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::portal::{PortalError, ScreenCastSession};

/// An error opening or driving a desktop screen recording session.
#[derive(Debug)]
pub enum RecordError {
    Portal(PortalError),
    Pipeline(String),
    Io(std::io::Error),
    InvalidOutput(String),
}

impl std::fmt::Display for RecordError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Portal(err) => write!(f, "record portal error: {err}"),
            Self::Pipeline(err) => write!(f, "record pipeline error: {err}"),
            Self::Io(err) => write!(f, "record IO error: {err}"),
            Self::InvalidOutput(err) => write!(f, "invalid output path: {err}"),
        }
    }
}

impl std::error::Error for RecordError {}

impl From<PortalError> for RecordError {
    fn from(err: PortalError) -> Self {
        Self::Portal(err)
    }
}

impl From<std::io::Error> for RecordError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

/// Configuration options for recording screen frames to a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordOptions {
    /// Path where the video file will be saved (e.g. `recording.mp4`, `screen.mkv`).
    pub output_path: PathBuf,
    /// Target frame rate in FPS (e.g. 30, 60).
    pub fps: u32,
    /// Whether to request a clean, session-scoped virtual extend output (`SOURCE_TYPE_VIRTUAL`, ADR-0186)
    /// rather than mirroring the physical display (`SOURCE_TYPE_MONITOR`).
    pub virtual_source: bool,
    /// Optional recording duration. If `None`, records until interrupted (Ctrl+C / stop signal).
    pub duration: Option<Duration>,
}

impl Default for RecordOptions {
    fn default() -> Self {
        Self {
            output_path: PathBuf::from("recording.mp4"),
            fps: 30,
            virtual_source: false,
            duration: None,
        }
    }
}

/// Final summary report of a completed recording session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordReport {
    pub output_path: PathBuf,
    pub resolution: (u32, u32),
    pub fps: u32,
    pub duration: Duration,
    pub bytes_written: u64,
}

/// Record the desktop screen to a video file using the ScreenCast portal.
///
/// If `options.virtual_source` is true, requests a virtual extend output (`SOURCE_TYPE_VIRTUAL`),
/// allowing isolated clean recording without physical display clutter.
pub fn record_screen(
    options: RecordOptions,
    stop_signal: Option<Arc<AtomicBool>>,
) -> Result<RecordReport, RecordError> {
    if options.output_path.as_os_str().is_empty() {
        return Err(RecordError::InvalidOutput("output path is empty".into()));
    }

    if let Some(parent) = options.output_path.parent()
        && !parent.as_os_str().is_empty()
        && !parent.exists()
    {
        std::fs::create_dir_all(parent)?;
    }

    log::info!(
        "tessera-cast: requesting desktop capture permission via portal (mode: {})...",
        if options.virtual_source {
            "virtual extend output (ADR-0186)"
        } else {
            "physical monitor mirroring"
        }
    );

    let connection = tessera_dbus::Connection::session()
        .map_err(|err| RecordError::Portal(PortalError::Bus(err)))?;

    // 1. Open Portal ScreenCast session
    let session = ScreenCastSession::open(&connection, options.virtual_source)?;

    let stream_info = session
        .streams
        .first()
        .ok_or_else(|| RecordError::Pipeline("no stream returned by portal".into()))?;

    let width = stream_info.width.unwrap_or(1920);
    let height = stream_info.height.unwrap_or(1080);
    let node_id = stream_info.node_id;

    log::info!(
        "tessera-cast: portal session active on PipeWire node {node_id} ({width}x{height} @ {}fps)",
        options.fps
    );

    // 2. The helper negotiates DMA-BUF or mapped RGB and emits Annex-B
    //    H.264. Remux either path with `-c:v copy`.
    let start_time = Instant::now();
    let (mut capture_child, mut encode_child, pump_thread) = if let Some((helper, candidate)) =
        super::desktop::spawn_capture_helper(
            node_id,
            width,
            height,
            options.fps,
            super::desktop::HelperOutput::Recording { bitrate: 8_000_000 },
        ) {
        match spawn_h264_remuxer(helper, options.fps, &options.output_path, options.duration) {
            Ok((helper, muxer, pump)) => {
                log::info!(
                    "recording with VA-API capture helper ({})",
                    candidate.display()
                );
                (helper, muxer, Some(pump))
            }
            Err(reason) => {
                log::warn!("VA-API recording unavailable ({reason}); falling back to SHM pipeline");
                let (cap, enc) = spawn_shm_recording_pipeline(
                    node_id,
                    width,
                    height,
                    options.fps,
                    &options.output_path,
                    options.duration,
                )?;
                (cap, enc, None)
            }
        }
    } else {
        let (cap, enc) = spawn_shm_recording_pipeline(
            node_id,
            width,
            height,
            options.fps,
            &options.output_path,
            options.duration,
        )?;
        (cap, enc, None)
    };

    // 3. Wait for recording to complete, either by duration, stop signal, or child exit
    let mut stopped_manually = false;
    let poll_interval = Duration::from_millis(100);

    loop {
        // Check if child exited on its own
        if let Ok(Some(status)) = encode_child.try_wait() {
            if !status.success() {
                log::warn!("tessera-cast: encoder process exited with: {status}");
            }
            break;
        }

        // Check external stop signal
        if let Some(ref stop) = stop_signal
            && stop.load(Ordering::Relaxed)
        {
            stopped_manually = true;
            break;
        }

        // Check duration limit
        if let Some(duration) = options.duration
            && start_time.elapsed() >= duration
        {
            stopped_manually = true;
            break;
        }

        std::thread::sleep(poll_interval);
    }

    if stopped_manually {
        // Ask the capture helper to flush and exit cleanly via SIGTERM first
        // (tessera-cast-capture drains buffered H.264 packets on SIGTERM),
        // falling back to SIGKILL after a short grace period. Closing its stdout
        // pipe signals EOF so ffmpeg cleanly writes the container trailer.
        stop_child_gracefully(&mut capture_child, Duration::from_secs(2));
        if let Some(handle) = pump_thread {
            let _ = handle.join();
        }

        // Wait up to 5 seconds for encoder/muxer to finalize
        let finalize_deadline = Instant::now() + Duration::from_secs(5);
        let mut exited = false;
        while Instant::now() < finalize_deadline {
            if let Ok(Some(_)) = encode_child.try_wait() {
                exited = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }

        if !exited {
            let _ = encode_child.kill();
            let _ = encode_child.wait();
        }
    } else {
        stop_child_gracefully(&mut capture_child, Duration::from_secs(1));
        if let Some(handle) = pump_thread {
            let _ = handle.join();
        }
        let _ = encode_child.wait();
    }

    let elapsed = start_time.elapsed();

    // Check resulting file size
    let bytes_written = std::fs::metadata(&options.output_path)
        .map(|m| m.len())
        .unwrap_or(0);

    log::info!(
        "tessera-cast: recording completed: {} ({bytes_written} bytes, {:.1}s)",
        options.output_path.display(),
        elapsed.as_secs_f64()
    );

    // Keep session alive until here so virtual output survives until pipeline teardown
    drop(session);

    Ok(RecordReport {
        output_path: options.output_path,
        resolution: (width, height),
        fps: options.fps,
        duration: elapsed,
        bytes_written,
    })
}

fn stop_child_gracefully(child: &mut Child, grace: Duration) {
    if matches!(child.try_wait(), Ok(Some(_))) {
        return;
    }
    // `tessera-cast` forbids unsafe code, so send SIGTERM via `kill` to let
    // `tessera-cast-capture` flush buffered packets before falling back to SIGKILL.
    let _ = Command::new("kill")
        .arg("-TERM")
        .arg(child.id().to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let deadline = Instant::now() + grace;
    while Instant::now() < deadline {
        if matches!(child.try_wait(), Ok(Some(_))) {
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn spawn_h264_remuxer(
    mut helper: Child,
    fps: u32,
    output_path: &Path,
    duration: Option<Duration>,
) -> Result<(Child, Child, std::thread::JoinHandle<()>), String> {
    let Some(stdout) = helper.stdout.take() else {
        let _ = helper.kill();
        let _ = helper.wait();
        return Err("could not capture tessera-cast-capture stdout".to_owned());
    };

    // Wait for the first access unit so a negotiation/VA-API fallback (exit 2)
    // transparently switches to the SHM recording pipeline instead of writing
    // an empty file.
    let mut reader = super::h264::H264AccessUnitReader::new(stdout);
    let first_au = match reader.next_access_unit() {
        Ok(Some(au)) => au,
        Ok(None) => {
            let status = helper.wait().ok();
            return Err(format!(
                "tessera-cast-capture exited before first frame ({status:?})"
            ));
        }
        Err(err) => {
            let _ = helper.kill();
            let _ = helper.wait();
            return Err(format!("reading first frame from helper failed: {err}"));
        }
    };

    let mut cmd = Command::new("ffmpeg");
    cmd.arg("-y")
        .arg("-hide_banner")
        .arg("-loglevel")
        .arg("warning")
        .arg("-fflags")
        .arg("+genpts")
        .arg("-r")
        .arg(fps.to_string())
        .arg("-f")
        .arg("h264")
        .arg("-i")
        .arg("-")
        .arg("-c:v")
        .arg("copy");
    if let Some(duration) = duration {
        cmd.arg("-t").arg(format!("{:.3}", duration.as_secs_f64()));
    }
    cmd.arg(output_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit());

    let mut muxer = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            let _ = helper.kill();
            let _ = helper.wait();
            return Err(format!("could not spawn ffmpeg remuxer: {err}"));
        }
    };
    let Some(mut mux_stdin) = muxer.stdin.take() else {
        let _ = muxer.kill();
        let _ = muxer.wait();
        let _ = helper.kill();
        let _ = helper.wait();
        return Err("could not open ffmpeg remuxer stdin".to_owned());
    };

    let pump = std::thread::spawn(move || {
        use std::io::Write;
        if mux_stdin.write_all(&first_au).is_err() {
            return;
        }
        while let Ok(Some(au)) = reader.next_access_unit() {
            if mux_stdin.write_all(&au).is_err() {
                break;
            }
        }
        let _ = mux_stdin.flush();
    });

    Ok((helper, muxer, pump))
}

fn spawn_gst_shm_capture(
    node_id: u32,
    width: u32,
    height: u32,
    fps: u32,
) -> std::io::Result<Child> {
    // Wayland ScreenCast is damage-driven (idle screens emit ~1-2 fps) and
    // may burst up to 60 fps during animation, so:
    //   1. `keepalive-time` re-emits the last frame on static desktops.
    //   2. `queue leaky=downstream max-size-buffers=2` drops stale frames
    //      instead of piling up latency or stalling PipeWire.
    //   3. `videorate drop-only=true skip-to-first=true max-rate={fps}`
    //      caps 60/120 fps bursts down to target fps before CPU scaling.
    //   4. `videoscale` + `videoconvert` run multi-threaded to target NV12.
    //   5. A trailing `videorate skip-to-first=true` locks a steady
    //      `{fps}/1` cadence for the recording muxer.
    let keepalive_ms = (1000u32 / fps.max(1)).max(1);
    Command::new("gst-launch-1.0")
        .arg("-q")
        .arg("pipewiresrc")
        .arg(format!("path={node_id}"))
        .arg("do-timestamp=true")
        .arg(format!("keepalive-time={keepalive_ms}"))
        .arg("!")
        .arg("queue")
        .arg("leaky=downstream")
        .arg("max-size-buffers=2")
        .arg("!")
        .arg("videorate")
        .arg("drop-only=true")
        .arg("skip-to-first=true")
        .arg(format!("max-rate={fps}"))
        .arg("!")
        .arg("videoscale")
        .arg("method=1")
        .arg("n-threads=4")
        .arg("!")
        .arg("videoconvert")
        .arg("n-threads=4")
        .arg("!")
        .arg(format!(
            "video/x-raw,width={width},height={height},format=NV12"
        ))
        .arg("!")
        .arg("videorate")
        .arg("skip-to-first=true")
        .arg("!")
        .arg(format!("video/x-raw,framerate={fps}/1"))
        .arg("!")
        .arg("fdsink")
        .arg("fd=1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
}

fn spawn_shm_recording_pipeline(
    node_id: u32,
    width: u32,
    height: u32,
    fps: u32,
    output_path: &Path,
    duration: Option<Duration>,
) -> Result<(Child, Child), RecordError> {
    let mut capture_child = spawn_gst_shm_capture(node_id, width, height, fps).map_err(|err| {
        RecordError::Pipeline(format!("could not spawn gst-launch-1.0 pipewiresrc: {err}"))
    })?;

    let Some(capture_stdout) = capture_child.stdout.take() else {
        let _ = capture_child.kill();
        let _ = capture_child.wait();
        return Err(RecordError::Pipeline(
            "could not capture pipewiresrc stdout".into(),
        ));
    };

    match spawn_ffmpeg_encoder(
        capture_stdout.into(),
        width,
        height,
        fps,
        output_path,
        duration,
    ) {
        Ok(encode_child) => Ok((capture_child, encode_child)),
        Err(err) => {
            let _ = capture_child.kill();
            let _ = capture_child.wait();
            Err(err)
        }
    }
}

fn spawn_ffmpeg_encoder(
    stdin: Stdio,
    width: u32,
    height: u32,
    fps: u32,
    output_path: &Path,
    duration: Option<Duration>,
) -> Result<Child, RecordError> {
    let has_vaapi = Path::new("/dev/dri/renderD128").exists();
    let mut cmd = Command::new("ffmpeg");
    cmd.arg("-y")
        .arg("-hide_banner")
        .arg("-loglevel")
        .arg("warning");

    if has_vaapi {
        cmd.arg("-vaapi_device")
            .arg("/dev/dri/renderD128")
            .arg("-f")
            .arg("rawvideo")
            .arg("-pix_fmt")
            .arg("nv12")
            .arg("-s")
            .arg(format!("{width}x{height}"))
            .arg("-r")
            .arg(fps.to_string())
            .arg("-i")
            .arg("-")
            .arg("-vf")
            .arg("hwupload")
            .arg("-c:v")
            .arg("h264_vaapi")
            .arg("-b:v")
            .arg("8M");
    } else {
        log::info!("no /dev/dri/renderD128 device; using libx264 software encoder");
        cmd.arg("-f")
            .arg("rawvideo")
            .arg("-pix_fmt")
            .arg("nv12")
            .arg("-s")
            .arg(format!("{width}x{height}"))
            .arg("-r")
            .arg(fps.to_string())
            .arg("-i")
            .arg("-")
            .arg("-c:v")
            .arg("libx264")
            .arg("-preset")
            .arg("veryfast")
            .arg("-crf")
            .arg("22");
    }

    if let Some(duration) = duration {
        cmd.arg("-t").arg(format!("{:.3}", duration.as_secs_f64()));
    }

    cmd.arg(output_path);
    cmd.stdin(stdin);
    cmd.stdout(Stdio::null());
    cmd.stderr(Stdio::inherit());

    cmd.spawn()
        .map_err(|e| RecordError::Pipeline(format!("could not spawn ffmpeg encoder: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_options_default() {
        let opt = RecordOptions::default();
        assert_eq!(opt.output_path, PathBuf::from("recording.mp4"));
        assert_eq!(opt.fps, 30);
        assert!(!opt.virtual_source);
        assert_eq!(opt.duration, None);
    }

    #[test]
    fn record_empty_path_fails_validation() {
        let opt = RecordOptions {
            output_path: PathBuf::new(),
            ..Default::default()
        };
        let res = record_screen(opt, None);
        assert!(matches!(res, Err(RecordError::InvalidOutput(_))));
    }
}
