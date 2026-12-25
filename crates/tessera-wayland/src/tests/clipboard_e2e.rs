use super::isolated_test_server;
use crate::Server;

fn permit_anonymous_clipboard_control(server: &mut Server) {
    use tessera_authority::authority::{Action, GrantLifecycle, PolicySet, Principal, Resource};
    server.policy_engine_mut().set_policy(
        &Principal::Anonymous,
        PolicySet::default().permit(
            Action::ClipboardControl,
            Resource::Session,
            GrantLifecycle::Session,
        ),
    );
}

/// wl-clipboard prefers ext-data-control when the compositor offers it and
/// then never creates its invisible 1x1 focus-helper toplevel (ADR-0133).
/// This test runs the real `wl-copy`/`wl-paste` against the real server and
/// asserts both halves of that contract: the copy/paste round-trip succeeds,
/// and no "wl-clipboard" window ever appears in the window list — so neither
/// Reel nor the first-map focus policy can see it.
#[test]
#[ignore = "requires wl-clipboard with ext-data-control support"]
fn wl_clipboard_roundtrips_without_creating_a_window() {
    use std::io::Read as _;
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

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
    permit_anonymous_clipboard_control(&mut server);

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
            .and_then(|seat| seat.clipboard.selection())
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
    permit_anonymous_clipboard_control(&mut server);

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
    permit_anonymous_clipboard_control(&mut server);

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
    permit_anonymous_clipboard_control(&mut server);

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

// ----- Fast in-process Wayland protocol regression tests --------------------

mod protocol_regressions {
    use super::*;
    use crate::{HUMAN_SEAT, SeatCapabilities, SeatRuntime};
    use std::io::Read as _;
    use std::os::fd::{AsFd, FromRawFd, OwnedFd};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use wayland_client::protocol::{
        wl_callback, wl_compositor, wl_data_device, wl_data_device_manager, wl_data_offer,
        wl_data_source, wl_keyboard, wl_registry, wl_seat, wl_surface,
    };
    use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};
    use wayland_protocols::ext::data_control::v1::client::{
        ext_data_control_device_v1, ext_data_control_manager_v1, ext_data_control_offer_v1,
        ext_data_control_source_v1,
    };
    use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};

    #[derive(Default)]
    struct ClipPeer {
        globals: Vec<(u32, String, u32)>,
        wl_source_cancelled: usize,
        dc_source_cancelled: usize,
        /// `true` for a non-null offer, `false` for `selection(null)`.
        wl_selections: Vec<bool>,
        dc_selections: Vec<bool>,
        last_wl_offer: Option<wl_data_offer::WlDataOffer>,
        event_order: Vec<&'static str>,
    }

    impl Dispatch<wl_registry::WlRegistry, ()> for ClipPeer {
        fn event(
            state: &mut Self,
            _: &wl_registry::WlRegistry,
            event: wl_registry::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global {
                name,
                interface,
                version,
            } = event
            {
                state.globals.push((name, interface, version));
            }
        }
    }

    impl Dispatch<wl_callback::WlCallback, Arc<AtomicBool>> for ClipPeer {
        fn event(
            _: &mut Self,
            _: &wl_callback::WlCallback,
            _: wl_callback::Event,
            done: &Arc<AtomicBool>,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            done.store(true, Ordering::SeqCst);
        }
    }

    wayland_client::delegate_noop!(ClipPeer: ignore wl_compositor::WlCompositor);
    wayland_client::delegate_noop!(ClipPeer: ignore wl_surface::WlSurface);
    wayland_client::delegate_noop!(ClipPeer: ignore wl_seat::WlSeat);
    wayland_client::delegate_noop!(ClipPeer: ignore wl_data_device_manager::WlDataDeviceManager);
    wayland_client::delegate_noop!(ClipPeer: ignore wl_data_offer::WlDataOffer);
    wayland_client::delegate_noop!(ClipPeer: ignore ext_data_control_manager_v1::ExtDataControlManagerV1);
    wayland_client::delegate_noop!(ClipPeer: ignore ext_data_control_offer_v1::ExtDataControlOfferV1);
    wayland_client::delegate_noop!(ClipPeer: ignore xdg_wm_base::XdgWmBase);
    wayland_client::delegate_noop!(ClipPeer: ignore xdg_surface::XdgSurface);
    wayland_client::delegate_noop!(ClipPeer: ignore xdg_toplevel::XdgToplevel);

    impl Dispatch<wl_data_source::WlDataSource, ()> for ClipPeer {
        fn event(
            state: &mut Self,
            _: &wl_data_source::WlDataSource,
            event: wl_data_source::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if matches!(event, wl_data_source::Event::Cancelled) {
                state.wl_source_cancelled += 1;
            }
        }
    }

    impl Dispatch<wl_data_device::WlDataDevice, ()> for ClipPeer {
        fn event(
            state: &mut Self,
            _: &wl_data_device::WlDataDevice,
            event: wl_data_device::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let wl_data_device::Event::Selection { id } = event {
                state.wl_selections.push(id.is_some());
                state.event_order.push("selection");
                state.last_wl_offer = id;
            }
        }
        wayland_client::event_created_child!(ClipPeer, wl_data_device::WlDataDevice, [
            wl_data_device::EVT_DATA_OFFER_OPCODE => (wl_data_offer::WlDataOffer, ()),
        ]);
    }

    impl Dispatch<wl_keyboard::WlKeyboard, ()> for ClipPeer {
        fn event(
            state: &mut Self,
            _: &wl_keyboard::WlKeyboard,
            event: wl_keyboard::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if matches!(event, wl_keyboard::Event::Enter { .. }) {
                state.event_order.push("keyboard_enter");
            }
        }
    }

    impl Dispatch<ext_data_control_source_v1::ExtDataControlSourceV1, ()> for ClipPeer {
        fn event(
            state: &mut Self,
            _: &ext_data_control_source_v1::ExtDataControlSourceV1,
            event: ext_data_control_source_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if matches!(event, ext_data_control_source_v1::Event::Cancelled) {
                state.dc_source_cancelled += 1;
            }
        }
    }

    impl Dispatch<ext_data_control_device_v1::ExtDataControlDeviceV1, ()> for ClipPeer {
        fn event(
            state: &mut Self,
            _: &ext_data_control_device_v1::ExtDataControlDeviceV1,
            event: ext_data_control_device_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let ext_data_control_device_v1::Event::Selection { id } = event {
                state.dc_selections.push(id.is_some());
            }
        }
        wayland_client::event_created_child!(
            ClipPeer,
            ext_data_control_device_v1::ExtDataControlDeviceV1,
            [
                ext_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (
                    ext_data_control_offer_v1::ExtDataControlOfferV1,
                    ()
                ),
            ]
        );
    }

    struct ClipClient {
        connection: Connection,
        queue: EventQueue<ClipPeer>,
        peer: ClipPeer,
        registry: wl_registry::WlRegistry,
    }

    impl ClipClient {
        fn new(server: &mut Server) -> Self {
            let stream = server.connect_client().unwrap();
            let connection = Connection::from_socket(stream).unwrap();
            let queue = connection.new_event_queue();
            let registry = connection.display().get_registry(&queue.handle(), ());
            let mut client = Self {
                connection,
                queue,
                peer: ClipPeer::default(),
                registry,
            };
            assert!(client.roundtrip(server), "initial registry sync");
            client
        }

        fn roundtrip(&mut self, server: &mut Server) -> bool {
            let done = Arc::new(AtomicBool::new(false));
            self.connection
                .display()
                .sync(&self.queue.handle(), Arc::clone(&done));
            for _ in 0..200 {
                if self.connection.flush().is_err() {
                    return false;
                }
                server.dispatch();
                if let Some(guard) = self.connection.prepare_read()
                    && let Err(error) = guard.read()
                    && !matches!(
                        error,
                        wayland_client::backend::WaylandError::Io(ref io)
                            if io.kind() == std::io::ErrorKind::WouldBlock
                    )
                {
                    return false;
                }
                if self.queue.dispatch_pending(&mut self.peer).is_err() {
                    return false;
                }
                if done.load(Ordering::SeqCst) {
                    return true;
                }
            }
            false
        }

        fn bind<I: Proxy + 'static>(&self, interface: &str) -> I
        where
            ClipPeer: Dispatch<I, ()>,
        {
            let (name, version) = self
                .peer
                .globals
                .iter()
                .find(|(_, n, _)| n == interface)
                .map(|(id, _, v)| (*id, *v))
                .unwrap_or_else(|| panic!("missing global {interface}"));
            self.registry.bind::<I, (), ClipPeer>(
                name,
                version.min(I::interface().version),
                &self.queue.handle(),
                (),
            )
        }
    }

    fn test_server() -> Server {
        Server::create_display(
            crate::server::SocketSpec::None,
            true,
            true,
            Vec::new(),
            None,
            Vec::new(),
            None,
        )
        .unwrap()
    }

    #[test]
    fn rejected_set_selection_cancels_source_and_preserves_existing_clipboard() {
        let mut server = test_server();
        server
            .set_clipboard_data(
                HUMAN_SEAT,
                vec![("text/plain".into(), b"existing".to_vec())],
            )
            .unwrap();

        let mut client = ClipClient::new(&mut server);
        let seat: wl_seat::WlSeat = client.bind("wl_seat");
        let ddm: wl_data_device_manager::WlDataDeviceManager =
            client.bind("wl_data_device_manager");
        let qh = client.queue.handle();
        let dev = ddm.get_data_device(&seat, &qh, ());
        let src = ddm.create_data_source(&qh, ());
        src.offer("text/plain".into());
        // Client does not hold keyboard focus -> set_selection must be rejected
        // and must post `cancelled` so the client does not believe it owns the
        // selection.
        dev.set_selection(Some(&src), 1);
        assert!(client.roundtrip(&mut server));

        assert_eq!(client.peer.wl_source_cancelled, 1);
        let owned = server
            .state
            .seat_runtime(HUMAN_SEAT)
            .unwrap()
            .clipboard
            .selection()
            .unwrap()
            .owned
            .as_ref()
            .unwrap();
        assert_eq!(&*owned.payload("text/plain").unwrap(), b"existing");
    }

    #[test]
    fn focus_leave_and_same_client_switch_do_not_emit_spurious_null_selection() {
        let mut server = test_server();
        server
            .set_clipboard_data(HUMAN_SEAT, vec![("text/plain".into(), b"keep-me".to_vec())])
            .unwrap();

        let mut client = ClipClient::new(&mut server);
        let compositor: wl_compositor::WlCompositor = client.bind("wl_compositor");
        let seat: wl_seat::WlSeat = client.bind("wl_seat");
        let ddm: wl_data_device_manager::WlDataDeviceManager =
            client.bind("wl_data_device_manager");
        let qh = client.queue.handle();
        let _dev = ddm.get_data_device(&seat, &qh, ());
        let _s1 = compositor.create_surface(&qh, ());
        let _s2 = compositor.create_surface(&qh, ());
        assert!(client.roundtrip(&mut server));

        let surfaces: Vec<*mut crate::ffi::wl_resource> = server
            .state
            .surfaces
            .iter()
            .copied()
            .filter(|p| !p.is_null())
            .map(|p| unsafe { (*p).resource })
            .collect();
        assert_eq!(surfaces.len(), 2);

        client.peer.wl_selections.clear();
        // Focus surface 1 -> advertise selection once.
        server.state.keyboard_focus = surfaces[0];
        unsafe {
            crate::protocol::data_device_focus_changed(
                server.state.as_mut(),
                std::ptr::null_mut(),
                surfaces[0],
            );
        }
        assert!(client.roundtrip(&mut server));
        assert_eq!(client.peer.wl_selections, vec![true]);

        // Focus moves from surface 1 to surface 2 (same client) -> no churn,
        // no transient selection(null).
        server.state.keyboard_focus = surfaces[1];
        unsafe {
            crate::protocol::data_device_focus_changed(
                server.state.as_mut(),
                surfaces[0],
                surfaces[1],
            );
        }
        assert!(client.roundtrip(&mut server));
        assert_eq!(client.peer.wl_selections, vec![true]);

        // Focus leaves client -> no spurious selection(null).
        server.state.keyboard_focus = std::ptr::null_mut();
        unsafe {
            crate::protocol::data_device_focus_changed(
                server.state.as_mut(),
                surfaces[1],
                std::ptr::null_mut(),
            );
        }
        assert!(client.roundtrip(&mut server));
        assert_eq!(client.peer.wl_selections, vec![true]);
    }

    #[test]
    fn destroying_wl_data_source_notifies_ext_data_control_clients() {
        let mut server = test_server();
        permit_anonymous_clipboard_control(&mut server);

        let mut gui = ClipClient::new(&mut server);
        let compositor: wl_compositor::WlCompositor = gui.bind("wl_compositor");
        let gui_seat: wl_seat::WlSeat = gui.bind("wl_seat");
        let ddm: wl_data_device_manager::WlDataDeviceManager = gui.bind("wl_data_device_manager");
        let gui_qh = gui.queue.handle();
        let gui_dev = ddm.get_data_device(&gui_seat, &gui_qh, ());
        let _surface = compositor.create_surface(&gui_qh, ());
        assert!(gui.roundtrip(&mut server));

        let surface_res = unsafe { (*server.state.surfaces[0]).resource };
        server.state.keyboard_focus = surface_res;

        let mut mgr = ClipClient::new(&mut server);
        let mgr_seat: wl_seat::WlSeat = mgr.bind("wl_seat");
        let dcm: ext_data_control_manager_v1::ExtDataControlManagerV1 =
            mgr.bind("ext_data_control_manager_v1");
        let mgr_qh = mgr.queue.handle();
        let _dc_dev = dcm.get_data_device(&mgr_seat, &mgr_qh, ());
        assert!(mgr.roundtrip(&mut server));
        mgr.peer.dc_selections.clear();

        // GUI client sets selection -> data-control manager sees Some(offer).
        let src = ddm.create_data_source(&gui_qh, ());
        src.offer("text/plain".into());
        gui_dev.set_selection(Some(&src), 1);
        assert!(gui.roundtrip(&mut server));
        assert!(mgr.roundtrip(&mut server));
        assert_eq!(mgr.peer.dc_selections, vec![true]);

        // GUI client destroys its wl_data_source -> data-control manager must
        // receive selection(null).
        src.destroy();
        assert!(gui.roundtrip(&mut server));
        assert!(mgr.roundtrip(&mut server));
        assert_eq!(mgr.peer.dc_selections, vec![true, false]);
    }

    #[test]
    fn ext_data_control_set_primary_selection_cancels_source_without_touching_clipboard() {
        let mut server = test_server();
        permit_anonymous_clipboard_control(&mut server);
        server
            .set_clipboard_data(
                HUMAN_SEAT,
                vec![("text/plain".into(), b"keep-regular".to_vec())],
            )
            .unwrap();

        let mut mgr = ClipClient::new(&mut server);
        let seat: wl_seat::WlSeat = mgr.bind("wl_seat");
        let dcm: ext_data_control_manager_v1::ExtDataControlManagerV1 =
            mgr.bind("ext_data_control_manager_v1");
        let qh = mgr.queue.handle();
        let dc_dev = dcm.get_data_device(&seat, &qh, ());
        let primary_src = dcm.create_data_source(&qh, ());
        primary_src.offer("text/plain".into());
        dc_dev.set_primary_selection(Some(&primary_src));
        assert!(mgr.roundtrip(&mut server));

        assert_eq!(mgr.peer.dc_source_cancelled, 1);
        let owned = server
            .state
            .seat_runtime(HUMAN_SEAT)
            .unwrap()
            .clipboard
            .selection()
            .unwrap()
            .owned
            .as_ref()
            .unwrap();
        assert_eq!(&*owned.payload("text/plain").unwrap(), b"keep-regular");
    }

    #[test]
    fn cross_domain_migration_revokes_compositor_owned_offer_snapshots() {
        let mut server = test_server();
        let agent = server
            .state
            .authority
            .create_agent_interaction_domain("agent", SeatCapabilities::POINTER_KEYBOARD);
        server.state.insert_extra_seat(
            agent.seat,
            Box::new(SeatRuntime::new(
                agent.seat,
                agent.interaction_domain,
                agent.principal,
                SeatCapabilities::POINTER_KEYBOARD,
            )),
        );
        server
            .set_clipboard_data(
                HUMAN_SEAT,
                vec![("image/png".into(), b"secret-png".to_vec())],
            )
            .unwrap();

        let mut client = ClipClient::new(&mut server);
        let compositor: wl_compositor::WlCompositor = client.bind("wl_compositor");
        let seat: wl_seat::WlSeat = client.bind("wl_seat");
        let ddm: wl_data_device_manager::WlDataDeviceManager =
            client.bind("wl_data_device_manager");
        let qh = client.queue.handle();
        let _dev = ddm.get_data_device(&seat, &qh, ());
        let _surface = compositor.create_surface(&qh, ());
        assert!(client.roundtrip(&mut server));

        let surface_res = unsafe { (*server.state.surfaces[0]).resource };
        let wl_client = unsafe { crate::ffi::wl_resource_get_client(surface_res) };
        server.state.keyboard_focus = surface_res;
        unsafe {
            crate::protocol::data_device_focus_changed(
                server.state.as_mut(),
                std::ptr::null_mut(),
                surface_res,
            );
        }
        assert!(client.roundtrip(&mut server));
        let offer = client
            .peer
            .last_wl_offer
            .take()
            .expect("focused client received compositor-owned offer");

        // Migrate client to the agent seat: previously issued offers must have
        // their compositor-owned snapshots revoked.
        let client_id = server.state.clients[&(wl_client as usize)];
        unsafe {
            server
                .state
                .migrate_compatibility_resources(client_id, agent.seat);
        }

        let mut fds = [0i32; 2];
        assert_eq!(unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) }, 0);
        let read_fd = unsafe { OwnedFd::from_raw_fd(fds[0]) };
        let write_fd = unsafe { OwnedFd::from_raw_fd(fds[1]) };
        offer.receive("image/png".into(), write_fd.as_fd());
        drop(write_fd);
        assert!(client.roundtrip(&mut server));

        let mut buf = Vec::new();
        std::fs::File::from(read_fd).read_to_end(&mut buf).unwrap();
        assert!(
            buf.is_empty(),
            "migrated client must not read revoked compositor-owned clipboard snapshot"
        );
    }

    #[test]
    fn unfocused_client_does_not_receive_selection_null_on_background_clipboard_update() {
        let mut server = test_server();
        let mut unfocused = ClipClient::new(&mut server);
        let seat: wl_seat::WlSeat = unfocused.bind("wl_seat");
        let ddm: wl_data_device_manager::WlDataDeviceManager =
            unfocused.bind("wl_data_device_manager");
        let qh = unfocused.queue.handle();
        let _dev = ddm.get_data_device(&seat, &qh, ());
        assert!(unfocused.roundtrip(&mut server));
        unfocused.peer.wl_selections.clear();

        // Updating the clipboard while `unfocused` has no keyboard focus must
        // not emit selection(null) to it.
        server
            .set_clipboard_data(
                HUMAN_SEAT,
                vec![("text/plain".into(), b"background-copy".to_vec())],
            )
            .unwrap();
        assert!(unfocused.roundtrip(&mut server));
        assert!(
            unfocused.peer.wl_selections.is_empty(),
            "unfocused client unexpectedly received selection events: {:?}",
            unfocused.peer.wl_selections
        );
    }

    #[test]
    fn selection_is_advertised_before_keyboard_enter() {
        let mut server = test_server();
        server
            .set_clipboard_data(HUMAN_SEAT, vec![("text/plain".into(), b"ready".to_vec())])
            .unwrap();

        let mut client = ClipClient::new(&mut server);
        let compositor: wl_compositor::WlCompositor = client.bind("wl_compositor");
        let wm_base: xdg_wm_base::XdgWmBase = client.bind("xdg_wm_base");
        let seat: wl_seat::WlSeat = client.bind("wl_seat");
        let ddm: wl_data_device_manager::WlDataDeviceManager =
            client.bind("wl_data_device_manager");
        let qh = client.queue.handle();
        let _kb = seat.get_keyboard(&qh, ());
        let _dev = ddm.get_data_device(&seat, &qh, ());
        let surface = compositor.create_surface(&qh, ());
        let xdg_surf = wm_base.get_xdg_surface(&surface, &qh, ());
        let _toplevel = xdg_surf.get_toplevel(&qh, ());
        surface.commit();
        assert!(client.roundtrip(&mut server));
        client.peer.event_order.clear();

        let surface_res = unsafe { (*server.state.surfaces[0]).resource };
        server.change_keyboard_focus(surface_res);
        assert!(client.roundtrip(&mut server));
        assert_eq!(client.peer.event_order, vec!["selection", "keyboard_enter"]);
    }
}
