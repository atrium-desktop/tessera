//! A controlled SHM producer for both socket-pair tests and live benchmarks.
//! F maps or replaces a whole frame. Only full frames can stream (f).
//! P is a single centered damage probe for the private overlap test.
//! ? reads the counter without committing or resetting the stream deadline.
//! Acknowledgements return the cumulative commit count, never a time estimate.
use super::action::Action;
use super::*;
use std::os::unix::net::UnixStream;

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
    let control = UnixStream::connect(socket)?;
    let client = controlled::Client::open(&role, (width, height), false)?;
    let qh = client.queue.handle();
    let shm = &client.shm;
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
    let mut pixels = vec![0; bytes as usize];
    client.drive(control, 60, move |client, action, serial| {
        if action == Action::Pause {
            return Ok(());
        }
        if !matches!(action, Action::Frame | Action::Play | Action::Patch) {
            return Err("unsupported damage command".into());
        }
        let state = &mut client.state;
        let surface = &client.root;
        let queue = &mut client.queue;
        while state.busy.iter().all(|busy| *busy) && !state.closed {
            queue.blocking_dispatch(state)?;
        }
        if state.closed {
            return Err("closed waiting for buffer release".into());
        }
        let slot = state
            .busy
            .iter()
            .position(|busy| !*busy)
            .ok_or("no released buffer")?;

        let patch = action == Action::Patch;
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
        Ok(())
    })
}
