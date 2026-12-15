//! Offscreen headless backend for automated E2E testing and CI verification.
//!
//! Runs the full production compositor (Wayland server, IPC, shell, Optics
//! rendering, and display capture readback) without DRM/KMS, a physical seat,
//! or an outer Wayland compositor.

use std::fmt;
use std::os::fd::RawFd;
use std::time::Duration;

use tessera_desktop::output::{
    OutputGeometry, OutputInfo, OutputKind, OutputMode, OutputRole, OutputRoleSource, Scale,
};
use tessera_primitives::Size;
use tessera_primitives::input::{InputConfig, InputEvent, InputStatus};

use crate::Backend;

pub const HEADLESS_CONNECTOR: &str = "VIRTUAL-headless";

const DEFAULT_REFRESH_MHZ: u32 = 60_000;
const MIN_DIMENSION: u32 = 64;
const MAX_DIMENSION: u32 = 8192;
const MIN_REFRESH_HZ: u32 = 1;
const MAX_REFRESH_HZ: u32 = 1000;
const MIN_SCALE: f32 = 0.5;
const MAX_SCALE: f32 = 4.0;

/// Errors initializing or polling the headless backend.
#[derive(Debug)]
pub enum HeadlessError {
    InvalidOutputSpec(String),
}

impl fmt::Display for HeadlessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidOutputSpec(detail) => {
                write!(f, "invalid TESSERA_HEADLESS_OUTPUT specification: {detail}")
            }
        }
    }
}

impl std::error::Error for HeadlessError {}

/// Geometry and timing of the virtual headless output.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeadlessOutputSpec {
    pub width: u32,
    pub height: u32,
    pub refresh_mhz: u32,
    pub scale: f32,
}

impl HeadlessOutputSpec {
    /// Parse `WxH`, `WxH@Hz`, or `WxH@Hz@scale` (for example `1280x720@60@1.0`).
    pub fn parse(raw: &str) -> Result<Self, HeadlessError> {
        let trimmed = raw.trim();
        let mut parts = trimmed.split('@');
        let dims = parts
            .next()
            .ok_or_else(|| HeadlessError::InvalidOutputSpec("empty specification".into()))?;
        let (w_str, h_str) = dims.split_once('x').ok_or_else(|| {
            HeadlessError::InvalidOutputSpec(format!("expected WxH[@Hz[@scale]], got {trimmed:?}"))
        })?;
        let width: u32 = w_str.parse().map_err(|_| {
            HeadlessError::InvalidOutputSpec(format!("invalid width in {trimmed:?}"))
        })?;
        let height: u32 = h_str.parse().map_err(|_| {
            HeadlessError::InvalidOutputSpec(format!("invalid height in {trimmed:?}"))
        })?;
        if !(MIN_DIMENSION..=MAX_DIMENSION).contains(&width)
            || !(MIN_DIMENSION..=MAX_DIMENSION).contains(&height)
        {
            return Err(HeadlessError::InvalidOutputSpec(format!(
                "dimensions {width}x{height} outside {MIN_DIMENSION}..={MAX_DIMENSION}"
            )));
        }

        let refresh_mhz = match parts.next() {
            Some(hz_str) => {
                let hz: u32 = hz_str.parse().map_err(|_| {
                    HeadlessError::InvalidOutputSpec(format!("invalid refresh rate in {trimmed:?}"))
                })?;
                if !(MIN_REFRESH_HZ..=MAX_REFRESH_HZ).contains(&hz) {
                    return Err(HeadlessError::InvalidOutputSpec(format!(
                        "refresh rate {hz} Hz outside {MIN_REFRESH_HZ}..={MAX_REFRESH_HZ}"
                    )));
                }
                hz * 1000
            }
            None => DEFAULT_REFRESH_MHZ,
        };

        let scale = match parts.next() {
            Some(scale_str) => {
                let value: f32 = scale_str.parse().map_err(|_| {
                    HeadlessError::InvalidOutputSpec(format!("invalid scale in {trimmed:?}"))
                })?;
                if !value.is_finite() || !(MIN_SCALE..=MAX_SCALE).contains(&value) {
                    return Err(HeadlessError::InvalidOutputSpec(format!(
                        "scale {value} outside {MIN_SCALE}..={MAX_SCALE}"
                    )));
                }
                value
            }
            None => 1.0,
        };

        if parts.next().is_some() {
            return Err(HeadlessError::InvalidOutputSpec(format!(
                "unexpected extra '@' segment in {trimmed:?}"
            )));
        }

        Ok(Self {
            width,
            height,
            refresh_mhz,
            scale,
        })
    }

    fn logical_size(&self) -> Size {
        let w = ((self.width as f32) / self.scale).round().max(1.0) as i32;
        let h = ((self.height as f32) / self.scale).round().max(1.0) as i32;
        Size { w, h }
    }
}

/// Virtual offscreen compositor host.
pub struct HeadlessHost {
    spec: HeadlessOutputSpec,
    wakeup_fd: Option<RawFd>,
    input_status: InputStatus,
}

impl HeadlessHost {
    /// Open a headless virtual output, honoring `TESSERA_HEADLESS_OUTPUT` when set.
    pub fn open(default_width: i32, default_height: i32) -> Result<Self, HeadlessError> {
        let spec = match std::env::var("TESSERA_HEADLESS_OUTPUT") {
            Ok(raw) if !raw.trim().is_empty() => HeadlessOutputSpec::parse(&raw)?,
            _ => HeadlessOutputSpec {
                width: default_width.clamp(MIN_DIMENSION as i32, MAX_DIMENSION as i32) as u32,
                height: default_height.clamp(MIN_DIMENSION as i32, MAX_DIMENSION as i32) as u32,
                refresh_mhz: DEFAULT_REFRESH_MHZ,
                scale: 1.0,
            },
        };
        Ok(Self {
            spec,
            wakeup_fd: None,
            input_status: InputStatus::default(),
        })
    }

    /// Create an offscreen Vulkan surface; `Engine::new` prepares detachable
    /// readback staging so IPC display captures return real rendered pixels.
    pub fn create_surface(
        &self,
        device: &optics_gfx::Device,
    ) -> Result<optics_gfx::Surface, optics_gfx::Error> {
        optics_gfx::Surface::offscreen(device, self.spec.width, self.spec.height)
    }

    fn poll_wakeup(&self, timeout_ms: i32) -> bool {
        let Some(fd) = self.wakeup_fd else {
            if timeout_ms > 0 {
                std::thread::sleep(Duration::from_millis((timeout_ms as u64).min(16)));
            }
            return true;
        };
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: `pfd` points to a valid single `pollfd` struct for the duration of the syscall.
        let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
        if rc < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() != std::io::ErrorKind::Interrupted {
                log::warn!("headless: poll failed: {err}");
            }
        }
        true
    }
}

impl Backend for HeadlessHost {
    fn size(&self) -> Size {
        self.spec.logical_size()
    }

    fn physical_size(&self) -> (u32, u32) {
        (self.spec.width, self.spec.height)
    }

    fn scale(&self) -> f32 {
        self.spec.scale
    }

    fn output_infos(&self) -> Vec<OutputInfo> {
        let mode = OutputMode {
            width: self.spec.width as i32,
            height: self.spec.height as i32,
            refresh_mhz: self.spec.refresh_mhz,
        };
        vec![OutputInfo {
            connector: HEADLESS_CONNECTOR.to_owned(),
            geometry: OutputGeometry {
                mode,
                scale: Scale(self.spec.scale),
                transform: tessera_primitives::Transform::Normal,
                logical_origin: tessera_primitives::Point::default(),
                logical_size_override: None,
            },
            kind: OutputKind::Virtual,
            available_modes: vec![mode],
            color_caps: tessera_primitives::edid::EdidColorCapabilities::default(),
            role: OutputRole::Extend,
            role_source: OutputRoleSource::Auto,
            vrr: Default::default(),
            scanout_device: Default::default(),
        }]
    }

    fn set_input_config(&mut self, config: InputConfig) -> InputStatus {
        self.input_status.touchpad.config = config.touchpad;
        self.input_status.mouse.config = config.mouse;
        self.input_status.keyboard = config.keyboard;
        self.input_status.clone()
    }

    fn input_status(&self) -> InputStatus {
        self.input_status.clone()
    }

    fn dispatch(&mut self) -> bool {
        self.poll_wakeup(-1)
    }

    fn dispatch_nonblocking(&mut self) -> bool {
        true
    }

    fn dispatch_timeout(&mut self, timeout: Duration) -> bool {
        let ms = timeout.as_millis().min(i32::MAX as u128) as i32;
        self.poll_wakeup(ms)
    }

    fn set_wakeup_fd(&mut self, fd: RawFd) {
        self.wakeup_fd = Some(fd);
    }

    fn take_input(&mut self) -> Vec<InputEvent> {
        Vec::new()
    }

    fn take_resize(&mut self) -> Option<Size> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::fd::AsRawFd;

    #[test]
    fn parses_valid_output_specs_and_computes_logical_size() {
        let basic = HeadlessOutputSpec::parse("1920x1080").unwrap();
        assert_eq!(basic.width, 1920);
        assert_eq!(basic.height, 1080);
        assert_eq!(basic.refresh_mhz, 60_000);
        assert_eq!(basic.scale, 1.0);
        assert_eq!(basic.logical_size(), Size { w: 1920, h: 1080 });

        let scaled = HeadlessOutputSpec::parse("2560x1440@120@2.0").unwrap();
        assert_eq!(scaled.refresh_mhz, 120_000);
        assert_eq!(scaled.scale, 2.0);
        assert_eq!(scaled.logical_size(), Size { w: 1280, h: 720 });
    }

    #[test]
    fn rejects_invalid_output_specs() {
        for raw in [
            "",
            "1280",
            "32x32",
            "1280x720@0",
            "1280x720@60@0.0",
            "1280x720@60@10.0",
            "1280x720@60@1.0@extra",
            "axb",
        ] {
            assert!(
                HeadlessOutputSpec::parse(raw).is_err(),
                "expected {raw:?} to fail"
            );
        }
    }

    #[test]
    fn dispatch_timeout_wakes_immediately_on_wakeup_fd() {
        let (read_fd, mut write_fd) = std::io::pipe().unwrap();
        let mut host = HeadlessHost {
            spec: HeadlessOutputSpec {
                width: 1280,
                height: 720,
                refresh_mhz: 60_000,
                scale: 1.0,
            },
            wakeup_fd: None,
            input_status: InputStatus::default(),
        };
        host.set_wakeup_fd(read_fd.as_raw_fd());
        write_fd.write_all(&[1]).unwrap();
        let start = std::time::Instant::now();
        assert!(host.dispatch_timeout(Duration::from_secs(5)));
        assert!(start.elapsed() < Duration::from_millis(200));
        assert_eq!(host.output_infos()[0].connector, HEADLESS_CONNECTOR);
        assert!(tessera_desktop::output::valid_virtual_connector_name(
            &host.output_infos()[0].connector
        ));
        assert_eq!(host.output_infos()[0].kind, OutputKind::Virtual);
    }
}
