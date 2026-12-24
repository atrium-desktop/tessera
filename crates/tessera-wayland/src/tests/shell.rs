//! `tessera_shell_v1` against the production server with real
//! `wayland-client` peers over the listener-free endpoints (ADR-0297).

use super::*;

use super::client::{Client, Peer};
use std::os::fd::AsFd;

use wayland_client::protocol::{
    wl_buffer, wl_compositor, wl_region, wl_shm, wl_shm_pool, wl_surface,
};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};

#[allow(non_upper_case_globals, non_camel_case_types, missing_docs, dead_code)]
mod protocol {
    // The generated code resolves `super::wayland_client`.
    #[allow(clippy::single_component_path_imports)]
    use wayland_client;
    use wayland_client::protocol::*;

    pub mod __interfaces {
        use wayland_client::backend as wayland_backend;
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!(
            "../tessera-wayland-protocols/protocols/tessera-shell-v1.xml"
        );
    }
    use self::__interfaces::*;

    wayland_scanner::generate_client_code!(
        "../tessera-wayland-protocols/protocols/tessera-shell-v1.xml"
    );
}

use protocol::tessera_shell_panel_v1::{self, KeyboardInteractivity, TesseraShellPanelV1};
use protocol::tessera_shell_v1::TesseraShellV1;

impl Dispatch<TesseraShellPanelV1, ()> for Peer {
    fn event(
        state: &mut Self,
        _: &TesseraShellPanelV1,
        event: tessera_shell_panel_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            tessera_shell_panel_v1::Event::Configure {
                serial,
                width,
                height,
            } => state.configures.push((serial, width, height)),
            tessera_shell_panel_v1::Event::ShowOsd {
                kind,
                title,
                detail,
                level,
                critical,
            } => state.osds.push((
                kind.into_result().map_or(u32::MAX, u32::from),
                title,
                detail,
                level,
                critical,
            )),
            // Retired in version 5; the compositor never sends it.
            tessera_shell_panel_v1::Event::ShowSkylight => state.retired += 1,
            tessera_shell_panel_v1::Event::BatteryAlert { .. }
            | tessera_shell_panel_v1::Event::BatteryAlertCancel
            | tessera_shell_panel_v1::Event::Present { .. }
            | tessera_shell_panel_v1::Event::SummonDock { .. }
            | tessera_shell_panel_v1::Event::DismissModal => state.others += 1,
            tessera_shell_panel_v1::Event::Closed => state.closed = true,
            tessera_shell_panel_v1::Event::Ping { serial } => state.pings.push(serial),
        }
    }
}

use wayland_protocols::wp::linux_dmabuf::zv1::client::{
    zwp_linux_buffer_params_v1::{Flags, ZwpLinuxBufferParamsV1},
    zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
};
wayland_client::delegate_noop!(Peer: ignore ZwpLinuxDmabufV1);
wayland_client::delegate_noop!(Peer: ignore ZwpLinuxBufferParamsV1);
wayland_client::delegate_noop!(Peer: ignore wl_compositor::WlCompositor);
wayland_client::delegate_noop!(Peer: ignore wl_surface::WlSurface);
wayland_client::delegate_noop!(Peer: ignore wl_shm::WlShm);
wayland_client::delegate_noop!(Peer: ignore wl_shm_pool::WlShmPool);
wayland_client::delegate_noop!(Peer: ignore wl_buffer::WlBuffer);
wayland_client::delegate_noop!(Peer: ignore wl_region::WlRegion);
wayland_client::delegate_noop!(Peer: ignore TesseraShellV1);

/// A bound shell panel with its surface and current buffer.
struct Panel {
    surface: wl_surface::WlSurface,
    panel: TesseraShellPanelV1,
    compositor: wl_compositor::WlCompositor,
    buffer: Option<wl_buffer::WlBuffer>,
    _file: Option<std::fs::File>,
}

fn bind_panel(server: &mut Server, client: &mut Client) -> Panel {
    let compositor: wl_compositor::WlCompositor = client.bind("wl_compositor");
    let shell: TesseraShellV1 = client.bind("tessera_shell_v1");
    let surface = compositor.create_surface(&client.queue.handle(), ());
    let panel = shell.get_panel(&surface, &client.queue.handle(), ());
    assert!(client.roundtrip(server));
    Panel {
        surface,
        panel,
        compositor,
        buffer: None,
        _file: None,
    }
}

impl Panel {
    /// Ack the newest configure and commit a transparent buffer of its size.
    fn map(&mut self, server: &mut Server, client: &mut Client) {
        let (serial, width, height) = *client.peer.configures.last().expect("configure");
        self.panel.ack_configure(serial);
        self.attach(server, client, width, height);
    }

    fn attach(&mut self, server: &mut Server, client: &mut Client, width: u32, height: u32) {
        let shm: wl_shm::WlShm = client.bind("wl_shm");
        let stride = width as i32 * 4;
        let len = stride as u64 * u64::from(height);
        let file = tempfile::tempfile().unwrap();
        file.set_len(len).unwrap();
        let pool = shm.create_pool(file.as_fd(), len as i32, &client.queue.handle(), ());
        let buffer = pool.create_buffer(
            0,
            width as i32,
            height as i32,
            stride,
            wl_shm::Format::Argb8888,
            &client.queue.handle(),
            (),
        );
        self.surface.attach(Some(&buffer), 0, 0);
        self.surface
            .damage_buffer(0, 0, width as i32, height as i32);
        self.surface.commit();
        self.buffer = Some(buffer);
        self._file = Some(file);
        assert!(client.roundtrip(server));
    }

    fn input_region(&self, client: &Client, rects: &[(i32, i32, i32, i32)]) {
        let region = self.compositor.create_region(&client.queue.handle(), ());
        for &(x, y, w, h) in rects {
            region.add(x, y, w, h);
        }
        self.surface.set_input_region(Some(&region));
    }
}

fn shell_server() -> Server {
    let mut server = Server::create_display(
        crate::server::SocketSpec::None,
        true,
        false,
        Vec::new(),
        None,
        Vec::new(),
        None,
    )
    .unwrap();
    server.set_output_geometry(tessera_desktop::output::OutputGeometry {
        mode: tessera_desktop::output::OutputMode {
            width: 640,
            height: 400,
            refresh_mhz: 60_000,
        },
        ..Default::default()
    });
    server
}

#[test]
fn test_inv_shell_role_is_refused_to_public_clients() {
    let mut server = shell_server();
    let ordinary_stream = server.connect_client().unwrap();
    let mut ordinary = Client::new(&mut server, ordinary_stream);
    let shell_stream = server.connect_shell_client().unwrap();
    let shell = Client::new(&mut server, shell_stream);

    assert!(ordinary.global("wl_compositor").is_some());
    assert!(
        ordinary.global("tessera_shell_v1").is_none(),
        "an ordinary connection must never see the shell role"
    );
    assert!(shell.global("tessera_shell_v1").is_some());

    // Guessing the global name is refused by libwayland's filtered bind.
    let (name, _) = shell.global("tessera_shell_v1").unwrap();
    ordinary
        .registry
        .bind::<TesseraShellV1, (), Peer>(name, 1, &ordinary.queue.handle(), ());
    assert!(ordinary.disconnected(&mut server));
    assert!(server.state.shell_panel.is_null());
}

#[test]
fn a_new_generation_disconnects_the_previous_one() {
    let mut server = shell_server();
    let first_stream = server.connect_shell_client().unwrap();
    let mut first = Client::new(&mut server, first_stream);
    let generation = server.shell_generation();
    assert!(first.global("tessera_shell_v1").is_some());

    let second_stream = server.connect_shell_client().unwrap();
    let second = Client::new(&mut server, second_stream);
    assert_eq!(server.shell_generation(), generation + 1);
    assert!(first.disconnected(&mut server));
    assert!(second.global("tessera_shell_v1").is_some());
    assert!(server.shell_client_connected());
}

#[test]
fn shell_panel_paint_bounds_follow_the_commit_and_preserve_input_coordinates() {
    let mut server = shell_server();
    let stream = server.connect_shell_client().unwrap();
    let mut client = Client::new(&mut server, stream);
    let mut panel = bind_panel(&mut server, &mut client);
    use tessera_primitives::{Point, Rect, Size};
    panel.input_region(&client, &[(580, 10, 40, 30)]);
    panel.map(&mut server, &mut client);
    let origin = server.output_logical_rect().origin;
    let configures = client.peer.configures.len();
    panel.panel.set_buffer_rect(120, 80, 64, 48);
    panel.panel.set_paint_bounds(130, 85, 40, 25);
    assert!(client.roundtrip(&mut server));
    let original = &server.shell_panel_frames()[0];
    assert_eq!(original.geometry.position, origin);
    assert!(original.geometry.output_clip.is_none());
    assert_eq!(
        server.shell_panel_paint_bounds(),
        Some(server.output_logical_rect())
    );

    panel.attach(&mut server, &mut client, 64, 48);
    let cropped = &server.shell_panel_frames()[0];
    assert_eq!((cropped.width, cropped.height), (64, 48));
    assert_eq!(
        cropped.geometry.position,
        Point {
            x: origin.x + 120,
            y: origin.y + 80
        }
    );
    assert_eq!(cropped.geometry.viewport_dst, Some(Size { w: 64, h: 48 }));
    assert_eq!(
        server.shell_panel_paint_bounds(),
        cropped.geometry.output_clip
    );
    assert_eq!(
        cropped.geometry.output_clip,
        Some(Rect::new(origin.x + 130, origin.y + 85, 40, 25))
    );
    assert_eq!(client.peer.configures.len(), configures);
    let id = server.shell_panel_surface_id().unwrap();
    server.pointer_motion(590.0, 20.0, 0.0, 0.0, 0.0, 0.0);
    assert_eq!(server.state.pointer_focus as usize, id);
    server.pointer_motion(135.0, 90.0, 0.0, 0.0, 0.0, 0.0);
    assert_ne!(server.state.pointer_focus as usize, id);

    panel.panel.set_paint_bounds(0, 0, 0, 0);
    panel.panel.set_buffer_rect(0, 0, 0, 0);
    panel.attach(&mut server, &mut client, 640, 400);
    let restored = &server.shell_panel_frames()[0];
    assert_eq!(restored.geometry.position, origin);
    assert!(restored.geometry.output_clip.is_none());
    assert_eq!(
        server.shell_panel_paint_bounds(),
        Some(server.output_logical_rect())
    );
    assert!(restored.geometry.viewport_dst.is_none());
}

#[test]
fn shell_panel_is_configured_to_the_primary_output_and_presented_after_ack() {
    let mut server = shell_server();
    let stream = server.connect_shell_client().unwrap();
    let mut client = Client::new(&mut server, stream);
    let mut panel = bind_panel(&mut server, &mut client);

    let size = server.output_local_rect().size;
    let (_, width, height) = *client.peer.configures.last().unwrap();
    assert_eq!((width as i32, height as i32), (size.w, size.h));
    assert!(!server.shell_panel_presented());

    panel.map(&mut server, &mut client);
    assert!(server.shell_panel_presented());
    let frames = server.shell_panel_frames();
    assert_eq!(frames.len(), 1);
    assert_eq!(
        frames[0].geometry.position,
        server.output_logical_rect().origin
    );

    // A second panel in the same generation is a protocol error.
    let shell: TesseraShellV1 = client.bind("tessera_shell_v1");
    let other = panel.compositor.create_surface(&client.queue.handle(), ());
    shell.get_panel(&other, &client.queue.handle(), ());
    assert!(client.disconnected(&mut server));
    assert!(!server.shell_panel_presented());
}

#[test]
fn a_buffer_before_the_first_ack_is_a_protocol_error() {
    let mut server = shell_server();
    let stream = server.connect_shell_client().unwrap();
    let mut client = Client::new(&mut server, stream);
    let panel = bind_panel(&mut server, &mut client);
    let shm: wl_shm::WlShm = client.bind("wl_shm");
    let file = tempfile::tempfile().unwrap();
    file.set_len(16).unwrap();
    let pool = shm.create_pool(file.as_fd(), 16, &client.queue.handle(), ());
    let buffer = pool.create_buffer(
        0,
        2,
        2,
        8,
        wl_shm::Format::Argb8888,
        &client.queue.handle(),
        (),
    );
    panel.surface.attach(Some(&buffer), 0, 0);
    panel.surface.commit();
    assert!(client.disconnected(&mut server));
    assert!(!server.shell_panel_presented());
}

#[test]
fn shell_reservation_is_double_buffered_and_clamped() {
    let mut server = shell_server();
    let stream = server.connect_shell_client().unwrap();
    let mut client = Client::new(&mut server, stream);
    let mut panel = bind_panel(&mut server, &mut client);
    panel.map(&mut server, &mut client);

    let revision = server.shell_revision();
    panel.panel.set_reservation(0, 0, 64, 0);
    assert!(client.roundtrip(&mut server));
    assert_eq!(server.shell_reservation(), ShellReservation::default());

    panel.surface.commit();
    assert!(client.roundtrip(&mut server));
    assert_eq!(server.shell_reservation().bottom, 64);
    assert_ne!(server.shell_revision(), revision);

    let height = server.output_local_rect().size.h;
    panel.panel.set_reservation(height, 0, height, 0);
    panel.surface.commit();
    assert!(client.roundtrip(&mut server));
    let clamped = server.shell_reservation();
    assert!(clamped.top + clamped.bottom < height, "{clamped:?}");
}

#[test]
fn shell_panel_takes_the_pointer_only_inside_its_input_region() {
    let mut server = shell_server();
    let stream = server.connect_shell_client().unwrap();
    let mut client = Client::new(&mut server, stream);
    let mut panel = bind_panel(&mut server, &mut client);
    panel.input_region(&client, &[(0, 0, 100, 50)]);
    panel.map(&mut server, &mut client);
    let id = server.shell_panel_surface_id().unwrap();

    assert_eq!(server.hit_test_focus(10.0, 10.0) as usize, id);
    assert!(server.hit_test_focus(10.0, 80.0).is_null());

    server.set_shell_suppressed(true);
    assert!(!server.shell_panel_presented());
    assert!(server.hit_test_focus(10.0, 10.0).is_null());
    server.set_shell_suppressed(false);
    assert_eq!(server.hit_test_focus(10.0, 10.0) as usize, id);
}

#[test]
fn shell_panel_input_region_commit_rehits_stationary_pointer() {
    let mut server = shell_server();
    let stream = server.connect_shell_client().unwrap();
    let mut client = Client::new(&mut server, stream);
    let mut panel = bind_panel(&mut server, &mut client);
    panel.input_region(&client, &[]);
    panel.map(&mut server, &mut client);
    let id = server.shell_panel_surface_id().unwrap();

    // Park the physical pointer where the panel will expand into.
    server.pointer_motion(50.0, 25.0, 0.0, 0.0, 0.0, 0.0);
    assert!(server.state.pointer_focus.is_null());

    // Expanding the committed input region under the stationary pointer must
    // transfer pointer focus to the panel without waiting for mouse motion.
    panel.input_region(&client, &[(0, 0, 100, 50)]);
    panel.surface.commit();
    assert!(client.roundtrip(&mut server));
    assert_eq!(server.state.pointer_focus as usize, id);

    // Shrinking the input region away from the stationary pointer must drop
    // focus immediately.
    panel.input_region(&client, &[]);
    panel.surface.commit();
    assert!(client.roundtrip(&mut server));
    assert!(server.state.pointer_focus.is_null());
}

#[test]
fn exclusive_keyboard_interactivity_moves_focus_and_returns_it() {
    let mut server = shell_server();
    let stream = server.connect_shell_client().unwrap();
    let mut client = Client::new(&mut server, stream);
    let mut panel = bind_panel(&mut server, &mut client);
    panel.map(&mut server, &mut client);
    let id = server.shell_panel_surface_id().unwrap();
    assert!(server.state.keyboard_focus.is_null());

    panel
        .panel
        .set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
    panel.surface.commit();
    assert!(client.roundtrip(&mut server));
    assert_eq!(server.state.keyboard_focus as usize, id);

    panel
        .panel
        .set_keyboard_interactivity(KeyboardInteractivity::None);
    panel.surface.commit();
    assert!(client.roundtrip(&mut server));
    assert!(server.state.keyboard_focus.is_null());
}

#[test]
fn clicking_shell_panel_without_exclusive_keyboard_does_not_steal_focus() {
    let mut server = shell_server();
    let stream = server.connect_shell_client().unwrap();
    let mut client = Client::new(&mut server, stream);
    let mut panel = bind_panel(&mut server, &mut client);
    panel.map(&mut server, &mut client);
    panel.input_region(&client, &[(0, 0, 100, 100)]);
    panel.surface.commit();
    assert!(client.roundtrip(&mut server));

    server.pointer_motion(10.0, 10.0, 0.0, 0.0, 0.0, 0.0);
    server.pointer_button(0x110, tessera_primitives::input::ButtonState::Pressed);
    server.pointer_button(0x110, tessera_primitives::input::ButtonState::Released);
    assert!(
        server.state.keyboard_focus.is_null(),
        "clicking a non-exclusive shell panel must not steal keyboard focus"
    );
}

#[test]
fn shell_panel_blocks_lower_floating_window_resize_halo_and_cursor() {
    use tessera_primitives::{Point, Size, WindowId};

    let mut server = shell_server();
    let stream = server.connect_shell_client().unwrap();
    let mut client = Client::new(&mut server, stream);
    let mut panel = bind_panel(&mut server, &mut client);
    panel.input_region(&client, &[]);
    panel.map(&mut server, &mut client);
    let panel_id = server.shell_panel_surface_id().unwrap();

    let workspace = server
        .state
        .workspaces
        .current_workspace(server.state.output)
        .expect("bootstrap workspace");
    let human = server.state.authority.register_client(None);
    let win_id = WindowId(77);
    server.state.register_window(human, win_id).unwrap();
    server.state.workspaces.place_toplevel(workspace, win_id);

    let mut floating = Box::new(SurfaceRec::new(0x7700usize as *mut ffi::wl_resource));
    floating.mapped = true;
    floating.xdg_toplevel = 0x7701usize as *mut ffi::wl_resource;
    floating.window.id = win_id;
    floating.window.layout_role = tessera_desktop::layout::LayoutRole::Floating;
    floating.position = Point { x: 100, y: 100 };
    floating.window.position = floating.position;
    floating.window.size = Size { w: 200, h: 200 };
    floating.width = 200;
    floating.height = 200;
    let floating_ptr: *mut SurfaceRec = Box::into_raw(floating);
    server.state.surfaces.push(floating_ptr);

    // Park the pointer in the floating window's right outer resize margin
    // (window occupies x=100..300, margin extends to x=308).
    server.pointer_motion(302.0, 200.0, 0.0, 0.0, 0.0, 0.0);
    assert_eq!(server.compositor_cursor_shape(), Some(18)); // e-resize
    assert!(server.state.pointer_focus.is_null());

    // Summon chrome (e.g., Dock or Control Center) covering that edge while
    // the pointer stays stationary: the shell panel must immediately claim
    // focus and suppress the lower window's resize cursor.
    panel.input_region(&client, &[(0, 0, 640, 480)]);
    panel.surface.commit();
    assert!(client.roundtrip(&mut server));
    assert_eq!(server.compositor_cursor_shape(), None);
    assert_eq!(server.state.pointer_focus as usize, panel_id);

    // Moving and clicking inside the panel over the lower window's resize
    // halo must stay on the panel and never start an interactive resize.
    server.pointer_motion(303.0, 200.0, 1.0, 0.0, 1.0, 0.0);
    assert_eq!(server.state.pointer_focus as usize, panel_id);
    assert_eq!(server.compositor_cursor_shape(), None);

    server.pointer_button(0x110, tessera_primitives::input::ButtonState::Pressed);
    assert!(server.interactive().is_none());
    assert!(!server.state.compositor_pointer_grab);
    assert!(!unsafe { (*floating_ptr).window.state.resizing });
    server.pointer_button(0x110, tessera_primitives::input::ButtonState::Released);

    // Dismissing the shell panel restores the lower window's resize halo and
    // cursor under the stationary pointer.
    panel.input_region(&client, &[]);
    panel.surface.commit();
    assert!(client.roundtrip(&mut server));
    assert_eq!(server.compositor_cursor_shape(), Some(18));
    assert!(server.state.pointer_focus.is_null());
}

#[test]
fn xdg_popup_blocks_lower_floating_window_resize_halo() {
    use tessera_primitives::{Point, Size, WindowId};

    let mut server = shell_server();
    let workspace = server
        .state
        .workspaces
        .current_workspace(server.state.output)
        .expect("bootstrap workspace");
    let human = server.state.authority.register_client(None);
    let win_id = WindowId(88);
    server.state.register_window(human, win_id).unwrap();
    server.state.workspaces.place_toplevel(workspace, win_id);

    let mut floating = Box::new(SurfaceRec::new(0x8800usize as *mut ffi::wl_resource));
    floating.mapped = true;
    floating.xdg_toplevel = 0x8801usize as *mut ffi::wl_resource;
    floating.window.id = win_id;
    floating.window.layout_role = tessera_desktop::layout::LayoutRole::Floating;
    floating.position = Point { x: 100, y: 100 };
    floating.window.position = floating.position;
    floating.window.size = Size { w: 200, h: 200 };
    floating.width = 200;
    floating.height = 200;
    let floating_ptr: *mut SurfaceRec = Box::into_raw(floating);

    let mut popup = Box::new(SurfaceRec::new(0x8810usize as *mut ffi::wl_resource));
    popup.mapped = true;
    popup.xdg_popup = 0x8811usize as *mut ffi::wl_resource;
    popup.popup_parent = floating_ptr;
    popup.position = Point { x: 290, y: 150 };
    popup.width = 120;
    popup.height = 100;
    let popup_resource = popup.resource;
    let popup_ptr: *mut SurfaceRec = Box::into_raw(popup);

    server.state.surfaces.push(floating_ptr);
    server.state.surfaces.push(popup_ptr);

    // The popup overlaps the floating window's right outer resize margin at
    // (302, 200) and must block the lower resize halo.
    server.state.pointer_x = 302.0;
    server.state.pointer_y = 200.0;
    assert_eq!(server.compositor_cursor_shape(), None);
    assert_eq!(server.hit_test_focus(302.0, 200.0), popup_resource);

    // Outside the popup's vertical bounds (and beyond the 24px top corner
    // reach), the floating window's right resize halo remains active.
    server.state.pointer_x = 302.0;
    server.state.pointer_y = 130.0;
    assert_eq!(server.compositor_cursor_shape(), Some(18));

    // While an implicit pointer grab or grabbed popup is active, hovering over
    // a lower window's outer resize margin must not advertise a resize cursor.
    server.state.implicit_grab_active = true;
    assert_eq!(server.compositor_cursor_shape(), None);
    server.state.implicit_grab_active = false;
    assert_eq!(server.compositor_cursor_shape(), Some(18));

    unsafe {
        (*popup_ptr).popup_grabbed = true;
        (*popup_ptr).popup_grab_seat = Some(HUMAN_SEAT);
    }
    assert_eq!(server.compositor_cursor_shape(), None);
}

#[test]
fn window_cycle_recovers_when_shell_releases_focus_with_super_held() {
    use tessera_desktop::keybind::{Action, Keymap};
    use tessera_primitives::input::{
        ButtonState::{Pressed, Released},
        KEY_LEFTMETA,
    };

    let mut server = shell_server();
    let stream = server.connect_shell_client().unwrap();
    let mut client = Client::new(&mut server, stream);
    let mut panel = bind_panel(&mut server, &mut client);
    panel.map(&mut server, &mut client);
    let map = Keymap::defaults();
    server.keyboard_key(KEY_LEFTMETA, Pressed, Some(&map));
    panel
        .panel
        .set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
    panel.surface.commit();
    assert!(client.roundtrip(&mut server));
    assert_eq!(server.keyboard_key(15, Pressed, Some(&map)), None);
    server.keyboard_key(15, Released, Some(&map));

    panel
        .panel
        .set_keyboard_interactivity(KeyboardInteractivity::None);
    panel.surface.commit();
    assert!(client.roundtrip(&mut server));
    assert_eq!(
        server.keyboard_key(15, Pressed, Some(&map)),
        Some(Action::CycleFocus)
    );
    assert!(!server.state.client_pressed_keys.contains_key(&15));
    server.keyboard_key(15, Released, Some(&map));
    server.keyboard_key(KEY_LEFTMETA, Released, Some(&map));
    assert!(server.state.client_pressed_keys.is_empty());
    assert!(server.state.suppressed_shortcut_keys.is_empty());
    assert_eq!(server.depressed_modifiers().0, 0);
}

#[test]
fn exclusive_shell_keyboard_restricts_global_keybindings() {
    use tessera_desktop::keybind::{Action, Keymap};
    use tessera_primitives::input::{ButtonState, InputEvent, KEY_LEFTMETA};

    let mut server = shell_server();
    let stream = server.connect_shell_client().unwrap();
    let mut client = Client::new(&mut server, stream);
    let mut panel = bind_panel(&mut server, &mut client);
    panel.map(&mut server, &mut client);
    panel
        .panel
        .set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
    panel.surface.commit();
    assert!(client.roundtrip(&mut server));

    let keymap = Keymap::defaults();
    // Hold Super, then press Q (evdev 16) -> CloseFocused must be suppressed
    // while the shell panel owns exclusive keyboard focus.
    let actions = server.forward_input(
        &[
            InputEvent::Key {
                code: KEY_LEFTMETA,
                state: ButtonState::Pressed,
            },
            InputEvent::Key {
                code: 16, // KEY_Q
                state: ButtonState::Pressed,
            },
            InputEvent::Key {
                code: 16,
                state: ButtonState::Released,
            },
        ],
        &keymap,
    );
    assert!(
        actions.is_empty(),
        "non-modal binding Super+Q must not fire while shell holds exclusive keyboard: {actions:?}"
    );

    // Super+Space (evdev 57) -> TogglePivot remains reachable.
    let actions = server.forward_input(
        &[
            InputEvent::Key {
                code: 57, // KEY_SPACE
                state: ButtonState::Pressed,
            },
            InputEvent::Key {
                code: 57,
                state: ButtonState::Released,
            },
            InputEvent::Key {
                code: KEY_LEFTMETA,
                state: ButtonState::Released,
            },
        ],
        &keymap,
    );
    assert_eq!(actions, vec![Action::TogglePivot]);
}

#[test]
fn panel_requests_preserve_released_opcodes_and_signatures() {
    let interface = unsafe { &ffi::tessera_shell_panel_v1_interface };
    for (opcode, name, signature) in [
        (9, "set_live_previews", "a"),
        (10, "pong", "u"),
        (11, "set_backdrop_bodies", "a"),
        (12, "set_paint_bounds", "2iiuu"),
        (13, "set_buffer_rect", "3iiuu"),
        (14, "set_backdrop_shapes", "4a"),
    ] {
        assert!(opcode < interface.method_count as usize);
        // SAFETY: the generated static method table owns both C strings.
        unsafe {
            let method = &*interface.methods.add(opcode);
            assert_eq!(
                std::ffi::CStr::from_ptr(method.name).to_bytes(),
                name.as_bytes()
            );
            assert_eq!(
                std::ffi::CStr::from_ptr(method.signature).to_bytes(),
                signature.as_bytes()
            );
        }
    }
}

#[test]
fn legacy_panels_keep_their_backdrop_format_and_never_get_new_surface_values() {
    for version in 1..=4 {
        let mut server = shell_server();
        let stream = server.connect_shell_client().unwrap();
        let mut client = Client::new(&mut server, stream);
        // Cap the registry advertisement as an older client would at bind time.
        let (_, _, advertised) = client
            .peer
            .globals
            .iter_mut()
            .find(|(_, name, _)| name == "tessera_shell_v1")
            .unwrap();
        assert_eq!(*advertised, 5);
        *advertised = version;
        let mut panel = bind_panel(&mut server, &mut client);
        assert_eq!(panel.panel.version(), version);
        panel.map(&mut server, &mut client);
        panel.panel.set_live_previews(Vec::new());
        // Eleven old records and six extended records have the same byte count.
        let wire = [14.0_f32, 12.5, 80.0, 40.0, 8.0, 0.75]
            .into_iter()
            .cycle()
            .take(66)
            .flat_map(f32::to_le_bytes)
            .collect();
        panel.panel.set_backdrop_bodies(wire);
        panel.surface.commit();
        assert!(client.roundtrip(&mut server));
        let bodies = server.shell_backdrop_bodies();
        assert_eq!(bodies.len(), 11);
        assert!(bodies.iter().all(|body| body.radius == 8.0
            && body.opacity == 0.75
            && body.curvature == 0.0
            && body.beak_side == 0));
        // Notifications arrived in version 4 and the skylight card in 5.
        assert_eq!(
            server.send_shell_command(&ShellCommand::Present {
                surface: ShellSurface::Notifications,
                mode: ShellPresentMode::Open,
            }),
            version >= 4
        );
        assert!(!server.send_shell_command(&ShellCommand::Present {
            surface: ShellSurface::Skylight,
            mode: ShellPresentMode::Toggle,
        }));
        assert!(server.ping_shell_client());
        assert!(client.roundtrip(&mut server));
        panel.panel.pong(*client.peer.pings.last().unwrap());
        assert!(client.roundtrip(&mut server));
        // Only the notifications presentation a version 4 panel understands.
        assert_eq!(client.peer.others, u32::from(version >= 4));
    }
}

#[test]
fn backdrop_bodies_follow_the_presented_panel_commit() {
    let mut server = shell_server();
    let stream = server.connect_shell_client().unwrap();
    let mut client = Client::new(&mut server, stream);
    let mut panel = bind_panel(&mut server, &mut client);
    panel.map(&mut server, &mut client);
    assert_eq!(panel.panel.version(), 5);
    assert!(server.send_shell_command(&ShellCommand::Present {
        surface: ShellSurface::Notifications,
        mode: ShellPresentMode::Open,
    }));
    let bounds = [14.0_f32, 12.5, 80.0, 40.0];
    let wire = bounds
        .into_iter()
        .chain([8.0, 0.75, 1.0, 1.0, 0.0, 18.0, 6.5])
        .flat_map(f32::to_le_bytes)
        .collect();
    panel.panel.set_backdrop_shapes(wire);
    assert!(client.roundtrip(&mut server));
    assert_eq!(client.peer.others, 1);
    assert!(server.shell_backdrop_bodies().is_empty());

    panel.surface.commit();
    assert!(client.roundtrip(&mut server));
    assert_eq!(
        server.shell_backdrop_bodies(),
        &[crate::ShellBackdropBody {
            bounds,
            radius: 8.0,
            opacity: 0.75,
            curvature: 1.0,
            beak_side: 1,
            beak_offset: 0.0,
            beak_width: 18.0,
            beak_height: 6.5,
        }]
    );

    server.set_shell_suppressed(true);
    assert!(server.shell_backdrop_bodies().is_empty());
    server.set_shell_suppressed(false);
    assert_eq!(server.shell_backdrop_bodies().len(), 1);
    panel.surface.attach(None, 0, 0);
    panel.surface.commit();
    assert!(client.roundtrip(&mut server));
    assert!(server.shell_backdrop_bodies().is_empty());
}

#[test]
fn a_late_panel_buffer_waits_for_its_fence_without_blocking_the_desktop() {
    use std::io::Write;
    use std::os::fd::{FromRawFd, IntoRawFd};
    let mut server = shell_server();
    let stream = server.connect_shell_client().unwrap();
    let mut client = Client::new(&mut server, stream);
    let panel = bind_panel(&mut server, &mut client);
    panel
        .panel
        .ack_configure(client.peer.configures.last().unwrap().0);
    let dmabuf: ZwpLinuxDmabufV1 = client.bind("zwp_linux_dmabuf_v1");
    let [rec] = server.state.surfaces[..] else {
        panic!("expected a single panel")
    };
    let mut buffers = Vec::new();

    for (index, x) in [120, 240].into_iter().enumerate() {
        let file = tempfile::tempfile().unwrap();
        file.set_len(64 * 48 * 4).unwrap();
        let params = dmabuf.create_params(&client.queue.handle(), ());
        params.add(file.as_fd(), 0, 0, 64 * 4, 0, 0);
        let buffer = params.create_immed(
            64,
            48,
            u32::from_le_bytes(*b"AR24"),
            Flags::empty(),
            &client.queue.handle(),
            (),
        );
        params.destroy();
        // Stand in for the exported kernel acquire point with a pollable FD.
        // Buffer creation, attachment, fence dispatch and visibility run through
        // the real protocol/server without requiring a render device in CI.
        let fd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
        assert!(fd >= 0);
        let mut signal = unsafe { std::fs::File::from_raw_fd(fd) };
        unsafe {
            (*rec).committed_acquire_fence = signal.try_clone().unwrap().into_raw_fd();
        }
        panel.panel.set_buffer_rect(x, 0, 64, 48);
        panel.panel.set_paint_bounds(x, 0, 64, 48);
        panel.panel.set_backdrop_shapes(
            [x as f32, 0.0, 64.0, 48.0, 4.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect(),
        );
        panel.surface.attach(Some(&buffer), 0, 0);
        panel.surface.commit();
        assert!(client.roundtrip(&mut server));
        // Advancing well past the generic hold deadline must never put a
        // stalled shell fence into the compositor's GPU queue.
        assert!(!unsafe { crate::protocol::promote_staged_dmabuf(rec, u64::MAX) });
        assert!(server.next_staged_dmabuf_wake_in().is_none());
        let before = server.shell_panel_dmabuf_frames();
        assert_eq!(before.len(), index);
        if let Some(old) = before.first() {
            assert_eq!(old.geometry.position.x, 120);
            assert_eq!(server.shell_backdrop_bodies()[0].bounds[0], 120.0);
        }
        assert!(server.ping_shell_client());
        assert!(client.roundtrip(&mut server));
        panel.panel.pong(*client.peer.pings.last().unwrap());
        // This request belongs to a later surface commit.
        panel.panel.set_buffer_rect(0, 0, 0, 0);
        assert!(client.roundtrip(&mut server));
        signal.write_all(&1u64.to_ne_bytes()).unwrap();
        assert!(client.roundtrip(&mut server));
        let frame = &server.shell_panel_dmabuf_frames()[0];
        assert_eq!(frame.geometry.position.x, x);
        assert_eq!(frame.geometry.output_clip.unwrap().origin.x, x);
        assert_eq!(server.shell_backdrop_bodies()[0].bounds[0], x as f32);
        buffers.push(buffer);
    }
}

#[test]
fn liveness_follows_engagement_and_the_answered_ping() {
    use crate::ShellLiveness;
    let mut server = shell_server();
    assert_eq!(server.shell_liveness(), ShellLiveness::Unbound);
    assert!(
        !server.ping_shell_client(),
        "nothing to ping without a panel"
    );
    let stream = server.connect_shell_client().unwrap();
    let mut client = Client::new(&mut server, stream);
    let mut panel = bind_panel(&mut server, &mut client);
    // Without an input region the panel would take the pointer, which
    // engages it as well.
    panel.input_region(&client, &[]);
    panel.map(&mut server, &mut client);
    assert_eq!(server.shell_liveness(), ShellLiveness::Idle);

    // A delivered command engages the shell until it answers a ping.
    assert!(server.send_shell_command(&ShellCommand::DismissModal));
    assert_eq!(server.shell_liveness(), ShellLiveness::Engaged);
    assert!(server.ping_shell_client());
    assert!(
        server.ping_shell_client(),
        "one ping is outstanding at a time"
    );
    assert!(client.roundtrip(&mut server));
    assert_eq!(client.peer.pings.len(), 1);
    assert_eq!(server.shell_liveness(), ShellLiveness::Awaiting);

    let serial = client.peer.pings[0];
    panel.panel.pong(serial.wrapping_add(1));
    assert!(client.roundtrip(&mut server));
    assert_eq!(
        server.shell_liveness(),
        ShellLiveness::Awaiting,
        "a pong for another serial answers nothing"
    );
    panel.panel.pong(serial);
    assert!(client.roundtrip(&mut server));
    assert_eq!(server.shell_liveness(), ShellLiveness::Idle);

    // Holding the human seat's keyboard engages it too.
    panel
        .panel
        .set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
    panel.surface.commit();
    assert!(client.roundtrip(&mut server));
    assert_eq!(server.shell_liveness(), ShellLiveness::Engaged);

    // An unanswered ping dies with its generation.
    assert!(server.ping_shell_client());
    server.disconnect_shell_client();
    assert_eq!(server.shell_liveness(), ShellLiveness::Unbound);
}

#[test]
fn test_inv_shell_disconnect_retires_reservation_and_focus() {
    let mut server = shell_server();
    let stream = server.connect_shell_client().unwrap();
    let mut client = Client::new(&mut server, stream);
    let mut panel = bind_panel(&mut server, &mut client);
    panel.panel.set_reservation(0, 0, 48, 0);
    panel
        .panel
        .set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
    panel.input_region(&client, &[(0, 0, 400, 400)]);
    panel.map(&mut server, &mut client);
    let id = server.shell_panel_surface_id().unwrap();
    assert_eq!(server.shell_reservation().bottom, 48);
    assert_eq!(server.state.keyboard_focus as usize, id);

    server.disconnect_shell_client();
    server.dispatch();
    assert!(!server.shell_client_connected());
    assert!(!server.shell_panel_presented());
    assert_eq!(server.shell_reservation(), ShellReservation::default());
    assert_ne!(server.state.keyboard_focus as usize, id);
    assert!(server.state.keyboard_focus.is_null());
    assert!(server.hit_test_focus(10.0, 10.0).is_null());
    assert!(client.disconnected(&mut server));

    // The replacement starts from nothing.
    let stream = server.connect_shell_client().unwrap();
    let mut replacement = Client::new(&mut server, stream);
    let mut panel = bind_panel(&mut server, &mut replacement);
    panel.map(&mut server, &mut replacement);
    assert!(server.shell_panel_presented());
    assert_eq!(server.shell_reservation(), ShellReservation::default());
}

#[test]
fn an_unresponsive_shell_does_not_stall_an_ordinary_client() {
    let mut server = shell_server();
    let shell_stream = server.connect_shell_client().unwrap();
    let mut shell = Client::new(&mut server, shell_stream);
    let mut panel = bind_panel(&mut server, &mut shell);
    panel.map(&mut server, &mut shell);

    // The shell stops reading while every output change queues a configure
    // and output events for it. An ordinary client keeps making round trips
    // throughout; libwayland may drop the shell once its buffer overflows,
    // but it can never hold the server.
    let ordinary_stream = server.connect_client().unwrap();
    let mut ordinary = Client::new(&mut server, ordinary_stream);
    for step in 0..2_000u32 {
        let width = if step % 2 == 0 { 800 } else { 640 };
        server.set_output_geometry(tessera_desktop::output::OutputGeometry {
            mode: tessera_desktop::output::OutputMode {
                width,
                height: 400,
                refresh_mhz: 60_000,
            },
            ..Default::default()
        });
        if step % 100 == 0 {
            assert!(ordinary.roundtrip(&mut server));
        }
    }
    assert!(ordinary.roundtrip(&mut server));
}

#[test]
fn a_session_lock_hides_the_panel_and_its_input() {
    let mut server = shell_server();
    let stream = server.connect_shell_client().unwrap();
    let mut client = Client::new(&mut server, stream);
    let mut panel = bind_panel(&mut server, &mut client);
    panel
        .panel
        .set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
    panel.map(&mut server, &mut client);
    assert!(server.shell_panel_presented());

    server.state.session_lock_phase = SessionLockPhase::Locked {
        frame_pending: false,
    };
    assert!(!server.shell_panel_presented());
    assert!(server.hit_test_focus(10.0, 10.0).is_null());
    assert!(server.shell_panel_frames().is_empty());
}

#[test]
fn presentation_commands_reach_the_panel_and_nothing_else() {
    let mut server = shell_server();
    assert!(!server.send_shell_command(&ShellCommand::DismissModal));
    let stream = server.connect_shell_client().unwrap();
    let mut client = Client::new(&mut server, stream);
    let _panel = bind_panel(&mut server, &mut client);

    assert!(server.send_shell_command(&ShellCommand::ShowOsd(ShellOsd {
        kind: ShellOsdKind::Volume,
        title: "Volume 40%".into(),
        detail: None,
        level: Some(40),
        critical: false,
    })));
    assert!(server.send_shell_command(&ShellCommand::ShowOsd(ShellOsd {
        kind: ShellOsdKind::Battery,
        title: "Battery low".into(),
        detail: Some("12% remaining".into()),
        level: None,
        critical: true,
    })));
    assert!(server.send_shell_command(&ShellCommand::ShowOsd(ShellOsd {
        kind: ShellOsdKind::PowerConnected,
        title: "Charging · 64%".into(),
        detail: None,
        level: Some(64),
        critical: false,
    })));
    assert!(server.send_shell_command(&ShellCommand::ShowOsd(ShellOsd {
        kind: ShellOsdKind::PowerDisconnected,
        title: "On battery · 64%".into(),
        detail: None,
        level: Some(64),
        critical: false,
    })));
    assert!(server.send_shell_command(&ShellCommand::DismissModal));
    // Text the wire cannot carry is refused rather than truncated.
    assert!(!server.send_shell_command(&ShellCommand::ShowOsd(ShellOsd {
        kind: ShellOsdKind::Wireless,
        title: "bad\0title".into(),
        detail: None,
        level: None,
        critical: false,
    })));
    assert!(client.roundtrip(&mut server));
    assert_eq!(
        client.peer.osds,
        vec![
            (4, "Volume 40%".into(), String::new(), 40, 0),
            (0, "Battery low".into(), "12% remaining".into(), -1, 1),
            (6, "Charging · 64%".into(), String::new(), 64, 0),
            (7, "On battery · 64%".into(), String::new(), 64, 0),
        ]
    );
    assert_eq!(client.peer.others, 1);
}

/// The hand-written opcode constants must name the generated table's events;
/// libwayland indexes events by XML order, so a reordered XML would otherwise
/// deliver one event under another's name.
#[test]
fn shell_panel_event_opcodes_match_the_protocol_table() {
    let interface = unsafe { &ffi::tessera_shell_panel_v1_interface };
    let name_of = |opcode: u32| {
        assert!((opcode as i32) < interface.event_count, "opcode {opcode}");
        unsafe {
            std::ffi::CStr::from_ptr((*interface.events.add(opcode as usize)).name)
                .to_str()
                .unwrap()
                .to_owned()
        }
    };
    for (opcode, name) in [
        (ffi::TESSERA_SHELL_PANEL_V1_CONFIGURE, "configure"),
        (ffi::TESSERA_SHELL_PANEL_V1_CLOSED, "closed"),
        (ffi::TESSERA_SHELL_PANEL_V1_SHOW_OSD, "show_osd"),
        // Retired, never sent; its opcode stays reserved.
        (ffi::TESSERA_SHELL_PANEL_V1_SHOW_SKYLIGHT, "show_skylight"),
        (ffi::TESSERA_SHELL_PANEL_V1_BATTERY_ALERT, "battery_alert"),
        (
            ffi::TESSERA_SHELL_PANEL_V1_BATTERY_ALERT_CANCEL,
            "battery_alert_cancel",
        ),
        (ffi::TESSERA_SHELL_PANEL_V1_PRESENT, "present"),
        (ffi::TESSERA_SHELL_PANEL_V1_SUMMON_DOCK, "summon_dock"),
        (ffi::TESSERA_SHELL_PANEL_V1_DISMISS_MODAL, "dismiss_modal"),
        (ffi::TESSERA_SHELL_PANEL_V1_PING, "ping"),
    ] {
        assert_eq!(name_of(opcode), name);
    }
}

#[test]
fn session_requests_reach_the_runtime_and_die_with_their_generation() {
    use protocol::tessera_shell_panel_v1::SessionAction;
    let mut server = shell_server();
    let stream = server.connect_shell_client().unwrap();
    let mut client = Client::new(&mut server, stream);
    let panel = bind_panel(&mut server, &mut client);
    panel.panel.session_action(SessionAction::Lock);
    panel.panel.session_action(SessionAction::PowerOff);
    assert!(client.roundtrip(&mut server));
    assert_eq!(
        server.next_shell_request(),
        Some(ShellRequest::Session(ShellSessionAction::Lock))
    );
    assert_eq!(
        server.next_shell_request(),
        Some(ShellRequest::Session(ShellSessionAction::PowerOff))
    );
    assert!(!server.has_shell_requests());

    // A flood is bounded.
    for _ in 0..100 {
        panel.panel.session_action(SessionAction::Lock);
    }
    assert!(client.roundtrip(&mut server));
    assert!(server.state.shell_requests.len() <= 32);

    // Unexecuted requests of a retired generation are discarded.
    server.disconnect_shell_client();
    server.dispatch();
    assert!(!server.has_shell_requests());
}

#[test]
fn test_inv_shell_role_state_is_double_buffered_and_cleared_on_disconnect() {
    use protocol::tessera_shell_panel_v1::Edge;
    let mut server = shell_server();
    let stream = server.connect_shell_client().unwrap();
    let mut client = Client::new(&mut server, stream);
    let mut panel = bind_panel(&mut server, &mut client);
    panel.map(&mut server, &mut client);

    let mut target = 41u64.to_le_bytes().to_vec();
    for value in [10i32, 700, 48, 48] {
        target.extend(value.to_le_bytes());
    }
    panel.panel.set_dock(Edge::Left, 1);
    panel.panel.set_immersive(1);
    panel.panel.set_minimize_targets(target);
    assert!(client.roundtrip(&mut server));
    assert_eq!(server.shell_dock(), None, "double-buffered until commit");
    assert!(!server.shell_immersive());
    assert!(server.shell_minimize_targets().is_empty());

    panel.surface.commit();
    assert!(client.roundtrip(&mut server));
    assert_eq!(
        server.shell_dock(),
        Some(ShellDock {
            edge: ShellDockEdge::Left,
            expanded: true
        })
    );
    assert_eq!(
        server.shell_minimize_targets(),
        vec![(
            tessera_desktop::window::WindowId(41),
            tessera_primitives::Rect::new(10, 700, 48, 48)
        )]
    );
    assert!(server.shell_immersive());

    server.disconnect_shell_client();
    server.dispatch();
    assert_eq!(server.shell_dock(), None);
    assert!(!server.shell_immersive());
    assert!(server.shell_minimize_targets().is_empty());
}

#[test]
fn a_malformed_record_array_is_a_protocol_error() {
    let mut server = shell_server();
    let stream = server.connect_shell_client().unwrap();
    let mut client = Client::new(&mut server, stream);
    let panel = bind_panel(&mut server, &mut client);
    panel.panel.set_minimize_targets(vec![1, 2, 3]);
    assert!(client.disconnected(&mut server));
}
