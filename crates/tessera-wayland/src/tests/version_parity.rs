//! Wire-level regression tests for Wayland protocol version negotiation and
//! parent-to-child version inheritance.
//!
//! Every global advertised by the server must be bindable at its full
//! advertised version without silently clamping down to an older version, and
//! every factory-created child object must inherit its parent's negotiated
//! version so version-gated requests (e.g. `zwp_text_input_v3.set_available_actions`
//! at v2, `zwp_pointer_gesture_hold_v1.destroy` at v3) never fail with
//! `wl_display.error(invalid_method)`.

use super::*;

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

struct WireClient {
    stream: UnixStream,
    read_buf: Vec<u8>,
    next_id: u32,
    object_events: Vec<(u32, u16, Vec<u8>)>,
}

#[derive(Debug, Clone)]
struct GlobalInfo {
    name: u32,
    interface: String,
    version: u32,
}

#[derive(Debug, Clone)]
struct DisplayError {
    object_id: u32,
    code: u32,
    message: String,
}

impl std::fmt::Display for DisplayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "wl_display error on object #{} (code {}): {}",
            self.object_id, self.code, self.message
        )
    }
}

impl WireClient {
    fn connect(server: &mut Server) -> Self {
        let stream = server.connect_client().expect("connect_client");
        stream
            .set_nonblocking(true)
            .expect("set_nonblocking on test client");
        Self {
            stream,
            read_buf: Vec::new(),
            next_id: 2,
            object_events: Vec::new(),
        }
    }

    fn alloc_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn send(&mut self, object_id: u32, opcode: u16, payload: &[u8]) {
        assert_eq!(
            payload.len() % 4,
            0,
            "Wayland payload must be 4-byte aligned"
        );
        let size = (8 + payload.len()) as u16;
        let header_word = ((size as u32) << 16) | (opcode as u32);
        let mut msg = Vec::with_capacity(size as usize);
        msg.extend_from_slice(&object_id.to_ne_bytes());
        msg.extend_from_slice(&header_word.to_ne_bytes());
        msg.extend_from_slice(payload);
        self.stream.write_all(&msg).expect("write Wayland request");
    }

    fn encode_string(out: &mut Vec<u8>, s: &str) {
        let bytes = s.as_bytes();
        let len_with_nul = (bytes.len() + 1) as u32;
        out.extend_from_slice(&len_with_nul.to_ne_bytes());
        out.extend_from_slice(bytes);
        out.push(0);
        while !out.len().is_multiple_of(4) {
            out.push(0);
        }
    }

    fn encode_u32_array(out: &mut Vec<u8>, values: &[u32]) {
        let byte_len = std::mem::size_of_val(values) as u32;
        out.extend_from_slice(&byte_len.to_ne_bytes());
        for &v in values {
            out.extend_from_slice(&v.to_ne_bytes());
        }
    }

    fn send_get_registry(&mut self) -> u32 {
        let registry_id = self.alloc_id();
        self.send(1, 1, &registry_id.to_ne_bytes());
        registry_id
    }

    fn send_bind(&mut self, registry_id: u32, global: &GlobalInfo) -> u32 {
        let new_id = self.alloc_id();
        let mut payload = Vec::new();
        payload.extend_from_slice(&global.name.to_ne_bytes());
        Self::encode_string(&mut payload, &global.interface);
        payload.extend_from_slice(&global.version.to_ne_bytes());
        payload.extend_from_slice(&new_id.to_ne_bytes());
        self.send(registry_id, 0, &payload);
        new_id
    }

    fn roundtrip(
        &mut self,
        server: &mut Server,
        registry_id: u32,
        globals: &mut Vec<GlobalInfo>,
    ) -> Result<(), DisplayError> {
        let cb_id = self.alloc_id();
        self.send(1, 0, &cb_id.to_ne_bytes());

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut tmp = [0u8; 4096];
        loop {
            server.dispatch();
            loop {
                match self.stream.read(&mut tmp) {
                    Ok(0) => break,
                    Ok(n) => self.read_buf.extend_from_slice(&tmp[..n]),
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(e) => panic!("read from Wayland server failed: {e}"),
                }
            }

            let mut offset = 0usize;
            let mut done = false;
            let mut display_error = None;
            while self.read_buf.len() - offset >= 8 {
                let obj_id =
                    u32::from_ne_bytes(self.read_buf[offset..offset + 4].try_into().unwrap());
                let word =
                    u32::from_ne_bytes(self.read_buf[offset + 4..offset + 8].try_into().unwrap());
                let opcode = (word & 0xffff) as u16;
                let size = (word >> 16) as usize;
                assert!(size >= 8 && size.is_multiple_of(4), "malformed wire event");
                if self.read_buf.len() - offset < size {
                    break;
                }
                let body = &self.read_buf[offset + 8..offset + size];
                offset += size;

                if obj_id == 1 && opcode == 0 {
                    // wl_display.error(object_id, code, message)
                    let err_obj = u32::from_ne_bytes(body[0..4].try_into().unwrap());
                    let code = u32::from_ne_bytes(body[4..8].try_into().unwrap());
                    let msg_len = u32::from_ne_bytes(body[8..12].try_into().unwrap()) as usize;
                    let msg_bytes = &body[12..12 + msg_len.saturating_sub(1)];
                    display_error = Some(DisplayError {
                        object_id: err_obj,
                        code,
                        message: String::from_utf8_lossy(msg_bytes).into_owned(),
                    });
                } else if obj_id == registry_id && opcode == 0 {
                    // wl_registry.global(name, interface, version)
                    let name = u32::from_ne_bytes(body[0..4].try_into().unwrap());
                    let str_len = u32::from_ne_bytes(body[4..8].try_into().unwrap()) as usize;
                    let iface_bytes = &body[8..8 + str_len.saturating_sub(1)];
                    let padded = (str_len + 3) & !3;
                    let version =
                        u32::from_ne_bytes(body[8 + padded..12 + padded].try_into().unwrap());
                    globals.push(GlobalInfo {
                        name,
                        interface: String::from_utf8_lossy(iface_bytes).into_owned(),
                        version,
                    });
                } else if obj_id == cb_id && opcode == 0 {
                    done = true;
                } else if obj_id != 1 && obj_id != registry_id {
                    self.object_events.push((obj_id, opcode, body.to_vec()));
                }
            }
            if offset > 0 {
                self.read_buf.drain(..offset);
            }
            if let Some(err) = display_error {
                return Err(err);
            }
            if done {
                return Ok(());
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for wl_display.sync callback"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

fn test_output() -> tessera_desktop::output::OutputInfo {
    tessera_desktop::output::OutputInfo {
        connector: "DP-1".into(),
        geometry: tessera_desktop::output::OutputGeometry {
            mode: tessera_desktop::output::OutputMode {
                width: 1920,
                height: 1080,
                refresh_mhz: 60_000,
            },
            scale: tessera_desktop::output::Scale::IDENTITY,
            transform: tessera_primitives::Transform::Normal,
            logical_origin: tessera_primitives::Point { x: 0, y: 0 },
            logical_size_override: None,
        },
        kind: tessera_desktop::output::OutputKind::External,
        available_modes: Vec::new(),
        color_caps: tessera_primitives::edid::EdidColorCapabilities::default(),
        role: tessera_desktop::output::OutputRole::Extend,
        role_source: tessera_desktop::output::OutputRoleSource::Auto,
        vrr: Default::default(),
        scanout_device: Default::default(),
    }
}

fn single_server_client(server: &Server) -> *mut ffi::wl_client {
    let mut keys = server.state.clients.keys().copied();
    let client_ptr = keys.next().expect("server must have one connected client");
    assert!(
        keys.next().is_none(),
        "expected exactly one connected client"
    );
    client_ptr as *mut ffi::wl_client
}

#[path = "presentation_feedback.rs"]
mod presentation_feedback;

#[test]
fn test_inv_every_advertised_global_binds_at_full_version() {
    let mut server = Server::new_without_listener().expect("new_without_listener");
    server.set_outputs(vec![test_output()]);
    let mut client = WireClient::connect(&mut server);
    let registry_id = client.send_get_registry();
    let mut globals = Vec::new();
    client
        .roundtrip(&mut server, registry_id, &mut globals)
        .expect("initial registry roundtrip");

    // Sanity-check that multi-version core & extension globals are present so
    // the loop below cannot pass vacuously.
    for required in [
        "wl_compositor",
        "wl_seat",
        "wl_output",
        "wl_data_device_manager",
        "xdg_wm_base",
        "zwp_text_input_manager_v3",
        "zwp_tablet_manager_v2",
        "zwp_pointer_gestures_v1",
        "wp_presentation",
        "wp_color_manager_v1",
    ] {
        assert!(
            globals.iter().any(|g| g.interface == required),
            "expected global `{required}` to be advertised"
        );
    }

    let bound: Vec<(GlobalInfo, u32)> = globals
        .iter()
        .map(|g| (g.clone(), client.send_bind(registry_id, g)))
        .collect();
    client
        .roundtrip(&mut server, registry_id, &mut Vec::new())
        .expect("binding every advertised global at its full version must not error");

    let server_client = single_server_client(&server);
    for (global, obj_id) in &bound {
        let res = unsafe { ffi::wl_client_get_object(server_client, *obj_id) };
        assert!(
            !res.is_null(),
            "server did not create a resource for bound global `{}` (id {obj_id})",
            global.interface
        );
        let actual_version = unsafe { ffi::wl_resource_get_version(res) };
        assert_eq!(
            actual_version, global.version as i32,
            "global `{}` was advertised at v{} but bound on the server at v{actual_version}",
            global.interface, global.version
        );
    }
}

#[test]
fn test_inv_text_input_v3_v2_requests_succeed_without_version_error() {
    let mut server = Server::new_without_listener().expect("new_without_listener");
    let mut client = WireClient::connect(&mut server);
    let registry_id = client.send_get_registry();
    let mut globals = Vec::new();
    client
        .roundtrip(&mut server, registry_id, &mut globals)
        .expect("registry roundtrip");

    let seat = globals
        .iter()
        .find(|g| g.interface == "wl_seat")
        .expect("wl_seat global")
        .clone();
    let text_input_mgr = globals
        .iter()
        .find(|g| g.interface == "zwp_text_input_manager_v3")
        .expect("zwp_text_input_manager_v3 global")
        .clone();
    assert_eq!(text_input_mgr.version, 2);

    let seat_id = client.send_bind(registry_id, &seat);
    let mgr_id = client.send_bind(registry_id, &text_input_mgr);

    // zwp_text_input_manager_v3.get_text_input(id, seat) (opcode 1)
    let ti_id = client.alloc_id();
    let mut get_payload = Vec::new();
    get_payload.extend_from_slice(&ti_id.to_ne_bytes());
    get_payload.extend_from_slice(&seat_id.to_ne_bytes());
    client.send(mgr_id, 1, &get_payload);

    // Exercise v1 + v2 requests: enable (1), set_available_actions (8, since v2),
    // show_input_panel (9, since v2), hide_input_panel (10, since v2), commit (7).
    client.send(ti_id, 1, &[]);
    let mut actions_payload = Vec::new();
    WireClient::encode_u32_array(&mut actions_payload, &[1, 2]);
    client.send(ti_id, 8, &actions_payload);
    client.send(ti_id, 9, &[]);
    client.send(ti_id, 10, &[]);
    client.send(ti_id, 7, &[]);

    client
        .roundtrip(&mut server, registry_id, &mut Vec::new())
        .expect("zwp_text_input_v3 v2 requests must succeed when manager is bound at v2");

    // Verify server-side resource inherited version 2.
    let ti_versions: Vec<i32> = unsafe {
        server
            .state
            .text_inputs
            .iter()
            .map(|&res| ffi::wl_resource_get_version(res))
            .collect()
    };
    assert_eq!(ti_versions, vec![2]);
}

#[test]
fn test_inv_pointer_gestures_v3_hold_destroy_succeeds() {
    let mut server = Server::new_without_listener().expect("new_without_listener");
    let mut client = WireClient::connect(&mut server);
    let registry_id = client.send_get_registry();
    let mut globals = Vec::new();
    client
        .roundtrip(&mut server, registry_id, &mut globals)
        .expect("registry roundtrip");

    let seat = globals
        .iter()
        .find(|g| g.interface == "wl_seat")
        .expect("wl_seat global")
        .clone();
    let gestures = globals
        .iter()
        .find(|g| g.interface == "zwp_pointer_gestures_v1")
        .expect("zwp_pointer_gestures_v1 global")
        .clone();
    assert_eq!(gestures.version, 3);

    let seat_id = client.send_bind(registry_id, &seat);
    let pointer_id = client.alloc_id();
    // wl_seat.get_pointer(id) (opcode 0)
    client.send(seat_id, 0, &pointer_id.to_ne_bytes());

    let gestures_id = client.send_bind(registry_id, &gestures);
    let hold_id = client.alloc_id();
    // zwp_pointer_gestures_v1.get_hold_gesture(id, pointer) (opcode 3, since v3)
    let mut hold_payload = Vec::new();
    hold_payload.extend_from_slice(&hold_id.to_ne_bytes());
    hold_payload.extend_from_slice(&pointer_id.to_ne_bytes());
    client.send(gestures_id, 3, &hold_payload);

    // zwp_pointer_gesture_hold_v1.destroy() (opcode 0, since v3)
    client.send(hold_id, 0, &[]);

    client
        .roundtrip(&mut server, registry_id, &mut Vec::new())
        .expect("zwp_pointer_gesture_hold_v1.destroy (since v3) must succeed");
}

#[test]
fn test_inv_child_resources_inherit_seat_tablet_presentation_and_data_device_versions() {
    let mut server = Server::new_without_listener().expect("new_without_listener");
    let mut client = WireClient::connect(&mut server);
    let registry_id = client.send_get_registry();
    let mut globals = Vec::new();
    client
        .roundtrip(&mut server, registry_id, &mut globals)
        .expect("registry roundtrip");

    let find = |name: &str| {
        globals
            .iter()
            .find(|g| g.interface == name)
            .unwrap_or_else(|| panic!("missing global {name}"))
            .clone()
    };

    let seat = find("wl_seat");
    let compositor = find("wl_compositor");
    let tablet_mgr = find("zwp_tablet_manager_v2");
    let presentation = find("wp_presentation");
    let data_mgr = find("wl_data_device_manager");

    assert_eq!(seat.version, 10);
    assert_eq!(tablet_mgr.version, 2);
    assert_eq!(presentation.version, 2);
    assert_eq!(data_mgr.version, 4);

    let seat_id = client.send_bind(registry_id, &seat);
    let pointer_id = client.alloc_id();
    let keyboard_id = client.alloc_id();
    let touch_id = client.alloc_id();
    client.send(seat_id, 0, &pointer_id.to_ne_bytes());
    client.send(seat_id, 1, &keyboard_id.to_ne_bytes());
    client.send(seat_id, 2, &touch_id.to_ne_bytes());

    let tablet_mgr_id = client.send_bind(registry_id, &tablet_mgr);
    let tablet_seat_id = client.alloc_id();
    let mut tablet_payload = Vec::new();
    tablet_payload.extend_from_slice(&tablet_seat_id.to_ne_bytes());
    tablet_payload.extend_from_slice(&seat_id.to_ne_bytes());
    client.send(tablet_mgr_id, 0, &tablet_payload);

    let comp_id = client.send_bind(registry_id, &compositor);
    let surface_id = client.alloc_id();
    client.send(comp_id, 0, &surface_id.to_ne_bytes());

    let pres_id = client.send_bind(registry_id, &presentation);
    let fb_id = client.alloc_id();
    let mut fb_payload = Vec::new();
    fb_payload.extend_from_slice(&surface_id.to_ne_bytes());
    fb_payload.extend_from_slice(&fb_id.to_ne_bytes());
    client.send(pres_id, 1, &fb_payload);

    let data_mgr_id = client.send_bind(registry_id, &data_mgr);
    let data_src_id = client.alloc_id();
    client.send(data_mgr_id, 0, &data_src_id.to_ne_bytes());
    let data_dev_id = client.alloc_id();
    let mut dev_payload = Vec::new();
    dev_payload.extend_from_slice(&data_dev_id.to_ne_bytes());
    dev_payload.extend_from_slice(&seat_id.to_ne_bytes());
    client.send(data_mgr_id, 1, &dev_payload);
    // wl_data_device_manager.release() (opcode 2, since v4)
    client.send(data_mgr_id, 2, &[]);

    client
        .roundtrip(&mut server, registry_id, &mut Vec::new())
        .expect("child resource creation at inherited parent versions must succeed");

    unsafe {
        let state = &*server.state;
        let runtime = state.seat_runtime(state.active_seat).expect("seat runtime");
        assert_eq!(
            runtime
                .pointer_resources
                .iter()
                .map(|&r| ffi::wl_resource_get_version(r))
                .collect::<Vec<_>>(),
            vec![10]
        );
        assert_eq!(
            runtime
                .keyboard_resources
                .iter()
                .map(|&r| ffi::wl_resource_get_version(r))
                .collect::<Vec<_>>(),
            vec![10]
        );
        assert_eq!(
            runtime
                .touch_resources
                .iter()
                .map(|&r| ffi::wl_resource_get_version(r))
                .collect::<Vec<_>>(),
            vec![10]
        );
        assert_eq!(
            state
                .tablet_seats
                .iter()
                .map(|&r| ffi::wl_resource_get_version(r))
                .collect::<Vec<_>>(),
            vec![2]
        );
        let server_client = single_server_client(&server);
        assert_eq!(
            ffi::wl_resource_get_version(ffi::wl_client_get_object(server_client, fb_id)),
            2,
            "wp_presentation_feedback must inherit wp_presentation v2"
        );
        assert_eq!(
            ffi::wl_resource_get_version(ffi::wl_client_get_object(server_client, data_src_id)),
            4,
            "wl_data_source must inherit wl_data_device_manager v4"
        );
        assert_eq!(
            ffi::wl_resource_get_version(ffi::wl_client_get_object(server_client, data_dev_id)),
            4,
            "wl_data_device must inherit wl_data_device_manager v4"
        );
    }
}
