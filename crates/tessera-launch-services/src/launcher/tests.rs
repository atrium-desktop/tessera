use super::*;
use std::path::PathBuf;

/// Minimal stand-in for an `Entry`, used to exercise the launcher without
/// a desktop scan.
struct Src {
    exec: Option<&'static str>,
    terminal: bool,
    icon: Option<&'static str>,
    wd: Option<PathBuf>,
}
impl LaunchSource for Src {
    fn id(&self) -> &str {
        "test.desktop"
    }
    fn name(&self) -> &str {
        "Test"
    }
    fn exec(&self) -> Option<&str> {
        self.exec
    }
    fn icon(&self) -> Option<&str> {
        self.icon
    }
    fn terminal(&self) -> bool {
        self.terminal
    }
    fn working_dir(&self) -> Option<&Path> {
        self.wd.as_deref()
    }
}

#[test]
fn no_exec_is_an_error() {
    let s = Src {
        exec: None,
        terminal: false,
        icon: None,
        wd: None,
    };
    let err = launch(&s as &dyn LaunchSource, &LaunchOpts::default()).unwrap_err();
    assert!(matches!(err, LaunchError::NoExec(_)), "{err:?}");
}

#[test]
fn detached_child_outlives_parent() {
    // Launch a command that writes a sentinel after a short delay. Because
    // the child is setsid-forked, this process does not wait for it.
    let dir = tempfile_dir();
    let marker = dir.path().join("out.txt");
    let s = Src {
        exec: Some("sh -c %f"),
        terminal: false,
        icon: None,
        wd: Some(dir.path().to_path_buf()),
    };
    // Publish only after the shell has closed the file. Redirection alone
    // creates an empty marker before echo writes its contents.
    let payload = "sleep 0.1 && echo det > out.tmp && mv out.tmp out.txt".to_owned();
    let opts = LaunchOpts {
        files: vec![payload],
        ..Default::default()
    };
    let report = launch(&s as &dyn LaunchSource, &opts).unwrap();
    assert!(report.pid > 0);

    let mut ok = false;
    for _ in 0..300 {
        if marker.exists() {
            ok = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(ok, "detached child never wrote the marker");
    assert_eq!(std::fs::read_to_string(&marker).unwrap().trim(), "det");

    let supervisor = std::path::PathBuf::from(format!("/proc/{}/stat", report.pid));
    for _ in 0..300 {
        if !supervisor.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(
        !supervisor.exists(),
        "setsid supervisor {} was not reaped",
        report.pid
    );
}

#[test]
fn detached_child_inherits_display_env() {
    let dir = tempfile_dir();
    let marker = dir.path().join("env.txt");
    let s = Src {
        exec: Some("sh -c %f"),
        terminal: false,
        icon: None,
        wd: Some(dir.path().to_path_buf()),
    };
    let payload = r#"echo "$PATH" > env.tmp && mv env.tmp env.txt"#.to_owned();
    let opts = LaunchOpts {
        files: vec![payload],
        ..Default::default()
    };
    launch(&s as &dyn LaunchSource, &opts).unwrap();
    let mut got = String::new();
    for _ in 0..300 {
        if let Ok(s) = std::fs::read_to_string(&marker) {
            got = s;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(!got.trim().is_empty(), "PATH not inherited by child");
}

#[test]
fn session_bus_and_desktop_vars_are_forwarded() {
    let mut cmd = Command::new("true");
    inherit_display_env(&mut cmd, Some("wayland-9"));
    let forwarded: std::collections::BTreeMap<String, Option<String>> = cmd
        .get_envs()
        .map(|(key, value)| {
            (
                key.to_string_lossy().into_owned(),
                value.map(|v| v.to_string_lossy().into_owned()),
            )
        })
        .collect();
    assert_eq!(
        forwarded.get("WAYLAND_DISPLAY").and_then(|v| v.as_deref()),
        Some("wayland-9")
    );
    // Only read the shared test process environment; never mutate it.
    // Each whitelisted session variable that is set must reach the child.
    for var in [
        "XDG_RUNTIME_DIR",
        "XDG_CURRENT_DESKTOP",
        "DBUS_SESSION_BUS_ADDRESS",
        "TESSERA_IPC_SOCKET",
    ] {
        if let Ok(value) = std::env::var(var) {
            assert_eq!(
                forwarded.get(var).and_then(|v| v.as_deref()),
                Some(value.as_str()),
                "{var} not forwarded"
            );
        }
    }
}

#[test]
fn inherit_display_env_forwards_explicit_ipc_socket_override() {
    let mut cmd = Command::new("/bin/true");
    inherit_display_env_with(&mut cmd, Some("wayland-3"), |var| match var {
        "XDG_RUNTIME_DIR" => Some("/run/user/1000".into()),
        "TESSERA_IPC_SOCKET" => Some("/run/user/1000/tessera-dev-tty3/tessera.sock".into()),
        "UNRELATED_SECRET" => Some("must-not-leak".into()),
        _ => None,
    });
    let forwarded: std::collections::HashMap<String, Option<String>> = cmd
        .get_envs()
        .map(|(key, value)| {
            (
                key.to_string_lossy().into_owned(),
                value.map(|v| v.to_string_lossy().into_owned()),
            )
        })
        .collect();
    assert_eq!(
        forwarded.get("WAYLAND_DISPLAY").and_then(|v| v.as_deref()),
        Some("wayland-3")
    );
    assert_eq!(
        forwarded
            .get("TESSERA_IPC_SOCKET")
            .and_then(|v| v.as_deref()),
        Some("/run/user/1000/tessera-dev-tty3/tessera.sock")
    );
    assert!(!forwarded.contains_key("UNRELATED_SECRET"));
}

#[test]
fn foreground_waits_for_completion() {
    let dir = tempfile_dir();
    let marker = dir.path().join("foreground.txt");
    let s = Src {
        exec: Some("sh -c %f"),
        terminal: false,
        icon: None,
        wd: Some(dir.path().to_path_buf()),
    };
    let opts = LaunchOpts {
        files: vec!["printf done > foreground.txt".into()],
        foreground: true,
        ..Default::default()
    };
    let report = launch(&s as &dyn LaunchSource, &opts).unwrap();
    assert!(report.pid > 0);
    assert_eq!(std::fs::read_to_string(marker).unwrap(), "done");
}

#[test]
fn foreground_reports_nonzero_exit() {
    let s = Src {
        exec: Some("exit 7"),
        terminal: false,
        icon: None,
        wd: None,
    };
    let opts = LaunchOpts {
        foreground: true,
        ..Default::default()
    };
    let err = launch(&s as &dyn LaunchSource, &opts).unwrap_err();
    assert!(matches!(err, LaunchError::Exit { .. }), "{err:?}");
}

#[test]
fn terminal_wrapping_runs_headlessly() {
    let s = Src {
        exec: Some("true"),
        terminal: true,
        icon: None,
        wd: None,
    };
    let opts = LaunchOpts {
        foreground: true,
        // `true` accepts the generated `-e <command>` arguments without
        // opening a real terminal window or depending on the host's
        // graphical session.
        terminal: Some("true".into()),
        ..Default::default()
    };
    launch(&s as &dyn LaunchSource, &opts).expect("headless terminal wrapper");
}

#[test]
fn terminal_emulator_precedence() {
    assert_eq!(
        terminal_emulator_with_env(&LaunchOpts::default(), None),
        "xterm"
    );
    assert_eq!(
        terminal_emulator_with_env(&LaunchOpts::default(), Some("foot")),
        "foot"
    );
    assert_eq!(
        terminal_emulator_with_env(
            &LaunchOpts {
                terminal: Some("foot --".into()),
                ..Default::default()
            },
            Some("ignored"),
        ),
        "foot --"
    );
}

#[test]
fn interaction_domain_sandbox_is_fail_closed_and_parent_bound() {
    if !Path::new(BWRAP).is_file() {
        return;
    }
    let (_portal_dir, portal, portal_path) = wayland_portal();
    let sandbox = InteractionDomainSandbox {
        interaction_domain_id: 9,
        wayland_listener: portal,
        wayland_socket_path: portal_path,
        app_id: "test.desktop".into(),
        limits: InteractionDomainResourceLimits::default(),
    };
    let mut command = Command::new(BWRAP);
    append_bubblewrap_args(&mut command, "true", &sandbox, true).unwrap();
    let args = command
        .get_args()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    assert!(args.iter().any(|arg| arg == "--unshare-all"));
    assert!(args.iter().any(|arg| arg == "--unshare-user"));
    assert!(args.iter().any(|arg| arg == "--disable-userns"));
    assert!(args.iter().any(|arg| arg == "--assert-userns-disabled"));
    assert!(args.iter().any(|arg| arg == "--die-with-parent"));
    assert!(args.iter().any(|arg| arg == "--cap-drop"));
    assert!(!args.iter().any(|arg| arg == "--share-net"));
    assert!(args.windows(2).any(|pair| pair == ["--tmpfs", "/dev/shm"]));
}

const SANDBOX_TEST_DELEGATED_ENV: &str = "TESSERA_SANDBOX_TEST_DELEGATED";
const SANDBOX_TEST_MARKER_ENV: &str = "TESSERA_SANDBOX_TEST_MARKER";

/// Run a kernel-level Interaction Domain sandbox test inside a transient
/// delegated `systemd --user` unit when the current test process does not
/// already own `cpu`/`memory`/`pids` controller delegation.
fn run_in_delegated_cgroup_unit(test_name: &str, body: impl FnOnce()) {
    if std::env::var_os(SANDBOX_TEST_DELEGATED_ENV).is_some() {
        if let Some(marker) = std::env::var_os(SANDBOX_TEST_MARKER_ENV) {
            std::fs::write(&marker, b"started").expect("write delegated test marker");
        }
        prepare_interaction_domain_host()
            .expect("delegated systemd unit must provide cpu/memory/pids cgroup delegation");
        body();
        return;
    }

    if prepare_interaction_domain_host().is_ok() {
        body();
        return;
    }

    let current_exe = std::env::current_exe().expect("locate current test binary");
    let marker_dir = tempfile_dir();
    let marker_path = marker_dir.path().join("started");
    let unit = format!(
        "tessera-sandbox-test-{}-{}",
        std::process::id(),
        test_name.rsplit("::").next().unwrap_or("case")
    );
    let output = match Command::new("systemd-run")
        .args([
            "--user",
            "--wait",
            "--pipe",
            "--collect",
            "--quiet",
            "--unit",
            &unit,
            "--property=Delegate=cpu memory pids",
        ])
        .arg(format!("--setenv={SANDBOX_TEST_DELEGATED_ENV}=1"))
        .arg(format!(
            "--setenv={SANDBOX_TEST_MARKER_ENV}={}",
            marker_path.display()
        ))
        .arg(&current_exe)
        .args(["--exact", test_name, "--test-threads=1", "--nocapture"])
        .output()
    {
        Ok(output) => output,
        Err(error) => {
            eprintln!(
                "skipping real Interaction Domain cgroup test ({test_name}): systemd-run unavailable: {error}"
            );
            return;
        }
    };

    if !marker_path.exists() {
        assert!(
            !output.status.success(),
            "delegated unit exited successfully without running {test_name}; check --exact test name"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        eprintln!(
            "skipping real Interaction Domain cgroup test ({test_name}): delegated systemd user unit unavailable ({}): {}",
            output.status,
            stderr.trim()
        );
        return;
    }

    assert!(
        output.status.success(),
        "delegated Interaction Domain sandbox test {test_name} failed ({}):\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

#[test]
fn sandbox_portal_is_host_unlinked_and_accepts_multiple_connections() {
    if !Path::new(BWRAP).is_file() || !Path::new("/usr/bin/wayland-info").is_file() {
        return;
    }
    run_in_delegated_cgroup_unit(
        "launcher::tests::sandbox_portal_is_host_unlinked_and_accepts_multiple_connections",
        || {
            let (_portal_dir, portal, portal_path) = wayland_portal();
            let compositor_listener = portal.try_clone().unwrap();
            let removed_path = portal_path.clone();
            let mut pre_gate_connection = std::os::unix::net::UnixStream::connect(&portal_path)
                .expect("model a same-UID pre-gate connection");
            let source = Src {
                exec: Some("sh -c %f"),
                terminal: false,
                icon: None,
                wd: None,
            };
            let opts = LaunchOpts {
                files: vec!["wayland-info & wayland-info & wait".into()],
                sandbox: Some(InteractionDomainSandbox {
                    interaction_domain_id: 10,
                    wayland_listener: portal,
                    wayland_socket_path: portal_path,
                    app_id: "test.desktop".into(),
                    limits: InteractionDomainResourceLimits::default(),
                }),
                ..Default::default()
            };
            let mut launch = launch_managed(&source, &opts).unwrap();
            assert!(
                !removed_path.exists(),
                "portal must have no host pathname after the sandbox gate opens"
            );
            pre_gate_connection
                .set_read_timeout(Some(std::time::Duration::from_secs(1)))
                .unwrap();
            let mut discarded = [0u8; 1];
            match pre_gate_connection.read(&mut discarded) {
                Ok(0) => {}
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::BrokenPipe
                    ) => {}
                result => panic!("pre-gate connection remained usable: {result:?}"),
            }
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
            let mut accepted = 0;
            while accepted < 2 && std::time::Instant::now() < deadline {
                match compositor_listener.accept() {
                    Ok((connection, _)) => {
                        drop(connection);
                        accepted += 1;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    Err(error) => panic!("portal accept failed: {error}"),
                }
            }
            assert_eq!(
                accepted, 2,
                "one sandboxed application instance must be able to open multiple Wayland connections"
            );
            launch.terminate().unwrap();
        },
    );
}

#[test]
fn managed_interaction_domain_process_can_be_paused_resumed_and_revoked() {
    if !Path::new(BWRAP).is_file() {
        return;
    }
    run_in_delegated_cgroup_unit(
        "launcher::tests::managed_interaction_domain_process_can_be_paused_resumed_and_revoked",
        || {
            let (_portal_dir, portal, portal_path) = wayland_portal();
            let source = Src {
                exec: Some("sh -c %f"),
                terminal: false,
                icon: None,
                wd: None,
            };
            let opts = LaunchOpts {
                // The worker deliberately escapes the bubblewrap supervisor's
                // process group/session. Only the cgroup freezer/kill boundary can
                // still control it as one unit.
                files: vec!["setsid sh -c 'while :; do sleep 1; done' & wait".into()],
                sandbox: Some(InteractionDomainSandbox {
                    interaction_domain_id: 11,
                    wayland_listener: portal,
                    wayland_socket_path: portal_path,
                    app_id: "test.desktop".into(),
                    limits: InteractionDomainResourceLimits::default(),
                }),
                ..Default::default()
            };
            let mut launch = launch_managed(&source, &opts).unwrap();
            assert!(
                launch.report().resource_limits_enforced,
                "managed launches must fail instead of dropping resource controls"
            );
            assert_eq!(
                std::fs::read_to_string(launch.cgroup.path.join("memory.max"))
                    .unwrap()
                    .trim(),
                InteractionDomainResourceLimits::default()
                    .memory_max_bytes
                    .to_string()
            );
            assert_eq!(
                std::fs::read_to_string(launch.cgroup.path.join("pids.max"))
                    .unwrap()
                    .trim(),
                InteractionDomainResourceLimits::default()
                    .pids_max
                    .to_string()
            );
            assert_eq!(
                std::fs::read_to_string(launch.cgroup.path.join("cpu.weight"))
                    .unwrap()
                    .trim(),
                InteractionDomainResourceLimits::default()
                    .cpu_weight
                    .to_string()
            );
            assert_eq!(
                std::fs::read_to_string(launch.cgroup.path.join("memory.oom.group"))
                    .unwrap()
                    .trim(),
                "1"
            );
            assert_eq!(
                std::fs::read_to_string(launch.cgroup.path.join("memory.swap.max"))
                    .unwrap()
                    .trim(),
                "0"
            );
            std::thread::sleep(std::time::Duration::from_millis(100));
            assert!(
                launch.is_running().unwrap(),
                "bubblewrap exited during sandbox setup"
            );
            launch.pause().unwrap();
            assert!(
                std::fs::read_to_string(launch.cgroup.path.join("cgroup.events"))
                    .unwrap()
                    .lines()
                    .any(|line| line == "frozen 1"),
                "complete Interaction Domain cgroup was not frozen"
            );
            launch.resume().unwrap();
            assert!(
                std::fs::read_to_string(launch.cgroup.path.join("cgroup.events"))
                    .unwrap()
                    .lines()
                    .any(|line| line == "frozen 0"),
                "complete Interaction Domain cgroup did not resume"
            );
            launch.terminate().unwrap();
            assert!(!launch.is_running().unwrap());
        },
    );
}

fn tempfile_dir() -> tempfile::TempDir {
    tempfile::tempdir().expect("tempdir")
}

fn wayland_portal() -> (tempfile::TempDir, UnixListener, PathBuf) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("wayland");
    let listener = UnixListener::bind(&path).unwrap();
    listener.set_nonblocking(true).unwrap();
    (directory, listener, path)
}

#[test]
fn scope_component_sanitizes_desktop_ids_and_special_characters() {
    assert_eq!(
        sanitize_scope_component("org.gnome.Terminal.desktop"),
        "org-gnome-Terminal"
    );
    assert_eq!(sanitize_scope_component("alacritty.desktop"), "alacritty");
    assert_eq!(sanitize_scope_component("///..."), "app");
    assert_eq!(sanitize_scope_component(""), "app");
    let long = "a".repeat(80);
    assert_eq!(sanitize_scope_component(&long).len(), 48);
}

#[test]
fn app_scope_units_are_unique_and_follow_xdg_naming() {
    let first = next_app_scope_unit("org.example.Editor.desktop");
    let second = next_app_scope_unit("org.example.Editor.desktop");
    assert!(first.starts_with("app-tessera-org-example-Editor-"));
    assert!(first.ends_with(".scope"));
    assert_ne!(
        first, second,
        "consecutive launches must not collide on scope name"
    );
}

#[test]
fn ordinary_launch_command_wraps_with_systemd_app_slice_when_enabled() {
    let src = Src {
        exec: Some("echo ok"),
        terminal: false,
        icon: None,
        wd: None,
    };
    let opts = LaunchOpts::default();
    let scoped =
        build_ordinary_launch_command(&src, "echo ok", &opts, Some(Path::new(SYSTEMD_RUN)))
            .unwrap();
    assert_eq!(scoped.get_program(), SYSTEMD_RUN);
    let args: Vec<&str> = scoped.get_args().map(|arg| arg.to_str().unwrap()).collect();
    assert!(args.contains(&"--user"));
    assert!(args.contains(&"--scope"));
    assert!(args.contains(&"--slice=app.slice"));
    assert!(args.contains(&"--collect"));
    assert!(args.contains(&SETSID));
    assert!(args.contains(&"--fork"));

    let fallback = build_ordinary_launch_command(&src, "echo ok", &opts, None).unwrap();
    assert_eq!(fallback.get_program(), SETSID);
}

#[test]
fn detached_launch_enters_app_slice_when_systemd_user_is_available() {
    if !systemd_user_scope_available() {
        return;
    }
    let dir = tempfile_dir();
    let tmp_marker = dir.path().join("cgroup.txt.tmp");
    let marker = dir.path().join("cgroup.txt");
    let src = Src {
        exec: Some("sh -c %f"),
        terminal: false,
        icon: None,
        wd: Some(dir.path().to_path_buf()),
    };
    // Write to a sibling temp file and atomically rename so the polling loop
    // never observes an empty file between open(O_CREAT) and write().
    let payload = format!(
        "cat /proc/self/cgroup > {} && mv {} {}",
        tmp_marker.display(),
        tmp_marker.display(),
        marker.display()
    );
    let opts = LaunchOpts {
        files: vec![payload],
        ..Default::default()
    };
    launch(&src as &dyn LaunchSource, &opts).unwrap();

    for _ in 0..300 {
        if marker.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let cgroup = std::fs::read_to_string(&marker).expect("child wrote its cgroup");
    assert!(
        cgroup.contains("/app.slice/app-tessera-test-"),
        "ordinary launched app must run in app.slice, got: {cgroup}"
    );
}

#[test]
fn reaper_runs_fallback_when_primary_scope_exits_nonzero() {
    let dir = tempfile_dir();
    let tmp_marker = dir.path().join("fallback.txt.tmp");
    let marker = dir.path().join("fallback.txt");
    let failing_primary = Command::new("/bin/sh")
        .args(["-c", "exit 1"])
        .spawn()
        .expect("spawn failing primary");
    let mut fallback = Command::new("/bin/sh");
    fallback.args([
        "-c",
        &format!(
            "echo ok > {} && mv {} {}",
            tmp_marker.display(),
            tmp_marker.display(),
            marker.display()
        ),
    ]);
    reap_detached(failing_primary, Some(fallback));

    for _ in 0..300 {
        if marker.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(
        std::fs::read_to_string(&marker)
            .expect("reaper must execute fallback when primary fails")
            .trim(),
        "ok"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn ordinary_launch_restores_desktop_umask_from_compositor_0077() {
    // Verify `reset_ordinary_child_process` clears an inherited `0077` mask
    // back to `0022` inside a forked child without mutating the test runner's
    // process-wide umask.
    let mut probe = Command::new("/bin/sh");
    probe.args(["-c", "umask"]);
    // SAFETY: `pre_exec` closures run sequentially in the forked child and
    // invoke only async-signal-safe syscalls.
    unsafe {
        probe.pre_exec(|| {
            libc::umask(0o077);
            reset_ordinary_child_process()
        });
    }
    let out = probe.output().expect("run umask transition probe");
    assert!(out.status.success(), "probe failed: {}", out.status);
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "0022",
        "reset_ordinary_child_process must restore 0022 from compositor UMask=0077"
    );

    // Also verify `build_ordinary_launch_command` wires `prepare_ordinary_child`.
    let dir = tempfile_dir();
    let marker = dir.path().join("umask.txt");
    let mut cmd = build_ordinary_launch_command(
        &Src {
            exec: Some("sh -c %f"),
            terminal: false,
            icon: None,
            wd: Some(dir.path().to_path_buf()),
        },
        &format!("umask > {}", marker.display()),
        &LaunchOpts {
            foreground: true,
            ..Default::default()
        },
        None,
    )
    .unwrap();
    let status = cmd.status().expect("run ordinary foreground command");
    assert!(status.success(), "command failed: {status}");
    assert_eq!(
        std::fs::read_to_string(&marker)
            .expect("child wrote its umask")
            .trim(),
        "0022"
    );
}
