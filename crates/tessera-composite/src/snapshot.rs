//! Shared CPU snapshots for large, repeatedly updated SHM textures.
use optics_gfx::{Device, Image, UploadBuffer};
use std::{cell::Cell, rc::Rc, sync::Arc};
use tessera_primitives::{SurfaceBytes, SurfacePixels, UploadStorage};

pub(super) const EARLY_UPLOAD_BYTES: usize = 256 * 1024;
/// Zero-copy `UploadBuffer` snapshots require no CPU staging pack, so
/// `prepare_pending_shm` can submit them ahead of frame acquisition under a
/// separate byte budget without stalling the CPU frame thread.
pub(super) const EARLY_ZERO_COPY_UPLOAD_BYTES: usize = 32 * 1024 * 1024;

struct Snapshot {
    buffer: UploadBuffer,
    used: Rc<Cell<usize>>,
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        self.used
            .set(self.used.get() - self.buffer.as_bytes().len());
    }
}

impl UploadStorage for Snapshot {
    fn bytes(&self) -> &[u8] {
        self.buffer.as_bytes()
    }
    fn try_write(&mut self) -> Option<&mut [u8]> {
        self.buffer.try_write()
    }
}

/// Limit live snapshot mappings independently of the driver's staging cache.
/// Small uploads already fit the compositor's early preparation budget.
pub fn snapshot_allocator(device: Arc<Device>) -> tessera_primitives::SnapshotAllocator {
    let used = Rc::new(Cell::new(0usize));
    Box::new(move |bytes| {
        let total = used.get().checked_add(bytes)?;
        if bytes <= EARLY_UPLOAD_BYTES || total > 64 * 1024 * 1024 {
            return None;
        }
        let buffer = UploadBuffer::new(&device, bytes).ok()?;
        used.set(total);
        Some(Box::new(Snapshot {
            buffer,
            used: Rc::clone(&used),
        }))
    })
}

pub(super) fn upload(
    image: &Image,
    frame: &SurfacePixels<'_>,
    region: (u32, u32, u32, u32),
) -> Result<(), optics_gfx::Error> {
    if let SurfaceBytes::Upload(storage) = frame.pixels
        && let Some(snapshot) = (storage as &dyn std::any::Any).downcast_ref::<Snapshot>()
    {
        return snapshot.buffer.upload_to(image, region);
    }
    let (x, y, width, height) = region;
    let stride = frame.width as usize * 4;
    let start = y as usize * stride + x as usize * 4;
    image.update_region_strided(
        x,
        y,
        width,
        height,
        stride,
        frame.pixels.get(start..).unwrap_or_default(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessera_primitives::SurfaceGeometry;

    #[test]
    fn snapshot_allocator_enforces_threshold_cap_and_reclaims_on_drop() {
        let device = Arc::new(Device::new(true, &[], &[], 2).unwrap());
        let alloc = snapshot_allocator(Arc::clone(&device));

        // Payloads at or below EARLY_UPLOAD_BYTES stay in CPU memory.
        assert!(alloc(0).is_none());
        assert!(alloc(EARLY_UPLOAD_BYTES).is_none());

        // Payloads above EARLY_UPLOAD_BYTES promote up to the 64 MiB cap.
        let chunk = 320 * 240 * 4; // 307,200 bytes > 256 KiB
        let expected_max = (64 * 1024 * 1024) / chunk;
        let mut live = Vec::with_capacity(expected_max);
        for _ in 0..expected_max {
            let mut storage = alloc(chunk).expect("allocation within 64 MiB cap");
            assert_eq!(storage.bytes().len(), chunk);
            assert!(storage.try_write().is_some());
            live.push(storage);
        }
        assert!(
            alloc(chunk).is_none(),
            "allocator must refuse payloads beyond 64 MiB"
        );

        // Dropping snapshots immediately releases quota for reuse.
        drop(live);
        let reused = alloc(chunk).expect("quota must be reclaimed after drop");
        assert_eq!(reused.bytes().len(), chunk);
    }

    #[test]
    fn snapshot_upload_buffer_drop_while_in_flight_is_safe_and_reusable() {
        let device = Arc::new(Device::new(true, &[], &[], 2).unwrap());
        let alloc = snapshot_allocator(Arc::clone(&device));
        let (w, h) = (320u32, 240u32);
        let bytes = (w * h * 4) as usize;
        let initial = vec![0u8; bytes];
        let image = Image::from_bytes_with_color_space(
            &device,
            w,
            h,
            optics_gfx::Format::Bgra8Unorm,
            &initial,
            optics_gfx::ImageColorSpace::default(),
        )
        .unwrap();

        for round in 0u8..6 {
            let mut storage = alloc(bytes).expect("allocate upload snapshot");
            storage
                .try_write()
                .expect("fresh upload buffer is writable")
                .fill(round.wrapping_add(1));

            let mut batch = device.uploads_begin().unwrap();
            let frame = SurfacePixels {
                id: 1,
                window: None,
                generation: u64::from(round) + 1,
                pixels: SurfaceBytes::Upload(&*storage),
                width: w as i32,
                height: h as i32,
                geometry: SurfaceGeometry::default(),
                damage: &[],
                damage_full: true,
                format_opaque: true,
                opaque_region: None,
                color: None,
            };
            upload(&image, &frame, (0, 0, w, h)).unwrap();

            // Simulate client disappearing while its upload is still recorded
            // in an unflushed batch: dropping storage must not invalidate the
            // pending GPU copy or break subsequent rounds.
            drop(storage);
            batch.flush().unwrap();
        }
    }

    #[test]
    fn prepare_pending_shm_uploads_large_zero_copy_snapshots_early() {
        let device = Arc::new(Device::new(true, &[], &[], 2).unwrap());
        let alloc = snapshot_allocator(Arc::clone(&device));
        let surface = optics_gfx::Surface::offscreen_readback(&device, 320, 240).unwrap();
        let mut canvas = optics_gfx::Canvas::new(&surface).unwrap();
        let mut renderer = crate::Renderer::new();

        let (w, h) = (320u32, 240u32);
        let bytes = (w * h * 4) as usize; // 307,200 > EARLY_UPLOAD_BYTES (256 KiB)
        assert!(bytes > EARLY_UPLOAD_BYTES);

        let initial = vec![0u8; bytes];
        let mut source = SurfacePixels {
            id: 42,
            window: None,
            generation: 1,
            pixels: SurfaceBytes::Cpu(&initial),
            width: w as i32,
            height: h as i32,
            geometry: SurfaceGeometry::default(),
            damage: &[],
            damage_full: true,
            format_opaque: true,
            opaque_region: None,
            color: None,
        };

        // First draw populates the cached texture at generation 1.
        {
            let mut frame = surface.begin_frame().unwrap();
            let session = canvas
                .begin_session(&mut frame, optics_gfx::CanvasPassOptions::default())
                .unwrap();
            renderer.draw_toplevels(&device, &session, std::slice::from_ref(&source), (0.0, 0.0));
            session.end().unwrap();
            frame.submit().unwrap().present().unwrap();
        }
        assert_eq!(renderer.cache[&42].generation, 1);

        // Large CPU-backed full repair (> 256 KiB) is left for the draw path.
        source.generation = 2;
        renderer.prepare_pending_shm(&device, std::slice::from_ref(&source));
        assert_eq!(renderer.cache[&42].generation, 1);

        // Same-size zero-copy UploadBuffer repair (> 256 KiB) is uploaded early.
        let mut storage = alloc(bytes).expect("allocate UploadBuffer snapshot");
        storage.try_write().expect("writable").fill(0x5A);
        source.pixels = SurfaceBytes::Upload(&*storage);
        renderer.prepare_pending_shm(&device, std::slice::from_ref(&source));
        assert_eq!(renderer.cache[&42].generation, 2);
    }

    #[test]
    fn upload_buffer_partial_region_flushes_and_reads_back_fast() {
        let device = Arc::new(Device::new(true, &[], &[], 2).unwrap());
        let alloc = snapshot_allocator(Arc::clone(&device));
        let (w, h) = (1024u32, 1024u32);
        let bytes = (w * h * 4) as usize; // 4 MiB
        let mut storage = alloc(bytes).expect("allocate 4 MiB UploadBuffer");
        {
            let dst = storage.try_write().expect("fresh upload buffer writable");
            for px in dst.chunks_exact_mut(4) {
                px.copy_from_slice(&[0x10, 0x20, 0x30, 0xFF]);
            }
            // Write a distinct 16x16 partial region at (32, 48).
            for y in 48..64usize {
                for x in 32..48usize {
                    let off = (y * w as usize + x) * 4;
                    dst[off..off + 4].copy_from_slice(&[0xAA, 0xBB, 0xCC, 0xFF]);
                }
            }
        }
        // Verify CPU readback of the full UploadBuffer is cached and exact.
        let start = std::time::Instant::now();
        let copy = storage.bytes().to_vec();
        let elapsed = start.elapsed();
        assert_eq!(copy.len(), bytes);
        assert_eq!(&copy[0..4], &[0x10, 0x20, 0x30, 0xFF]);
        let patch_off = (50 * w as usize + 34) * 4;
        assert_eq!(&copy[patch_off..patch_off + 4], &[0xAA, 0xBB, 0xCC, 0xFF]);
        assert!(
            elapsed < std::time::Duration::from_millis(150),
            "4 MiB UploadBuffer CPU readback took {elapsed:?} (expected cached memory)"
        );

        // Partial-region upload must flush non-coherent cached mappings cleanly.
        let initial = vec![0x10u8; bytes];
        let image = Image::from_bytes_with_color_space(
            &device,
            w,
            h,
            optics_gfx::Format::Bgra8Unorm,
            &initial,
            optics_gfx::ImageColorSpace::default(),
        )
        .unwrap();
        let frame = SurfacePixels {
            id: 99,
            window: None,
            generation: 1,
            pixels: SurfaceBytes::Upload(&*storage),
            width: w as i32,
            height: h as i32,
            geometry: SurfaceGeometry::default(),
            damage: &[],
            damage_full: false,
            format_opaque: true,
            opaque_region: None,
            color: None,
        };
        let mut batch = device.uploads_begin().unwrap();
        upload(&image, &frame, (32, 48, 16, 16)).unwrap();
        batch.flush().unwrap();

        // Draw onto an offscreen readback target and verify GPU pixels match
        // both the flushed partial patch and untouched background.
        let surface = optics_gfx::Surface::offscreen_readback(&device, 64, 64).unwrap();
        let mut canvas = optics_gfx::Canvas::new(&surface).unwrap();
        {
            let mut render_frame = surface.begin_frame().unwrap();
            let session = canvas
                .begin_session(&mut render_frame, optics_gfx::CanvasPassOptions::default())
                .unwrap();
            session.draw_image(&image, 0.0, 0.0, 64.0, 64.0);
            session.end().unwrap();
            render_frame.submit().unwrap().present().unwrap();
        }
        let mut readback = vec![0u8; 64 * 64 * 4];
        surface.read_pixels(&mut readback).unwrap();
        // (32..48, 48..64) in 1024x1024 maps to (2..3, 3..4) in 64x64.
        // Source is BGRA8 ([0xAA, 0xBB, 0xCC, 0xFF]) -> RGBA readback ([0xCC, 0xBB, 0xAA, 0xFF]).
        let patched = &readback[(3 * 64 + 2) * 4..(3 * 64 + 2) * 4 + 4];
        assert!(
            patched[0] > 180 && patched[1] > 160 && patched[2] > 140,
            "expected flushed partial patch in GPU readback, got {patched:?}"
        );
        let untouched = &readback[(32 * 64 + 32) * 4..(32 * 64 + 32) * 4 + 4];
        assert!(
            untouched[0] < 32 && untouched[1] < 32 && untouched[2] < 32,
            "expected untouched background in GPU readback, got {untouched:?}"
        );
    }
}
