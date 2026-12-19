use super::*;

pub(super) struct HardwareCursorOutcome {
    pub(super) last_committed_hotspot: (u32, u32),
    pub(super) last_committed_sprite_size: (u32, u32),
    pub(super) client_cursor_on_hw_plane: bool,
    pub(super) client_cursor_key: Option<(usize, u64)>,
    pub(super) cursor_stage_start: std::time::Instant,
}

impl CompositorRuntime<'_> {
    pub(super) fn update_hardware_cursor_plane(
        &mut self,
        session_locked: bool,
        cursor_hidden: bool,
        cursor_shape: u32,
        scale: f32,
        cursor_position: (i32, i32),
        mirror_present: bool,
        stream_forcing_due: bool,
        frame_capture: &Option<FrameCapture>,
    ) -> HardwareCursorOutcome {
        // Upload and place compositor-owned theme cursors — or eligible client
        // custom cursor surfaces (`wl_pointer.set_cursor`) — on dedicated KMS
        // planes before deciding whether a full-output client can scan out
        // directly. The cheap Arc clone ends the CursorCache borrow before
        // mutating the host; cursor buffers themselves are cached by exact
        // pixels in the DRM backend.
        // A previously rejected cursor plane re-arms itself once its failure
        // backoff elapses; the ordinary cursor commit below is the probe.
        let cursor_probe_armed = self.host.poll_hardware_cursor_retry();
        // Sprite identity this frame wants on the hardware plane. Written
        // whenever a cursor commit is actually attempted and read by the
        // present-side baseline updates below; the zero default means the
        // plane was hidden, disabled, or failed to load, in which case no
        // baseline may claim the plane still shows a particular sprite.
        let mut last_committed_hotspot: (u32, u32) = (0, 0);
        let mut last_committed_sprite_size: (u32, u32) = (0, 0);
        let mut client_cursor_on_hw_plane = false;
        let mut client_cursor_key: Option<(usize, u64)> = None;
        let cursor_stage_start = std::time::Instant::now();
        if self.hardware_cursor_available() {
            let outputs = self.server.output_infos();
            let placements = self.hardware_cursor_placements(outputs);
            if cursor_hidden {
                let allow_client_hw_cursor = !session_locked
                    && !mirror_present
                    && !self.capture.streams.any_output_live()
                    && frame_capture.is_none()
                    && self.capture.pending_capture.is_none()
                    && self
                        .interaction_domains
                        .pending_interaction_domain_capture
                        .is_none()
                    && !self.capture.screenshot_freeze.armed
                    && !stream_forcing_due
                    && !self.server.point_over_virtual_output(
                        self.input_acc.cursor.0,
                        self.input_acc.cursor.1,
                    );
                let prepared_client = if allow_client_hw_cursor {
                    if let (Some(extent), Some(surface)) = (
                        self.host.hardware_cursor_extent(),
                        self.server.client_cursor_surface(),
                    ) {
                        match cursor::prepare_client_hardware_cursor(&surface, scale, extent) {
                            Ok(prepared) => {
                                self.damage.last_client_cursor_reject = None;
                                Some(prepared)
                            }
                            Err(reason) => {
                                let reject_key = (surface.id, surface.generation, reason);
                                if self.damage.last_client_cursor_reject != Some(reject_key) {
                                    log::debug!(
                                        "cursor: client cursor surface {:#x} ({}x{}, scale={}) \
                                         falling back to composited overlay: {reason}",
                                        surface.id,
                                        surface.width,
                                        surface.height,
                                        surface.buffer_scale,
                                    );
                                    self.damage.last_client_cursor_reject = Some(reject_key);
                                }
                                None
                            }
                        }
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some(prepared) = prepared_client {
                    let key = Some((prepared.id, prepared.generation));
                    let unchanged = self.damage.last_presented_cursor
                        == Some((cursor_shape, cursor_hidden))
                        && self.damage.last_presented_client_cursor == key
                        && self.damage.last_presented_cursor_position == Some(cursor_position)
                        && self.damage.last_presented_cursor_hotspot == Some(prepared.hotspot)
                        && self.damage.last_presented_cursor_pixels == Some(prepared.size);
                    let uploaded = if !unchanged || cursor_probe_armed {
                        self.host.set_hardware_cursor(Some(HardwareCursor {
                            pixels: &prepared.pixels,
                            size: prepared.size,
                            hotspot: prepared.hotspot,
                            position: cursor_position,
                            placements: &placements,
                        }))
                    } else {
                        true
                    };
                    if uploaded {
                        if self.damage.last_presented_client_cursor != key {
                            log::debug!(
                                "cursor: client cursor surface {:#x} gen {} offloaded to KMS \
                                 cursor plane ({}x{} hot=({},{}))",
                                prepared.id,
                                prepared.generation,
                                prepared.size.0,
                                prepared.size.1,
                                prepared.hotspot.0,
                                prepared.hotspot.1,
                            );
                        }
                        client_cursor_on_hw_plane = true;
                        client_cursor_key = key;
                        last_committed_hotspot = prepared.hotspot;
                        last_committed_sprite_size = prepared.size;
                    }
                } else {
                    self.host.set_hardware_cursor(None);
                }
            } else {
                let loaded =
                    self.cursor_cache
                        .get(self.device, cursor_shape, scale)
                        .map(|cursor| {
                            (
                                std::sync::Arc::clone(&cursor.pixels),
                                (cursor.width as u32, cursor.height as u32),
                                (cursor.xhot as u32, cursor.yhot as u32),
                            )
                        });
                if let Some((pixels, size, hotspot)) = loaded {
                    // Same sprite, hotspot, and position as the last
                    // committed cursor: skip the backend cache lookup and
                    // the KMS property diff entirely. This is the steady
                    // state of a static pointer while the frame loop still
                    // runs (animations, streams) without any cursor change.
                    // A just-re-armed disabled plane must not skip: its
                    // probe is exactly this commit, and skipping it would
                    // leave the cursor invisible until the next change.
                    let unchanged = self.damage.last_presented_cursor
                        == Some((cursor_shape, cursor_hidden))
                        && self.damage.last_presented_client_cursor.is_none()
                        && self.damage.last_presented_cursor_position == Some(cursor_position)
                        && self.damage.last_presented_cursor_hotspot == Some(hotspot)
                        && self.damage.last_presented_cursor_pixels == Some(size);
                    if !unchanged || cursor_probe_armed {
                        self.host.set_hardware_cursor(Some(HardwareCursor {
                            pixels: &pixels,
                            size,
                            hotspot,
                            position: cursor_position,
                            placements: &placements,
                        }));
                    }
                    last_committed_hotspot = hotspot;
                    last_committed_sprite_size = size;
                } else {
                    log::warn!("cursor: theme rasterization failed; disabling hardware cursor");
                    self.host.disable_hardware_cursor();
                }
            }
        }
        HardwareCursorOutcome {
            last_committed_hotspot,
            last_committed_sprite_size,
            client_cursor_on_hw_plane,
            client_cursor_key,
            cursor_stage_start,
        }
    }
}
