//! Deterministic moving test card. Only lavfi is opened, never a portal,
//! camera, microphone, desktop, or network input.
use super::{FrameSource, H264AccessUnitReader};
use crate::wfd::video::{H264Profile, VideoMode};
use std::process::{Child, ChildStdout, Command, Stdio};

pub(crate) struct MotionSource {
    child: Child,
    reader: H264AccessUnitReader<ChildStdout>,
    mode: VideoMode,
    picture: Vec<u8>,
}

impl MotionSource {
    pub(crate) fn open(mode: VideoMode, kbps: u32) -> Result<Self, String> {
        let (w, h) = mode.size;
        let fps = mode.fps;
        let profile = match mode.profile {
            H264Profile::High => "high",
            H264Profile::ConstrainedBaseline => "constrained_baseline",
        };
        let peak = kbps * 1000;
        // Generate at one resolution and cadence across the matrix, then
        // downsample the same scene to the negotiated timing before upload.
        let mut child = Command::new("ffmpeg")
            .args([
                "-nostdin",
                "-loglevel",
                "error",
                "-vaapi_device",
                "/dev/dri/renderD128",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=1920x1080:rate=60",
                "-vf",
                &format!("fps={fps},scale={w}:{h},format=nv12,hwupload"),
                "-c:v",
                "h264_vaapi",
                "-profile:v",
                profile,
                "-bf",
                "0",
                "-g",
                &fps.to_string(),
                "-rc_mode",
                "VBR",
                "-b:v",
                &(peak * 5 / 8).to_string(),
                "-maxrate",
                &peak.to_string(),
                "-bufsize",
                &(peak / 4).to_string(),
                "-flush_packets",
                "1",
                "-f",
                "h264",
                "pipe:1",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        let Some(output) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err("ffmpeg did not provide an H.264 output pipe".into());
        };
        let reader = H264AccessUnitReader::new(output);
        Ok(Self {
            child,
            reader,
            mode,
            picture: Vec::new(),
        })
    }
}

impl FrameSource for MotionSource {
    fn next_access_unit(&mut self) -> Option<&[u8]> {
        match self.reader.next_access_unit() {
            Ok(Some(picture)) => {
                self.picture = picture;
                Some(&self.picture)
            }
            Ok(None) => None,
            Err(e) => {
                log::error!("motion encoder: {e}");
                None
            }
        }
    }
    fn resolution(&self) -> (u32, u32) {
        self.mode.size
    }
    fn fps(&self) -> u32 {
        self.mode.fps
    }
}
impl Drop for MotionSource {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
