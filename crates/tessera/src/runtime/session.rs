//! Session environment publication.
//!
//! The compositor owns the session, so it publishes the environment that
//! launched clients and D-Bus-activated services (xdg-desktop-portal,
//! flatpak-spawn, …) need to connect back: `WAYLAND_DISPLAY`,
//! `XDG_SESSION_TYPE`, and `XDG_CURRENT_DESKTOP`. This mirrors the
//! sway/labwc/Hyprland startup sequence: set the variables in-process once
//! the Wayland socket name is known, then best-effort export them to the
//! D-Bus activation environment and the systemd --user manager.

/// Desktop name advertised through `XDG_CURRENT_DESKTOP`. The lowercase
/// project name, matching what `tessera-launch-services` compares `OnlyShowIn=` against.
const DESKTOP_NAME: &str = "tessera";

/// Scheduling priority for supervised interactive session UI processes
/// (`tessera-shell`, `tessera-lock`): elevated above ordinary `app.slice`
/// workloads (`nice 0`) while staying strictly below the compositor's frame
/// thread (`SCHED_RR` / `nice -10`). Falls back cleanly to `nice 0` when
/// `RLIMIT_NICE` is absent.
pub(crate) const SUPERVISED_UI_NICE: i32 = -5;

/// Configure a supervised child's CPU affinity and scheduling before `exec`.
///
/// `[INV-ARCH-96]` A child inherits the **forking thread's** CPU affinity mask
/// and `nice` value. Every supervised child (`tessera-shell`, `tessera-idle`,
/// `tessera-lock`) goes through this seam so it never stays pinned to the
/// compositor's frame core, never inherits `SCHED_RR`, and receives its
/// intended `nice` level.
pub(crate) fn configure_supervised_child(command: &mut std::process::Command, target_nice: i32) {
    use std::os::unix::process::CommandExt;
    // SAFETY: `pre_exec` runs between fork and exec, where only
    // async-signal-safe calls are permitted. `prepare_supervised_child_for_global_plan`
    // invokes only direct Linux affinity, scheduler and priority syscalls
    // with zero allocation.
    unsafe {
        command.pre_exec(move || {
            crate::runtime::sched::prepare_supervised_child_for_global_plan(target_nice)
        });
    }
}

/// Release the compositor's dedicated-CPU pin and reset scheduling to ordinary
/// `SCHED_OTHER` (`nice 0`) for non-UI supervised children.
pub(crate) fn detach_from_frame_pin(command: &mut std::process::Command) {
    configure_supervised_child(command, 0);
}

/// Pass `fd` to a supervised child as `WAYLAND_SOCKET`. Only this descriptor
/// loses close-on-exec, and only in the child process between `fork` and
/// `exec`.
pub(super) fn inherit_wayland_socket(command: &mut std::process::Command, fd: std::os::fd::RawFd) {
    use std::os::unix::process::CommandExt;
    command.env("WAYLAND_SOCKET", fd.to_string());
    // SAFETY: `pre_exec` runs between fork and exec; `fcntl` is
    // async-signal-safe and the closure allocates nothing.
    unsafe {
        command.pre_exec(move || {
            let flags = libc::fcntl(fd, libc::F_GETFD);
            if flags < 0 || libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// Session variables every Wayland client of this compositor needs.
const SESSION_VARS: [&str; 3] = ["WAYLAND_DISPLAY", "XDG_SESSION_TYPE", "XDG_CURRENT_DESKTOP"];

/// Publish the session environment for this process and everything it
/// launches, then export it to D-Bus/systemd. Called once the Wayland socket
/// exists so its name is known. `nested` sessions share the host's D-Bus and
/// systemd --user manager, so the activation export is skipped there: pointing
/// the outer session's activated services at the inner socket would break
/// them.
pub(crate) fn publish(socket_name: &str, nested: bool) {
    // SAFETY: this runs at startup before any thread that reads the process
    // environment is spawned. The only earlier thread is the capture worker,
    // which encodes frames and never touches the environment. All three
    // variables describe this compositor's session, so they are set
    // unconditionally — a nested host's inherited `XDG_SESSION_TYPE` or
    // `WAYLAND_DISPLAY` (already consumed by the backend above) does not
    // apply to clients of this compositor.
    unsafe {
        std::env::set_var("WAYLAND_DISPLAY", socket_name);
        std::env::set_var("XDG_SESSION_TYPE", "wayland");
        std::env::set_var("XDG_CURRENT_DESKTOP", DESKTOP_NAME);
    }
    if nested {
        log::info!(
            "session: non-DRM backend; D-Bus/systemd activation environment left to the host"
        );
        return;
    }
    export_activation_environment();
}

/// Readiness notification for the service manager. With `Type=notify` the
/// unit is not considered started until this arrives, so
/// `systemctl --user start --wait tessera.service` and units ordered after the
/// compositor cannot race the Wayland socket. Outside a service context this
/// is a no-op: the manager sets `NOTIFY_SOCKET`, and it is consumed here so
/// supervised children (such as the idle coordinator) cannot notify on
/// the compositor's behalf.
pub(crate) fn notify_ready() {
    let Some(socket) = std::env::var_os("NOTIFY_SOCKET") else {
        return;
    };
    // SAFETY: same startup window as `publish` — no spawned thread reads the
    // process environment yet.
    unsafe {
        std::env::remove_var("NOTIFY_SOCKET");
    }
    match send_ready(socket.as_encoded_bytes()) {
        Ok(()) => log::info!("session: service manager notified that the compositor is ready"),
        Err(error) => log::warn!("session: could not send readiness notification: {error}"),
    }
}

/// `READY=1` over the manager's datagram socket. Written against libc because
/// the stable std API cannot connect to abstract-namespace addresses, which
/// the manager uses in containers.
fn send_ready(socket: &[u8]) -> std::io::Result<()> {
    const MESSAGE: &[u8] = b"READY=1";

    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    address.sun_family = libc::AF_UNIX as libc::sa_family_t;
    let base = std::mem::offset_of!(libc::sockaddr_un, sun_path);
    let capacity = address.sun_path.len();
    let length = match socket.strip_prefix(b"@") {
        // Abstract namespace: the leading '@' stands in for a NUL byte, and
        // the address length must be exact — trailing padding would name a
        // different socket.
        Some(name) if !name.is_empty() && name.len() < capacity => {
            // SAFETY: `1 + name.len() <= capacity`, within `sun_path`.
            unsafe {
                std::ptr::copy_nonoverlapping(
                    name.as_ptr(),
                    address.sun_path.as_mut_ptr().cast::<u8>().add(1),
                    name.len(),
                );
            }
            base + 1 + name.len()
        }
        // Pathname address; the zeroed struct supplies the terminating NUL.
        None if !socket.is_empty() && socket.len() < capacity => {
            // SAFETY: `socket.len() < capacity`, within `sun_path`.
            unsafe {
                std::ptr::copy_nonoverlapping(
                    socket.as_ptr(),
                    address.sun_path.as_mut_ptr().cast::<u8>(),
                    socket.len(),
                );
            }
            base + socket.len() + 1
        }
        _ => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "NOTIFY_SOCKET address is empty or too long",
            ));
        }
    };

    // SAFETY: socket/sendto/close are used with valid arguments; the fd is
    // closed exactly once on every path below.
    unsafe {
        let fd = libc::socket(libc::AF_UNIX, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0);
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let sent = libc::sendto(
            fd,
            MESSAGE.as_ptr().cast(),
            MESSAGE.len(),
            libc::MSG_NOSIGNAL,
            (&raw const address).cast(),
            length as libc::socklen_t,
        );
        let result = if sent == MESSAGE.len() as isize {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        };
        libc::close(fd);
        result
    }
}

const ACTIVATION_EXPORT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);
const ACTIVATION_EXPORT_POLL: std::time::Duration = std::time::Duration::from_millis(10);

/// Returns true when the current D-Bus session bus is the user's systemd bus
/// (`$XDG_RUNTIME_DIR/bus`). Passing `--systemd` to
/// `dbus-update-activation-environment` on an isolated `dbus-run-session` bus
/// stalls waiting for `org.freedesktop.systemd1` activation (and would target
/// the wrong user manager), so `--systemd` is enabled only on the user bus.
fn session_bus_serves_systemd(
    dbus_session_bus_address: Option<&str>,
    runtime_dir: Option<&std::path::Path>,
) -> bool {
    let Some(runtime_dir) = runtime_dir else {
        return false;
    };
    let expected_bus = runtime_dir.join("bus");
    match dbus_session_bus_address {
        // When unset, libdbus defaults to `$XDG_RUNTIME_DIR/bus`.
        None | Some("") => expected_bus.exists(),
        Some(address) => dbus_unix_path_matches(address, &expected_bus),
    }
}

/// Match any `unix:path=<path>[,...]` entry in a D-Bus address string against
/// `expected`.
fn dbus_unix_path_matches(address: &str, expected: &std::path::Path) -> bool {
    address.split(';').any(|entry| {
        let Some(params) = entry.strip_prefix("unix:") else {
            return false;
        };
        params.split(',').any(|param| {
            param
                .strip_prefix("path=")
                .is_some_and(|path| !path.is_empty() && std::path::Path::new(path) == expected)
        })
    })
}

/// Wait for `child` up to `timeout`, killing and reaping it if it stalls.
fn wait_with_timeout(
    child: &mut std::process::Child,
    timeout: std::time::Duration,
) -> std::io::Result<Option<std::process::ExitStatus>> {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        let now = std::time::Instant::now();
        if now >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(None);
        }
        std::thread::sleep(ACTIVATION_EXPORT_POLL.min(deadline.saturating_duration_since(now)));
    }
}

/// Best-effort export of the session environment to the D-Bus activation
/// environment and, when running on the user's systemd session bus, to the
/// `systemd --user` manager via `--systemd`, so services activated later
/// (portals, flatpak-spawn helpers) inherit it. Bounded by a short timeout so
/// an unresponsive bus can never stall compositor startup; a missing binary or
/// a failing command is not fatal because directly launched clients still
/// inherit the environment from the compositor process itself.
fn export_activation_environment() {
    let dbus_address = std::env::var("DBUS_SESSION_BUS_ADDRESS").ok();
    let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from);
    let include_systemd =
        session_bus_serves_systemd(dbus_address.as_deref(), runtime_dir.as_deref());

    let mut command = std::process::Command::new("dbus-update-activation-environment");
    if include_systemd {
        command.arg("--systemd");
    }
    command
        .args(SESSION_VARS)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    detach_from_frame_pin(&mut command);

    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            log::warn!("session: could not run dbus-update-activation-environment: {error}");
            return;
        }
    };

    match wait_with_timeout(&mut child, ACTIVATION_EXPORT_TIMEOUT) {
        Ok(Some(status)) if status.success() => {
            let target = if include_systemd {
                "D-Bus/systemd"
            } else {
                "private D-Bus"
            };
            log::info!(
                "session: exported {} to the {target} activation environment",
                SESSION_VARS.join(" ")
            );
        }
        Ok(Some(status)) => {
            log::warn!("session: dbus-update-activation-environment exited with {status}");
        }
        Ok(None) => {
            log::warn!(
                "session: dbus-update-activation-environment timed out after {:?}; continuing without activation export",
                ACTIVATION_EXPORT_TIMEOUT
            );
        }
        Err(error) => {
            log::warn!(
                "session: failed while waiting for dbus-update-activation-environment: {error}"
            );
        }
    }
}

const CONTROL_MESSAGE_LOCK: &[u8] = b"LOCK";
const CONTROL_MESSAGE_STOP: &[u8] = b"STOP";
use tessera_desktop::power::{PowerProfiles, PowerStatus};
use tessera_desktop::settings::IdleSettings;
const RESTART_BACKOFF: std::time::Duration = std::time::Duration::from_secs(5);
/// Ceiling for the crash-backoff series. A permanently broken sibling binary
/// is retried at most every 5 minutes instead of every 5 seconds forever.
const RESTART_BACKOFF_MAX: std::time::Duration = std::time::Duration::from_secs(300);
/// A coordinator that survives this long is no longer considered crashing;
/// the streak resets so a healthy process that dies later starts at the base
/// backoff again.
const IDLE_CRASH_THRESHOLD: std::time::Duration = std::time::Duration::from_secs(20);
const COORDINATOR_STOP_GRACE: std::time::Duration = std::time::Duration::from_secs(1);
const OUTPUT_WAKE_RETRY: std::time::Duration = std::time::Duration::from_secs(1);

/// The restart delay after `crash_streak` consecutive immediate exits:
/// exponential with a floor and a ceiling.
fn idle_restart_delay(streak: u32) -> std::time::Duration {
    let shift = streak.min(6);
    let secs = RESTART_BACKOFF.as_secs().saturating_mul(1u64 << shift);
    RESTART_BACKOFF_MAX.min(std::time::Duration::from_secs(secs))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum OutputWakeReason {
    CoordinatorRecovery,
    SessionUnlock,
}

impl OutputWakeReason {
    pub(super) fn description(self) -> &'static str {
        match self {
            Self::CoordinatorRecovery => "idle coordinator recovery",
            Self::SessionUnlock => "session unlock",
        }
    }
}

/// Sticky recovery intent owned by the compositor rather than the policy
/// process. A transient KMS busy/inactive result must not consume the only
/// chance to wake a display after the coordinator exits.
struct OutputWakeRecovery {
    reason: Option<OutputWakeReason>,
    retry_at: std::time::Instant,
}

impl OutputWakeRecovery {
    fn new(now: std::time::Instant) -> Self {
        Self {
            reason: None,
            retry_at: now,
        }
    }

    fn require(&mut self, reason: OutputWakeReason, now: std::time::Instant) {
        // Re-observing the same condition must not erase a failure backoff.
        // A user-visible unlock is more urgent and may promote a coordinator
        // recovery intent to an immediate attempt.
        if self.reason.is_none_or(|current| reason > current) {
            self.reason = Some(reason);
            self.retry_at = now;
        }
    }

    fn due(&mut self, outputs_powered: bool, now: std::time::Instant) -> Option<OutputWakeReason> {
        if outputs_powered {
            self.reason = None;
            return None;
        }
        (now >= self.retry_at).then_some(self.reason).flatten()
    }

    fn failed(&mut self, now: std::time::Instant) {
        self.retry_at = now + OUTPUT_WAKE_RETRY;
    }

    fn complete(&mut self) {
        self.reason = None;
    }
}

/// Supervised first-party idle coordinator for this compositor session.
///
/// The compositor owns lifecycle but not policy execution: `tessera-idle` is a
/// normal Wayland client using ext-idle-notify-v1. A crashing coordinator is
/// restarted. Policy updates normally rearm the existing coordinator in place.
///
/// A coordinator that exits immediately is treated as a crash: the restart
/// backoff doubles on every consecutive failure (capped) so a persistently
/// broken sibling binary cannot hammer the session loop and the journal.
/// Any run that survives past [`IDLE_CRASH_THRESHOLD`] resets the counter.
pub(super) struct IdleProcess {
    spawner: super::child_spawner::ChildSpawner,
    spawning: bool,
    child: Option<std::process::Child>,
    profiles: PowerProfiles,
    nested: bool,
    available: bool,
    stop_deadline: Option<std::time::Instant>,
    restart_at: std::time::Instant,
    output_wake: OutputWakeRecovery,
    /// Number of consecutive immediate exits; drives the exponential backoff.
    crash_streak: u32,
    /// When the current child was spawned; used to reset the streak once a
    /// coordinator survives past [`IDLE_CRASH_THRESHOLD`].
    spawned_at: Option<std::time::Instant>,
    selected: String,
    on_battery: bool,
}

impl IdleProcess {
    pub(super) fn start(
        profiles: PowerProfiles,
        on_battery: bool,
        nested: bool,
        available: bool,
        spawner: super::child_spawner::ChildSpawner,
    ) -> Self {
        let now = std::time::Instant::now();
        let mut process = Self {
            spawner,
            spawning: false,
            child: None,
            selected: profiles.active.clone(),
            profiles,
            nested,
            available,
            stop_deadline: None,
            restart_at: now,
            output_wake: OutputWakeRecovery::new(now),
            crash_streak: 0,
            spawned_at: None,
            on_battery,
        };
        if available {
            process.spawn();
        } else {
            log::warn!(
                "session: idle coordination disabled because this compositor does not own the IPC socket"
            );
        }
        process
    }

    fn policy(&self) -> IdleSettings {
        self.profiles
            .find(&self.selected)
            .or_else(|| self.profiles.profiles.first())
            .map(|p| p.policy(self.on_battery).effective(self.nested))
            .unwrap_or_default()
    }

    pub(super) fn status(&self) -> PowerStatus {
        self.profiles
            .status(&self.selected, self.on_battery, self.nested)
    }

    pub(super) fn reconfigure(&mut self, profiles: PowerProfiles) {
        if self.profiles == profiles {
            return;
        }
        let old = self.policy();
        self.selected.clone_from(&profiles.active);
        self.profiles = profiles;
        self.update_policy(old);
    }

    pub(super) fn select(&mut self, name: &str) -> Result<(), String> {
        if self.profiles.find(name).is_none() {
            return Err("unknown power profile".into());
        }
        let old = self.policy();
        name.clone_into(&mut self.selected);
        self.update_policy(old);
        Ok(())
    }

    pub(super) fn power_source(&mut self, on_battery: bool) {
        if self.on_battery == on_battery {
            return;
        }
        let old = self.policy();
        self.on_battery = on_battery;
        self.update_policy(old);
    }

    fn update_policy(&mut self, old: IdleSettings) {
        let policy = self.policy();
        if !self.available || old == policy {
            return;
        }
        if self.child.is_some()
            && self.stop_deadline.is_none()
            && tessera_ipc::idle_control::encode(&policy)
                .is_some_and(|message| send_control(&message))
        {
            return;
        }
        self.output_wake.require(
            OutputWakeReason::CoordinatorRecovery,
            std::time::Instant::now(),
        );
        self.request_replacement();
    }

    fn request_replacement(&mut self) {
        if self.child.is_none() && !self.spawning {
            self.stop_deadline = None;
            self.spawn();
        } else if self.stop_deadline.is_none() {
            let now = std::time::Instant::now();
            self.stop_deadline = Some(
                if self.child.is_some() && send_control(CONTROL_MESSAGE_STOP) {
                    now + COORDINATOR_STOP_GRACE
                } else {
                    now
                },
            );
        }
    }

    /// Reap/restart the coordinator. Output-wake recovery remains sticky until
    /// the backend confirms success through [`Self::output_wake_succeeded`].
    pub(super) fn maintain(&mut self) {
        if !self.available {
            return;
        }
        if self.spawning
            && let Some(result) = self.spawner.poll()
        {
            self.spawning = false;
            match result {
                Ok(mut child) => {
                    if self.stop_deadline.is_some() {
                        let _ = child.kill();
                    } else {
                        log::info!("session: idle coordinator started");
                    }
                    self.spawned_at = Some(std::time::Instant::now());
                    self.child = Some(child);
                }
                Err(_) if self.stop_deadline.is_some() => {
                    self.stop_deadline = None;
                    self.restart_at = std::time::Instant::now();
                }
                Err(error) => self.record_spawn_failure(error),
            }
        }
        let exited = self
            .child
            .as_mut()
            .and_then(|child| child.try_wait().ok())
            .flatten();
        if let Some(status) = exited {
            self.child = None;
            let now = std::time::Instant::now();
            self.output_wake
                .require(OutputWakeReason::CoordinatorRecovery, now);
            if self.stop_deadline.is_some() {
                log::debug!("session: idle coordinator replaced ({status})");
                self.stop_deadline = None;
                self.restart_at = now;
            } else {
                // A deliberately stopped replacement is not a crash; only an
                // unsolicited exit counts toward the backoff series. A
                // coordinator that survived long enough is healthy: its
                // eventual exit restarts from the base backoff.
                if self
                    .spawned_at
                    .is_some_and(|at| now.saturating_duration_since(at) >= IDLE_CRASH_THRESHOLD)
                {
                    self.crash_streak = 0;
                }
                self.crash_streak = self.crash_streak.saturating_add(1);
                let delay = idle_restart_delay(self.crash_streak);
                log::warn!(
                    "session: idle coordinator exited ({status}); scheduling restart in {delay:?} \
                     (consecutive failure {})",
                    self.crash_streak
                );
                self.restart_at = now + delay;
            }
        }
        if let Some(deadline) = self.stop_deadline
            && let Some(child) = self.child.as_mut()
            && std::time::Instant::now() >= deadline
        {
            let _ = child.kill();
        }
        if self.child.is_none() && !self.spawning && std::time::Instant::now() >= self.restart_at {
            self.spawn();
        }
    }

    pub(super) fn require_output_wake(&mut self, reason: OutputWakeReason) {
        self.output_wake.require(reason, std::time::Instant::now());
    }

    pub(super) fn output_wake_due(&mut self, outputs_powered: bool) -> Option<OutputWakeReason> {
        self.output_wake
            .due(outputs_powered, std::time::Instant::now())
    }

    pub(super) fn output_wake_failed(&mut self) {
        self.output_wake.failed(std::time::Instant::now());
    }

    pub(super) fn output_wake_succeeded(&mut self) {
        self.output_wake.complete();
    }

    pub(super) fn lock_now(&mut self) {
        if !self.available {
            self.start_direct_lock();
            return;
        }
        self.maintain();
        if self.stop_deadline.is_none() && send_control(CONTROL_MESSAGE_LOCK) {
            return;
        }
        // The daemon may still be between exec and bind. Its one-shot mode
        // retries the control path and securely falls back to tessera-lock.
        let result = trusted_sibling_program("tessera-idle").and_then(|program| {
            let mut command = std::process::Command::new(program);
            command
                .arg("--lock-now")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null());
            detach_from_frame_pin(&mut command);
            command.spawn()
        });
        if let Err(error) = result {
            log::error!("session: could not request lock: {error}");
            self.start_direct_lock();
        }
    }

    fn start_direct_lock(&self) {
        let fallback = trusted_sibling_program("tessera-lock").and_then(|program| {
            let mut command = std::process::Command::new(program);
            command
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null());
            configure_supervised_child(&mut command, SUPERVISED_UI_NICE);
            command.spawn()
        });
        if let Err(error) = fallback {
            log::error!("session: could not start tessera-lock fallback: {error}");
        }
    }

    fn spawn(&mut self) {
        let settings = self.policy();
        let nested = self.nested;

        match self.spawner.submit(move || launch_idle(settings, nested)) {
            Ok(()) => self.spawning = true,
            Err(error) => self.record_spawn_failure(error),
        }
    }

    fn record_spawn_failure(&mut self, error: std::io::Error) {
        log::warn!("session: could not start tessera-idle: {error}");
        self.crash_streak = self.crash_streak.saturating_add(1);
        self.restart_at = std::time::Instant::now() + idle_restart_delay(self.crash_streak);
    }
}

fn launch_idle(
    settings: tessera_desktop::settings::IdleSettings,
    nested: bool,
) -> std::io::Result<std::process::Child> {
    let timeout = |seconds: u32| {
        if seconds == 0 {
            "off".to_owned()
        } else {
            seconds.to_string()
        }
    };
    let program = trusted_sibling_program("tessera-idle")?;
    let mut command = std::process::Command::new(program);
    command
        .args(["--dim-after", &timeout(settings.dim_after_seconds)])
        .args(["--lock-after", &timeout(settings.lock_after_seconds)])
        .args([
            "--off-after-lock",
            &timeout(settings.off_after_lock_seconds),
        ])
        .args(["--suspend-after", &timeout(settings.suspend_after_seconds)])
        .args(["--dim-percent", &settings.dim_percent.to_string()])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null());
    if nested {
        command.arg("--no-logind");
    }
    // `[INV-ARCH-96]`: the child must not inherit the frame thread's
    // dedicated-CPU pin, or the whole idle/lock daemon runs on the core the
    // compositor reserved for presentation.
    detach_from_frame_pin(&mut command);
    command.spawn()
}

impl Drop for IdleProcess {
    fn drop(&mut self) {
        if self.child.is_none() {
            return;
        }
        let _ = send_control(CONTROL_MESSAGE_STOP);
        if let Some(child) = self.child.as_mut() {
            for _ in 0..20 {
                if child.try_wait().ok().flatten().is_some() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn send_control(message: &[u8]) -> bool {
    let Some(path) = control_socket_path() else {
        return false;
    };
    std::os::unix::net::UnixDatagram::unbound()
        .and_then(|socket| {
            socket.set_nonblocking(true)?;
            socket.connect(path)?;
            socket.send(message)
        })
        .is_ok()
}

fn control_socket_path_for(
    ipc_override: Option<&std::path::Path>,
    runtime_dir: Option<&std::path::Path>,
) -> Option<std::path::PathBuf> {
    if let Some(ipc_socket) = ipc_override {
        return ipc_socket
            .parent()
            .map(tessera_ipc::socket_paths::idle_control_socket_path)
            .or_else(|| runtime_dir.map(tessera_ipc::socket_paths::idle_control_socket_path));
    }
    runtime_dir.map(tessera_ipc::socket_paths::idle_control_socket_path)
}

fn control_socket_path() -> Option<std::path::PathBuf> {
    let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from);
    let ipc_override = tessera_env::ipc_socket_override().ok().flatten();
    control_socket_path_for(ipc_override.as_deref(), runtime_dir.as_deref())
}

pub(crate) fn trusted_sibling_program(name: &str) -> std::io::Result<std::ffi::OsString> {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};

    let current = std::env::current_exe()?;
    let path = current.with_file_name(name);
    // The current path can be replaced by an atomic build or package install.
    // Resolve ownership from the executable inode that started this process.
    let current_metadata = std::fs::metadata("/proc/self/exe")?;
    let metadata = std::fs::symlink_metadata(&path).map_err(|error| {
        std::io::Error::new(
            error.kind(),
            format!("trusted sibling {name} binary is missing: {error}"),
        )
    })?;
    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "trusted sibling has no parent directory",
        )
    })?;
    let parent_metadata = std::fs::symlink_metadata(parent)?;
    let mode = metadata.permissions().mode();
    if !metadata.file_type().is_file()
        || !parent_metadata.file_type().is_dir()
        || metadata.uid() != current_metadata.uid()
        || parent_metadata.uid() != current_metadata.uid()
        || mode & 0o111 == 0
        || mode & 0o022 != 0
        || parent_metadata.permissions().mode() & 0o022 != 0
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!("trusted sibling {name} has unsafe ownership, mode, or parent"),
        ));
    }
    Ok(path.into_os_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_wake_recovery_survives_transient_failure_until_confirmed() {
        let now = std::time::Instant::now();
        let mut recovery = OutputWakeRecovery::new(now);
        recovery.require(OutputWakeReason::CoordinatorRecovery, now);
        assert_eq!(
            recovery.due(false, now),
            Some(OutputWakeReason::CoordinatorRecovery)
        );

        recovery.failed(now);
        recovery.require(OutputWakeReason::CoordinatorRecovery, now);
        assert_eq!(recovery.due(false, now), None);
        assert_eq!(
            recovery.due(false, now + OUTPUT_WAKE_RETRY),
            Some(OutputWakeReason::CoordinatorRecovery)
        );

        recovery.complete();
        assert_eq!(recovery.due(false, now + OUTPUT_WAKE_RETRY), None);
    }

    #[test]
    fn session_unlock_promotes_a_backed_off_recovery_intent() {
        let now = std::time::Instant::now();
        let mut recovery = OutputWakeRecovery::new(now);
        recovery.require(OutputWakeReason::CoordinatorRecovery, now);
        recovery.failed(now);
        assert_eq!(recovery.due(false, now), None);

        recovery.require(OutputWakeReason::SessionUnlock, now);
        assert_eq!(
            recovery.due(false, now),
            Some(OutputWakeReason::SessionUnlock)
        );
    }

    #[test]
    fn observing_powered_outputs_completes_stale_recovery_intent() {
        let now = std::time::Instant::now();
        let mut recovery = OutputWakeRecovery::new(now);
        recovery.require(OutputWakeReason::CoordinatorRecovery, now);
        assert_eq!(recovery.due(true, now), None);
        assert_eq!(recovery.due(false, now), None);
    }

    #[test]
    fn profile_session_switch_tracks_source_and_rejects_missing_names() {
        let fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
        assert!(fd >= 0);
        use std::os::fd::{FromRawFd, OwnedFd};
        let wake = std::sync::Arc::new(unsafe { OwnedFd::from_raw_fd(fd) });
        let spawner = super::super::child_spawner::ChildSpawner::new(wake).unwrap();
        let mut idle = IdleProcess::start(Default::default(), true, false, false, spawner);
        assert_eq!(idle.status().policy.off_after_lock_seconds, 15);
        idle.select("energy-saver").unwrap();
        assert_eq!(idle.status().policy.suspend_after_seconds, 900);
        idle.power_source(false);
        assert_eq!(idle.status().policy.suspend_after_seconds, 3600);
        assert!(idle.select("missing").is_err());
        idle.reconfigure(Default::default());
        assert_eq!(idle.status().name, "energy-saver");
        let mut changed = PowerProfiles::default();
        changed.profiles.pop();
        idle.reconfigure(changed);
        assert_eq!(idle.status().name, "recommended");
        assert_eq!(idle.status().policy.suspend_after_seconds, 0);
    }

    #[test]
    fn a_coordinator_that_ignores_stop_is_killed_at_the_deadline() {
        use std::os::fd::{FromRawFd, OwnedFd};
        use std::os::unix::process::ExitStatusExt;
        use std::time::{Duration, Instant};

        let fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
        assert!(fd >= 0);
        let wake = std::sync::Arc::new(unsafe { OwnedFd::from_raw_fd(fd) });
        let spawner = super::super::child_spawner::ChildSpawner::new(wake).unwrap();
        let mut idle = IdleProcess::start(Default::default(), false, true, false, spawner);
        idle.child = Some(
            std::process::Command::new("/bin/sleep")
                .arg("30")
                .spawn()
                .unwrap(),
        );
        idle.available = true;

        idle.stop_deadline = Some(Instant::now() + Duration::from_secs(5));
        idle.maintain();
        assert!(idle.child.as_mut().unwrap().try_wait().unwrap().is_none());
        idle.stop_deadline = Some(Instant::now());
        idle.maintain();
        assert_eq!(
            idle.child.take().unwrap().wait().unwrap().signal(),
            Some(libc::SIGKILL)
        );
    }

    #[test]
    fn idle_restart_backoff_escalates_and_caps() {
        // Base delay at the start of the series…
        assert_eq!(idle_restart_delay(0), RESTART_BACKOFF);
        assert_eq!(idle_restart_delay(1), std::time::Duration::from_secs(10));
        assert_eq!(idle_restart_delay(2), std::time::Duration::from_secs(20));
        assert_eq!(idle_restart_delay(3), std::time::Duration::from_secs(40));
        // …exponentially up to the ceiling.
        assert_eq!(idle_restart_delay(6), RESTART_BACKOFF_MAX);
        assert_eq!(idle_restart_delay(50), RESTART_BACKOFF_MAX);
    }

    #[test]
    fn systemd_activation_export_requires_the_user_session_bus() {
        let runtime = std::path::Path::new("/run/user/1000");
        assert!(session_bus_serves_systemd(
            Some("unix:path=/run/user/1000/bus"),
            Some(runtime),
        ));
        assert!(session_bus_serves_systemd(
            Some("unix:path=/run/user/1000/bus,guid=0123456789abcdef"),
            Some(runtime),
        ));
        assert!(session_bus_serves_systemd(
            Some("unix:path=/run/user/1000/bus"),
            Some(std::path::Path::new("/run/user/1000/")),
        ));
        // A private `dbus-run-session` daemon has no org.freedesktop.systemd1.
        assert!(!session_bus_serves_systemd(
            Some("unix:path=/tmp/dbus-5ZUWhYUHxr,guid=137bc4045ec5c56afc88b49b6b0535c6"),
            Some(runtime),
        ));
        assert!(!session_bus_serves_systemd(
            Some("unix:abstract=/tmp/dbus-private"),
            Some(runtime),
        ));
        assert!(!session_bus_serves_systemd(
            Some("unix:path=/run/user/1000/bus"),
            None,
        ));
    }

    #[test]
    fn idle_control_socket_follows_ipc_override_when_present() {
        let runtime = std::path::Path::new("/run/user/1000");
        assert_eq!(
            control_socket_path_for(None, Some(runtime)),
            Some(std::path::PathBuf::from("/run/user/1000/tessera-idle.sock"))
        );
        assert_eq!(
            control_socket_path_for(
                Some(std::path::Path::new(
                    "/run/user/1000/tessera-dev-tty3/tessera.sock"
                )),
                Some(runtime),
            ),
            Some(std::path::PathBuf::from(
                "/run/user/1000/tessera-dev-tty3/tessera-idle.sock"
            ))
        );
        assert_eq!(control_socket_path_for(None, None), None);
    }
}
