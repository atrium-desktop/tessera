use super::*;

impl DrmBackend {
    /// First re-probe delay after a cursor-plane commit rejection. Each
    /// consecutive failure doubles it, capped at
    /// `HARDWARE_CURSOR_RETRY_MAX`.
    const HARDWARE_CURSOR_RETRY_BASE: Duration = Duration::from_secs(5);
    const HARDWARE_CURSOR_RETRY_MAX: Duration = Duration::from_secs(300);

    pub fn hardware_cursor_supported(&self) -> bool {
        !self.hardware_cursor_failed
            && !self.displays.outputs.is_empty()
            && self
                .displays
                .outputs
                .iter()
                .all(|output| output.planes.cursor.is_some())
    }

    /// Maximum `(width, height)` in physical pixels accepted by the active KMS
    /// cursor plane, or `None` when hardware cursors are unavailable.
    pub fn hardware_cursor_extent(&self) -> Option<(u32, u32)> {
        self.hardware_cursor_supported()
            .then_some(self.cursor_extent)
    }

    pub fn disable_hardware_cursor(&mut self) {
        self.cursor_state = None;
        self.hardware_cursor_failed = true;
        let backoff = Self::HARDWARE_CURSOR_RETRY_BASE
            .saturating_mul(1 << self.hardware_cursor_failures.min(10))
            .min(Self::HARDWARE_CURSOR_RETRY_MAX);
        self.hardware_cursor_failures = self.hardware_cursor_failures.saturating_add(1);
        self.hardware_cursor_retry_at = Some(std::time::Instant::now() + backoff);
        log::info!("drm: hardware cursor disabled; probing again in {backoff:?}");
    }

    /// Re-arm the cursor plane once its failure backoff has elapsed. Returns
    /// true on the re-arm edge only. The probe is the next ordinary cursor
    /// commit: a renewed rejection disables the plane again with a longer
    /// backoff, and a successful cursor-active commit resets the count.
    pub fn poll_hardware_cursor_retry(&mut self) -> bool {
        if !self.hardware_cursor_failed {
            return false;
        }
        let due = self
            .hardware_cursor_retry_at
            .is_some_and(|at| std::time::Instant::now() >= at);
        if !due {
            return false;
        }
        self.hardware_cursor_failed = false;
        self.hardware_cursor_retry_at = None;
        log::info!("drm: probing hardware cursor again after backoff");
        true
    }

    /// Reclaim scanout ownership after the runtime's watchdog declared the
    /// page-flip completion event lost. `retiring` is deliberately NOT
    /// released: with the event gone, KMS may still be scanning out that
    /// buffer, and freeing it would corrupt the displayed frame. The next
    /// commit replaces `retiring` wholesale, so at most one framebuffer
    /// leaks per lost event — the safe trade against freeing live scanout
    /// memory.
    pub fn recover_lost_presentation(&mut self) {
        if self.pending_flips.is_empty() {
            return;
        }
        log::error!(
            "drm: checking {} stalled CRTC(s) for recoverable scanout ownership",
            self.pending_flips.len()
        );
        for slot in &mut self.slots {
            if slot.flip_completion.is_some() {
                // A delayed event must never acknowledge a later submission
                // or release a buffer whose last scanout is still unproven.
                continue;
            }
            self.pending_flips.remove(&slot.crtc);
            if slot.pending {
                slot.flip_timing = Default::default();
            }
            slot.pending = false;
            slot.source = None;
        }
    }

    /// Upload or promote one already-oriented BGRA8 cursor sprite into the
    /// bounded dumb-buffer LRU cache, returning its framebuffer handle.
    fn ensure_cursor_buffer(
        &mut self,
        size: (u32, u32),
        pixels: &[u8],
    ) -> Result<control::framebuffer::Handle, DrmError> {
        let (width, height) = size;
        if width > self.cursor_extent.0 || height > self.cursor_extent.1 {
            return Err(DrmError::CursorUnsupported(
                "sprite exceeds the DRM cursor-size capability",
            ));
        }
        // Move-to-front LRU: the hot sprite sits at index 0, so the common
        // case (cursor position changes every motion event while the sprite
        // stays identical) hits on the first comparison instead of scanning
        // the whole history. `matches` pre-filters on size and length before
        // the pixel comparison, so misses stay cheap.
        if let Some(index) = self
            .cursor_buffers
            .iter()
            .position(|buffer| buffer.matches(size, pixels))
        {
            if index != 0 {
                let entry = self.cursor_buffers.remove(index);
                self.cursor_buffers.insert(0, entry);
            }
            return Ok(self.cursor_buffers[0].framebuffer);
        }

        let card = self.card();
        let mut dumb = card.create_dumb_buffer(self.cursor_extent, DrmFourcc::Argb8888, 32)?;
        let pitch = dumb.pitch() as usize;
        {
            let mut mapping = card.map_dumb_buffer(&mut dumb)?;
            mapping.fill(0);
            let row_bytes = width as usize * 4;
            for row in 0..height as usize {
                let source = &pixels[row * row_bytes..(row + 1) * row_bytes];
                let destination = &mut mapping[row * pitch..row * pitch + row_bytes];
                destination.copy_from_slice(source);
            }
        }
        let imported = ImportedBuffer {
            size: self.cursor_extent,
            stride: dumb.pitch(),
            modifier: DrmModifier::Invalid,
            format: DrmFourcc::Argb8888,
            offset: 0,
            gem: dumb.handle(),
            extra_planes: [None; 3],
        };
        let framebuffer = match card.add_planar_framebuffer(&imported, FbCmd2Flags::empty()) {
            Ok(framebuffer) => framebuffer,
            Err(error) => {
                let _ = card.destroy_dumb_buffer(dumb);
                return Err(error.into());
            }
        };
        self.cursor_buffers.insert(
            0,
            CursorBuffer {
                framebuffer,
                dumb,
                pixels: pixels.to_vec(),
                content_size: size,
                len: pixels.len(),
            },
        );
        // Evict least-recently-used (tail) entries beyond the bound.
        while self.cursor_buffers.len() > MAX_CURSOR_BUFFERS {
            let Some(evicted) = self.cursor_buffers.pop() else {
                break;
            };
            let card = self.card();
            if let Err(error) = card.destroy_framebuffer(evicted.framebuffer) {
                log::warn!("DRM: failed to destroy evicted cursor framebuffer: {error}");
            }
            if let Err(error) = card.destroy_dumb_buffer(evicted.dumb) {
                log::warn!("DRM: failed to destroy evicted cursor buffer: {error}");
            }
        }
        Ok(framebuffer)
    }

    pub fn set_hardware_cursor(
        &mut self,
        cursor: Option<crate::host::HardwareCursor<'_>>,
    ) -> Result<(), DrmError> {
        if !self.hardware_cursor_supported() {
            return Err(DrmError::CursorUnsupported(
                "not every output has a compatible ARGB8888 cursor plane",
            ));
        }
        let Some(cursor) = cursor else {
            self.cursor_state = None;
            return Ok(());
        };
        let (width, height) = cursor.size;
        let expected = width
            .checked_mul(height)
            .and_then(|pixels| pixels.checked_mul(4))
            .map(|bytes| bytes as usize)
            .ok_or(DrmError::CursorUnsupported("sprite size overflows"))?;
        if width == 0 || height == 0 || cursor.pixels.len() != expected {
            return Err(DrmError::CursorUnsupported(
                "sprite must be non-empty tightly packed BGRA8",
            ));
        }
        if cursor.hotspot.0 >= width || cursor.hotspot.1 >= height {
            return Err(DrmError::CursorUnsupported(
                "hotspot lies outside the sprite",
            ));
        }

        if cursor.placements.is_empty() {
            let fb = self.ensure_cursor_buffer(cursor.size, cursor.pixels)?;
            let buffer = self
                .cursor_buffers
                .iter()
                .position(|entry| entry.framebuffer == fb)
                .unwrap_or(0);
            self.cursor_state = Some(CursorState {
                buffer,
                position: cursor.position,
                hotspot: cursor.hotspot,
                per_output: Vec::new(),
            });
            return Ok(());
        }

        // Upload/promote one rotated dumb buffer per distinct output transform
        // (at most 8, well inside MAX_CURSOR_BUFFERS), then resolve every
        // placement's live buffer index after the LRU stops moving.
        let mut by_transform: Vec<(
            tessera_primitives::Transform,
            control::framebuffer::Handle,
            (u32, u32),
        )> = Vec::new();
        for placement in cursor.placements {
            if by_transform
                .iter()
                .any(|(transform, _, _)| *transform == placement.transform)
            {
                continue;
            }
            let rotated = rotate_cursor_sprite(
                cursor.pixels,
                cursor.size,
                cursor.hotspot,
                placement.transform,
            );
            let fb = self.ensure_cursor_buffer(rotated.size, &rotated.pixels)?;
            by_transform.push((placement.transform, fb, rotated.hotspot));
        }
        let mut per_output = Vec::with_capacity(cursor.placements.len());
        for placement in cursor.placements {
            let Some(&(_, fb, rotated_hotspot)) = by_transform
                .iter()
                .find(|(transform, _, _)| *transform == placement.transform)
            else {
                continue;
            };
            let Some(buffer) = self
                .cursor_buffers
                .iter()
                .position(|entry| entry.framebuffer == fb)
            else {
                continue;
            };
            per_output.push(OutputCursorPlacement {
                connector: placement.connector.clone(),
                buffer,
                position: placement.position,
                hotspot: rotated_hotspot,
            });
        }
        let fallback_buffer = per_output.first().map_or(0, |entry| entry.buffer);
        self.cursor_state = Some(CursorState {
            buffer: fallback_buffer,
            position: cursor.position,
            hotspot: cursor.hotspot,
            per_output,
        });
        Ok(())
    }
}
