//! Real full-stack desktop automation E2E suite.
//!
//! Launches the actual `tessera` compositor binary (defaulting to
//! `TESSERA_BACKEND=headless`; set `TESSERA_AUTOMATION_BACKEND=nested` and
//! `TESSERA_AUTOMATION_PACE_MS=300` to watch it operate visually on your desktop),
//! connects a real `wl_shm` Wayland client application, and drives the desktop
//! like a human user: mapping windows, repositioning geometry, injecting real
//! pointer clicks and keyboard input, verifying client reaction over Wayland,
//! switching workspaces, toggling vista, posting notifications, reading back
//! real GPU-rendered PNG captures, and verifying clean shutdown.

use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use tessera_desktop::output::{OutputMode, Scale, VirtualOutputSpec};
use tessera_desktop::workspace::Switch;
use tessera_primitives::{Point, Rect};
use tessera_protocol::Event as IpcEvent;
use wayland_client::protocol::{
    wl_buffer, wl_compositor, wl_keyboard, wl_pointer, wl_registry, wl_seat, wl_shm, wl_shm_pool,
    wl_surface,
};
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};

use crate::common::driver::{AutomationBackend, DesktopDriver, DriverConfig};

struct AppState {
    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    wm_base: Option<xdg_wm_base::XdgWmBase>,
    seat: Option<wl_seat::WlSeat>,
    surface: Option<wl_surface::WlSurface>,
    toplevel: Option<xdg_toplevel::XdgToplevel>,
    configured: bool,
    width: u32,
    height: u32,
    clicks: u32,
    keys: u32,
    dirty: bool,
    closed: bool,
    buffers: Vec<(wl_buffer::WlBuffer, wl_shm_pool::WlShmPool, OwnedFd)>,
}

impl AppState {
    fn new(width: u32, height: u32) -> Self {
        Self {
            compositor: None,
            shm: None,
            wm_base: None,
            seat: None,
            surface: None,
            toplevel: None,
            configured: false,
            width,
            height,
            clicks: 0,
            keys: 0,
            dirty: false,
            closed: false,
            buffers: Vec::new(),
        }
    }

    fn repaint(&mut self, qh: &QueueHandle<Self>) {
        let (Some(shm), Some(surface)) = (&self.shm, &self.surface) else {
            return;
        };
        let width = self.width;
        let height = self.height;
        let stride = width * 4;
        let size = (stride * height) as usize;
        // Distinct colour shift after first click so visual/capture verification sees it.
        let pixel: [u8; 4] = if self.clicks > 0 {
            [80, 210, 40, 255] // BGRA green
        } else {
            [220, 120, 30, 255] // BGRA blue
        };
        let name = c"tessera-auto-app";
        let raw_fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
        assert!(raw_fd >= 0, "memfd_create failed");
        assert_eq!(unsafe { libc::ftruncate(raw_fd, size as libc::off_t) }, 0);
        let fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };
        let mut pixels = Vec::with_capacity(size);
        for _ in 0..(width * height) {
            pixels.extend_from_slice(&pixel);
        }
        let mut written = 0;
        while written < pixels.len() {
            let n = unsafe {
                libc::write(
                    fd.as_fd().as_raw_fd(),
                    pixels[written..].as_ptr().cast(),
                    pixels.len() - written,
                )
            };
            assert!(n > 0, "write to shm memfd failed");
            written += n as usize;
        }
        let pool = shm.create_pool(fd.as_fd(), size as i32, qh, ());
        let buffer = pool.create_buffer(
            0,
            width as i32,
            height as i32,
            stride as i32,
            wl_shm::Format::Xrgb8888,
            qh,
            (),
        );
        if let Some(toplevel) = &self.toplevel {
            toplevel.set_title(format!(
                "Automation App [clicks={}, keys={}]",
                self.clicks, self.keys
            ));
        }
        surface.attach(Some(&buffer), 0, 0);
        surface.damage_buffer(0, 0, width as i32, height as i32);
        surface.commit();
        self.buffers.push((buffer, pool, fd));
        self.dirty = false;
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for AppState {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            match interface.as_str() {
                "wl_compositor" => {
                    state.compositor = Some(registry.bind(name, version.min(4), qh, ()));
                }
                "wl_shm" => {
                    state.shm = Some(registry.bind(name, version.min(1), qh, ()));
                }
                "xdg_wm_base" => {
                    state.wm_base = Some(registry.bind(name, version.min(2), qh, ()));
                }
                "wl_seat" => {
                    state.seat = Some(registry.bind(name, version.min(5), qh, ()));
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<wl_compositor::WlCompositor, ()> for AppState {
    fn event(
        _: &mut Self,
        _: &wl_compositor::WlCompositor,
        _: wl_compositor::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<wl_shm::WlShm, ()> for AppState {
    fn event(
        _: &mut Self,
        _: &wl_shm::WlShm,
        _: wl_shm::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<wl_shm_pool::WlShmPool, ()> for AppState {
    fn event(
        _: &mut Self,
        _: &wl_shm_pool::WlShmPool,
        _: wl_shm_pool::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<wl_buffer::WlBuffer, ()> for AppState {
    fn event(
        state: &mut Self,
        buffer: &wl_buffer::WlBuffer,
        event: wl_buffer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = event
            && let Some(idx) = state.buffers.iter().position(|(b, _, _)| b == buffer)
        {
            let (buf, pool, _fd) = state.buffers.swap_remove(idx);
            buf.destroy();
            pool.destroy();
        }
    }
}
impl Dispatch<wl_surface::WlSurface, ()> for AppState {
    fn event(
        _: &mut Self,
        _: &wl_surface::WlSurface,
        _: wl_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<xdg_wm_base::XdgWmBase, ()> for AppState {
    fn event(
        _: &mut Self,
        wm: &xdg_wm_base::XdgWmBase,
        event: xdg_wm_base::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            wm.pong(serial);
        }
    }
}
impl Dispatch<xdg_surface::XdgSurface, ()> for AppState {
    fn event(
        state: &mut Self,
        surface: &xdg_surface::XdgSurface,
        event: xdg_surface::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            surface.ack_configure(serial);
            state.configured = true;
            state.repaint(qh);
        }
    }
}
impl Dispatch<xdg_toplevel::XdgToplevel, ()> for AppState {
    fn event(
        state: &mut Self,
        _: &xdg_toplevel::XdgToplevel,
        event: xdg_toplevel::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            xdg_toplevel::Event::Configure { width, height, .. } => {
                if width > 0 && height > 0 {
                    state.width = width as u32;
                    state.height = height as u32;
                }
            }
            xdg_toplevel::Event::Close => state.closed = true,
            _ => {}
        }
    }
}
impl Dispatch<wl_seat::WlSeat, ()> for AppState {
    fn event(
        _: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(caps),
        } = event
        {
            if caps.contains(wl_seat::Capability::Pointer) {
                let _ = seat.get_pointer(qh, ());
            }
            if caps.contains(wl_seat::Capability::Keyboard) {
                let _ = seat.get_keyboard(qh, ());
            }
        }
    }
}
impl Dispatch<wl_pointer::WlPointer, ()> for AppState {
    fn event(
        state: &mut Self,
        _: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_pointer::Event::Button {
            state: WEnum::Value(wl_pointer::ButtonState::Pressed),
            ..
        } = event
        {
            state.clicks += 1;
            state.dirty = true;
        }
    }
}
impl Dispatch<wl_keyboard::WlKeyboard, ()> for AppState {
    fn event(
        state: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_keyboard::Event::Key {
            state: WEnum::Value(wl_keyboard::KeyState::Pressed),
            ..
        } = event
        {
            state.keys += 1;
            state.dirty = true;
        }
    }
}

struct InteractiveWaylandApp {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl InteractiveWaylandApp {
    fn spawn(runtime_dir: &Path, wayland_display: &str) -> Self {
        let socket_path = runtime_dir.join(wayland_display);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            let stream = std::os::unix::net::UnixStream::connect(&socket_path)
                .expect("connect to tessera Wayland socket");
            let conn = Connection::from_socket(stream).expect("init Wayland connection");
            let mut queue = conn.new_event_queue::<AppState>();
            let qh = queue.handle();
            let display = conn.display();
            let _registry = display.get_registry(&qh, ());

            let mut state = AppState::new(320, 240);
            queue.roundtrip(&mut state).expect("registry roundtrip");
            queue.roundtrip(&mut state).expect("seat caps roundtrip");

            let compositor = state.compositor.as_ref().expect("wl_compositor").clone();
            let wm_base = state.wm_base.as_ref().expect("xdg_wm_base").clone();
            let surface = compositor.create_surface(&qh, ());
            let xdg_surface = wm_base.get_xdg_surface(&surface, &qh, ());
            let toplevel = xdg_surface.get_toplevel(&qh, ());
            toplevel.set_app_id("org.tessera.AutomationApp".to_owned());
            toplevel.set_title("Automation App [clicks=0, keys=0]".to_owned());
            surface.commit();
            state.surface = Some(surface);
            state.toplevel = Some(toplevel);
            conn.flush().expect("flush initial commit");

            while !stop_flag.load(Ordering::Relaxed) && !state.closed {
                let _ = queue.dispatch_pending(&mut state);
                if state.dirty && state.configured {
                    state.repaint(&qh);
                }
                let _ = conn.flush();
                if let Some(guard) = queue.prepare_read() {
                    let mut pfd = libc::pollfd {
                        fd: guard.connection_fd().as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    let rc = unsafe { libc::poll(&mut pfd, 1, 20) };
                    if rc > 0 {
                        let _ = guard.read();
                    }
                }
            }
        });
        Self {
            stop,
            handle: Some(handle),
        }
    }

    fn stop(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for InteractiveWaylandApp {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

#[test]
fn nested_show_desktop_hot_corner_clears_and_restores_windows() {
    // InjectOutputInput intentionally refuses compositor chrome. Deliver real
    // wl_pointer events to the nested compositor and inspect its presented
    // window from the parent, independently of the child's capture path.
    let mut host = DesktopDriver::spawn(DriverConfig {
        backend: AutomationBackend::Headless,
        output_spec: "1600x1000@60".into(),
        ..DriverConfig::default()
    })
    .unwrap();
    let mut desktop = host.spawn_nested().expect("launch nested desktop");
    let timeout = Duration::from_secs(6);
    let outer = host
        .wait_for_window(timeout, |w| {
            w.app_id.as_deref() == Some("tessera") && w.transition.is_none()
        })
        .unwrap();
    let (x, y) = (outer.position.x, outer.position.y);
    let (w, h) = (outer.size.w, outer.size.h);
    let corner = Point {
        x: x + w - 8,
        y: y + h - 8,
    };
    let away = Point {
        x: x + w / 2,
        y: y + h - 160,
    };
    host.move_pointer(away.x, away.y).unwrap();
    let secondary = "VIRTUAL-show-desktop";
    desktop
        .create_virtual_output(VirtualOutputSpec {
            connector: Some(secondary.into()),
            mode: OutputMode {
                width: 800,
                height: 600,
                refresh_mhz: 60_000,
            },
            scale: Scale::IDENTITY,
            logical_origin: Some(Point { x: w, y: 0 }),
            persistent: false,
        })
        .unwrap();
    // Wait out the host's opening animation before taking the reference.
    let region = (x + 8, y + 8, x + w - 8, y + 360);
    let mut previous = host.capture_output_image().unwrap();
    let mut unchanged_since = std::time::Instant::now();
    let baseline = host
        .wait_for(timeout, "stable empty desktop", |d| {
            let img = d.capture_output_image()?;
            // Under load, consecutive captures may observe the same opening
            // animation frame. Check every reference pixel over several refreshes.
            if count_diff_pixels(d, &previous, &img, region, 1) != 0 {
                unchanged_since = std::time::Instant::now();
            }
            previous = img;
            Ok((unchanged_since.elapsed() >= Duration::from_millis(250)).then(|| previous.clone()))
        })
        .unwrap();
    // Virtual output creation can precede the first wallpaper frame.
    // Take both references after the desktop has settled.
    let secondary_empty = desktop.capture_connector_frame(secondary).unwrap();
    let mut apps = Vec::new();
    let mut windows = Vec::new();
    for left in [100, w - 420, w + 100] {
        apps.push(InteractiveWaylandApp::spawn(
            desktop.runtime_dir(),
            desktop.wayland_display(),
        ));
        let win = desktop
            .wait_for_window(timeout, |w| {
                w.app_id.as_deref() == Some("org.tessera.AutomationApp")
                    && !windows.iter().any(|&(id, _)| id == w.id)
            })
            .unwrap();
        let rect = Rect::new(left, 80, 320, 240);
        desktop.move_resize(win.id, rect).unwrap();
        desktop
            .wait_for_window(timeout, |w| {
                w.id == win.id && w.position == rect.origin && w.size == rect.size
            })
            .unwrap();
        windows.push((win.id, rect));
    }
    let focused = windows[0].0;
    desktop.focus(focused).unwrap();
    desktop
        .wait_for_window(timeout, |w| w.id == focused && w.state.activated)
        .unwrap();
    let blue = |d: &mut DesktopDriver| {
        let img = d.capture_output_image()?;
        Ok([260, w - 260]
            .into_iter()
            .all(|cx| {
                rgb_near(
                    d.sample_logical_pixel(&img, x + cx, y + 200),
                    [30, 120, 220],
                    3,
                )
            })
            .then_some(()))
    };
    let secondary_blue = |d: &mut DesktopDriver| {
        let img = d.capture_connector_frame(secondary)?;
        Ok(rgb_near(img.get_pixel(260, 200), [30, 120, 220], 3).then_some(()))
    };
    host.wait_for(timeout, "both nested windows blue", blue)
        .unwrap();
    desktop
        .wait_for(timeout, "extended output window blue", secondary_blue)
        .unwrap();
    let toggle = |d: &mut DesktopDriver| {
        use tessera_primitives::input::SyntheticInputAction;
        // The pointer leaves the trigger in the very same input batch.
        d.inject_output_input(vec![
            SyntheticInputAction::Click {
                position: corner,
                button: 0x110,
            },
            SyntheticInputAction::PointerMove { position: away },
        ])
        .unwrap();
    };
    // Reverse twice without waiting for either animation to finish. Focus
    // changes acknowledge the clicks independently of frame timing.
    for active in [false, true, false] {
        toggle(&mut host);
        desktop
            .wait_for_window(timeout, |w| w.id == focused && w.state.activated == active)
            .expect("each hot corner release must change focus");
    }
    host.wait_for(timeout, "desktop and corner match empty output", |d| {
        let img = d.capture_output_image()?;
        // Cover the whole flight path, especially the old translucent
        // corner remnant. A centre-only probe would pass mid-animation.
        let clear = count_diff_pixels(d, &baseline, &img, region, 1) == 0;
        Ok(clear.then_some(()))
    })
    .unwrap();
    desktop
        .wait_for(timeout, "empty extended output", |d| {
            let img = d.capture_connector_frame(secondary)?;
            Ok((img.as_raw() == secondary_empty.as_raw()).then_some(()))
        })
        .unwrap();
    let hidden = desktop.windows().unwrap();
    for &(id, rect) in &windows {
        let window = hidden
            .iter()
            .find(|w| w.id == id)
            .expect("window still mapped");
        assert!(!window.minimized && !window.state.activated);
        assert_eq!(window.position, rect.origin);
        assert_eq!(window.size, rect.size);
    }
    // Click where the focused client was, then verify delivery via its
    // own Wayland counters after the next keyboard event.
    host.click_output(x + 260, y + 200).unwrap();
    toggle(&mut host);
    host.wait_for(timeout, "nested windows restored", blue)
        .unwrap();
    desktop
        .wait_for(timeout, "extended output restored", secondary_blue)
        .unwrap();
    for (id, rect) in windows {
        desktop
            .wait_for_window(timeout, |w| {
                w.id == id
                    && w.state.activated == (id == focused)
                    && w.position == rect.origin
                    && w.size == rect.size
            })
            .expect("restored window focus and geometry");
    }
    host.press_key(30).expect("send KEY_A through the parent");
    desktop
        .wait_for_window(timeout, |w| {
            w.id == focused && w.title.as_deref() == Some("Automation App [clicks=0, keys=1]")
        })
        .expect("hidden client must receive only the post-restore key");
    drop(apps);
}

#[test]
fn full_desktop_automation_lifecycle_and_real_interaction() {
    let config = DriverConfig {
        output_spec: "800x600@60".to_owned(),
        ..DriverConfig::default()
    };
    let mut driver = DesktopDriver::spawn(config).expect("spawn real tessera compositor");

    let outputs = driver.outputs().expect("query outputs");
    assert_eq!(outputs.len(), 1);
    if AutomationBackend::from_env() == AutomationBackend::Headless {
        assert_eq!(outputs[0].connector, "VIRTUAL-headless");
        assert_eq!(outputs[0].geometry.mode.width, 800);
        assert_eq!(outputs[0].geometry.mode.height, 600);
    }

    // Baseline empty desktop capture through the real GPU readback pipeline.
    let (cap_w, cap_h, empty_png) = driver
        .capture_output_png()
        .expect("capture empty desktop PNG");
    assert!(empty_png.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert!(cap_w > 0 && cap_h > 0);

    // Connect a real Wayland application and verify the compositor maps it.
    let app = InteractiveWaylandApp::spawn(driver.runtime_dir(), driver.wayland_display());
    let win = driver
        .wait_for_window(Duration::from_secs(6), |w| {
            w.app_id.as_deref() == Some("org.tessera.AutomationApp")
        })
        .expect("real Wayland app window did not map");
    assert_eq!(
        win.title.as_deref(),
        Some("Automation App [clicks=0, keys=0]")
    );

    // Position the window deterministically and verify compositor geometry + blue pixels.
    let target_rect = Rect::new(100, 80, 320, 240);
    driver
        .move_resize(win.id, target_rect)
        .expect("reposition window");
    driver.focus(win.id).expect("focus window");
    driver
        .wait_for_window(Duration::from_secs(3), |w| {
            w.id == win.id && w.position == target_rect.origin && w.size == target_rect.size
        })
        .expect("compositor did not apply requested window geometry");

    // True pixel-level assertion: the mapped window center must render blue RGB(30, 120, 220).
    let before_pixel = driver
        .wait_for(Duration::from_secs(4), "blue rendered window pixel", |d| {
            let img = d.capture_output_image()?;
            let px = d.sample_logical_pixel(&img, 260, 200);
            Ok(rgb_near(px, [30, 120, 220], 3).then_some(px))
        })
        .expect("mapped Wayland window did not render expected blue pixels at (260, 200)");
    assert!(rgb_near(before_pixel, [30, 120, 220], 3));

    // Click inside the window and press KEY_A; client repaints green RGB(40, 210, 80).
    driver
        .click_output(260, 200)
        .expect("inject pointer click onto mapped app");
    driver
        .press_key(30 /* KEY_A */)
        .expect("inject keyboard press into focused app");

    let interacted = driver
        .wait_for_window(Duration::from_secs(5), |w| {
            w.id == win.id && w.title.as_deref() == Some("Automation App [clicks=1, keys=1]")
        })
        .expect("Wayland client did not confirm synthetic click + key");
    assert_eq!(interacted.id, win.id);

    // Move pointer away from the center sample point so the software cursor does not occlude it,
    // then verify the compositor GPU readback reflects the client's new green frame.
    driver
        .move_pointer(10, 10)
        .expect("move cursor clear of sample point");
    let after_pixel = driver
        .wait_for(Duration::from_secs(4), "green rendered window pixel", |d| {
            let img = d.capture_output_image()?;
            let px = d.sample_logical_pixel(&img, 260, 200);
            Ok(rgb_near(px, [40, 210, 80], 3).then_some(px))
        })
        .expect("rendered desktop capture did not update to green after click");
    assert!(rgb_near(after_pixel, [40, 210, 80], 3));

    // Exercise full window-manager workflows and verify every state transition.
    driver
        .notify("Automation", "End-to-end verification active")
        .expect("post notification");
    driver
        .wait_for(Duration::from_secs(3), "posted notification", |d| {
            Ok(d.notifications()?
                .into_iter()
                .find(|n| n.summary == "Automation"))
        })
        .expect("posted notification did not appear");

    // Maximize & restore
    driver.set_maximized(win.id, true).expect("maximize window");
    driver
        .wait_for_window(Duration::from_secs(3), |w| {
            w.id == win.id && w.state.maximized
        })
        .expect("window did not report maximized");
    driver
        .set_maximized(win.id, false)
        .expect("unmaximize window");
    driver
        .wait_for_window(Duration::from_secs(3), |w| {
            w.id == win.id && !w.state.maximized
        })
        .expect("window did not restore from maximized");

    // Fullscreen & restore
    driver
        .set_fullscreen(win.id, true)
        .expect("fullscreen window");
    driver
        .wait_for_window(Duration::from_secs(3), |w| {
            w.id == win.id && w.state.fullscreen
        })
        .expect("window did not enter fullscreen");
    driver
        .set_fullscreen(win.id, false)
        .expect("exit fullscreen");
    driver
        .wait_for_window(Duration::from_secs(3), |w| {
            w.id == win.id && !w.state.fullscreen
        })
        .expect("window did not exit fullscreen");

    // Minimize & focus-restore
    driver.minimize(win.id).expect("minimize window");
    driver
        .wait_for_window(Duration::from_secs(3), |w| w.id == win.id && w.minimized)
        .expect("window did not minimize");
    driver.focus(win.id).expect("unminimize via focus");
    driver
        .wait_for_window(Duration::from_secs(3), |w| w.id == win.id && !w.minimized)
        .expect("window did not unminimize on focus");

    // Vista toggle: verify entering vista visibly transforms the output
    // and leaving vista restores the mapped green window pixels.
    let before_vista = driver
        .capture_output_image()
        .expect("capture desktop before vista");
    driver.toggle_vista().expect("open vista");
    let vista_diff = driver
        .wait_for(
            Duration::from_secs(4),
            "visual change when vista opens",
            |d| {
                let img = d.capture_output_image()?;
                let diff = count_diff_pixels(d, &before_vista, &img, (40, 40, 760, 560), 20);
                Ok((diff >= 50).then_some(diff))
            },
        )
        .expect("ToggleVista did not visibly alter the rendered compositor frame");
    assert!(vista_diff >= 50);

    driver.toggle_vista().expect("close vista");
    driver
        .wait_for(
            Duration::from_secs(4),
            "green window restored after closing vista",
            |d| {
                let img = d.capture_output_image()?;
                let px = d.sample_logical_pixel(&img, 260, 200);
                Ok(rgb_near(px, [40, 210, 80], 3).then_some(px))
            },
        )
        .expect("closing vista did not restore the mapped window pixels");

    // Workspace switch & cross-workspace window migration: moving the only
    // window off `before_id` lets dynamic workspaces reclaim the empty origin.
    let before_id = driver.active_workspace_id().expect("active workspace");
    driver
        .switch_workspace(Switch::Next)
        .expect("switch to next workspace");
    let next_id = driver
        .wait_for(Duration::from_secs(3), "workspace advance", |d| {
            let current = d.active_workspace_id()?;
            Ok((current != before_id).then_some(current))
        })
        .expect("workspace did not advance on Switch::Next");
    driver
        .move_to_workspace(win.id, next_id)
        .expect("move window to next workspace");
    driver
        .wait_for(
            Duration::from_secs(3),
            "window visible on target workspace",
            |d| Ok(d.windows()?.into_iter().find(|w| w.id == win.id)),
        )
        .expect("window did not appear on destination workspace");
    assert_eq!(
        driver.active_workspace_id().expect("active workspace"),
        next_id
    );

    // Verify frame stats record presented frames.
    let observed_frames = driver
        .wait_for(Duration::from_secs(3), "presented frames", |d| {
            let total = d.frame_stats()?.total_frames;
            Ok((total > 0).then_some(total))
        })
        .expect("compositor must record presented frames in frame-stats");
    assert!(observed_frames > 0);

    // Close window via IPC and verify the real Wayland client receives xdg_toplevel.close
    // and disappears cleanly from the compositor.
    driver.close(win.id).expect("close window via IPC");
    driver
        .wait_for_window_gone(win.id, Duration::from_secs(4))
        .expect("closed window did not disappear");

    // Verify the driver's event-driven IPC subscription actually received real
    // server-pushed events across window, workspace, and notification lifecycles.
    let events = driver.received_events().expect("drain IPC events");
    assert!(
        events
            .iter()
            .any(|ev| matches!(ev, IpcEvent::WindowsChanged)),
        "expected pushed WindowsChanged event over IPC subscription: {events:?}"
    );
    assert!(
        events
            .iter()
            .any(|ev| matches!(ev, IpcEvent::WorkspaceChanged)),
        "expected pushed WorkspaceChanged event over IPC subscription: {events:?}"
    );
    assert!(
        events
            .iter()
            .any(|ev| matches!(ev, IpcEvent::Notified { .. })),
        "expected pushed Notified event over IPC subscription: {events:?}"
    );

    app.stop();
    driver.quit().expect("compositor clean shutdown");
}

fn count_diff_pixels(
    driver: &DesktopDriver,
    a: &tessera_image::RgbaImage,
    b: &tessera_image::RgbaImage,
    bounds: (i32, i32, i32, i32),
    step: usize,
) -> usize {
    let (x0, y0, x1, y1) = bounds;
    let mut diff = 0usize;
    for y in (y0..y1).step_by(step) {
        for x in (x0..x1).step_by(step) {
            let pa = driver.sample_logical_pixel(a, x, y);
            let pb = driver.sample_logical_pixel(b, x, y);
            if pa[0] != pb[0] || pa[1] != pb[1] || pa[2] != pb[2] {
                diff += 1;
            }
        }
    }
    diff
}

fn rgb_near(actual: [u8; 4], expected: [u8; 3], tol: u8) -> bool {
    actual[0].abs_diff(expected[0]) <= tol
        && actual[1].abs_diff(expected[1]) <= tol
        && actual[2].abs_diff(expected[2]) <= tol
}

#[test]
fn headless_custom_output_geometry_and_hidpi_scale() {
    let config = DriverConfig {
        backend: AutomationBackend::Headless,
        output_spec: "1920x1080@120@2.0".to_owned(),
        pace: Duration::ZERO,
    };
    let mut driver = DesktopDriver::spawn(config).expect("spawn scaled headless compositor");
    let outputs = driver.outputs().expect("query outputs");
    assert_eq!(outputs.len(), 1);
    assert_eq!(outputs[0].connector, "VIRTUAL-headless");
    assert_eq!(outputs[0].geometry.mode.width, 1920);
    assert_eq!(outputs[0].geometry.mode.height, 1080);
    assert_eq!(outputs[0].geometry.mode.refresh_mhz, 120_000);
    assert!((outputs[0].geometry.scale.as_f32() - 2.0).abs() < f32::EPSILON);

    let (w, h, png) = driver
        .capture_output_png()
        .expect("capture HiDPI headless PNG");
    assert_eq!((w, h), (1920, 1080));
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));

    driver.quit().expect("clean shutdown");
}

#[test]
fn power_profile_picker_uses_configured_names_and_preserves_nested_ownership() {
    let driver = DesktopDriver::spawn(DriverConfig::default()).unwrap();
    let status = || driver.run_cli_json(&["system"]).unwrap()["power_profile"].clone();
    let initial = status();
    assert_eq!(initial["name"], "recommended");
    assert_eq!(initial["policy"]["suspend_after_seconds"], 0);
    driver
        .run_cli(&["system", "power-profile", "energy-saver"])
        .unwrap();
    let saver = status();
    assert_eq!(saver["name"], "energy-saver");
    assert_eq!(saver["policy"]["suspend_after_seconds"], 0);
    assert_eq!(saver["policy"]["off_after_lock_seconds"], 0);
    assert!(
        driver
            .run_cli(&["system", "power-profile", "missing"])
            .is_err()
    );
    assert_eq!(status(), saver);
    driver
        .run_cli(&["system", "power-profile", "recommended"])
        .unwrap();
    assert_eq!(status(), initial);
    let mut client = tessera_ipc::Client::connect_scoped(
        driver.ipc_socket(),
        tessera_protocol::ConnectionCapabilities {
            session: true,
            ..tessera_protocol::ConnectionCapabilities::QUERY
        },
        tessera_protocol::LOCAL_OWNER_ADMIN_SCOPE,
    )
    .unwrap();
    let snapshot = client.settings().unwrap();
    let mut profiles = snapshot.idle;
    let mut copy = profiles.profiles[0].clone();
    copy.name = "长时间编译".into();
    copy.battery.lock_after_seconds = 765;
    copy.plugged_in.lock_after_seconds = 765;
    profiles.profiles.push(copy);
    client
        .apply_settings(
            Some(snapshot.revision),
            tessera_protocol::SettingsAction::SetIdle {
                settings: profiles.clone(),
            },
        )
        .unwrap();
    driver
        .run_cli(&["system", "power-profile", "长时间编译"])
        .unwrap();
    assert_eq!(status()["policy"]["lock_after_seconds"], 765);
    assert_eq!(
        client.settings().unwrap().idle,
        profiles,
        "session choice must not rewrite the login profile"
    );
    driver.quit().unwrap();
}

#[test]
fn first_party_settings_app_launches_renders_and_closes_in_compositor() {
    use tessera_desktop::app::settings_app;

    let config = DriverConfig {
        output_spec: "1280x720@60".to_owned(),
        ..DriverConfig::default()
    };
    let mut driver = DesktopDriver::spawn(config).expect("spawn real tessera compositor");

    let empty_img = driver
        .capture_output_image()
        .expect("capture baseline empty desktop");

    // Launch the project's own first-party Settings GUI application directly on
    // the `appearance` route — zero external Qt/GTK/browser dependencies.
    let mut settings_proc = driver
        .spawn_first_party(settings_app::EXECUTABLE, &["appearance"])
        .expect("spawn first-party tessera-settings binary");

    let win = match driver.wait_for_window(Duration::from_secs(10), |w| {
        w.app_id.as_deref() == Some(settings_app::APP_ID)
    }) {
        Ok(win) => win,
        Err(err) => {
            let stderr = settings_proc.kill_and_read_stderr();
            panic!(
                "tessera-settings did not map ({err}):\n--- settings stderr ---\n{stderr}\n--- compositor log ---\n{}",
                driver.compositor_log()
            );
        }
    };

    let target_rect = Rect::new(120, 60, 960, 600);
    driver
        .move_resize(win.id, target_rect)
        .expect("reposition tessera-settings window");
    driver.focus(win.id).expect("focus tessera-settings window");
    driver
        .wait_for_window(Duration::from_secs(4), |w| {
            w.id == win.id && w.position == target_rect.origin && w.size == target_rect.size
        })
        .expect("compositor did not apply requested geometry to tessera-settings");

    // Verify tessera-settings genuinely rendered visible UI pixels for the
    // `appearance` page inside its window bounds compared to the empty desktop.
    let appearance_img = driver
        .wait_for(
            Duration::from_secs(6),
            "rendered tessera-settings appearance page",
            |d| {
                let img = d.capture_output_image()?;
                let changed = count_diff_pixels(d, &empty_img, &img, (160, 100, 1040, 620), 20);
                Ok((changed >= 100).then_some(img))
            },
        )
        .expect("tessera-settings window did not render visible pixels onto compositor output");

    // Exercise real single-instance deep-link hand-off: invoking a second
    // `tessera-settings display` must forward the route over `tessera-settings.sock`,
    // exit cleanly without opening a second window, and visibly re-render the
    // live window from the Appearance page to the Display page.
    let mut forward_proc = driver
        .spawn_first_party(settings_app::EXECUTABLE, &["display"])
        .expect("spawn single-instance tessera-settings display forwarder");
    let forward_status = forward_proc
        .wait_exit(Duration::from_secs(5))
        .expect("tessera-settings display hand-off did not exit");
    assert!(
        forward_status.success(),
        "tessera-settings display hand-off failed: {forward_status}"
    );
    let settings_windows: Vec<_> = driver
        .all_windows()
        .expect("query windows after route hand-off")
        .into_iter()
        .filter(|w| w.app_id.as_deref() == Some(settings_app::APP_ID))
        .collect();
    assert_eq!(
        settings_windows.len(),
        1,
        "single-instance deep-link must reuse the existing Settings window"
    );

    let route_diff = driver
        .wait_for(
            Duration::from_secs(6),
            "visual page transition from appearance to display",
            |d| {
                let img = d.capture_output_image()?;
                let changed =
                    count_diff_pixels(d, &appearance_img, &img, (160, 100, 1040, 620), 20);
                Ok((changed >= 40).then_some(changed))
            },
        )
        .expect("tessera-settings did not visibly switch from appearance to display page");
    assert!(route_diff >= 40);

    // Exercise the real `tessera` CLI binary against this isolated session and
    // assert structured JSON fields (never substring matching).
    let cli_displays = driver
        .run_cli_json(&["display"])
        .expect("tessera --json display failed");
    let display_list = cli_displays
        .as_array()
        .or_else(|| cli_displays.get("outputs").and_then(|v| v.as_array()))
        .unwrap_or_else(|| panic!("unexpected CLI display JSON shape: {cli_displays}"));
    assert!(
        display_list
            .iter()
            .any(|o| o["connector"].as_str() == Some(driver.primary_connector())),
        "CLI display JSON missing primary connector {}: {cli_displays}",
        driver.primary_connector()
    );

    let cli_windows = driver
        .run_cli_json(&["window"])
        .expect("tessera --json window failed");
    let window_list = cli_windows
        .as_array()
        .or_else(|| cli_windows.get("windows").and_then(|v| v.as_array()))
        .unwrap_or_else(|| panic!("unexpected CLI window JSON shape: {cli_windows}"));
    assert!(
        window_list.iter().any(|w| {
            w["id"].as_u64() == Some(win.id.0) && w["app_id"].as_str() == Some(settings_app::APP_ID)
        }),
        "CLI window JSON missing live tessera-settings (id={}): {cli_windows}",
        win.id.0
    );

    // Deliver a real synthetic pointer click into the mapped Settings UI and
    // verify the client stays mapped and responsive, and that supervised
    // `tessera-shell` started cleanly in the headless session.
    driver
        .click_output(360, 220)
        .expect("click inside tessera-settings");
    assert!(
        driver
            .all_windows()
            .expect("query windows after settings click")
            .iter()
            .any(|w| w.id == win.id),
        "tessera-settings unexpectedly closed after synthetic click"
    );
    let comp_log = driver.compositor_log();
    assert!(
        comp_log.contains("started tessera-shell"),
        "supervised tessera-shell did not start in headless session:\n{comp_log}"
    );
    assert!(
        !comp_log.contains("killing tessera-shell"),
        "supervised tessera-shell died during session:\n{comp_log}"
    );

    // Close via IPC and confirm both compositor unmapping and clean app exit.
    driver
        .close(win.id)
        .expect("close tessera-settings via IPC");
    driver
        .wait_for_window_gone(win.id, Duration::from_secs(5))
        .expect("tessera-settings window did not close");

    let (status, settings_stderr) = settings_proc
        .wait_exit_with_stderr(Duration::from_secs(5))
        .expect("tessera-settings process did not exit after close");
    assert!(
        status.success(),
        "tessera-settings exited abnormally ({status}):\n{settings_stderr}"
    );
    for forbidden in [
        "PermissionDenied",
        "privilege refusal",
        " ERROR ",
        "settings: ",
    ] {
        assert!(
            !settings_stderr.contains(forbidden),
            "tessera-settings logged unexpected `{forbidden}` (IPC auth/runtime issue):\n{settings_stderr}"
        );
    }

    driver.quit().expect("compositor clean shutdown");
}

#[test]
fn headless_multi_output_virtual_topology_resize_and_input_routing() {
    let config = DriverConfig {
        backend: AutomationBackend::Headless,
        output_spec: "1280x720@60@1.0".to_owned(),
        pace: Duration::ZERO,
    };
    let mut driver = DesktopDriver::spawn(config).expect("spawn headless compositor");

    // 1. Dynamically hotplug a second virtual extend output at mixed 2.0 HiDPI scale.
    let created = driver
        .create_virtual_output(VirtualOutputSpec {
            connector: Some("VIRTUAL-ext-1".to_owned()),
            mode: OutputMode {
                width: 1920,
                height: 1080,
                refresh_mhz: 120_000,
            },
            scale: Scale(2.0),
            logical_origin: Some(Point { x: 1280, y: 0 }),
            persistent: false,
        })
        .expect("create secondary virtual output");
    assert_eq!(created.connector, "VIRTUAL-ext-1");
    let created_geo = created.geometry.expect("created virtual output geometry");
    assert_eq!(created_geo.mode.width, 1920);
    assert_eq!(created_geo.mode.height, 1080);
    assert_eq!(created_geo.logical_origin, Point { x: 1280, y: 0 });
    assert!((created_geo.scale.as_f32() - 2.0).abs() < f32::EPSILON);

    let outputs = driver.outputs().expect("query multi-output topology");
    assert_eq!(outputs.len(), 2, "expected 2 live outputs: {outputs:?}");
    assert!(outputs.iter().any(|o| o.connector == "VIRTUAL-headless"));
    assert!(outputs.iter().any(|o| o.connector == "VIRTUAL-ext-1"));

    // 2. Dynamically resize and rescale the secondary output in-place.
    let resized = driver
        .resize_virtual_output(
            "VIRTUAL-ext-1",
            OutputMode {
                width: 1600,
                height: 900,
                refresh_mhz: 60_000,
            },
            Some(Scale(1.0)),
            Some(Point { x: 1280, y: 0 }),
        )
        .expect("resize secondary virtual output");
    let resized_geo = resized.geometry.expect("resized virtual output geometry");
    assert_eq!(resized_geo.mode.width, 1600);
    assert_eq!(resized_geo.mode.height, 900);
    assert!((resized_geo.scale.as_f32() - 1.0).abs() < f32::EPSILON);

    // 3. Map a real Wayland client, place it on the secondary virtual output,
    //    and inject a targeted pointer click in `VIRTUAL-ext-1`'s local coordinates.
    let app = InteractiveWaylandApp::spawn(driver.runtime_dir(), driver.wayland_display());
    let win = driver
        .wait_for_window(Duration::from_secs(6), |w| {
            w.app_id.as_deref() == Some("org.tessera.AutomationApp")
        })
        .expect("Wayland app did not map");
    let secondary_rect = Rect::new(1360, 80, 320, 240);
    driver
        .move_resize(win.id, secondary_rect)
        .expect("move window onto secondary output");
    driver
        .focus(win.id)
        .expect("focus window on secondary output");
    driver
        .wait_for_window(Duration::from_secs(3), |w| {
            w.id == win.id && w.position == secondary_rect.origin && w.size == secondary_rect.size
        })
        .expect("compositor did not place window on secondary output");

    // Stream real GPU-rendered frames directly off `VIRTUAL-ext-1` via the
    // production portal SHM stream: verify blue RGB(30, 120, 220) before click,
    // then green RGB(40, 210, 80) after the routed click on `VIRTUAL-ext-1`.
    driver
        .wait_for(
            Duration::from_secs(4),
            "blue window pixels streamed from VIRTUAL-ext-1",
            |d| {
                let img = d.capture_connector_frame("VIRTUAL-ext-1")?;
                assert_eq!(img.dimensions(), (1600, 900));
                let px = img.get_pixel(240, 200);
                Ok(rgb_near(px, [30, 120, 220], 3).then_some(px))
            },
        )
        .expect("window on secondary virtual output did not render initial blue pixels");

    // Window spans local x=80..400, y=80..320 on `VIRTUAL-ext-1` (origin 1280, 0).
    driver
        .click_on("VIRTUAL-ext-1", 240, 200)
        .expect("inject click on secondary virtual output");
    driver
        .wait_for_window(Duration::from_secs(5), |w| {
            w.id == win.id && w.title.as_deref() == Some("Automation App [clicks=1, keys=0]")
        })
        .expect("Wayland client on secondary virtual output did not receive routed click");
    driver
        .inject_input_on(
            "VIRTUAL-ext-1",
            vec![
                tessera_primitives::input::SyntheticInputAction::PointerMove {
                    position: Point { x: 10, y: 10 },
                },
            ],
        )
        .expect("move cursor clear of sample point on VIRTUAL-ext-1");
    driver
        .wait_for(
            Duration::from_secs(4),
            "green window pixels streamed from VIRTUAL-ext-1 after click",
            |d| {
                let img = d.capture_connector_frame("VIRTUAL-ext-1")?;
                let px = img.get_pixel(240, 200);
                Ok(rgb_near(px, [40, 210, 80], 3).then_some(px))
            },
        )
        .expect("window on secondary virtual output did not repaint green after routed click");

    // 4. Destroy the secondary virtual output and confirm clean topology collapse.
    let destroyed = driver
        .destroy_virtual_output("VIRTUAL-ext-1")
        .expect("destroy secondary virtual output");
    assert_eq!(destroyed, "VIRTUAL-ext-1");
    let remaining = driver.outputs().expect("query remaining outputs");
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].connector, "VIRTUAL-headless");
    assert!(
        driver
            .all_windows()
            .expect("query windows after output removal")
            .iter()
            .any(|w| w.id == win.id),
        "window must survive secondary output unplug"
    );

    driver.close(win.id).expect("close window");
    driver
        .wait_for_window_gone(win.id, Duration::from_secs(4))
        .expect("window did not close");
    app.stop();
    driver.quit().expect("clean shutdown");
}

fn open_vista_at(positions: &[(i32, i32)]) -> (DesktopDriver, Vec<InteractiveWaylandApp>) {
    vista_session(positions, "1200x800@60")
}

fn vista_session(
    positions: &[(i32, i32)],
    output: &str,
) -> (DesktopDriver, Vec<InteractiveWaylandApp>) {
    let desktop = DesktopDriver::spawn(DriverConfig {
        output_spec: output.to_owned(),
        ..DriverConfig::default()
    })
    .unwrap();
    populate_vista(desktop, positions)
}

fn populate_vista(
    mut desktop: DesktopDriver,
    positions: &[(i32, i32)],
) -> (DesktopDriver, Vec<InteractiveWaylandApp>) {
    let timeout = Duration::from_secs(6);
    let clients: Vec<_> = (0..positions.len())
        .map(|_| InteractiveWaylandApp::spawn(desktop.runtime_dir(), desktop.wayland_display()))
        .collect();
    place_vista_clients(
        &mut desktop,
        positions,
        "org.tessera.AutomationApp",
        timeout,
    );
    desktop.move_pointer(10, 10).unwrap();
    desktop.toggle_vista().unwrap();
    (desktop, clients)
}

#[test]
fn vista_preserves_staggered_client_centers() {
    check_staggered_centers("1200x800@60");
}

#[test]
fn fractional_vista_preserves_staggered_client_centers() {
    check_staggered_centers("1800x1200@60@1.5");
}

fn check_staggered_centers(output: &str) {
    let (mut desktop, _clients) = vista_session(&[(10, 380), (440, 30), (860, 280)], output);
    desktop
        .wait_for(Duration::from_secs(6), "three staggered previews", |d| {
            let image = d.capture_output_image()?;
            let blue = |x, y| rgb_near(d.sample_logical_pixel(&image, x, y), [30, 120, 220], 3);
            Ok((blue(220, 540)
                // Sample just inside and outside the final projected edges.
                && blue(600, 385)
                && !blue(600, 144)
                && blue(376, 510)
                && !blue(215, 640)
                && blue(974, 435)
                && !blue(220, 270)
                && !blue(600, 540)
                && !blue(974, 270))
            .then_some(()))
        })
        .unwrap();
}

#[test]
fn vista_keeps_the_survivor_then_reacts_to_placement_only_changes() {
    let (mut desktop, _clients) = open_vista_at(&[(440, 280); 2]);
    let timeout = Duration::from_secs(6);
    let mut ids: Vec<_> = desktop
        .windows()
        .unwrap()
        .into_iter()
        .map(|w| w.id)
        .collect();
    ids.sort_by_key(|id| id.0);
    let sample = |d: &mut DesktopDriver| -> std::io::Result<[bool; 3]> {
        let image = d.capture_output_image()?;
        Ok([300, 600, 900]
            .map(|x| rgb_near(d.sample_logical_pixel(&image, x, 445), [30, 120, 220], 3)))
    };
    desktop
        .wait_for(timeout, "two separated previews", |d| {
            Ok((sample(d)? == [true, false, true]).then_some(()))
        })
        .unwrap();
    desktop.close(ids[1]).unwrap();
    desktop.wait_for_window_gone(ids[1], timeout).unwrap();
    desktop
        .wait_for(timeout, "left preview retains its slot", |d| {
            Ok((sample(d)? == [true, false, false]).then_some(()))
        })
        .unwrap();
    // A move changes placement but neither identity nor membership. It must
    // invalidate the retained vista and reclaim the vacant slot.
    desktop
        .move_resize(ids[0], Rect::new(760, 280, 320, 240))
        .unwrap();
    desktop
        .wait_for(timeout, "one centered preview", |d| {
            Ok((sample(d)? == [false, true, false]).then_some(()))
        })
        .unwrap();
}

#[test]
fn nested_vista_caption_click_focuses_the_rendered_client() {
    // InjectOutputInput targets clients. Use the parent to deliver a complete
    // wl_pointer click to the child's chrome between frames.
    let mut host = DesktopDriver::spawn(DriverConfig {
        backend: AutomationBackend::Headless,
        output_spec: "1600x1000@60".into(),
        ..DriverConfig::default()
    })
    .unwrap();
    let mut desktop = host.spawn_nested().unwrap();
    let timeout = Duration::from_secs(6);
    let outer = host
        .wait_for_window(timeout, |w| {
            w.app_id.as_deref() == Some("tessera") && w.transition.is_none()
        })
        .unwrap();
    let (cx, cy) = (outer.size.w / 2, outer.size.h / 2);
    let mut clients = Vec::new();
    let mut ids = Vec::new();
    for _ in 0..2 {
        clients.push(InteractiveWaylandApp::spawn(
            desktop.runtime_dir(),
            desktop.wayland_display(),
        ));
        let win = desktop
            .wait_for_window(timeout, |w| {
                w.app_id.as_deref() == Some("org.tessera.AutomationApp") && !ids.contains(&w.id)
            })
            .unwrap();
        desktop
            .move_resize(win.id, Rect::new(cx - 160, cy - 120, 320, 240))
            .unwrap();
        ids.push(win.id);
    }
    desktop.focus(ids[1]).unwrap();
    desktop
        .wait_for_window(timeout, |w| w.id == ids[1] && w.state.activated)
        .unwrap();
    desktop.toggle_vista().unwrap();
    // Coincident clients separate symmetrically around the center.
    let rail_h = tessera_shell_compositor::layout::vista::rail_height(Rect::new(
        0,
        0,
        outer.size.w,
        outer.size.h,
    ));
    let x = outer.position.x + cx - 178;
    let bottom = outer.position.y + cy + rail_h / 2 + 105;
    host.wait_for(timeout, "presented left preview and caption gap", |d| {
        let image = d.capture_output_image()?;
        let blue = |y| rgb_near(d.sample_logical_pixel(&image, x, y), [30, 120, 220], 3);
        Ok((blue(bottom - 2) && !blue(bottom + 2)).then_some(()))
    })
    .unwrap();
    host.click_output(x, bottom + 20).unwrap();
    desktop
        .wait_for_window(timeout, |w| w.id == ids[0] && w.state.activated)
        .expect("caption click should activate the left client");
}

#[test]
fn vista_exposes_six_occluded_clients_in_two_rows() {
    let (mut desktop, _clients) = open_vista_at(&[(440, 280); 6]);
    let timeout = Duration::from_secs(6);
    desktop
        .wait_for(timeout, "two rows of three unobscured blue previews", |d| {
            let image = d.capture_output_image()?;
            let blue = |x, y| rgb_near(d.sample_logical_pixel(&image, x, y), [30, 120, 220], 3);
            let aligned = [284, 590].iter().all(|&y| {
                [244, 600, 956].iter().all(|&x| blue(x, y)) && !blue(422, y) && !blue(778, y)
            });
            // The same six coincident windows occupy one footprint in the
            // workspace tile (471,12,120,80), while all six are selectable below.
            let rail = blue(531, 52)
                && !blue(493, 52)
                && !blue(569, 52)
                && !blue(531, 35)
                && !blue(531, 68);
            Ok((aligned && rail).then_some(()))
        })
        .unwrap();
}

#[test]
fn vista_rail_tracks_raised_windows_and_minimization() {
    check_rail_stack("1200x800@60");
}

#[test]
fn fractional_vista_rail_tracks_raised_windows_and_minimization() {
    check_rail_stack("1800x1200@60@1.5");
}

fn check_rail_stack(output: &str) {
    let mut desktop = DesktopDriver::spawn(DriverConfig {
        output_spec: output.to_owned(),
        ..DriverConfig::default()
    })
    .unwrap();
    let timeout = Duration::from_secs(6);
    let mut apps = Vec::new();
    let mut ids = Vec::new();
    for x in [300, 460] {
        apps.push(InteractiveWaylandApp::spawn(
            desktop.runtime_dir(),
            desktop.wayland_display(),
        ));
        let win = desktop
            .wait_for_window(timeout, |w| {
                w.app_id.as_deref() == Some("org.tessera.AutomationApp") && !ids.contains(&w.id)
            })
            .unwrap();
        let rect = Rect::new(x, 280, 320, 240);
        desktop.move_resize(win.id, rect).unwrap();
        desktop
            .wait_for_window(timeout, |w| {
                w.id == win.id && w.position == rect.origin && w.size == rect.size
            })
            .unwrap();
        ids.push(win.id);
    }
    // Raise the older client and turn it green without changing membership.
    desktop.click_output(350, 400).unwrap();
    desktop
        .wait_for_window(timeout, |w| {
            w.id == ids[0]
                && w.state.activated
                && w.title.as_deref().is_some_and(|t| t.contains("clicks=1"))
        })
        .unwrap();
    desktop.move_pointer(10, 10).unwrap();
    desktop.toggle_vista().unwrap();
    let green = [40, 210, 80];
    let blue = [30, 120, 220];
    desktop
        .wait_for(timeout, "raised client covers the overlap", |d| {
            let img = d.capture_output_image()?;
            let at = |x| d.sample_logical_pixel(&img, x, 47);
            Ok((rgb_near(at(509), green, 3)
                && rgb_near(at(525), green, 3)
                && rgb_near(at(541), blue, 3)
                && !rgb_near(at(560), blue, 3))
            .then_some(()))
        })
        .unwrap();
    desktop.minimize(ids[0]).unwrap();
    desktop
        .wait_for(timeout, "minimized client leaves the rail", |d| {
            let img = d.capture_output_image()?;
            let at = |x| d.sample_logical_pixel(&img, x, 47);
            Ok((!rgb_near(at(509), green, 3)
                && rgb_near(at(525), blue, 3)
                && rgb_near(at(541), blue, 3))
            .then_some(()))
        })
        .unwrap();
    // Moving the blue window creates a trailing empty workspace. The
    // inactive second workspace must retain its own live, positioned tree
    // beneath the dark unfocused scrim and centered white workspace index.
    let other = desktop.workspaces().unwrap().outputs[0].workspaces[1].id;
    desktop.move_to_workspace(ids[1], other).unwrap();
    let is_dimmed_blue = |[r, g, b, _]: [u8; 4]| {
        b > 100 && b < 200 && g > 50 && g < 110 && r < 45 && b > g + 30 && g > r + 20
    };
    desktop
        .wait_for(timeout, "inactive workspace owns the blue window", |d| {
            let img = d.capture_output_image()?;
            let at = |x| d.sample_logical_pixel(&img, x, 52);
            let has_index_glyph = (594..=606).any(|x| {
                (44..=60).any(|y| {
                    let [r, g, b, _] = d.sample_logical_pixel(&img, x, y);
                    r > 180 && g > 180 && b > 180
                })
            });
            Ok((is_dimmed_blue(at(590))
                && is_dimmed_blue(at(614))
                && !rgb_near(at(590), blue, 5)
                && !is_dimmed_blue(at(474))
                && !is_dimmed_blue(at(750))
                && has_index_glyph)
                .then_some(()))
        })
        .unwrap();
}

/// Use a release-fast compositor. Keep hardware-dependent timing out of CI.
fn place_vista_clients(
    desktop: &mut DesktopDriver,
    positions: &[(i32, i32)],
    app_id: &str,
    timeout: Duration,
) {
    let ids = desktop
        .wait_for(timeout, "mapped vista clients", |d| {
            let ids: Vec<_> = d
                .windows()?
                .into_iter()
                .filter(|w| w.app_id.as_deref() == Some(app_id))
                .map(|w| w.id)
                .collect();
            Ok((ids.len() == positions.len()).then_some(ids))
        })
        .unwrap();
    for (id, &(x, y)) in ids.into_iter().zip(positions) {
        // A command acknowledgement only queues the move. Wait for the
        // published placement before issuing another or starting the profile.
        let rect = Rect::new(x, y, 320, 240);
        desktop.move_resize(id, rect).unwrap();
        desktop
            .wait_for_window(timeout, |w| {
                w.id == id && w.position == rect.origin && w.size == rect.size
            })
            .unwrap();
    }
}

mod vista_profile;

/// A headless surface can allocate an exportable destination even though
/// the host never retains the presented source. Request the Portal's
/// preferred transport and check actual delivery, including its memfd.
#[test]
fn headless_monitor_dmabuf_preference_delivers_a_readable_frame() {
    use tessera_ipc::codec::{read_msg, write_msg};
    use tessera_protocol::{ConnectionCapabilities, Request, Response, StreamTarget};
    let driver = DesktopDriver::spawn(DriverConfig {
        backend: AutomationBackend::Headless,
        output_spec: "640x480@60".to_owned(),
        pace: Duration::ZERO,
    })
    .unwrap();
    let mut stream = std::os::unix::net::UnixStream::connect(driver.ipc_socket()).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    write_msg(
        &mut stream,
        &Request::Hello {
            version: tessera_protocol::PROTOCOL_VERSION,
            caps: ConnectionCapabilities {
                control: true,
                ..ConnectionCapabilities::QUERY
            },
            scope: Some(tessera_protocol::LOCAL_PORTAL_SCOPE.into()),
            lease: Some(tessera_protocol::LeaseRequest { ttl_ms: 60_000 }),
            agent: None,
            delegated_subject: None,
        },
    )
    .unwrap();
    assert!(matches!(
        read_msg(&mut stream).unwrap(),
        Response::Hello { .. }
    ));
    write_msg(
        &mut stream,
        &Request::StreamOutputStart {
            max_fps: Some(30),
            target: StreamTarget::Output { output: None },
            dmabuf: Some(true),
            cursor: None,
        },
    )
    .unwrap();
    let Response::StreamOutputStarted {
        slots: None,
        stream_id,
        ..
    } = read_msg(&mut stream).unwrap()
    else {
        panic!("monitor capture must negotiate SHM without an exportable presented frame");
    };
    let IpcEvent::StreamFrame {
        stream_id: owner,
        slot: None,
        byte_len,
        width,
        height,
        ..
    } = read_msg(&mut stream).unwrap()
    else {
        panic!("expected a shared-memory frame");
    };
    assert_eq!(stream_id, owner);
    assert_eq!((width, height, byte_len), (640, 480, 640 * 480 * 4));
    let pixels = tessera_ipc::blob::receive(&stream, byte_len).unwrap();
    assert!(pixels.iter().any(|&b| b != 0));
    drop(stream);
    driver.quit().expect("clean shutdown");
}
