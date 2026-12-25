//! Own disposable desktops. Borrow explicit ones through their trusted sibling CLI.
use super::{
    Desktop, Result,
    acceptance::{self, Evidence},
    common::{
        binary,
        driver::{AutomationBackend, DesktopDriver, DriverConfig, ManagedChild},
    },
};
use serde::de::DeserializeOwned;
use std::{path::PathBuf, process::Command, time::Duration};
use tessera_desktop::{
    output::{OutputGeometry, OutputInfo},
    window::Window,
};
use tessera_primitives::{Point, Transform};
use tessera_protocol::FrameStatsSnapshot;

pub struct Session {
    owned: Option<DesktopDriver>,
    socket: PathBuf,
    display: PathBuf,
    pub connector: String,
    power: Option<acceptance::Power>,
    pub geometry: OutputGeometry,
}
impl Session {
    pub fn run(
        desktop: &Desktop,
        power: Option<&acceptance::Power>,
        exercise: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        let mut session = Self::open(desktop, power).map_err(|e| format!("open session: {e}"))?;
        exercise(&mut session)?;
        if let Some(driver) = session.owned {
            driver
                .check_presentation()
                .map_err(|e| format!("check presentation: {e}"))?;
            driver.quit().map_err(|e| format!("quit desktop: {e}"))?;
        } else {
            // A borrowed desktop is reused by the next case.
            session.wait_windows(|windows| windows.is_empty())?;
        }
        Ok(())
    }

    fn open(desktop: &Desktop, power: Option<&acceptance::Power>) -> Result<Self> {
        let spawn = |backend, spec: &str| -> Result<_> {
            let driver = DesktopDriver::spawn_isolated(DriverConfig {
                backend,
                output_spec: spec.into(),
                pace: Duration::ZERO,
            })?;
            let socket = driver.ipc_socket().to_owned();
            let display = driver.runtime_dir().join(driver.wayland_display());
            Ok((Some(driver), socket, display))
        };
        let (owned, socket, display) = match desktop {
            Desktop::Borrowed { socket, display } => (None, socket.clone(), display.clone()),
            Desktop::Drm => spawn(AutomationBackend::Drm, "")?,
            Desktop::Headless(spec) => spawn(
                AutomationBackend::Headless,
                spec.as_deref().unwrap_or("1280x720@60@1.0"),
            )?,
        };
        let mut session = Self {
            owned,
            socket,
            display,
            geometry: OutputGeometry::default(),
            connector: String::new(),
            power: power.cloned(),
        };
        let outputs = session.outputs()?;
        let [output] = outputs.as_slice() else {
            return Err("expected a single output".into());
        };
        if matches!(desktop, Desktop::Drm)
            && (output.connector != std::env::var("TESSERA_PROFILE_CONNECTOR")?
                || output.geometry.scale.as_f32() != 2.0)
        {
            return Err("DRM profile connector or scale mismatch".into());
        }
        session.connector.clone_from(&output.connector);
        session.geometry = output.geometry;
        if session.geometry.transform != Transform::Normal
            || session.geometry.logical_origin != (Point { x: 0, y: 0 })
            || !session.windows()?.is_empty()
        {
            return Err("use an empty single-output desktop at the origin without rotation".into());
        }
        Ok(session)
    }
    fn outputs(&mut self) -> Result<Vec<OutputInfo>> {
        match &mut self.owned {
            Some(driver) => Ok(driver.outputs()?),
            None => self.query(&["display", "list"], 5),
        }
    }
    pub fn check_environment(&mut self) -> Result<()> {
        let outputs = self.outputs()?;
        if !matches!(outputs.as_slice(), [o] if o.connector == self.connector && o.geometry == self.geometry)
        {
            return Err(Evidence::Incomplete("output topology or geometry changed".into()).into());
        }
        acceptance::check_power(self.power.as_ref())
    }
    pub fn client(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut cmd = Command::new(program);
        cmd.env_remove("WAYLAND_SOCKET")
            .env_remove("DISPLAY")
            .env("WAYLAND_DISPLAY", &self.display);
        cmd
    }
    fn query<T: DeserializeOwned>(&self, args: &[&str], seconds: u32) -> Result<T> {
        let mut cmd = Command::new(binary("tessera"));
        cmd.arg("--socket").arg(&self.socket).arg("-j").args(args);
        Ok(serde_json::from_slice(&ManagedChild::output(
            &mut cmd,
            Duration::from_secs(seconds.into()),
        )?)?)
    }
    pub fn diagnose(&self, seconds: u32) -> Result<tessera_telemetry::DiagnosisReport> {
        // A normal 30 Hz client on a 120 Hz panel trips AnyStutter.
        // Keep the scanout facets but measure for the full requested interval.
        let report: tessera_telemetry::DiagnosisReport = self.query(
            &[
                "diagnose",
                "pacing",
                "--duration",
                &seconds.to_string(),
                "--facets",
                "scanout,app_frame",
            ],
            seconds + 5,
        )?;
        if report.triggered || report.duration_ms < u64::from(seconds) * 1000 {
            return Err(Evidence::Incomplete(format!(
                "shortened measurement: {} ms for {seconds} s",
                report.duration_ms
            ))
            .into());
        }
        Ok(report)
    }
    pub fn windows(&mut self) -> Result<Vec<Window>> {
        match &mut self.owned {
            Some(driver) => Ok(driver.windows()?),
            None => self.query(&["window", "list"], 5),
        }
    }
    fn wait_windows(&mut self, ready: impl Fn(&[Window]) -> bool) -> Result<Vec<Window>> {
        for _ in 0..60 {
            let windows = self.windows()?;
            if ready(&windows) {
                return Ok(windows);
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        Err("desktop did not reach the expected window state".into())
    }

    pub fn wait_window(&mut self, accept: impl Fn(&Window) -> bool) -> Result<Window> {
        let mut windows = self.wait_windows(
            |windows| matches!(windows, [window] if window.transition.is_none() && accept(window)),
        )?;
        Ok(windows.remove(0))
    }

    pub fn frame(&mut self) -> Result<FrameStatsSnapshot> {
        #[derive(serde::Deserialize)]
        struct Stats {
            frame: FrameStatsSnapshot,
        }
        match &mut self.owned {
            Some(driver) => Ok(driver.frame_stats()?),
            None => Ok(self.query::<Stats>(&["system", "frame-stats"], 5)?.frame),
        }
    }
    pub fn image(&mut self) -> Result<tessera_image::RgbaImage> {
        if let Some(driver) = &mut self.owned {
            return Ok(driver.capture_output_image()?);
        }
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("capture.png");
        self.query::<serde_json::Value>(
            &[
                "display",
                "capture",
                path.to_str().ok_or("invalid capture path")?,
            ],
            6,
        )?;
        Ok(tessera_image::decode_file(path)?)
    }
}
