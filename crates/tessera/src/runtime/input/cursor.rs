use super::*;

pub(super) struct CursorOutcome {
    pub(super) cursor_hidden: bool,
    pub(super) cursor_shape: u32,
    pub(super) cursor_fast_path: bool,
}

impl CompositorRuntime<'_> {
    pub(super) fn reconcile_resize_and_cursor(
        &mut self,
        session_locked: bool,
        had_input: &mut bool,
        non_cursor_input: bool,
        pointer_motion_only: bool,
        pointer_before: (f32, f32),
        input: &mut tessera_shell::component::Input,
    ) -> Result<CursorOutcome, Box<dyn std::error::Error>> {
        // A host resize or an output-scale change (window moved to a monitor
        // with a different scale) reports the new *logical* size. The swapchain
        // follows the physical size; layout, input, and the advertised output
        // geometry stay logical. Re-advertise the buffer scale so the host
        // keeps mapping our pre-scaled buffer 1:1.
        if let Some(sz) = self.host.take_resize() {
            // Rebuild the swapchain only when the physical extent or the
            // backend modifier set actually changed; a pure refresh-rate
            // update (`wl_output.mode` on NestedHost) keeps the existing
            // swapchain and damage history intact.
            let (pw, ph) = self.host.physical_size();
            let needs_recreate = self.host.surface_needs_recreate();
            let size_changed = self.surface.size() != (pw, ph);
            let previous_outputs = self.server.output_infos();
            let next_outputs = self.host.output_infos();
            let topology_changed = resize_requires_redraw_and_cursor_reset(
                size_changed,
                needs_recreate,
                previous_outputs,
                &next_outputs,
            );
            if needs_recreate || size_changed {
                self.damage.force_full_redraw = true;
                if let Some(capture) = self.capture.pending_capture.take() {
                    refuse_capture_target(
                        &self.capture.capture_worker,
                        capture.target,
                        "output changed before the captured frame became readable".to_owned(),
                        &self.journal,
                        &self.ipc,
                    );
                }
                if needs_recreate {
                    // Direct KMS: a hotplug changed the plane-modifier
                    // intersection the surface was created with. Resize cannot
                    // retcon a modifier, so recreate the surface and its canvas
                    // at the new display set instead.
                    *self.surface = self.host.create_surface(self.device)?;
                    *self.canvas = optics_gfx::Canvas::new(self.surface)?;
                } else {
                    self.surface.resize(pw, ph)?;
                }
                self.surface.invalidate_damage();
                if let Err(error) = self.surface.prepare_readback() {
                    log::warn!("capture: could not preallocate resized readback staging: {error}");
                }
            }
            if topology_changed {
                // Entering or leaving mirror mode preserves the union desktop
                // size (`3072x1920`), yet switches between hardware and
                // software cursor rendering. Force a full redraw and drop the
                // cached cursor baseline so no stale software cursor remains
                // baked into the primary framebuffer (and the hardware cursor
                // plane is reprogrammed on the very next frame).
                self.damage.force_full_redraw = true;
                self.damage.reset_cursor_baseline();
            }
            self.host.set_buffer_scale();
            self.server.set_outputs(next_outputs);
            self.server.set_color_pipeline(self.host.color_pipeline());
            // Reconcile live streams with the new geometry (ADR-0126):
            // streams whose negotiated size no longer matches are frozen
            // with `StreamGeometryChanged`; a streamed connector that
            // disappeared ends its stream. Before this unification the
            // hotplug path left streams delivering at the stale geometry.
            self.handle_output_geometry_change();
            // KMS plane capabilities can change when a connector is added,
            // removed, or remodeset. Existing linux-dmabuf v4 feedback
            // objects are subscriptions, so refresh their preferred scanout
            // tranche after the backend and advertised outputs agree on the
            // new topology. Semantically unchanged capabilities are a no-op.
            self.server.update_dmabuf_feedback(
                self.host.dmabuf_scanout_formats(),
                self.host.dmabuf_scanout_device(),
            );
            // The logical extent follows the fresh server geometry (backend
            // + overrides), so a scale override or a hotplug to a
            // different-scale output re-lays the chrome out correctly.
            let logical = self
                .server
                .output_infos()
                .first()
                .map(|o| o.geometry.logical_size())
                .map(|s| (s.w as f32, s.h as f32))
                .unwrap_or((sz.w as f32, sz.h as f32));
            self.input_acc.display_size = logical;
            input.set_display_size(logical.0, logical.1);
        }

        // Parallax samples only exposed wallpaper. Crossing a client window
        // deliberately withholds intermediate targets; the wallpaper's
        // time-based filter then connects the two exposed samples smoothly
        // when the pointer emerges on the other side.
        let pointer = self.input_acc.cursor;
        let pointer_over_wallpaper = !session_locked
            && !self
                .shell
                .captures_pointer_at(pointer.0, pointer.1, self.input_acc.display_size)
            && !self.server.client_occupies_point(pointer.0, pointer.1)
            && self.server.interactive().is_none()
            && !self.server.drag_active();
        if let Some(wallpaper) = self.wallpaper.as_mut() {
            wallpaper.set_pointer_position(
                pointer_over_wallpaper.then_some(pointer),
                self.input_acc.display_size,
            );
        }

        // Chrome owns the host cursor while it owns pointer routing. This is
        // what gives the launcher's search field a text caret and interactive
        // HUD/dock controls a pointing hand; leaving chrome restores the
        // focused client's requested cursor (including hidden cursors).
        let current_cursor = self.capture_cursor_state();
        // The physical KMS cursor sprite has no CRTC over a virtual extend
        // output, so it must be hidden while the pointer is there; the virtual
        // stream's embedded cursor takes over (ADR-0186, `[INV-ARCH-76]`).
        let pointer_over_virtual = self
            .server
            .point_over_virtual_output(self.input_acc.cursor.0, self.input_acc.cursor.1);
        let cursor_hidden = current_cursor.hidden || pointer_over_virtual;
        let cursor_shape = current_cursor.shape;
        let client_cursor_hw_offload = current_cursor.client_surface
            && !pointer_over_virtual
            && !session_locked
            && !self.capture.streams.any_output_live()
            && self.capture.pending_capture.is_none()
            && self
                .interaction_domains
                .pending_interaction_domain_capture
                .is_none()
            && !self.capture.screenshot_freeze.armed
            && !self
                .server
                .output_infos()
                .iter()
                .any(|output| output.role.is_mirror())
            && self.host.hardware_cursor_extent().is_some_and(|extent| {
                let scale = self
                    .server
                    .output_infos()
                    .first()
                    .map(|o| o.geometry.scale.as_f32())
                    .filter(|s| *s > 0.0)
                    .unwrap_or_else(|| self.host.scale());
                self.server.client_cursor_surface().is_some_and(|surface| {
                    super::super::cursor::can_offload_client_hardware_cursor(
                        &surface, scale, extent,
                    )
                })
            });
        // When the cursor is not painted into our primary framebuffer (either
        // because KMS owns a hardware cursor plane — for theme cursors or
        // offloaded client cursor surfaces — or because the outer Wayland
        // compositor draws the cursor on `Host::Nested`), plain pointer motion
        // over client content or wallpaper changes no compositor pixels. On DRM
        // let presentation issue a cursor-only atomic commit when the visible
        // sprite moved instead of turning every mouse report into a full
        // Vulkan frame. Chrome hover (entering, moving within, or leaving a
        // chrome region), drags, non-offloaded client cursor surfaces, locks,
        // and every non-motion input remain active input signals.
        let cursor_motion_plain = *had_input
            && !non_cursor_input
            && pointer_motion_only
            && !self.uses_software_cursor()
            && !session_locked
            && self.server.interactive().is_none()
            && !self.server.drag_active()
            && (!self.server.client_cursor_surface_active() || client_cursor_hw_offload)
            && !self
                .wallpaper
                .as_ref()
                .is_some_and(wallpaper::Wallpaper::parallax_pointer_active);
        let chrome_captures = self.shell.captures_pointer_at(
            self.input_acc.cursor.0,
            self.input_acc.cursor.1,
            self.input_acc.display_size,
        ) || self.shell.captures_pointer_at(
            pointer_before.0,
            pointer_before.1,
            self.input_acc.display_size,
        );
        let cursor_plane_only = cursor_motion_plain && !chrome_captures;
        if cursor_plane_only {
            *had_input = false;
        }
        let cursor_fast_path = self.hardware_cursor_available()
            && cursor_plane_only
            && (!cursor_hidden || client_cursor_hw_offload)
            && pointer_before != self.input_acc.cursor;
        if cursor_hidden != self.last_cursor_hidden
            || (!cursor_hidden && cursor_shape != self.last_cursor_shape)
        {
            if cursor_hidden {
                self.host.hide_cursor();
            } else {
                self.host.set_cursor_shape(cursor_shape);
            }
            self.last_cursor_shape = cursor_shape;
            self.last_cursor_hidden = cursor_hidden;
        }

        Ok(CursorOutcome {
            cursor_hidden,
            cursor_shape,
            cursor_fast_path,
        })
    }
}
