use super::*;
use tessera_wayland::PresentedSurfaces;

// The render transaction outcome is a scheduler-domain value owned by
// `tessera-composite`; the transaction itself stays here because it is
// the composition root's synchronous orchestration of renderer, server,
// host, and shell.
pub(super) use tessera_composite::presentation::{PresentationOutcome, RetryWait};

mod capture;
use capture::FrameCapture;
mod chrome_events;
use chrome_events::{ShellChromeDrainParts, drain_shell_chrome_events_parts};
mod output_pass;

pub(super) use output_pass::{
    begin_desktop_output, begin_desktop_output_into_image, capture_cursor_snapshot,
    has_active_mirror_target,
};

impl CompositorRuntime<'_> {
    /// Invalidate gfx's per-image damage history across the union surface and
    /// every per-output target, and mark every target as owing a presentation.
    pub(super) fn invalidate_all_surface_damage(&mut self) {
        self.damage.startup_backdrop = None;
        self.surface.invalidate_damage();
        for target in self.output_targets.values_mut() {
            target.surface.invalidate_damage();
            target.needs_present = true;
            target.last_source_export = None;
            target.last_mirror_cursor_rect = None;
            target.import_cache.retire_all();
        }
    }

    /// Land a pointer-motion cursor update on the hardware cursor plane
    /// without rendering a frame.
    ///
    /// This is the out-of-band half of the pointer fast path
    /// (ADR-0101): the backend's cursor-only atomic commit is independent
    /// of an in-flight primary-plane flip, so it is issued directly from
    /// the input path while a composite frame is still owned by KMS. The
    /// render transaction (`render_and_present`) performs the same commit
    /// when it reaches presentation with no other damage, which keeps the
    /// two halves consistent without a shared baseline protocol.
    ///
    /// Returns `Ok(false)` when the cursor plane was not updated (software
    /// cursor, session locked, sprite unavailable, or the plane hidden) —
    /// callers must not treat that as an error, the composite path repaints
    /// the software cursor as before.
    /// Compute per-output CRTC-local physical cursor placements through
    /// `OutputGeometry::logical_point_to_physical` (ADR-0273, `[INV-ARCH-169]`).
    fn hardware_cursor_placements(
        &self,
        outputs: &[tessera_desktop::output::OutputInfo],
    ) -> Vec<tessera_platform::host::HardwareCursorPlacement> {
        let cursor = (
            f64::from(self.input_acc.cursor.0),
            f64::from(self.input_acc.cursor.1),
        );
        outputs
            .iter()
            .filter(|output| output.kind.is_physical() && !output.role.is_mirror())
            .map(|output| {
                let (px, py) = output.geometry.logical_point_to_physical(cursor);
                tessera_platform::host::HardwareCursorPlacement {
                    connector: output.connector.clone(),
                    position: (px.round() as i32, py.round() as i32),
                    transform: output.geometry.transform,
                }
            })
            .collect()
    }

    pub(super) fn render_and_present(
        &mut self,
        state: FrameState,
    ) -> Result<PresentationOutcome, Box<dyn std::error::Error>> {
        let FrameState {
            input,
            session_locked,
            cursor_hidden,
            cursor_shape,
            had_input,
            input_pointer_only,
            cursor_fast_path: _,
        } = state;
        // Scene colors track the desktop appearance: the shell's design
        // snapshot carries the resolved scheme, refreshed by every
        // preferences reload, so re-derive the opaque clear from it.
        let color_scheme = self.shell.design().scheme;
        self.clear = clear_color(color_scheme);
        // Render scale and logical extent come from the server's output
        // geometry (backend + `[[output]]` overrides), not the host, so a
        // configured scale actually changes the desktop. Nested outputs
        // report the host scale, so the nested path is unchanged.
        let (scale, logical_size) = {
            let geometry = self.server.output_infos().first().map(|o| o.geometry);
            let scale = geometry
                .map(|g| g.scale.as_f32())
                .filter(|s| *s > 0.0)
                .unwrap_or_else(|| self.host.scale());
            let logical = geometry
                .map(|g| g.logical_size())
                .map(|s| (s.w.max(1) as u32, s.h.max(1) as u32))
                .unwrap_or_else(|| self.host.size_u32());
            (scale, logical)
        };
        let physical_size = self.surface.size();
        let cursor_position = (
            (self.input_acc.cursor.0 * scale).round() as i32,
            (self.input_acc.cursor.1 * scale).round() as i32,
        );
        // The largest theme-sprite edge, for pointer-only partial repaints
        // (damage assessment).
        let cursor_extent = self
            .cursor_cache
            .sprite_extent(cursor_shape, scale)
            .unwrap_or(48.0); // Upload and place compositor-owned theme cursors on dedicated KMS
        // planes before deciding whether a full-output client can scan out
        // directly. The cheap Arc clone ends the CursorCache borrow before
        // mutating the host; cursor buffers themselves are cached by exact
        // pixels in the DRM backend.
        // Bind capture requests before the hardware cursor and render/skip
        // decisions: a bound capture always forces a composited frame and
        // requires client cursor surfaces to be composited into the capture
        // rather than offloaded onto the KMS cursor plane.
        let mut frame_capture = self.prepare_frame_capture(session_locked);
        if frame_capture.is_some() {
            self.active_frame_profile
                .flags
                .insert(tessera_composite::presentation::FrameFlags::HAD_CAPTURE);
        }
        // A due dmabuf stream (ADR-0130) forces a composite present exactly
        // like a bound readback: its capture-surface slot is filled from the
        // presented frame right after the commit. An active stream paces
        // presentation at its negotiated max-fps, so its consumer observes
        // real frames at that rate even on a static screen.
        let now = std::time::Instant::now();
        let dmabuf_stream_forcing_due = !session_locked
            && self.host.is_active()
            && self.capture.streams.forcing_due_dmabuf(now);
        let shm_stream_forcing_due =
            !session_locked && self.host.is_active() && self.capture.streams.forcing_due_shm(now);
        let stream_forcing_due = dmabuf_stream_forcing_due || shm_stream_forcing_due;
        let dmabuf_stream_capture_due =
            !session_locked && self.host.is_active() && self.capture.streams.any_dmabuf_due(now);
        let mirror_present = self
            .server
            .output_infos()
            .iter()
            .any(|output| output.role.is_mirror());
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
        let hw_cursor_visible = !cursor_hidden || client_cursor_on_hw_plane;
        let screenshot_include_cursor = self
            .config
            .as_ref()
            .is_none_or(|config| config.screenshot.include_cursor);
        let bound_saved_screenshot = frame_capture
            .as_ref()
            .is_some_and(|capture| matches!(&capture.target, CaptureTarget::Screenshot { .. }));
        let bound_screenshot_cursor = frame_capture
            .as_ref()
            .filter(|capture| matches!(&capture.target, CaptureTarget::Screenshot { .. }))
            .and_then(|capture| capture.cursor);
        // Print-key screenshots keep the freeze armed through confirmation.
        // Portal pick sessions also use the freeze, but retain their own
        // cursor-free capture contract and are not governed by this setting.
        let human_screenshot_session =
            self.capture.screenshot_freeze.armed && self.prompts.pending_pick.is_none();
        let frozen_trigger_cursor = human_screenshot_session
            .then(|| self.capture.screenshot_freeze.trigger_cursor())
            .flatten();
        let failed_human_freeze = human_screenshot_session && self.capture.screenshot_freeze.failed;
        let mut capturing_frozen_screenshot = false;
        // Synchronize server model snapshots (windows, global strip,
        // workspaces, outputs, and Interaction Domains) AND the output scale
        // into the shell and IPC mirror BEFORE `Shell::prepare_frame`,
        // `assess_frame_damage`, and `plan_output_layers` run. Entering
        // fullscreen therefore puts HUD and Dock into dormancy on the very
        // same frame, allowing direct scanout without a one-frame composite
        // lag.
        self.sync_shell_and_ipc_snapshots();
        // Report the output scale so optics-ui rasterises chrome crisply on a
        // HiDPI host; layout and input stay in logical pixels.
        self.shell.set_scale(scale);
        self.enforce_backdrop_capability();
        // Create/destroy mirror targets before the union frame decides which
        // outputs it presents. A target that exists takes its mirror out of
        // the scaled union commit; a failed target re-enters this map only
        // after the topology or mode changes.
        self.sync_output_targets();
        // Resolve chrome's next-frame geometry before damage assessment and
        // plane assignment. An input-only hidden Dock can therefore turn a
        // bottom-edge entry into visible animation even while the previous
        // frames were direct-scanned-out and no canvas pass was running.
        self.active_frame_profile.stages.cursor_us =
            self.active_frame_profile.stages.cursor_us.saturating_add(
                tessera_composite::presentation::duration_to_us(cursor_stage_start.elapsed()),
            );
        let shell_prep_start = std::time::Instant::now();
        self.shell.prepare_frame(&input);
        // Compositor chrome that owns the output this frame withholds the
        // shell panel's pixels and input before damage is assessed.
        self.sync_shell_suppression();
        // The switcher is the one chrome surface that also needs the server's
        // frozen MRU order and live window list. Resolve it here, before damage
        // assessment, so `anim_pending`, hover, and the panel's damage footprint
        // describe the frame that is about to be painted instead of trailing it
        // by one frame.
        let switcher_state = self.server.window_switcher_snapshot();
        // Only clone the window list when the switcher can actually present:
        // `windows()` walks every live surface and clones each `Window`
        // (title/app_id Strings included) — pure per-frame heap churn in the
        // common no-switcher case. The shell check covers the closing
        // animation, which outlives the server-side session and still needs the
        // live set to keep its fading cards.
        let switcher_windows = if switcher_state.is_some() || self.shell.window_switcher_active() {
            self.windows.windows.clone()
        } else {
            Vec::new()
        };
        let (switcher_order, switcher_selected) = switcher_state
            .as_ref()
            .map(|(order, selected)| (order.as_slice(), *selected))
            .unwrap_or((&[], None));
        // Shell chrome lives in the output-local render frame, while the
        // window model keeps desktop-global coordinates. Use the server's
        // output-local view so a configured non-zero origin cannot shift the
        // switcher off the surface it is composited into.
        let switcher_display = self
            .work_area_reserved()
            .inset(self.server.output_local_rect());
        let window_switcher = self.shell.prepare_window_switcher(
            &input,
            switcher_display,
            &switcher_windows,
            switcher_order,
            switcher_selected,
        );
        self.active_frame_profile.stages.shell_us =
            self.active_frame_profile.stages.shell_us.saturating_add(
                tessera_composite::presentation::duration_to_us(shell_prep_start.elapsed()),
            );
        // Submit small texture repairs before damage assessment and target
        // acquisition. A desktop-occluded window can still be a live preview.
        // Other workspaces and large or new textures stay on the draw path.
        if !session_locked
            && !self.capture.screenshot_freeze.active()
            && self.shell.vista_reveal().is_some()
        {
            let start = std::time::Instant::now();
            self.renderer
                .prepare_pending_shm(self.device, &self.server.client_preview_surface_frames());
            let elapsed = tessera_composite::presentation::duration_to_us(start.elapsed());
            let stages = &mut self.active_frame_profile.stages;
            stages.render_us = stages.render_us.saturating_add(elapsed);
        }
        let (assessed_damage, plane_surfaces) = self.assess_frame_damage(
            DamageAssessment {
                had_input,
                input_pointer_only,
                session_locked,
                cursor_hidden,
                cursor_shape,
                software_cursor: self.uses_software_cursor(),
                cursor_position: self.input_acc.cursor,
                cursor_extent,
                scale,
                physical_size,
            },
            !client_cursor_on_hw_plane,
        );
        let mut damage = assessed_damage.output;
        let mut primary_damage = assessed_damage.primary_output;
        let agent_glow_active = !session_locked
            && !self.capture.screenshot_freeze.active()
            && self
                .server
                .interaction_domain_snapshot()
                .interaction_domains
                .iter()
                .any(|d| {
                    d.state == tessera_authority::interaction_domain::InteractionDomainState::Active
                });
        let glow_now = std::time::Instant::now();
        let reduced_motion = self.config.as_ref().is_some_and(|c| c.ui.reduced_motion);
        if self.workspace_glow.advance(
            glow_now,
            agent_glow_active,
            self.interaction_domains.interaction_domain_damage_sequence,
            reduced_motion,
        ) {
            let mut glow_rects = Vec::new();
            for output in self.server.output_infos() {
                if let Some(source) = self.host.output_source_rect(&output.connector) {
                    let out_band = workspace_glow::WorkspaceGlowState::band_px(
                        output.geometry.scale.0.max(scale),
                    );
                    glow_rects.extend(workspace_glow::WorkspaceGlowState::damage_rects_for_rect(
                        source, out_band,
                    ));
                }
            }
            if glow_rects.is_empty() {
                let band = workspace_glow::WorkspaceGlowState::band_px(scale);
                glow_rects = workspace_glow::WorkspaceGlowState::damage_rects(
                    physical_size.0,
                    physical_size.1,
                    band,
                );
            }
            let glow_damage = FrameDamage::from_rects(glow_rects);
            damage = union_frame_damage(damage, glow_damage.clone());
            primary_damage = union_frame_damage(primary_damage, glow_damage);
        }
        let annotation_revision = self.shell.annotation_revision();
        if annotation_revision != self.last_annotation_revision {
            let current_bounds: Vec<tessera_primitives::Rect> = self
                .shell
                .annotation_strokes()
                .iter()
                .filter_map(|s| s.logical_bounds())
                .filter_map(|r| {
                    tessera_composite::presentation::logical_to_physical(r, scale, physical_size)
                })
                .collect();
            let mut stroke_damage_rects =
                std::mem::replace(&mut self.last_annotation_bounds, current_bounds.clone());
            stroke_damage_rects.extend(current_bounds);
            self.last_annotation_revision = annotation_revision;
            if !stroke_damage_rects.is_empty() {
                let stroke_damage = FrameDamage::from_rects(stroke_damage_rects);
                damage = union_frame_damage(damage, stroke_damage.clone());
                primary_damage = union_frame_damage(primary_damage, stroke_damage);
            }
        }
        let overlay_buffer_changed = assessed_damage.overlay_buffer_changed;
        let changed_overlay_surfaces = assessed_damage.changed_overlay_surfaces;
        let mut sampled_surface_ids = assessed_damage.sampled_surface_ids;
        let has_mirror_target = has_active_mirror_target(self.server.output_infos(), |connector| {
            self.output_targets.contains_key(connector)
        });
        let cursor_plane_changed = self.hardware_cursor_available()
            && (self.damage.last_presented_cursor != Some((cursor_shape, cursor_hidden))
                || self.damage.last_presented_client_cursor != client_cursor_key
                || (hw_cursor_visible
                    && (self.damage.last_presented_cursor_position != Some(cursor_position)
                        || self.damage.last_presented_cursor_hotspot
                            != Some(last_committed_hotspot)
                        || self.damage.last_presented_cursor_pixels
                            != Some(last_committed_sprite_size))));
        let cursor_only_eligible = matches!(damage, FrameDamage::None)
            && !has_mirror_target
            && cursor_plane_changed
            && frame_capture.is_none()
            && !stream_forcing_due
            && !self.capture.streams.any_output_live()
            && self.capture.pending_capture.is_none()
            && self
                .interaction_domains
                .pending_interaction_domain_capture
                .is_none()
            && !self.capture.screenshot_freeze.armed
            && !self.server.lock_confirmation_pending()
            && !self.server.retired_buffers_pending();
        if cursor_only_eligible {
            let now = std::time::Instant::now();
            let on_vrr = self.pointer_on_vrr_output();
            let refresh_interval = self.presentation_interval();
            if let tessera_composite::presentation::CursorCommitDecision::Defer(deadline) = self
                .bypass
                .vrr_cursor_throttle
                .allow_cursor_only_commit(now, on_vrr, false, refresh_interval)
            {
                self.drain_shell_chrome_events();
                return Ok(match deadline {
                    Some(at) => PresentationOutcome::RetryAt { at },
                    None => PresentationOutcome::Retry {
                        wait: RetryWait::BackendEvent,
                    },
                });
            }
            let cursor_commit_start = std::time::Instant::now();
            let cursor_commit_res = self.host.present_cursor();
            self.active_frame_profile.stages.cursor_us =
                self.active_frame_profile.stages.cursor_us.saturating_add(
                    tessera_composite::presentation::duration_to_us(cursor_commit_start.elapsed()),
                );
            match cursor_commit_res {
                Ok(()) => {
                    self.bypass.vrr_cursor_throttle.note_cursor_commit(now);
                    self.bypass.last_submission_was_cursor_only = true;
                    // A cursor-plane commit redraws no client content: it must
                    // pace clients via `wl_callback.done` without claiming any
                    // surface was presented.
                    self.server.send_frame_callbacks(
                        self.server.monotonic_ms(),
                        PresentedSurfaces::Nothing,
                    );
                    self.damage.last_presented_cursor = Some((cursor_shape, cursor_hidden));
                    self.damage.last_presented_client_cursor = client_cursor_key;
                    self.damage.last_presented_cursor_position = Some(cursor_position);
                    self.damage.last_presented_cursor_hotspot =
                        hw_cursor_visible.then_some(last_committed_hotspot);
                    self.damage.last_presented_cursor_pixels =
                        hw_cursor_visible.then_some(last_committed_sprite_size);
                    self.renderer.gc(self.server.live_surface_ids());
                    self.renderer.begin_frame();
                    self.frame_count += 1;
                    self.drain_shell_chrome_events();
                    return Ok(PresentationOutcome::Submitted);
                }
                Err(HostError::Drm(DrmError::CursorFallback)) => {
                    // The backend disabled the cursor plane. Repaint this
                    // frame with the software cursor (and composited client
                    // cursor overlay if active) rather than showing one
                    // cursorless refresh.
                    client_cursor_on_hw_plane = false;
                    client_cursor_key = None;
                    self.damage.reset_cursor_baseline();
                    damage = FrameDamage::Full;
                }
                Err(HostError::Drm(
                    DrmError::Busy
                    | DrmError::FlipTimeout
                    | DrmError::Inactive
                    | DrmError::Reconfigured,
                )) => {
                    // Nothing was presented and no damage baseline was
                    // consumed, so the retry stays on the cheap cursor-only
                    // path: the unpresented position keeps
                    // `cursor_plane_changed` true next frame. The backend owns
                    // the flip that must retire before this commit can retry.
                    self.drain_shell_chrome_events();
                    return Ok(PresentationOutcome::Retry {
                        wait: RetryWait::BackendEvent,
                    });
                }
                Err(HostError::Drm(DrmError::ScanoutUnsupported)) => {
                    damage = FrameDamage::Full;
                }
                Err(error) => return Err(error.into()),
            }
        }
        // Cursor-only KMS commits are not enough when a mirror target is
        // active: source outputs own a hardware cursor plane, but a mirror
        // target has no cursor plane and must redraw its cursor. On the
        // per-output target path this routes through a localized mirror-only
        // pass without forcing full desktop redraws; only the legacy union
        // fallback needs full damage (ADR-0250, `[INV-ARCH-160]`).
        let mirror_cursor_dirty = cursor_plane_changed && has_mirror_target;
        if mirror_cursor_dirty && !self.can_render_output_targets() {
            damage = FrameDamage::Full;
            primary_damage = FrameDamage::Full;
        }
        if matches!(damage, FrameDamage::None)
            && !mirror_cursor_dirty
            && frame_capture.is_none()
            && !stream_forcing_due
            && self.capture.pending_capture.is_none()
            && self
                .interaction_domains
                .pending_interaction_domain_capture
                .is_none()
            && !self.capture.screenshot_freeze.armed
            && !self.server.lock_confirmation_pending()
        {
            // Nothing visible changed: skip the render and the atomic commit
            // — the scanout contents are already correct, so presenting
            // would be pure waste. Release any retired client buffers whose
            // prior composited GPU read is already fenced/complete so clients
            // never deadlock on `NoDamage` (ADR-0250, `[INV-ARCH-159]`).
            self.release_idle_retired_buffers();
            let callbacks_sent = self.presentation.frame_callbacks_allowed()
                && self
                    .server
                    .send_frame_callbacks(self.server.monotonic_ms(), PresentedSurfaces::Nothing)
                    > 0;
            self.renderer.gc(self.server.live_surface_ids());
            self.renderer.begin_frame();
            self.drain_shell_chrome_events();
            return Ok(PresentationOutcome::NoDamage { callbacks_sent });
        }
        // Direct-scanout fast path: a single opaque dma-buf client whose actual
        // geometry covers the whole output (and nothing else needing
        // compositing) can
        // be page-flipped directly onto the primary plane, skipping the Vulkan
        // composite. This is the primary-plane zero-GPU-cost path for games,
        // maximized video, and semantic fullscreen alike. A miss or
        // a kernel rejection falls through to the normal composite below.
        // Scanout stays disqualified while any output stream lives
        // (ADR-0130): a page-flipped frame never passes through the
        // compositor, so streams could not capture it.
        //
        // While scanout is active the renderer never composites, so the damage
        // tracker's per-surface generation baselines go stale: a client that
        // committed frames entirely through the scanout path looks "unchanged"
        // to it. Leaving scanout must therefore force a full redraw the next
        // composite, or the fallback frame could skip rendering and show a
        // frozen image.
        let was_scanout = self.bypass.primary_plane_state.is_direct();
        let output_layer_plans = self.plan_output_layers(
            plane_surfaces,
            physical_size,
            logical_size,
            scale,
            cursor_hidden,
            client_cursor_on_hw_plane,
            frame_capture.is_some() || self.capture.streams.any_output_live(),
        );
        for overlay in &output_layer_plans.overlays {
            self.bypass
                .overlay_telemetry
                .record(self.host.name(), &overlay.plan);
        }
        for underlay in &output_layer_plans.underlays {
            self.bypass
                .underlay_telemetry
                .record(self.host.name(), &underlay.plan);
        }
        let mut wanted_overlays = std::collections::BTreeMap::new();
        if !mirror_present && self.bypass.direct_outputs.is_empty() {
            let mut candidate_outputs = std::collections::BTreeSet::new();
            for audit in &output_layer_plans.overlays {
                if let Some(output) = audit.output.as_deref() {
                    candidate_outputs.insert(output);
                }
            }
            for audit in &output_layer_plans.underlays {
                if let Some(output) = audit.output.as_deref() {
                    candidate_outputs.insert(output);
                }
            }
            for output in candidate_outputs {
                if let Some(placement) =
                    tessera_composite::presentation::OutputPlaneAssignment::resolve(
                        self.bypass.presentation_policy,
                        output,
                        &output_layer_plans.primary,
                        output_layer_plans
                            .overlays
                            .iter()
                            .find(|audit| audit.output.as_deref() == Some(output))
                            .map(|audit| (&audit.plan, audit.target)),
                        output_layer_plans
                            .underlays
                            .iter()
                            .find(|audit| audit.output.as_deref() == Some(output))
                            .map(|audit| (&audit.plan, audit.target)),
                        self.output_targets.contains_key(output),
                    )
                    .into_bypass_placement()
                {
                    wanted_overlays.insert(output.to_owned(), placement);
                }
            }
        }
        let overlay_changes = self.bypass.plane_state.reconcile_outputs(wanted_overlays);
        let any_overlay_primary_repaint = overlay_changes
            .values()
            .any(|change| change.requires_primary_repaint());
        let overlay_steady_updated = !self.bypass.plane_state.is_empty()
            && !any_overlay_primary_repaint
            && overlay_changes.values().all(|change| {
                matches!(
                    change,
                    tessera_composite::presentation::AuxPlaneChange::Updated
                )
            });
        if any_overlay_primary_repaint {
            self.damage.force_full_redraw = true;
            self.invalidate_all_surface_damage();
            damage = FrameDamage::Full;
            primary_damage = FrameDamage::Full;
            if self.bypass.plane_state.is_empty() {
                log::info!("{}: plane bypass inactive; compositing", self.host.name());
            } else {
                for (output, change) in &overlay_changes {
                    if change.requires_primary_repaint()
                        && let Some(overlay) = self.bypass.plane_state.active_for(output)
                    {
                        log::info!(
                            "{}: {} active for window {:?} on {} at {:?}",
                            self.host.name(),
                            if overlay.is_below_primary() {
                                "aux-plane below primary (underlay)"
                            } else {
                                "aux-plane above primary (overlay)"
                            },
                            overlay.window,
                            overlay.output,
                            overlay.target
                        );
                    }
                }
            }
        }
        if output_layer_plans.direct_targets.len() > 1 {
            let mut direct_fences = Vec::with_capacity(output_layer_plans.direct_targets.len());
            let mut all_ok = true;
            for (target, plan) in &output_layer_plans.direct_targets {
                let Some(candidate) = plan.direct_candidate() else {
                    all_ok = false;
                    break;
                };
                let scanout_commit_start = std::time::Instant::now();
                let scanout_res = self.host.present_scanout(candidate, target);
                self.active_frame_profile.stages.commit_us =
                    self.active_frame_profile.stages.commit_us.saturating_add(
                        tessera_composite::presentation::duration_to_us(
                            scanout_commit_start.elapsed(),
                        ),
                    );
                match scanout_res {
                    Ok(fence) => direct_fences.push(fence),
                    Err(error) => {
                        log::warn!(
                            "{}: multi-target direct scanout to {target} failed: {error}",
                            self.host.name()
                        );
                        all_ok = false;
                        break;
                    }
                }
            }
            if all_ok {
                self.active_frame_profile.path =
                    tessera_composite::presentation::FramePath::DirectScanout;
                if let Some((_, plan)) = output_layer_plans.direct_targets.first()
                    && let Some(candidate) = plan.direct_candidate()
                {
                    self.bypass.primary_plane_state.commit_direct(candidate.id);
                }
                let targets = output_layer_plans
                    .direct_targets
                    .iter()
                    .map(|(target, _)| target.clone())
                    .collect::<std::collections::BTreeSet<_>>();
                let target_refs = targets.iter().map(String::as_str).collect::<Vec<_>>();
                self.bypass.direct_outputs = targets.clone();
                self.bypass.plane_state.deactivate_all();
                self.capture.streams.accumulate_damage(&damage);
                self.server.acknowledge_presented_surface_damage_on_outputs(
                    sampled_surface_ids.iter(),
                    false,
                    Some(&target_refs),
                );
                let merged = tessera_platform::sync::merge_completions(direct_fences);
                self.release_retired_buffers_after_direct_scanout(&target_refs, merged);
                self.server.send_frame_callbacks_on_outputs(
                    self.server.monotonic_ms(),
                    PresentedSurfaces::Sampled {
                        ids: &sampled_surface_ids,
                        drew_preview_sources: false,
                    },
                    Some(&target_refs),
                );
                self.damage.last_presented_cursor = Some((cursor_shape, cursor_hidden));
                self.damage.last_presented_client_cursor = client_cursor_key;
                self.damage.last_presented_cursor_position = Some(cursor_position);
                self.damage.last_presented_cursor_hotspot =
                    hw_cursor_visible.then_some(last_committed_hotspot);
                self.damage.last_presented_cursor_pixels =
                    hw_cursor_visible.then_some(last_committed_sprite_size);
                self.damage.force_full_redraw = false;
                self.renderer.gc(self.server.live_surface_ids());
                self.renderer.begin_frame();
                self.frame_count += 1;
                self.bypass
                    .scanout_telemetry
                    .record_success(self.host.name());
                self.drain_shell_chrome_events();
                return Ok(PresentationOutcome::Submitted);
            }
            // Some targets may already be direct. Composite all on the
            // fallback; that reclaims every primary plane coherently.
            self.bypass.direct_outputs.clear();
        }

        let primary_plane_plan = &output_layer_plans.primary;
        if let Some(candidate) = primary_plane_plan.direct_candidate() {
            let scanout_target = output_layer_plans
                .scanout_target
                .clone()
                .unwrap_or_default();
            let scanout_commit_start = std::time::Instant::now();
            let scanout_result = self.host.present_scanout(candidate, &scanout_target);
            self.active_frame_profile.stages.commit_us =
                self.active_frame_profile.stages.commit_us.saturating_add(
                    tessera_composite::presentation::duration_to_us(scanout_commit_start.elapsed()),
                );
            match scanout_result {
                Ok(completion_fence) => {
                    self.active_frame_profile.path =
                        tessera_composite::presentation::FramePath::DirectScanout;
                    let entered_scanout =
                        self.bypass.primary_plane_state.commit_direct(candidate.id);
                    self.bypass
                        .scanout_telemetry
                        .record_success(self.host.name());
                    if entered_scanout {
                        log::debug!(
                            "{}: direct scanout active for {:#x} (mod {:#x}); composite bypassed",
                            self.host.name(),
                            candidate.drm_format,
                            candidate.modifier,
                        );
                    }
                    // The buffer was scanned out directly: mark the surface
                    // damage acknowledged so the server's damage baseline
                    // stays correct, fire client frame callbacks to keep
                    // pacing, and re-anchor the cursor/minute baselines the
                    // skip-render path consults. Captures and screenshots are
                    // disqualified by the primary-plane plan, so none run here.
                    // Live output streams disqualify scanout outright
                    // (ADR-0130), so this path never runs while one exists;
                    // a stopped stream's leftover damage still accumulates
                    // for the next captured frame (ADR-0127).
                    self.bypass.direct_outputs.insert(scanout_target.clone());
                    self.bypass.plane_state.deactivate_all();
                    self.capture.streams.accumulate_damage(&damage);
                    // Direct scanout samples exactly one buffer — the
                    // candidate that is now on the primary plane — so the
                    // damage pass's sampled set is authoritative here.
                    let direct_outputs = [scanout_target.as_str()];
                    self.server.acknowledge_presented_surface_damage_on_outputs(
                        sampled_surface_ids.iter(),
                        false,
                        Some(&direct_outputs),
                    );
                    self.release_retired_buffers_after_direct_scanout(
                        &direct_outputs,
                        completion_fence,
                    );
                    self.server.send_frame_callbacks_on_outputs(
                        self.server.monotonic_ms(),
                        PresentedSurfaces::Sampled {
                            ids: &sampled_surface_ids,
                            drew_preview_sources: false,
                        },
                        Some(&direct_outputs),
                    );
                    self.damage.last_presented_cursor = Some((cursor_shape, cursor_hidden));
                    self.damage.last_presented_client_cursor = client_cursor_key;
                    self.damage.last_presented_cursor_position = Some(cursor_position);
                    self.damage.last_presented_cursor_hotspot =
                        hw_cursor_visible.then_some(last_committed_hotspot);
                    self.damage.last_presented_cursor_pixels =
                        hw_cursor_visible.then_some(last_committed_sprite_size);
                    self.damage.force_full_redraw = false;
                    self.renderer.gc(self.server.live_surface_ids());
                    self.renderer.begin_frame();
                    self.frame_count += 1;
                    self.drain_shell_chrome_events();
                    return Ok(PresentationOutcome::Submitted);
                }
                Err(error) => {
                    // Any rejection (unsupported format, EACCES, reconfigure,
                    // flip timeout) falls through to compositing. Do not change
                    // primary-plane state yet: the previous framebuffer still
                    // owns the plane until the fallback commit succeeds.
                    if matches!(error, HostError::Drm(DrmError::ScanoutUnsupported)) {
                        self.bypass.scanout_telemetry.record_rejection(
                            self.host.name(),
                            tessera_composite::presentation::ScanoutRejection::new(
                                ScanoutRejectReason::KmsRejected,
                                true,
                            ),
                        );
                    }
                    if matches!(error, HostError::Drm(DrmError::CursorFallback)) {
                        // The backend disabled the KMS cursor after rejecting
                        // this commit. The same frame must include the
                        // software cursor (or composited client cursor overlay),
                        // outside any client-only damage scissor. The plane is
                        // disabled until its retry backoff elapses; dropping
                        // the sprite baseline guarantees the re-arm probe
                        // commit is issued.
                        client_cursor_on_hw_plane = false;
                        client_cursor_key = None;
                        damage = FrameDamage::Full;
                        primary_damage = FrameDamage::Full;
                        self.damage.reset_cursor_baseline();
                    }
                    if matches!(
                        error,
                        HostError::Drm(
                            DrmError::Busy
                                | DrmError::FlipTimeout
                                | DrmError::Inactive
                                | DrmError::Reconfigured
                        )
                    ) {
                        if matches!(
                            &error,
                            HostError::Drm(DrmError::Busy | DrmError::FlipTimeout)
                        ) {
                            // No gfx frame was recorded on the direct-scanout
                            // path. Carry the assessed damage to the retry
                            // instead of forcing a full composite.
                            self.damage.pending_damage =
                                Some(match self.damage.pending_damage.take() {
                                    Some(pending) => union_frame_damage(pending, damage.clone()),
                                    None => damage.clone(),
                                });
                        } else {
                            self.damage.force_full_redraw = true;
                        }
                        self.drain_shell_chrome_events();
                        return Ok(PresentationOutcome::Retry {
                            wait: RetryWait::BackendEvent,
                        });
                    }
                    if !matches!(error, HostError::Drm(DrmError::ScanoutUnsupported)) {
                        log::warn!(
                            "{}: direct scanout failed; compositing instead: {error}",
                            self.host.name()
                        );
                    }
                }
            }
        } else if let Some(rejection) = primary_plane_plan.rejection() {
            self.bypass
                .scanout_telemetry
                .record_rejection(self.host.name(), *rejection);
        }
        // Scanout was active last frame but is no longer eligible (a window
        // appeared, the cursor moved, chrome opened…): force a full composite so
        // the resumed render is correct rather than skipped as "unchanged".
        if was_scanout {
            // Direct scanout bypassed gfx's epoch ledger entirely. The first
            // resumed composite has no trustworthy image history.
            self.damage.force_full_redraw = true;
            self.invalidate_all_surface_damage();
            damage = FrameDamage::Full;
            primary_damage = FrameDamage::Full;
        }
        // Zero-GPU overlay-only fast path (ADR-0268): when an active overlay
        // window only swaps its buffer in place and Primary has zero damage,
        // update only the KMS overlay plane without acquiring a Vulkan frame or
        // rewriting Primary.
        let single_physical_output = self
            .server
            .output_infos()
            .iter()
            .filter(|o| o.kind.is_physical())
            .count()
            <= 1;
        let overlay_only_eligible = overlay_steady_updated
            && self.bypass.plane_state.len() == 1
            && matches!(primary_damage, FrameDamage::None)
            && overlay_buffer_changed
            && !was_scanout
            && !mirror_present
            && !mirror_cursor_dirty
            && (!cursor_plane_changed || single_physical_output)
            && frame_capture.is_none()
            && self.capture.pending_capture.is_none()
            && self
                .interaction_domains
                .pending_interaction_domain_capture
                .is_none()
            && self.capture.pending_window_capture.is_none()
            && self.prompts.pending_pick.is_none()
            && !session_locked
            && !self.capture.screenshot_freeze.armed
            && !stream_forcing_due
            && !self.capture.streams.any_output_live()
            && !self.server.lock_confirmation_pending();
        if overlay_only_eligible
            && let Some((active, overlay_surface)) = self.active_overlay_dmabuf()
        {
            match self
                .host
                .present_overlay_only(tessera_platform::host::OverlayLayer {
                    surface: &overlay_surface,
                    output: &active.output,
                    target: active.target,
                    zpos: active.zpos,
                    underlay: active.is_below_primary(),
                    primary_zpos: active.primary_zpos,
                }) {
                Ok(completion_fence) => {
                    let overlay_outputs = [active.output.as_str()];
                    let overlay_ids = [active.surface_id];
                    self.capture.streams.accumulate_damage(&damage);
                    self.server.acknowledge_presented_surface_damage_on_outputs(
                        overlay_ids.iter(),
                        false,
                        Some(&overlay_outputs),
                    );
                    self.release_retired_buffers_after_direct_scanout(
                        &overlay_outputs,
                        completion_fence,
                    );
                    self.server.send_frame_callbacks_on_outputs(
                        self.server.monotonic_ms(),
                        PresentedSurfaces::Sampled {
                            ids: &overlay_ids,
                            drew_preview_sources: false,
                        },
                        Some(&overlay_outputs),
                    );
                    self.damage.last_presented_cursor = Some((cursor_shape, cursor_hidden));
                    self.damage.last_presented_client_cursor = client_cursor_key;
                    self.damage.last_presented_cursor_position = Some(cursor_position);
                    self.damage.last_presented_cursor_hotspot =
                        hw_cursor_visible.then_some(last_committed_hotspot);
                    self.damage.last_presented_cursor_pixels =
                        hw_cursor_visible.then_some(last_committed_sprite_size);
                    self.damage.force_full_redraw = false;
                    self.renderer.gc(self.server.live_surface_ids());
                    self.renderer.begin_frame();
                    self.frame_count += 1;
                    self.drain_shell_chrome_events();
                    return Ok(PresentationOutcome::Submitted);
                }
                Err(HostError::Drm(DrmError::Busy | DrmError::FlipTimeout)) => {
                    self.damage.pending_damage = Some(match self.damage.pending_damage.take() {
                        Some(pending) => union_frame_damage(pending, damage),
                        None => damage,
                    });
                    self.drain_shell_chrome_events();
                    return Ok(PresentationOutcome::Retry {
                        wait: RetryWait::BackendEvent,
                    });
                }
                Err(HostError::Drm(DrmError::CursorFallback)) => {
                    client_cursor_on_hw_plane = false;
                    client_cursor_key = None;
                    damage = FrameDamage::Full;
                    primary_damage = FrameDamage::Full;
                    self.damage.reset_cursor_baseline();
                }
                Err(error) => {
                    log::warn!(
                        "{}: overlay-only commit rejected ({error}); falling back to composition",
                        self.host.name()
                    );
                    self.bypass.plane_state.deactivate_all();
                    self.damage.force_full_redraw = true;
                    self.invalidate_all_surface_damage();
                    damage = FrameDamage::Full;
                    primary_damage = FrameDamage::Full;
                }
            }
        }
        // Normal DRM frames use one native target per physical output. The
        // union path remains for capture/screenshot frames and for complex
        // chrome states that still own union-coupled state.
        if frame_capture.is_none()
            && self.capture.pending_capture.is_none()
            && self
                .interaction_domains
                .pending_interaction_domain_capture
                .is_none()
            && self.capture.pending_window_capture.is_none()
            && self.prompts.pending_pick.is_none()
            && !session_locked
            && !self.capture.screenshot_freeze.armed
            && !stream_forcing_due
            && !self.capture.streams.any_output_live()
            && self.can_render_output_targets()
        {
            let outcome = self.render_output_targets(
                &damage,
                &primary_damage,
                &changed_overlay_surfaces,
                &sampled_surface_ids,
                cursor_shape,
                cursor_hidden,
                client_cursor_on_hw_plane,
                client_cursor_key,
                last_committed_hotspot,
                last_committed_sprite_size,
                mirror_cursor_dirty,
                window_switcher.as_ref(),
            );
            self.drain_shell_chrome_events();
            return outcome;
        }

        // Opportunistic stream capture: this frame composites for real
        // damage, so every due SHM stream may piggyback on it with the
        // shared readback — between the forced frames its cadence already
        // guarantees (ADR-0130). One-shot captures keep priority; a locked
        // or inactive session simply produces no stream frames (the streams
        // survive). When any due SHM stream negotiated the embedded cursor
        // mode, the readback carries a cursor snapshot along so the worker
        // can produce a composited twin next to the pristine frame
        // (ADR-0127).
        if frame_capture.is_none()
            && self.capture.pending_capture.is_none()
            && !self.capture.stream_job_in_flight
            && !session_locked
            && self.host.is_active()
            && !self.capture.capture_worker.is_busy()
            && self.capture.streams.any_shm_due(std::time::Instant::now())
        {
            frame_capture = Some(FrameCapture {
                crop: None,
                target: CaptureTarget::Stream,
                cursor: self.stream_shm_cursor_state(),
            });
        }
        // Bounded frame acquire (Optics ADR-0124 / ADR-0199 integration).
        //
        // Scale the acquire wait to `refresh_interval / 4` clamped to 1..=2 ms:
        // long enough to absorb minor GPU jitter, yet short enough that a
        // backed-up GPU under compile load yields back to the event loop and
        // `libinput` without missing high-refresh vblank budgets.
        let acquire_timeout_ns =
            output_target::frame_acquire_timeout_ns(self.presentation_interval());
        // A frosted or glass body shows a blur of what surrounds it, so damage
        // inside its sampling reach repaints the whole body (ADR-0253).
        if let Some(plan) = backdrop::plan_desktop(&self.shell, self.server, scale, physical_size) {
            self.active_frame_profile
                .flags
                .insert(tessera_composite::presentation::FrameFlags::HAD_BACKDROP);
            damage = plan.widen(damage);
        }
        if matches!(damage, FrameDamage::Full) {
            self.active_frame_profile
                .flags
                .insert(tessera_composite::presentation::FrameFlags::DAMAGE_FULL);
        }
        let current_damage = damage.to_gfx_damage();
        // Read before the surface/canvas borrows below (ADR-0273).
        let composited_cursor = self.uses_software_cursor();
        let acquire_start = std::time::Instant::now();
        let acquire_result = self
            .surface
            .begin_frame_timeout_with_damage(acquire_timeout_ns, &current_damage);
        self.active_frame_profile.stages.acquire_us =
            self.active_frame_profile.stages.acquire_us.saturating_add(
                tessera_composite::presentation::duration_to_us(acquire_start.elapsed()),
            );
        let render_stage_start = std::time::Instant::now();
        let mut single_surface_shell_us: u32 = 0;
        let disarm_freeze_after_present;
        match acquire_result {
            Ok(mut frame) => {
                use gpu_timing::CpuStage;
                let mut cpu = gpu_timing::CpuRecording::start();
                let frame_slot = frame.index() as usize;
                // Damage belongs to the swapchain image the presentation
                // engine handed us, not to the GPU frame slot. gfx owns that
                // ledger and answers with the exact scope this image must
                // repaint; the compositor no longer maintains a parallel
                // per-image history.
                let image_index = frame.image_index() as usize;
                let repaint = FrameDamage::for_canvas_repaint(frame.repaint_scope()?);
                let gpu_sample = self.gpu_timing.begin(
                    &frame,
                    "union",
                    &damage,
                    &repaint,
                    self.damage.client_damage.assessment_sequence(),
                    &mut self.active_frame_profile.pixels,
                );
                let gpu = gpu_sample.is_some();
                cpu.end_stage(CpuStage::Queries);
                gpu_timing::begin(gpu, &frame, c"recorded");
                self.renderer.begin_frame();
                let render_geometry = RenderGeometry {
                    logical_size,
                    scale,
                };
                // When an unoccluded fullscreen surface owns the output with
                // no active transition, workspace slide, or vista, the
                // wallpaper (both 2D background and 3D model) cannot reach any
                // output pixel and is elided.
                let wallpaper_occluded = {
                    self.shell.vista_reveal().is_none()
                        && !session_locked
                        && !self.capture.screenshot_freeze.active()
                        && !self.server.workspace_slide_pending()
                        && !self.server.transitions_pending()
                        && self.space_use.client_owns_output()
                };
                let model_active = !wallpaper_occluded
                    && self
                        .wallpaper
                        .as_ref()
                        .is_some_and(wallpaper::Wallpaper::has_model);
                // Vista mode (M9) swaps the whole client scene for the
                // thumbnail grid and skips the backdrop graph capture path.
                // The grid stays up while the reveal animation runs in
                // either direction: keying the swap on `open` alone would
                // pop the desktop back the instant the close fade starts,
                // stranding the chrome's cell frames mid-flight.
                let reveal = self.shell.vista_reveal();
                let vista_active = reveal.is_some();
                let vista_progress = reveal.unwrap_or_default();
                let vista_layout = if vista_active {
                    self.shell.vista_layout()
                } else {
                    None
                };
                // A screenshot freeze session replaces the whole frame with
                // the trigger-frame snapshot: the capture frame renders the
                // desktop scene *and* the chrome into an offscreen target
                // below; later frames blit that snapshot and draw only the
                // selector on top. The backdrop graph stays off for the
                // whole session.
                let freeze_capturing = self.capture.screenshot_freeze.needs_capture();
                // Compositor blurred shadows (ADR-0139): render masks and
                // record the shadow passes at this pass boundary, before any
                // output pass opens. The borrowed filter outputs are placed
                // by `tessera-composite` inside the client-scene pass below.
                // Exclude occluded windows so floating windows covered by a
                // fullscreen or maximized surface never record offscreen masks
                // or Gaussian blur compute dispatches. Vista replaces the
                // client scene with a thumbnail grid that draws every window
                // (occluded ones included), and it does not consume this layer
                // at all, so the occlusion filter applies only outside it.
                let shadow_style = self
                    .config
                    .as_ref()
                    .map(|c| c.ui.window_shadow)
                    .unwrap_or_default();
                // Exact physical render area of the currently open output
                // pass. Full-output and offscreen-target passes leave it empty.
                // The merged desktop-and-chrome pass uses this scope to decide
                // whether visible optics-ui chrome intersects the repaint.
                let output_damage_scope = frame_damage_scope(&repaint, physical_size);

                // [INV-ARCH-70]: the frame sampled client dma-bufs beyond the
                // visible desktop set whenever it drew vista thumbnails,
                // the window switcher's live cards, the workspace rail's live
                // miniatures, or a workspace-slide source page. Those buffers
                // are owned by this frame too, so the acknowledgement cannot be
                // restricted to the damage pass's own set (see
                // `Server::acknowledge_presented_surface_damage`).
                let drew_preview_sources = vista_active
                    || window_switcher.is_some()
                    || self.server.workspace_slide_pending();

                let shell_requires_composition = self.shell.requires_composition();

                if freeze_capturing && !self.capture.screenshot_freeze.failed {
                    if !self.capture.screenshot_freeze.ensure_target(
                        self.device,
                        self.surface,
                        frame_slot,
                        physical_size,
                    ) {
                        self.capture.screenshot_freeze.failed = true;
                    } else if let Some(target) =
                        self.capture.screenshot_freeze.target_mut(frame_slot)
                    {
                        // The frozen frame shows chrome in its material too
                        // (ADR-0253). Its own executor: sharing the live
                        // backdrop's capture or filter slots in one frame would
                        // give their images a second writer.
                        let freeze_plan = if shell_requires_composition
                            || self.server.shell_panel_presented()
                        {
                            backdrop::plan_desktop(&self.shell, self.server, scale, physical_size)
                        } else {
                            None
                        };
                        let freeze_prepared_desktop = (!vista_active && window_switcher.is_none())
                            .then(|| PreparedDesktopFrames::collect(self.server));
                        let freeze_slab = match freeze_plan.as_ref() {
                            Some(plan) => {
                                let captured = match self.freeze_backdrop.capture_target(
                                    self.device,
                                    0,
                                    frame_slot,
                                    plan,
                                ) {
                                    Some(capture) => backdrop::capture_desktop(
                                        self.canvas,
                                        self.device,
                                        &mut frame,
                                        capture,
                                        &mut self.wallpaper,
                                        plan,
                                        logical_size,
                                        self.clear,
                                        true,
                                        |canvas, wallpaper| {
                                            draw_direct_desktop_scene(
                                                canvas,
                                                self.device,
                                                self.renderer,
                                                self.server,
                                                wallpaper,
                                                &self.windows.windows,
                                                &self.all_windows.windows,
                                                render_geometry,
                                                vista_active,
                                                vista_progress,
                                                vista_layout.as_deref(),
                                                window_switcher.as_ref(),
                                                color_scheme,
                                                shadow_style,
                                                None,
                                                freeze_prepared_desktop.as_ref(),
                                            )
                                        },
                                    ),
                                    None => Err(optics_gfx::Error(
                                        optics_gfx::sys::optics_gfx_result::OPTICS_GFX_ERROR_OUT_OF_MEMORY,
                                    )),
                                };
                                match captured {
                                    Ok(()) => {
                                        self.freeze_backdrop.compose(self.device, &frame, 0, plan)
                                    }
                                    Err(error) => {
                                        self.freeze_backdrop.capture_failed(error);
                                        None
                                    }
                                }
                            }
                            None => None,
                        };
                        let capture_ok = (|| -> Result<(), optics_gfx::Error> {
                            let s1 = self.canvas.begin_session(
                                optics_gfx::ImageTarget {
                                    frame: &mut frame,
                                    image: target,
                                },
                                optics_gfx::CanvasPassOptions {
                                    clear: Some(self.clear),
                                    damage: Vec::new(),
                                },
                            )?;
                            draw_wallpaper_background(
                                &s1,
                                self.device,
                                &mut self.wallpaper,
                                logical_size,
                                scale,
                            );
                            s1.end()?;

                            if model_active && let Some(wallpaper) = self.wallpaper.as_mut() {
                                wallpaper.draw_model_to(self.device, &mut frame, target);
                            }

                            let s2 = self.canvas.begin_session(
                                optics_gfx::ImageTarget {
                                    frame: &mut frame,
                                    image: target,
                                },
                                optics_gfx::CanvasPassOptions {
                                    clear: None,
                                    damage: Vec::new(),
                                },
                            )?;
                            draw_direct_desktop_scene(
                                &s2,
                                self.device,
                                self.renderer,
                                self.server,
                                self.wallpaper.as_ref(),
                                &self.windows.windows,
                                &self.all_windows.windows,
                                render_geometry,
                                vista_active,
                                vista_progress,
                                vista_layout.as_deref(),
                                window_switcher.as_ref(),
                                color_scheme,
                                shadow_style,
                                None,
                                freeze_prepared_desktop.as_ref(),
                            )?;
                            if let Some(slab) = freeze_slab.as_ref() {
                                slab.draw(&s2);
                            }
                            if !vista_active {
                                draw_shell_panel(
                                    &s2,
                                    self.device,
                                    self.renderer,
                                    self.server,
                                    scale,
                                );
                            }
                            let freeze_annotation_strokes = self.shell.annotation_strokes();
                            draw_annotation_strokes(&s2, &freeze_annotation_strokes, scale);

                            let (include_live_cursor, cursor_position) =
                                if !human_screenshot_session {
                                    (false, None)
                                } else {
                                    let client_cursor = screenshot_include_cursor
                                        && frozen_trigger_cursor
                                            .is_some_and(|cursor| cursor.client_surface);
                                    (
                                        client_cursor,
                                        client_cursor
                                            .then(|| {
                                                frozen_trigger_cursor.map(|cursor| cursor.position)
                                            })
                                            .flatten(),
                                    )
                                };
                            if shell_requires_composition {
                                let _uploads = self.device.uploads_begin();
                                let shell_submit_start = std::time::Instant::now();
                                if let Err(error) =
                                    unsafe { self.shell.submit(s2.as_raw() as *mut _) }
                                {
                                    log::warn!("compositor: shell chrome render failed: {error}");
                                }
                                single_surface_shell_us = single_surface_shell_us.saturating_add(
                                    tessera_composite::presentation::duration_to_us(
                                        shell_submit_start.elapsed(),
                                    ),
                                );
                            }
                            // Draw window-switcher and Dock live-preview thumbnails AFTER
                            // `self.shell.submit` so their client-surface miniatures sit on
                            // top of the opaque FloatingPanel background (`#111622`, alpha=242)
                            // inside `card.geometry.preview` (above the disjoint bottom label
                            // strip `card.geometry.label`).
                            if !session_locked {
                                if let Some(presentation) = window_switcher.as_ref() {
                                    draw_window_switcher_cards(
                                        &s2,
                                        self.device,
                                        self.renderer,
                                        self.server,
                                        &self.windows.windows,
                                        scale,
                                        presentation,
                                    );
                                }
                                draw_client_overlays(
                                    &s2,
                                    self.device,
                                    self.renderer,
                                    self.server,
                                    &self.windows.windows,
                                    scale,
                                    include_live_cursor,
                                    cursor_position,
                                );
                            }
                            if human_screenshot_session
                                && screenshot_include_cursor
                                && let Some(cursor) = frozen_trigger_cursor
                                && !cursor.hidden
                                && !cursor.client_surface
                            {
                                draw_software_cursor(
                                    &s2,
                                    self.device,
                                    &mut self.cursor_cache,
                                    cursor.position,
                                    cursor.shape,
                                    scale,
                                );
                            }
                            s2.end()?;
                            Ok(())
                        })();
                        if capture_ok.is_ok() {
                            self.capture.screenshot_freeze.mark_captured(frame_slot);
                        } else {
                            self.capture.screenshot_freeze.failed = true;
                        }
                    }
                }

                // When a participating full-screen surface (e.g. an open
                // Control Center at full reveal opacity) completely occludes
                // the desktop and no consumer of the desktop scene is live,
                // skip the redundant base desktop pass and render the shell
                // directly into a single clearing pass.
                //
                // The consumer list below is exhaustive and load-bearing: every
                // surface that draws scene-derived content (vista thumbnails, the interactive
                // screenshot picker's scrim, the window switcher, live window
                // previews) must appear here, or it renders over the clear
                // colour instead of the desktop (ADR-0181, [INV-ARCH-65]).
                let desktop_occluded = shell_requires_composition
                    && self.shell.occludes_desktop()
                    && !vista_active
                    && !self.shell.screenshot_active()
                    && !self.capture.screenshot_freeze.active()
                    && !session_locked
                    && window_switcher.is_none();

                let overlay_session = if desktop_occluded {
                    gpu_timing::begin(gpu, &frame, c"desktop");
                    let s = self.canvas.begin_session(
                        &mut frame,
                        optics_gfx::CanvasPassOptions {
                            clear: Some(self.clear),
                            /* Moved, not cloned: this branch is the mutually
                             * exclusive alternative to the overlay pass below,
                             * so the scope has exactly one consumer on each
                             * path. */
                            damage: output_damage_scope,
                        },
                    )?;
                    let _uploads = self.device.uploads_begin();
                    // A shell draw failure must not abort the frame: the canvas
                    // session is still open and the compositor can still present
                    // the desktop scene, exactly as the screenshot path below
                    // degrades. Propagating here would drop a live
                    // `CanvasSession` mid-pass and forfeit the whole frame.
                    let shell_submit_start = std::time::Instant::now();
                    if let Err(error) = unsafe { self.shell.submit(s.as_raw() as *mut _) } {
                        log::warn!("compositor: shell chrome render failed: {error}");
                    }
                    single_surface_shell_us = single_surface_shell_us.saturating_add(
                        tessera_composite::presentation::duration_to_us(
                            shell_submit_start.elapsed(),
                        ),
                    );
                    s
                } else {
                    // Determine upfront whether shell chrome participates in this
                    // pass so desktop surfaces and shell chrome share a single
                    // Canvas pass, eliminating the redundant base-session end
                    // and overlay reopen LOAD round-trip across the 8-bit
                    // surface.
                    let chrome_in_damage_scope = if output_damage_scope.is_empty() {
                        true
                    } else {
                        output_damage_scope.iter().any(|area| {
                            self.shell
                                .chrome_intersects_render_area(*area, scale, logical_size)
                        })
                    };
                    let draw_chrome = shell_requires_composition
                        && chrome_in_damage_scope
                        && (!self.capture.screenshot_freeze.active()
                            || self.capture.screenshot_freeze.opened);

                    // The backdrop beneath frosted / glass chrome (ADR-0253):
                    // captured and filtered at this pass boundary, drawn
                    // between the desktop and the chrome below.
                    let backdrop_plan = if (draw_chrome || self.server.shell_panel_presented())
                        && !self.capture.screenshot_freeze.active()
                    {
                        backdrop::plan_desktop(&self.shell, self.server, scale, physical_size)
                            .and_then(|plan| plan.restrict_to(&output_damage_scope))
                    } else {
                        None
                    };
                    let union_prepared_desktop = (!vista_active
                        && window_switcher.is_none()
                        && !self.capture.screenshot_freeze.active())
                    .then(|| PreparedDesktopFrames::collect(self.server));
                    let backdrop_slab = match backdrop_plan.as_ref() {
                        Some(plan) => {
                            gpu_timing::begin(gpu, &frame, c"backdrop-capture");
                            let captured = match self
                                .backdrop
                                .capture_target(self.device, 0, frame_slot, plan)
                            {
                                Some(capture) => backdrop::capture_desktop(
                                    self.canvas,
                                    self.device,
                                    &mut frame,
                                    capture,
                                    &mut self.wallpaper,
                                    plan,
                                    logical_size,
                                    self.clear,
                                    !wallpaper_occluded,
                                    |canvas, wallpaper| {
                                        draw_direct_desktop_scene(
                                            canvas,
                                            self.device,
                                            self.renderer,
                                            self.server,
                                            wallpaper,
                                            &self.windows.windows,
                                            &self.all_windows.windows,
                                            render_geometry,
                                            vista_active,
                                            vista_progress,
                                            vista_layout.as_deref(),
                                            window_switcher.as_ref(),
                                            color_scheme,
                                            shadow_style,
                                            self.bypass.plane_state
                                                .primary_active()
                                                .map(OffloadedSceneLayer::from_placement),
                                            union_prepared_desktop.as_ref(),
                                        )
                                    },
                                ),
                                None => Err(optics_gfx::Error(
                                    optics_gfx::sys::optics_gfx_result::OPTICS_GFX_ERROR_OUT_OF_MEMORY,
                                )),
                            };
                            gpu_timing::end(gpu, &frame);
                            match captured {
                                Ok(()) => {
                                    gpu_timing::begin(gpu, &frame, c"backdrop-filter");
                                    let slab = self.backdrop.compose(self.device, &frame, 0, plan);
                                    gpu_timing::end(gpu, &frame);
                                    slab
                                }
                                Err(error) => {
                                    self.backdrop.capture_failed(error);
                                    None
                                }
                            }
                        }
                        None => None,
                    };

                    let workspace_glow_output =
                        if !session_locked && !self.capture.screenshot_freeze.active() {
                            self.workspace_glow.prepare(
                                "__union__",
                                self.device,
                                &frame,
                                physical_size.0,
                                physical_size.1,
                                scale,
                                glow_now,
                                reduced_motion,
                            )
                        } else {
                            None
                        };

                    gpu_timing::begin(gpu, &frame, c"desktop");
                    cpu.end_stage(CpuStage::Scene);
                    let active = begin_desktop_output(
                        self.canvas,
                        self.device,
                        &mut frame,
                        &mut self.wallpaper,
                        logical_size,
                        scale,
                        self.clear,
                        output_damage_scope,
                        model_active && !self.capture.screenshot_freeze.active(),
                        wallpaper_occluded,
                    )?;
                    cpu.end_stage(CpuStage::Begin);
                    if self.capture.screenshot_freeze.active() {
                        if let Some(image) = self.capture.screenshot_freeze.image() {
                            active.draw_image(
                                image,
                                0.0,
                                0.0,
                                physical_size.0 as f32,
                                physical_size.1 as f32,
                            );
                        }
                    } else {
                        // A local capture has no pixels for the rest of the
                        // output (or the effect failed), so draw the normal
                        // desktop base once before overlaying the effect.
                        draw_direct_desktop_scene(
                            &active,
                            self.device,
                            self.renderer,
                            self.server,
                            self.wallpaper.as_ref(),
                            &self.windows.windows,
                            &self.all_windows.windows,
                            render_geometry,
                            vista_active,
                            vista_progress,
                            vista_layout.as_deref(),
                            window_switcher.as_ref(),
                            color_scheme,
                            shadow_style,
                            self.bypass
                                .plane_state
                                .primary_active()
                                .map(OffloadedSceneLayer::from_placement),
                            union_prepared_desktop.as_ref(),
                        )?;
                    }

                    cpu.end_stage(CpuStage::DrawDesktop);
                    if let Some(slab) = backdrop_slab.as_ref() {
                        slab.draw(&active);
                    }

                    if !vista_active {
                        draw_shell_panel(&active, self.device, self.renderer, self.server, scale);
                    }

                    if !session_locked && !self.capture.screenshot_freeze.active() {
                        let annotation_strokes = self.shell.annotation_strokes();
                        draw_annotation_strokes(&active, &annotation_strokes, scale);
                    }

                    if let Some(glow) = workspace_glow_output.as_ref() {
                        glow.draw(&active);
                    }

                    if draw_chrome {
                        let _uploads = self.device.uploads_begin();
                        // See the occluded branch above: a shell chrome draw
                        // failure degrades to a chrome-less frame instead of
                        // dropping the still-open session.
                        let shell_submit_start = std::time::Instant::now();
                        if let Err(error) = unsafe { self.shell.submit(active.as_raw() as *mut _) }
                        {
                            log::warn!("compositor: shell chrome render failed: {error}");
                        }
                        single_surface_shell_us = single_surface_shell_us.saturating_add(
                            tessera_composite::presentation::duration_to_us(
                                shell_submit_start.elapsed(),
                            ),
                        );
                    }

                    cpu.end_stage(CpuStage::DrawChrome);
                    // Draw window-switcher and Dock live-preview thumbnails AFTER
                    // `self.shell.submit` so their client-surface miniatures sit on
                    // top of the opaque FloatingPanel background (`#111622`, alpha=242)
                    // inside `card.geometry.preview` (above the disjoint bottom label
                    // strip `card.geometry.label`).
                    if !session_locked
                        && !self.capture.screenshot_freeze.active()
                        && let Some(presentation) = window_switcher.as_ref()
                    {
                        draw_window_switcher_cards(
                            &active,
                            self.device,
                            self.renderer,
                            self.server,
                            &self.windows.windows,
                            scale,
                            presentation,
                        );
                    }

                    active
                };

                // Protocol overlays sit above ordinary shell chrome. A modal
                // screenshot/picker owns the whole frame and suppresses live
                // client overlays without changing Wayland keyboard focus.
                if !session_locked
                    && !self.shell.screenshot_active()
                    && !self.capture.screenshot_freeze.active()
                {
                    let captured_cursor = if freeze_capturing || failed_human_freeze {
                        frozen_trigger_cursor
                    } else if bound_saved_screenshot {
                        bound_screenshot_cursor
                    } else {
                        None
                    };
                    let (include_live_cursor, cursor_position) = if freeze_capturing
                        && !human_screenshot_session
                    {
                        // Portal pick sessions are cursor-free.
                        (false, None)
                    } else if freeze_capturing || failed_human_freeze || bound_saved_screenshot {
                        let client_cursor = screenshot_include_cursor
                            && captured_cursor.is_some_and(|cursor| cursor.client_surface);
                        (
                            client_cursor,
                            client_cursor
                                .then(|| captured_cursor.map(|cursor| cursor.position))
                                .flatten(),
                        )
                    } else {
                        (!client_cursor_on_hw_plane, None)
                    };
                    draw_client_overlays(
                        &overlay_session,
                        self.device,
                        self.renderer,
                        self.server,
                        &self.windows.windows,
                        scale,
                        include_live_cursor,
                        cursor_position,
                    );
                }
                // Finish the freeze snapshot pass: the chrome above rendered
                // into the target as well; protocol overlays are included
                // above it. Resolve that whole trigger frame into the
                // on-screen blit, then open the selector over the frozen
                // screen. On failure the selector opens right away over the
                if self.capture.screenshot_freeze.pending_open
                    && (self.capture.screenshot_freeze.captured
                        || self.capture.screenshot_freeze.failed)
                {
                    // A pending IPC pick opens the selector in its picker
                    // mode (ADR-0054); otherwise this is the Print key.
                    match self.prompts.pending_pick_open.take() {
                        Some(kind) => {
                            if let Some(mode) = screenshot_picker_mode(kind) {
                                self.shell.start_pick(mode);
                            }
                        }
                        None => self.shell.start_screenshot(),
                    }
                    self.shell
                        .set_screenshot_freeze(self.capture.screenshot_freeze.captured);
                    self.capture.screenshot_freeze.mark_opened();
                }
                // Confirmation resets the selector before it draws, so this
                // same presentation frame contains the frozen desktop
                // without the selection overlay. Bind that exact frame to
                // the request: the saved pixels are the trigger frame's.
                //
                // A picker-mode confirm (ADR-0054) answers the waiting IPC
                // request instead of the Print-key file path below.
                let screenshot_region = self.shell.take_screenshot_region();
                let pick_consumed_region = if let Some(region) = screenshot_region
                    && let Some(pick) = self.prompts.pending_pick.take()
                {
                    let _ = pick
                        .reply
                        .send(Ok(tessera_protocol::PickResult::Region { rect: region }));
                    true
                } else {
                    false
                };
                if let Some(region) = screenshot_region.filter(|_| !pick_consumed_region) {
                    capturing_frozen_screenshot = self.capture.screenshot_freeze.active();
                    let path = screenshot_path(&self.capture.screenshot_dir);
                    let ts = self.start.elapsed().as_millis() as u64;
                    let mutation = tessera_protocol::JournalMutation::Screenshot { region: true };
                    if self.capture.capture_worker.reserve() {
                        frame_capture = Some(FrameCapture {
                            crop: Some(region),
                            target: CaptureTarget::Screenshot {
                                path,
                                mutation,
                                ts_mono_ms: ts,
                                origin: tessera_protocol::Origin::Chrome,
                            },
                            cursor: self.capture.screenshot_freeze.trigger_cursor(),
                        });
                    } else {
                        journal_mutation_effect_and_broadcast(
                            &self.journal,
                            &self.ipc,
                            ts,
                            tessera_protocol::Origin::Chrome,
                            mutation,
                            tessera_protocol::Effect::Refused {
                                reason: "another capture is still being processed".into(),
                            },
                        );
                    }
                }
                // The remaining picker results (ADR-0054): a pixel click
                // binds a 1x1 readback of this exact frame; window, whole-
                // output, and cancellation answer immediately.
                if let Some(point) = self.shell.take_picked_point()
                    && let Some(pick) = self.prompts.pending_pick.take()
                {
                    if pick.kind == tessera_protocol::PickKind::Pixel
                        && self.capture.capture_worker.reserve()
                    {
                        frame_capture = Some(FrameCapture {
                            crop: Some(tessera_primitives::Rect::new(point.x, point.y, 1, 1)),
                            target: CaptureTarget::Pixel {
                                point,
                                reply: pick.reply,
                            },
                            cursor: None,
                        });
                    } else {
                        let _ = pick
                            .reply
                            .send(Err("another capture is still being processed".into()));
                    }
                }
                if let Some(id) = self.shell.take_picked_window()
                    && let Some(pick) = self.prompts.pending_pick.take()
                {
                    let result = if self.all_windows.windows.iter().any(|w| w.id == id) {
                        Ok(tessera_protocol::PickResult::Window { id })
                    } else {
                        Err("the picked window is gone".to_owned())
                    };
                    let _ = pick.reply.send(result);
                }
                if let Some(id) = self.shell.take_picked_workspace()
                    && let Some(pick) = self.prompts.pending_pick.take()
                {
                    let result = if self.server.workspace_output_connector(id).is_some() {
                        Ok(tessera_protocol::PickResult::Workspace { id })
                    } else {
                        Err("the picked workspace is gone".to_owned())
                    };
                    let _ = pick.reply.send(result);
                }
                if self.shell.take_pick_output()
                    && let Some(pick) = self.prompts.pending_pick.take()
                {
                    // The window-mode whole-output answer keeps the legacy
                    // bare shape (no connector) for wire compatibility
                    // (ADR-0128).
                    let _ = pick
                        .reply
                        .send(Ok(tessera_protocol::PickResult::Output { connector: None }));
                }
                if let Some(connector) = self.shell.take_picked_output()
                    && let Some(pick) = self.prompts.pending_pick.take()
                {
                    let result = if self
                        .server
                        .output_infos()
                        .iter()
                        .any(|output| output.connector == connector)
                    {
                        Ok(tessera_protocol::PickResult::Output {
                            connector: Some(connector),
                        })
                    } else {
                        Err("the picked output is gone".to_owned())
                    };
                    let _ = pick.reply.send(result);
                }
                if self.shell.take_pick_cancelled()
                    && let Some(pick) = self.prompts.pending_pick.take()
                {
                    let _ = pick.reply.send(Ok(tessera_protocol::PickResult::Cancelled));
                }
                // Safety net: a picker overlay that closed without emitting
                // any event still answers its request (ADR-0054).
                let frozen_pick_closed =
                    self.capture.screenshot_freeze.opened && !self.shell.screenshot_active();
                let vista_pick_closed = self
                    .prompts
                    .pending_pick
                    .as_ref()
                    .is_some_and(|pick| vista_pick_mode(pick.kind).is_some())
                    && !self.shell.vista_active();
                if self.prompts.pending_pick.is_some()
                    && (frozen_pick_closed || vista_pick_closed)
                    && let Some(pick) = self.prompts.pending_pick.take()
                {
                    let _ = pick.reply.send(Ok(tessera_protocol::PickResult::Cancelled));
                }
                // Defer disarming until after the frame is submitted and
                // `submitted` is dropped so the next frame forces a full live
                // repaint across the swapchain ring.
                disarm_freeze_after_present = self
                    .capture
                    .screenshot_freeze
                    .should_disarm(self.shell.screenshot_active());
                if session_locked {
                    draw_lock_scene(
                        &overlay_session,
                        self.device,
                        self.renderer,
                        self.server,
                        &self.windows.windows,
                        physical_size,
                        scale,
                    );
                }
                drain_shell_chrome_events_parts(ShellChromeDrainParts {
                    shell: &mut self.shell,
                    server: self.server,
                    start: self.start,
                    notif_queue: &self.notif_queue,
                    quit_requested: &mut self.quit_requested,
                    ipc: &self.ipc,
                    journal: &self.journal,
                    live: &self.live,
                    pending_app_pick: &mut self.prompts.pending_app_pick,
                    pending_secret_prompt: &mut self.prompts.pending_secret_prompt,
                    desktop: &mut self.desktop,
                    pending_confirm_pick: &mut self.prompts.pending_confirm_pick,
                    pending_capability_pick: &mut self.prompts.pending_capability_pick,
                    host_actions: &mut self.probes.host_actions,
                    status_refresh_tx: &self.probes.status_refresh_tx,
                    damage: &mut self.damage,
                    automatically_paused_interaction_domains: &mut self
                        .interaction_domains
                        .automatically_paused_interaction_domains,
                    capture_worker: &self.capture.capture_worker,
                    pending_interaction_domain_capture: &mut self
                        .interaction_domains
                        .pending_interaction_domain_capture,
                    interaction_domain_render_targets: &mut self
                        .interaction_domains
                        .interaction_domain_render_targets,
                    interaction_domain_processes: &mut self
                        .interaction_domains
                        .interaction_domain_processes,
                    last_interaction_domain_revision: &mut self
                        .interaction_domains
                        .last_interaction_domain_revision,
                    observations: &mut self.interaction_domains.observations,
                });
                if composited_cursor && !capturing_frozen_screenshot {
                    let saved_cursor = frame_capture
                        .as_ref()
                        .filter(|capture| {
                            matches!(&capture.target, CaptureTarget::Screenshot { .. })
                        })
                        .and_then(|capture| capture.cursor);
                    if let Some(cursor) = saved_cursor {
                        if screenshot_include_cursor && !cursor.hidden && !cursor.client_surface {
                            draw_software_cursor(
                                &overlay_session,
                                self.device,
                                &mut self.cursor_cache,
                                cursor.position,
                                cursor.shape,
                                scale,
                            );
                        }
                    } else if !cursor_hidden {
                        draw_software_cursor(
                            &overlay_session,
                            self.device,
                            &mut self.cursor_cache,
                            self.input_acc.cursor,
                            cursor_shape,
                            scale,
                        );
                    }
                }
                cpu.end_stage(CpuStage::DrawOverlays);
                overlay_session.end()?;
                cpu.end_stage(CpuStage::End);
                gpu_timing::end(gpu, &frame);
                let mut capture_for_present = frame_capture.take().and_then(|capture| {
                    let FrameCapture {
                        crop,
                        target,
                        cursor: trigger_cursor,
                    } = capture;
                    let cursor = if matches!(&target, CaptureTarget::Stream) {
                        // Embedded cursor streams (ADR-0127): the binding
                        // carried a filtered cursor state; rasterize the
                        // theme sprite so the worker can blend a composited
                        // twin of this frame next to the pristine one.
                        trigger_cursor.and_then(|cursor| {
                            capture_cursor_snapshot(
                                self.device,
                                &mut self.cursor_cache,
                                cursor.position,
                                cursor.shape,
                                scale,
                            )
                        })
                    } else if screenshot_include_cursor
                        && matches!(&target, CaptureTarget::Screenshot { .. })
                    {
                        if capturing_frozen_screenshot {
                            // The trigger-time cursor is already part of the
                            // frozen image. Adding a readback overlay here
                            // would duplicate it in the saved PNG.
                            None
                        } else if !composited_cursor {
                            trigger_cursor
                                .filter(|cursor| !cursor.hidden && !cursor.client_surface)
                                .and_then(|cursor| {
                                    capture_cursor_snapshot(
                                        self.device,
                                        &mut self.cursor_cache,
                                        cursor.position,
                                        cursor.shape,
                                        scale,
                                    )
                                })
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    let physical_crop = crop.map(|rect| {
                        logical_rect_to_physical(
                            rect,
                            render_geometry.scale,
                            physical_size.0,
                            physical_size.1,
                        )
                    });
                    match request_frame_readback(
                        &mut frame,
                        physical_size,
                        physical_crop,
                        cursor,
                        self.capture.capture_worker.security_generation(),
                    ) {
                        Ok(readback) => Some(PendingCapture { readback, target }),
                        Err(reason) => {
                            refuse_capture_target(
                                &self.capture.capture_worker,
                                target,
                                reason,
                                &self.journal,
                                &self.ipc,
                            );
                            None
                        }
                    }
                });
                let overlay_frame = self.active_overlay_dmabuf().map(|(_, frame)| frame);
                if !self.bypass.plane_state.is_empty() && overlay_frame.is_none() {
                    self.bypass.plane_state.deactivate_all();
                    self.damage.force_full_redraw = true;
                    self.surface.invalidate_damage();
                    log::warn!(
                        "{}: overlay candidate disappeared before present; falling back to composition",
                        self.host.name()
                    );
                    return Ok(PresentationOutcome::Retry {
                        wait: RetryWait::BackendEvent,
                    });
                }
                let render_elapsed_us =
                    tessera_composite::presentation::duration_to_us(render_stage_start.elapsed());
                self.active_frame_profile.stages.shell_us = self
                    .active_frame_profile
                    .stages
                    .shell_us
                    .saturating_add(single_surface_shell_us);
                self.active_frame_profile.stages.render_us = self
                    .active_frame_profile
                    .stages
                    .render_us
                    .saturating_add(render_elapsed_us.saturating_sub(single_surface_shell_us));
                cpu.end_stage(CpuStage::Markers);
                let submit_start = std::time::Instant::now();
                gpu_timing::end(gpu, &frame);
                let submitted = match self.host.submit_frame(frame) {
                    Ok((submitted, completion)) => {
                        if self.host.presents_through_host_swapchain() {
                            self.nested_completion = completion.map(
                                tessera_platform::sync::CompletionFence::into_read_completions,
                            );
                        }
                        let elapsed =
                            tessera_composite::presentation::duration_to_us(submit_start.elapsed());
                        self.active_frame_profile.stages.submit_us = self
                            .active_frame_profile
                            .stages
                            .submit_us
                            .saturating_add(elapsed);
                        self.gpu_timing.submitted(gpu_sample, elapsed);
                        cpu.report(gpu_sample, self.damage.client_damage.assessment_sequence());
                        submitted
                    }
                    Err(error) => {
                        if let Some(capture) = capture_for_present.take() {
                            refuse_capture_target(
                                &self.capture.capture_worker,
                                capture.target,
                                format!("captured frame submission failed: {error}"),
                                &self.journal,
                                &self.ipc,
                            );
                        }
                        return Err(error.into());
                    }
                };
                // The KMS hint is relative to the frame that is actually on
                // screen, not to this image's own last use. gfx's scanout
                // ledger includes every submitted-but-abandoned frame, so a
                // Busy retry cannot under-report changed pixels.
                let scanout_damage = FrameDamage::from_gfx_damage(self.surface.scanout_damage()?);
                let damage_rects = scanout_damage.area_rects();
                let render_scale = self
                    .server
                    .output_infos()
                    .first()
                    .map(|output| output.geometry.scale.as_f32())
                    .filter(|scale| *scale > 0.0)
                    .unwrap_or(1.0);
                let frame_size = self.surface.size();
                let direct_outputs = self.bypass.direct_outputs.clone();
                let direct_damaged = matches!(scanout_damage, FrameDamage::Full)
                    || direct_outputs.iter().any(|connector| {
                        self.server
                            .output_infos()
                            .iter()
                            .find(|output| output.connector == *connector)
                            .is_some_and(|output| {
                                let rect =
                                    tessera_composite::presentation::logical_rect_to_physical(
                                        output.geometry.logical_rect(),
                                        render_scale,
                                        frame_size.0,
                                        frame_size.1,
                                    );
                                damage_rects
                                    .unwrap_or(&[])
                                    .iter()
                                    .any(|damage| damage.intersect(rect).is_some())
                            })
                    });
                let present_targets = if direct_outputs.is_empty() || direct_damaged {
                    None
                } else {
                    let targets = self
                        .server
                        .output_infos()
                        .iter()
                        .filter(|output| {
                            output.kind.is_physical()
                                && !direct_outputs.contains(&output.connector)
                                && !(output.role.is_mirror()
                                    && self.output_targets.contains_key(&output.connector))
                                && !self.host.output_presentation_pending(&output.connector)
                        })
                        .map(|output| output.connector.clone())
                        .collect::<Vec<_>>();
                    (!targets.is_empty()).then_some(targets)
                };
                let target_presentation = self.can_present_union_targets();
                let commit_start = std::time::Instant::now();
                let present_result = if target_presentation {
                    self.bypass.direct_outputs.clear();
                    self.host
                        .compose_only(self.surface, submitted, damage_rects)
                } else if let (Some(active), Some(overlay_surface), None) = (
                    self.bypass.plane_state.primary_active(),
                    overlay_frame.as_ref(),
                    present_targets.as_deref(),
                ) {
                    let is_underlay = active.is_below_primary();
                    let res = self.host.present_with_overlay(
                        self.surface,
                        submitted,
                        damage_rects,
                        tessera_platform::host::OverlayLayer {
                            surface: overlay_surface,
                            output: &active.output,
                            target: active.target,
                            zpos: active.zpos,
                            underlay: active.is_below_primary(),
                            primary_zpos: active.primary_zpos,
                        },
                    );
                    if res.is_ok() {
                        self.active_frame_profile.path = if is_underlay {
                            tessera_composite::presentation::FramePath::Underlay
                        } else {
                            tessera_composite::presentation::FramePath::Overlay
                        };
                    }
                    res
                } else if let Some(targets) = present_targets.as_deref() {
                    let target_refs = targets.iter().map(String::as_str).collect::<Vec<_>>();
                    self.host
                        .present_to(self.surface, submitted, damage_rects, &target_refs)
                } else {
                    self.bypass.direct_outputs.clear();
                    self.host.present(self.surface, submitted, damage_rects)
                };
                self.active_frame_profile.stages.commit_us =
                    self.active_frame_profile.stages.commit_us.saturating_add(
                        tessera_composite::presentation::duration_to_us(commit_start.elapsed()),
                    );
                let completion_fence = match present_result {
                    Ok(fence) => fence,
                    Err(error) => {
                        if !self.bypass.plane_state.is_empty()
                            && matches!(&error, HostError::Drm(DrmError::ScanoutUnsupported))
                        {
                            if let (Some(active), Some(surface)) = (
                                self.bypass.plane_state.primary_active().cloned(),
                                overlay_frame.as_ref(),
                            ) {
                                self.remember_overlay_rejection_for(&active, surface);
                            }
                            self.bypass.plane_state.deactivate_all();
                            self.damage.force_full_redraw = true;
                            self.invalidate_all_surface_damage();
                            log::warn!(
                                "{}: overlay presentation rejected; falling back to composition: {error}",
                                self.host.name()
                            );
                            return Ok(PresentationOutcome::Retry {
                                wait: RetryWait::BackendEvent,
                            });
                        }
                        if let Some(capture) = capture_for_present.take() {
                            refuse_capture_target(
                                &self.capture.capture_worker,
                                capture.target,
                                format!("captured frame was not presented: {error}"),
                                &self.journal,
                                &self.ipc,
                            );
                        }
                        // Transient direct-display conditions (VT switch,
                        // hotplug reconfigure, flip timeout): drop this frame
                        // and keep the session alive instead of exiting.
                        if matches!(
                            error,
                            HostError::Drm(
                                DrmError::Busy
                                    | DrmError::FlipTimeout
                                    | DrmError::Inactive
                                    | DrmError::Reconfigured
                                    | DrmError::CursorFallback
                            )
                        ) {
                            if matches!(&error, HostError::Drm(DrmError::Busy)) {
                                log::debug!(
                                    "{}: previous atomic commit still busy; coalescing frame",
                                    self.host.name()
                                );
                            } else {
                                log::warn!(
                                    "{}: transient present failure; skipping frame: {error}",
                                    self.host.name()
                                );
                            }
                            // Submission already committed this frame's
                            // pixels and history. Busy/timeout retries need no
                            // full repaint: the abandoned image is complete and
                            // the next scope is computed from its new epoch.
                            // Only a backend epoch/geometry/cursor change
                            // invalidates the framebuffer contract.
                            if matches!(
                                &error,
                                HostError::Drm(
                                    DrmError::Inactive
                                        | DrmError::Reconfigured
                                        | DrmError::CursorFallback
                                )
                            ) {
                                self.damage.force_full_redraw = true;
                            }
                            return Ok(PresentationOutcome::Retry {
                                wait: RetryWait::BackendEvent,
                            });
                        }
                        return Err(error.into());
                    }
                };
                let left_scanout = self.bypass.primary_plane_state.commit_composited();
                if left_scanout {
                    log::info!(
                        "{}: compositor reclaimed the primary plane",
                        self.host.name()
                    );
                }
                // Fold the changes the display actually had not seen into
                // every stream's accumulator before any stream-facing sampling
                // below, so a frame captured from this composite carries
                // exactly the damage that produced it (ADR-0127). This is the
                // scanout ledger, not this image's repaint scope: a retried
                // frame's pixels are part of the next captured delta.
                self.capture.streams.accumulate_damage(&scanout_damage);
                if capture_for_present
                    .as_ref()
                    .is_some_and(|capture| matches!(capture.target, CaptureTarget::Stream))
                {
                    // A stream readback is bound to this frame: sample each
                    // due SHM stream's damage for its delivery.
                    self.stash_shm_stream_damage();
                }
                let repaint_label = match &repaint {
                    FrameDamage::Full => "full".to_owned(),
                    FrameDamage::None => "none".to_owned(),
                    FrameDamage::Area(rects) => format!("{} rect(s)", rects.len()),
                };
                let scanout_label = match &scanout_damage {
                    FrameDamage::Full => "full".to_owned(),
                    FrameDamage::None => "none".to_owned(),
                    FrameDamage::Area(rects) => format!("{} rect(s)", rects.len()),
                };
                log::trace!(
                    "present: slot={frame_slot} image={image_index} damage={repaint_label} scanout={scanout_label}"
                );
                if let Some(capture) = capture_for_present {
                    debug_assert!(self.capture.pending_capture.is_none());
                    self.capture.pending_capture = Some(capture);
                }
                // The frame is on its way to scanout: copy it into every due
                // dmabuf stream's capture-surface slot (IPC protocol 25). The
                // frame events go out once each slot's acquire fence signals.
                // Due-ness alone only rides this already-happening composite
                // (ADR-0126); it never caused the frame.
                if dmabuf_stream_capture_due {
                    self.blit_dmabuf_stream_frames(&completion_fence);
                }
                if let Some(overlay) = self.bypass.plane_state.primary_active()
                    && !sampled_surface_ids.contains(&overlay.surface_id)
                {
                    // The overlay surface bypassed the composite pass, but it
                    // is still owned by this presented frame until its page
                    // flip retires.
                    sampled_surface_ids.push(overlay.surface_id);
                }
                let (target_outputs, target_kms_fence) = if target_presentation {
                    let (outputs, kms_fence) =
                        self.present_union_to_targets(cursor_shape, cursor_hidden)?;
                    if outputs.is_empty() {
                        self.damage.pending_damage = Some(FrameDamage::Full);
                        return Ok(PresentationOutcome::Retry {
                            wait: RetryWait::BackendEvent,
                        });
                    }
                    (Some(outputs), kms_fence)
                } else {
                    (None, tessera_platform::sync::CompletionFence::Signaled)
                };
                let presented_outputs = target_outputs
                    .as_ref()
                    .map(|targets| targets.iter().map(String::as_str).collect::<Vec<_>>())
                    .or_else(|| {
                        present_targets
                            .as_ref()
                            .map(|targets| targets.iter().map(String::as_str).collect::<Vec<_>>())
                    });
                self.server.acknowledge_presented_surface_damage_on_outputs(
                    sampled_surface_ids.iter(),
                    drew_preview_sources,
                    presented_outputs.as_deref(),
                );
                if session_locked
                    && self.server.lock_confirmation_pending()
                    && self.host.presents_through_host_swapchain()
                    && self.secure_presentation.nested.is_none()
                {
                    if let Some(completions) = self.nested_completion.clone() {
                        for fd in completions
                            .iter()
                            .filter_map(tessera_primitives::completion::ReadCompletion::sync_file)
                        {
                            if let Err(error) = self.capture.capture_worker.watch_completion(fd) {
                                // The normal maintenance wake can still see this fd.
                                log::debug!(
                                    "nested: secure frame completion wake registration failed: {error}"
                                );
                            }
                        }
                        self.secure_presentation.nested = Some(completions);
                        self.reconcile_secure_presentation();
                    } else {
                        // The released Optics ABI and some GPUs cannot
                        // provide a window submission sync_file.
                        self.device.wait_idle();
                        self.server.presentation_complete();
                    }
                }
                let merged_completion_fence =
                    tessera_platform::sync::merge_completions([completion_fence, target_kms_fence]);
                self.release_retired_buffers_after_composited_frame(
                    presented_outputs.as_deref(),
                    merged_completion_fence,
                );

                // Pace clients: fire frame callbacks for this presentation and
                // complete `wp_presentation_feedback` for exactly the surfaces
                // this frame sampled (ADR-0122, `[INV-ARCH-84]`).
                self.server.send_frame_callbacks_on_outputs(
                    self.server.monotonic_ms(),
                    PresentedSurfaces::Sampled {
                        ids: &sampled_surface_ids,
                        drew_preview_sources,
                    },
                    presented_outputs.as_deref(),
                );

                // The frame landed: re-anchor the present-side damage
                // baselines (cursor, post-resize full redraw).
                self.damage.last_presented_cursor = Some((cursor_shape, cursor_hidden));
                self.damage.last_presented_client_cursor = client_cursor_key;
                self.damage.last_presented_cursor_position = Some(cursor_position);
                self.damage.last_presented_cursor_hotspot =
                    hw_cursor_visible.then_some(last_committed_hotspot);
                self.damage.last_presented_cursor_pixels =
                    hw_cursor_visible.then_some(last_committed_sprite_size);
                self.damage.force_full_redraw = false;

                // When `target_presentation` ran, `present_union_to_targets`
                // already blitted and committed every output target (including
                // mirrors). Running `present_output_targets` again on the same
                // frame would hit `DrmError::Busy` and evict the mirror target.
                if !target_presentation {
                    self.present_output_targets(cursor_shape, cursor_hidden);
                }
                self.frame_count += 1;
                if self.frame_count == 1 {
                    log::info!(
                        "{}: first frame presented (with shell chrome)",
                        self.host.name()
                    );
                }
            }
            Err(error) if error.0 == optics_gfx::sys::optics_gfx_result::OPTICS_GFX_ERROR_BUSY => {
                log::trace!("frame acquire deferred: image lease still held: {error}");
                if let Some(capture) = frame_capture.take() {
                    refuse_capture_target(
                        &self.capture.capture_worker,
                        capture.target,
                        "image lease pending before capture".to_owned(),
                        &self.journal,
                        &self.ipc,
                    );
                }
                self.damage.pending_damage = Some(match self.damage.pending_damage.take() {
                    Some(pending) => union_frame_damage(pending, damage.clone()),
                    None => damage.clone(),
                });
                return Ok(PresentationOutcome::Retry {
                    wait: RetryWait::BackendEvent,
                });
            }
            Err(error)
                if error.0 == optics_gfx::sys::optics_gfx_result::OPTICS_GFX_ERROR_TIMEOUT =>
            {
                // A capture bound by the pre-pass never got its frame; refuse
                // it so the worker lane is released for the next iteration.
                log::debug!("frame acquire timed out: {error}");
                if let Some(capture) = frame_capture.take() {
                    refuse_capture_target(
                        &self.capture.capture_worker,
                        capture.target,
                        "output frame timed out before capture".to_owned(),
                        &self.journal,
                        &self.ipc,
                    );
                }
                // The previous frame's GPU work did not retire inside the
                // frame timeout (or the presentation engine released no
                // swapchain image): transient. No gfx frame exists, so this
                // damage has no epoch entry yet. Carry it forward verbatim;
                // collapsing to Full here is what turned a transient acquire
                // miss into three full-output repaints.
                self.damage.pending_damage = Some(match self.damage.pending_damage.take() {
                    Some(pending) => union_frame_damage(pending, damage.clone()),
                    None => damage.clone(),
                });
                return Ok(PresentationOutcome::Retry {
                    wait: RetryWait::Deadline,
                });
            }
            Err(_) => {
                if let Some(capture) = frame_capture.take() {
                    refuse_capture_target(
                        &self.capture.capture_worker,
                        capture.target,
                        "output changed before capture".to_owned(),
                        &self.journal,
                        &self.ipc,
                    );
                }
                let (nw, nh) = self.host.physical_size();
                match self.surface.resize(nw, nh) {
                    Ok(()) => {}
                    Err(error)
                        if error.0 == optics_gfx::sys::optics_gfx_result::OPTICS_GFX_ERROR_BUSY =>
                    {
                        // A scanout lease still owns the old ring image. Keep
                        // the pending damage and retry once the corresponding
                        // page flip releases it.
                        self.damage.pending_damage =
                            Some(match self.damage.pending_damage.take() {
                                Some(pending) => union_frame_damage(pending, damage.clone()),
                                None => damage.clone(),
                            });
                        return Ok(PresentationOutcome::Retry {
                            wait: RetryWait::BackendEvent,
                        });
                    }
                    Err(error) => return Err(error.into()),
                }
                // The frame size a stream negotiated at start no longer
                // matches the output: freeze each affected stream with
                // `StreamGeometryChanged` so consumers renegotiate at the
                // new geometry instead of compositing mismatched frames
                // (ADR-0126). Runs after the resize so the new surface size
                // is the geometry streams are compared against.
                self.handle_output_geometry_change();
                // Out-of-date / lost: rebuild the swapchain at the current
                // physical size.
                if let Some(capture) = self.capture.pending_capture.take() {
                    refuse_capture_target(
                        &self.capture.capture_worker,
                        capture.target,
                        "output changed before the captured frame became readable".to_owned(),
                        &self.journal,
                        &self.ipc,
                    );
                }
                // The frozen snapshot no longer matches the output geometry;
                // end the session and close the selector rather than
                // presenting a stretched frame or cropping stale pixels.
                if self.capture.screenshot_freeze.armed {
                    self.capture.screenshot_freeze.release_targets();
                    self.shell.set_screenshot_freeze(false);
                    if self.shell.screenshot_active() {
                        self.shell.start_screenshot();
                    }
                }
                self.invalidate_all_surface_damage();
                // Damage tracked against the old framebuffer does not
                // describe the rebuilt one; render the next frame in full.
                self.damage.force_full_redraw = true;
                if let Err(error) = self.surface.prepare_readback() {
                    log::warn!("capture: could not preallocate resized readback staging: {error}");
                }
                // The surface was rebuilt; no backend event exists for it.
                return Ok(PresentationOutcome::Retry {
                    wait: RetryWait::Deadline,
                });
            }
        }

        if disarm_freeze_after_present {
            self.capture.screenshot_freeze.disarm();
            self.shell.set_screenshot_freeze(false);
            self.damage.force_full_redraw = true;
            self.invalidate_all_surface_damage();
        }

        Ok(PresentationOutcome::Submitted)
    }
}
