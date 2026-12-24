//! First-class desktop automation driver for end-to-end testing of the real
//! `tessera` compositor binary.
//!
//! By default the driver launches `tessera` with `TESSERA_BACKEND=headless`
//! (offscreen Vulkan/Lavapipe, zero host display dependencies, CI-ready).
//! Set `TESSERA_AUTOMATION_BACKEND=nested` (optionally with
//! `TESSERA_AUTOMATION_PACE_MS=250`) to watch the exact same automation
//! scenario execute visually inside a nested window on your desktop.

use std::fs;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use tessera_desktop::notify::Notification;
use tessera_desktop::output::{OutputInfo, OutputMode, Scale, VirtualOutputSpec};
use tessera_desktop::window::{Window, WindowId};
use tessera_desktop::workspace::{Switch, WorkspaceId, WorkspaceSnapshot};
use tessera_image::RgbaImage;
use tessera_ipc::{Client, StreamMessage};
use tessera_primitives::input::SyntheticInputAction;
use tessera_primitives::stream::StreamPixelFormat;
use tessera_primitives::{Point, Rect};
use tessera_protocol::{
    Command as IpcCommand, ConnectionCapabilities, Event as IpcEvent, FrameStatsSnapshot,
    LOCAL_OWNER_ADMIN_SCOPE, LOCAL_PORTAL_SCOPE, LOCAL_SETTINGS_SCOPE,
    OutputInfo as WireOutputInfo, StreamTarget,
};

use crate::common::poll::wait_until;

/// Presentation backend used by [`DesktopDriver`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutomationBackend {
    Headless,
    Nested,
    /// Only constructed by an explicitly selected profile. Never inferred
    /// by from_env for ordinary desktop automation.
    Drm,
}

impl AutomationBackend {
    pub fn from_env() -> Self {
        match std::env::var("TESSERA_AUTOMATION_BACKEND").as_deref() {
            Ok("nested") => Self::Nested,
            _ => Self::Headless,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Headless => "headless",
            Self::Nested => "nested",
            Self::Drm => "drm",
        }
    }
}

/// Launch configuration for a disposable isolated compositor session.
#[derive(Debug, Clone)]
pub struct DriverConfig {
    pub backend: AutomationBackend,
    pub output_spec: String,
    pub pace: Duration,
}

impl Default for DriverConfig {
    fn default() -> Self {
        let pace_ms = std::env::var("TESSERA_AUTOMATION_PACE_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);
        Self {
            backend: AutomationBackend::from_env(),
            output_spec: "1280x720@60".to_owned(),
            pace: Duration::from_millis(pace_ms),
        }
    }
}

/// RAII guard for a first-party child process spawned by [`DesktopDriver`].
/// Automatically kills and reaps the process on drop so test panics never leak
/// orphaned desktop clients.
pub struct ManagedChild {
    group: bool,
    child: Option<Child>,
}

impl ManagedChild {
    pub fn spawn(command: &mut Command) -> io::Result<Self> {
        Ok(Self {
            child: Some(command.spawn()?),
            group: false,
        })
    }

    /// External applications may spawn helpers. Signal only a group that we
    /// created, while the child PID is still reserved by the kernel.
    pub fn spawn_group(command: &mut Command) -> io::Result<Self> {
        use std::os::unix::process::CommandExt;
        let mut child = Self::spawn(command.process_group(0))?;
        child.group = true;
        Ok(child)
    }

    pub fn id(&self) -> io::Result<u32> {
        self.child
            .as_ref()
            .map(Child::id)
            .ok_or_else(|| io::Error::other("child already reaped"))
    }

    /// Commands with large replies cannot wait for exit with an undrained pipe.
    pub fn output(command: &mut Command, timeout: Duration) -> io::Result<Vec<u8>> {
        use std::io::{Read, Seek};
        let mut file = tempfile::tempfile()?;
        let mut child = Self::spawn(command.stdout(file.try_clone()?).stdin(Stdio::null()))?;
        let status = child.wait_exit(timeout)?;
        if !status.success() {
            return Err(io::Error::other(format!(
                "{command:?} exited with {status}"
            )));
        }
        file.rewind()?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    /// Wait up to `timeout` for the child to exit cleanly, returning both its
    /// exit status and any captured stderr output.
    pub fn wait_exit_with_stderr(&mut self, timeout: Duration) -> io::Result<(ExitStatus, String)> {
        let Some(child) = self.child.as_mut() else {
            return Err(io::Error::other("child process already reaped"));
        };
        let exited = wait_until(timeout, || child.try_wait().ok().flatten().is_some());
        if !exited {
            let stderr = self.kill_and_read_stderr();
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("child process did not exit within {timeout:?}:\n{stderr}"),
            ));
        }
        let child = self
            .child
            .take()
            .ok_or_else(|| io::Error::other("child process disappeared before wait"))?;
        let output = child.wait_with_output()?;
        Ok((
            output.status,
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ))
    }

    /// Wait up to `timeout` for the child to exit cleanly.
    pub fn wait_exit(&mut self, timeout: Duration) -> io::Result<ExitStatus> {
        self.wait_exit_with_stderr(timeout)
            .map(|(status, _)| status)
    }

    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        match self.child.as_mut() {
            Some(child) => child.try_wait(),
            None => Ok(None),
        }
    }

    fn take_child(&mut self) -> Option<Child> {
        self.child.take()
    }

    /// Forcefully terminate the child and collect any captured stderr output.
    pub fn kill_and_read_stderr(&mut self) -> String {
        let Some(mut child) = self.child.take() else {
            return String::new();
        };
        let _ = child.kill();
        child
            .wait_with_output()
            .map(|o| String::from_utf8_lossy(&o.stderr).into_owned())
            .unwrap_or_default()
    }
}

impl Drop for ManagedChild {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            if self.group && matches!(child.try_wait(), Ok(None)) {
                let group = -(child.id() as i32);
                // SAFETY: process_group(0) made this live child the group leader.
                unsafe {
                    libc::kill(group, libc::SIGTERM);
                }
                if wait_until(Duration::from_secs(3), || {
                    matches!(child.try_wait(), Ok(Some(_)))
                }) {
                    return;
                }
                // SAFETY: the group leader is still unreaped.
                unsafe {
                    libc::kill(group, libc::SIGKILL);
                }
            }
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// High-level automation handle driving a real `tessera` compositor process
/// through its production IPC and Wayland sockets.
pub struct DesktopDriver {
    _root: tempfile::TempDir,
    _session_bus: Option<crate::common::dbus::PrivateBus>,
    runtime_dir: PathBuf,
    config_dir: PathBuf,
    data_dir: PathBuf,
    state_dir: PathBuf,
    ipc_socket: PathBuf,
    log_path: PathBuf,
    wayland_display: String,
    primary_connector: String,
    primary_scale: f32,
    pace: Duration,
    child: Option<Child>,
    client: Client,
    events: Client,
    event_log: Vec<IpcEvent>,
}

/// The profile never switches seats or starts a second session on a graphical VT.
fn drm_output_config() -> io::Result<String> {
    let session = std::env::var("XDG_SESSION_ID").map_err(io::Error::other)?;
    let tty = fs::read_to_string("/sys/class/tty/tty0/active")?;
    let status = Command::new("loginctl")
        .args(["show-session", &session])
        .output()?;
    let info = String::from_utf8_lossy(&status.stdout);
    let uid = fs::metadata("/proc/self")?.uid();
    if !status.status.success()
        || ![
            "Active=yes",
            "Type=tty",
            "Remote=no",
            "LockedHint=no",
            &format!("TTY={}", tty.trim()),
            &format!("User={uid}"),
        ]
        .iter()
        .all(|field| info.lines().any(|line| line == *field))
    {
        return Err(io::Error::other(
            "DRM profile needs an active local text login",
        ));
    }
    let connector = std::env::var("TESSERA_PROFILE_CONNECTOR").map_err(io::Error::other)?;
    if connector.is_empty()
        || !connector
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err(io::Error::other("invalid DRM connector"));
    }
    Ok(format!(
        "[[output]]\nconnector = \"{connector}\"\nscale = 2.0\nvrr = \"off\"\n"
    ))
}

impl DesktopDriver {
    /// Start an isolated `tessera` compositor instance and connect a typed
    /// owner-admin IPC client authorized via the disposable session config.
    pub fn spawn(config: DriverConfig) -> io::Result<Self> {
        Self::spawn_on(config, None, false)
    }

    /// A fresh session bus for reproducible media tests with isolated caches.
    pub fn spawn_isolated(config: DriverConfig) -> io::Result<Self> {
        Self::spawn_on(config, None, true)
    }

    /// Route host Wayland input and presentation through a private parent
    /// compositor without changing the test process's environment.
    pub fn spawn_nested(&self) -> io::Result<Self> {
        Self::spawn_on(
            DriverConfig {
                backend: AutomationBackend::Nested,
                ..DriverConfig::default()
            },
            Some(self.runtime_dir.join(&self.wayland_display)),
            false,
        )
    }

    fn spawn_on(
        config: DriverConfig,
        parent: Option<PathBuf>,
        private_bus: bool,
    ) -> io::Result<Self> {
        let native = config.backend == AutomationBackend::Drm;
        let output_config = if native {
            drm_output_config()?
        } else {
            String::new()
        };
        let root = tempfile::Builder::new().prefix("tessera-auto-").tempdir()?;
        let runtime_dir = root.path().join("run");
        let config_dir = root.path().join("cfg");
        let data_dir = root.path().join("data");
        let state_dir = root.path().join("state");
        for dir in [&runtime_dir, &config_dir, &data_dir, &state_dir] {
            fs::create_dir_all(dir)?;
        }

        // Authorize only this test binary (owner-admin) and the sibling
        // first-party `tessera-settings` binary inside the disposable session
        // config, exercising production ADR-0128 in both debug and release runs.
        let exe = std::env::current_exe()?.canonicalize()?;
        let tessera_cfg_dir = config_dir.join("tessera");
        fs::create_dir_all(&tessera_cfg_dir)?;
        let escape_toml = |p: &Path| {
            p.to_string_lossy()
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
        };
        let exe_escaped = escape_toml(&exe);
        let mut admin_bins = vec![format!("\"{exe_escaped}\"")];
        if let Ok(cli_bin) = crate::common::binary("tessera").canonicalize() {
            let cli_escaped = escape_toml(&cli_bin);
            if cli_escaped != exe_escaped {
                admin_bins.push(format!("\"{cli_escaped}\""));
            }
        }
        let settings_line = crate::common::binary("tessera-settings")
            .canonicalize()
            .ok()
            .map(|p| format!("{LOCAL_SETTINGS_SCOPE} = [\"{}\"]\n", escape_toml(&p)))
            .unwrap_or_default();
        fs::write(
            tessera_cfg_dir.join("config.toml"),
            format!(
                "schema_version = 2\n{output_config}\n[ipc.scope_executables]\n{LOCAL_OWNER_ADMIN_SCOPE} = [{}]\n{LOCAL_PORTAL_SCOPE} = [\"{exe_escaped}\"]\n{settings_line}",
                admin_bins.join(", ")
            ),
        )?;

        let ipc_socket = runtime_dir.join("tessera.sock");
        // Only an explicit trace directory retains logs after the session.
        // Each nested process needs its own timeline and frame ID namespace.
        let (log_file, log_path, log_filter) = if let Some(dir) =
            std::env::var_os("TESSERA_AUTOMATION_TRACE_DIR")
        {
            fs::create_dir_all(&dir)?;
            let (file, path) = tempfile::Builder::new()
                .prefix(config.backend.as_str())
                .suffix(".log")
                .tempfile_in(&dir)?
                .keep()?;
            eprintln!("compositor trace {}", path.display());
            (
                file,
                path,
                if native {
                    if std::env::var_os("TESSERA_PROFILE_DETAIL").is_some() {
                        "warn,tessera::cpu_frame=trace,tessera::scanout=trace,tessera::flip_detail=trace,tessera::gpu_frame=trace,tessera::app_frame=trace,tessera::shell_frame=trace"
                    } else {
                        "warn,tessera::cpu_frame=trace,tessera::scanout=trace"
                    }
                } else {
                    "warn,tessera::cpu_frame=trace,tessera::gpu_frame=trace,tessera::pacing=trace,tessera::app_frame=trace,tessera::shell_frame=trace"
                },
            )
        } else {
            let path = root.path().join("compositor.log");
            (fs::File::create(&path)?, path, "info")
        };
        let log_err = log_file.try_clone()?;

        let mut cmd = Command::new(crate::common::binary("tessera"));
        cmd.env("XDG_RUNTIME_DIR", &runtime_dir)
            .env("XDG_CONFIG_HOME", &config_dir)
            .env("XDG_DATA_HOME", &data_dir)
            .env("XDG_STATE_HOME", &state_dir)
            .env("TESSERA_IPC_SOCKET", &ipc_socket)
            .env("TESSERA_BACKEND", config.backend.as_str())
            .env("TESSERA_PREVIEW", "")
            .env("RUST_LOG", log_filter)
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .env_remove("WAYLAND_SOCKET")
            .stdin(Stdio::null())
            .stdout(Stdio::from(log_file))
            .stderr(Stdio::from(log_err));
        if native {
            cmd.env_remove("WAYLAND_DISPLAY")
                .env_remove("DISPLAY")
                .env_remove("TESSERA_PREVIEW")
                .env_remove("TESSERA_HEADLESS_OUTPUT")
                .env("XDG_CACHE_HOME", root.path().join("cache"))
                .env("LIBSEAT_BACKEND", "logind");
        } else if config.backend == AutomationBackend::Headless {
            cmd.env("TESSERA_HEADLESS_OUTPUT", &config.output_spec)
                .env_remove("WAYLAND_DISPLAY")
                .env_remove("DISPLAY");
        } else if let Some(socket) = parent {
            cmd.env("WAYLAND_DISPLAY", socket);
        } else if let Some(display) = std::env::var_os("WAYLAND_DISPLAY") {
            // `XDG_RUNTIME_DIR` was overridden to the isolated temp dir above;
            // resolve a relative host `WAYLAND_DISPLAY` (e.g. `wayland-0`) to
            // its absolute host socket path so the nested backend can connect.
            let display_path = PathBuf::from(&display);
            if !display_path.is_absolute()
                && let Some(host_runtime) = std::env::var_os("XDG_RUNTIME_DIR")
            {
                cmd.env(
                    "WAYLAND_DISPLAY",
                    PathBuf::from(host_runtime).join(display_path),
                );
            }
        }

        let session_bus = if native || private_bus {
            cmd.env("XDG_CACHE_HOME", root.path().join("cache"));
            let bus = crate::common::dbus::PrivateBus::start().ok_or_else(|| {
                io::Error::other("isolated profile requires a private dbus-daemon")
            })?;
            cmd.env("DBUS_SESSION_BUS_ADDRESS", bus.address());
            Some(bus)
        } else {
            None
        };
        let mut child = ManagedChild::spawn(&mut cmd)?;

        let mut early_exit: Option<ExitStatus> = None;
        let ready = wait_until(Duration::from_secs(12), || {
            if let Ok(Some(status)) = child.try_wait() {
                early_exit = Some(status);
                return true;
            }
            ipc_socket.exists() && find_wayland_socket(&runtime_dir).is_some()
        });
        if let Some(status) = early_exit {
            let log = fs::read_to_string(&log_path).unwrap_or_default();
            return Err(io::Error::other(format!(
                "tessera exited during startup ({status}):\n{log}"
            )));
        }
        if !ready {
            let log = fs::read_to_string(&log_path).unwrap_or_default();
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("tessera did not publish IPC/Wayland sockets in time:\n{log}"),
            ));
        }

        let wayland_display = find_wayland_socket(&runtime_dir).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "missing Wayland socket in runtime dir",
            )
        })?;

        let caps = ConnectionCapabilities {
            query: true,
            control: true,
            input: true,
            session: true,
            interaction_domain: false,
        };
        let mut client = Client::connect_scoped_with_timeout(
            &ipc_socket,
            caps,
            LOCAL_OWNER_ADMIN_SCOPE,
            Duration::from_secs(5),
        )?;
        client.set_io_timeout(Some(Duration::from_secs(8)))?;

        // Wait for the compositor's first loop tick to publish its output
        // topology (sockets may bind slightly before initial outputs appear).
        let mut primary: Option<(String, f32)> = None;
        let outputs_ready = wait_until(Duration::from_secs(6), || {
            if let Ok(outputs) = client.outputs()
                && let Some(first) = outputs.first()
            {
                primary = Some((first.connector.clone(), first.geometry.scale.as_f32()));
                return true;
            }
            false
        });
        let Some((primary_connector, primary_scale)) = primary.filter(|_| outputs_ready) else {
            let log = fs::read_to_string(&log_path).unwrap_or_default();
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("compositor started with zero outputs:\n{log}"),
            ));
        };

        let mut events = Client::connect_scoped_with_timeout(
            &ipc_socket,
            ConnectionCapabilities {
                query: true,
                ..ConnectionCapabilities::default()
            },
            LOCAL_OWNER_ADMIN_SCOPE,
            Duration::from_secs(5),
        )?;
        events.set_io_timeout(Some(Duration::from_secs(5)))?;
        events.subscribe()?;

        Ok(Self {
            _root: root,
            _session_bus: session_bus,
            runtime_dir,
            config_dir,
            data_dir,
            state_dir,
            ipc_socket,
            log_path,
            wayland_display,
            primary_connector,
            primary_scale,
            pace: config.pace,
            child: child.take_child(),
            client,
            events,
            event_log: Vec::new(),
        })
    }

    pub fn runtime_dir(&self) -> &Path {
        &self.runtime_dir
    }

    pub fn ipc_socket(&self) -> &Path {
        &self.ipc_socket
    }

    pub fn compositor_pid(&self) -> Option<u32> {
        self.child.as_ref().map(Child::id)
    }

    /// Spawn a first-party Tessera binary (such as `tessera-settings`) wired
    /// directly into this isolated compositor's Wayland and IPC sockets.
    pub fn spawn_first_party(&self, binary_name: &str, args: &[&str]) -> io::Result<ManagedChild> {
        let mut cmd = Command::new(crate::common::binary(binary_name));
        cmd.args(args)
            .env("XDG_RUNTIME_DIR", &self.runtime_dir)
            .env("XDG_CONFIG_HOME", &self.config_dir)
            .env("XDG_DATA_HOME", &self.data_dir)
            .env("XDG_STATE_HOME", &self.state_dir)
            .env("WAYLAND_DISPLAY", &self.wayland_display)
            .env("TESSERA_IPC_SOCKET", &self.ipc_socket)
            .env("RUST_LOG", "info")
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_SOCKET")
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        ManagedChild::spawn(&mut cmd)
    }

    /// Run the real `tessera` CLI binary against this isolated session and
    /// return its stdout on exit status 0.
    pub fn run_cli(&self, args: &[&str]) -> io::Result<String> {
        let output = Command::new(crate::common::binary("tessera"))
            .args(args)
            .env("XDG_RUNTIME_DIR", &self.runtime_dir)
            .env("XDG_CONFIG_HOME", &self.config_dir)
            .env("XDG_DATA_HOME", &self.data_dir)
            .env("XDG_STATE_HOME", &self.state_dir)
            .env("TESSERA_IPC_SOCKET", &self.ipc_socket)
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_SOCKET")
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .stdin(Stdio::null())
            .output()?;
        if !output.status.success() {
            return Err(io::Error::other(format!(
                "tessera {:?} exited with {}:\n{}",
                args,
                output.status,
                String::from_utf8_lossy(&output.stderr)
            )));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// Run `tessera --json <args...>` against this isolated session and parse
    /// its stdout strictly as JSON.
    pub fn run_cli_json(&self, args: &[&str]) -> io::Result<serde_json::Value> {
        let mut full_args = Vec::with_capacity(args.len() + 1);
        full_args.push("--json");
        full_args.extend_from_slice(args);
        let raw = self.run_cli(&full_args)?;
        serde_json::from_str(&raw).map_err(|err| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("tessera {full_args:?} emitted invalid JSON ({err}): {raw}"),
            )
        })
    }

    pub fn wayland_display(&self) -> &str {
        &self.wayland_display
    }

    pub fn primary_connector(&self) -> &str {
        &self.primary_connector
    }

    pub fn primary_scale(&self) -> f32 {
        self.primary_scale
    }

    pub fn trace_offset(&self) -> io::Result<u64> {
        Ok(fs::metadata(&self.log_path)?.len())
    }

    /// Keep startup diagnostics in the source log. Only the child timeline
    /// after warmup belongs to the profile, including delayed GPU queries.
    pub fn save_profile_trace(&self, start: u64, profile: &serde_json::Value) -> io::Result<()> {
        use std::io::{Read, Seek, SeekFrom, Write};
        if std::env::var_os("TESSERA_AUTOMATION_TRACE_DIR").is_some() {
            let mut source = fs::File::open(&self.log_path)?;
            let len = source
                .metadata()?
                .len()
                .checked_sub(start)
                .ok_or_else(|| io::Error::other("trace truncated"))?;
            source.seek(SeekFrom::Start(start))?;
            let path = self.log_path.with_extension("sample");
            // Publish the workload and its trace together, after the bounded
            // copy succeeds. The original log remains available on failure.
            let mut sample = tempfile::NamedTempFile::new_in(
                path.parent()
                    .ok_or_else(|| io::Error::other("missing trace directory"))?,
            )?;
            writeln!(sample, "vista-profile-v1 {profile}")?;
            if io::copy(&mut source.take(len), &mut sample)? != len {
                return Err(io::Error::other("incomplete profile trace"));
            }
            sample.persist_noclobber(&path)?;
            eprintln!("profile trace {}", path.display());
        }
        Ok(())
    }

    pub fn compositor_log(&self) -> String {
        fs::read_to_string(&self.log_path).unwrap_or_default()
    }

    /// Check the complete recording including startup. A later successful
    /// frame can conceal a rejected render in a rolling telemetry window.
    pub fn check_presentation(&self) -> io::Result<()> {
        use std::io::BufRead;
        let log = fs::File::open(&self.log_path)?;
        let length = log.metadata()?.len();
        let mut reader = std::io::BufReader::new(std::io::Read::take(log, length));
        let mut line = String::new();
        while reader.read_line(&mut line)? > 0 {
            if line.contains("compositor: presentation error:")
                || line.contains("compositor: shell chrome render failed:")
            {
                return Err(io::Error::other(line));
            }
            line.clear();
        }
        Ok(())
    }

    pub fn assert_no_presentation_errors(&self) {
        if let Err(error) = self.check_presentation() {
            panic!("{error}");
        }
    }

    fn step_pause(&self) {
        if !self.pace.is_zero() {
            std::thread::sleep(self.pace);
        }
    }

    pub fn outputs(&mut self) -> io::Result<Vec<OutputInfo>> {
        self.client.outputs()
    }

    pub fn windows(&mut self) -> io::Result<Vec<Window>> {
        self.client.windows()
    }

    pub fn all_windows(&mut self) -> io::Result<Vec<Window>> {
        self.client.all_windows()
    }

    pub fn workspaces(&mut self) -> io::Result<WorkspaceSnapshot> {
        self.client.workspaces()
    }

    pub fn notifications(&mut self) -> io::Result<Vec<Notification>> {
        self.client.notifications()
    }

    pub fn frame_stats(&mut self) -> io::Result<FrameStatsSnapshot> {
        self.client.frame_stats()
    }

    fn drain_events(&mut self) -> io::Result<()> {
        let fd = self.events.as_raw_fd();
        loop {
            let mut pfd = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            let rc = unsafe { libc::poll(&mut pfd, 1, 0) };
            if rc < 0 {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(err);
            }
            if rc == 0 {
                return Ok(());
            }
            if (pfd.revents & libc::POLLIN) != 0 {
                match self.events.next_event() {
                    Ok(ev) => self.event_log.push(ev),
                    Err(err) => {
                        return Err(io::Error::new(
                            err.kind(),
                            format!(
                                "compositor IPC event stream failed ({err}):\n{}",
                                self.compositor_log()
                            ),
                        ));
                    }
                }
            } else if (pfd.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL)) != 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    format!(
                        "compositor IPC event stream closed (revents={:#x}):\n{}",
                        pfd.revents,
                        self.compositor_log()
                    ),
                ));
            } else {
                return Ok(());
            }
        }
    }

    fn wait_event_tick(&mut self, max_wait: Duration) -> io::Result<()> {
        let ms = max_wait.as_millis().clamp(1, i32::MAX as u128) as i32;
        let mut pfd = libc::pollfd {
            fd: self.events.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let rc = unsafe { libc::poll(&mut pfd, 1, ms) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                return Ok(());
            }
            return Err(err);
        }
        if rc > 0 {
            self.drain_events()?;
        }
        Ok(())
    }

    /// Return all compositor-pushed IPC events observed on this driver's
    /// production `Request::Subscribe` lane so far.
    pub fn received_events(&mut self) -> io::Result<&[IpcEvent]> {
        self.drain_events()?;
        Ok(&self.event_log)
    }

    /// Event-driven wait: wakes immediately on pushed compositor IPC events
    /// (`libc::poll` on the subscribed socket) and fails fast if the compositor
    /// closes the event stream, with a bounded fallback tick for pull-only
    /// checks such as pixel readback or `frame_stats`.
    pub fn wait_for<T, F>(&mut self, timeout: Duration, label: &str, mut check: F) -> io::Result<T>
    where
        F: FnMut(&mut Self) -> io::Result<Option<T>>,
    {
        let deadline = Instant::now() + timeout;
        loop {
            self.drain_events()?;
            if let Some(value) = check(self)? {
                return Ok(value);
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("timed out waiting for {label}"),
                ));
            }
            let slice = (deadline - now).min(Duration::from_millis(50));
            self.wait_event_tick(slice)?;
        }
    }

    /// Poll until a window satisfies `predicate` or return `TimedOut`.
    pub fn wait_for_window<F>(&mut self, timeout: Duration, mut predicate: F) -> io::Result<Window>
    where
        F: FnMut(&Window) -> bool,
    {
        self.wait_for(timeout, "matching window", |driver| {
            Ok(driver.all_windows()?.into_iter().find(&mut predicate))
        })
    }

    /// Poll until the window with `id` is no longer present in `all_windows`.
    pub fn wait_for_window_gone(&mut self, id: WindowId, timeout: Duration) -> io::Result<()> {
        self.wait_for(timeout, "window removal", |driver| {
            let still_present = driver.all_windows()?.iter().any(|w| w.id == id);
            Ok((!still_present).then_some(()))
        })
    }

    /// Return the active workspace ID on the primary output.
    pub fn active_workspace_id(&mut self) -> io::Result<WorkspaceId> {
        self.workspaces()?
            .outputs
            .first()
            .and_then(|o| o.current)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no active workspace"))
    }

    pub fn focus(&mut self, id: WindowId) -> io::Result<()> {
        let res = self.client.command(IpcCommand::Focus { id, reveal: true });
        self.step_pause();
        res
    }

    pub fn move_resize(&mut self, id: WindowId, rect: Rect) -> io::Result<()> {
        let res = self.client.set_window_geometry(id, rect);
        self.step_pause();
        res
    }

    pub fn set_maximized(&mut self, id: WindowId, maximized: bool) -> io::Result<()> {
        let res = self
            .client
            .command(IpcCommand::SetMaximized { id, maximized });
        self.step_pause();
        res
    }

    pub fn set_fullscreen(&mut self, id: WindowId, fullscreen: bool) -> io::Result<()> {
        let res = self
            .client
            .command(IpcCommand::SetFullscreen { id, fullscreen });
        self.step_pause();
        res
    }

    pub fn minimize(&mut self, id: WindowId) -> io::Result<()> {
        let res = self.client.command(IpcCommand::Minimize { id });
        self.step_pause();
        res
    }

    pub fn close(&mut self, id: WindowId) -> io::Result<()> {
        let res = self.client.command(IpcCommand::Close { id });
        self.step_pause();
        res
    }

    pub fn switch_workspace(&mut self, dir: Switch) -> io::Result<()> {
        let res = self.client.switch_workspace(dir);
        self.step_pause();
        res
    }

    pub fn move_to_workspace(
        &mut self,
        window: WindowId,
        workspace: WorkspaceId,
    ) -> io::Result<()> {
        let res = self
            .client
            .command(IpcCommand::MoveToWorkspace { window, workspace });
        self.step_pause();
        res
    }

    pub fn toggle_vista(&mut self) -> io::Result<()> {
        let res = self.client.command(IpcCommand::ToggleVista);
        self.step_pause();
        res
    }

    pub fn notify(&mut self, summary: &str, body: &str) -> io::Result<()> {
        let res = self
            .client
            .notify(summary, body, Some("org.tessera.Automation".to_owned()));
        self.step_pause();
        res
    }

    /// Create a dynamic virtual extend output (`VIRTUAL-*`, ADR-0186).
    pub fn create_virtual_output(&mut self, spec: VirtualOutputSpec) -> io::Result<WireOutputInfo> {
        let res = self.client.create_virtual_output(spec);
        self.step_pause();
        res
    }

    /// Resize, rescale, or reposition a live virtual extend output.
    pub fn resize_virtual_output(
        &mut self,
        connector: &str,
        mode: OutputMode,
        scale: Option<Scale>,
        logical_origin: Option<Point>,
    ) -> io::Result<WireOutputInfo> {
        let res =
            self.client
                .resize_virtual_output(connector.to_owned(), mode, scale, logical_origin);
        self.step_pause();
        res
    }

    /// Destroy a live virtual extend output.
    pub fn destroy_virtual_output(&mut self, connector: &str) -> io::Result<String> {
        let res = self.client.destroy_virtual_output(connector.to_owned());
        self.step_pause();
        res
    }

    /// Inject synthetic pointer/keyboard actions on an explicit output connector
    /// in output-local logical coordinates (`InjectOutputInput`, ADR-0186).
    pub fn inject_input_on(
        &mut self,
        connector: &str,
        actions: Vec<SyntheticInputAction>,
    ) -> io::Result<()> {
        let res = self
            .client
            .inject_output_input(connector.to_owned(), actions);
        self.step_pause();
        res
    }

    /// Inject synthetic pointer/keyboard actions on the primary output via the
    /// production `InjectOutputInput` IPC path.
    pub fn inject_output_input(&mut self, actions: Vec<SyntheticInputAction>) -> io::Result<()> {
        let connector = self.primary_connector.clone();
        self.inject_input_on(&connector, actions)
    }

    pub fn move_pointer(&mut self, x: i32, y: i32) -> io::Result<()> {
        self.inject_output_input(vec![SyntheticInputAction::PointerMove {
            position: Point { x, y },
        }])
    }

    pub fn click_output(&mut self, x: i32, y: i32) -> io::Result<()> {
        let connector = self.primary_connector.clone();
        self.click_on(&connector, x, y)
    }

    pub fn click_on(&mut self, connector: &str, x: i32, y: i32) -> io::Result<()> {
        self.inject_input_on(
            connector,
            vec![SyntheticInputAction::Click {
                position: Point { x, y },
                button: 0x110, // Linux BTN_LEFT
            }],
        )
    }

    pub fn press_key(&mut self, evdev_code: u32) -> io::Result<()> {
        self.inject_output_input(vec![SyntheticInputAction::KeyPress { code: evdev_code }])
    }

    /// Capture the full rendered output as PNG bytes through the real GPU
    /// readback + encoder worker path.
    pub fn capture_output_png(&mut self) -> io::Result<(u32, u32, Vec<u8>)> {
        let mut last_err = None;
        for attempt in 0..4 {
            match self.client.capture_output() {
                Ok(png) => {
                    self.step_pause();
                    return Ok(png);
                }
                Err(err)
                    if attempt < 3
                        && (err
                            .to_string()
                            .contains("output frame timed out before capture")
                            || err
                                .to_string()
                                .contains("image lease pending before capture")) =>
                {
                    last_err = Some(err);
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(err) => {
                    self.step_pause();
                    return Err(err);
                }
            }
        }
        self.step_pause();
        Err(last_err.unwrap_or_else(|| io::Error::other("capture retry exhausted")))
    }

    /// Capture and decode the rendered output into an RGBA image for pixel assertions.
    pub fn capture_output_image(&mut self) -> io::Result<RgbaImage> {
        let (w, h, png) = self.capture_output_png()?;
        let image = tessera_image::decode_memory(&png).map_err(|err| {
            io::Error::new(io::ErrorKind::InvalidData, format!("decode PNG: {err}"))
        })?;
        if image.dimensions() != (w, h) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "decoded PNG size {:?} != reported ({w}, {h})",
                    image.dimensions()
                ),
            ));
        }
        Ok(image)
    }

    /// Stream one live GPU-rendered frame directly from `connector` (including
    /// dynamic secondary virtual extend outputs such as `VIRTUAL-ext-1`) over
    /// the production `LOCAL_PORTAL_SCOPE` SHM `StreamOutputStart` pipeline.
    pub fn capture_connector_frame(&self, connector: &str) -> io::Result<RgbaImage> {
        let mut stream = Client::connect_scoped_with_timeout(
            &self.ipc_socket,
            ConnectionCapabilities {
                query: true,
                control: true,
                ..ConnectionCapabilities::default()
            },
            LOCAL_PORTAL_SCOPE,
            Duration::from_secs(5),
        )?;
        stream.set_io_timeout(Some(Duration::from_secs(5)))?;
        stream.start_output_stream_target(
            Some(60),
            StreamTarget::Output {
                output: Some(connector.to_owned()),
            },
        )?;
        let frame = loop {
            match stream.next_stream_message()? {
                StreamMessage::Frame(frame) => break frame,
                StreamMessage::LeaseRenewed => continue,
                other => {
                    return Err(io::Error::other(format!(
                        "unexpected stream message for {connector}: {other:?}"
                    )));
                }
            }
        };
        let w = frame.width as usize;
        let h = frame.height as usize;
        let stride = frame.stride as usize;
        let mut rgba = Vec::with_capacity(w * h * 4);
        for row in 0..h {
            let start = row * stride;
            let row_slice = frame
                .pixels
                .get(start..start + w * 4)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "short stream frame"))?;
            match frame.format {
                StreamPixelFormat::Bgra8 => {
                    for px in row_slice.chunks_exact(4) {
                        rgba.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
                    }
                }
                StreamPixelFormat::Rgba8 => rgba.extend_from_slice(row_slice),
                other => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("unexpected stream pixel format: {other:?}"),
                    ));
                }
            }
        }
        RgbaImage::from_raw(frame.width, frame.height, rgba)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid RGBA frame size"))
    }

    /// Sample one pixel at compositor logical `(x, y)` (scaled to physical capture coordinates).
    pub fn sample_logical_pixel(
        &self,
        image: &RgbaImage,
        logical_x: i32,
        logical_y: i32,
    ) -> [u8; 4] {
        let px = ((logical_x as f32) * self.primary_scale)
            .round()
            .clamp(0.0, (image.width().saturating_sub(1)) as f32) as u32;
        let py = ((logical_y as f32) * self.primary_scale)
            .round()
            .clamp(0.0, (image.height().saturating_sub(1)) as f32) as u32;
        image.get_pixel(px, py)
    }

    /// Ask the compositor to exit cleanly and assert a zero exit status.
    pub fn quit(mut self) -> io::Result<()> {
        let _ = self.client.command(IpcCommand::Quit);
        if let Some(mut child) = self.child.take() {
            let exited = wait_until(Duration::from_secs(6), || {
                child.try_wait().ok().flatten().is_some()
            });
            if !exited {
                let _ = child.kill();
                let _ = child.wait();
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "compositor did not exit after Quit command",
                ));
            }
            let status = child.wait()?;
            if !status.success() {
                return Err(io::Error::other(format!(
                    "compositor exited with {status}:\n{}",
                    self.compositor_log()
                )));
            }
        }
        Ok(())
    }
}

impl Drop for DesktopDriver {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = self.client.command(IpcCommand::Quit);
            if !wait_until(Duration::from_secs(2), || {
                child.try_wait().ok().flatten().is_some()
            }) {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}

fn find_wayland_socket(runtime_dir: &Path) -> Option<String> {
    let entries = fs::read_dir(runtime_dir).ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("wayland-") && !name.ends_with(".lock") {
            return Some(name);
        }
    }
    None
}
