//! CPU-populated, immutable BGRA images for the Vulkan sampler. The DRM
//! exporter owns and populates the pages before the render device sees them.

use super::{BasicDevice, Buffer, ControlDevice, DrmBackend, DrmFourcc, DrmModifier};
use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};

pub struct LinearImageAllocator(PixelCard);

struct PixelCard(OwnedFd);

impl AsFd for PixelCard {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}
impl BasicDevice for PixelCard {}
impl ControlDevice for PixelCard {}

impl DrmBackend {
    /// Reuse the seat-selected render card. Only offer this path when Vulkan
    /// can sample its linear, single-plane ARGB8888 buffers.
    pub fn linear_image_allocator(
        &self,
        device: &optics_gfx::Device,
    ) -> Option<LinearImageAllocator> {
        let modifiers = optics_gfx::dmabuf_format_modifiers(device, optics_gfx::Format::Bgra8Unorm);
        if !modifiers.contains(&u64::from(DrmModifier::Linear)) {
            return None;
        }
        Some(LinearImageAllocator(PixelCard(
            self.card.as_ref()?.as_fd().try_clone_to_owned().ok()?,
        )))
    }
}

impl LinearImageAllocator {
    /// Imports a fully populated buffer into the graphics queue. The caller
    /// can use a normal sampled-image upload if the driver's exporter refuses.
    pub fn sampled_bgra(
        &self,
        device: &optics_gfx::Device,
        width: u32,
        height: u32,
        pixels: &[u8],
    ) -> Result<optics_gfx::Image, Box<dyn std::error::Error>> {
        let row_bytes = (width as usize)
            .checked_mul(4)
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        if row_bytes == 0
            || height == 0
            || row_bytes.checked_mul(height as usize) != Some(pixels.len())
        {
            return Err(io::Error::from(io::ErrorKind::InvalidInput).into());
        }
        let mut buffer = self
            .0
            .create_dumb_buffer((width, height), DrmFourcc::Argb8888, 32)?;
        let stride = buffer.pitch();
        let plane = (|| -> io::Result<_> {
            let fd = self
                .0
                .buffer_to_prime_fd(buffer.handle(), (libc::O_CLOEXEC | libc::O_RDWR) as u32)?;
            let mut mapping = self.0.map_dumb_buffer(&mut buffer)?;
            let pitch = stride as usize;
            if pitch < row_bytes
                || pitch
                    .checked_mul(height as usize)
                    .is_none_or(|len| len > mapping.len())
            {
                return Err(io::ErrorKind::InvalidData.into());
            }
            sync_cpu_write(fd.as_fd(), false)?;
            for (dst, src) in mapping
                .chunks_exact_mut(pitch)
                .zip(pixels.chunks_exact(row_bytes))
            {
                // SAFETY: `pitch >= row_bytes` is checked above, `src` has exact
                // length `row_bytes`, and the DRM dumb-buffer mapping is disjoint
                // from the caller's pixel slice.
                unsafe {
                    std::ptr::copy_nonoverlapping(src.as_ptr(), dst.as_mut_ptr(), row_bytes);
                }
            }
            sync_cpu_write(fd.as_fd(), true)?;
            Ok(optics_gfx::DmabufPlane {
                fd,
                offset: 0,
                stride,
            })
        })();
        // The PRIME fd owns the storage independently. Close the GEM handle
        // also on map, export or cache-synchronization errors.
        self.0.destroy_dumb_buffer(buffer)?;
        let plane = plane?;
        // SAFETY: the kernel allocated this single linear ARGB8888 plane.
        // All CPU writes ended before import, and the producer cannot reuse it.
        Ok(unsafe {
            optics_gfx::Image::import_dmabuf(
                device,
                optics_gfx::DmabufImage {
                    width,
                    height,
                    format: optics_gfx::Format::Bgra8Unorm,
                    modifier: DrmModifier::Linear.into(),
                    planes: vec![plane],
                    acquire_sync_fd: None,
                    ownership: optics_gfx::DmabufOwnership::Exclusive,
                    color_space: optics_gfx::ImageColorSpace::default(),
                },
            )
        }?)
    }
}

fn sync_cpu_write(fd: BorrowedFd<'_>, end: bool) -> io::Result<()> {
    // linux/dma-buf.h: DMA_BUF_IOCTL_SYNC, WRITE with START or END.
    let flags: u64 = if end { 2 | 4 } else { 2 };
    loop {
        // SAFETY: fd is a live DMA-BUF and the request reads one u64.
        if unsafe { libc::ioctl(fd.as_raw_fd(), libc::_IOW::<u64>(b'b' as u32, 0), &flags) } == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if !matches!(
            error.kind(),
            io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
        ) {
            return Err(error);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    #[test]
    fn imported_dumb_buffer_samples_padded_bgra_rows_after_exporter_close() {
        let Some(file) = std::fs::read_dir("/dev/dri")
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().starts_with("card"))
            .find_map(|entry| {
                std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(entry.path())
                    .ok()
            })
        else {
            return;
        };
        let dev = file.metadata().unwrap().rdev();
        let Ok(device) = optics_gfx::Device::new_with_options(optics_gfx::DeviceOptions {
            headless: true,
            drm_node: Some(optics_gfx::DrmNode {
                major: libc::major(dev),
                minor: libc::minor(dev),
            }),
            required_features: optics_gfx::DeviceFeatures::DMABUF,
            ..Default::default()
        }) else {
            return;
        };
        if !optics_gfx::dmabuf_format_modifiers(&device, optics_gfx::Format::Bgra8Unorm)
            .contains(&0)
        {
            return;
        }
        let (w, h) = (37, 13);
        let bgra: Vec<u8> = (0..h)
            .flat_map(|y| {
                (0..w).flat_map(move |_| {
                    if y % 2 == 0 {
                        [0, 0, 255, 255]
                    } else {
                        [255, 0, 0, 255]
                    }
                })
            })
            .collect();
        let allocator = LinearImageAllocator(PixelCard(file.into()));
        assert!(allocator.sampled_bgra(&device, w, h, &bgra[1..]).is_err());
        let image = allocator.sampled_bgra(&device, w, h, &bgra).unwrap();
        drop(allocator);
        let surface = optics_gfx::Surface::offscreen_readback(&device, w, h).unwrap();
        let mut canvas = optics_gfx::Canvas::new(&surface).unwrap();
        let mut frame = surface.begin_frame().unwrap();
        let session = canvas
            .begin_session(
                &mut frame,
                optics_gfx::CanvasPassOptions {
                    clear: Some(0xff00_0000),
                    damage: vec![],
                },
            )
            .unwrap();
        session.draw_image(&image, 0.0, 0.0, w as f32, h as f32);
        session.end().unwrap();
        frame.submit().unwrap().present().unwrap();
        let mut rgba = vec![0; bgra.len()];
        surface.read_pixels(&mut rgba).unwrap();
        for (output, input) in rgba.chunks_exact(4).zip(bgra.chunks_exact(4)) {
            assert!(output[0].abs_diff(input[2]) <= 2 && output[2].abs_diff(input[0]) <= 2);
            assert!(output[1] <= 2 && output[3] == 255);
        }
    }
}
