//! Immutable linear images. CPU writes finish before PRIME export. Never
//! reuse backing storage for a different picture while a reader may hold it.
use super::*;
use drm::buffer::{Buffer, DrmFourcc};
use drm::control::Device as ControlDevice;
use std::os::fd::BorrowedFd;
use wayland_protocols::wp::linux_dmabuf::zv1::client::{
    zwp_linux_buffer_params_v1::{Flags, ZwpLinuxBufferParamsV1},
    zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
};

delegate_noop!(State: ignore ZwpLinuxDmabufV1);
delegate_noop!(State: ignore ZwpLinuxBufferParamsV1);

struct Card(File);
impl AsFd for Card {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}
impl drm::Device for Card {}
impl ControlDevice for Card {}

pub(super) fn shm(
    pool_owner: &wl_shm::WlShm,
    qh: &QueueHandle<State>,
    size: (i32, i32),
    pixels: &[u8],
) -> Result<wl_buffer::WlBuffer, Box<dyn Error>> {
    let (w, h) = size;
    let file = tempfile::tempfile()?;
    file.write_all_at(pixels, 0)?;
    let pool = pool_owner.create_pool(file.as_fd(), pixels.len().try_into()?, qh, ());
    let buffer = pool.create_buffer(0, w, h, w * 4, wl_shm::Format::Argb8888, qh, 0);
    pool.destroy();
    Ok(buffer)
}

pub(super) fn pictures(
    globals: &wayland_client::globals::GlobalList,
    qh: &QueueHandle<State>,
    shm_owner: &wl_shm::WlShm,
    format: Format,
    path: Option<&std::path::Path>,
    size: (i32, i32),
) -> Result<Vec<wl_buffer::WlBuffer>, Box<dyn Error>> {
    let (w, h) = size;
    let (fourcc, bpp) = match format {
        Format::Shm | Format::Xr24 => (*b"XR24", 4),
        Format::Nv12 => (*b"NV12", 1),
        Format::P010 => (*b"P010", 2),
    };
    let exporter = if format == Format::Shm {
        None
    } else {
        let card = Card(
            File::options()
                .read(true)
                .write(true)
                .open(path.ok_or("DMA-BUF requires --card")?)?,
        );
        let dmabuf: ZwpLinuxDmabufV1 = globals.bind(qh, 3..=3, ())?;
        Some((card, dmabuf))
    };
    let rows = if bpp == 4 { h } else { h + h / 2 };
    let stride = (w * bpp) as usize;
    let mut frames = Vec::new();
    for phase in 0..8 {
        // BT.709 limited red reference strip, then a moving bright bar.
        // P010 stores ten bits left-aligned, so an 8-bit code occupies byte 1.
        let mut pixels = vec![0; stride * rows as usize];
        for (y, row) in pixels.chunks_exact_mut(stride).enumerate() {
            for (x, p) in row.chunks_exact_mut(bpp as usize).enumerate() {
                let bright = x * 8 / w as usize == phase;
                let code = if y < 24 {
                    63
                } else if (h as usize..h as usize + 12).contains(&y) {
                    [102, 240][x % 2]
                } else if y >= h as usize {
                    128
                } else if bright {
                    235
                } else {
                    16
                };
                if bpp == 4 {
                    p.fill(if bright { 255 } else { 0 });
                    p[3] = 255;
                    if y < 24 {
                        p.copy_from_slice(&[0, 0, 255, 255]);
                    }
                } else {
                    p[bpp as usize - 1] = code;
                }
            }
        }
        let Some((card, dmabuf)) = &exporter else {
            frames.push(shm(shm_owner, qh, size, &pixels)?);
            continue;
        };
        // A dumb BO supplies bytes only. The Wayland planes below describe
        // their actual format and share a single linear allocation.
        let mut bo = card.create_dumb_buffer(
            (stride.div_ceil(4) as u32, rows as u32),
            DrmFourcc::Xrgb8888,
            32,
        )?;
        let pitch = bo.pitch();
        {
            let mut map = card.map_dumb_buffer(&mut bo)?;
            if pitch < stride as u32 || map.len() < pitch as usize * rows as usize {
                return Err("short dumb allocation".into());
            }
            for (dst, src) in map
                .chunks_exact_mut(pitch as usize)
                .zip(pixels.chunks_exact(stride))
            {
                dst[..stride].copy_from_slice(src);
            }
        }
        let fd = card.buffer_to_prime_fd(bo.handle(), (libc::O_CLOEXEC | libc::O_RDWR) as u32)?;
        card.destroy_dumb_buffer(bo)?;
        let params = dmabuf.create_params(qh, ());
        params.add(fd.as_fd(), 0, 0, pitch, 0, 0);
        if bpp != 4 {
            params.add(
                fd.as_fd(),
                1,
                pitch.checked_mul(h as u32).ok_or("plane offset overflow")?,
                pitch,
                0,
                0,
            );
        }
        frames.push(params.create_immed(w, h, u32::from_le_bytes(fourcc), Flags::empty(), qh, 0));
        params.destroy();
    }
    Ok(frames)
}
