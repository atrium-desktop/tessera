//! A controlled SHM producer for both socket-pair tests and live benchmarks.
//! F maps or replaces a whole frame. Only full frames can stream (f).
//! P is a single centered damage probe for the private overlap test.
//! ? reads the counter without committing or resetting the stream deadline.
//! Acknowledgements return the cumulative commit count, never a time estimate.
use super::*;
use std::io::{ErrorKind, Read};
use std::os::unix::net::UnixStream;
use std::time::Instant;

pub(super) fn run(mut args: impl Iterator<Item = String>) -> Result<(), Box<dyn Error>> {
    let role = args.next().ok_or("missing role")?;
    let width: i32 = args.next().ok_or("missing width")?.parse()?;
    let height: i32 = args.next().ok_or("missing height")?.parse()?;
    let socket = args.next().ok_or("missing control socket")?;
    if args.next().is_some()
        || !matches!(role.as_str(), "Pattern" | "Cover")
        || width < 32
        || height < 32
        || i64::from(width) * i64::from(height) > 16_777_216
    {
        return Err("expected Pattern or Cover and a valid size up to 16 megapixels".into());
    }
    let mut control = UnixStream::connect(socket)?;
    let conn = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
    let qh = queue.handle();
    let compositor: wl_compositor::WlCompositor = globals.bind(&qh, 1..=1, ())?;
    let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ())?;
    let wm: xdg_wm_base::XdgWmBase = globals.bind(&qh, 1..=1, ())?;
    let surface = compositor.create_surface(&qh, ());
    let xdg = wm.get_xdg_surface(&surface, &qh, ());
    let window = xdg.get_toplevel(&qh, ());
    window.set_app_id(format!("org.tessera.{role}"));
    window.set_title(format!("Tessera {role}"));
    window.set_min_size(width, height);
    window.set_max_size(width, height);
    let bytes = width * height * 4;
    let file = tempfile::tempfile()?;
    file.set_len(bytes as u64 * BUFFERS as u64)?;
    let pool = shm.create_pool(file.as_fd(), bytes * BUFFERS as i32, &qh, ());
    let buffers = (0..BUFFERS)
        .map(|i| {
            pool.create_buffer(
                i as i32 * bytes,
                width,
                height,
                width * 4,
                wl_shm::Format::Xrgb8888,
                &qh,
                i,
            )
        })
        .collect::<Vec<_>>();
    pool.destroy();
    let mut state = State::default();
    surface.commit();
    while !state.configured && !state.closed {
        queue.blocking_dispatch(&mut state)?;
    }
    let period = Duration::from_secs_f64(1.0 / 60.0);
    let mut deadline = Instant::now();
    let mut mode = b'i';
    let mut serial = 0_u64;
    let mut pixels = vec![0; bytes as usize];
    while !state.closed {
        // An idle scene still responds to pings and releases. No surface
        // commit or frame callback is issued until the next command.
        let timeout = if mode == b'i' {
            Duration::from_millis(250)
        } else {
            deadline
                .saturating_duration_since(Instant::now())
                .max(Duration::from_micros(1))
        };
        control.set_read_timeout(Some(timeout))?;
        let mut cmd = [0];
        let received = match control.read_exact(&mut cmd) {
            Ok(()) => true,
            Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => false,
            Err(e) if e.kind() == ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e.into()),
        };
        if received {
            match cmd[0] {
                b'q' => break,
                b'?' => {
                    queue.roundtrip(&mut state)?;
                    control.write_all(&serial.to_be_bytes())?;
                    continue;
                }
                b'F' | b'f' | b'i' => mode = cmd[0],
                b'P' if serial > 0 => mode = b'P',
                _ => return Err("expected F/f, ?, i, q or P after mapping".into()),
            }
            deadline = Instant::now();
        }
        if mode != b'i' {
            while state.busy.iter().all(|busy| *busy) && !state.closed {
                queue.blocking_dispatch(&mut state)?;
            }
            if state.closed {
                break;
            }
            let slot = state
                .busy
                .iter()
                .position(|busy| !*busy)
                .ok_or("no released buffer")?;
            serial += 1;
            let patch = mode == b'P';
            let value = 32 + (serial % 192) as u8;
            let offset = slot as u64 * bytes as u64;
            // The image is authoritative across buffer rotation. A probe
            // changes only the reported pixels relative to the last commit.
            let (x, y, w, h) = if patch {
                let x = (width - 32) / 2;
                let y = (height - 32) / 2;
                for row in y..y + 32 {
                    let start = ((row * width + x) * 4) as usize;
                    pixels[start..start + 32 * 4].fill(value);
                }
                (x, y, 32, 32)
            } else {
                pixels.fill(value);
                (0, 0, width, height)
            };
            file.write_all_at(&pixels, offset)?;
            surface.attach(Some(&buffers[slot]), 0, 0);
            surface.damage(x, y, w, h);
            state.busy[slot] = true;
            surface.commit();
            if mode.is_ascii_uppercase() {
                mode = b'i';
            }
            deadline = (deadline + period).max(Instant::now());
        }
        queue.roundtrip(&mut state)?;
        if received {
            control.write_all(&serial.to_be_bytes())?;
        }
    }
    Ok(())
}
