//! The production `tessera-shell` against the production Wayland server and
//! IPC (ADR-0297): the shell binds its panel, maps its persistent Dock and
//! reserves its edge; a stopped shell holds nothing the compositor needs; and
//! retiring the generation withdraws the reservation and ends the process.
//!
//! The shell renders through Vulkan WSI. The bare test server advertises no
//! dma-buf formats, so the test pins Mesa's software rasterizer, which
//! presents through `wl_shm`; on a host without it the test is skipped.

use std::fs;
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tessera_desktop::notify::Notification;
use tessera_desktop::window::Window;
use tessera_ipc::{Handler, Server as IpcServer};

struct ShellHandler;

impl Handler for ShellHandler {
    fn policy_caps(&self) -> tessera_protocol::ConnectionCapabilities {
        tessera_protocol::ConnectionCapabilities::QUERY
    }

    fn windows(&self) -> Vec<Window> {
        Vec::new()
    }

    fn workspaces(&self) -> tessera_desktop::workspace::WorkspaceSnapshot {
        tessera_desktop::workspace::WorkspaceSnapshot {
            outputs: Vec::new(),
        }
    }

    // The compositor admits the shell it supervises: the shell observes and
    // acts only through its built-in scope (authorization is fail-closed).
    fn resolve_scope(&self, name: &str) -> Option<tessera_protocol::Scope> {
        (name == tessera_protocol::LOCAL_SHELL_SCOPE).then(tessera_protocol::Scope::shell)
    }

    fn settings(&self) -> tessera_protocol::SettingsSnapshot {
        let mut snapshot = tessera_protocol::SettingsSnapshot::default();
        snapshot.preferences.material = tessera_desktop::settings::Material::Frosted;
        snapshot
    }

    fn notifications(&self) -> Vec<Notification> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<tessera_desktop::output::OutputInfo> {
        Vec::new()
    }

    fn journal_since(&self, _since: u64) -> tessera_protocol::JournalSnapshot {
        tessera_protocol::JournalSnapshot {
            entries: Vec::new(),
            oldest_seq: 0,
            latest_seq: 0,
        }
    }

    fn command(
        &self,
        _conn_id: u64,
        _subject: Option<&str>,
        _command: tessera_protocol::Command,
    ) -> Result<(), String> {
        Ok(())
    }
}

struct Shell(Child, PathBuf);

impl Drop for Shell {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Dispatch the server until `done` holds; `None` when the shell exited.
fn pump(
    server: &mut tessera_wayland::Server,
    shell: &mut Shell,
    timeout: Duration,
    mut done: impl FnMut(&mut tessera_wayland::Server) -> bool,
) -> Option<bool> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        server.dispatch();
        if done(server) {
            return Some(true);
        }
        if shell.0.try_wait().ok().flatten().is_some() {
            return None;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Some(false)
}

/// Simulate the configured 60 Hz output in phases that consume panel damage.
fn pump_frames(
    server: &mut tessera_wayland::Server,
    shell: &mut Shell,
    timeout: Duration,
    done: impl Fn(&tessera_wayland::Server) -> bool,
) -> Option<bool> {
    let mut next = Instant::now();
    pump(server, shell, timeout, |server| {
        if done(server) {
            return true;
        }
        let now = Instant::now();
        if now >= next {
            if let Some(panel) = server.shell_panel_surface_id() {
                server.acknowledge_presented_surface_damage([&panel], false);
                server.send_frame_callbacks(
                    server.monotonic_ms(),
                    tessera_wayland::PresentedSurfaces::All,
                );
            }
            next = now + Duration::from_nanos(1_000_000_000 / 60);
        }
        false
    })
}

fn stderr_of(shell: &Shell) -> String {
    fs::read_to_string(&shell.1).unwrap_or_default()
}

/// Mesa's software Vulkan driver, which presents through `wl_shm`.
const SOFTWARE_ICD: &str = "/usr/share/vulkan/icd.d/lvp_icd.x86_64.json";

#[test]
fn the_shell_docks_reserves_survives_a_stop_and_retires_cleanly() {
    if !std::path::Path::new(SOFTWARE_ICD).is_file() {
        eprintln!("skipping: Mesa's software Vulkan driver is not installed");
        return;
    }
    let runtime = tempfile::tempdir().unwrap();
    let ipc =
        IpcServer::start(&runtime.path().join("tessera.sock"), Arc::new(ShellHandler)).unwrap();
    let mut server = tessera_wayland::Server::new_without_listener().unwrap();
    server.set_output_geometry(tessera_desktop::output::OutputGeometry {
        mode: tessera_desktop::output::OutputMode {
            width: 800,
            height: 600,
            refresh_mhz: 60_000,
        },
        ..Default::default()
    });
    let endpoint = server.connect_shell_client().unwrap();
    let fd = endpoint.as_raw_fd();
    let log = runtime.path().join("shell.jsonl");
    let mut command = Command::new(crate::common::binary("tessera-shell"));
    command
        .env("XDG_RUNTIME_DIR", runtime.path())
        // The shell persists dock state and reads configuration; keep both
        // inside the test's scratch directory.
        .env("XDG_STATE_HOME", runtime.path().join("state"))
        .env("XDG_CONFIG_HOME", runtime.path().join("config"))
        .env("HOME", runtime.path())
        .env_remove("TESSERA_IPC_SOCKET")
        .env_remove("WAYLAND_DISPLAY")
        .env("WAYLAND_SOCKET", fd.to_string())
        .env("VK_DRIVER_FILES", SOFTWARE_ICD)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .env("TESSERA_LOG_FORMAT", "json")
        .env("RUST_LOG", "info,tessera::shell_frame=trace")
        .stderr(fs::File::create(&log).unwrap());
    // SAFETY: only async-signal-safe fcntl between fork and exec.
    unsafe {
        command.pre_exec(move || {
            let flags = libc::fcntl(fd, libc::F_GETFD);
            if flags < 0 || libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut shell = Shell(command.spawn().unwrap(), log.clone());
    drop(endpoint);

    // The shell binds its panel and subscribes; nothing draws yet, so the
    // panel stays unmapped.
    let generation_revision = server.shell_revision();
    let bound = pump(&mut server, &mut shell, Duration::from_secs(10), |server| {
        server.shell_revision() != generation_revision
    });
    if bound.is_none() {
        let stderr = stderr_of(&shell);
        if stderr.contains("Vulkan") || stderr.contains("gfx") {
            eprintln!("skipping: the shell could not create a Vulkan device: {stderr}");
            return;
        }
        panic!("tessera-shell exited before binding its panel: {stderr}");
    }
    // The persistent Dock maps the panel, reserves its edge and reports it.
    let docked = pump(&mut server, &mut shell, Duration::from_secs(10), |server| {
        server.shell_panel_presented()
            && server.shell_reservation().bottom > 0
            && server.shell_dock().is_some_and(|dock| dock.expanded)
            && !server.shell_backdrop_bodies().is_empty()
    });
    match docked {
        Some(true) => {}
        Some(false) => panic!("the shell never presented its Dock and backdrop shapes"),
        None => panic!("tessera-shell exited: {}", stderr_of(&shell)),
    }
    assert_eq!(
        server.shell_dock().map(|dock| dock.edge),
        Some(tessera_wayland::ShellDockEdge::Bottom)
    );

    let panel_size = |s: &tessera_wayland::Server| {
        let panel = &s.shell_panel_frames()[0];
        (panel.width, panel.height)
    };
    let dock_size = panel_size(&server);
    assert!(
        dock_size.0 < 800 && dock_size.1 < 600,
        "idle Dock allocated {dock_size:?}"
    );
    let panel = &server.shell_panel_frames()[0];
    assert!(panel.geometry.position.y > 0);
    assert!(
        panel.pixels.chunks_exact(4).any(|px| px[3] != 0),
        "empty Dock buffer"
    );

    // The scanner can publish asynchronously and legitimately repaint while
    // a frame callback is outstanding. Finish that independent update before
    // isolating protocol wakeups.
    assert_eq!(
        pump_frames(&mut server, &mut shell, Duration::from_secs(10), |_| {
            fs::read_to_string(&log).is_ok_and(|text| {
                text.split_once("stage=catalog_install ")
                    .is_some_and(|(_, after)| after.contains("stage=panel_present "))
            })
        }),
        Some(true),
        "the shell never presented its installed catalog"
    );

    // Start a visible animation. A ping must be serviced while the next
    // animation frame is withheld, without submitting another panel buffer.
    let generation = |server: &tessera_wayland::Server| server.shell_panel_frames()[0].generation;
    let before = generation(&server);
    assert!(
        server.send_shell_command(&tessera_wayland::ShellCommand::Present {
            surface: tessera_wayland::ShellSurface::ControlCenter,
            mode: tessera_wayland::ShellPresentMode::Open,
        })
    );
    assert_eq!(
        pump_frames(&mut server, &mut shell, Duration::from_secs(5), |s| {
            generation(s) != before && panel_size(s).1 > dock_size.1 && s.frame_callbacks_pending()
        }),
        Some(true),
        "the Control Center must expand the Dock buffer and request its next frame: {}",
        stderr_of(&shell)
    );
    // Order the snapshot after requests already queued by the opening frame.
    assert!(server.ping_shell_client());
    assert_eq!(
        pump(&mut server, &mut shell, Duration::from_secs(2), |s| {
            s.shell_liveness() != tessera_wayland::ShellLiveness::Awaiting
        }),
        Some(true)
    );
    let held = generation(&server);
    for _ in 0..3 {
        assert!(server.ping_shell_client());
        assert_eq!(
            pump(&mut server, &mut shell, Duration::from_secs(2), |s| {
                s.shell_liveness() != tessera_wayland::ShellLiveness::Awaiting
            }),
            Some(true)
        );
        assert_eq!(
            generation(&server),
            held,
            "a heartbeat advanced the animation"
        );
    }
    server.send_frame_callbacks(
        server.monotonic_ms(),
        tessera_wayland::PresentedSurfaces::All,
    );
    assert_eq!(
        pump(&mut server, &mut shell, Duration::from_secs(5), |s| {
            generation(s) != held
        }),
        Some(true),
        "a frame callback must resume the mapped panel animation"
    );
    assert!(
        server.send_shell_command(&tessera_wayland::ShellCommand::Present {
            surface: tessera_wayland::ShellSurface::ControlCenter,
            mode: tessera_wayland::ShellPresentMode::Close,
        })
    );

    assert_eq!(
        pump_frames(&mut server, &mut shell, Duration::from_secs(5), |s| {
            panel_size(s).1 <= dock_size.1
        }),
        Some(true),
        "the closed Control Center retained its expanded buffer"
    );

    // Notifications and presentation commands reach the shell without
    // disturbing it.
    ipc.broadcast(tessera_protocol::Event::Notified {
        notification: Notification {
            id: 1,
            summary: "Shell end-to-end".into(),
            body: "posted by the test".into(),
            app_id: None,
            external_id: None,
            at_ms: 0,
        },
    });
    for mode in [
        tessera_wayland::ShellPresentMode::Open,
        tessera_wayland::ShellPresentMode::Close,
    ] {
        assert!(
            server.send_shell_command(&tessera_wayland::ShellCommand::Present {
                surface: tessera_wayland::ShellSurface::ControlCenter,
                mode,
            })
        );
        assert_eq!(
            pump_frames(&mut server, &mut shell, Duration::from_millis(300), |_| {
                false
            }),
            Some(false),
            "tessera-shell exited: {}",
            stderr_of(&shell)
        );
    }

    assert!(server.ping_shell_client());
    assert_eq!(
        pump(&mut server, &mut shell, Duration::from_secs(5), |server| {
            server.shell_liveness() != tessera_wayland::ShellLiveness::Awaiting
        }),
        Some(true),
        "the production panel must answer heartbeats",
    );

    // Opt in to the precise-damage assertion against a Vulkan driver that
    // advertises VK_KHR_incremental_present.
    if std::env::var_os("TESSERA_TEST_INCREMENTAL_PRESENT").is_some() {
        let panel = server.shell_panel_surface_id().unwrap();
        server.acknowledge_presented_surface_damage([&panel], false);
        assert!(
            server.send_shell_command(&tessera_wayland::ShellCommand::ShowOsd(
                tessera_wayland::ShellOsd {
                    kind: tessera_wayland::ShellOsdKind::Volume,
                    title: "Volume".into(),
                    detail: None,
                    level: Some(30),
                    critical: false,
                }
            ))
        );
        assert_eq!(
            pump_frames(&mut server, &mut shell, Duration::from_secs(5), |server| {
                server.shell_panel_frames().iter().any(|frame| {
                    !frame.damage_full
                        && !frame.damage.is_empty()
                        && frame
                            .damage
                            .iter()
                            .map(|area| i64::from(area.size.w) * i64::from(area.size.h))
                            .sum::<i64>()
                            < 800 * 600
                })
            }),
            Some(true),
            "a transient OSD should report regional Wayland damage",
        );
    }

    // A stopped shell keeps its last buffer and its reservation, and costs
    // the server nothing.
    let pid = shell.0.id() as libc::pid_t;
    assert_eq!(unsafe { libc::kill(pid, libc::SIGSTOP) }, 0);
    for _ in 0..20 {
        server.dispatch();
    }
    assert!(server.shell_panel_presented());
    assert!(server.shell_reservation().bottom > 0);
    assert_eq!(unsafe { libc::kill(pid, libc::SIGCONT) }, 0);

    // Retiring the generation withdraws everything it held and ends the
    // process.
    server.disconnect_shell_client();
    assert_eq!(
        server.shell_reservation(),
        tessera_wayland::ShellReservation::default()
    );
    assert_eq!(server.shell_dock(), None);
    assert!(!server.shell_panel_presented());
    let deadline = Instant::now() + Duration::from_secs(5);
    while shell.0.try_wait().ok().flatten().is_none() {
        assert!(
            Instant::now() < deadline,
            "the shell outlived its connection"
        );
        server.dispatch();
        std::thread::sleep(Duration::from_millis(10));
    }
}
