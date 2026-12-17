//! Full-stack real-Wayland Computer-Use E2E test:
//!
//! - Real `tessera_wayland::Server` running on a real Wayland Unix socket
//! - Two REAL `wayland-client` Wayland windows connecting over that socket:
//!   1. `RealWaylandEditor`: commits a real `wl_shm` 800x600 XRGB8888 buffer
//!      painting a bright green `[Save]` button at `(40..200, 40..100)` and a
//!      bright red `[Cancel]` button at `(220..380, 40..100)`, binds `wl_seat`,
//!      `wl_pointer`, `wl_keyboard`, and `zwp_text_input_v3`, and records EVERY
//!      real Wayland wire event received on its socket.
//!   2. `RealHumanTerminal`: independent Wayland client staying on `HUMAN_SEAT`,
//!      recording every real `wl_keyboard.key` it receives from physical typing.
//! - Real `tessera_ipc::Server` + real `tessera_authority` registries
//! - Real `tessera-mcp serve` child process driven over MCP `2026-07-28` stdio
//!   by a simulated vision ReAct AI client.
//!
//! Verifies end-to-end:
//! 1. `desktop_snapshot` sees BOTH real Wayland toplevel windows.
//! 2. `interaction_domain_transfer_window` moves ONLY `RealWaylandEditor` to
//!    the Agent Interaction Domain while `RealHumanTerminal` stays on `HUMAN_SEAT`.
//! 3. `interaction_domain_capture` composites the ACTUAL `wl_shm` pixels
//!    committed by `RealWaylandEditor` into a PNG and transfers it via sealed
//!    memfd + MCP base64 image attachment.
//! 4. The simulated AI decodes the real PNG, finds the green `[Save]` button
//!    pixel coordinates, and calls `interaction_domain_act(capture_pixel, click)`.
//! 5. Simultaneously, physical human typing (`KEY_H`, `KEY_I`) is dispatched on
//!    `HUMAN_SEAT`.
//! 6. Asserts `RealWaylandEditor` received REAL Wayland `wl_pointer.motion` +
//!    `wl_pointer.button(0x110, pressed & released)` inside `[Save]` and ZERO
//!    human keys, while `RealHumanTerminal` received exact physical keys and
//!    ZERO Agent events.
//! 7. AI calls `interaction_domain_act(commit_text("你好 Tessera"))` -> asserts
//!    `RealWaylandEditor` received REAL `zwp_text_input_v3.commit_string("你好 Tessera")`
//!    over its Wayland socket!
//! 8. Hard-kill & respawn `tessera-mcp`, verify `interaction_domain_lookup`
//!    recovers the dispatched receipt, then `interaction_domain_reset` returns
//!    control cleanly to `HUMAN_INTERACTION_DOMAIN`.

use std::io::{BufRead, BufReader, Write};
use std::os::fd::{AsFd, FromRawFd, OwnedFd};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tessera_authority::authority::{
    ActionDisposition, ActionDispositionRegistry, ActorActionIntent, ActorActionReceipt,
    ActorActionRefusal, ActorBinding, ActorCapability, ActorChangeLog, ActorPrincipal,
    ActorSessionId, ActorWaitOutcome, ActorWaitPredicate, AgentIdentity, CaptureImageMapping,
    InteractionDomainObservation, ObservationLeaseRegistry, ResolvedActorAction,
};
use tessera_authority::interaction_domain::{
    HUMAN_INTERACTION_DOMAIN, InteractionDomainId, InteractionDomainSnapshot,
};
use tessera_desktop::window::{Window, WindowId};
use tessera_desktop::workspace::{WorkspaceModel, WorkspaceSnapshot};
use tessera_ipc::{
    ActInInteractionDomainOutcome, CaptureInteractionDomainPayload, Handler, Server as IpcServer,
};
use tessera_primitives::Rect;
use tessera_primitives::input::{ButtonState, InputEvent};
use tessera_protocol::{
    ConnectionCapabilities, InteractionDomainAction, InteractionDomainActionResult,
    InteractionDomainCapture, Scope,
};
use tessera_wayland::Server as WaylandServer;

use wayland_client::protocol::{
    wl_buffer, wl_compositor, wl_keyboard, wl_pointer, wl_region, wl_registry, wl_seat, wl_shm,
    wl_shm_pool, wl_surface,
};
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};
use wayland_protocols::wp::text_input::zv3::client::{
    zwp_text_input_manager_v3, zwp_text_input_v3,
};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};

// ---------------------------------------------------------------------------
// Minimal spec-compliant uncompressed RGBA PNG encoder & decoder + Base64
// ---------------------------------------------------------------------------

fn crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xffff_ffff;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for &byte in data {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    (b << 16) | a
}

fn push_png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], payload: &[u8]) {
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(payload);
    let crc = crc32(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    assert_eq!(rgba.len(), (width * height * 4) as usize);
    let mut png = Vec::new();
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(8);
    ihdr.push(6);
    ihdr.push(0);
    ihdr.push(0);
    ihdr.push(0);
    push_png_chunk(&mut png, b"IHDR", &ihdr);

    let stride = (width * 4) as usize;
    let mut raw = Vec::with_capacity((stride + 1) * height as usize);
    for y in 0..height as usize {
        raw.push(0);
        raw.extend_from_slice(&rgba[y * stride..(y + 1) * stride]);
    }
    let mut zlib = Vec::with_capacity(raw.len() + 64);
    zlib.push(0x78);
    zlib.push(0x01);
    let mut pos = 0;
    while pos < raw.len() {
        let len = (raw.len() - pos).min(65_535);
        let is_final = pos + len == raw.len();
        zlib.push(if is_final { 0x01 } else { 0x00 });
        zlib.extend_from_slice(&(len as u16).to_le_bytes());
        zlib.extend_from_slice(&(!(len as u16)).to_le_bytes());
        zlib.extend_from_slice(&raw[pos..pos + len]);
        pos += len;
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());
    push_png_chunk(&mut png, b"IDAT", &zlib);
    push_png_chunk(&mut png, b"IEND", &[]);
    png
}

fn decode_uncompressed_rgba_png(png: &[u8]) -> (u32, u32, Vec<u8>) {
    assert_eq!(&png[0..8], b"\x89PNG\r\n\x1a\n");
    let mut pos = 8;
    let mut width = 0u32;
    let mut height = 0u32;
    let mut idat = Vec::new();
    while pos + 12 <= png.len() {
        let len = u32::from_be_bytes(png[pos..pos + 4].try_into().unwrap()) as usize;
        let kind = &png[pos + 4..pos + 8];
        let data = &png[pos + 8..pos + 8 + len];
        if kind == b"IHDR" {
            width = u32::from_be_bytes(data[0..4].try_into().unwrap());
            height = u32::from_be_bytes(data[4..8].try_into().unwrap());
        } else if kind == b"IDAT" {
            idat.extend_from_slice(data);
        } else if kind == b"IEND" {
            break;
        }
        pos += 12 + len;
    }
    let mut zpos = 2;
    let mut raw = Vec::new();
    while zpos + 5 <= idat.len() - 4 {
        let bfinal = idat[zpos] & 1;
        let blen = u16::from_le_bytes([idat[zpos + 1], idat[zpos + 2]]) as usize;
        zpos += 5;
        raw.extend_from_slice(&idat[zpos..zpos + blen]);
        zpos += blen;
        if bfinal != 0 {
            break;
        }
    }
    let stride = (width * 4) as usize;
    let mut rgba = Vec::with_capacity(stride * height as usize);
    for y in 0..height as usize {
        let row_start = y * (stride + 1);
        assert_eq!(raw[row_start], 0);
        rgba.extend_from_slice(&raw[row_start + 1..row_start + 1 + stride]);
    }
    (width, height, rgba)
}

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

// ---------------------------------------------------------------------------
// Real Wayland Client Window (connects via `wayland-client`, commits SHM)
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone)]
struct RecordedWaylandEvents {
    pointer_motions: Vec<(f64, f64)>,
    pointer_buttons: Vec<(u32, u32)>,
    keyboard_keys: Vec<(u32, u32)>,
    committed_texts: Vec<String>,
    saves: Vec<Result<(), std::io::ErrorKind>>,
}

struct RealClientState {
    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    wm_base: Option<xdg_wm_base::XdgWmBase>,
    text_input_mgr: Option<zwp_text_input_manager_v3::ZwpTextInputManagerV3>,
    seats: Vec<wl_seat::WlSeat>,
    pointers: Vec<wl_pointer::WlPointer>,
    keyboards: Vec<wl_keyboard::WlKeyboard>,
    text_inputs: Vec<zwp_text_input_v3::ZwpTextInputV3>,
    surface: Option<wl_surface::WlSurface>,
    xdg_surface: Option<xdg_surface::XdgSurface>,
    xdg_toplevel: Option<xdg_toplevel::XdgToplevel>,
    configured: bool,
    buffer_committed: bool,
    paint_buttons: bool,
    save_path: Option<PathBuf>,
    pending_commit_text: Option<String>,
    events: Arc<Mutex<RecordedWaylandEvents>>,
}

impl Dispatch<wl_registry::WlRegistry, ()> for RealClientState {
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
                "zwp_text_input_manager_v3" => {
                    state.text_input_mgr = Some(registry.bind(name, version.min(1), qh, ()));
                }
                // Bind the first seat (single-seat compatibility gateway routes it
                // automatically across Human <-> Agent Interaction Domains!).
                "wl_seat" if state.seats.is_empty() => {
                    let seat: wl_seat::WlSeat = registry.bind(name, version.min(5), qh, ());
                    state.pointers.push(seat.get_pointer(qh, ()));
                    state.keyboards.push(seat.get_keyboard(qh, ()));
                    if let Some(ref mgr) = state.text_input_mgr {
                        let ti = mgr.get_text_input(&seat, qh, ());
                        state.text_inputs.push(ti);
                    }
                    state.seats.push(seat);
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<wl_compositor::WlCompositor, ()> for RealClientState {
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
impl Dispatch<wl_region::WlRegion, ()> for RealClientState {
    fn event(
        _: &mut Self,
        _: &wl_region::WlRegion,
        _: wl_region::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<wl_shm::WlShm, ()> for RealClientState {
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
impl Dispatch<wl_shm_pool::WlShmPool, ()> for RealClientState {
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
impl Dispatch<wl_buffer::WlBuffer, ()> for RealClientState {
    fn event(
        _: &mut Self,
        _: &wl_buffer::WlBuffer,
        _: wl_buffer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<wl_surface::WlSurface, ()> for RealClientState {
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
impl Dispatch<xdg_wm_base::XdgWmBase, ()> for RealClientState {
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
impl Dispatch<xdg_surface::XdgSurface, ()> for RealClientState {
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
            if !state.buffer_committed {
                commit_shm_buffer(state, qh);
            }
        }
    }
}
impl Dispatch<xdg_toplevel::XdgToplevel, ()> for RealClientState {
    fn event(
        _: &mut Self,
        _: &xdg_toplevel::XdgToplevel,
        _: xdg_toplevel::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<wl_seat::WlSeat, ()> for RealClientState {
    fn event(
        _: &mut Self,
        _: &wl_seat::WlSeat,
        _: wl_seat::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<wl_pointer::WlPointer, ()> for RealClientState {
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
                ev.pointer_motions.push((surface_x, surface_y));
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
                // The editor independently attempts a non-overwriting save.
                // A second successful dispatch must surface a real file error.
                if button == 0x110
                    && raw == 0
                    && let Some(path) = state.save_path.as_ref()
                    && ev.pointer_motions.last().is_some_and(|(x, y)| {
                        (40.0..200.0).contains(x) && (40.0..100.0).contains(y)
                    })
                {
                    let result = std::fs::File::create_new(path).and_then(|mut f| {
                        f.write_all(b"Draft\n")?;
                        f.write_all(ev.committed_texts.concat().as_bytes())?;
                        f.sync_all()
                    });
                    ev.saves.push(result.map_err(|err| err.kind()));
                }
            }
            _ => {}
        }
    }
}
impl Dispatch<wl_keyboard::WlKeyboard, ()> for RealClientState {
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
        }
    }
}
impl Dispatch<zwp_text_input_manager_v3::ZwpTextInputManagerV3, ()> for RealClientState {
    fn event(
        _: &mut Self,
        _: &zwp_text_input_manager_v3::ZwpTextInputManagerV3,
        _: zwp_text_input_manager_v3::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<zwp_text_input_v3::ZwpTextInputV3, ()> for RealClientState {
    fn event(
        state: &mut Self,
        ti: &zwp_text_input_v3::ZwpTextInputV3,
        event: zwp_text_input_v3::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwp_text_input_v3::Event::Enter { .. } => {
                // Enable text-input-v3 immediately on focus enter (standard toolkit behavior).
                ti.enable();
                ti.commit();
            }
            zwp_text_input_v3::Event::CommitString { text } => {
                state.pending_commit_text = text;
            }
            zwp_text_input_v3::Event::Done { .. } => {
                if let Some(text) = state.pending_commit_text.take() {
                    state.events.lock().unwrap().committed_texts.push(text);
                }
            }
            _ => {}
        }
    }
}

fn create_memfd(size: usize) -> OwnedFd {
    let name = std::ffi::CString::new("tessera-real-wl-shm").unwrap();
    let fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
    assert!(fd >= 0, "memfd_create failed");
    assert_eq!(unsafe { libc::ftruncate(fd, size as libc::off_t) }, 0);
    unsafe { OwnedFd::from_raw_fd(fd) }
}

fn commit_shm_buffer(state: &mut RealClientState, qh: &QueueHandle<RealClientState>) {
    const W: i32 = 800;
    const H: i32 = 600;
    const STRIDE: i32 = W * 4;
    let size = (STRIDE * H) as usize;
    let fd = create_memfd(size);

    let mut pixels = vec![0u8; size];
    for y in 0..H {
        for x in 0..W {
            let idx = ((y * W + x) * 4) as usize;
            // XRGB8888 little-endian memory order: [B, G, R, X]
            let bgra: [u8; 4] =
                if state.paint_buttons && (40..200).contains(&x) && (40..100).contains(&y) {
                    [40, 220, 20, 255] // Bright green [Save] button
                } else if state.paint_buttons && (220..380).contains(&x) && (40..100).contains(&y) {
                    [30, 30, 220, 255] // Bright red [Cancel] button
                } else {
                    [40, 34, 32, 255]
                };
            pixels[idx..idx + 4].copy_from_slice(&bgra);
        }
    }
    let written = unsafe { libc::write(fd.as_fd().as_raw_fd(), pixels.as_ptr().cast(), size) };
    assert_eq!(written as usize, size);

    let shm = state.shm.as_ref().unwrap();
    let pool = shm.create_pool(fd.as_fd(), size as i32, qh, ());
    let buf = pool.create_buffer(0, W, H, STRIDE, wl_shm::Format::Xrgb8888, qh, ());
    let surf = state.surface.as_ref().unwrap();
    surf.attach(Some(&buf), 0, 0);
    surf.damage_buffer(0, 0, W, H);
    surf.commit();
    state.buffer_committed = true;
}

use std::os::fd::AsRawFd;

enum ClientCmd {
    SetContent(
        zwp_text_input_v3::ContentHint,
        zwp_text_input_v3::ContentPurpose,
        mpsc::Sender<()>,
    ),
    SetEmptyInputRegion(mpsc::Sender<()>),
    RestoreFullInputRegion(mpsc::Sender<()>),
    Sync(mpsc::Sender<()>),
    Stop,
}

fn spawn_real_wayland_client(
    socket_path: PathBuf,
    title: &'static str,
    app_id: &'static str,
    save_path: Option<PathBuf>,
    cmd_rx: mpsc::Receiver<ClientCmd>,
) -> (
    Arc<Mutex<RecordedWaylandEvents>>,
    std::thread::JoinHandle<()>,
) {
    let events = Arc::new(Mutex::new(RecordedWaylandEvents::default()));
    let events_clone = Arc::clone(&events);
    let handle = std::thread::spawn(move || {
        let stream = std::os::unix::net::UnixStream::connect(&socket_path)
            .expect("connect real wayland client to server socket");
        let conn = Connection::from_socket(stream).expect("wayland Connection::from_socket");
        let mut queue = conn.new_event_queue::<RealClientState>();
        let qh = queue.handle();
        let display = conn.display();
        let _registry = display.get_registry(&qh, ());

        let mut state = RealClientState {
            compositor: None,
            shm: None,
            wm_base: None,
            text_input_mgr: None,
            seats: Vec::new(),
            pointers: Vec::new(),
            keyboards: Vec::new(),
            text_inputs: Vec::new(),
            surface: None,
            xdg_surface: None,
            xdg_toplevel: None,
            configured: false,
            buffer_committed: false,
            paint_buttons: save_path.is_some(),
            save_path,
            pending_commit_text: None,
            events: events_clone,
        };

        // Roundtrip 1: bind globals.
        queue.roundtrip(&mut state).expect("roundtrip globals");
        // Ensure text_input is bound even if wl_seat arrived before zwp_text_input_manager_v3.
        if state.text_inputs.is_empty()
            && let (Some(mgr), Some(seat)) = (state.text_input_mgr.as_ref(), state.seats.first())
        {
            state.text_inputs.push(mgr.get_text_input(seat, &qh, ()));
        }

        // Create real toplevel window.
        let comp = state.compositor.as_ref().expect("wl_compositor").clone();
        let wm = state.wm_base.as_ref().expect("xdg_wm_base").clone();
        let surf = comp.create_surface(&qh, ());
        let xdg_surf = wm.get_xdg_surface(&surf, &qh, ());
        let toplevel = xdg_surf.get_toplevel(&qh, ());
        toplevel.set_title(title.into());
        toplevel.set_app_id(app_id.into());
        surf.commit();
        state.surface = Some(surf);
        state.xdg_surface = Some(xdg_surf);
        state.xdg_toplevel = Some(toplevel);

        // Roundtrip 2: receive initial xdg_surface.configure and commit SHM buffer.
        queue.roundtrip(&mut state).expect("roundtrip configure");
        queue.flush().expect("flush initial buffer");

        // Keep pumping Wayland events until stopped.
        loop {
            match cmd_rx.try_recv() {
                Ok(ClientCmd::Stop) | Err(mpsc::TryRecvError::Disconnected) => break,
                Ok(ClientCmd::Sync(ack)) => {
                    queue
                        .roundtrip(&mut state)
                        .expect("sync client wire events");
                    ack.send(()).unwrap();
                }
                Ok(ClientCmd::SetContent(hint, purpose, ack)) => {
                    for ti in &state.text_inputs {
                        ti.set_content_type(hint, purpose);
                        ti.commit();
                    }
                    queue.roundtrip(&mut state).unwrap();
                    ack.send(()).unwrap();
                }
                Ok(ClientCmd::SetEmptyInputRegion(ack)) => {
                    let comp = state.compositor.as_ref().unwrap();
                    let region = comp.create_region(&qh, ());
                    let surf = state.surface.as_ref().unwrap();
                    surf.set_input_region(Some(&region));
                    surf.commit();
                    region.destroy();
                    let _ = queue.roundtrip(&mut state);
                    let _ = ack.send(());
                }
                Ok(ClientCmd::RestoreFullInputRegion(ack)) => {
                    let surf = state.surface.as_ref().unwrap();
                    surf.set_input_region(None);
                    surf.commit();
                    let _ = queue.roundtrip(&mut state);
                    let _ = ack.send(());
                }
                Err(mpsc::TryRecvError::Empty) => {}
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
                let ready = unsafe { libc::poll(&mut pfd, 1, 10) };
                if ready > 0 {
                    let _ = guard.read();
                } else {
                    drop(guard);
                }
            }
            let _ = queue.dispatch_pending(&mut state);
        }
    });
    (events, handle)
}

use std::path::PathBuf;

// ---------------------------------------------------------------------------
// Real `tessera-wayland::Server` Compositor Thread + IPC Handler Bridge
// ---------------------------------------------------------------------------

enum CompositorOp {
    Windows(mpsc::Sender<Vec<Window>>),
    InteractionDomains(mpsc::Sender<InteractionDomainSnapshot>),
    InteractionDomainAction {
        subject: Option<String>,
        action: InteractionDomainAction,
        reply: mpsc::Sender<Result<InteractionDomainActionResult, String>>,
    },
    Observe {
        actor: ActorBinding,
        domain: InteractionDomainId,
        reply: mpsc::Sender<Result<InteractionDomainObservation, String>>,
    },
    Capture {
        actor: ActorBinding,
        domain: InteractionDomainId,
        region: Option<Rect>,
        reply: mpsc::Sender<Result<CaptureInteractionDomainPayload, String>>,
    },
    Act {
        actor: ActorBinding,
        scope: Scope,
        intent: ActorActionIntent,
        reply: mpsc::Sender<ActInInteractionDomainOutcome>,
    },
    Lookup {
        actor: ActorBinding,
        scope: Scope,
        domain: InteractionDomainId,
        key: tessera_protocol::ActorActionKey,
        reply: mpsc::Sender<Result<ActionDisposition, String>>,
    },
    ValidateCursor {
        principal: Option<tessera_authority::authority::ActorPrincipal>,
        domain: InteractionDomainId,
        cursor: String,
        reply: mpsc::Sender<bool>,
    },
    Wait {
        actor: ActorBinding,
        scope: Scope,
        domain: InteractionDomainId,
        after_cursor: String,
        predicate: ActorWaitPredicate,
        reply: mpsc::Sender<Result<ActorWaitOutcome, String>>,
    },
    ReclaimBeforeNextAction,
    PhysicalTypeKeys {
        window: WindowId,
        codes: Vec<u32>,
        reply: mpsc::Sender<()>,
    },
    Shutdown,
}

fn spawn_real_wayland_compositor(
    runtime_dir: PathBuf,
) -> (
    PathBuf,
    mpsc::Sender<CompositorOp>,
    std::thread::JoinHandle<()>,
) {
    let (ready_tx, ready_rx) = mpsc::channel::<PathBuf>();
    let (op_tx, op_rx) = mpsc::channel::<CompositorOp>();

    let handle = std::thread::spawn(move || {
        // Bind the real Wayland server strictly inside the isolated test
        // runtime directory (never the host session's /run/user/$UID).
        let (mut server, wl_socket_path) = {
            let _env = crate::common::env::EnvGuard::set("XDG_RUNTIME_DIR", &runtime_dir);
            let mut server = WaylandServer::new().expect("real tessera_wayland::Server::new");
            server.set_runtime_dir(runtime_dir.clone());
            let path = runtime_dir.join(server.socket());
            (server, path)
        };
        ready_tx.send(wl_socket_path).unwrap();

        let mut observations = ObservationLeaseRegistry::try_new().unwrap();
        let lifetime = observations.compositor_lifetime();
        let mut dispositions = ActionDispositionRegistry::new(lifetime);
        let mut change_log = ActorChangeLog::new(lifetime);
        let mut reclaim_before_action = false;
        let keymap = tessera_desktop::keybind::Keymap::default();

        loop {
            server.dispatch();
            // A toolkit waits for the previous frame before drawing its next state.
            server.send_frame_callbacks(
                server.monotonic_ms(),
                tessera_wayland::PresentedSurfaces::All,
            );
            server.presentation_complete();
            match op_rx.recv_timeout(Duration::from_millis(5)) {
                Ok(CompositorOp::Shutdown) => break,
                Ok(CompositorOp::Windows(reply)) => {
                    let _ = reply.send(server.derive_visible_windows(None).windows);
                }
                Ok(CompositorOp::InteractionDomains(reply)) => {
                    let _ = reply.send(server.interaction_domain_snapshot());
                }
                Ok(CompositorOp::InteractionDomainAction {
                    subject,
                    action,
                    reply,
                }) => {
                    let res = match action {
                        InteractionDomainAction::Create {
                            label,
                            capabilities,
                            output,
                        } => server
                            .create_agent_interaction_domain_for_subject(
                                label,
                                capabilities,
                                subject,
                            )
                            .and_then(|bundle| {
                                if let Some(out) = output {
                                    server.configure_interaction_domain_output(
                                        bundle.interaction_domain,
                                        out,
                                    )?;
                                }
                                Ok(InteractionDomainActionResult::Created { bundle })
                            })
                            .map_err(|e| e.to_string()),
                        InteractionDomainAction::Transact {
                            expected_revision,
                            mutations,
                        } => server
                            .transact_interaction_domains(expected_revision, &mutations)
                            .map(|receipt| {
                                observations.discard_all();
                                InteractionDomainActionResult::TransactionCommitted { receipt }
                            })
                            .map_err(|e| e.to_string()),
                        InteractionDomainAction::Revoke {
                            interaction_domain,
                            fallback,
                            expected_revision,
                        } => {
                            if expected_revision
                                .is_some_and(|r| r != server.interaction_domain_revision())
                            {
                                Err("revision conflict".into())
                            } else {
                                server
                                    .revoke_interaction_domain(interaction_domain, fallback)
                                    .map(|receipt| {
                                        observations.discard_all();
                                        InteractionDomainActionResult::Revoked { receipt }
                                    })
                                    .map_err(|e| e.to_string())
                            }
                        }
                    };
                    server.dispatch();
                    let _ = reply.send(res);
                }
                Ok(CompositorOp::Observe {
                    actor,
                    domain,
                    reply,
                }) => {
                    let res = server
                        .interaction_domain_observation_snapshot(domain)
                        .map_err(|e| e.to_string())
                        .and_then(|snap| {
                            let scene =
                                server.interaction_domain_directed_scene_snapshot(domain, None);
                            let cursor =
                                change_log.current_cursor(actor.principal.as_ref(), domain);
                            observations.issue_with_scene(actor, snap, Some(scene), cursor, 64)
                        });
                    let _ = reply.send(res);
                }
                Ok(CompositorOp::Capture {
                    actor,
                    domain,
                    region,
                    reply,
                }) => {
                    // Composite REAL committed SHM buffers from `server.interaction_domain_client_surface_frames(domain)`!
                    let res = (|| -> Result<CaptureInteractionDomainPayload, String> {
                        let snap = server.interaction_domain_snapshot();
                        let dom = snap
                            .interaction_domains
                            .iter()
                            .find(|d| d.id == domain)
                            .ok_or("unknown domain")?;
                        let tessera_authority::interaction_domain::PresentationTarget::Virtual {
                            output,
                        } = dom.presentation
                        else {
                            return Err("domain has no virtual output".into());
                        };
                        let crop = region.unwrap_or_else(|| {
                            Rect::new(0, 0, output.width as i32, output.height as i32)
                        });
                        let rw = crop.size.w.max(1) as u32;
                        let rh = crop.size.h.max(1) as u32;
                        let mut rgba = vec![0u8; (rw * rh * 4) as usize];

                        let placements = server.interaction_domain_window_placements(domain);
                        let frames = server.interaction_domain_client_surface_frames(domain);
                        for frame in &frames {
                            let rect = frame
                                .window
                                .and_then(|wid| {
                                    placements
                                        .iter()
                                        .find(|p| p.window == wid)
                                        .map(|p| p.output_rect)
                                })
                                .unwrap_or_else(|| {
                                    Rect::new(
                                        frame.geometry.position.x,
                                        frame.geometry.position.y,
                                        frame.width,
                                        frame.height,
                                    )
                                });
                            let dst_x0 = rect.origin.x - crop.origin.x;
                            let dst_y0 = rect.origin.y - crop.origin.y;
                            let fw = rect.size.w.max(1);
                            let fh = rect.size.h.max(1);
                            let bw = frame.width.max(1);
                            let bh = frame.height.max(1);
                            for ly in 0..fh {
                                let dy = dst_y0 + ly;
                                if dy < 0 || dy >= rh as i32 {
                                    continue;
                                }
                                let sy = ((ly as i64 * bh as i64) / fh as i64)
                                    .clamp(0, (bh - 1) as i64)
                                    as usize;
                                for lx in 0..fw {
                                    let dx = dst_x0 + lx;
                                    if dx < 0 || dx >= rw as i32 {
                                        continue;
                                    }
                                    let sx = ((lx as i64 * bw as i64) / fw as i64)
                                        .clamp(0, (bw - 1) as i64)
                                        as usize;
                                    let src_i = (sy * bw as usize + sx) * 4;
                                    let dst_i = (dy as usize * rw as usize + dx as usize) * 4;
                                    if src_i + 4 <= frame.pixels.len() {
                                        // BGRA8 -> RGBA8
                                        rgba[dst_i] = frame.pixels[src_i + 2];
                                        rgba[dst_i + 1] = frame.pixels[src_i + 1];
                                        rgba[dst_i + 2] = frame.pixels[src_i];
                                        rgba[dst_i + 3] = 255;
                                    }
                                }
                            }
                        }

                        let png = encode_rgba_png(rw, rh, &rgba);
                        let mapping = CaptureImageMapping {
                            raster_width: rw,
                            raster_height: rh,
                            physical_origin: crop.origin,
                            scale_milli: 1000,
                            output_transform: 0,
                        };
                        let obs_snap = server
                            .interaction_domain_observation_snapshot(domain)
                            .map_err(|e| e.to_string())?;
                        let scene = server
                            .interaction_domain_directed_scene_snapshot(domain, Some(mapping));
                        let cursor = change_log.current_cursor(actor.principal.as_ref(), domain);
                        let observation = observations.issue_with_scene(
                            actor,
                            obs_snap,
                            Some(scene),
                            cursor,
                            64,
                        )?;
                        Ok(CaptureInteractionDomainPayload {
                            capture: InteractionDomainCapture {
                                interaction_domain: domain,
                                width: rw,
                                height: rh,
                                scale_milli: 1000,
                                region: crop,
                                placements,
                                observation,
                                png_bytes: png.len() as u64,
                                revision: snap.revision,
                            },
                            png,
                        })
                    })();
                    let _ = reply.send(res);
                }
                Ok(CompositorOp::ReclaimBeforeNextAction) => reclaim_before_action = true,
                Ok(CompositorOp::Act {
                    actor,
                    scope,
                    intent,
                    reply,
                }) => {
                    // Simulate compositor input priority after IPC admission but before
                    // dispatch, using the same plan as physical takeover without a shell.
                    if std::mem::take(&mut reclaim_before_action) {
                        let snapshot = server.interaction_domain_snapshot();
                        server
                            .transact_interaction_domains(
                                Some(snapshot.revision),
                                &snapshot.reclaim_mutations(),
                            )
                            .unwrap();
                        observations.discard_all();
                        change_log.invalidate_all();
                        server.dispatch();
                    }
                    let reserved_id = observations.peek_action_id(&actor, &intent.observation);
                    let outcome = (|| -> Result<ActInInteractionDomainOutcome, (Option<u64>, ActorActionRefusal)> {
                        let current = server
                            .interaction_domain_observation_snapshot(intent.interaction_domain)
                            .map_err(|e| {
                                (
                                    reserved_id,
                                    ActorActionRefusal::UnsupportedInput {
                                        detail: e.to_string(),
                                    },
                                )
                            })?;
                        let current_scene = server
                            .interaction_domain_directed_scene_snapshot(intent.interaction_domain, None);
                        let validated = observations
                            .consume_with_scene(
                                &actor,
                                &intent,
                                &current,
                                Some(&current_scene),
                                |w| scope.permits_window(w),
                            )
                            .map_err(|r| (reserved_id, r))?;
                        let snap = server.interaction_domain_snapshot();
                        let seat = snap
                            .seats
                            .iter()
                            .find(|s| s.interaction_domain == intent.interaction_domain && s.enabled)
                            .map(|s| s.id)
                            .ok_or((Some(validated.action_id), ActorActionRefusal::WindowNotActionable))?;

                        dispositions
                            .mark_pending(
                                validated.action_id,
                                actor.principal.clone(),
                                intent.interaction_domain,
                                validated.window,
                            )
                            .map_err(|r| (Some(validated.action_id), r))?;

                        let mut applied = 0u32;
                        for step in &validated.resolved_actions {
                            match step {
                                ResolvedActorAction::Synthetic(action) => {
                                    let events = server
                                        .prepare_agent_synthetic_input(seat, validated.window, &[*action])
                                        .ok_or((
                                            Some(validated.action_id),
                                            ActorActionRefusal::GeometryChanged,
                                        ))?;
                                    server
                                        .forward_agent_input_to(seat, validated.window, &events)
                                        .map_err(|e| {
                                            (
                                                Some(validated.action_id),
                                                ActorActionRefusal::UnsupportedInput {
                                                    detail: e.to_string(),
                                                },
                                            )
                                        })?;
                                    applied += 1;
                                }
                                ResolvedActorAction::CommitText { text } => {
                                    server
                                        .commit_agent_text(seat, validated.window, text)
                                        .map_err(|detail| {
                                            (
                                                Some(validated.action_id),
                                                ActorActionRefusal::UnsupportedInput { detail },
                                            )
                                        })?;
                                    applied += 1;
                                }
                            }
                        }
                        server.dispatch();
                        let cursor = change_log
                            .current_cursor(actor.principal.as_ref(), intent.interaction_domain);
                        let receipt = ActorActionReceipt {
                            action_id: validated.action_id,
                            compositor_lifetime: validated.compositor_lifetime,
                            interaction_domain: intent.interaction_domain,
                            target_window: validated.window,
                            authority_revision: validated.authority_revision,
                            actions_applied: applied,
                            committed_mono_ms: 100,
                            view_cursor: cursor,
                        };
                        dispositions.record_dispatched(receipt.clone());
                        Ok(ActInInteractionDomainOutcome::Committed(receipt))
                    })();
                    let final_outcome = match outcome {
                        Ok(o) => o,
                        Err((action_id, refusal)) => {
                            if let Some(id) = action_id {
                                dispositions.record_refused(
                                    id,
                                    actor.principal.clone(),
                                    intent.interaction_domain,
                                    Some(intent.target_window),
                                    refusal.clone(),
                                );
                            }
                            ActInInteractionDomainOutcome::Refused { action_id, refusal }
                        }
                    };
                    let _ = reply.send(final_outcome);
                }
                Ok(CompositorOp::Lookup {
                    actor,
                    scope,
                    domain,
                    key,
                    reply,
                }) => {
                    let res = dispositions
                        .lookup(
                            actor.principal.as_ref(),
                            domain,
                            key,
                            |d| scope.permits_interaction_domain(d),
                            |w| scope.permits_window(w),
                        )
                        .map_err(str::to_owned);
                    let _ = reply.send(res);
                }
                Ok(CompositorOp::ValidateCursor {
                    principal,
                    domain,
                    cursor,
                    reply,
                }) => {
                    let _ = reply.send(
                        change_log
                            .validate_cursor(principal.as_ref(), domain, &cursor)
                            .is_ok(),
                    );
                }
                Ok(CompositorOp::Wait {
                    actor,
                    scope,
                    domain,
                    after_cursor,
                    predicate,
                    reply,
                }) => {
                    let res = match change_log.check_retained(
                        actor.principal.as_ref(),
                        domain,
                        &after_cursor,
                        &predicate,
                        |w| scope.permits_window(w),
                    ) {
                        Ok(Some((fact, view_cursor))) => {
                            Ok(ActorWaitOutcome::Matched { fact, view_cursor })
                        }
                        Ok(None) => Ok(ActorWaitOutcome::Timeout {
                            view_cursor: change_log
                                .current_cursor(actor.principal.as_ref(), domain),
                        }),
                        Err(reason) => Ok(ActorWaitOutcome::Gap { reason }),
                    };
                    let _ = reply.send(res);
                }
                Ok(CompositorOp::PhysicalTypeKeys {
                    window,
                    codes,
                    reply,
                }) => {
                    server.focus_surface_by_id(window);
                    let mut events = Vec::new();
                    for code in codes {
                        events.push(InputEvent::Key {
                            code,
                            state: ButtonState::Pressed,
                        });
                        events.push(InputEvent::Key {
                            code,
                            state: ButtonState::Released,
                        });
                    }
                    let _ = server.forward_input(&events, &keymap);
                    server.dispatch();
                    let _ = reply.send(());
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
    });

    let wl_socket = ready_rx.recv().expect("wayland server ready");
    (wl_socket, op_tx, handle)
}

struct RealWaylandIpcHandler {
    tx: mpsc::Sender<CompositorOp>,
    paired: Mutex<Option<(ActorPrincipal, String, Vec<ActorCapability>)>>,
}

impl RealWaylandIpcHandler {
    fn actor_binding(conn_id: u64, subject: Option<&str>) -> ActorBinding {
        ActorBinding {
            session: ActorSessionId(conn_id.max(1)),
            connection_id: conn_id,
            principal: subject.and_then(|s| ActorPrincipal::new(s).ok()),
        }
    }
}

impl Handler for RealWaylandIpcHandler {
    fn policy_caps(&self) -> ConnectionCapabilities {
        ConnectionCapabilities {
            query: true,
            control: true,
            input: true,
            session: false,
            interaction_domain: true,
        }
    }
    fn windows(&self) -> Vec<Window> {
        let (reply, rx) = mpsc::channel();
        let _ = self.tx.send(CompositorOp::Windows(reply));
        rx.recv().unwrap_or_default()
    }
    fn workspaces(&self) -> WorkspaceSnapshot {
        WorkspaceModel::new().snapshot()
    }
    fn notifications(&self) -> Vec<tessera_desktop::notify::Notification> {
        Vec::new()
    }
    fn outputs(&self) -> Vec<tessera_desktop::output::OutputInfo> {
        Vec::new()
    }
    fn journal_since(&self, _since: u64) -> tessera_protocol::journal::JournalSnapshot {
        tessera_protocol::journal::JournalSnapshot {
            entries: Vec::new(),
            oldest_seq: 0,
            latest_seq: 0,
        }
    }
    fn interaction_domains(&self) -> InteractionDomainSnapshot {
        let (reply, rx) = mpsc::channel();
        let _ = self.tx.send(CompositorOp::InteractionDomains(reply));
        rx.recv().unwrap()
    }
    fn command(
        &self,
        _conn_id: u64,
        _subject: Option<&str>,
        _cmd: tessera_protocol::Command,
    ) -> Result<(), String> {
        Ok(())
    }
    fn agent_lookup(&self, credential: &str) -> Option<AgentIdentity> {
        let guard = self.paired.lock().unwrap();
        let (p, cred, ops) = guard.as_ref()?;
        (cred == credential).then(|| AgentIdentity {
            principal: p.clone(),
            pregranted: ops.clone(),
            gated: Vec::new(),
        })
    }
    fn refresh_agent_identity(&self, principal: &str) -> Result<Option<AgentIdentity>, String> {
        let guard = self.paired.lock().unwrap();
        let Some((p, _, ops)) = guard.as_ref() else {
            return Ok(None);
        };
        if p.as_str() == principal {
            Ok(Some(AgentIdentity {
                principal: p.clone(),
                pregranted: ops.clone(),
                gated: Vec::new(),
            }))
        } else {
            Err("unknown principal".into())
        }
    }
    fn pair_agent(
        &self,
        _conn_id: u64,
        _label: Option<&str>,
        requested: &[ActorCapability],
    ) -> Result<tessera_authority::authority::PairedAgent, String> {
        let principal = ActorPrincipal::new("prin_real_wl_ai").unwrap();
        let credential = "cred_real_wl_ai_0123456789abcdef0123456789abcdef".to_owned();
        let ops = requested.to_vec();
        *self.paired.lock().unwrap() = Some((principal.clone(), credential.clone(), ops.clone()));
        Ok(tessera_authority::authority::PairedAgent {
            principal,
            credential,
            pregranted: ops,
            gated: Vec::new(),
        })
    }
    fn interaction_domain_action(
        &self,
        _conn_id: u64,
        subject: Option<&str>,
        action: InteractionDomainAction,
    ) -> Result<InteractionDomainActionResult, String> {
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(CompositorOp::InteractionDomainAction {
                subject: subject.map(str::to_owned),
                action,
                reply,
            })
            .map_err(|_| "compositor gone".to_owned())?;
        rx.recv().map_err(|_| "compositor gone".to_owned())?
    }
    fn observe_interaction_domain(
        &self,
        conn_id: u64,
        subject: Option<&str>,
        interaction_domain: InteractionDomainId,
    ) -> Result<InteractionDomainObservation, String> {
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(CompositorOp::Observe {
                actor: Self::actor_binding(conn_id, subject),
                domain: interaction_domain,
                reply,
            })
            .map_err(|_| "compositor gone".to_owned())?;
        rx.recv().map_err(|_| "compositor gone".to_owned())?
    }
    fn capture_interaction_domain(
        &self,
        conn_id: u64,
        subject: Option<&str>,
        interaction_domain: InteractionDomainId,
        region: Option<Rect>,
    ) -> Result<CaptureInteractionDomainPayload, String> {
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(CompositorOp::Capture {
                actor: Self::actor_binding(conn_id, subject),
                domain: interaction_domain,
                region,
                reply,
            })
            .map_err(|_| "compositor gone".to_owned())?;
        rx.recv().map_err(|_| "compositor gone".to_owned())?
    }
    fn act_in_interaction_domain(
        &self,
        conn_id: u64,
        subject: Option<&str>,
        _scope_name: Option<&str>,
        scope: Scope,
        intent: ActorActionIntent,
    ) -> ActInInteractionDomainOutcome {
        let (reply, rx) = mpsc::channel();
        if self
            .tx
            .send(CompositorOp::Act {
                actor: Self::actor_binding(conn_id, subject),
                scope,
                intent,
                reply,
            })
            .is_err()
        {
            return ActInInteractionDomainOutcome::Error("compositor gone".into());
        }
        rx.recv()
            .unwrap_or_else(|_| ActInInteractionDomainOutcome::Error("compositor gone".into()))
    }
    fn lookup_actor_action(
        &self,
        conn_id: u64,
        subject: Option<&str>,
        _scope_name: Option<&str>,
        scope: Scope,
        interaction_domain: InteractionDomainId,
        key: tessera_protocol::ActorActionKey,
    ) -> Result<ActionDisposition, String> {
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(CompositorOp::Lookup {
                actor: Self::actor_binding(conn_id, subject),
                scope,
                domain: interaction_domain,
                key,
                reply,
            })
            .map_err(|_| "compositor gone".to_owned())?;
        rx.recv().map_err(|_| "compositor gone".to_owned())?
    }
    fn actor_view_current(
        &self,
        principal: Option<&tessera_authority::authority::ActorPrincipal>,
        domain: InteractionDomainId,
        cursor: &str,
    ) -> bool {
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(CompositorOp::ValidateCursor {
                principal: principal.cloned(),
                domain,
                cursor: cursor.to_owned(),
                reply,
            })
            .is_ok()
            && rx.recv().unwrap_or(false)
    }
    fn wait_for_interaction_domain_change(
        &self,
        conn_id: u64,
        subject: Option<&str>,
        _scope_name: Option<&str>,
        scope: Scope,
        interaction_domain: InteractionDomainId,
        after_cursor: String,
        predicate: ActorWaitPredicate,
        _timeout_ms: u64,
    ) -> Result<ActorWaitOutcome, String> {
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(CompositorOp::Wait {
                actor: Self::actor_binding(conn_id, subject),
                scope,
                domain: interaction_domain,
                after_cursor,
                predicate,
                reply,
            })
            .map_err(|_| "compositor gone".to_owned())?;
        rx.recv().map_err(|_| "compositor gone".to_owned())?
    }
}

// ---------------------------------------------------------------------------
// Simulated AI MCP Client Driver
// ---------------------------------------------------------------------------

struct McpAiClient {
    child: Child,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl McpAiClient {
    fn spawn(socket: &Path, runtime_dir: &Path, data_dir: &Path, instance_id: &str) -> Self {
        let mut child = Command::new(crate::common::binary("tessera-mcp"))
            .arg("serve")
            .env("TESSERA_MCP_SOCKET", socket)
            .env("XDG_RUNTIME_DIR", runtime_dir)
            .env("TESSERA_MCP_DATA_DIR", data_dir)
            .env("TESSERA_MCP_MODE", "desktop")
            .env("TESSERA_MCP_INSTANCE_ID", instance_id)
            .env("TESSERA_MCP_LABEL", "Real Wayland E2E AI")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .env("TESSERA_MCP_REVOKE_ON_EXIT", "false")
            .env("TESSERA_MCP_TRACE", "1")
            .stderr(
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(runtime_dir.join("bridge.jsonl"))
                    .unwrap(),
            )
            .spawn()
            .expect("spawn tessera-mcp serve");
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            stdout,
            next_id: 1,
        }
    }

    fn send_request(&mut self, method: &str, mut params: Value) {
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
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.send_request(method, params);
        self.receive_response()
    }

    fn receive_response(&mut self) -> Value {
        let mut line = String::new();
        assert!(self.stdout.read_line(&mut line).unwrap() > 0);
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["jsonrpc"], "2.0");
        assert_eq!(reply["id"], self.next_id - 1, "unexpected MCP response id");
        reply
    }

    fn call_tool(&mut self, name: &str, arguments: Value) -> Value {
        self.request(
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
        )
    }

    fn finish(mut self) {
        drop(self.child.stdin.take());
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success(), "bridge failed on EOF: {status}");
                return;
            }
            assert!(Instant::now() < deadline, "bridge did not exit on EOF");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn kill_hard(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for McpAiClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn tool_json(resp: &Value) -> Value {
    assert!(resp.get("error").is_none(), "JSON-RPC request failed");
    assert_eq!(resp["result"]["isError"], false, "MCP tool failed");
    let text = resp["result"]["content"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["type"] == "text")
        .and_then(|item| item["text"].as_str())
        .unwrap();
    let parsed: Value = serde_json::from_str(text).unwrap();
    assert!(
        parsed == resp["result"]["structuredContent"],
        "MCP content mismatch"
    );
    parsed
}

fn ai_vision_find_green_save_button(resp: &Value) -> (i32, i32) {
    green_target(resp).expect("green target in the directed capture")
}

fn green_target(resp: &Value) -> Option<(i32, i32)> {
    let img_b64 = resp["result"]["content"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["type"] == "image")
        .and_then(|item| item["data"].as_str())
        .expect("MCP image attachment must be present");
    let png_bytes = decode_base64(img_b64);
    let (w, h, rgba) = decode_uncompressed_rgba_png(&png_bytes);
    let (mut sum_x, mut sum_y, mut count) = (0u64, 0u64, 0u64);
    for y in 0..h {
        for x in 0..w {
            let idx = ((y * w + x) * 4) as usize;
            let (r, g, b) = (rgba[idx], rgba[idx + 1], rgba[idx + 2]);
            if g > 180 && r < 60 && b < 80 {
                sum_x += u64::from(x);
                sum_y += u64::from(y);
                count += 1;
            }
        }
    }
    (count > 100).then(|| ((sum_x / count) as i32, (sum_y / count) as i32))
}

#[test]
fn e2e_real_wayland_windows_concurrent_human_typing_vision_click_and_chinese_text() {
    let scratch = tempfile::Builder::new()
        .prefix("tessera-real-wl-e2e-")
        .tempdir()
        .expect("create private scratch dir");
    let root = scratch.path().to_path_buf();
    let runtime_dir = root.join("run");
    let data_dir = root.join("data");
    std::fs::create_dir_all(&runtime_dir).unwrap();
    std::fs::create_dir_all(&data_dir).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&runtime_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::set_permissions(&data_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let ipc_socket = runtime_dir.join("tessera.sock");

    // 1. Start REAL `tessera_wayland::Server` compositor thread.
    let (wl_socket, comp_tx, comp_handle) = spawn_real_wayland_compositor(runtime_dir.clone());

    // 2. Connect TWO REAL Wayland client windows over the real Wayland socket!
    let (editor_cmd_tx, editor_cmd_rx) = mpsc::channel();
    let (editor_events, editor_handle) = spawn_real_wayland_client(
        wl_socket.clone(),
        "Real Wayland Mock Editor",
        "org.tessera.RealEditor",
        Some(root.join("document.txt")),
        editor_cmd_rx,
    );
    let (human_cmd_tx, human_cmd_rx) = mpsc::channel();
    let (human_events, human_handle) = spawn_real_wayland_client(
        wl_socket,
        "Real Human Terminal",
        "org.tessera.RealTerminal",
        None,
        human_cmd_rx,
    );

    // 3. Start REAL `tessera_ipc::Server` wired to the real Wayland compositor.
    let handler = Arc::new(RealWaylandIpcHandler {
        tx: comp_tx.clone(),
        paired: Mutex::new(None),
    });
    let _ipc_server = IpcServer::start(&ipc_socket, Arc::clone(&handler)).expect("start IPC");

    // Wait until BOTH real Wayland toplevel windows have mapped and committed SHM buffers.
    let deadline = Instant::now() + Duration::from_secs(5);
    let (editor_win_id, human_win_id) = loop {
        let wins = handler.windows();
        let ed = wins
            .iter()
            .find(|w| w.title.as_deref() == Some("Real Wayland Mock Editor"))
            .map(|w| w.id);
        let hu = wins
            .iter()
            .find(|w| w.title.as_deref() == Some("Real Human Terminal"))
            .map(|w| w.id);
        if let (Some(e), Some(h)) = (ed, hu) {
            break (e, h);
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for real Wayland clients to map"
        );
        std::thread::sleep(Duration::from_millis(20));
    };

    // 4. Spawn REAL `tessera-mcp serve` child process and drive it like an AI Agent!
    let mut ai = McpAiClient::spawn(&ipc_socket, &runtime_dir, &data_dir, "real-wl-agent-1");

    // AI reads desktop_snapshot -> sees BOTH real Wayland windows.
    let snap = tool_json(&ai.call_tool("desktop_snapshot", json!({})));
    let titles: Vec<&str> = snap["windows"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|w| w["title"].as_str())
        .collect();
    assert!(titles.contains(&"Real Wayland Mock Editor"));
    assert!(titles.contains(&"Real Human Terminal"));

    // AI ensures its Agent Interaction Domain and transfers ONLY the Editor window!
    let _ensured = tool_json(&ai.call_tool("interaction_domain_ensure", json!({})));
    let preview = tool_json(&ai.call_tool(
        "interaction_domain_preview_transfer",
        json!({"window_id": editor_win_id.0}),
    ));
    assert_eq!(
        preview["transfer"]["expected_members"],
        json!([editor_win_id.0])
    );
    let transferred = tool_json(&ai.call_tool(
        "interaction_domain_transfer_window",
        preview["transfer"].clone(),
    ));
    assert_eq!(transferred["status"], "committed");

    // 5. AI captures REAL SHM pixels from `RealWaylandEditor` and locates the green [Save] button!
    let cap_resp = ai.call_tool("interaction_domain_capture", json!({}));
    let cap = tool_json(&cap_resp);
    let token1 = cap["observation_token"].as_str().unwrap().to_owned();
    let action_id_1 = cap["action_id"].as_u64().unwrap();
    let (save_px, save_py) = ai_vision_find_green_save_button(&cap_resp);

    // Submit the click and physical keyboard input without waiting on either reply.
    ai.send_request(
        "tools/call",
        json!({
            "name": "interaction_domain_act",
            "arguments": {
                "target_window_id": editor_win_id.0,
                "observation_token": token1,
                "coordinate_space": "capture_pixel",
                "actions": [{"type": "click", "x": save_px, "y": save_py, "button": "left"}]
            }
        }),
    );
    let (typed_tx, typed_rx) = mpsc::channel();
    comp_tx
        .send(CompositorOp::PhysicalTypeKeys {
            window: human_win_id,
            codes: vec![35, 23],
            reply: typed_tx,
        })
        .unwrap();
    typed_rx.recv().unwrap();

    let act1 = tool_json(&ai.receive_response());
    assert_eq!(act1["disposition"], "dispatched");
    assert_eq!(act1["receipt"]["action_id"], action_id_1);
    assert_eq!(act1["application_confirmed"], false);
    assert!(cap["compositor_lifetime"].is_string());
    assert_eq!(
        act1["receipt"]["compositor_lifetime"],
        cap["compositor_lifetime"]
    );
    let wait = tool_json(&ai.call_tool(
        "interaction_domain_wait",
        json!({
            "after_cursor":act1["receipt"]["view_cursor"], "timeout_ms":0,
            "predicate":{"type":"window_closed","window_id":editor_win_id.0}
        }),
    ));
    assert_eq!(wait["outcome"]["status"], "timeout");

    // Wait briefly for the real Wayland client thread to read its socket events.
    let click_deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let ed_ev = editor_events.lock().unwrap();
        let hu_ev = human_events.lock().unwrap();
        if ed_ev.pointer_buttons.len() >= 2 && hu_ev.keyboard_keys.len() >= 4 {
            break;
        }
        assert!(
            Instant::now() < click_deadline,
            "real Wayland clients did not receive expected events: editor={:?}, human={:?}",
            *ed_ev,
            *hu_ev
        );
        drop(ed_ev);
        drop(hu_ev);
        std::thread::sleep(Duration::from_millis(15));
    }

    // Verify REAL Wayland wire events on BOTH clients (strict seat isolation!):
    {
        let ed_ev = editor_events.lock().unwrap();
        assert!(
            ed_ev
                .pointer_motions
                .iter()
                .any(|&(x, y)| (40.0..200.0).contains(&x) && (40.0..100.0).contains(&y)),
            "RealWaylandEditor must receive real wl_pointer motion inside [Save]: {:?}",
            ed_ev.pointer_motions
        );
        assert_eq!(
            ed_ev.pointer_buttons,
            vec![(0x110, 1), (0x110, 0)],
            "RealWaylandEditor must receive balanced BTN_LEFT press+release"
        );
        assert_eq!(ed_ev.saves, [Ok(())]);
        assert_eq!(
            std::fs::read(root.join("document.txt")).unwrap(),
            b"Draft\n"
        );
        assert!(
            ed_ev.keyboard_keys.is_empty(),
            "RealWaylandEditor must receive ZERO human physical keystrokes"
        );

        let hu_ev = human_events.lock().unwrap();
        assert_eq!(
            hu_ev.keyboard_keys,
            vec![(35, 1), (35, 0), (23, 1), (23, 0)],
            "RealHumanTerminal must receive exact physical typing sequence"
        );
        assert!(
            hu_ev.pointer_buttons.is_empty(),
            "RealHumanTerminal must receive ZERO Agent clicks"
        );
    }

    // 8. AI commits Chinese text via real `zwp_text_input_v3` on the Agent seat!
    let obs2 = tool_json(&ai.call_tool("interaction_domain_observe", json!({})));
    let token2 = obs2["observation_token"].as_str().unwrap().to_owned();
    let act2 = tool_json(&ai.call_tool(
        "interaction_domain_act",
        json!({
            "target_window_id": editor_win_id.0,
            "observation_token": token2,
            "coordinate_space": "window_local",
            "actions": [
                {"type": "commit_text", "text": "你好 Tessera"}
            ]
        }),
    ));
    assert_eq!(act2["disposition"], "dispatched");

    let text_deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if editor_events.lock().unwrap().committed_texts == vec!["你好 Tessera"] {
            break;
        }
        assert!(
            Instant::now() < text_deadline,
            "RealWaylandEditor did not receive zwp_text_input_v3.commit_string: {:?}",
            *editor_events.lock().unwrap()
        );
        std::thread::sleep(Duration::from_millis(15));
    }
    assert!(
        human_events.lock().unwrap().committed_texts.is_empty(),
        "Human terminal must never receive Agent committed text"
    );

    // The real v3 wire values are authoritative, including sensitive hints on ordinary fields.
    use zwp_text_input_v3::{ContentHint as Hint, ContentPurpose as Purpose};
    for (hint, purpose, allowed) in [
        (Hint::empty(), Purpose::Password, false),
        (Hint::empty(), Purpose::Pin, false),
        (Hint::HiddenText, Purpose::Normal, false),
        (Hint::SensitiveData, Purpose::Normal, false),
        (Hint::empty(), Purpose::Date, true),
        (Hint::empty(), Purpose::Time, true),
    ] {
        let (tx, rx) = mpsc::channel();
        editor_cmd_tx
            .send(ClientCmd::SetContent(hint, purpose, tx))
            .unwrap();
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let obs = tool_json(&ai.call_tool("interaction_domain_observe", json!({})));
        let result = tool_json(&ai.call_tool(
            "interaction_domain_act",
            json!({
                "target_window_id": editor_win_id.0,
                "observation_token": obs["observation_token"],
                "coordinate_space": "window_local",
                "actions": [{"type":"commit_text","text": if allowed { "1" } else { "blocked" }}],
            }),
        ));
        assert_eq!(
            result["disposition"],
            if allowed { "dispatched" } else { "refused" },
            "{result}"
        );
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    while editor_events.lock().unwrap().committed_texts.len() < 3 {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        editor_events.lock().unwrap().committed_texts,
        ["你好 Tessera", "1", "1"]
    );

    // 9. ADR-0300: Real `wl_surface.set_input_region` (empty region) committed
    //    WITHOUT a new buffer must invalidate a pending `capture_pixel` click
    //    with ZERO stale deliveries on the real Wayland client!
    let cap_ir_resp = ai.call_tool("interaction_domain_capture", json!({}));
    let cap_ir = tool_json(&cap_ir_resp);
    let token_ir = cap_ir["observation_token"].as_str().unwrap().to_owned();
    let (ir_px, ir_py) = ai_vision_find_green_save_button(&cap_ir_resp);

    let (ack_tx, ack_rx) = mpsc::channel();
    editor_cmd_tx
        .send(ClientCmd::SetEmptyInputRegion(ack_tx))
        .unwrap();
    ack_rx.recv().unwrap();

    let buttons_before_stale = editor_events.lock().unwrap().pointer_buttons.len();
    let act_stale = tool_json(&ai.call_tool(
        "interaction_domain_act",
        json!({
            "target_window_id": editor_win_id.0,
            "observation_token": token_ir,
            "coordinate_space": "capture_pixel",
            "actions": [
                {"type": "click", "x": ir_px, "y": ir_py, "button": "left"}
            ]
        }),
    ));
    assert_eq!(act_stale["disposition"], "refused");
    assert_eq!(act_stale["refusal"]["reason"], "geometry_changed");
    assert_eq!(
        editor_events.lock().unwrap().pointer_buttons.len(),
        buttons_before_stale,
        "stale click after input_region change must produce ZERO Wayland button events"
    );

    // Restore full input region for reclaim-while-held test.
    let (ack_tx, ack_rx) = mpsc::channel();
    editor_cmd_tx
        .send(ClientCmd::RestoreFullInputRegion(ack_tx))
        .unwrap();
    ack_rx.recv().unwrap();

    // Lose the second Save reply at the stdio boundary. The editor has new
    // text but refuses to overwrite the first file. Never retry the action.
    let second_capture = ai.call_tool("interaction_domain_capture", json!({}));
    let (x, y) = ai_vision_find_green_save_button(&second_capture);
    let second = tool_json(&second_capture);
    ai.send_request(
        "tools/call",
        json!({
            "name": "interaction_domain_act",
            "arguments": {
                "target_window_id": editor_win_id.0,
                "observation_token": second["observation_token"],
                "coordinate_space": "capture_pixel",
                "actions": [{"type": "click", "x": x, "y": y, "button": "left"}]
            }
        }),
    );
    let deadline = Instant::now() + Duration::from_secs(2);
    while editor_events.lock().unwrap().saves.len() < 2 {
        assert!(Instant::now() < deadline, "second save was never attempted");
        std::thread::sleep(Duration::from_millis(5));
    }
    ai.kill_hard();
    // Exercise managed-domain recovery, PNG chunk/CRC32 integrity, and slow-reader
    // backpressure across two fresh bridge lifetimes before reconnecting.
    probe_managed_recovery(&ipc_socket, &runtime_dir, &data_dir, "real-wl-agent-1");
    let mut ai_reconnected =
        McpAiClient::spawn(&ipc_socket, &runtime_dir, &data_dir, "real-wl-agent-1");
    let lookup = tool_json(&ai_reconnected.call_tool(
        "interaction_domain_lookup",
        json!({ "action_id": action_id_1, "compositor_lifetime": cap["compositor_lifetime"] }),
    ));
    assert_eq!(lookup["disposition"]["status"], "dispatched");
    assert_eq!(
        lookup["disposition"]["receipt"]["compositor_lifetime"],
        cap["compositor_lifetime"]
    );
    assert_eq!(lookup["disposition"]["receipt"]["action_id"], action_id_1);

    let recovered = tool_json(&ai_reconnected.call_tool(
        "interaction_domain_lookup",
        json!({
            "action_id": second["action_id"], "compositor_lifetime": second["compositor_lifetime"]
        }),
    ));
    assert_eq!(recovered["disposition"]["status"], "dispatched");
    assert_eq!(
        editor_events.lock().unwrap().saves,
        [Ok(()), Err(std::io::ErrorKind::AlreadyExists)]
    );
    assert_eq!(
        std::fs::read(root.join("document.txt")).unwrap(),
        b"Draft\n"
    );

    // Exercise a complete drag and shortcut before reclaiming a held batch.
    let gesture = tool_json(&ai_reconnected.call_tool("interaction_domain_observe", json!({})));
    let dispatched = tool_json(&ai_reconnected.call_tool(
        "interaction_domain_act",
        json!({
            "target_window_id": editor_win_id.0,
            "observation_token": gesture["observation_token"],
            "coordinate_space": "window_local",
            "actions": [
                {"type":"pointer_button","x":210,"y":150,"state":"pressed","button":"left"},
                {"type":"pointer_move","x":320,"y":180},
                {"type":"pointer_button","state":"released","button":"left"},
                {"type":"key","state":"pressed","code":29},
                {"type":"key_press","code":30},
                {"type":"key","state":"released","code":29}
            ]
        }),
    ));
    assert_eq!(dispatched["disposition"], "dispatched");
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let events = editor_events.lock().unwrap();
        if events.keyboard_keys.len() >= 4 {
            assert_eq!(events.keyboard_keys, [(29, 1), (30, 1), (30, 0), (29, 0)]);
            assert_eq!(events.pointer_buttons, [(0x110, 1), (0x110, 0)].repeat(3));
            assert!(events.pointer_motions.contains(&(320.0, 180.0)));
            break;
        }
        drop(events);
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        human_events.lock().unwrap().keyboard_keys,
        [(35, 1), (35, 0), (23, 1), (23, 0)]
    );

    // 11. ADR-0299: Press button + hold Ctrl key on `RealWaylandEditor`, then
    //     reclaim ahead of queued input and assert balanced wire
    //     releases (`BTN_LEFT=0` and `KEY_LEFTCTRL=0`) arrive on the client!
    let obs_hold = tool_json(&ai_reconnected.call_tool("interaction_domain_observe", json!({})));
    let token_hold = obs_hold["observation_token"].as_str().unwrap().to_owned();
    let act_hold = tool_json(&ai_reconnected.call_tool(
        "interaction_domain_act",
        json!({
            "target_window_id": editor_win_id.0,
            "observation_token": token_hold,
            "coordinate_space": "window_local",
            "actions": [
                {"type": "pointer_button", "x": 210, "y": 150, "button": "left", "state": "pressed"},
                {"type": "key", "code": 29, "state": "pressed"}
            ]
        }),
    ));
    assert_eq!(act_hold["disposition"], "dispatched");

    let sync_clients = || {
        for client in [&editor_cmd_tx, &human_cmd_tx] {
            let (ack, rx) = mpsc::channel();
            client.send(ClientCmd::Sync(ack)).unwrap();
            rx.recv_timeout(Duration::from_secs(2))
                .expect("Wayland sync");
        }
    };
    sync_clients();
    {
        let editor = editor_events.lock().unwrap();
        assert_eq!(editor.pointer_buttons.last(), Some(&(0x110, 1)));
        assert_eq!(editor.keyboard_keys.last(), Some(&(29, 1)));
    }

    let queued = tool_json(&ai_reconnected.call_tool("interaction_domain_observe", json!({})));
    comp_tx.send(CompositorOp::ReclaimBeforeNextAction).unwrap();
    let blocked = tool_json(&ai_reconnected.call_tool(
        "interaction_domain_act",
        json!({
            "target_window_id":editor_win_id.0,"observation_token":queued["observation_token"],
            "coordinate_space":"window_local","actions":[{"type":"key_press","code":31}]
        }),
    ));
    assert_eq!(blocked["disposition"], "refused");
    let stale_wait = tool_json(&ai_reconnected.call_tool(
        "interaction_domain_wait",
        json!({
            "after_cursor":queued["view_cursor"],"timeout_ms":0,
            "predicate":{"type":"window_closed","window_id":editor_win_id.0}
        }),
    ));
    assert_eq!(stale_wait["outcome"]["status"], "gap");
    assert_eq!(
        handler
            .interaction_domains()
            .interaction_groups
            .iter()
            .find(|g| g.windows.contains(&editor_win_id))
            .unwrap()
            .control_interaction_domain,
        HUMAN_INTERACTION_DOMAIN
    );
    // A reset must neither be necessary for reclaim to release held input
    // nor emit duplicate releases. Fence both clients before each assertion.
    let assert_reclaimed = || {
        sync_clients();
        let editor = editor_events.lock().unwrap();
        assert_eq!(
            editor.keyboard_keys,
            [(29, 1), (30, 1), (30, 0), (29, 0), (29, 1), (29, 0)]
        );
        assert_eq!(editor.pointer_buttons, [(0x110, 1), (0x110, 0)].repeat(4));
        assert_eq!(
            human_events.lock().unwrap().keyboard_keys,
            [(35, 1), (35, 0), (23, 1), (23, 0)]
        );
    };
    assert_reclaimed();
    let reset = tool_json(&ai_reconnected.call_tool("interaction_domain_reset", json!({})));
    assert_eq!(reset["status"], "revoked");
    assert_reclaimed();
    let final_snap = handler.interaction_domains();
    assert_eq!(
        final_snap
            .interaction_groups
            .iter()
            .find(|g| g.windows.contains(&editor_win_id))
            .unwrap()
            .control_interaction_domain,
        HUMAN_INTERACTION_DOMAIN
    );

    // Tear down cleanly.
    drop(ai_reconnected);
    let _ = editor_cmd_tx.send(ClientCmd::Stop);
    let _ = human_cmd_tx.send(ClientCmd::Stop);
    editor_handle.join().unwrap();
    human_handle.join().unwrap();
    comp_tx.send(CompositorOp::Shutdown).unwrap();
    comp_handle.join().unwrap();
}

fn verify_png_chunks(png: &[u8]) {
    assert!(
        png.starts_with(b"\x89PNG\r\n\x1a\n"),
        "missing PNG signature"
    );
    let mut pos = 8;
    let mut has_idat = false;
    let mut last_kind = [0u8; 4];
    while pos + 12 <= png.len() {
        let size = u32::from_be_bytes(png[pos..pos + 4].try_into().unwrap()) as usize;
        let end = pos + size + 12;
        assert!(end <= png.len(), "truncated PNG chunk");
        let expected_crc = u32::from_be_bytes(png[end - 4..end].try_into().unwrap());
        assert_eq!(
            crc32(&png[pos + 4..end - 4]),
            expected_crc,
            "corrupt PNG chunk"
        );
        last_kind.copy_from_slice(&png[pos + 4..pos + 8]);
        if &last_kind == b"IDAT" && size > 0 {
            has_idat = true;
        }
        pos = end;
        if &last_kind == b"IEND" {
            break;
        }
    }
    assert!(
        has_idat && pos == png.len() && &last_kind == b"IEND",
        "incomplete PNG"
    );
}

fn probe_managed_recovery(ipc: &Path, runtime: &Path, data_dir: &Path, instance_id: &str) {
    use std::os::fd::AsRawFd;

    let trace_path = runtime.join("bridge.jsonl");
    let existing_lines = std::fs::read_to_string(&trace_path)
        .unwrap_or_default()
        .lines()
        .count();
    let mut previous_scene: Option<Value> = None;
    for _ in 0..2 {
        let mut bridge = McpAiClient::spawn(ipc, runtime, data_dir, instance_id);
        let _ = unsafe {
            libc::fcntl(
                bridge.stdout.get_ref().as_raw_fd(),
                libc::F_SETPIPE_SZ,
                4096,
            )
        };
        let status = tool_json(&bridge.call_tool("interaction_domain_status", json!({})));
        assert_eq!(status["managed"], true);
        assert_eq!(status["interaction_domain"]["state"], "active");
        let domain = status["interaction_domain"]["id"].as_u64().unwrap();
        let groups = status["interaction_groups"].as_array().unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0]["control_interaction_domain"], domain);
        let group_windows = groups[0]["windows"].as_array().unwrap();
        assert_eq!(group_windows.len(), 1);
        let window_id = group_windows[0].as_u64().unwrap();

        bridge.send_request(
            "tools/call",
            json!({"name": "interaction_domain_capture", "arguments": {}}),
        );
        assert!(!bridge.stdout.fill_buf().unwrap().is_empty());
        std::thread::sleep(Duration::from_millis(300));
        let capture_resp = bridge.receive_response();
        let capture = tool_json(&capture_resp);
        assert_eq!(capture["interaction_domain_id"], domain);
        let windows = capture["windows"].as_array().unwrap();
        let placements = capture["placements"].as_array().unwrap();
        assert_eq!(windows.len(), 1);
        assert_eq!(placements.len(), 1);
        assert_eq!(placements[0]["window"], window_id);
        assert_eq!(windows[0]["id"], window_id);
        assert_eq!(windows[0]["enabled"], true);
        assert_eq!(windows[0]["visible"], true);
        assert_eq!(windows[0]["read_only"], false);

        let image = capture_resp["result"]["content"]
            .as_array()
            .unwrap()
            .iter()
            .find(|part| part["type"] == "image")
            .unwrap();
        assert_eq!(image["mimeType"], "image/png");
        let png = decode_base64(image["data"].as_str().unwrap());
        assert_eq!(capture["image_bytes"].as_u64().unwrap() as usize, png.len());
        verify_png_chunks(&png);

        let scene_key = json!([
            domain,
            window_id,
            capture["compositor_lifetime"],
            capture["width"],
            capture["height"],
            capture["scale_milli"],
            placements[0],
        ]);
        if let Some(prev) = &previous_scene {
            assert_eq!(prev, &scene_key, "recovered a different scene");
        }
        previous_scene = Some(scene_key);
        bridge.finish();
    }

    let all_lines = std::fs::read_to_string(&trace_path).unwrap();
    let probe_events: Vec<Value> = all_lines
        .lines()
        .skip(existing_lines)
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(
        probe_events.len(),
        4,
        "expected two status + two capture trace events"
    );
    for (idx, event) in probe_events.iter().enumerate() {
        assert_eq!(event["format"], "tessera-mcp-v1");
        assert_eq!(event["written"], true);
        assert_eq!(event["outcome"], "ok");
        if idx % 2 == 0 {
            assert_eq!(event["tool"], "interaction_domain_status");
        } else {
            assert_eq!(event["tool"], "interaction_domain_capture");
            assert_eq!(event["attached"], true);
            assert!(event["image_bytes"].as_u64().unwrap() > 0);
            assert!(
                event["write_us"].as_u64().unwrap() >= 250_000,
                "capture did not block on slow reader"
            );
        }
    }
}

#[test]
fn desktop_handoff_routes_only_to_the_topmost_focused_client() {
    use tessera_authority::interaction_domain::HUMAN_SEAT;
    use tessera_desktop::output::{
        OutputGeometry, OutputInfo, OutputKind, OutputMode, OutputRole, OutputRoleSource, Scale,
    };
    use tessera_primitives::{Point, Transform, input::SyntheticInputAction as Action};
    let scratch = tempfile::tempdir().unwrap();
    let mut server = {
        let _env = crate::common::env::EnvGuard::set("XDG_RUNTIME_DIR", scratch.path());
        WaylandServer::new().unwrap()
    };
    server.set_runtime_dir(scratch.path().to_path_buf());
    server.set_outputs(vec![OutputInfo {
        connector: "TEST-1".into(),
        geometry: OutputGeometry {
            mode: OutputMode {
                width: 1920,
                height: 1080,
                refresh_mhz: 60000,
            },
            scale: Scale::IDENTITY,
            transform: Transform::Normal,
            logical_origin: Point { x: 0, y: 0 },
            logical_size_override: None,
        },
        kind: OutputKind::External,
        available_modes: vec![],
        color_caps: Default::default(),
        role: OutputRole::Extend,
        role_source: OutputRoleSource::Auto,
        vrr: Default::default(),
        scanout_device: Default::default(),
    }]);
    let main = server.output_infos()[0].clone();
    let mut left = main.clone();
    left.connector = "TEST-2".into();
    left.geometry.scale = Scale(1.5);
    left.geometry.logical_origin = Point { x: -1480, y: 0 };
    server.set_display_topology(tessera_desktop::output::DisplayTopology::Extend);
    server.set_outputs(vec![main, left]);
    server.set_output_policies(
        [(
            "TEST-2".into(),
            tessera_desktop::output::OutputPolicy {
                position: Some(Point { x: -1480, y: 0 }),
                scale: Some(1.5),
                ..Default::default()
            },
        )]
        .into(),
    );
    assert_eq!(
        server
            .output_infos()
            .iter()
            .find(|o| o.connector == "TEST-2")
            .unwrap()
            .geometry
            .logical_rect(),
        Rect::new(-1480, 0, 1280, 720)
    );
    let socket = scratch.path().join(server.socket());
    let (a_tx, a_rx) = mpsc::channel();
    let (b_tx, b_rx) = mpsc::channel();
    let (a_events, a_thread) =
        spawn_real_wayland_client(socket.clone(), "Under", "test.under", None, a_rx);
    let (b_events, b_thread) = spawn_real_wayland_client(socket, "Over", "test.over", None, b_rx);
    let pump = |server: &mut WaylandServer, ready: &dyn Fn(&WaylandServer) -> bool| {
        let until = Instant::now() + Duration::from_secs(4);
        while !ready(server) {
            assert!(Instant::now() < until, "Wayland client did not settle");
            server.dispatch();
            server.send_frame_callbacks(
                server.monotonic_ms(),
                tessera_wayland::PresentedSurfaces::All,
            );
            server.presentation_complete();
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    pump(&mut server, &|s| {
        s.derive_visible_windows(None).windows.len() == 2
    });
    let scene = server.derive_visible_windows(None);
    let find = |title| {
        scene
            .windows
            .iter()
            .find(|w| w.title.as_deref() == Some(title))
            .unwrap()
            .id
    };
    let (under, over) = (find("Under"), find("Over"));
    for window in [under, over] {
        server.set_window_geometry(window, Rect::new(120, 100, 800, 600));
    }
    server.focus_surface_by_id(over);
    let click = Action::Click {
        position: Point { x: 120, y: 120 },
        button: 0x110,
    };
    let key = Action::KeyPress { code: 30 };
    assert!(server.prepare_desktop_input(under, &[click]).is_none());
    assert!(server.prepare_desktop_input(under, &[key]).is_none());
    let events = server
        .prepare_desktop_input(over, &[click, key])
        .expect("actionable foreground");
    server
        .forward_agent_input_to(HUMAN_SEAT, over, &events)
        .unwrap();
    for tx in [&a_tx, &b_tx] {
        let (ack, rx) = mpsc::channel();
        tx.send(ClientCmd::Sync(ack)).unwrap();
        pump(&mut server, &|_| rx.try_recv().is_ok());
    }
    assert!(a_events.lock().unwrap().pointer_buttons.is_empty());
    assert!(a_events.lock().unwrap().keyboard_keys.is_empty());
    assert_eq!(
        b_events.lock().unwrap().pointer_buttons,
        [(0x110, 1), (0x110, 0)]
    );
    assert_eq!(b_events.lock().unwrap().keyboard_keys, [(30, 1), (30, 0)]);
    server.focus_surface_by_id(under);
    assert!(server.prepare_desktop_input(over, &[click]).is_none());
    assert!(server.prepare_desktop_input(over, &[key]).is_none());
    // Window-local coordinates become signed logical coordinates exactly
    // once, independent of the physical pixel scale of the left monitor.
    server.set_window_geometry(under, Rect::new(-1200, 80, 800, 600));
    let events = server.prepare_desktop_input(under, &[click, key]).unwrap();
    assert!(
        matches!(events[0], tessera_primitives::input::InputEvent::PointerMotion {x, y, ..} if x == -1080.0 && y == 200.0)
    );
    // A spanning window can intersect a screen even when the exact point
    // falls in the 200-unit gap between the two logical output rectangles.
    server.set_window_geometry(under, Rect::new(-250, 80, 800, 600));
    assert!(server.prepare_desktop_input(under, &[click]).is_none());
    assert!(server.prepare_desktop_input(under, &[key]).is_some());
    server.set_window_geometry(under, Rect::new(-1200, 800, 800, 600));
    assert_eq!(server.focused_toplevel_id(), Some(under));
    assert!(server.prepare_desktop_input(under, &[key]).is_none());
    a_tx.send(ClientCmd::Stop).unwrap();
    b_tx.send(ClientCmd::Stop).unwrap();
    a_thread.join().unwrap();
    b_thread.join().unwrap();
}
