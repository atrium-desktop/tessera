//! A fixed-size, frame-callback-paced xdg toplevel. Each commit carries a new
//! picture and exactly one presentation feedback object. Traces are written
//! after the last feedback so stdout cannot stall the measured animation.

use std::error::Error;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::os::{fd::AsFd, unix::fs::FileExt};
use std::time::Duration;

use serde_json::json;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{
    wl_buffer, wl_callback, wl_compositor, wl_registry, wl_shm, wl_shm_pool, wl_surface,
};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, delegate_noop};
use wayland_protocols::wp::presentation_time::client::{wp_presentation, wp_presentation_feedback};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};

mod action;
#[cfg(feature = "native")]
mod control;
mod controlled;
#[cfg(feature = "native")]
mod presentation;
mod scene;

const APP_ID: &str = "org.tessera.WindowPace";
const WIDTH: usize = 256;
const HEIGHT: usize = 128;
const BUFFERS: usize = 3;
const BYTES: usize = WIDTH * HEIGHT * 4;
const STRIPE_Y: usize = 48;
const STRIPE_HEIGHT: usize = 24;
const BITS: usize = 20;

fn monotonic_ns() -> u64 {
    let mut stamp = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: stamp is writable and CLOCK_MONOTONIC is a Linux POSIX clock.
    assert_eq!(
        unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut stamp) },
        0
    );
    stamp.tv_sec as u64 * 1_000_000_000 + stamp.tv_nsec as u64
}

struct Presented {
    stamp_ns: u64,
    sequence: u64,
    refresh_ns: u32,
}

struct Sample {
    trigger_ns: u64,
    commit_ns: u64,
    feedback: u32,
    received_ns: Option<u64>,
    presented: Option<Presented>,
}

#[derive(Default)]
struct State {
    configured: bool,
    closed: bool,
    trigger_ns: Option<u64>,
    busy: [bool; BUFFERS],
    clock_id: Option<u32>,
    samples: Vec<Sample>,
    completed: usize,
}

delegate_noop!(State: ignore wl_compositor::WlCompositor);
delegate_noop!(State: ignore wl_surface::WlSurface);
delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: ignore wl_shm_pool::WlShmPool);

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for State {
    fn event(
        _: &mut Self,
        base: &xdg_wm_base::XdgWmBase,
        event: xdg_wm_base::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            base.pong(serial);
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, ()> for State {
    fn event(
        state: &mut Self,
        surface: &xdg_surface::XdgSurface,
        event: xdg_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            surface.ack_configure(serial);
            if !state.configured {
                state.configured = true;
                state.trigger_ns = Some(monotonic_ns());
            }
        }
    }
}

impl Dispatch<xdg_toplevel::XdgToplevel, ()> for State {
    fn event(
        state: &mut Self,
        _: &xdg_toplevel::XdgToplevel,
        event: xdg_toplevel::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_toplevel::Event::Close = event {
            state.closed = true;
        }
    }
}

impl Dispatch<wl_callback::WlCallback, ()> for State {
    fn event(
        state: &mut Self,
        _: &wl_callback::WlCallback,
        _: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        state.trigger_ns = Some(monotonic_ns());
    }
}

impl Dispatch<wl_buffer::WlBuffer, usize> for State {
    fn event(
        state: &mut Self,
        _: &wl_buffer::WlBuffer,
        _: wl_buffer::Event,
        slot: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        state.busy[*slot] = false;
    }
}

impl Dispatch<wp_presentation::WpPresentation, ()> for State {
    fn event(
        state: &mut Self,
        _: &wp_presentation::WpPresentation,
        event: wp_presentation::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_presentation::Event::ClockId { clk_id } = event {
            state.clock_id = Some(clk_id);
        }
    }
}

impl Dispatch<wp_presentation_feedback::WpPresentationFeedback, usize> for State {
    fn event(
        state: &mut Self,
        _: &wp_presentation_feedback::WpPresentationFeedback,
        event: wp_presentation_feedback::Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let sample = &mut state.samples[*index];
        sample.presented = match event {
            wp_presentation_feedback::Event::Presented {
                tv_sec_hi,
                tv_sec_lo,
                tv_nsec,
                refresh,
                seq_hi,
                seq_lo,
                ..
            } => Some(Presented {
                stamp_ns: ((u64::from(tv_sec_hi) << 32) | u64::from(tv_sec_lo)) * 1_000_000_000
                    + u64::from(tv_nsec),
                sequence: (u64::from(seq_hi) << 32) | u64::from(seq_lo),
                refresh_ns: refresh,
            }),
            wp_presentation_feedback::Event::Discarded => None,
            _ => return, // sync_output precedes the terminal event.
        };
        sample.received_ns = Some(monotonic_ns());
        state.completed += 1;
    }
}

struct Canvas {
    file: File,
    buffers: Vec<wl_buffer::WlBuffer>,
    stripe: Vec<u8>,
}

impl Canvas {
    fn new(shm: &wl_shm::WlShm, qh: &QueueHandle<State>) -> Result<Self, Box<dyn Error>> {
        let file = tempfile::tempfile_in(
            std::env::var_os("XDG_RUNTIME_DIR").ok_or("missing XDG_RUNTIME_DIR")?,
        )?;
        file.set_len((BUFFERS * BYTES) as u64)?;
        let pool = shm.create_pool(file.as_fd(), (BUFFERS * BYTES) as i32, qh, ());
        let background = vec![0x22; BYTES];
        let mut buffers = Vec::new();
        for slot in 0..BUFFERS {
            file.write_all_at(&background, (slot * BYTES) as u64)?;
            buffers.push(pool.create_buffer(
                (slot * BYTES) as i32,
                WIDTH as i32,
                HEIGHT as i32,
                (WIDTH * 4) as i32,
                wl_shm::Format::Xrgb8888,
                qh,
                slot,
            ));
        }
        pool.destroy();
        Ok(Self {
            file,
            buffers,
            stripe: vec![0x22; WIDTH * STRIPE_HEIGHT * 4],
        })
    }

    fn draw(&mut self, slot: usize, serial: usize) -> std::io::Result<()> {
        for row in self.stripe.chunks_exact_mut(WIDTH * 4) {
            for bit in 0..BITS {
                let x = 16 + bit * 10;
                row[x * 4..(x + 8) * 4].fill(if serial & (1 << bit) == 0 { 0 } else { 255 });
            }
        }
        self.file
            .write_all_at(&self.stripe, (slot * BYTES + STRIPE_Y * WIDTH * 4) as u64)
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut frames = 241;
    let mut stall_at = None;
    let mut replace_at = None;
    let mut args = std::env::args().skip(1).peekable();
    #[cfg(feature = "native")]
    if args.next_if(|s| s == "--presentation").is_some() {
        return presentation::run(args);
    }
    if args.next_if(|s| s == "--scene").is_some() {
        return scene::run(args);
    }
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--frames" => frames = args.next().ok_or("missing frame count")?.parse::<usize>()?,
            "--replace-at" => {
                replace_at = Some(
                    args.next()
                        .ok_or("missing replacement frame")?
                        .parse::<usize>()?,
                )
            }
            "--stall-at" => {
                stall_at = Some(args.next().ok_or("missing stall frame")?.parse::<usize>()?)
            }
            "--help" | "-h" => {
                println!(
                    "tessera-window-pace [--frames N] [--stall-at FRAME | --replace-at FRAME]\ntessera-window-pace --scene Pattern|Cover WIDTH HEIGHT SOCKET\nEmits a JSONL capture after N numbered wl_shm frames. --stall-at delays one commit by 25 ms."
                );
                return Ok(());
            }
            _ => return Err(format!("unknown argument {arg}").into()),
        }
    }
    if !(2..(1 << BITS)).contains(&frames) || stall_at.is_some_and(|n| !(2..=frames).contains(&n)) {
        return Err("require 2..1048575 frames and a stall frame in 2..=frames".into());
    }

    if replace_at.is_some_and(|n| !(2..=frames).contains(&n) || stall_at.is_some()) {
        return Err("require one replacement in 2..=frames without a stall".into());
    }
    let conn = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
    let qh = queue.handle();
    let compositor: wl_compositor::WlCompositor = globals.bind(&qh, 1..=1, ())?;
    let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ())?;
    let wm: xdg_wm_base::XdgWmBase = globals.bind(&qh, 1..=1, ())?;
    let presentation: wp_presentation::WpPresentation = globals.bind(&qh, 1..=1, ())?;
    let create = |app: &str| {
        let surface = compositor.create_surface(&qh, ());
        let xdg = wm.get_xdg_surface(&surface, &qh, ());
        let window = xdg.get_toplevel(&qh, ());
        window.set_app_id(app.into());
        window.set_title("Tessera Window Pace".into());
        window.set_min_size(WIDTH as i32, HEIGHT as i32);
        window.set_max_size(WIDTH as i32, HEIGHT as i32);
        (surface, xdg, window)
    };
    // Configure the successor without a buffer. Its first map and the old
    // role's destruction will share a single client flush.
    let mut successor = if replace_at.is_some() {
        let next = create("org.tessera.ReplaceAfter");
        next.0.commit();
        let mut pending = State::default();
        while !pending.configured && !pending.closed {
            queue.blocking_dispatch(&mut pending)?;
        }
        if pending.closed {
            return Err("replacement closed before configure".into());
        }
        Some((next, pending.clock_id))
    } else {
        None
    };
    let app = if replace_at.is_some() {
        "org.tessera.ReplaceBefore"
    } else {
        APP_ID
    };
    let (mut surface, xdg, window) = create(app);
    let original_id = surface.id().protocol_id();
    let mut canvas = Canvas::new(&shm, &qh)?;
    let mut state = State {
        clock_id: successor.as_ref().and_then(|(_, clock)| *clock),
        samples: Vec::with_capacity(frames),
        ..State::default()
    };
    surface.commit();
    let recording = (|| -> Result<(), Box<dyn Error>> {
        while state.completed < frames {
            queue.blocking_dispatch(&mut state)?;
            if state.closed {
                return Err("window closed before all frames received feedback".into());
            }
            if let (Some(trigger_ns), Some(slot)) =
                (state.trigger_ns, state.busy.iter().position(|busy| !busy))
            {
                state.trigger_ns = None;
                let index = state.samples.len();
                let serial = index + 1;
                if stall_at == Some(serial) {
                    std::thread::sleep(Duration::from_millis(25));
                }
                canvas.draw(slot, serial)?;
                if replace_at == Some(serial) {
                    let ((next, _, _), _) = successor.take().ok_or("missing successor")?;
                    window.destroy();
                    xdg.destroy();
                    surface.destroy();
                    surface = next;
                }
                surface.attach(Some(&canvas.buffers[slot]), 0, 0);
                if index == 0 || replace_at == Some(serial) {
                    surface.damage(0, 0, WIDTH as i32, HEIGHT as i32);
                } else {
                    surface.damage(
                        16,
                        STRIPE_Y as i32,
                        (BITS * 10) as i32,
                        STRIPE_HEIGHT as i32,
                    );
                }
                if serial < frames {
                    surface.frame(&qh, ());
                }
                let feedback = presentation.feedback(&surface, &qh, index);
                state.samples.push(Sample {
                    trigger_ns,
                    commit_ns: monotonic_ns(),
                    feedback: feedback.id().protocol_id(),
                    received_ns: None,
                    presented: None,
                });
                state.busy[slot] = true;
                surface.commit();
                conn.flush()?;
            }
        }
        Ok(())
    })();

    // A close or a disconnect also preserves every submitted frame, including
    // outstanding feedback. The runner can recover this evidence on timeout.
    let mut out = BufWriter::new(std::io::stdout().lock());
    writeln!(
        out,
        "{}",
        json!({"format":"tessera-window-pace-v1", "app_id":app, "replace_at":replace_at,
        "surface":original_id, "clock_id":state.clock_id, "frames":frames, "stall_at":stall_at,
        "submitted":state.samples.len(), "completed":state.completed})
    )?;
    for (index, s) in state.samples.iter().enumerate() {
        writeln!(
            out,
            "{}",
            json!({"serial":index+1, "trigger_ns":s.trigger_ns, "commit_ns":s.commit_ns,
            "feedback":s.feedback, "received_ns":s.received_ns, "feedback_ns":s.presented.as_ref().map(|p|p.stamp_ns),
            "sequence":s.presented.as_ref().map(|p|p.sequence), "refresh_ns":s.presented.as_ref().map(|p|p.refresh_ns)})
        )?;
    }
    out.flush()?;
    recording?;
    if state.clock_id != Some(libc::CLOCK_MONOTONIC as u32) {
        return Err("wp_presentation did not advertise CLOCK_MONOTONIC".into());
    }
    if state.samples.iter().any(|s| s.presented.is_none()) {
        return Err("presentation feedback discarded".into());
    }
    Ok(())
}
