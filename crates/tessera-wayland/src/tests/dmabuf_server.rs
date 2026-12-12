use super::*;

/// `new_with_render_caps` threads the renderer-provided format/modifier table
/// into `State`, so `dmabuf_bind` advertises the device's real sampleable
/// modifiers instead of the LINEAR-only fallback. A bogus tiling modifier on
/// XRGB8888 must survive verbatim — that is exactly what lets a GPU client
/// avoid uncompressed LINEAR buffers.
#[test]
fn new_with_render_caps_carries_dmabuf_format_table() {
    use tessera_primitives::dmabuf::DRM_FORMAT_MOD_LINEAR;
    use tessera_primitives::dmabuf::DRM_FORMAT_XRGB8888;
    use tessera_primitives::dmabuf::DmabufFormat;

    if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        eprintln!("skipping: XDG_RUNTIME_DIR not set");
        return;
    }
    const FAKE_TILE: u64 = 0x0100_0000_0000_0001;
    let formats = vec![
        DmabufFormat {
            fourcc: DRM_FORMAT_XRGB8888,
            modifiers: vec![FAKE_TILE, DRM_FORMAT_MOD_LINEAR],
        },
        DmabufFormat {
            fourcc: tessera_primitives::dmabuf::DRM_FORMAT_ARGB8888,
            modifiers: vec![FAKE_TILE],
        },
    ];
    let server = Server::new_with_render_caps(true, true, formats.clone())
        .expect("Server::new_with_render_caps");
    // The table is stored on State for dmabuf_bind to read at bind time.
    assert_eq!(
        server.state.dmabuf_formats.len(),
        formats.len(),
        "format table must reach State verbatim"
    );
    assert_eq!(server.state.dmabuf_formats[0].fourcc, DRM_FORMAT_XRGB8888);
    assert_eq!(
        server.state.dmabuf_formats[0].modifiers,
        vec![FAKE_TILE, DRM_FORMAT_MOD_LINEAR]
    );
}

#[test]
fn new_with_dmabuf_feedback_carries_separate_scanout_capabilities() {
    use tessera_primitives::dmabuf::DRM_FORMAT_XRGB8888;
    use tessera_primitives::dmabuf::DmabufFormat;

    if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        eprintln!("skipping: XDG_RUNTIME_DIR not set");
        return;
    }
    const RENDER_MODIFIER: u64 = 0x0100_0000_0000_0001;
    const SCANOUT_MODIFIER: u64 = 0x0100_0000_0000_0002;
    const MAIN_DEVICE: u64 = 0x100;
    const SCANOUT_DEVICE: u64 = 0x200;
    let server = Server::new_with_dmabuf_feedback(
        true,
        true,
        vec![DmabufFormat {
            fourcc: DRM_FORMAT_XRGB8888,
            modifiers: vec![RENDER_MODIFIER, SCANOUT_MODIFIER],
        }],
        Some(MAIN_DEVICE),
        vec![DmabufFormat {
            fourcc: DRM_FORMAT_XRGB8888,
            modifiers: vec![SCANOUT_MODIFIER],
        }],
        Some(SCANOUT_DEVICE),
    )
    .expect("Server::new_with_dmabuf_feedback");

    assert_eq!(server.state.dmabuf_main_device, Some(MAIN_DEVICE));
    assert_eq!(server.state.dmabuf_scanout_device, Some(SCANOUT_DEVICE));
    assert_eq!(server.state.dmabuf_scanout_formats.len(), 1);
    assert_eq!(
        server.state.dmabuf_scanout_formats[0].modifiers,
        vec![SCANOUT_MODIFIER]
    );
}

#[test]
fn dmabuf_feedback_update_skips_semantically_identical_capabilities() {
    use tessera_primitives::dmabuf::DRM_FORMAT_ARGB8888;
    use tessera_primitives::dmabuf::DRM_FORMAT_XRGB8888;
    use tessera_primitives::dmabuf::DmabufFormat;

    if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        eprintln!("skipping: XDG_RUNTIME_DIR not set");
        return;
    }
    let renderer = vec![
        DmabufFormat {
            fourcc: DRM_FORMAT_XRGB8888,
            modifiers: vec![1, 2],
        },
        DmabufFormat {
            fourcc: DRM_FORMAT_ARGB8888,
            modifiers: vec![3],
        },
    ];
    let initial_scanout = vec![
        DmabufFormat {
            fourcc: DRM_FORMAT_XRGB8888,
            modifiers: vec![2, 1],
        },
        DmabufFormat {
            fourcc: DRM_FORMAT_ARGB8888,
            modifiers: vec![3],
        },
    ];
    let mut server =
        Server::new_with_dmabuf_feedback(true, true, renderer, Some(10), initial_scanout, Some(20))
            .expect("Server::new_with_dmabuf_feedback");

    assert!(
        !server.update_dmabuf_feedback(
            vec![
                DmabufFormat {
                    fourcc: DRM_FORMAT_ARGB8888,
                    modifiers: vec![3, 3],
                },
                DmabufFormat {
                    fourcc: DRM_FORMAT_XRGB8888,
                    modifiers: vec![1, 2, 1],
                },
            ],
            Some(20),
        ),
        "enumeration order and duplicate modifiers do not change the advertised tranche"
    );
    assert!(
        server.update_dmabuf_feedback(
            vec![DmabufFormat {
                fourcc: DRM_FORMAT_XRGB8888,
                modifiers: vec![2],
            }],
            Some(20),
        ),
        "removing an advertised scanout pair must publish a new batch"
    );
}

/// linux-dmabuf v4 is only useful if a real client can consume the feedback
/// object and its memfd-backed format table without a protocol error.
#[test]
fn dmabuf_v4_feedback_roundtrips_through_wayland_info() {
    use std::os::unix::fs::MetadataExt;

    if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        eprintln!("skipping: XDG_RUNTIME_DIR not set");
        return;
    }

    let main_device = std::fs::metadata("/dev/null")
        .expect("stat /dev/null")
        .rdev();
    let mut server =
        Server::new_with_render_caps_and_device(true, true, Vec::new(), Some(main_device))
            .expect("Server::new_with_render_caps_and_device");
    assert_eq!(server.state.dmabuf_main_device, Some(main_device));

    let mut child = match std::process::Command::new("wayland-info")
        .env("WAYLAND_DISPLAY", server.socket())
        .env("WAYLAND_DEBUG", "client")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("skipping: wayland-info not installed");
            return;
        }
        Err(error) => panic!("could not start wayland-info: {error}"),
    };

    let mut exited = false;
    let mut feedback_updated = false;
    for _ in 0..2_000 {
        server.dispatch();
        if !feedback_updated && !server.state.dmabuf_feedback_resources.is_empty() {
            feedback_updated = true;
            assert!(server.update_dmabuf_feedback(
                vec![tessera_primitives::dmabuf::DmabufFormat {
                    fourcc: tessera_primitives::dmabuf::DRM_FORMAT_XRGB8888,
                    modifiers: vec![tessera_primitives::dmabuf::DRM_FORMAT_MOD_LINEAR],
                }],
                Some(main_device),
            ));
        }
        if child.try_wait().expect("poll wayland-info").is_some() {
            exited = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    if !exited {
        let _ = child.kill();
        let _ = child.wait();
        panic!("wayland-info did not finish within two seconds");
    }

    let output = child
        .wait_with_output()
        .expect("collect wayland-info output");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "wayland-info failed: {stderr}");
    let dmabuf_global = stdout
        .lines()
        .find(|line| line.contains("interface: 'zwp_linux_dmabuf_v1'"));
    assert!(
        dmabuf_global.is_some_and(|line| line.contains("version:  6")),
        "linux-dmabuf v6 global missing:\n{stdout}"
    );
    assert!(
        !stdout.contains("zwp_linux_explicit_synchronization_v1"),
        "deprecated zwp_linux_explicit_synchronization_v1 must not be advertised:\n{stdout}"
    );
    for (iface, ver) in [
        ("wl_compositor", "version:  7"),
        ("wl_seat", "version: 10"),
        ("wl_data_device_manager", "version:  4"),
        ("xdg_wm_base", "version:  7"),
        ("wp_color_manager_v1", "version:  3"),
        ("wp_presentation", "version:  2"),
        ("zwp_tablet_manager_v2", "version:  2"),
        ("zwp_text_input_manager_v3", "version:  2"),
        ("wp_single_pixel_buffer_manager_v1", "version:  1"),
        ("wp_alpha_modifier_v1", "version:  1"),
        ("wp_color_representation_manager_v1", "version:  1"),
        ("wp_fifo_manager_v1", "version:  1"),
        ("wp_commit_timing_manager_v1", "version:  1"),
        ("xdg_wm_dialog_v1", "version:  1"),
        ("xdg_toplevel_icon_manager_v1", "version:  1"),
        ("xdg_toplevel_tag_manager_v1", "version:  1"),
        ("wp_pointer_warp_v1", "version:  1"),
    ] {
        let needle = format!("interface: '{iface}'");
        let found = stdout.lines().find(|line| line.contains(&needle));
        assert!(
            found.is_some_and(|line| line.contains(ver)),
            "expected {iface} at {ver} in wayland-info output:\n{stdout}"
        );
    }
    assert!(
        !stdout.contains("interface: 'wp_security_context_manager_v1'"),
        "privileged wp_security_context_manager_v1 must be hidden from anonymous clients:\n{stdout}"
    );
    assert!(
        feedback_updated,
        "wayland-info did not keep a v4 feedback subscription alive long enough to refresh"
    );
    let mut done_per_feedback = std::collections::HashMap::<&str, usize>::new();
    for line in stderr.lines() {
        let Some(start) = line.find("zwp_linux_dmabuf_feedback_v1") else {
            continue;
        };
        let object_and_event = &line[start..];
        let Some(done) = object_and_event.find(".done()") else {
            continue;
        };
        *done_per_feedback
            .entry(&object_and_event[..done])
            .or_default() += 1;
    }
    assert!(
        done_per_feedback.values().any(|count| *count >= 2),
        "the same feedback object did not consume both complete DONE rounds; counts={done_per_feedback:?}\n{stderr}"
    );
    for _ in 0..16 {
        server.dispatch();
        if server.state.dmabuf_feedback_resources.is_empty() {
            break;
        }
    }
    assert!(
        server.state.dmabuf_feedback_resources.is_empty(),
        "disconnect must destroy and untrack every live feedback resource"
    );
}

/// `Server::new` (the test/default path, with no renderer) leaves the format
/// table empty, so `dmabuf_bind` keeps advertising the four 32-bit fourccs
/// with LINEAR — every previously-working client must stay working.
#[test]
fn server_new_has_empty_dmabuf_format_table() {
    if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        eprintln!("skipping: XDG_RUNTIME_DIR not set");
        return;
    }
    let server = Server::new().expect("Server::new");
    assert!(
        server.state.dmabuf_formats.is_empty(),
        "default Server::new must not fabricate modifiers"
    );
}

/// `Server::new` brings up the display, binds an auto-named socket, and
/// returns a non-empty socket name. The socket lives in `XDG_RUNTIME_DIR`
/// (libwayland's convention) and is removed by `wl_display_destroy`.
#[test]
fn server_new_creates_socket() {
    // Skip on environments without an XDG runtime dir (CI sandboxes).
    if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        eprintln!("skipping: XDG_RUNTIME_DIR not set");
        return;
    }
    let server = Server::new().expect("Server::new");
    let socket = server.socket();
    assert!(!socket.is_empty(), "socket name must not be empty");
    let path = std::env::var("XDG_RUNTIME_DIR").unwrap() + "/" + socket;
    assert!(
        std::path::Path::new(&path).exists(),
        "socket file missing: {path}"
    );
    // Identity, not mere absence: every server in this test binary shares one
    // runtime directory, so a server created concurrently may legitimately bind
    // this same `wayland-N` name after our drop frees it. Asserting "the path
    // does not exist" therefore races; asserting "the socket *we* bound is
    // gone" does not. `(dev, inode)` distinguishes the two.
    let bound = socket_identity(std::path::Path::new(&path));
    // Drop runs destroy and should remove this server's socket.
    drop(server);
    match socket_identity(std::path::Path::new(&path)) {
        None => {}
        Some(current) => assert_ne!(
            Some(current),
            bound,
            "socket file should be removed after drop: {path}"
        ),
    }
}

/// `(device, inode)` of `path`, or `None` when nothing is there.
fn socket_identity(path: &std::path::Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path)
        .ok()
        .map(|meta| (meta.dev(), meta.ino()))
}

/// Manual browser interoperability probe. It is ignored in normal CI because
/// it requires the Flatpak Chrome installation, but it drives Chrome's real
/// Extensions bubble through this `Server` rather than mocking focus state.
/// `TESSERA_CHROME_E2E_PROFILE` must point to a disposable copy of a profile
/// containing at least one enabled extension.
#[test]
#[ignore = "requires flatpak com.google.Chrome"]
fn chrome_extensions_menu_receives_a_complete_click() {
    let Some(profile) = std::env::var_os("TESSERA_CHROME_E2E_PROFILE") else {
        eprintln!("skipping: TESSERA_CHROME_E2E_PROFILE is not set");
        return;
    };
    let profile = profile.to_string_lossy().into_owned();
    if std::env::var_os("XDG_RUNTIME_DIR").is_none()
        || !std::process::Command::new("flatpak")
            .args(["info", "com.google.Chrome"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    {
        eprintln!("skipping: Flatpak Chrome or XDG_RUNTIME_DIR unavailable");
        return;
    }

    let mut server = Server::new().expect("Server::new");
    let profile_arg = format!("--user-data-dir={profile}");
    let mut chrome = std::process::Command::new("flatpak")
        .args([
            "run",
            "com.google.Chrome",
            "--ozone-platform=wayland",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-sync",
            profile_arg.as_str(),
            "--window-size=1000,700",
            "data:text/html,<title>TESSERA_ORIGINAL</title>",
        ])
        .env("WAYLAND_DISPLAY", server.socket())
        .env("XDG_SESSION_TYPE", "wayland")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("launch Flatpak Chrome");

    let pump = |server: &mut Server, iterations: usize| {
        for _ in 0..iterations {
            server.dispatch();
            server.presentation_complete();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    };
    pump(&mut server, 2_000);

    let root = server
        .state
        .live_surfaces()
        .find(|surface| unsafe { !(**surface).xdg_toplevel.is_null() && (**surface).mapped })
        .expect("Chrome toplevel did not map");
    let original_title = unsafe { (*root).window.title.clone() };
    let (menu_x, menu_y) = unsafe {
        (
            (*root).position.x + (*root).window.size.w - 112,
            (*root).position.y + 64,
        )
    };
    let keymap = tessera_desktop::keybind::Keymap::default();
    let surfaces_before_menu = server
        .state
        .live_surfaces()
        .map(|surface| unsafe { (*surface).resource as usize })
        .collect::<std::collections::HashSet<_>>();
    server.forward_input(
        &[tessera_primitives::input::InputEvent::pointer_move_to(
            menu_x as f32,
            menu_y as f32,
        )],
        &keymap,
    );
    assert_eq!(
        server.pointer_focus_surface(),
        Some(unsafe { (*root).resource })
    );
    pump(&mut server, 100);
    server.forward_input(
        &[tessera_primitives::input::InputEvent::PointerButton {
            button: 0x110,
            state: tessera_primitives::input::ButtonState::Pressed,
        }],
        &keymap,
    );
    pump(&mut server, 100);
    server.forward_input(
        &[tessera_primitives::input::InputEvent::PointerButton {
            button: 0x110,
            state: tessera_primitives::input::ButtonState::Released,
        }],
        &keymap,
    );
    pump(&mut server, 500);

    let popup = server
        .state
        .live_surfaces()
        .filter(|surface| unsafe {
            (**surface).mapped
                && !surfaces_before_menu.contains(&((**surface).resource as usize))
                && ((**surface).parent == root || !(**surface).xdg_popup.is_null())
        })
        .last()
        .expect("Chrome Extensions surface did not map");
    unsafe {
        eprintln!(
            "Chrome Extensions surface: xdg_popup={} grabbed={} origin={:?} size={:?}",
            !(*popup).xdg_popup.is_null(),
            (*popup).popup_grabbed,
            surface_draw_origin(&*popup),
            surface_logical_size(&*popup)
        );
    }
    let (item_x, item_y) = unsafe {
        let size = surface_logical_size(&*popup);
        let origin = surface_draw_origin(&*popup);
        (origin.x + 100, origin.y + size.h - 28)
    };
    server.forward_input(
        &[
            tessera_primitives::input::InputEvent::pointer_move_to(item_x as f32, item_y as f32),
            tessera_primitives::input::InputEvent::PointerButton {
                button: 0x110,
                state: tessera_primitives::input::ButtonState::Pressed,
            },
            tessera_primitives::input::InputEvent::PointerButton {
                button: 0x110,
                state: tessera_primitives::input::ButtonState::Released,
            },
        ],
        &keymap,
    );
    pump(&mut server, 1_000);

    let root = unsafe { &*root };
    eprintln!(
        "Chrome title before={original_title:?} after={:?}",
        root.window.title
    );
    assert_ne!(
        root.window.title, original_title,
        "Chrome kept the original tab active, so Manage extensions was swallowed"
    );

    let _ = chrome.kill();
    let _ = chrome.wait();
}

#[test]
fn prepared_keyboard_edges_keep_physical_order_across_route_boundary() {
    let mut state = State::new(std::ptr::null_mut());
    state.keyboard = Some(keyboard::Keyboard::new().expect("compile test keymap"));
    // Avoid Server::drop: this fixture has no wl_display to destroy.
    let mut server = std::mem::ManuallyDrop::new(Server {
        state: Box::new(state),
        socket: String::new(),
        runtime_dir: None,
        interaction_domain_portals: Vec::new(),
        epoch: std::time::Instant::now(),
    });

    // Super began on the client route in the previous backend batch.
    let super_down = server
        .prepare_keyboard_event(
            tessera_primitives::input::KEY_LEFTMETA,
            tessera_primitives::input::ButtonState::Pressed,
        )
        .expect("keyboard");
    assert!(
        super_down
            .key_char()
            .expect("ordinary modifier")
            .mods
            .has(tessera_primitives::input::Mods::SUPER)
    );

    // The next batch crosses ownership: Super's release still belongs to the
    // client, while a new Alt press belongs to compositor chrome. Both must
    // retain the XKB state at their physical position in that one batch.
    let super_up = server
        .prepare_keyboard_event(
            tessera_primitives::input::KEY_LEFTMETA,
            tessera_primitives::input::ButtonState::Released,
        )
        .expect("keyboard")
        .key_char()
        .expect("ordinary modifier");
    let alt_down = server
        .prepare_keyboard_event(
            tessera_primitives::input::KEY_LEFTALT,
            tessera_primitives::input::ButtonState::Pressed,
        )
        .expect("keyboard")
        .key_char()
        .expect("ordinary modifier");

    assert!(!super_up.mods.has(tessera_primitives::input::Mods::SUPER));
    assert!(alt_down.mods.has(tessera_primitives::input::Mods::ALT));
    assert!(!alt_down.mods.has(tessera_primitives::input::Mods::SUPER));
    assert_eq!(
        server.depressed_modifiers(),
        tessera_primitives::input::Mods::ALT
    );
}

/// Registry absence is the intentional capability signal for Primary
/// Selection. Keep the standard clipboard and host IME protocols visible
/// while guarding against an accidental reintroduction of either
/// primary-capable global.
#[test]
fn registry_exposes_clipboard_and_host_ime_protocols() {
    if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        eprintln!("skipping: XDG_RUNTIME_DIR not set");
        return;
    }

    let mut server = Server::new().expect("Server::new");
    let socket = server.socket().to_owned();
    let mut child = match std::process::Command::new("wayland-info")
        .env("WAYLAND_DISPLAY", socket)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("skipping: wayland-info not installed");
            return;
        }
        Err(error) => panic!("could not start wayland-info: {error}"),
    };

    let mut exited = false;
    for _ in 0..2_000 {
        server.dispatch();
        if child.try_wait().expect("poll wayland-info").is_some() {
            exited = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    if !exited {
        let _ = child.kill();
        let _ = child.wait();
        panic!("wayland-info did not finish within two seconds");
    }

    let output = child
        .wait_with_output()
        .expect("collect wayland-info output");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "wayland-info failed: {stderr}");
    assert!(
        stdout.contains("interface: 'wl_data_device_manager'"),
        "standard clipboard global missing:\n{stdout}"
    );
    assert!(
        stdout.contains("interface: 'zwp_text_input_manager_v3'"),
        "application text-input global missing:\n{stdout}"
    );
    // Privileged clipboard-control and host-IME globals are hidden by default
    // from anonymous Wayland clients via the unified PDP.
    for privileged in [
        "ext_data_control_manager_v1",
        "zwp_input_method_manager_v2",
        "zwp_virtual_keyboard_manager_v1",
        "ext_session_lock_manager_v1",
        "ext_foreign_toplevel_list_v1",
    ] {
        assert!(
            !stdout.contains(&format!("interface: '{privileged}'")),
            "privileged global {privileged} must not be exposed to anonymous clients:\n{stdout}"
        );
    }
    assert!(
        stdout.contains("interface: 'zxdg_exporter_v2'"),
        "xdg-foreign exporter global missing:\n{stdout}"
    );
    assert!(
        stdout.contains("interface: 'zxdg_importer_v2'"),
        "xdg-foreign importer global missing:\n{stdout}"
    );
    assert!(
        stdout.contains("interface: 'wp_presentation'"),
        "presentation-time global missing:\n{stdout}"
    );
    assert!(
        stdout.contains("interface: 'wp_tearing_control_manager_v1'"),
        "wp_tearing_control_manager_v1 global missing:\n{stdout}"
    );
    assert!(
        stdout.contains("interface: 'wp_content_type_manager_v1'"),
        "wp_content_type_manager_v1 global missing:\n{stdout}"
    );
    if server.state.syncobj_device.is_some() {
        assert!(
            stdout.contains("interface: 'wp_linux_drm_syncobj_manager_v1'"),
            "wp_linux_drm_syncobj_manager_v1 global missing when syncobj device is open:\n{stdout}"
        );
    }
    assert!(
        !stdout.contains("zwp_primary_selection_device_manager_v1"),
        "Primary Selection must not be advertised:\n{stdout}"
    );
}

#[test]
fn test_inv_arch_159_per_output_buffer_retirement_isolates_sibling_outputs() {
    let mut server = Server::new_without_listener().expect("listener-free server");
    let mut hdmi_outputs = std::collections::BTreeSet::new();
    hdmi_outputs.insert("HDMI-A-1".to_owned());

    let mut spanning_outputs = std::collections::BTreeSet::new();
    spanning_outputs.insert("eDP-1".to_owned());
    spanning_outputs.insert("HDMI-A-1".to_owned());

    server
        .state
        .retired_buffer_releases
        .push(RetiredBufferRelease {
            buffer: std::ptr::null_mut(),
            release_callbacks: Vec::new(),
            syncobj_release: None,
            pending_outputs: PendingReleaseOutputs::Outputs(hdmi_outputs),
            read_completions: Vec::new(),
        });
    server
        .state
        .retired_buffer_releases
        .push(RetiredBufferRelease {
            buffer: std::ptr::null_mut(),
            release_callbacks: Vec::new(),
            syncobj_release: None,
            pending_outputs: PendingReleaseOutputs::Outputs(spanning_outputs),
            read_completions: Vec::new(),
        });

    assert!(server.retired_buffers_pending_on_outputs(Some(&["eDP-1"])));
    assert!(server.retired_buffers_pending_on_outputs(Some(&["HDMI-A-1"])));
    assert!(!server.retired_buffers_pending_on_outputs(Some(&["DP-1"])));

    // Presenting eDP-1 must NOT release the HDMI-A-1-only buffer, and must
    // keep the spanning buffer pending for HDMI-A-1.
    server.release_retired_buffers_on_outputs(Some(&["eDP-1"]), &[]);
    assert_eq!(server.state.retired_buffer_releases.len(), 2);
    assert!(
        !server.retired_buffers_pending_on_outputs(Some(&["eDP-1"])),
        "eDP-1 contribution was satisfied; both remaining entries wait only on HDMI-A-1"
    );
    assert!(server.retired_buffers_pending_on_outputs(Some(&["HDMI-A-1"])));

    // Once HDMI-A-1 presents, both entries drain cleanly.
    server.release_retired_buffers_on_outputs(Some(&["HDMI-A-1"]), &[]);
    assert!(!server.retired_buffers_pending());
}

#[test]
fn retired_buffer_wakes_and_releases_without_more_frames() {
    use std::rc::Rc;

    let mut server = Server::new_without_listener().unwrap();
    let wake = server.retirement_wakeup_fd().unwrap();
    let fence = || {
        let fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
        assert!(fd >= 0);
        Rc::new(unsafe { OwnedFd::from_raw_fd(fd) })
    };
    let signal = |fd: &OwnedFd| {
        let value: u64 = 1;
        assert_eq!(
            unsafe { libc::write(fd.as_raw_fd(), (&raw const value).cast(), size_of::<u64>()) },
            size_of::<u64>() as isize,
        );
    };
    let first = fence();
    let second = fence();
    server
        .state
        .retired_buffer_releases
        .push(RetiredBufferRelease {
            buffer: std::ptr::null_mut(),
            release_callbacks: Vec::new(),
            syncobj_release: None,
            pending_outputs: PendingReleaseOutputs::Outputs(
                ["eDP-1".to_owned(), "HDMI-A-1".to_owned()]
                    .into_iter()
                    .collect(),
            ),
            read_completions: Vec::new(),
        });
    server.release_retired_buffers_on_outputs(
        Some(&["eDP-1"]),
        &[ReadCompletion::SyncFile(Rc::clone(&first))],
    );
    server.release_retired_buffers_on_outputs(
        Some(&["HDMI-A-1"]),
        &[ReadCompletion::SyncFile(Rc::clone(&second))],
    );
    assert!(!server.retired_buffers_pending());
    assert!(!sync_file_is_signaled(wake));

    signal(&first);
    assert!(sync_file_is_signaled(wake));
    server.dispatch();
    assert_eq!(server.state.retired_buffer_releases.len(), 1);
    assert!(!sync_file_is_signaled(wake));

    // Another presentation of the same output cannot bypass the second read.
    server.release_retired_buffers_on_outputs(None, &[]);
    assert_eq!(server.state.retired_buffer_releases.len(), 1);

    signal(&second);
    assert!(sync_file_is_signaled(wake));
    server.dispatch();
    assert!(server.state.retired_buffer_releases.is_empty());
    assert!(!sync_file_is_signaled(wake));
}

#[test]
fn retired_buffer_waits_for_display_and_gpu_completion() {
    use std::rc::Rc;
    use tessera_primitives::completion::FlipSignal;

    let mut server = Server::new_without_listener().unwrap();
    let fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
    assert!(fd >= 0);
    let fence = Rc::new(unsafe { OwnedFd::from_raw_fd(fd) });
    let (flip, receipt) = FlipSignal::pending();
    server
        .state
        .retired_buffer_releases
        .push(RetiredBufferRelease {
            buffer: std::ptr::null_mut(),
            release_callbacks: Vec::new(),
            syncobj_release: None,
            pending_outputs: PendingReleaseOutputs::All,
            read_completions: Vec::new(),
        });
    server.release_retired_buffers_on_outputs(
        None,
        &[
            ReadCompletion::SyncFile(Rc::clone(&fence)),
            ReadCompletion::Flip(receipt),
        ],
    );
    let signal: u64 = 1;
    assert_eq!(
        unsafe { libc::write(fd, (&raw const signal).cast(), size_of::<u64>()) },
        size_of::<u64>() as isize,
    );
    server.dispatch();
    assert_eq!(server.state.retired_buffer_releases.len(), 1);
    flip.presented();
    server.dispatch();
    assert!(server.state.retired_buffer_releases.is_empty());
}

#[test]
fn test_inv_arch_173_per_surface_dmabuf_feedback_targets_surface_scanout_device() {
    use tessera_primitives::dmabuf::{DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_XRGB8888, DmabufFormat};

    if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        eprintln!("skipping: XDG_RUNTIME_DIR not set");
        return;
    }
    const IGPU_DEV: u64 = 0xE200;
    const DGPU_DEV: u64 = 0xE201;
    let linear_fmt = vec![DmabufFormat {
        fourcc: DRM_FORMAT_XRGB8888,
        modifiers: vec![DRM_FORMAT_MOD_LINEAR],
    }];
    let mut server = Server::new_with_dmabuf_feedback(
        true,
        true,
        linear_fmt.clone(),
        Some(IGPU_DEV),
        linear_fmt.clone(),
        Some(IGPU_DEV),
    )
    .expect("Server::new_with_dmabuf_feedback");

    // Two outputs on two different GPUs: eDP-1 (iGPU) at x=0 and HDMI-A-1 (dGPU) at x=1920.
    let output =
        |connector: &str, x: i32, dev_id: u64, foreign: bool| tessera_desktop::output::OutputInfo {
            connector: connector.into(),
            geometry: tessera_desktop::output::OutputGeometry {
                mode: tessera_desktop::output::OutputMode {
                    width: 1920,
                    height: 1080,
                    refresh_mhz: 60_000,
                },
                scale: tessera_desktop::output::Scale::IDENTITY,
                transform: tessera_primitives::Transform::Normal,
                logical_origin: tessera_primitives::Point { x, y: 0 },
                logical_size_override: None,
            },
            kind: tessera_desktop::output::OutputKind::External,
            available_modes: Vec::new(),
            color_caps: Default::default(),
            role: tessera_desktop::output::OutputRole::Extend,
            role_source: tessera_desktop::output::OutputRoleSource::Auto,
            vrr: Default::default(),
            scanout_device: tessera_desktop::output::OutputScanoutDevice { dev_id, foreign },
        };
    server.set_display_topology(tessera_desktop::output::DisplayTopology::Extend);
    server.set_outputs(vec![
        output("eDP-1", 0, IGPU_DEV, false),
        output("HDMI-A-1", 1920, DGPU_DEV, true),
    ]);
    server.set_output_dmabuf_scanout(std::collections::HashMap::from([
        ("eDP-1".into(), (IGPU_DEV, linear_fmt.clone())),
        ("HDMI-A-1".into(), (DGPU_DEV, linear_fmt)),
    ]));

    // Default feedback (no surface) targets the session scanout device (iGPU).
    let (default_dev, _) = protocol::resolve_feedback_scanout_target(&server.state, None);
    assert_eq!(default_dev, Some(IGPU_DEV));

    // Each connector resolves its own scanout GPU for its per-surface SCANOUT
    // tranche: eDP-1 stays on the iGPU, HDMI-A-1 targets the dGPU.
    let (edp_dev, edp_formats) =
        protocol::feedback_scanout_target_for_connector(&server.state, Some("eDP-1"));
    assert_eq!(edp_dev, Some(IGPU_DEV));
    assert_eq!(edp_formats.len(), 1);
    let (hdmi_dev, hdmi_formats) =
        protocol::feedback_scanout_target_for_connector(&server.state, Some("HDMI-A-1"));
    assert_eq!(
        hdmi_dev,
        Some(DGPU_DEV),
        "a surface on the foreign dGPU output must target the dGPU in its SCANOUT tranche"
    );
    assert_eq!(hdmi_formats.len(), 1);

    // Unknown connectors fall back to the session default (never a silent GPU swap).
    let (unknown_dev, _) =
        protocol::feedback_scanout_target_for_connector(&server.state, Some("DP-9"));
    assert_eq!(unknown_dev, Some(IGPU_DEV));

    // The surface path resolves the same answer through the window's output.
    let win_id = tessera_desktop::window::WindowId(99);
    let fake_surface_res = 0x1234_5678usize as *mut ffi::wl_resource;
    let mut rec = Box::new(SurfaceRec::new(fake_surface_res));
    rec.state = server.state.as_mut();
    rec.xdg_toplevel = 0x8765_4321usize as *mut ffi::wl_resource;
    rec.mapped = true;
    rec.window.id = win_id;
    rec.window.position = tessera_primitives::Point { x: 2000, y: 100 };
    rec.window.size = tessera_primitives::Size { w: 1280, h: 720 };
    rec.position = rec.window.position;
    rec.width = 1280;
    rec.height = 720;
    rec.pixels = vec![0xff; 1280 * 720 * 4];
    let rec_ptr: *mut SurfaceRec = rec.as_mut();
    server.state.surfaces.push(rec_ptr);

    let workspace_for = |server: &Server, connector: &str| {
        server
            .workspace_snapshot()
            .outputs
            .iter()
            .find(|output| output.connector == connector)
            .and_then(|output| output.workspaces.first())
            .map(|ws| ws.id)
            .expect("output workspace")
    };
    server
        .state
        .workspaces
        .place_toplevel(workspace_for(&server, "HDMI-A-1"), win_id);
    let (surface_dev, _) =
        protocol::resolve_feedback_scanout_target(&server.state, Some(fake_surface_res as usize));
    assert_eq!(
        surface_dev,
        Some(DGPU_DEV),
        "a surface whose window sits on HDMI-A-1 must target the dGPU"
    );

    // Moving the window back onto the local iGPU output switches target_device
    // so clients can reallocate for zero-copy direct scanout (ADR-0276).
    rec.window.position = tessera_primitives::Point { x: 100, y: 100 };
    server
        .state
        .workspaces
        .move_toplevel(win_id, workspace_for(&server, "eDP-1"));
    let (local_dev, _) =
        protocol::resolve_feedback_scanout_target(&server.state, Some(fake_surface_res as usize));
    assert_eq!(
        local_dev,
        Some(IGPU_DEV),
        "a surface moved back to eDP-1 must target the iGPU again"
    );

    server.state.surfaces.clear();
}

#[test]
fn single_pixel_buffer_converts_premultiplied_rgba32_to_bgra8() {
    let opaque = extensions::SinglePixelBuffer {
        r: 0x1100_0000,
        g: 0x2200_0000,
        b: 0x3300_0000,
        a: u32::MAX,
    };
    assert_eq!(opaque.to_bgra8(), ([0x33, 0x22, 0x11, 0xff], true));

    let translucent = extensions::SinglePixelBuffer {
        r: 0x8000_0000,
        g: 0x4000_0000,
        b: 0x2000_0000,
        a: 0x8000_0000,
    };
    assert_eq!(translucent.to_bgra8(), ([0x20, 0x40, 0x80, 0x80], false));
}

#[test]
fn alpha_modifier_combines_opacity_and_suppresses_opaque_region() {
    let rects = [tessera_primitives::Rect::new(0, 0, 100, 100)];
    assert_eq!(server::effective_surface_opacity(None, 1.0), None);
    assert_eq!(server::effective_surface_opacity(None, 0.5), Some(0.5));
    assert_eq!(server::effective_surface_opacity(Some(0.8), 0.5), Some(0.4));
    assert_eq!(
        server::effective_opaque_region(Some(&rects), 1.0),
        Some(&rects[..])
    );
    assert_eq!(server::effective_opaque_region(Some(&rects), 0.99), None);
}

#[test]
fn fifo_and_commit_timing_clear_when_surface_presents() {
    if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        eprintln!("skipping: XDG_RUNTIME_DIR not set");
        return;
    }
    let mut server = Server::new().expect("Server::new");
    let fake_surface_res = 0x5555usize as *mut ffi::wl_resource;
    let mut rec = Box::new(SurfaceRec::new(fake_surface_res));
    rec.fifo_barrier_pending = true;
    rec.fifo_wait_blocked = true;
    rec.commit_timestamp_ns = Some(42_000_000);
    rec.color_representation = tessera_primitives::color::ColorRepresentation {
        alpha_mode: tessera_primitives::color::AlphaMode::Straight,
        coefficients: Some((
            tessera_primitives::color::YuvCoefficients::Bt709,
            tessera_primitives::color::ColorRange::Limited,
        )),
        chroma_location: Some(tessera_primitives::color::ChromaLocation::Type0),
    };
    let rec_ptr = &mut *rec as *mut SurfaceRec;
    server.state.surfaces.push(rec_ptr);

    assert!(server.any_surface_fifo_pending());
    assert_eq!(server.earliest_commit_timestamp_ns(), Some(42_000_000));
    assert_eq!(
        server.surface_color_representation(fake_surface_res as usize),
        Some(rec.color_representation)
    );

    server.acknowledge_presented_surface_damage_on_outputs(
        std::iter::empty::<&usize>(),
        true,
        Some(&["eDP-1"]),
    );
    assert!(!server.any_surface_fifo_pending());
    assert_eq!(server.earliest_commit_timestamp_ns(), None);

    server.state.surfaces.clear();
}

#[test]
fn security_context_metadata_is_queryable_and_hides_privileged_globals() {
    if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        eprintln!("skipping: XDG_RUNTIME_DIR not set");
        return;
    }
    let mut server = Server::new().expect("Server::new");
    let cid = tessera_authority::interaction_domain::ClientId(999);
    assert!(server.client_security_context(cid).is_none());
    let meta = SecurityContextMetadata {
        sandbox_engine: Some("org.flatpak".to_owned()),
        app_id: Some("org.mozilla.firefox".to_owned()),
        instance_id: Some("inst-1".to_owned()),
    };
    server.state.security_contexts.insert(cid, meta.clone());
    assert_eq!(server.client_security_context(cid), Some(&meta));
    // Security context manager itself is registered in hidden globals so
    // sandboxed clients cannot create nested contexts.
    assert!(
        server.state.interaction_domain_hidden_globals.len() >= 6,
        "privileged globals including security_context_manager must be hidden from sandboxes"
    );
}

#[test]
fn supervised_input_method_endpoint_sees_only_ime_privileged_globals() {
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;

    let mut server = Server::new_without_listener().expect("Server::new_without_listener");
    let stream = server
        .connect_input_method_client()
        .expect("connect_input_method_client");
    assert!(server.input_method_client_connected());
    assert_eq!(server.input_method_generation(), 1);

    let fd = stream.as_raw_fd();
    let mut command = std::process::Command::new("wayland-info");
    command
        .env_remove("WAYLAND_DISPLAY")
        .env("WAYLAND_SOCKET", fd.to_string())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    unsafe {
        command.pre_exec(move || {
            let flags = libc::fcntl(fd, libc::F_GETFD);
            if flags < 0 || libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("skipping: wayland-info not installed");
            return;
        }
        Err(error) => panic!("could not start wayland-info: {error}"),
    };
    drop(stream);

    let mut exited = false;
    for _ in 0..2_000 {
        server.dispatch();
        if child.try_wait().expect("poll wayland-info").is_some() {
            exited = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    if !exited {
        let _ = child.kill();
        let _ = child.wait();
        panic!("wayland-info did not finish within two seconds");
    }
    server.dispatch();
    assert!(!server.input_method_client_connected());

    let output = child
        .wait_with_output()
        .expect("collect wayland-info output");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "wayland-info failed: {stderr}");
    for expected in [
        "zwp_input_method_manager_v2",
        "zwp_virtual_keyboard_manager_v1",
    ] {
        assert!(
            stdout.contains(&format!("interface: '{expected}'")),
            "supervised input-method client must see {expected}:\n{stdout}"
        );
    }
    for forbidden in [
        "ext_session_lock_manager_v1",
        "ext_data_control_manager_v1",
        "ext_foreign_toplevel_list_v1",
        "zwp_idle_inhibit_manager_v1",
        "wp_security_context_manager_v1",
        "tessera_shell_v1",
    ] {
        assert!(
            !stdout.contains(&format!("interface: '{forbidden}'")),
            "supervised input-method client must NOT see {forbidden}:\n{stdout}"
        );
    }
}
