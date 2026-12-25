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

#[derive(Default)]
struct ShellHandler {
    settings: std::sync::Mutex<tessera_protocol::SettingsSnapshot>,
}

fn notification(id: u64) -> Notification {
    Notification {
        id,
        summary: format!("Message {id}"),
        body: "posted by the test".into(),
        app_id: None,
        external_id: None,
        at_ms: 0,
    }
}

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
        let mut snapshot = self.settings.lock().unwrap().clone();
        snapshot.preferences.material = tessera_desktop::settings::Material::Frosted;
        snapshot
    }

    fn notifications(&self) -> Vec<Notification> {
        vec![notification(1)]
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
    mut done: impl FnMut(&mut tessera_wayland::Server) -> bool,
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

/// Locate Mesa's software Vulkan driver (`lavapipe`), which presents through `wl_shm`.
fn software_icd() -> Option<std::path::PathBuf> {
    let dir = std::path::Path::new("/usr/share/vulkan/icd.d");
    [
        format!("lvp_icd.{}.json", std::env::consts::ARCH),
        "lvp_icd.json".into(),
    ]
    .into_iter()
    .map(|name| dir.join(name))
    .find(|path| path.is_file())
}

fn spawn_on_socket(
    mut command: Command,
    endpoint: std::os::unix::net::UnixStream,
) -> std::io::Result<Child> {
    let fd = endpoint.as_raw_fd();
    command.env("WAYLAND_SOCKET", fd.to_string());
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
    command.spawn()
}

struct Fixture {
    shell: Shell,
    server: tessera_wayland::Server,
    handler: Arc<ShellHandler>,
    ipc: IpcServer,
    _runtime: tempfile::TempDir,
}

fn start_shell() -> Fixture {
    let software_icd = software_icd().expect(
        "Mesa software Vulkan driver (lvp_icd*.json under /usr/share/vulkan/icd.d) must be installed for native shell E2E tests",
    );
    let runtime = tempfile::tempdir().unwrap();
    let handler = Arc::new(ShellHandler::default());
    let ipc = IpcServer::start(&runtime.path().join("tessera.sock"), Arc::clone(&handler)).unwrap();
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
    let log = runtime.path().join("shell.jsonl");
    let mut command = Command::new(crate::common::binary("tessera-shell"));
    command
        .env("XDG_RUNTIME_DIR", runtime.path())
        // The shell persists dock state and reads configuration; keep both
        // inside the test's scratch directory.
        .env("XDG_STATE_HOME", runtime.path().join("state"))
        .env("XDG_CONFIG_HOME", runtime.path().join("config"))
        .env("HOME", runtime.path())
        // Tray registration on the desktop bus can independently dirty an
        // open Control Center. This fixture owns only the private IPC server.
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/dev/null")
        .env_remove("TESSERA_IPC_SOCKET")
        .env_remove("WAYLAND_DISPLAY")
        .env("VK_DRIVER_FILES", &software_icd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .env("TESSERA_LOG_FORMAT", "json")
        .env("RUST_LOG", "info,tessera::shell_frame=trace")
        .stderr(fs::File::create(&log).unwrap());
    let mut shell = Shell(spawn_on_socket(command, endpoint).unwrap(), log);

    // The shell binds its panel and subscribes; nothing draws yet, so the
    // panel stays unmapped.
    let generation_revision = server.shell_revision();
    let bound = pump(&mut server, &mut shell, Duration::from_secs(10), |server| {
        server.shell_revision() != generation_revision
    });
    // The software driver is present. A successful device startup also logs
    // "Vulkan", so matching that text can hide later panel protocol failures.
    assert_eq!(
        bound,
        Some(true),
        "shell exited or timed out before binding its panel: {}",
        stderr_of(&shell)
    );
    Fixture {
        shell,
        server,
        handler,
        ipc,
        _runtime: runtime,
    }
}

// The 800×600 fixture places the search row at y=96 with height 54.
// During reveal, every change in the rounded caret position commits a new
// text-input-v3 serial. Our single-shot IME cannot acknowledge a newer
// commit crossing its Done event, so start editing at the final position.
fn pivot_ready(state: &tessera_primitives::input::TextInputState) -> bool {
    state.enabled
        && state
            .cursor_rect
            .is_some_and(|(_, y, _, h)| y == 96 + (54 - h + 1) / 2)
}

#[test]
fn pivot_reports_the_editor_caret_and_applies_ime_transactions() {
    use tessera_primitives::input::{TextInputEvent as Event, TextInputState};
    use tessera_wayland::{ShellCommand, ShellPresentMode, ShellSurface};
    let mut fixture = start_shell();
    let server = &mut fixture.server;
    let shell = &mut fixture.shell;
    let present = |server: &mut tessera_wayland::Server, mode| {
        assert!(server.send_shell_command(&ShellCommand::Present {
            surface: ShellSurface::Pivot,
            mode
        }));
    };
    let wait = |server: &mut tessera_wayland::Server,
                shell: &mut Shell,
                check: &dyn Fn(&TextInputState) -> bool| {
        let mut observed = None;
        let done = pump_frames(server, shell, Duration::from_secs(5), |s| {
            for state in s.take_text_input_states() {
                let matches = check(&state);
                observed = Some(state);
                if matches {
                    return true;
                }
            }
            false
        });
        assert_eq!(
            done,
            Some(true),
            "last editor state {observed:?}, shell {}",
            stderr_of(shell)
        );
        observed.unwrap()
    };
    present(server, ShellPresentMode::Open);
    let initial = wait(server, shell, &pivot_ready);
    let (x, y, w, h) = initial.cursor_rect.unwrap();
    // Centered 540px Pivot panel on the 800x600 test output (x=130, y=96, search_h=54).
    assert!(
        (160..220).contains(&x) && (95..155).contains(&y) && w > 0 && h > 0,
        "unexpected pivot caret rect: ({x}, {y}, {w}, {h})"
    );
    server.text_input_event(&Event::Preedit {
        text: Some("pin".into()),
        cursor_begin: 3,
        cursor_end: 3,
    });
    server.text_input_event(&Event::Done);
    wait(server, shell, &|s| {
        s.surrounding_text.as_deref() == Some("") && s.cursor_rect.is_some_and(|r| r.0 > x)
    });
    server.text_input_event(&Event::Commit(Some("拼音".into())));
    server.text_input_event(&Event::Done);
    wait(server, shell, &|s| {
        s.surrounding_text.as_deref() == Some("拼音") && s.cursor == 6 && s.anchor == 6
    });
    server.text_input_event(&Event::DeleteSurrounding {
        before_length: 3,
        after_length: 0,
    });
    server.text_input_event(&Event::Commit(Some("写".into())));
    server.text_input_event(&Event::Done);
    wait(server, shell, &|s| {
        s.surrounding_text.as_deref() == Some("拼写")
    });
    use tessera_primitives::input::{ButtonState, InputEvent};
    server.forward_input(
        &[
            InputEvent::Key {
                code: 105,
                state: ButtonState::Pressed,
            },
            InputEvent::Key {
                code: 105,
                state: ButtonState::Released,
            },
        ],
        &tessera_desktop::keybind::Keymap::defaults(),
    );
    wait(server, shell, &|s| {
        s.cursor == 3 && s.anchor == 3 && s.change_cause == 1
    });
    present(server, ShellPresentMode::Close);
    wait(server, shell, &|s| !s.enabled);
}

#[test]
fn pivot_copies_a_calculation_to_the_private_test_seat() {
    use tessera_primitives::input::{ButtonState, InputEvent, TextInputEvent};
    use tessera_wayland::{ShellCommand, ShellPresentMode, ShellSurface};
    let mut fixture = start_shell();
    let server = &mut fixture.server;
    let shell = &mut fixture.shell;
    assert!(server.send_shell_command(&ShellCommand::Present {
        surface: ShellSurface::Pivot,
        mode: ShellPresentMode::Open,
    }));
    assert_eq!(
        pump_frames(server, shell, Duration::from_secs(5), |s| {
            s.take_text_input_states().iter().any(pivot_ready)
        }),
        Some(true)
    );
    server.text_input_event(&TextInputEvent::Commit(Some("=6*7".into())));
    server.text_input_event(&TextInputEvent::Done);
    assert_eq!(
        pump_frames(server, shell, Duration::from_secs(5), |s| {
            s.take_text_input_states()
                .iter()
                .any(|state| state.surrounding_text.as_deref() == Some("=6*7"))
        }),
        Some(true)
    );
    server.forward_input(
        &[
            InputEvent::Key {
                code: 28,
                state: ButtonState::Pressed,
            },
            InputEvent::Key {
                code: 28,
                state: ButtonState::Released,
            },
        ],
        &tessera_desktop::keybind::Keymap::defaults(),
    );
    assert_eq!(
        pump_frames(server, shell, Duration::from_secs(5), |s| {
            s.take_text_input_states()
                .iter()
                .any(|state| !state.enabled)
        }),
        Some(true)
    );
    let mut paste = Command::new("wl-paste");
    paste
        .arg("--no-newline")
        .env_remove("WAYLAND_DISPLAY")
        .env("XDG_RUNTIME_DIR", fixture._runtime.path())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = match spawn_on_socket(paste, server.connect_client().unwrap()) {
        Ok(child) => child,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        Err(e) => panic!("spawning wl-paste: {e}"),
    };
    if pump_frames(server, shell, Duration::from_secs(5), |_| {
        child.try_wait().unwrap().is_some()
    }) != Some(true)
    {
        let _ = child.kill();
    }
    let result = child.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "wl-paste: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(result.stdout, b"42");
}

#[test]
fn the_shell_docks_reserves_survives_a_stop_and_retires_cleanly() {
    let Fixture {
        mut shell,
        mut server,
        handler,
        ipc,
        _runtime,
    } = start_shell();
    let log = shell.1.clone();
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
    let heartbeat = |server: &mut tessera_wayland::Server, shell: &mut Shell| {
        assert!(server.ping_shell_client());
        assert_eq!(
            pump(server, shell, Duration::from_secs(2), |s| {
                s.shell_liveness() != tessera_wayland::ShellLiveness::Awaiting
            }),
            Some(true)
        );
    };
    // Expanding the input region sends wl_pointer.enter. The first pong
    // can share its dispatch batch and precede the resulting hover repaint.
    // A second ping, issued only after that pong, crosses the shell's tick.
    // Keep frame callbacks withheld throughout both round trips.
    heartbeat(&mut server, &mut shell);
    heartbeat(&mut server, &mut shell);
    assert!(server.frame_callbacks_pending());
    let held = generation(&server);
    for _ in 0..3 {
        heartbeat(&mut server, &mut shell);
        assert_eq!(
            generation(&server),
            held,
            "a heartbeat advanced the animation: {}",
            stderr_of(&shell)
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

    // Observe the actual client geometry after live configuration changes.
    // The retained snapshot by itself must never present a banner.
    use tessera_desktop::hot_zone::{Corner, HotZoneBinding, HotZonePlace, HotZoneTarget};
    use tessera_wayland::{ShellCommand, ShellPresentMode, ShellSurface};
    let cards = |s: &tessera_wayland::Server| {
        s.shell_backdrop_bodies()
            .iter()
            .filter(|body| body.bounds[2] == 396. && body.bounds[3] == 78.)
            .map(|body| body.bounds)
            .collect::<Vec<_>>()
    };
    assert!(cards(&server).is_empty());
    ipc.broadcast(tessera_protocol::Event::Notified {
        notification: notification(1),
    });
    assert_eq!(
        pump_frames(&mut server, &mut shell, Duration::from_secs(3), |s| {
            cards(s)
                .iter()
                .any(|r| r[0] > 300. && r[0] < 420. && r[1] < 20.)
        }),
        Some(true),
        "no top banner: {:?}",
        server.shell_backdrop_bodies()
    );
    assert!(!server.shell_immersive());
    {
        let mut settings = handler.settings.lock().unwrap();
        settings.revision = 1;
        settings.hot_zones.bindings = Some(vec![HotZoneBinding::new(
            HotZonePlace::corner(Corner::BottomLeft),
            HotZoneTarget::Notifications,
        )]);
    }
    ipc.broadcast(tessera_protocol::Event::SettingsChanged { revision: 1 });
    assert_eq!(
        pump_frames(&mut server, &mut shell, Duration::from_secs(3), |s| {
            cards(s).iter().any(|r| r[0] < 20. && r[1] > 350.)
        }),
        Some(true),
        "the live banner missed the new anchor: {:?}",
        server.shell_backdrop_bodies()
    );
    assert!(server.send_shell_command(&ShellCommand::Present {
        surface: ShellSurface::Notifications,
        mode: ShellPresentMode::Open
    }));
    assert_eq!(
        pump_frames(&mut server, &mut shell, Duration::from_secs(5), |s| {
            s.shell_immersive()
                && cards(s).len() == 1
                && cards(s)[0][0] < 20.
                && cards(s)[0][1] > 300.
        }),
        Some(true),
        "history did not follow the banner: {:?}",
        server.shell_backdrop_bodies()
    );
    // A late close for the previous surface must leave the current one open.
    assert!(server.send_shell_command(&ShellCommand::Present {
        surface: ShellSurface::ControlCenter,
        mode: ShellPresentMode::Close
    }));
    ipc.broadcast(tessera_protocol::Event::Notified {
        notification: notification(2),
    });
    assert_eq!(
        pump_frames(&mut server, &mut shell, Duration::from_millis(500), |s| !s
            .shell_immersive()
            || cards(s).len() != 1),
        Some(false)
    );
    assert!(server.send_shell_command(&ShellCommand::Present {
        surface: ShellSurface::Notifications,
        mode: ShellPresentMode::Close
    }));
    assert_eq!(
        pump_frames(&mut server, &mut shell, Duration::from_secs(2), |s| {
            !s.shell_immersive() && cards(s).is_empty() && panel_size(s).1 <= dock_size.1
        }),
        Some(true),
        "history replayed a consumed banner after closing"
    );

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
