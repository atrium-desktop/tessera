//! Full-stack three-scope MCP Computer-Use E2E suite (`window`, `workspace`,
//! and `desktop`) against the real `tessera` compositor and `tessera-mcp`
//! binaries.
//!
//! Architecture:
//! - Launches an outer `host` compositor (`AutomationBackend::from_env()`,
//!   defaulting to `headless` for CI; set `TESSERA_AUTOMATION_BACKEND=nested`
//!   and `TESSERA_AUTOMATION_PACE_MS=300` to watch visually on your desktop)
//!   and an inner `desktop` compositor via `host.spawn_nested()`.
//! - Because `host` owns the nested window, `host` delivers 100% genuine
//!   Wayland `wl_pointer` and `wl_keyboard` events into `desktop` to approve
//!   real compositor-owned pairing prompts, runtime grants, and `desktop`
//!   handoff **Allow** dialogs — with zero security bypasses.
//! - Spawns real `tessera-mcp serve` child processes driven over MCP
//!   `2026-07-28` stdio by an in-process mock vision AI client.

use std::io::{BufRead, BufReader, Write};
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tessera_image::RgbaImage;
use tessera_primitives::Rect;
use wayland_client::protocol::{
    wl_buffer, wl_compositor, wl_keyboard, wl_pointer, wl_registry, wl_seat, wl_shm, wl_shm_pool,
    wl_surface,
};
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};

use crate::common::driver::{AutomationBackend, DesktopDriver, DriverConfig};

const EVDEV_KEY_ESC: u32 = 1;
const EVDEV_KEY_ENTER: u32 = 28;
const EVDEV_KEY_A: u32 = 30;
const EVDEV_BTN_LEFT: u32 = 0x110;

// ---------------------------------------------------------------------------
// Minimal PNG decoder + Base64 decoder (for vision AI pixel lookup)
// ---------------------------------------------------------------------------

fn decode_base64(input: &str) -> Vec<u8> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let bytes: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for chunk in bytes.chunks(4) {
        if chunk.len() < 4 {
            break;
        }
        let a = val(chunk[0]).unwrap();
        let b = val(chunk[1]).unwrap();
        out.push((a << 2) | (b >> 4));
        if chunk[2] != b'=' {
            let c = val(chunk[2]).unwrap();
            out.push((b << 4) | (c >> 2));
            if chunk[3] != b'=' {
                let d = val(chunk[3]).unwrap();
                out.push((c << 6) | d);
            }
        }
    }
    out
}

fn find_green_button_center(img: &RgbaImage) -> Option<(u32, u32)> {
    let mut sum_x = 0u64;
    let mut sum_y = 0u64;
    let mut count = 0u64;
    let w = img.width();
    let h = img.height();
    let data = img.as_raw();
    for y in 0..h {
        for x in 0..w {
            let idx = ((y * w + x) * 4) as usize;
            let r = data[idx];
            let g = data[idx + 1];
            let b = data[idx + 2];
            if g > 170 && r < 80 && b < 90 {
                sum_x += u64::from(x);
                sum_y += u64::from(y);
                count += 1;
            }
        }
    }
    (count >= 100).then(|| ((sum_x / count) as u32, (sum_y / count) as u32))
}

fn find_orange_slider_center(img: &RgbaImage) -> Option<(u32, u32)> {
    let mut sum_x = 0u64;
    let mut sum_y = 0u64;
    let mut count = 0u64;
    let w = img.width();
    let h = img.height();
    let data = img.as_raw();
    for y in 0..h {
        for x in 0..w {
            let idx = ((y * w + x) * 4) as usize;
            let r = data[idx];
            let g = data[idx + 1];
            let b = data[idx + 2];
            // Warm orange handle: RGB ~(250, 145, 35)
            if r > 200 && (100..190).contains(&g) && b < 80 {
                sum_x += u64::from(x);
                sum_y += u64::from(y);
                count += 1;
            }
        }
    }
    (count >= 40).then(|| ((sum_x / count) as u32, (sum_y / count) as u32))
}

fn count_diff_pixels(
    a: &RgbaImage,
    b: &RgbaImage,
    region: (u32, u32, u32, u32),
    threshold: u8,
) -> usize {
    let (x0, y0, x1, y1) = region;
    let x1 = x1.min(a.width()).min(b.width());
    let y1 = y1.min(a.height()).min(b.height());
    let mut diff = 0usize;
    let ra = a.as_raw();
    let rb = b.as_raw();
    let wa = a.width();
    let wb = b.width();
    for y in y0..y1 {
        for x in x0..x1 {
            let ia = ((y * wa + x) * 4) as usize;
            let ib = ((y * wb + x) * 4) as usize;
            if ra[ia].abs_diff(rb[ib]) > threshold
                || ra[ia + 1].abs_diff(rb[ib + 1]) > threshold
                || ra[ia + 2].abs_diff(rb[ib + 2]) > threshold
            {
                diff += 1;
            }
        }
    }
    diff
}

// ---------------------------------------------------------------------------
// Minimal 5x7 bitmap digits (0-9) for crisp visual counter rendering in SHM
// ---------------------------------------------------------------------------

const DIGITS_5X7: [[u8; 7]; 10] = [
    [
        0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110,
    ], // 0
    [
        0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
    ], // 1
    [
        0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111,
    ], // 2
    [
        0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110,
    ], // 3
    [
        0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
    ], // 4
    [
        0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
    ], // 5
    [
        0b01110, 0b10000, 0b11110, 0b10001, 0b10001, 0b10001, 0b01110,
    ], // 6
    [
        0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
    ], // 7
    [
        0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
    ], // 8
    [
        0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100,
    ], // 9
];

fn draw_digit(
    pixels: &mut [u8],
    buf_w: u32,
    buf_h: u32,
    digit: u32,
    ox: u32,
    oy: u32,
    scale: u32,
    bgra: [u8; 4],
) {
    let glyph = DIGITS_5X7[(digit % 10) as usize];
    for (row, bits) in glyph.iter().enumerate() {
        for col in 0..5u32 {
            if (bits >> (4 - col)) & 1 != 0 {
                for dy in 0..scale {
                    for dx in 0..scale {
                        let x = ox + col * scale + dx;
                        let y = oy + (row as u32) * scale + dy;
                        if x < buf_w && y < buf_h {
                            let idx = ((y * buf_w + x) * 4) as usize;
                            pixels[idx..idx + 4].copy_from_slice(&bgra);
                        }
                    }
                }
            }
        }
    }
}

fn draw_plus(
    pixels: &mut [u8],
    buf_w: u32,
    buf_h: u32,
    cx: u32,
    cy: u32,
    arm: u32,
    thick: u32,
    bgra: [u8; 4],
) {
    for y in cy.saturating_sub(arm)..=(cy + arm).min(buf_h - 1) {
        for x in cx.saturating_sub(arm)..=(cx + arm).min(buf_w - 1) {
            if x.abs_diff(cx) <= thick || y.abs_diff(cy) <= thick {
                let idx = ((y * buf_w + x) * 4) as usize;
                pixels[idx..idx + 4].copy_from_slice(&bgra);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Real Wayland Client App:
// - Bright green [+1] button at (40..180, 36..96) that increments a visual counter
// - Large bitmap counter display at (220..360, 36..96) showing 0, 1, 2, ...
// - Draggable orange slider handle on track (40..380, 146..186), starting at x=70
// - Keyboard press indicator cells at (40..380, 224..264)
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone)]
struct RecordedEvents {
    pointer_motions: Vec<(f64, f64)>,
    pointer_buttons: Vec<(u32, u32)>,
    keyboard_keys: Vec<(u32, u32)>,
    save_clicks: u32,
    slider_x: i32,
    drag_releases: u32,
}

struct TargetAppState {
    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    wm_base: Option<xdg_wm_base::XdgWmBase>,
    seat: Option<wl_seat::WlSeat>,
    surface: Option<wl_surface::WlSurface>,
    toplevel: Option<xdg_toplevel::XdgToplevel>,
    configured: bool,
    width: u32,
    height: u32,
    paint_green_button: bool,
    dirty: bool,
    closed: bool,
    last_cursor: (f64, f64),
    dragging_slider: bool,
    slider_x: i32,
    events: Arc<Mutex<RecordedEvents>>,
    buffers: Vec<(wl_buffer::WlBuffer, wl_shm_pool::WlShmPool, OwnedFd)>,
}

impl TargetAppState {
    fn repaint(&mut self, qh: &QueueHandle<Self>) {
        let (Some(shm), Some(surface)) = (&self.shm, &self.surface) else {
            return;
        };
        let w = self.width;
        let h = self.height;
        let stride = w * 4;
        let size = (stride * h) as usize;
        let name = c"tessera-mcp-e2e-app";
        let raw_fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
        assert!(raw_fd >= 0, "memfd_create failed");
        assert_eq!(unsafe { libc::ftruncate(raw_fd, size as libc::off_t) }, 0);
        let fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };
        let (clicks, key_presses) = {
            let ev = self.events.lock().unwrap();
            let presses = ev.keyboard_keys.iter().filter(|(_, s)| *s == 1).count() as u32;
            (ev.save_clicks, presses)
        };
        let slider_x = self.slider_x.clamp(56, (w as i32 - 56).max(56)) as u32;

        let mut pixels = vec![0u8; size];
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                // XRGB8888 little-endian: [B, G, R, X]
                let bgra: [u8; 4] =
                    if self.paint_green_button && (40..180).contains(&x) && (36..96).contains(&y) {
                        // Bright green [+1] button (stays green so repeated vision clicks find it)
                        if clicks > 0 && (!(46..174).contains(&x) || !(42..90).contains(&y)) {
                            [245, 245, 245, 255] // crisp white border pulse once clicked
                        } else {
                            [30, 225, 25, 255]
                        }
                    } else if self.paint_green_button
                        && (210..380).contains(&x)
                        && (36..96).contains(&y)
                    {
                        [58, 52, 48, 255] // Counter display card
                    } else if self.paint_green_button
                        && (40..380).contains(&x)
                        && (156..176).contains(&y)
                    {
                        if x <= slider_x {
                            [235, 165, 55, 255] // Filled blue/cyan track left of handle
                        } else {
                            [74, 68, 64, 255] // Unfilled track
                        }
                    } else if self.paint_green_button
                        && (40..380).contains(&x)
                        && (224..264).contains(&y)
                    {
                        // 8 keyboard indicator cells
                        let rel = x - 40;
                        let cell = rel / 42;
                        let in_cell = (rel % 42) < 34;
                        if in_cell && cell < key_presses.min(8) {
                            [240, 195, 70, 255] // Lit cyan/sky key cell
                        } else if in_cell {
                            [64, 58, 54, 255] // Unlit key cell
                        } else {
                            [44, 38, 36, 255]
                        }
                    } else {
                        [44, 38, 36, 255]
                    };
                pixels[idx..idx + 4].copy_from_slice(&bgra);
            }
        }

        if self.paint_green_button {
            // Draw '+' glyph on the green button
            draw_plus(&mut pixels, w, h, 96, 66, 12, 2, [255, 255, 255, 255]);
            draw_digit(&mut pixels, w, h, 1, 118, 52, 4, [255, 255, 255, 255]);
            // Draw large counter value (supports 0..99)
            if clicks >= 10 {
                draw_digit(
                    &mut pixels,
                    w,
                    h,
                    clicks / 10,
                    260,
                    48,
                    5,
                    [250, 250, 250, 255],
                );
                draw_digit(
                    &mut pixels,
                    w,
                    h,
                    clicks % 10,
                    296,
                    48,
                    5,
                    [250, 250, 250, 255],
                );
            } else {
                draw_digit(&mut pixels, w, h, clicks, 282, 48, 5, [250, 250, 250, 255]);
            }
            // Draw draggable bright orange handle centered at (slider_x, 166)
            let hx0 = slider_x.saturating_sub(18);
            let hx1 = (slider_x + 18).min(w);
            for y in 144..188.min(h) {
                for x in hx0..hx1 {
                    let idx = ((y * w + x) * 4) as usize;
                    let color = if self.dragging_slider {
                        [60, 220, 255, 255] // Bright yellow-orange while dragging
                    } else {
                        [35, 145, 250, 255] // Warm orange handle
                    };
                    pixels[idx..idx + 4].copy_from_slice(&color);
                }
            }
        }

        if let Some(toplevel) = &self.toplevel {
            toplevel.set_title(format!(
                "MCP Demo [count={}, slider_x={}, keys={}]",
                clicks, slider_x, key_presses
            ));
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
            assert!(n > 0);
            written += n as usize;
        }
        let pool = shm.create_pool(fd.as_fd(), size as i32, qh, ());
        let buffer = pool.create_buffer(
            0,
            w as i32,
            h as i32,
            stride as i32,
            wl_shm::Format::Xrgb8888,
            qh,
            (),
        );
        surface.attach(Some(&buffer), 0, 0);
        surface.damage_buffer(0, 0, w as i32, h as i32);
        surface.commit();
        self.buffers.push((buffer, pool, fd));
        if self.buffers.len() > 2 {
            let (old_buf, old_pool, _fd) = self.buffers.remove(0);
            old_buf.destroy();
            old_pool.destroy();
        }
        self.dirty = false;
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for TargetAppState {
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
                "wl_seat" if state.seat.is_none() => {
                    let seat: wl_seat::WlSeat = registry.bind(name, version.min(5), qh, ());
                    seat.get_pointer(qh, ());
                    seat.get_keyboard(qh, ());
                    state.seat = Some(seat);
                }
                _ => {}
            }
        }
    }
}

macro_rules! ignore_dispatch {
    ($($ty:ty),*) => {
        $(
            impl Dispatch<$ty, ()> for TargetAppState {
                fn event(
                    _: &mut Self,
                    _: &$ty,
                    _: <$ty as wayland_client::Proxy>::Event,
                    _: &(),
                    _: &Connection,
                    _: &QueueHandle<Self>,
                ) {}
            }
        )*
    };
}

ignore_dispatch!(
    wl_compositor::WlCompositor,
    wl_shm::WlShm,
    wl_shm_pool::WlShmPool,
    wl_buffer::WlBuffer,
    wl_surface::WlSurface,
    wl_seat::WlSeat
);

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for TargetAppState {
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

impl Dispatch<xdg_surface::XdgSurface, ()> for TargetAppState {
    fn event(
        state: &mut Self,
        xdg_surf: &xdg_surface::XdgSurface,
        event: xdg_surface::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            xdg_surf.ack_configure(serial);
            state.configured = true;
            state.repaint(qh);
        }
    }
}

impl Dispatch<xdg_toplevel::XdgToplevel, ()> for TargetAppState {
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
            xdg_toplevel::Event::Close => {
                state.closed = true;
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for TargetAppState {
    fn event(
        state: &mut Self,
        _: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let mut ev = state.events.lock().unwrap();
        match event {
            wl_pointer::Event::Enter {
                surface_x,
                surface_y,
                ..
            }
            | wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => {
                state.last_cursor = (surface_x, surface_y);
                ev.pointer_motions.push((surface_x, surface_y));
                if state.dragging_slider {
                    let next_x =
                        (surface_x.round() as i32).clamp(56, (state.width as i32 - 56).max(56));
                    if next_x != state.slider_x {
                        state.slider_x = next_x;
                        ev.slider_x = next_x;
                        state.dirty = true;
                    }
                }
            }
            wl_pointer::Event::Button {
                button,
                state: btn_state,
                ..
            } => {
                let raw = match btn_state {
                    WEnum::Value(wl_pointer::ButtonState::Pressed) => 1,
                    WEnum::Value(wl_pointer::ButtonState::Released) => 0,
                    WEnum::Unknown(v) => v,
                    _ => 0,
                };
                ev.pointer_buttons.push((button, raw));
                if button == EVDEV_BTN_LEFT && state.paint_green_button {
                    if raw == 1
                        && (state.last_cursor.0 - state.slider_x as f64).abs() <= 24.0
                        && (140.0..192.0).contains(&state.last_cursor.1)
                    {
                        state.dragging_slider = true;
                        state.dirty = true;
                    } else if raw == 0 {
                        if state.dragging_slider {
                            state.dragging_slider = false;
                            ev.drag_releases += 1;
                            state.dirty = true;
                        } else if (40.0..180.0).contains(&state.last_cursor.0)
                            && (36.0..96.0).contains(&state.last_cursor.1)
                        {
                            ev.save_clicks += 1;
                            state.dirty = true;
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for TargetAppState {
    fn event(
        state: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_keyboard::Event::Key {
            key,
            state: key_state,
            ..
        } = event
        {
            let raw = match key_state {
                WEnum::Value(wl_keyboard::KeyState::Pressed) => 1,
                WEnum::Value(wl_keyboard::KeyState::Released) => 0,
                WEnum::Unknown(v) => v,
                _ => 0,
            };
            state.events.lock().unwrap().keyboard_keys.push((key, raw));
            if raw == 1 && state.paint_green_button {
                state.dirty = true;
            }
        }
    }
}

struct TargetWaylandApp {
    events: Arc<Mutex<RecordedEvents>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl TargetWaylandApp {
    fn spawn(
        runtime_dir: &Path,
        wayland_display: &str,
        app_id: &'static str,
        title: &'static str,
        paint_green_button: bool,
    ) -> Self {
        let socket_path = runtime_dir.join(wayland_display);
        let events = Arc::new(Mutex::new(RecordedEvents::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let ev_clone = Arc::clone(&events);
        let stop_clone = Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            let stream = std::os::unix::net::UnixStream::connect(&socket_path)
                .expect("connect target app to nested compositor");
            let conn = Connection::from_socket(stream).expect("Connection::from_socket");
            let mut queue = conn.new_event_queue::<TargetAppState>();
            let qh = queue.handle();
            let _registry = conn.display().get_registry(&qh, ());

            let mut state = TargetAppState {
                compositor: None,
                shm: None,
                wm_base: None,
                seat: None,
                surface: None,
                toplevel: None,
                configured: false,
                width: 420,
                height: 300,
                paint_green_button,
                dirty: false,
                closed: false,
                last_cursor: (0.0, 0.0),
                dragging_slider: false,
                slider_x: 76,
                events: ev_clone,
                buffers: Vec::new(),
            };
            queue.roundtrip(&mut state).expect("roundtrip globals");
            let comp = state.compositor.as_ref().expect("wl_compositor").clone();
            let wm = state.wm_base.as_ref().expect("xdg_wm_base").clone();
            let surf = comp.create_surface(&qh, ());
            let xdg_surf = wm.get_xdg_surface(&surf, &qh, ());
            let toplevel = xdg_surf.get_toplevel(&qh, ());
            toplevel.set_app_id(app_id.into());
            toplevel.set_title(title.into());
            surf.commit();
            state.surface = Some(surf);
            state.toplevel = Some(toplevel);
            queue.roundtrip(&mut state).expect("roundtrip configure");
            let _ = conn.flush();

            while !stop_clone.load(Ordering::Relaxed) && !state.closed {
                if state.dirty && state.configured {
                    state.repaint(&qh);
                    let _ = conn.flush();
                }
                let _ = queue.dispatch_pending(&mut state);
                let _ = conn.flush();
                if let Some(guard) = conn.prepare_read() {
                    let fd = guard.connection_fd().as_raw_fd();
                    let mut pfd = libc::pollfd {
                        fd,
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    if unsafe { libc::poll(&mut pfd, 1, 10) } > 0 {
                        let _ = guard.read();
                    } else {
                        drop(guard);
                    }
                }
                let _ = queue.dispatch_pending(&mut state);
            }
        });
        Self {
            events,
            stop,
            handle: Some(handle),
        }
    }

    fn snapshot(&self) -> RecordedEvents {
        self.events.lock().unwrap().clone()
    }
}

impl Drop for TargetWaylandApp {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

// ---------------------------------------------------------------------------
// Mock Vision AI Client talking to real `tessera-mcp serve` over stdio
// ---------------------------------------------------------------------------

/// Asynchronous MCP stdio client so the main test thread can drive compositor
/// consent prompts via `host` while a `tools/list` or `tools/call` is parked.
struct AsyncMcpClient {
    child: Child,
    rx: mpsc::Receiver<Value>,
    reader: Option<JoinHandle<()>>,
    next_id: u64,
}

impl AsyncMcpClient {
    fn spawn(
        socket: &Path,
        runtime_dir: &Path,
        data_dir: &Path,
        mode: &str,
        instance_id: &str,
        label: &str,
    ) -> Self {
        let mut child = Command::new(crate::common::binary("tessera-mcp"))
            .arg("serve")
            .env("TESSERA_MCP_SOCKET", socket)
            .env("XDG_RUNTIME_DIR", runtime_dir)
            .env("TESSERA_MCP_DATA_DIR", data_dir)
            .env("TESSERA_MCP_MODE", mode)
            .env("TESSERA_MCP_INSTANCE_ID", instance_id)
            .env("TESSERA_MCP_LABEL", label)
            .env("TESSERA_MCP_REVOKE_ON_EXIT", "false")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("spawn tessera-mcp serve");
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let (tx, rx) = mpsc::channel();
        let reader = std::thread::spawn(move || {
            let mut reader = stdout;
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if let Ok(val) = serde_json::from_str::<Value>(&line)
                            && tx.send(val).is_err()
                        {
                            break;
                        }
                    }
                }
            }
        });
        Self {
            child,
            rx,
            reader: Some(reader),
            next_id: 1,
        }
    }

    fn send(&mut self, method: &str, mut params: Value) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        params.as_object_mut().unwrap().insert(
            "_meta".into(),
            json!({
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientCapabilities": {}
            }),
        );
        let msg = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        });
        let stdin = self.child.stdin.as_mut().unwrap();
        writeln!(stdin, "{msg}").unwrap();
        stdin.flush().unwrap();
        id
    }

    fn send_tool(&mut self, name: &str, arguments: Value) -> u64 {
        self.send(
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
        )
    }

    fn try_recv(&self) -> Option<Value> {
        self.rx.try_recv().ok()
    }

    fn finish(mut self) {
        drop(self.child.stdin.take());
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success(), "tessera-mcp failed on EOF: {status}");
                break;
            }
            assert!(Instant::now() < deadline, "tessera-mcp did not exit on EOF");
            std::thread::sleep(Duration::from_millis(15));
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

impl Drop for AsyncMcpClient {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

fn parse_tool_json(reply: &Value) -> Value {
    assert!(reply.get("error").is_none(), "MCP JSON-RPC error: {reply}");
    let result = &reply["result"];
    assert_ne!(
        result.get("isError").and_then(Value::as_bool),
        Some(true),
        "MCP tool returned error: {result}"
    );
    if let Some(structured) = result.get("structuredContent")
        && !structured.is_null()
    {
        return structured.clone();
    }
    let text = result["content"]
        .as_array()
        .and_then(|arr| arr.iter().find(|c| c["type"] == "text"))
        .and_then(|c| c["text"].as_str())
        .expect("tool response text content");
    serde_json::from_str(text).expect("tool response JSON payload")
}

fn parse_tool_png(reply: &Value) -> RgbaImage {
    let b64 = reply["result"]["content"]
        .as_array()
        .and_then(|arr| arr.iter().find(|c| c["type"] == "image"))
        .and_then(|c| c["data"].as_str())
        .expect("MCP image attachment in tool response");
    let png = decode_base64(b64);
    tessera_image::decode_memory(&png).expect("decode MCP PNG image")
}

// ---------------------------------------------------------------------------
// Nested Host <-> Child Prompt & Input Driver
// ---------------------------------------------------------------------------

struct NestedHarness {
    host: DesktopDriver,
    desktop: DesktopDriver,
    outer_rect: Rect,
}

impl NestedHarness {
    fn spawn() -> Self {
        let mut host = DesktopDriver::spawn(DriverConfig {
            backend: AutomationBackend::from_env(),
            output_spec: "1440x900@60".into(),
            ..DriverConfig::default()
        })
        .expect("spawn outer host compositor");
        let desktop = host.spawn_nested().expect("spawn nested child compositor");
        let outer = host
            .wait_for_window(Duration::from_secs(8), |w| {
                w.app_id.as_deref() == Some("tessera") && w.transition.is_none()
            })
            .expect("nested tessera window mapped in host");
        host.focus(outer.id).expect("focus nested window");
        let outer_rect = Rect::new(
            outer.position.x,
            outer.position.y,
            outer.size.w,
            outer.size.h,
        );
        // Settle initial opening frame.
        std::thread::sleep(Duration::from_millis(150));
        Self {
            host,
            desktop,
            outer_rect,
        }
    }

    fn scale_region(&self, x0: i32, y0: i32, x1: i32, y1: i32) -> (u32, u32, u32, u32) {
        let s = self.host.primary_scale();
        (
            ((x0.max(0) as f32) * s).floor() as u32,
            ((y0.max(0) as f32) * s).floor() as u32,
            ((x1.max(0) as f32) * s).ceil() as u32,
            ((y1.max(0) as f32) * s).ceil() as u32,
        )
    }

    fn nested_region(&self) -> (u32, u32, u32, u32) {
        self.scale_region(
            self.outer_rect.origin.x,
            self.outer_rect.origin.y,
            self.outer_rect.origin.x + self.outer_rect.size.w,
            self.outer_rect.origin.y + self.outer_rect.size.h,
        )
    }

    fn center_modal_region(&self) -> (u32, u32, u32, u32) {
        let cx = self.outer_rect.origin.x + self.outer_rect.size.w / 2;
        let cy = self.outer_rect.origin.y + self.outer_rect.size.h / 2;
        self.scale_region(cx - 180, cy - 80, cx + 180, cy + 80)
    }

    fn top_privacy_region(&self) -> (u32, u32, u32, u32) {
        let cx = self.outer_rect.origin.x + self.outer_rect.size.w / 2;
        let top = self.outer_rect.origin.y;
        self.scale_region(cx - 140, top, cx + 140, top + 56)
    }

    /// Send an MCP request and wait for its reply, automatically approving any
    /// `CapabilityPrompt` or `ConfirmPickStyle::Grant` dialog via real `Enter`
    /// key events delivered from `host` into `desktop` once the modal appears.
    fn send_with_enter_approval(
        &mut self,
        ai: &mut AsyncMcpClient,
        method: &str,
        params: Value,
        label: &str,
    ) -> Value {
        let baseline = self.host.capture_output_image().unwrap();
        let expected_id = ai.send(method, params);
        let modal_region = self.center_modal_region();
        let deadline = Instant::now() + Duration::from_secs(12);
        let mut last_enter = Instant::now() - Duration::from_secs(2);
        loop {
            if let Some(reply) = ai.try_recv() {
                assert_eq!(reply["id"], expected_id, "unexpected MCP id for {label}");
                return reply;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for MCP reply ({label}); compositor log:\n{}",
                self.desktop.compositor_log()
            );
            let current = self.host.capture_output_image().unwrap();
            if count_diff_pixels(&baseline, &current, modal_region, 12) > 400
                && last_enter.elapsed() >= Duration::from_millis(1500)
            {
                self.host.press_key(EVDEV_KEY_ENTER).unwrap();
                last_enter = Instant::now();
            }
            std::thread::sleep(Duration::from_millis(40));
        }
    }

    fn call_tool_with_enter_approval(
        &mut self,
        ai: &mut AsyncMcpClient,
        name: &str,
        arguments: Value,
    ) -> Value {
        self.send_with_enter_approval(
            ai,
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
            name,
        )
    }

    /// Send `desktop_control` (`start` or `resume`), wait for
    /// `ConfirmPickStyle::Desktop` (`Allow desktop control?`), optionally
    /// verify that `Enter` does NOT bypass it, and click the real **Allow**
    /// button with a fresh press + release via `host`.
    fn call_desktop_control_with_allow_click(
        &mut self,
        ai: &mut AsyncMcpClient,
        action: &str,
        verify_enter_ignored: bool,
    ) -> Value {
        let baseline = self.host.capture_output_image().unwrap();
        let expected_id = ai.send_tool("desktop_control", json!({ "action": action }));
        let modal_region = self.center_modal_region();
        let deadline = Instant::now() + Duration::from_secs(12);

        // 1. Wait until the modal dialog is visibly rendered.
        loop {
            if let Some(reply) = ai.try_recv() {
                panic!("desktop_control returned before user clicked Allow: {reply}");
            }
            assert!(
                Instant::now() < deadline,
                "desktop_control confirmation dialog did not appear"
            );
            let current = self.host.capture_output_image().unwrap();
            if count_diff_pixels(&baseline, &current, modal_region, 12) > 400 {
                break;
            }
            std::thread::sleep(Duration::from_millis(30));
        }

        // 2. Verify ADR-0317 invariant: Enter must NOT approve desktop handoff.
        if verify_enter_ignored {
            self.host.press_key(EVDEV_KEY_ENTER).unwrap();
            std::thread::sleep(Duration::from_millis(120));
            assert!(
                ai.try_recv().is_none(),
                "Enter must never approve ConfirmPickStyle::Desktop"
            );
        }

        // 3. Compute exact Allow button center in outer host coordinates.
        // ConfirmPrompt: panel_w=460, panel_h=194 (5 body lines), pad=16, btn=96x30.
        let panel_x = self.outer_rect.origin.x + (self.outer_rect.size.w - 460) / 2;
        let panel_y = self.outer_rect.origin.y + (self.outer_rect.size.h - 194) / 2;
        let allow_x = panel_x + 460 - 16 - 48;
        let allow_y = panel_y + 194 - 16 - 15;

        // First move arms `desktop_display` on the opening layout; second step
        // delivers a fresh press + release inside the Allow button.
        self.host.move_pointer(allow_x, allow_y).unwrap();
        std::thread::sleep(Duration::from_millis(80));
        self.host.click_output(allow_x, allow_y).unwrap();

        loop {
            if let Some(reply) = ai.try_recv() {
                assert_eq!(reply["id"], expected_id);
                return reply;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for desktop_control reply after clicking Allow"
            );
            std::thread::sleep(Duration::from_millis(30));
        }
    }
}

// ---------------------------------------------------------------------------
// Test 1: Window Scope (`TESSERA_MCP_MODE=window:<id>`)
// ---------------------------------------------------------------------------

#[test]
fn mcp_window_scope_handoff_capture_act_and_isolation() {
    let mut harness = NestedHarness::spawn();
    let timeout = Duration::from_secs(6);

    let target_app = TargetWaylandApp::spawn(
        harness.desktop.runtime_dir(),
        harness.desktop.wayland_display(),
        "org.tessera.McpTarget",
        "MCP Target Editor",
        true,
    );
    let human_app = TargetWaylandApp::spawn(
        harness.desktop.runtime_dir(),
        harness.desktop.wayland_display(),
        "org.tessera.McpHuman",
        "Human Terminal",
        false,
    );

    let win_a = harness
        .desktop
        .wait_for_window(timeout, |w| {
            w.app_id.as_deref() == Some("org.tessera.McpTarget")
        })
        .expect("target window mapped");
    let win_b = harness
        .desktop
        .wait_for_window(timeout, |w| {
            w.app_id.as_deref() == Some("org.tessera.McpHuman")
        })
        .expect("human window mapped");

    harness
        .desktop
        .move_resize(win_a.id, Rect::new(80, 100, 420, 300))
        .unwrap();
    harness
        .desktop
        .move_resize(win_b.id, Rect::new(560, 100, 420, 300))
        .unwrap();
    harness.desktop.focus(win_b.id).unwrap();
    std::thread::sleep(Duration::from_millis(120));

    let mcp_data = tempfile::tempdir().unwrap();
    let mode = format!("window:{}", win_a.id.0);
    let mut ai = AsyncMcpClient::spawn(
        harness.desktop.ipc_socket(),
        harness.desktop.runtime_dir(),
        mcp_data.path(),
        &mode,
        "e2e-window-scope-1",
        "Mock Window AI",
    );

    // 1. Pair and verify strict window-scope tool catalog.
    let list_reply =
        harness.send_with_enter_approval(&mut ai, "tools/list", json!({}), "window tools/list");
    let tool_names: Vec<&str> = list_reply["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(tool_names.contains(&"interaction_domain_transfer_window"));
    assert!(tool_names.contains(&"interaction_domain_capture"));
    assert!(tool_names.contains(&"interaction_domain_act"));
    assert!(!tool_names.contains(&"desktop_control"));
    assert!(!tool_names.contains(&"apps_list"));
    assert!(!tool_names.contains(&"switch_workspace"));

    // 1.5 Negative boundary check: window:<A> scope MUST refuse transferring human window B.
    let bad_preview = harness.call_tool_with_enter_approval(
        &mut ai,
        "interaction_domain_preview_transfer",
        json!({ "window_id": win_b.id.0 }),
    );
    assert!(
        bad_preview.get("error").is_some()
            || bad_preview["result"]["isError"].as_bool() == Some(true),
        "window:<A> scope must refuse previewing out-of-scope window B: {bad_preview}"
    );

    // 2. Ensure Agent Interaction Domain, then preview + transfer ONLY window A.
    let ensured = parse_tool_json(&harness.call_tool_with_enter_approval(
        &mut ai,
        "interaction_domain_ensure",
        json!({}),
    ));
    assert!(ensured["interaction_domain_id"].as_u64().unwrap_or(0) > 0);

    let preview = parse_tool_json(&harness.call_tool_with_enter_approval(
        &mut ai,
        "interaction_domain_preview_transfer",
        json!({ "window_id": win_a.id.0 }),
    ));
    let transfer = parse_tool_json(&harness.call_tool_with_enter_approval(
        &mut ai,
        "interaction_domain_transfer_window",
        preview["transfer"].clone(),
    ));
    assert_eq!(transfer["status"], "committed");

    // 3. Observe + Capture window A; locate the bright green [Save] button.
    let _obs = parse_tool_json(&harness.call_tool_with_enter_approval(
        &mut ai,
        "interaction_domain_observe",
        json!({}),
    ));

    let cap_reply =
        harness.call_tool_with_enter_approval(&mut ai, "interaction_domain_capture", json!({}));
    let cap_json = parse_tool_json(&cap_reply);
    let cap_img = parse_tool_png(&cap_reply);
    let token = cap_json["observation_token"]
        .as_str()
        .expect("capture observation_token");
    let (btn_x, btn_y) =
        find_green_button_center(&cap_img).expect("vision AI finds bright green [+1] button");
    let (slider_x, slider_y) =
        find_orange_slider_center(&cap_img).expect("vision AI finds orange slider handle");

    let before_act_host = harness.host.capture_output_image().unwrap();

    // 4. Act: click [+1] twice (counter 0 -> 2), drag orange slider right, and press keys.
    let drag_end_x =
        (slider_x as i32 + ((cap_img.width() as i32) * 230 / 420)).min(cap_img.width() as i32 - 20);
    let drag_mid1_x = slider_x as i32 + (drag_end_x - slider_x as i32) / 3;
    let drag_mid2_x = slider_x as i32 + ((drag_end_x - slider_x as i32) * 2) / 3;
    let act_json = parse_tool_json(&harness.call_tool_with_enter_approval(
        &mut ai,
        "interaction_domain_act",
        json!({
            "observation_token": token,
            "target_window_id": win_a.id.0,
            "coordinate_space": "capture_pixel",
            "actions": [
                { "type": "pointer_move", "x": btn_x as i32, "y": btn_y as i32 },
                { "type": "click", "x": btn_x as i32, "y": btn_y as i32, "button": "left" },
                { "type": "click", "x": btn_x as i32, "y": btn_y as i32, "button": "left" },
                { "type": "pointer_move", "x": slider_x as i32, "y": slider_y as i32 },
                { "type": "pointer_button", "x": slider_x as i32, "y": slider_y as i32, "button": "left", "state": "pressed" },
                { "type": "pointer_move", "x": drag_mid1_x, "y": slider_y as i32 },
                { "type": "pointer_move", "x": drag_mid2_x, "y": slider_y as i32 },
                { "type": "pointer_move", "x": drag_end_x, "y": slider_y as i32 },
                { "type": "pointer_button", "x": drag_end_x, "y": slider_y as i32, "button": "left", "state": "released" },
                { "type": "key_press", "code": EVDEV_KEY_A },
                { "type": "key_press", "code": EVDEV_KEY_A }
            ]
        }),
    ));
    assert_eq!(
        act_json["receipt"]["actions_applied"].as_u64(),
        Some(11),
        "interaction_domain_act should apply all 11 actions: {act_json}"
    );

    // 5. Verify TargetApp counter incremented to 2, slider dragged to ~310, and keys arrived.
    let deadline = Instant::now() + Duration::from_secs(3);
    while target_app.snapshot().save_clicks < 2
        || target_app.snapshot().drag_releases == 0
        || target_app.snapshot().keyboard_keys.len() < 4
    {
        assert!(
            Instant::now() < deadline,
            "TargetApp did not receive counter clicks + slider drag + keys: {:?}",
            target_app.snapshot()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        target_app.snapshot().slider_x >= 250,
        "orange slider handle must have been dragged right: {:?}",
        target_app.snapshot()
    );
    let target_keys_after_agent = target_app.snapshot().keyboard_keys.len();
    assert!(
        human_app.snapshot().pointer_buttons.is_empty(),
        "HumanApp must not receive Agent clicks"
    );
    assert!(
        human_app.snapshot().keyboard_keys.is_empty(),
        "HumanApp must not receive Agent keys"
    );

    // Verify visual feedback appeared on the nested desktop (AgentFeedback + button repaint).
    // Poll the host compositor until the nested compositor's repainted frame lands.
    let visual_deadline = Instant::now() + Duration::from_secs(3);
    let mut act_diff = 0;
    while Instant::now() < visual_deadline {
        let after_act_host = harness.host.capture_output_image().unwrap();
        act_diff = count_diff_pixels(
            &before_act_host,
            &after_act_host,
            harness.nested_region(),
            10,
        );
        if act_diff > 200 {
            break;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    assert!(
        act_diff > 200,
        "visible desktop must reflect Agent click feedback and window update (diff={act_diff})"
    );

    // 5.5 Verify receipt lookup durability and second capture shows updated slider position
    // while remaining clean of AgentFeedback chrome (green [+1] button still clearly visible).
    let receipt_action_id = act_json["receipt"]["action_id"]
        .as_u64()
        .expect("receipt action_id");
    let receipt_lifetime = act_json["receipt"]["compositor_lifetime"]
        .as_str()
        .expect("receipt compositor_lifetime");
    let lookup = parse_tool_json(&harness.call_tool_with_enter_approval(
        &mut ai,
        "interaction_domain_lookup",
        json!({
            "action_id": receipt_action_id,
            "compositor_lifetime": receipt_lifetime
        }),
    ));
    assert_eq!(
        lookup["disposition"]["status"], "dispatched",
        "lookup must recover dispatched receipt: {lookup}"
    );

    let cap2_reply =
        harness.call_tool_with_enter_approval(&mut ai, "interaction_domain_capture", json!({}));
    let cap2_img = parse_tool_png(&cap2_reply);
    assert!(
        find_green_button_center(&cap2_img).is_some(),
        "directed capture must remain clean of AgentFeedback mask so [+1] stays readable"
    );
    let (slider2_x, _) = find_orange_slider_center(&cap2_img)
        .expect("second capture must show dragged orange slider handle");
    assert!(
        slider2_x > slider_x + 40,
        "second capture must visually reflect dragged slider ({slider_x} -> {slider2_x})"
    );

    // 6. Human types on HumanApp while Agent holds TargetApp -> strict seat isolation.
    harness.host.press_key(EVDEV_KEY_A).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while human_app.snapshot().keyboard_keys.is_empty() {
        assert!(
            Instant::now() < deadline,
            "HumanApp did not receive physical key"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        target_app.snapshot().keyboard_keys.len(),
        target_keys_after_agent,
        "TargetApp in Agent domain must not receive human physical keys"
    );

    // 7. Reset domain cleanly.
    let reset = parse_tool_json(&harness.call_tool_with_enter_approval(
        &mut ai,
        "interaction_domain_reset",
        json!({}),
    ));
    assert_eq!(reset["status"], "revoked");

    ai.finish();
    harness.desktop.assert_no_presentation_errors();
}

// ---------------------------------------------------------------------------
// Test 2: Workspace Scope (`TESSERA_MCP_MODE=workspace`)
// ---------------------------------------------------------------------------

#[test]
fn mcp_workspace_scope_virtual_output_state_and_ceiling() {
    let mut harness = NestedHarness::spawn();
    let timeout = Duration::from_secs(6);

    let human_app = TargetWaylandApp::spawn(
        harness.desktop.runtime_dir(),
        harness.desktop.wayland_display(),
        "org.tessera.WorkspaceHuman",
        "Human Primary Workspace",
        false,
    );
    let human_win = harness
        .desktop
        .wait_for_window(timeout, |w| {
            w.app_id.as_deref() == Some("org.tessera.WorkspaceHuman")
        })
        .expect("human window mapped");

    let mcp_data = tempfile::tempdir().unwrap();
    let mut ai = AsyncMcpClient::spawn(
        harness.desktop.ipc_socket(),
        harness.desktop.runtime_dir(),
        mcp_data.path(),
        "workspace",
        "e2e-workspace-scope-1",
        "Mock Workspace AI",
    );

    // 1. Pair and verify protocol-43 workspace tool catalog.
    let list_reply =
        harness.send_with_enter_approval(&mut ai, "tools/list", json!({}), "workspace tools/list");
    let tool_names: Vec<&str> = list_reply["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(tool_names.contains(&"interaction_domain_ensure"));
    assert!(tool_names.contains(&"interaction_domain_launch_app"));
    assert!(tool_names.contains(&"interaction_domain_set_state"));
    assert!(tool_names.contains(&"interaction_domain_observe"));
    assert!(tool_names.contains(&"interaction_domain_capture"));
    assert!(tool_names.contains(&"apps_list"));
    assert!(!tool_names.contains(&"desktop_control"));
    assert!(!tool_names.contains(&"focus_window"));
    assert!(!tool_names.contains(&"switch_workspace"));
    assert!(!tool_names.contains(&"interaction_domain_transfer_window"));

    // 1.5 Negative boundary check: workspace scope must reject desktop_control on invocation,
    // and apps_list must succeed.
    let bad_desktop = harness.call_tool_with_enter_approval(
        &mut ai,
        "desktop_control",
        json!({ "action": "status" }),
    );
    assert!(
        bad_desktop.get("error").is_some()
            || bad_desktop["result"]["isError"].as_bool() == Some(true),
        "workspace scope must reject desktop_control on invocation: {bad_desktop}"
    );
    let apps =
        parse_tool_json(&harness.call_tool_with_enter_approval(&mut ai, "apps_list", json!({})));
    assert!(
        apps["apps"].is_array(),
        "apps_list must return XDG application array: {apps}"
    );

    // 2. Ensure private workspace Interaction Domain.
    let ensured = parse_tool_json(&harness.call_tool_with_enter_approval(
        &mut ai,
        "interaction_domain_ensure",
        json!({}),
    ));
    let domain_id = ensured["interaction_domain_id"]
        .as_u64()
        .expect("managed interaction_domain_id");
    assert!(domain_id > 0);

    // 3. Observe private domain: must NOT include the human window.
    let obs = parse_tool_json(&harness.call_tool_with_enter_approval(
        &mut ai,
        "interaction_domain_observe",
        json!({}),
    ));
    let controlled_windows = obs["windows"].as_array().cloned().unwrap_or_default();
    assert!(
        !controlled_windows
            .iter()
            .any(|w| w["id"].as_u64() == Some(human_win.id.0)),
        "workspace scope must never observe or seize human workspace windows"
    );

    // 4. Pause -> Resume via narrow SetInteractionDomainState capability.
    let paused = parse_tool_json(&harness.call_tool_with_enter_approval(
        &mut ai,
        "interaction_domain_set_state",
        json!({ "state": "paused" }),
    ));
    assert_eq!(paused["state"], "paused");

    let resumed = parse_tool_json(&harness.call_tool_with_enter_approval(
        &mut ai,
        "interaction_domain_set_state",
        json!({ "state": "active" }),
    ));
    assert_eq!(resumed["state"], "active");

    // 5. Capture private virtual output PNG.
    let cap_reply =
        harness.call_tool_with_enter_approval(&mut ai, "interaction_domain_capture", json!({}));
    let cap_img = parse_tool_png(&cap_reply);
    assert!(cap_img.width() > 0 && cap_img.height() > 0);

    // 6. Clean reset.
    let reset = parse_tool_json(&harness.call_tool_with_enter_approval(
        &mut ai,
        "interaction_domain_reset",
        json!({}),
    ));
    assert_eq!(reset["status"], "revoked");

    drop(human_app);
    ai.finish();
    harness.desktop.assert_no_presentation_errors();
}

// ---------------------------------------------------------------------------
// Test 3: Entire Desktop Scope (`TESSERA_MCP_MODE=desktop`)
// ---------------------------------------------------------------------------

#[test]
fn mcp_desktop_scope_allow_handoff_act_pause_and_escape() {
    let mut harness = NestedHarness::spawn();
    let timeout = Duration::from_secs(6);

    let target_app = TargetWaylandApp::spawn(
        harness.desktop.runtime_dir(),
        harness.desktop.wayland_display(),
        "org.tessera.DesktopTarget",
        "Desktop Target App",
        true,
    );
    let win = harness
        .desktop
        .wait_for_window(timeout, |w| {
            w.app_id.as_deref() == Some("org.tessera.DesktopTarget")
        })
        .expect("desktop target window mapped");
    let win_rect = Rect::new(160, 140, 420, 300);
    harness.desktop.move_resize(win.id, win_rect).unwrap();
    harness.desktop.focus(win.id).unwrap();
    std::thread::sleep(Duration::from_millis(120));

    let mcp_data = tempfile::tempdir().unwrap();
    let mut ai = AsyncMcpClient::spawn(
        harness.desktop.ipc_socket(),
        harness.desktop.runtime_dir(),
        mcp_data.path(),
        "desktop",
        "e2e-desktop-scope-1",
        "Mock Desktop AI",
    );

    // 1. Pair and verify desktop tool catalog.
    let list_reply =
        harness.send_with_enter_approval(&mut ai, "tools/list", json!({}), "desktop tools/list");
    let tool_names: Vec<&str> = list_reply["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(tool_names.contains(&"desktop_control"));
    assert!(tool_names.contains(&"desktop_observe"));
    assert!(tool_names.contains(&"desktop_capture"));
    assert!(tool_names.contains(&"desktop_act"));
    assert!(tool_names.contains(&"switch_workspace"));

    // Wait for the pairing modal's dimming scrim to finish retiring before
    // capturing the clean `before_handoff` baseline.
    let settle_deadline = Instant::now() + Duration::from_secs(2);
    let mut prev_top = harness.host.capture_output_image().unwrap();
    let before_handoff = loop {
        std::thread::sleep(Duration::from_millis(80));
        let cur = harness.host.capture_output_image().unwrap();
        if count_diff_pixels(&prev_top, &cur, harness.top_privacy_region(), 4) == 0
            || Instant::now() >= settle_deadline
        {
            break cur;
        }
        prev_top = cur;
    };

    // 2. Request temporary desktop control: verify Enter is ignored, then click Allow.
    let start_json =
        parse_tool_json(&harness.call_desktop_control_with_allow_click(&mut ai, "start", true));
    assert_eq!(
        start_json["state"], "active",
        "desktop control must be active: {start_json}"
    );

    // 3. Verify `AI • Esc` privacy indicator is visibly rendered at top-center.
    let privacy_deadline = Instant::now() + Duration::from_secs(3);
    let mut privacy_diff = 0;
    while Instant::now() < privacy_deadline {
        let during_handoff = harness.host.capture_output_image().unwrap();
        privacy_diff = count_diff_pixels(
            &before_handoff,
            &during_handoff,
            harness.top_privacy_region(),
            10,
        );
        if privacy_diff > 40 {
            break;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    assert!(
        privacy_diff > 40,
        "AI • Esc privacy indicator must be visible during active desktop handoff (diff={privacy_diff})"
    );

    // 4. Observe + Capture + desktop_act click & key_press inside the green [Save] button.
    let obs = parse_tool_json(&harness.call_tool_with_enter_approval(
        &mut ai,
        "desktop_observe",
        json!({}),
    ));
    let token = obs["observation"]["observation_token"]
        .as_str()
        .expect("desktop observation_token");

    let cap_reply = harness.call_tool_with_enter_approval(&mut ai, "desktop_capture", json!({}));
    let cap_img = parse_tool_png(&cap_reply);
    assert!(cap_img.width() > 0 && cap_img.height() > 0);

    // Click [+1] twice (0 -> 2), drag orange slider across track, and press keys in desktop_global space.
    let click_x = win_rect.origin.x + 110;
    let click_y = win_rect.origin.y + 66;
    let slider_y = win_rect.origin.y + 166;
    let act_json = parse_tool_json(&harness.call_tool_with_enter_approval(
        &mut ai,
        "desktop_act",
        json!({
            "observation_token": token,
            "target_window_id": win.id.0,
            "coordinate_space": "desktop_global",
            "actions": [
                { "type": "pointer_move", "x": click_x, "y": click_y },
                { "type": "click", "x": click_x, "y": click_y, "button": "left" },
                { "type": "click", "x": click_x, "y": click_y, "button": "left" },
                { "type": "pointer_move", "x": win_rect.origin.x + 76, "y": slider_y },
                { "type": "pointer_button", "x": win_rect.origin.x + 76, "y": slider_y, "button": "left", "state": "pressed" },
                { "type": "pointer_move", "x": win_rect.origin.x + 180, "y": slider_y },
                { "type": "pointer_move", "x": win_rect.origin.x + 290, "y": slider_y },
                { "type": "pointer_button", "x": win_rect.origin.x + 290, "y": slider_y, "button": "left", "state": "released" },
                { "type": "key_press", "code": EVDEV_KEY_A },
                { "type": "key_press", "code": EVDEV_KEY_A }
            ]
        }),
    ));
    assert_eq!(
        act_json["actions_dispatched"].as_u64(),
        Some(10),
        "desktop_act should dispatch all 10 actions: {act_json}"
    );

    let deadline = Instant::now() + Duration::from_secs(3);
    while target_app.snapshot().save_clicks < 2
        || target_app.snapshot().drag_releases == 0
        || target_app.snapshot().keyboard_keys.len() < 4
    {
        assert!(
            Instant::now() < deadline,
            "TargetApp never received desktop_act clicks + drag + keys: {:?}",
            target_app.snapshot()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        target_app.snapshot().slider_x >= 240,
        "desktop_act must drag orange slider right: {:?}",
        target_app.snapshot()
    );

    // 4.5 Exercise desktop-wide workspace management (`switch_workspace` next -> prev)
    // during active handoff and verify the real compositor workspace actually changes.
    let ws_before = harness.desktop.active_workspace_id().unwrap();
    let _sw_next = parse_tool_json(&harness.call_tool_with_enter_approval(
        &mut ai,
        "switch_workspace",
        json!({ "direction": "next" }),
    ));
    let ws_after_next = harness
        .desktop
        .wait_for(Duration::from_secs(3), "workspace switched next", |d| {
            let cur = d.active_workspace_id()?;
            Ok((cur != ws_before).then_some(cur))
        })
        .expect("switch_workspace(next) must switch active workspace");
    assert_ne!(ws_after_next, ws_before);

    let _sw_prev = parse_tool_json(&harness.call_tool_with_enter_approval(
        &mut ai,
        "switch_workspace",
        json!({ "direction": "previous" }),
    ));
    harness
        .desktop
        .wait_for(Duration::from_secs(3), "workspace switched back", |d| {
            Ok((d.active_workspace_id()? == ws_before).then_some(()))
        })
        .expect("switch_workspace(prev) must return to original workspace");
    std::thread::sleep(Duration::from_millis(80));

    // 5. Physical human pointer movement pauses desktop control immediately.
    harness
        .host
        .move_pointer(
            harness.outer_rect.origin.x + 60,
            harness.outer_rect.origin.y + 60,
        )
        .unwrap();
    std::thread::sleep(Duration::from_millis(80));
    let status = parse_tool_json(&harness.call_tool_with_enter_approval(
        &mut ai,
        "desktop_control",
        json!({ "action": "status" }),
    ));
    assert_eq!(
        status["state"], "paused",
        "human pointer input must pause desktop handoff: {status}"
    );

    // 6. Resume with fresh Allow click, then press Esc to terminate control.
    let resumed =
        parse_tool_json(&harness.call_desktop_control_with_allow_click(&mut ai, "resume", false));
    assert_eq!(resumed["state"], "active");

    let keys_before_esc = target_app.snapshot().keyboard_keys.len();
    harness.host.press_key(EVDEV_KEY_ESC).unwrap();
    std::thread::sleep(Duration::from_millis(120));

    let ended = parse_tool_json(&harness.call_tool_with_enter_approval(
        &mut ai,
        "desktop_control",
        json!({ "action": "status" }),
    ));
    assert_ne!(
        ended["state"], "active",
        "Esc must end desktop handoff: {ended}"
    );
    assert_ne!(
        ended["state"], "paused",
        "Esc must end (not merely pause) desktop handoff: {ended}"
    );

    // Esc must be consumed by the AI • Esc indicator, never leaked to TargetApp.
    let new_keys = &target_app.snapshot().keyboard_keys[keys_before_esc..];
    assert!(
        !new_keys.iter().any(|(code, _)| *code == EVDEV_KEY_ESC),
        "Esc key must be consumed by privacy indicator and not delivered to TargetApp: {new_keys:?}"
    );

    // Wait past PrivacyIndicator's retire drain and confirm `AI • Esc` visually cleared.
    let clear_deadline = Instant::now() + Duration::from_secs(5);
    let mut remaining_diff = usize::MAX;
    while Instant::now() < clear_deadline {
        let after_esc = harness.host.capture_output_image().unwrap();
        remaining_diff = count_diff_pixels(
            &before_handoff,
            &after_esc,
            harness.top_privacy_region(),
            12,
        );
        if remaining_diff < 25 {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        remaining_diff < 25,
        "AI • Esc privacy indicator must disappear after Esc ends desktop handoff (remaining diff pixels: {remaining_diff})"
    );

    ai.finish();
    harness.desktop.assert_no_presentation_errors();
}
