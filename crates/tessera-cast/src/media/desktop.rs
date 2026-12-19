//! Live desktop capture using the `ScreenCast` portal and VA-API hardware encoding.
//!
//! Per [ADR-0192](../../docs/adr/0192-first-party-miracast-caster.md) Stage 1, this
//! module connects to the system portal over D-Bus, obtains the PipeWire stream,
//! pipes frames through the GPU's hardware H.264 encoder, and yields Access Units
//! to the WFD media streamer.

use std::io::{self, Read};
use std::process::{Child, Command, Stdio};

use super::h264::H264AccessUnitReader;
use super::pattern::FrameSource;
use super::portal::{PortalError, ScreenCastSession};
use crate::wfd::video::{H264Profile, VideoMode};

/// An error opening or driving desktop capture.
#[derive(Debug)]
pub enum DesktopCaptureError {
    Portal(PortalError),
    Pipeline(String),
}

impl std::fmt::Display for DesktopCaptureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Portal(err) => write!(f, "desktop portal capture error: {err}"),
            Self::Pipeline(err) => write!(f, "hardware encode pipeline error: {err}"),
        }
    }
}

impl std::error::Error for DesktopCaptureError {}

impl From<PortalError> for DesktopCaptureError {
    fn from(err: PortalError) -> Self {
        Self::Portal(err)
    }
}

/// Live desktop frame source backed by `ScreenCast` portal and VA-API H.264 encoding.
///
/// Prefers the zero-copy `tessera-cast-capture` helper (PipeWire DMA-BUF ->
/// VA-API VPP -> `h264_vaapi`) so tiled compositor frames never hit CPU memory.
/// Falls back explicitly to `gst-launch-1.0` + `ffmpeg h264_vaapi` SHM readback
/// when the helper is absent or DMA-BUF negotiation/import is unavailable.
pub struct DesktopCaptureSource {
    _session: ScreenCastSession,
    reader: DesktopReader<std::process::ChildStdout>,
    _capture_child: Option<Child>,
    _encode_child: Child,
    resolution: (u32, u32),
    fps: u32,
    pending_au: Option<Vec<u8>>,
    latest_au: Option<Vec<u8>>,
}

pub(crate) fn dmabuf_helper_candidates() -> Vec<std::path::PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.join("tessera-cast-capture"));
    }
    candidates.push(std::path::PathBuf::from("tessera-cast-capture"));
    candidates
}

pub(crate) enum HelperOutput<'a> {
    Recording {
        bitrate: u32,
    },
    Live {
        profile: Option<&'a str>,
        bitrate: u32,
    },
}

enum DesktopReader<R> {
    Framed(R),
    AnnexB(H264AccessUnitReader<R>),
}

impl<R: Read> DesktopReader<R> {
    fn next_access_unit(&mut self) -> io::Result<Option<Vec<u8>>> {
        let input = match self {
            Self::AnnexB(reader) => return reader.next_access_unit(),
            Self::Framed(input) => input,
        };
        let mut prefix = [0u8; 4];
        // Only EOF between packets is clean. A partial header or payload
        // means the helper stopped in the middle of a picture.
        loop {
            match input.read(&mut prefix) {
                Ok(0) => return Ok(None),
                Ok(n) => {
                    input.read_exact(&mut prefix[n..])?;
                    break;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        let len = u32::from_be_bytes(prefix) as usize;
        if !(1..=16 * 1024 * 1024).contains(&len) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid capture packet length",
            ));
        }
        let mut picture = vec![0; len];
        input.read_exact(&mut picture)?;
        Ok(Some(picture))
    }
}

pub(crate) fn spawn_dmabuf_helper(
    node_id: u32,
    target_width: u32,
    target_height: u32,
    fps: u32,
    output: HelperOutput<'_>,
) -> Option<(Child, std::path::PathBuf)> {
    let mut last_err = None;
    for candidate in dmabuf_helper_candidates() {
        let mut cmd = Command::new(&candidate);
        cmd.arg("--node")
            .arg(node_id.to_string())
            .arg("--width")
            .arg(target_width.to_string())
            .arg("--height")
            .arg(target_height.to_string())
            .arg("--fps")
            .arg(fps.to_string());
        match output {
            HelperOutput::Live { profile, bitrate } => {
                cmd.args(["--framed", "--vbr", "--bitrate"])
                    .arg(bitrate.to_string());
                if let Some(profile) = profile {
                    cmd.arg("--profile").arg(profile);
                }
            }
            HelperOutput::Recording { bitrate } => {
                cmd.arg("--bitrate").arg(bitrate.to_string());
            }
        }
        match cmd
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
        {
            Ok(child) => return Some((child, candidate)),
            Err(err) => {
                if err.kind() != io::ErrorKind::NotFound {
                    last_err = Some(format!("{}: {err}", candidate.display()));
                }
            }
        }
    }
    if let Some(err) = last_err {
        log::warn!("zero-copy DMA-BUF helper unavailable ({err}); falling back to SHM pipeline");
    } else {
        log::info!(
            "tessera-cast-capture helper not found; using gst-launch-1.0 SHM capture fallback"
        );
    }
    None
}

fn try_open_dmabuf_helper(
    node_id: u32,
    target_width: u32,
    target_height: u32,
    fps: u32,
    profile: Option<&str>,
    bitrate: u32,
) -> Option<(Child, DesktopReader<std::process::ChildStdout>, Vec<u8>)> {
    let (mut child, candidate) = spawn_dmabuf_helper(
        node_id,
        target_width,
        target_height,
        fps,
        HelperOutput::Live { profile, bitrate },
    )?;
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        log::warn!(
            "zero-copy DMA-BUF helper ({}): could not capture stdout; falling back to SHM pipeline",
            candidate.display()
        );
        return None;
    };

    let mut reader = DesktopReader::Framed(stdout);
    match reader.next_access_unit() {
        Ok(Some(first_au)) => {
            log::info!(
                "using zero-copy DMA-BUF capture helper ({})",
                candidate.display()
            );
            Some((child, reader, first_au))
        }
        Ok(None) => {
            let status = child.wait().ok();
            log::warn!(
                "zero-copy DMA-BUF helper ({}) exited before first frame ({status:?}); falling back to SHM pipeline",
                candidate.display()
            );
            None
        }
        Err(err) => {
            let _ = child.kill();
            let _ = child.wait();
            log::warn!(
                "zero-copy DMA-BUF helper ({}) read failed before first frame ({err}); falling back to SHM pipeline",
                candidate.display()
            );
            None
        }
    }
}

pub(crate) fn spawn_gst_shm_capture(
    node_id: u32,
    width: u32,
    height: u32,
    fps: u32,
) -> io::Result<Child> {
    // Wayland ScreenCast is damage-driven (idle screens emit ~1-2 fps) and
    // may burst up to 60 fps during animation, so:
    //   1. `keepalive-time` re-emits the last frame on static desktops.
    //   2. `queue leaky=downstream max-size-buffers=2` drops stale frames
    //      instead of piling up latency or stalling PipeWire.
    //   3. `videorate drop-only=true skip-to-first=true max-rate={fps}`
    //      caps 60/120 fps bursts down to target fps before CPU scaling.
    //   4. `videoscale` + `videoconvert` run multi-threaded to target NV12.
    //   5. A trailing `videorate skip-to-first=true` locks a steady
    //      `{fps}/1` cadence for ffmpeg and the WFD PCR clock.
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

fn capture_size(width: u32, height: u32, video_size: Option<(u32, u32)>) -> (u32, u32) {
    video_size.unwrap_or(if width > 1920 || height > 1080 {
        (1920, 1080)
    } else {
        (width, height)
    })
}

impl DesktopCaptureSource {
    /// Open a live desktop capture session.
    pub fn open(fps: u32, virtual_source: bool) -> Result<Self, DesktopCaptureError> {
        Self::open_for_mode(fps, virtual_source, None, 4)
    }

    pub(crate) fn open_for_mode(
        fps: u32,
        virtual_source: bool,
        mode: Option<VideoMode>,
        peak_mbps: u8,
    ) -> Result<Self, DesktopCaptureError> {
        log::info!(
            "requesting desktop screen capture permission via portal (mode: {})...",
            if virtual_source {
                "virtual extend output"
            } else {
                "mirroring"
            }
        );
        let connection = tessera_dbus::Connection::session()
            .map_err(|err| DesktopCaptureError::Portal(PortalError::Bus(err)))?;

        let session = ScreenCastSession::open(&connection, virtual_source)?;

        let stream_info = session
            .streams
            .first()
            .ok_or_else(|| DesktopCaptureError::Pipeline("no stream returned by portal".into()))?;

        let width = stream_info.width.unwrap_or(1920);
        let height = stream_info.height.unwrap_or(1080);
        let node_id = stream_info.node_id;

        let (target_width, target_height) = capture_size(width, height, mode.map(|m| m.size));
        let fps = mode.map_or(fps, |m| m.fps);
        let profile = mode.map(|m| match m.profile {
            H264Profile::ConstrainedBaseline => "constrained_baseline",
            H264Profile::High => "high",
        });
        log::info!(
            "Miracast desktop {width}x{height} -> {target_width}x{target_height} at {fps} fps (H.264 {})",
            profile.unwrap_or("main")
        );

        let bitrate = u32::from(peak_mbps) * 1_000_000;
        // Prefer zero-copy DMA-BUF -> VA-API VPP -> h264_vaapi helper when available.
        if let Some((encode_child, reader, first_au)) =
            try_open_dmabuf_helper(node_id, target_width, target_height, fps, profile, bitrate)
        {
            return Ok(Self {
                _session: session,
                reader,
                _capture_child: None,
                _encode_child: encode_child,
                resolution: (target_width, target_height),
                fps,
                pending_au: Some(first_au),
                latest_au: None,
            });
        }

        // Fallback: spawn GStreamer pipewiresrc to capture raw NV12 frames from PipeWire.
        let mut capture_child = spawn_gst_shm_capture(node_id, target_width, target_height, fps)
            .map_err(|err| {
                DesktopCaptureError::Pipeline(format!(
                    "could not spawn gst-launch-1.0 pipewiresrc: {err}"
                ))
            })?;

        let Some(capture_stdout) = capture_child.stdout.take() else {
            let _ = capture_child.kill();
            let _ = capture_child.wait();
            return Err(DesktopCaptureError::Pipeline(
                "could not capture pipewiresrc stdout".into(),
            ));
        };

        // Spawn FFmpeg with VA-API hardware encoder tuned for low-latency
        // Miracast over 2.4 GHz P2P: single-depth async queue, bounded CBR to
        // prevent IDR bursts from saturating the wireless link, 1 s GOP, no
        // B-frame reordering delay, and the selected H.264 profile.
        let vaapi_res = Command::new("ffmpeg")
            .arg("-y")
            .arg("-hide_banner")
            .arg("-loglevel")
            .arg("error")
            .arg("-vaapi_device")
            .arg("/dev/dri/renderD128")
            .arg("-f")
            .arg("rawvideo")
            .arg("-pix_fmt")
            .arg("nv12")
            .arg("-s")
            .arg(format!("{target_width}x{target_height}"))
            .arg("-r")
            .arg(fps.to_string())
            .arg("-i")
            .arg("-")
            .arg("-vf")
            .arg("hwupload")
            .arg("-c:v")
            .arg("h264_vaapi")
            .arg("-async_depth")
            .arg("1")
            .arg("-rc_mode")
            .arg("CBR")
            .arg("-b:v")
            .arg(bitrate.to_string())
            .arg("-maxrate")
            .arg(bitrate.to_string())
            .arg("-bufsize")
            .arg((bitrate / 4).to_string())
            .arg("-profile:v")
            .arg(profile.unwrap_or("main"))
            .arg("-g")
            .arg(fps.to_string())
            .arg("-bf")
            .arg("0")
            .arg("-f")
            .arg("h264")
            .arg("-")
            .stdin(Stdio::from(capture_stdout))
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn();

        let encode_child = match vaapi_res {
            Ok(child) => child,
            Err(err) => {
                let _ = capture_child.kill();
                let _ = capture_child.wait();
                return Err(DesktopCaptureError::Pipeline(format!(
                    "VA-API hardware encoder error: {err}"
                )));
            }
        };

        let mut encode_child = encode_child;
        let Some(encode_stdout) = encode_child.stdout.take() else {
            let _ = encode_child.kill();
            let _ = encode_child.wait();
            let _ = capture_child.kill();
            let _ = capture_child.wait();
            return Err(DesktopCaptureError::Pipeline(
                "could not capture encoder stdout".into(),
            ));
        };

        let reader = DesktopReader::AnnexB(H264AccessUnitReader::new(encode_stdout));

        Ok(Self {
            _session: session,
            reader,
            _capture_child: Some(capture_child),
            _encode_child: encode_child,
            resolution: (target_width, target_height),
            fps,
            pending_au: None,
            latest_au: None,
        })
    }

    /// Video resolution in pixels.
    pub fn resolution(&self) -> (u32, u32) {
        self.resolution
    }

    /// Stream frame rate.
    pub fn fps(&self) -> u32 {
        self.fps
    }
}

impl FrameSource for DesktopCaptureSource {
    fn next_access_unit(&mut self) -> Option<&[u8]> {
        if let Some(au) = self.pending_au.take() {
            self.latest_au = Some(au);
            return self.latest_au.as_deref();
        }
        match self.reader.next_access_unit() {
            Ok(Some(au)) => {
                self.latest_au = Some(au);
                self.latest_au.as_deref()
            }
            Ok(None) => None,
            Err(err) => {
                if err.kind() != io::ErrorKind::Interrupted {
                    log::warn!("error reading access unit from encoder stdout: {err}");
                }
                None
            }
        }
    }

    fn resolution(&self) -> (u32, u32) {
        self.resolution
    }

    fn fps(&self) -> u32 {
        self.fps
    }
}

impl Drop for DesktopCaptureSource {
    fn drop(&mut self) {
        let _ = self._encode_child.kill();
        if let Some(mut child) = self._capture_child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = self._encode_child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn framed_capture_returns_complete_pictures_without_lookahead() {
        let mut reader = DesktopReader::Framed(&[0u8, 0, 0, 2, 1, 2, 0, 0, 0, 1, 3][..]);
        assert_eq!(reader.next_access_unit().unwrap(), Some(vec![1, 2]));
        assert_eq!(reader.next_access_unit().unwrap(), Some(vec![3]));
        assert!(reader.next_access_unit().unwrap().is_none());
        for input in [&[0u8, 0][..], &[0, 0, 0, 3, 1], &[0, 0, 0, 0], &[255; 4]] {
            assert!(DesktopReader::Framed(input).next_access_unit().is_err());
        }
    }

    #[test]
    fn negotiated_size_overrides_hidpi_capture_for_both_encoders() {
        assert_eq!(capture_size(3072, 1920, Some((1280, 720))), (1280, 720));
        assert_eq!(capture_size(3072, 1920, None), (1920, 1080));
        assert_eq!(capture_size(1366, 768, None), (1366, 768));
    }

    #[test]
    #[ignore = "requires live ScreenCast portal and VA-API render node"]
    fn live_desktop_capture_produces_h264_access_units() {
        let mut src = DesktopCaptureSource::open(30, false).expect("open desktop capture");
        let start = std::time::Instant::now();
        let mut count = 0usize;
        let mut bytes = 0usize;
        let mut dump = std::env::var_os("TESSERA_CAST_TEST_DUMP")
            .map(|p| std::fs::File::create(p).expect("create dump file"));
        while count < 60 && start.elapsed() < std::time::Duration::from_secs(5) {
            let Some(au) = src.next_access_unit() else {
                break;
            };
            if let Some(f) = dump.as_mut() {
                use std::io::Write;
                f.write_all(au).expect("write au");
            }
            count += 1;
            bytes += au.len();
        }
        eprintln!(
            "captured {count} AUs ({bytes} bytes) in {:.2}s (res={:?}, fps={})",
            start.elapsed().as_secs_f64(),
            src.resolution(),
            src.fps()
        );
        assert!(count >= 30, "expected >= 30 access units, got {count}");
    }
}
