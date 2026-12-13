use super::isolated_test_server;
use crate::Server;

/// wl-clipboard prefers ext-data-control when the compositor offers it and
/// then never creates its invisible 1x1 focus-helper toplevel (ADR-0133).
/// This test runs the real `wl-copy`/`wl-paste` against the real server and
/// asserts both halves of that contract: the copy/paste round-trip succeeds,
/// and no "wl-clipboard" window ever appears in the window list — so neither
/// the window switcher nor the first-map focus policy can see it.
#[test]
#[ignore = "requires wl-clipboard with ext-data-control support"]
fn wl_clipboard_roundtrips_without_creating_a_window() {
    use std::io::Read as _;
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};
    use tessera_authority::authority::{Action, GrantLifecycle, PolicySet, Principal, Resource};

    struct Client(Child);
    impl Drop for Client {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn dispatch_without_windows(server: &mut Server) {
        server.dispatch();
        assert!(
            server.all_windows().is_empty(),
            "wl-clipboard created a focus-helper window"
        );
    }

    let (runtime_dir, mut server) = isolated_test_server();

    // Only the two clients on this private test display may use data control.
    // The registry test separately checks default denial on ordinary displays.
    server.policy_engine_mut().set_policy(
        &Principal::Anonymous,
        PolicySet::default().permit(
            Action::ClipboardControl,
            Resource::Session,
            GrantLifecycle::Session,
        ),
    );

    let command = |name: &str| {
        let mut cmd = Command::new(name);
        cmd.env_remove("WAYLAND_SOCKET")
            .env("XDG_RUNTIME_DIR", runtime_dir.path())
            .env("WAYLAND_DISPLAY", "wayland-0");
        cmd
    };

    // Keep the selection owner alive until the receiver has finished.
    let mut copy = Client(
        command("wl-copy")
            .args(["--foreground", "tessera-ext-data-control-probe"])
            .stdout(Stdio::null())
            .spawn()
            .expect("spawn wl-copy"),
    );
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        dispatch_without_windows(&mut server);
        if let Some(selection) = server
            .state
            .seat_runtime(crate::HUMAN_SEAT)
            .and_then(|seat| seat.selection.as_ref())
        {
            assert_eq!(
                selection.source_kind,
                crate::SelectionSourceKind::DataControl
            );
            break;
        }
        assert!(
            copy.0.try_wait().expect("poll wl-copy").is_none(),
            "wl-copy exited before setting the selection"
        );
        assert!(
            Instant::now() < deadline,
            "wl-copy did not set the selection"
        );
        std::thread::sleep(Duration::from_millis(1));
    }

    let mut paste = Client(
        command("wl-paste")
            .stdout(Stdio::piped())
            .spawn()
            .expect("spawn wl-paste"),
    );
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        dispatch_without_windows(&mut server);
        if let Some(status) = paste.0.try_wait().expect("poll wl-paste") {
            assert!(status.success(), "wl-paste failed: {status}");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "wl-paste did not finish within four seconds"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    let mut pasted = String::new();
    paste
        .0
        .stdout
        .take()
        .expect("wl-paste stdout")
        .read_to_string(&mut pasted)
        .expect("read pasted text");
    assert_eq!(
        pasted.trim_end(),
        "tessera-ext-data-control-probe",
        "clipboard round-trip lost the payload"
    );
}

/// The cross-family round-trip: a GUI-style client sets the selection
/// through `wl_data_device` (as every GTK/Qt app does on Ctrl+C), and a
/// clipboard manager — `wl-paste` over ext-data-control — reads it back.
///
/// This is the path where a data-control offer's `receive` must marshal the
/// `send` event for the *wl_data_source* interface: the two families use
/// different opcodes for the same logical event, and posting the wrong one
/// corrupts the source client's protocol stream instead of transferring the
/// payload. The probe logs `source-send` only when its wl_data_source
/// received a well-formed send.
#[test]
#[ignore = "requires wl-clipboard with ext-data-control support"]
fn wl_paste_reads_a_wl_data_device_selection() {
    let (_build, bin) =
        super::build_client_probe("clipboard_probe.c", &["stable/xdg-shell/xdg-shell.xml"]);
    let (runtime_dir, mut server) = isolated_test_server();

    let mut probe = std::process::Command::new(bin)
        .env("XDG_RUNTIME_DIR", runtime_dir.path())
        .env("WAYLAND_DISPLAY", "wayland-0")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn clipboard probe");
    let stderr = probe.stderr.take().unwrap();
    let lines = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let writer = std::sync::Arc::clone(&lines);
    std::thread::spawn(move || {
        use std::io::BufRead;
        for line in std::io::BufReader::new(stderr).lines() {
            match line {
                Ok(line) => writer.lock().unwrap().push(line),
                Err(_) => break,
            }
        }
    });
    let saw = |needle: &str| {
        lines
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.contains(needle))
    };

    // Wait for map + focus + set_selection. The probe is a first map of an
    // unseen app, so the first-map focus policy focuses it (ADR-0133).
    let mut ready = false;
    for _ in 0..4_000 {
        server.dispatch();
        if saw("selection-set") {
            ready = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(
        ready,
        "probe never set the selection; log:\n{}",
        lines.lock().unwrap().join("\n")
    );

    // A clipboard manager reads it back through ext-data-control.
    let mut paste = std::process::Command::new("wl-paste")
        .env("XDG_RUNTIME_DIR", runtime_dir.path())
        .env("WAYLAND_DISPLAY", "wayland-0")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn wl-paste");
    let mut paste_done = false;
    for _ in 0..4_000 {
        server.dispatch();
        if paste.try_wait().expect("poll wl-paste").is_some() {
            paste_done = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let _ = probe.kill();
    let _ = probe.wait();
    assert!(paste_done, "wl-paste did not finish; probe log:\n{}", {
        lines.lock().unwrap().join("\n")
    });
    let output = paste.wait_with_output().expect("collect wl-paste");
    assert!(
        output.status.success(),
        "wl-paste failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim_end(),
        "wl_data_device-side payload",
        "cross-family clipboard transfer lost the payload"
    );
    assert!(
        saw("source-send mime=text/plain"),
        "the wl_data_source never received a well-formed send event"
    );
}

/// The reverse cross-family round-trip: `wl-copy` (ext-data-control) sets
/// the selection while a GUI-style client holds keyboard focus, and that
/// client reads it back through `wl_data_device` — the focused app's Ctrl+V
/// path. Here the *wl_data_offer*'s `receive` must marshal `send` for an
/// *ext_data_control_source*, the mirror image of the opcode pitfall above.
#[test]
#[ignore = "requires wl-clipboard with ext-data-control support"]
fn focused_client_reads_a_wl_copy_selection() {
    let (_build, bin) =
        super::build_client_probe("clipboard_probe.c", &["stable/xdg-shell/xdg-shell.xml"]);
    let (runtime_dir, mut server) = isolated_test_server();

    // 1. The GUI client maps, takes focus, and listens on its data device.
    let mut probe = std::process::Command::new(bin)
        .env("XDG_RUNTIME_DIR", runtime_dir.path())
        .env("WAYLAND_DISPLAY", "wayland-0")
        .arg("paste")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn clipboard probe (paste)");
    let stderr = probe.stderr.take().unwrap();
    let lines = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let writer = std::sync::Arc::clone(&lines);
    std::thread::spawn(move || {
        use std::io::BufRead;
        for line in std::io::BufReader::new(stderr).lines() {
            match line {
                Ok(line) => writer.lock().unwrap().push(line),
                Err(_) => break,
            }
        }
    });
    let saw = |needle: &str| {
        lines
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.contains(needle))
    };

    let mut focused = false;
    for _ in 0..4_000 {
        server.dispatch();
        if saw("keyboard-enter") {
            focused = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(
        focused,
        "probe never gained focus; log:\n{}",
        lines.lock().unwrap().join("\n")
    );

    // 2. wl-copy sets the selection through ext-data-control while the GUI
    //    client is the focused one.
    let mut copy = std::process::Command::new("wl-copy")
        .env("XDG_RUNTIME_DIR", runtime_dir.path())
        .env("WAYLAND_DISPLAY", "wayland-0")
        .arg("data-control-side payload")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn wl-copy");
    let mut copy_done = false;
    for _ in 0..4_000 {
        server.dispatch();
        if copy.try_wait().expect("poll wl-copy").is_some() {
            copy_done = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(
        copy_done,
        "wl-copy did not finish: {}",
        String::from_utf8_lossy(&copy.wait_with_output().expect("collect").stderr)
    );

    // 3. The focused client must have been advertised the selection and
    //    pulled the payload through its wl_data_offer.
    let mut pasted = false;
    for _ in 0..4_000 {
        server.dispatch();
        if saw("pasted=data-control-side payload") {
            pasted = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let _ = probe.kill();
    let _ = probe.wait();
    assert!(
        pasted,
        "focused client never read the wl-copy selection; log:\n{}",
        lines.lock().unwrap().join("\n")
    );
    assert!(
        saw("selection-received"),
        "the focused client's data device was never notified of the change"
    );
}

/// tessera has no independent primary clipboard, so `set_primary_selection`
/// must not be an alias for the regular selection: clearing the primary
/// (`wl-copy -p --clear`) must leave the user's Ctrl+C clipboard intact,
/// and copying to primary must not replace it either.
#[test]
#[ignore = "requires wl-clipboard with ext-data-control support"]
fn primary_selection_clear_does_not_touch_the_regular_clipboard() {
    let (runtime_dir, mut server) = isolated_test_server();

    let run = |server: &mut Server, args: &[&str]| {
        let mut child = std::process::Command::new("wl-copy")
            .env("XDG_RUNTIME_DIR", runtime_dir.path())
            .env("WAYLAND_DISPLAY", "wayland-0")
            .args(args)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("spawn wl-copy");
        for _ in 0..4_000 {
            server.dispatch();
            if child.try_wait().expect("poll wl-copy").is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let _ = child.wait();
    };

    // 1. Set the regular clipboard.
    run(&mut server, &["regular-payload"]);
    // 2. Clear the primary selection (a manager feature this compositor
    //    does not model). Must be a no-op on the regular clipboard.
    run(&mut server, &["-p", "--clear"]);

    // 3. The regular clipboard still holds the first payload.
    let mut paste = std::process::Command::new("wl-paste")
        .env("XDG_RUNTIME_DIR", runtime_dir.path())
        .env("WAYLAND_DISPLAY", "wayland-0")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn wl-paste");
    let mut done = false;
    for _ in 0..4_000 {
        server.dispatch();
        if paste.try_wait().expect("poll wl-paste").is_some() {
            done = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(done, "wl-paste did not finish");
    let output = paste.wait_with_output().expect("collect wl-paste");
    assert!(
        output.status.success(),
        "wl-paste failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim_end(),
        "regular-payload",
        "clearing the primary selection must not clear the regular clipboard"
    );
}
