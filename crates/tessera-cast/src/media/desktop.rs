//! Live desktop capture using the `ScreenCast` portal and VA-API hardware encoding.
//!
//! Per [ADR-0192](../../docs/adr/0192-first-party-miracast-caster.md) Stage 1, this
//! module connects to the system portal over D-Bus, obtains the PipeWire stream,
//! pipes frames through the GPU's hardware H.264 encoder, and yields Access Units
//! to the WFD media streamer.

use std::io::{self, Read, Write};
use std::process::{Child, Command, Stdio};

use super::adaptation::{CaptureFeedback, Grant};
use super::pattern::FrameSource;
use super::portal::{PortalError, ScreenCastSession};
use crate::wfd::video::{H264Profile, VideoMode};
use std::time::{Duration, Instant};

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
/// DMA-BUF and mapped RGB differ only in the helper's import stage.
/// Both obey the same grants and return complete reference pictures.
pub struct DesktopCaptureSource {
    _session: ScreenCastSession,
    reader: DeadlinePipe,
    grant: Grant,
    feedback: CaptureFeedback,
    encode_child: Child,
    resolution: (u32, u32),
    fps: u32,
    pending_au: Option<Vec<u8>>,
    latest_au: Option<Vec<u8>>,
}

pub(crate) fn helper_candidates() -> Vec<std::path::PathBuf> {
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
        shm: bool,
        profile: Option<&'a str>,
        bitrate: u32,
    },
}

/// A missing AU or truncated payload must not park the entire RTSP
/// session forever. Use one absolute deadline including partial reads.
struct DeadlinePipe {
    pipe: std::process::ChildStdout,
    deadline: Instant,
}

impl Read for DeadlinePipe {
    fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        use rustix::event::{PollFd, PollFlags, Timespec, poll};
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        let timeout = Timespec {
            tv_sec: remaining.as_secs() as _,
            tv_nsec: remaining.subsec_nanos().into(),
        };
        let mut fds = [PollFd::new(&self.pipe, PollFlags::IN)];
        if remaining.is_zero() || poll(&mut fds, Some(&timeout))? == 0 {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "capture grant timed out",
            ));
        }
        self.pipe.read(dst)
    }
}

fn read_picture(
    input: &mut impl Read,
    grant: Grant,
    previous: u8,
) -> io::Result<(CaptureFeedback, Vec<u8>)> {
    let mut header = [0u8; 25];
    input.read_exact(&mut header)?;
    let applied = header[0] & 0x7f;
    if applied != previous && applied != grant.peak {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unrequested capture peak",
        ));
    }
    let invalid_header = || io::Error::new(io::ErrorKind::InvalidData, "invalid capture header");
    let (queued_at, fields) = header[1..]
        .split_first_chunk::<8>()
        .ok_or_else(invalid_header)?;
    let ([age, import, encode, length], []) = fields.as_chunks::<4>() else {
        return Err(invalid_header());
    };
    let len = u32::from_be_bytes(*length) as usize;
    if !(1..=16 * 1024 * 1024).contains(&len) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid capture packet length",
        ));
    }
    let mut picture = vec![0; len];
    input.read_exact(&mut picture)?;
    let duration = |value| Duration::from_micros(u32::from_be_bytes(value).into());
    Ok((
        CaptureFeedback {
            applied,
            repeated: header[0] & 128 != 0,
            queued_at: Duration::from_micros(u64::from_be_bytes(*queued_at)),
            age: duration(*age),
            import: duration(*import),
            encode: duration(*encode),
        },
        picture,
    ))
}

pub(crate) fn spawn_capture_helper(
    node_id: u32,
    target_width: u32,
    target_height: u32,
    fps: u32,
    output: HelperOutput<'_>,
) -> Option<(Child, std::path::PathBuf)> {
    let mut last_err = None;
    for candidate in helper_candidates() {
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
            HelperOutput::Live {
                profile,
                bitrate,
                shm,
            } => {
                if shm {
                    cmd.arg("--shm");
                }
                cmd.stdin(Stdio::piped())
                    .args(["--live-v2", "--vbr", "--bitrate"])
                    .arg(bitrate.to_string());
                if let Some(profile) = profile {
                    cmd.arg("--profile").arg(profile);
                }
            }
            HelperOutput::Recording { bitrate } => {
                cmd.stdin(Stdio::null())
                    .arg("--bitrate")
                    .arg(bitrate.to_string());
            }
        }
        match cmd.stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn() {
            Ok(child) => return Some((child, candidate)),
            Err(err) => {
                if err.kind() != io::ErrorKind::NotFound {
                    last_err = Some(format!("{}: {err}", candidate.display()));
                }
            }
        }
    }
    log::warn!(
        "capture helper unavailable: {}",
        last_err
            .as_deref()
            .unwrap_or("tessera-cast-capture not found")
    );
    None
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

        let grant = Grant {
            peak: peak_mbps,
            stride: 1,
        };
        for shm in [false, true] {
            let output = HelperOutput::Live {
                profile,
                bitrate: u32::from(peak_mbps) * 1_000_000,
                shm,
            };
            let (mut child, path) =
                spawn_capture_helper(node_id, target_width, target_height, fps, output)
                    .ok_or_else(|| {
                        DesktopCaptureError::Pipeline("missing tessera-cast-capture".into())
                    })?;
            let Some(pipe) = child.stdout.take() else {
                let _ = child.kill();
                let _ = child.wait();
                return Err(DesktopCaptureError::Pipeline(
                    "missing capture output pipe".into(),
                ));
            };
            let mut reader = DeadlinePipe {
                pipe,
                deadline: Instant::now() + Duration::from_secs(7),
            };
            let transport = if shm { "SHM" } else { "auto" };
            match read_picture(&mut reader, grant, peak_mbps) {
                Ok((feedback, first)) => {
                    log::info!("cast: {transport} input via {}", path.display());
                    return Ok(Self {
                        _session: session,
                        reader,
                        grant,
                        feedback,
                        encode_child: child,
                        resolution: (target_width, target_height),
                        fps,
                        pending_au: Some(first),
                        latest_au: None,
                    });
                }
                Err(error) => {
                    let _ = child.kill();
                    let status = child.wait().ok();
                    log::warn!("cast: {transport} startup failed ({status:?}): {error}");
                }
            }
        }
        Err(DesktopCaptureError::Pipeline(
            "neither DMA-BUF nor SHM produced a picture".into(),
        ))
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
    fn grant(&mut self, grant: Grant) {
        self.grant = grant;
    }

    fn capture_feedback(&self) -> Option<CaptureFeedback> {
        Some(self.feedback)
    }

    fn next_access_unit(&mut self) -> Option<&[u8]> {
        if let Some(au) = self.pending_au.take() {
            self.latest_au = Some(au);
        } else {
            let requests = self.encode_child.stdin.as_mut()?;
            self.reader.deadline = Instant::now() + Duration::from_secs(1);
            let picture = requests
                .write_all(&[self.grant.token()])
                .and_then(|()| read_picture(&mut self.reader, self.grant, self.feedback.applied));
            match picture {
                Ok((feedback, au)) => {
                    self.feedback = feedback;
                    self.latest_au = Some(au);
                }
                Err(error) => {
                    log::warn!("live capture failed: {error}");
                    return None;
                }
            }
        }
        self.latest_au.as_deref()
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
        let _ = self.encode_child.kill();
        let _ = self.encode_child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn framed_capture_returns_complete_pictures_without_lookahead() {
        let grant = Grant { peak: 3, stride: 2 };
        assert_eq!(grant.token(), 35);
        let mut frame = vec![0x83];
        frame.extend(12345678901u64.to_be_bytes());
        for word in [123u32, 50, 300, 2] {
            frame.extend(word.to_be_bytes());
        }
        frame.extend([1, 2]);
        let (feedback, bytes) = read_picture(&mut frame.as_slice(), grant, 4).unwrap();
        assert_eq!(bytes, [1, 2]);
        assert!(feedback.repeated);
        assert_eq!(feedback.queued_at, Duration::from_micros(12345678901));
        assert_eq!(feedback.encode, Duration::from_micros(300));
        for n in 0..frame.len() {
            assert!(read_picture(&mut &frame[..n], grant, 4).is_err());
        }
        frame[0] = 20;
        assert!(read_picture(&mut frame.as_slice(), grant, 4).is_err());
        frame[0] = 4;
        assert_eq!(
            read_picture(&mut frame.as_slice(), grant, 4)
                .unwrap()
                .0
                .applied,
            4
        );
        for invalid in [0u32, u32::MAX] {
            frame[21..25].copy_from_slice(&invalid.to_be_bytes());
            assert!(read_picture(&mut frame.as_slice(), grant, 4).is_err());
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
