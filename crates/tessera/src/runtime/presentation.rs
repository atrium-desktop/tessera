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
mod bypass;
mod cursor_plane;
mod output_pass;
mod single_surface;

pub(super) use output_pass::{
    begin_desktop_output, begin_desktop_output_into_image, capture_cursor_snapshot,
    has_active_mirror_target,
};

impl CompositorRuntime<'_> {
    /// All submission paths share one boundary between callback pacing and
    /// display completion. Resolve receipts only for sampled client requests.
    pub(super) fn notify_submission(
        &mut self,
        time_ms: u32,
        presented: PresentedSurfaces<'_>,
        outputs: Option<&[&str]>,
        sample: &dyn Fn(&str) -> Option<std::num::NonZeroU64>,
    ) {
        match self.host {
            Host::Drm(drm) => self.server.send_frame_callbacks_with_output_samples(
                time_ms,
                presented,
                outputs,
                sample,
                Some(&mut |name| drm.pending_flip_receipt(name)),
            ),
            Host::Nested(_) | Host::Headless(_) => {
                self.server.send_frame_callbacks_with_output_samples(
                    time_ms, presented, outputs, sample, None,
                )
            }
        };
    }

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

    /// Invalidate damage history only for `output` (and any mirror sourcing
    /// from it), plus the union fallback surface. Healthy peer outputs keep
    /// their damage ledgers and import caches intact.
    pub(super) fn invalidate_output_surface_damage(&mut self, output: &str) {
        self.damage.startup_backdrop = None;
        self.surface.invalidate_damage();
        let affected: Vec<String> = self
            .server
            .output_infos()
            .iter()
            .filter(|info| info.connector == output || info.role.mirror_source() == Some(output))
            .map(|info| info.connector.clone())
            .collect();
        for connector in affected {
            if let Some(target) = self.output_targets.get_mut(&connector) {
                target.surface.invalidate_damage();
                target.needs_present = true;
                target.last_source_export = None;
                target.last_mirror_cursor_rect = None;
            }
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
        let cursor_plane::HardwareCursorOutcome {
            last_committed_hotspot,
            last_committed_sprite_size,
            mut client_cursor_on_hw_plane,
            mut client_cursor_key,
            cursor_stage_start,
        } = self.update_hardware_cursor_plane(
            session_locked,
            cursor_hidden,
            cursor_shape,
            scale,
            cursor_position,
            mirror_present,
            stream_forcing_due,
            &frame_capture,
        );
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
        let human_aperture_session =
            self.capture.aperture_freeze.armed && self.prompts.pending_pick.is_none();
        let frozen_trigger_cursor = human_aperture_session
            .then(|| self.capture.aperture_freeze.trigger_cursor())
            .flatten();
        let failed_human_freeze = human_aperture_session && self.capture.aperture_freeze.failed;
        let capturing_frozen_aperture = false;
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
        // Reel is the one chrome surface that needs the server's
        // frozen MRU order and live window list. Resolve it *before*
        // `prepare_frame` and `sync_shell_suppression` so the chrome scene
        // built this frame, shell-panel suppression, `anim_pending`, hover,
        // and the panel's damage footprint all describe the same frame instead
        // of lagging by one frame (or leaving a stale panel behind when the
        // last window closes mid-session).
        let reel_state = self.server.reel_snapshot();
        // Only clone the window list when Reel can actually present:
        // `windows()` walks every live surface and clones each `Window`
        // (title/app_id Strings included) — pure per-frame heap churn in the
        // common no-Reel case. The shell check covers the closing
        // animation, which outlives the server-side session and still needs the
        // live set to keep its fading cards.
        let reel_windows = if reel_state.is_some() || self.shell.reel_active() {
            self.windows.windows.clone()
        } else {
            Vec::new()
        };
        let (reel_order, reel_selected) = reel_state
            .as_ref()
            .map(|(order, selected)| (order.as_slice(), *selected))
            .unwrap_or((&[], None));
        // Shell chrome lives in the output-local render frame, while the
        // window model keeps desktop-global coordinates. Use the server's
        // output-local view so a configured non-zero origin cannot shift the
        // Reel off the surface it is composited into.
        let reel_display = self
            .work_area_reserved()
            .inset(self.server.output_local_rect());
        let reel = self.shell.prepare_reel(
            &input,
            reel_display,
            &reel_windows,
            reel_order,
            reel_selected,
        );
        self.shell.prepare_frame(&input);
        // Compositor chrome that owns the output this frame withholds the
        // shell panel's pixels and input before damage is assessed.
        self.sync_shell_suppression();
        self.active_frame_profile.stages.shell_us =
            self.active_frame_profile.stages.shell_us.saturating_add(
                tessera_composite::presentation::duration_to_us(shell_prep_start.elapsed()),
            );
        // Submit small texture repairs before damage assessment and target
        // acquisition. A desktop-occluded window can still be a live preview.
        // Other workspaces and large or new textures stay on the draw path.
        if !session_locked
            && !self.capture.aperture_freeze.active()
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
            && !self.capture.aperture_freeze.active()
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
        let ink_revision = self.shell.ink_revision();
        if ink_revision != self.last_ink_revision {
            let current_bounds: Vec<tessera_primitives::Rect> = self
                .shell
                .ink_strokes()
                .iter()
                .filter_map(|s| s.logical_bounds())
                .filter_map(|r| {
                    tessera_composite::presentation::logical_to_physical(r, scale, physical_size)
                })
                .collect();
            let mut stroke_damage_rects =
                std::mem::replace(&mut self.last_ink_bounds, current_bounds.clone());
            stroke_damage_rects.extend(current_bounds);
            self.last_ink_revision = ink_revision;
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
            && !self.capture.aperture_freeze.armed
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
            && !self.capture.aperture_freeze.armed
            && !self.server.lock_confirmation_pending()
        {
            // Nothing visible changed: skip the render and the atomic commit
            // — the scanout contents are already correct, so presenting
            // would be pure waste. Release any retired client buffers whose
            // prior composited GPU read is already fenced/complete so clients
            // never deadlock on `NoDamage` (ADR-0250, `[INV-ARCH-159]`).
            self.release_idle_retired_buffers()?;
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
        if let Some(outcome) =
            self.reconcile_plane_bypass_and_scanout(bypass::BypassFrameState {
                cursor_hidden,
                cursor_shape,
                cursor_position,
                logical_size,
                physical_size,
                plane_surfaces,
                mirror_present,
                mirror_cursor_dirty,
                cursor_plane_changed,
                overlay_buffer_changed,
                stream_forcing_due,
                hw_cursor_visible,
                last_committed_hotspot,
                last_committed_sprite_size,
                frame_capture: &frame_capture,
                client_cursor_on_hw_plane: &mut client_cursor_on_hw_plane,
                client_cursor_key: &mut client_cursor_key,
                damage: &mut damage,
                primary_damage: &mut primary_damage,
            })?
        {
            return Ok(outcome);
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
            && !self.capture.aperture_freeze.armed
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
                reel.as_ref(),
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
        self.render_single_surface(single_surface::SingleSurfaceFrameCtx {
            session_locked,
            cursor_hidden,
            cursor_shape,
            cursor_position,
            scale,
            logical_size,
            physical_size,
            color_scheme,
            acquire_timeout_ns,
            current_damage,
            damage,
            hw_cursor_visible,
            client_cursor_on_hw_plane,
            client_cursor_key,
            last_committed_hotspot,
            last_committed_sprite_size,
            screenshot_include_cursor,
            bound_saved_screenshot,
            bound_screenshot_cursor,
            human_aperture_session,
            frozen_trigger_cursor,
            failed_human_freeze,
            capturing_frozen_aperture,
            dmabuf_stream_capture_due,
            glow_now,
            reduced_motion,
            sampled_surface_ids: &mut sampled_surface_ids,
            reel,
            frame_capture,
        })
    }
}
