use super::*;
use tessera_wayland::PresentedSurfaces;

const MAINTENANCE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);
const FALLBACK_REFRESH_INTERVAL: std::time::Duration = std::time::Duration::from_micros(16_667);
const MODEL_WALLPAPER_INTERVAL: std::time::Duration = std::time::Duration::from_micros(16_667);
const READBACK_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(1);

impl CompositorRuntime<'_> {
    fn presentation_availability(&self) -> PresentationAvailability {
        if !self.host.is_active() {
            PresentationAvailability::BackendUnavailable
        } else if !self.host.outputs_powered() {
            PresentationAvailability::OutputsOff
        } else if !self.host.presentation_target_ready() {
            PresentationAvailability::TargetUnavailable
        } else {
            PresentationAvailability::Available
        }
    }

    fn reconcile_presentation_state(&mut self) {
        let now = std::time::Instant::now();
        let availability = self.presentation_availability();
        // Presentation and input epochs can invalidate queued work. Retained
        // completions still cover reads already submitted before that change.
        match self.presentation.set_availability(availability) {
            ActivationChange::None => {}
            ActivationChange::Suspended(reason) => {
                // Queued visual work belongs to the presentation epoch in
                // which it was accepted. Never replay chrome edges or a
                // screenshot across a target-availability boundary.
                self.secure_presentation.flips.clear();
                self.secure_presentation.nested = None;
                self.refuse_suspended_frame();
                self.bypass.reset_for_new_epoch();
                self.vblank_wait_groups.clear();
                // The hardware cursor plane is blanked when outputs go away;
                // drop the sprite baseline so the next commit reprograms it.
                self.damage.reset_cursor_baseline();
                if reason == PresentationAvailability::BackendUnavailable {
                    self.invalidate_input_epoch();
                }
                self.previous_render_at = now;
            }
            ActivationChange::BackendEpochInvalidated => {
                // Presentation can already be suspended for a reason that
                // preserves input. Losing VT/session ownership afterwards
                // must still invalidate that older input epoch.
                self.secure_presentation.flips.clear();
                self.secure_presentation.nested = None;
                self.refuse_suspended_frame();
                self.bypass.reset_for_new_epoch();
                self.vblank_wait_groups.clear();
                self.damage.reset_cursor_baseline();
                self.invalidate_input_epoch();
                self.previous_render_at = now;
            }
            ActivationChange::Resumed => {
                // VT resume replaces the DRM master fd, framebuffers, and
                // output topology. It may not reuse an earlier damage or
                // timing baseline. The hardware cursor plane was blanked at
                // suspend, so its presentation-side sprite baseline is void
                // and the first cursor commit must not be skipped.
                self.bypass.reset_for_new_epoch();
                self.damage.force_full_redraw = true;
                self.vblank_wait_groups.clear();
                // The display content did not survive the VT round-trip. gfx
                // must not let an image epoch claim otherwise.
                self.invalidate_all_surface_damage();
                self.damage.reset_cursor_baseline();
                self.previous_render_at = now;
            }
        }
        if availability == PresentationAvailability::Available {
            let pending = self.backend_presentation_pending();
            self.presentation.reconcile_backend(pending);
            if let Some(elapsed) = self.presentation.take_stall_warning(now) {
                log::warn!(
                    "{}: presentation batch still owns scanout after {elapsed:?}; \
                     continuing event dispatch without submitting another frame",
                    self.host.name()
                );
            }
            if self.presentation.take_recovery_due(now) {
                log::error!(
                    "{}: page-flip event lost; reclaiming scanout ownership and forcing a full redraw",
                    self.host.name()
                );
                self.host.recover_lost_presentation();
                self.bypass.reset_for_new_epoch();
                self.vblank_wait_groups.clear();
                self.damage.force_full_redraw = true;
                self.invalidate_all_surface_damage();
            }
            if self.presentation.tick(now) {
                if self.animating {
                    self.presentation.queue_redraw();
                    // An estimated-vblank boundary drives the client's draw
                    // clock, but no frame reached the display in this cycle.
                    // `wl_callback.done` pace clients; only a real presented
                    // frame may complete `wp_presentation_feedback`.
                    let _ = self.server.send_frame_callbacks(
                        self.server.monotonic_ms(),
                        PresentedSurfaces::Nothing,
                    );
                } else {
                    let callbacks_sent = self.server.send_frame_callbacks(
                        self.server.monotonic_ms(),
                        PresentedSurfaces::Nothing,
                    ) > 0;
                    let refresh_interval = self.presentation_interval();
                    self.presentation.callbacks_sent_at_estimated_vblank(
                        callbacks_sent,
                        now,
                        refresh_interval,
                    );
                }
            }
        }
    }

    pub(super) fn reconcile_secure_presentation(&mut self) {
        let epoch = self.server.pending_lock_epoch();
        let revision = self.server.outputs_revision();
        if epoch != self.secure_presentation.epoch
            || revision != self.secure_presentation.outputs_revision
        {
            self.secure_presentation = SecurePresentation {
                epoch,
                outputs_revision: revision,
                ..Default::default()
            };
        }
        if epoch.is_none() || !self.host.is_active() || !self.host.outputs_powered() {
            return;
        }
        let presented = match self.host {
            Host::Drm(drm) => drm.secure_flips_presented(&self.secure_presentation.flips),
            Host::Nested(_) | Host::Headless(_) => self
                .secure_presentation
                .nested
                .as_ref()
                .is_some_and(|completions| {
                    completions.iter().all(|completion| {
                        completion.is_complete(tessera_platform::sync::sync_file_is_signaled)
                    })
                }),
        };
        if presented {
            self.server.presentation_complete();
            self.secure_presentation.flips.clear();
            self.secure_presentation.nested = None;
        }
    }

    fn invalidate_input_epoch(&mut self) {
        // A VT/session round-trip may omit release edges. Clear
        // compositor-side ownership and level state before a new backend
        // presentation epoch starts.
        self.input_acc.mouse_down.fill(false);
        self.keyboard_capture = Default::default();
        self.chrome_pointer_captured = false;
        self.synthetic_pointer_active = false;
    }

    /// Drop the frame state accumulated for a presentation epoch that ended.
    /// It carries only visual edges, which the resumed epoch's full redraw
    /// supersedes.
    fn refuse_suspended_frame(&mut self) {
        self.pending_frame = None;
    }

    fn idle_wait(&self) -> std::time::Duration {
        // A live output stream paces the loop at its negotiated max-fps
        // (ADR-0130): a due stream forces a presentation, so the loop wakes
        // at the stream's next frame deadline even on a static screen.
        // Window streams (ADR-0127) render independently of presentation:
        // the loop additionally wakes at a dirty window stream's max-fps
        // deadline. Once a captured frame is handed to the capture worker for
        // encoding or conversion, the worker's completion eventfd is
        // registered in the backend poll set (the worker signals *before*
        // sending through the channel), so completion itself wakes the loop —
        // no poll quantum is needed while the worker runs. Streams are not
        // served while the session is locked or the backend is inactive, so
        // they must not keep the loop awake then either.
        let stream_wait = if !self.server.session_locked() && self.host.is_active() {
            self.capture
                .streams
                .next_stream_wake_in(std::time::Instant::now())
        } else {
            None
        };
        // Compositor-owned timed visual changes (a display preview expiring)
        // announce the exact instant they need a frame. They are not
        // animations, so they must not pump the loop meanwhile; waking once at
        // the deadline clears the strip with a single frame.
        let preview_wait = if self.host.is_active() {
            self.display_preview_deadline()
                .map(|deadline| deadline.saturating_duration_since(std::time::Instant::now()))
        } else {
            None
        };
        let chrome_deadline = merge_wakes(self.shell.next_animation_deadline(), preview_wait);
        let workspace_glow_wait = if self.host.is_active()
            && self
                .workspace_glow
                .needs_animation_tick(self.config.as_ref().is_some_and(|c| c.ui.reduced_motion))
        {
            Some(std::time::Duration::from_millis(16))
        } else {
            None
        };
        let chrome_deadline = merge_wakes(chrome_deadline, workspace_glow_wait);
        // Shell and input-method supervision also run when there is no visual
        // work (ADR-0297, ADR-0307).
        let shell_supervision_wait = self
            .shell_process
            .next_deadline()
            .map(|deadline| deadline.saturating_duration_since(std::time::Instant::now()));
        let chrome_deadline = merge_wakes(chrome_deadline, shell_supervision_wait);
        let chrome_deadline = merge_wakes(chrome_deadline, self.server.next_keyboard_wake_in());
        let input_method_supervision_wait = self
            .input_method_process
            .next_deadline(self.server.session_locked())
            .map(|deadline| deadline.saturating_duration_since(std::time::Instant::now()));
        let chrome_deadline = merge_wakes(chrome_deadline, input_method_supervision_wait);
        // Staged slow-client dma-buf commits wake via Wayland epoll on their
        // `sync_file` fd with zero polling; this only supplies the bounded
        // safety deadline (or a 2 ms probe for unmaterialized future syncobj points).
        let staged_dmabuf_wait = self.server.next_staged_dmabuf_wake_in();
        let chrome_deadline = merge_wakes(chrome_deadline, staged_dmabuf_wait);
        // GPU readback fences (`read_pixels_ready`) do not expose a pollable
        // fd. Poll briefly only while a readback is actually in flight on the
        // GPU (matching `OffscreenStreamStage::AwaitingReadback`); on backends
        // without vblank/frame callbacks (such as headless) or for offscreen
        // window/domain captures on an idle desktop, sleeping until
        // `MAINTENANCE_INTERVAL` would stall readback completion by 1 s.
        let readback_wait = (self.capture.pending_capture.is_some()
            || self.capture.pending_window_capture.is_some()
            || self
                .interaction_domains
                .pending_interaction_domain_capture
                .is_some())
        .then_some(READBACK_POLL_INTERVAL);
        let chrome_deadline = merge_wakes(chrome_deadline, readback_wait);
        // The scanner wakes us for the first slice. On a static desktop,
        // advance subsequent slices without forcing a repaint or waiting
        // a full maintenance interval per batch.
        let upload_wait = self
            .catalog
            .icon_upload
            .as_ref()
            .map(|_| FALLBACK_REFRESH_INTERVAL);
        let chrome_deadline = merge_wakes(chrome_deadline, upload_wait);
        // Media wallpapers expose their next source frame directly. A 3D
        // wallpaper is intentionally capped at 60 Hz independently of shell
        // and client pacing; using the render timestamp retains that cadence
        // across an intervening DRM page flip.
        let Some(wallpaper) = self.wallpaper.as_ref() else {
            return merge_wakes(stream_wait, chrome_deadline)
                .unwrap_or(MAINTENANCE_INTERVAL)
                .min(MAINTENANCE_INTERVAL);
        };
        if self.server.session_locked() || self.space_use.client_owns_output() {
            return merge_wakes(stream_wait, chrome_deadline)
                .unwrap_or(MAINTENANCE_INTERVAL)
                .min(MAINTENANCE_INTERVAL);
        }
        let mut wait = wallpaper.next_frame_in().unwrap_or(MAINTENANCE_INTERVAL);
        if wallpaper.has_active_model() {
            wait = wait
                .min(MODEL_WALLPAPER_INTERVAL.saturating_sub(self.previous_render_at.elapsed()));
        }
        if let Some(stream_wait) = stream_wait {
            wait = wait.min(stream_wait);
        }
        if let Some(chrome_deadline) = chrome_deadline {
            wait = wait.min(chrome_deadline);
        }
        wait.min(MAINTENANCE_INTERVAL)
    }

    fn wait_for_work(&mut self) -> bool {
        if tessera_telemetry::active_mask() != 0 {
            tessera_telemetry::expire_if_due(tessera_wayland::monotonic_ns() / 1_000);
        }
        self.reconcile_presentation_state();
        let timeout = self
            .presentation
            .wait_timeout(self.idle_wait(), std::time::Instant::now());
        let pacing_trace = log::log_enabled!(target: "tessera::pacing", log::Level::Trace);
        let pacing_flight = tessera_telemetry::is_enabled(tessera_telemetry::Facet::PACING);
        let wait_start = (pacing_trace || pacing_flight).then(tessera_wayland::monotonic_ns);
        let alive = if timeout.is_zero() {
            self.host.dispatch_nonblocking()
        } else {
            self.host.dispatch_timeout(timeout)
        };
        if let Some(start) = wait_start {
            let wake_us = tessera_wayland::monotonic_ns() / 1_000;
            let start_us = start / 1_000;
            if pacing_trace {
                log::trace!(
                    target: "tessera::pacing",
                    "wait_start_us={} wake_us={} timeout_us={}",
                    start_us,
                    wake_us,
                    timeout.as_micros()
                );
            }
            if pacing_flight {
                tessera_telemetry::record(tessera_telemetry::FlightEvent::wait_wake(
                    wake_us,
                    timeout.as_micros() as u64,
                    wake_us.saturating_sub(start_us),
                ));
            }
        }
        self.reconcile_presentation_state();
        self.server.resolve_presentation_feedback();
        alive && !self.shell.should_quit() && !self.quit_requested
    }

    /// Refresh interval of the host's atomic presentation domain.
    ///
    /// Use the shortest active group period. Nested presentation adopts
    /// the host refresh when advertised, with a fallback for unknown modes.
    /// Recompute together with the group plan when outputs or windows change.
    pub(super) fn presentation_interval(&mut self) -> std::time::Duration {
        self.presentation_plan().interval
    }

    /// Cached presentation-group plan for the current output generation.
    ///
    /// The plan merges outputs that a single window spans, so it can only move
    /// when a window's placement or the output set does. Both are frame
    /// derivations, so this reuses the frame's own window snapshot instead of
    /// re-walking the surface table for a hash.
    pub(super) fn presentation_plan(&mut self) -> &PresentationPlan {
        let generation = Some((
            self.server.outputs_revision(),
            self.windows.signature.placement,
            self.windows.signature.membership,
        ));
        if self.presentation_plan.generation != generation {
            let groups = tessera_desktop::output::presentation_groups_for_windows(
                self.server.output_infos(),
                &self.windows.windows,
            );
            let interval = groups
                .iter()
                .filter_map(tessera_desktop::output::PresentationGroup::period_ns)
                .min()
                .map(std::time::Duration::from_nanos)
                .unwrap_or(FALLBACK_REFRESH_INTERVAL);
            self.presentation_plan = PresentationPlan {
                generation,
                groups: groups.into(),
                interval,
            };
        }
        &self.presentation_plan
    }

    fn update_animation_state(&mut self) {
        // Capture post-processing is background work with its own pollable
        // completion wakeup. Treating it as animation used to schedule full
        // compositor frames at the output refresh rate throughout PNG encode
        // and fsync, exactly when the machine was already under load.
        self.animating = self.shell.anim_pending()
            || self.shell.damage_pending()
            || self.server.transitions_pending();
    }

    fn queue_frame_state(&mut self, frame: FrameState) {
        if self.presentation_availability() != PresentationAvailability::Available {
            // The active session can still process input without a
            // presentation target, but visual edges from that interval must
            // not accumulate and replay after the target returns. Resume
            // forces a full redraw, so the frame is simply discarded.
            return;
        }
        if let Some(pending) = self.pending_frame.as_mut() {
            pending.merge(frame);
        } else {
            self.pending_frame = Some(frame);
        }
        self.presentation.queue_redraw();
    }

    /// Whether the presentation backend is currently blocked on an in-flight
    /// hardware page flip for the active presentation group(s).
    ///
    /// - Nested hosts wait for a bounded Wayland frame callback. Hosts
    ///   without pending presentation use estimated vblank.
    /// - Single-group DRM sessions (1 output, mirrored outputs, or
    ///   same-refresh touching outputs) stay pending until *every* CRTC in the
    ///   group retires its flip, locking frame submission to real hardware
    ///   vblank with no software-timer phase drift.
    /// - Multi-group DRM sessions stay pending while every group in
    ///   `vblank_wait_groups` (or every physical group when unset) still has an
    ///   in-flight flip, unblocking immediately when any group becomes ready.
    fn backend_presentation_pending(&mut self) -> bool {
        if self.host.name() != "drm" {
            return self.host.presentation_pending();
        }
        let groups = self.presentation_plan().groups.clone();
        if groups.is_empty() {
            return self.host.presentation_pending();
        }
        if groups.len() == 1 {
            self.vblank_wait_groups.clear();
        } else if !self.vblank_wait_groups.is_empty() {
            let pending = tessera_composite::presentation::presentation_groups_pending(
                &self.vblank_wait_groups,
                |connector| self.host.output_presentation_pending(connector),
            );
            if !pending {
                self.vblank_wait_groups.clear();
            }
            return pending;
        }
        tessera_composite::presentation::presentation_groups_pending(
            groups.iter().map(|group| &group.outputs),
            |connector| self.host.output_presentation_pending(connector),
        )
    }

    pub(super) fn run_loop(mut self) -> Result<(), Box<dyn std::error::Error>> {
        // Arm the bounded `RLIMIT_RTTIME` + `SIGXCPU` graceful-demotion
        // watchdog at the exact frame-loop entry (ADR-0302, ADR-0305).
        // The frame thread's policy was already applied before capabilities
        // were dropped; lowering `RLIMIT_RTTIME` requires zero privileges.
        sched::arm_frame_watchdog();
        self.advance_wallpaper();
        self.sync_output_targets();
        let outputs = self.server.output_infos();
        let static_output = match outputs {
            [output]
                if output.kind.is_physical()
                    && !output.role.is_mirror()
                    && output.geometry.transform == tessera_primitives::Transform::Normal
                    && output.geometry.logical_origin == tessera_primitives::Point::default()
                    && self
                        .wallpaper
                        .as_ref()
                        .is_none_or(wallpaper::Wallpaper::is_static_image) =>
            {
                Some((
                    output.connector.clone(),
                    output.geometry.logical_size(),
                    output.geometry.scale.as_f32(),
                ))
            }
            _ => None,
        };
        self.output_targets.retain(|connector, target| {
            let start = std::time::Instant::now();
            let baseline = static_output
                .as_ref()
                .filter(|(name, _, _)| name == connector);
            if let Err(error) = super::output_target::prepare_output_slots(
                &target.surface,
                &mut target.canvas,
                self.clear,
                self.host.explicit_sync(),
                |pass| {
                    if let Some((_, size, scale)) = baseline {
                        draw_wallpaper_background(
                            pass,
                            self.device,
                            &mut self.wallpaper,
                            (size.w.max(1) as u32, size.h.max(1) as u32),
                            *scale,
                        );
                    }
                },
            ) {
                log::warn!(
                    "could not prepare {connector} frame slots before serving clients: {error}"
                );
                // A failed canvas pass may leave a recording frame. The normal
                // reconciliation path can create a fresh target or fall back.
                return false;
            }
            if baseline.is_some() {
                self.damage.startup_backdrop = Some((self.server.outputs_revision(), self.clear));
            }
            log::debug!("prepared {connector} frame slots in {:?}", start.elapsed());
            true
        });
        self.previous_render_at = std::time::Instant::now();
        while self.wait_for_work() {
            let dispatch_returned_at = std::time::Instant::now();
            let detail = log::log_enabled!(target: "tessera::flip_detail", log::Level::Trace);
            let iteration_start = detail.then(tessera_wayland::monotonic_ns);
            // Process security-sensitive protocol transitions before completing
            // any pixel readback. In particular, an ext-session-lock request that
            // woke this iteration must become visible before a pending Interaction Domain or
            // desktop capture can be handed to its requester.
            self.server.dispatch();
            let wayland_dispatch_elapsed = dispatch_returned_at.elapsed();
            let wayland_done = detail.then(tessera_wayland::monotonic_ns);
            let prepare_started_at = std::time::Instant::now();
            let preparation = self.prepare_iteration();
            let prepare_elapsed = prepare_started_at.elapsed();
            if let Some(watchdog) = self.sched_watchdog.as_ref()
                && let Some(stall) = watchdog.check_execution_stall(dispatch_returned_at.elapsed())
            {
                log::warn!(
                    "compositor: iteration preparation took {stall:?} \
                     (wayland_dispatch={wayland_dispatch_elapsed:?}, prepare={prepare_elapsed:?}, \
                     exceeding {}ms watchdog budget)",
                    watchdog.budget().as_millis()
                );
            }
            let work = match preparation {
                Ok(Some(work)) => work,
                Ok(None) => continue,
                Err(error) => {
                    log::warn!("compositor: iteration preparation error: {error}");
                    continue;
                }
            };
            let prepared = detail.then(tessera_wayland::monotonic_ns);
            let frame = match self.process_input(work) {
                Ok(frame) => frame,
                Err(error) => {
                    log::warn!("compositor: input processing error: {error}");
                    continue;
                }
            };
            // Pointer-motion fast path (ADR-0101): land the cursor on its
            // KMS plane out-of-band only while a previous primary-plane flip
            // is still in flight (`!self.presentation.can_redraw()`). When the
            // scheduler gate is open, `render_and_present` immediately below
            // executes either the `cursor_only_eligible` commit or a combined
            // primary+cursor atomic commit; issuing a separate NONBLOCK
            // cursor commit right before `render_and_present` would occupy the
            // CRTC's non-blocking commit slot and force the primary flip into
            // a spurious `EBUSY` retry.
            let is_cursor_fast_path = frame.cursor_fast_path;
            let has_external_activity =
                !is_cursor_fast_path && (frame.had_input || self.server.frame_callbacks_pending());
            self.queue_frame_state(frame);
            if !self.presentation.can_redraw()
                && has_external_activity
                && !self.vblank_wait_groups.is_empty()
            {
                // On a multi-group DRM session where only a subset of groups is
                // flipping, fresh external work may target an idle group; let
                // reconcile_backend check whether any group is ready now.
                self.vblank_wait_groups.clear();
                let pending = self.backend_presentation_pending();
                self.presentation.reconcile_backend(pending);
            }
            if !self.presentation.can_redraw() {
                if has_external_activity
                    && !self.server.session_locked()
                    && self.host.presentation_pending()
                {
                    self.renderer
                        .prepare_pending_shm(self.device, &self.server.client_surface_frames());
                }
                // While a primary content flip is in flight, never issue a
                // concurrent out-of-band DRM atomic cursor commit: on i915 it
                // contends for the CRTC modeset lock with kernel commit work
                // and causes 100–500 ms stalls under CPU load. `pending_frame`
                // already holds the latest cursor state and lands immediately
                // when the in-flight flip completes.
                continue;
            }
            let Some(mut frame) = self.pending_frame.take() else {
                continue;
            };
            let Some(render_tx) = self.presentation.begin_redraw() else {
                self.pending_frame = Some(frame);
                continue;
            };
            let was_animating = self.animating;
            let refresh_interval = self.presentation_interval();
            let render_at = std::time::Instant::now();
            let render_start = detail.then(tessera_wayland::monotonic_ns);
            log::trace!(target:"tessera::pacing", "render_start_us={}", tessera_wayland::monotonic_ns()/1000);
            // When waking from idle (`!was_animating`), clamp `frame_dt` to one
            // refresh interval rather than `1/15s` (`66.7ms`) so the first frame
            // of a newly-triggered spring or dwell timer does not lurch 4 frames
            // ahead by integrating the preceding idle sleep.
            let max_dt = if was_animating {
                1.0 / 15.0
            } else {
                refresh_interval.as_secs_f32()
            };
            let frame_dt = (render_at - self.previous_render_at)
                .as_secs_f32()
                .clamp(0.0, max_dt);
            let frame_interval = render_at.saturating_duration_since(self.previous_render_at);
            frame.set_dt(frame_dt);

            self.bypass.last_submission_was_cursor_only = false;
            self.active_frame_profile = tessera_composite::presentation::FrameProfile::default();
            self.active_frame_profile.stages.dispatch_to_render_us =
                tessera_composite::presentation::duration_to_us(
                    render_at.saturating_duration_since(dispatch_returned_at),
                );
            self.reconcile_secure_presentation();
            let lock_baseline = if self.server.lock_confirmation_pending() && frame.session_locked {
                match self.host {
                    Host::Drm(drm) => Some(drm.flip_submission_baseline()),
                    Host::Nested(_) | Host::Headless(_) => None,
                }
            } else {
                None
            };
            let outcome = match self.render_and_present(frame) {
                Ok(outcome) => outcome,
                Err(error) => {
                    log::warn!("compositor: presentation error: {error}");
                    self.damage.force_full_redraw = true;
                    PresentationOutcome::Retry {
                        wait: RetryWait::Deadline,
                    }
                }
            };
            if let (Host::Drm(drm), Some(baseline)) = (&mut *self.host, lock_baseline) {
                drm.track_flips_since(&baseline, &mut self.secure_presentation.flips);
            }
            self.workspace_feedback(
                matches!(outcome, PresentationOutcome::Submitted)
                    && !self.bypass.last_submission_was_cursor_only,
                refresh_interval,
            );
            self.update_animation_state();
            if matches!(outcome, PresentationOutcome::Submitted)
                || (matches!(outcome, PresentationOutcome::NoDamage { .. })
                    && (was_animating || self.animating))
            {
                self.previous_render_at = render_at;
            }
            let now = std::time::Instant::now();
            let execution_time = now.saturating_duration_since(render_at);

            self.active_frame_profile.total_us =
                tessera_composite::presentation::duration_to_us(execution_time);
            self.active_frame_profile.interval_us =
                tessera_composite::presentation::duration_to_us(frame_interval);
            if was_animating || self.animating {
                self.active_frame_profile
                    .flags
                    .insert(tessera_composite::presentation::FrameFlags::ANIMATING);
            }
            match outcome {
                PresentationOutcome::NoDamage { .. } => {
                    self.active_frame_profile.path =
                        tessera_composite::presentation::FramePath::NoDamage;
                }
                PresentationOutcome::Retry { .. } | PresentationOutcome::RetryAt { .. } => {
                    self.active_frame_profile.path =
                        tessera_composite::presentation::FramePath::Retry;
                }
                PresentationOutcome::Submitted => {
                    if self.bypass.last_submission_was_cursor_only {
                        self.active_frame_profile.path =
                            tessera_composite::presentation::FramePath::CursorOnly;
                    }
                }
            }

            let refresh_budget_us =
                tessera_composite::presentation::duration_to_us(refresh_interval);
            if matches!(outcome, PresentationOutcome::Submitted)
                && log::log_enabled!(target: "tessera::cpu_frame", log::Level::Trace)
            {
                let p = &self.active_frame_profile;
                log::trace!(target:"tessera::cpu_frame", "stage=submitted vista={:.4} continuing={} interval_us={} total_us={} budget_us={} stages={:?}", self.shell.vista_progress(), was_animating, p.interval_us, p.total_us,refresh_budget_us,p.stages);
            }
            if let (Some(start), Some(dispatched), Some(prepared), Some(render)) =
                (iteration_start, wayland_done, prepared, render_start)
            {
                log::trace!(target: "tessera::flip_detail",
                    "iteration_start_us={} wayland_done_us={} prepared_us={} render_start_us={} iteration_end_us={}",
                    start / 1000, dispatched / 1000, prepared / 1000, render / 1000,
                    tessera_wayland::monotonic_ns() / 1000);
            }
            let watchdog_budget_us = self
                .sched_watchdog
                .as_ref()
                .map(|w| tessera_composite::presentation::duration_to_us(w.budget()))
                .unwrap_or(0);
            let since_start_ms = now.saturating_duration_since(self.start).as_millis() as u64;
            let is_stall =
                watchdog_budget_us > 0 && self.active_frame_profile.total_us > watchdog_budget_us;
            // Record every real presented frame, plus any stalled NoDamage/Retry
            // iteration so normal 0.05 ms early-exits never dilute percentiles
            // or inflate frame counts while stalls remain 100% visible.
            let slow_record = if matches!(outcome, PresentationOutcome::Submitted) || is_stall {
                self.frame_telemetry.record(
                    self.active_frame_profile,
                    refresh_budget_us,
                    watchdog_budget_us,
                    since_start_ms,
                )
            } else {
                None
            };
            // Publish rolling frame telemetry to IPC on every stall or every
            // 16th frame (non-blocking `try_write`), keeping normal frames
            // free of allocation and lock contention.
            if slow_record.is_some()
                || (matches!(outcome, PresentationOutcome::Submitted)
                    && self.frame_count.is_multiple_of(16))
            {
                let summary = self
                    .frame_telemetry
                    .summary(refresh_budget_us, watchdog_budget_us);
                self.live
                    .try_set_frame_stats(frame_stats_snapshot_from_summary(
                        &summary,
                        self.host,
                        &self.bypass,
                        self.server.output_infos(),
                    ));
            }

            // Observe execution time and active animation pacing stalls under
            // compile or IO load without false positives during idle sleep.
            // Gate the pacing check on `was_animating` (whether the loop was
            // already animating across `previous_render_at..render_at`) rather
            // than post-frame `self.animating`, which just turned `true` on the
            // first frame after an idle wait.
            if let Some(watchdog) = self.sched_watchdog.as_ref() {
                if let Some(stall) = watchdog.check_execution_stall(execution_time) {
                    log::warn!(
                        "compositor: frame render/presentation took {stall:?} (exceeding {}ms watchdog budget) | {}",
                        watchdog.budget().as_millis(),
                        self.active_frame_profile,
                    );
                }
                if let Some(stall) = watchdog.check_pacing_stall(was_animating, frame_interval) {
                    log::warn!(
                        "compositor: frame pacing interval was {stall:?} during active animation (exceeding {}ms watchdog budget)",
                        watchdog.budget().as_millis()
                    );
                }
            }

            match outcome {
                PresentationOutcome::Submitted => {
                    if tessera_telemetry::is_enabled(tessera_telemetry::Facet::SCANOUT) {
                        let path_code = match self.active_frame_profile.path {
                            tessera_composite::presentation::FramePath::Composited => {
                                tessera_telemetry::FramePathCode::Composited
                            }
                            tessera_composite::presentation::FramePath::DirectScanout => {
                                tessera_telemetry::FramePathCode::DirectScanout
                            }
                            tessera_composite::presentation::FramePath::Overlay => {
                                tessera_telemetry::FramePathCode::Overlay
                            }
                            tessera_composite::presentation::FramePath::Underlay => {
                                tessera_telemetry::FramePathCode::Underlay
                            }
                            tessera_composite::presentation::FramePath::CursorOnly => {
                                tessera_telemetry::FramePathCode::CursorOnly
                            }
                            tessera_composite::presentation::FramePath::NoDamage => {
                                tessera_telemetry::FramePathCode::NoDamage
                            }
                            tessera_composite::presentation::FramePath::Retry => {
                                tessera_telemetry::FramePathCode::Retry
                            }
                        };
                        tessera_telemetry::record(tessera_telemetry::FlightEvent::frame_submitted(
                            tessera_wayland::monotonic_ns() / 1_000,
                            u64::from(self.active_frame_profile.total_us),
                            u64::from(self.active_frame_profile.interval_us),
                            path_code,
                        ));
                    }
                    if !self.bypass.last_submission_was_cursor_only {
                        self.bypass.vrr_cursor_throttle.note_content_present(now);
                    }
                    let presentation_pending = self.backend_presentation_pending();
                    let pacing_anchor =
                        submission_pacing_anchor(presentation_pending, render_at, now);
                    self.presentation.submitted(
                        render_tx,
                        presentation_pending,
                        self.animating,
                        pacing_anchor,
                        refresh_interval,
                    );
                }
                PresentationOutcome::NoDamage { callbacks_sent } => {
                    self.vblank_wait_groups.clear();
                    self.presentation.no_damage(
                        render_tx,
                        callbacks_sent,
                        self.animating,
                        now,
                        refresh_interval,
                    );
                }
                PresentationOutcome::Retry { wait } => {
                    // A backend-owned rejection (`KMS` still owns the
                    // previous batch) is gated on that batch retiring via
                    // `reconcile_backend`, so exactly one fresh render follows
                    // each real flip. When no flip is tracked as pending (e.g.
                    // a post-flip kernel `EBUSY` while `i915` finishes commit
                    // cleanup), `PresentationScheduler::retry` downgrades to a
                    // bounded exponential-backoff deadline so the realtime
                    // frame thread yields instead of busy-looping on
                    // `reconcile_backend(false)`.
                    let presentation_pending = self.backend_presentation_pending();
                    self.presentation.retry(
                        render_tx,
                        wait,
                        presentation_pending,
                        now,
                        refresh_interval,
                    );
                    let streak = self.presentation.untracked_retry_streak();
                    self.live.record_retry(streak);
                    if tessera_telemetry::is_enabled(tessera_telemetry::Facet::PACING) {
                        let backoff_us = self
                            .presentation
                            .wait_timeout(refresh_interval, now)
                            .as_micros() as u64;
                        let downgraded =
                            matches!(wait, RetryWait::BackendEvent) && !presentation_pending;
                        tessera_telemetry::record(tessera_telemetry::FlightEvent::retry(
                            tessera_wayland::monotonic_ns() / 1_000,
                            backoff_us,
                            streak,
                            presentation_pending,
                            downgraded,
                        ));
                    }
                }
                PresentationOutcome::RetryAt { at } => {
                    self.live.record_retry(0);
                    self.presentation
                        .retry_at(render_tx, at, RetryWait::Deadline);
                }
            }
        }

        log::info!(
            "tessera: {} session ended after {} frames",
            self.host.name(),
            self.frame_count
        );
        self.device.wait_idle()?;
        Ok(())
    }
}

fn merge_wakes(
    a: Option<std::time::Duration>,
    b: Option<std::time::Duration>,
) -> Option<std::time::Duration> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, b) => b,
    }
}

fn frame_stages_to_wire(
    stages: tessera_composite::presentation::FrameStages,
) -> tessera_protocol::FrameStageStats {
    tessera_protocol::FrameStageStats {
        cursor_us: stages.cursor_us,
        shell_us: stages.shell_us,
        acquire_us: stages.acquire_us,
        render_us: stages.render_us,
        submit_us: stages.submit_us,
        commit_us: stages.commit_us,
        sync_wait_us: stages.sync_wait_us,
        dispatch_to_render_us: stages.dispatch_to_render_us,
    }
}

fn frame_path_counts_to_wire(
    counts: tessera_composite::presentation::FramePathCounts,
) -> tessera_protocol::FramePathCounts {
    tessera_protocol::FramePathCounts {
        composited: counts.composited,
        direct_scanout: counts.direct_scanout,
        overlay: counts.overlay,
        underlay: counts.underlay,
        cursor_only: counts.cursor_only,
        other: counts.other,
    }
}

fn flip_window_to_wire(
    stats: tessera_platform::drm::FlipWindowStats,
) -> tessera_protocol::FlipWindowStats {
    tessera_protocol::FlipWindowStats {
        samples: stats.samples,
        p99_us: stats.p99_us,
        max_us: stats.max_us,
    }
}

fn frame_stats_snapshot_from_summary(
    summary: &tessera_composite::presentation::FrameTelemetrySummary,
    host: &Host,
    bypass: &super::state::BypassState,
    outputs: &[tessera_desktop::output::OutputInfo],
) -> tessera_protocol::FrameStatsSnapshot {
    use tessera_primitives::dmabuf::{DRM_FORMAT_NV12, DRM_FORMAT_P010};
    let mut plane_inventory: std::collections::BTreeMap<_, _> = outputs
        .iter()
        .filter(|o| o.kind.is_physical() && !o.role.is_mirror())
        .map(|o| {
            (
                o.connector.clone(),
                tessera_protocol::PlaneInventory::default(),
            )
        })
        .collect();
    for plane in host.aux_planes() {
        if let Some(stats) = plane_inventory.get_mut(plane.output) {
            stats.auxiliary += 1;
            stats.below_primary += u32::from(plane.underlay_zpos.is_some());
            stats.underlay_capable += u32::from(plane.supports_underlay());
            stats.nv12 += u32::from(plane.formats.iter().any(|f| f.fourcc == DRM_FORMAT_NV12));
            stats.p010 += u32::from(plane.formats.iter().any(|f| f.fourcc == DRM_FORMAT_P010));
        }
    }
    let plane_rejections = tessera_protocol::PlaneRejectionStats {
        direct_current_block: bypass
            .scanout_telemetry
            .current_block()
            .map(|rejection| rejection.to_string()),
        direct: bypass
            .scanout_telemetry
            .total_rejections()
            .iter()
            .map(|(reason, &count)| (reason.label().to_owned(), count))
            .collect(),
        overlay: bypass
            .overlay_telemetry
            .total_rejections()
            .iter()
            .map(|(reason, &count)| (reason.label().to_owned(), count))
            .collect(),
        underlay: bypass
            .underlay_telemetry
            .total_rejections()
            .iter()
            .map(|(reason, &count)| (reason.label().to_owned(), count))
            .collect(),
    };
    tessera_protocol::FrameStatsSnapshot {
        compositor_pid: std::process::id(),
        total_frames: summary.total_frames,
        window_frames: summary.window_frames,
        refresh_budget_us: summary.refresh_budget_us,
        watchdog_budget_us: summary.watchdog_budget_us,
        budget_miss_frames: summary.budget_miss_frames,
        stall_frames: summary.stall_frames,
        retry_frames: 0,
        max_retry_streak: 0,
        last_path: summary.last_path.as_str().to_owned(),
        path_counts_total: frame_path_counts_to_wire(summary.path_counts_total),
        path_counts_window: frame_path_counts_to_wire(summary.path_counts_window),
        plane_rejections,
        plane_inventory,
        damage_px_window: summary.pixels_window.damage,
        repaint_px_window: summary.pixels_window.repaint,
        target_px_window: summary.pixels_window.target,
        avg_us: summary.avg_us,
        p50_us: summary.p50_us,
        p95_us: summary.p95_us,
        p99_us: summary.p99_us,
        max_us: summary.max_us,
        stage_avg: frame_stages_to_wire(summary.stage_avg),
        stage_max: frame_stages_to_wire(summary.stage_max),
        output_flips: match host {
            Host::Nested(_) | Host::Headless(_) => Vec::new(),
            Host::Drm(backend) => backend
                .flip_samples()
                .map(
                    |(connector, sample, commit, intervals)| tessera_protocol::OutputFlipSample {
                        connector: connector.to_owned(),
                        crtc: sample.crtc,
                        sequence: sample.sequence,
                        commit_to_flip_us: sample.commit_to_flip_us,
                        interval_us: sample.interval_us,
                        flip_mono_us: sample.flip_mono_us,
                        last_vblank_gap: sample.last_vblank_gap.map(|gap| {
                            tessera_protocol::schema::OutputVblankGap {
                                sequence: gap.sequence,
                                vblanks: gap.vblanks,
                                interval_us: gap.interval_us,
                                flip_mono_us: gap.flip_mono_us,
                            }
                        }),
                        commit_to_flip: flip_window_to_wire(commit),
                        intervals: flip_window_to_wire(intervals),
                    },
                )
                .collect(),
        },
        recent_slow_frames: summary
            .recent_slow_frames
            .iter()
            .map(|rec| tessera_protocol::SlowFrameEntry {
                since_start_ms: rec.since_start_ms,
                budget_us: rec.budget_us,
                total_us: rec.profile.total_us,
                interval_us: rec.profile.interval_us,
                path: rec.profile.path.as_str().to_owned(),
                flags: rec.profile.flags.to_string(),
                stages: frame_stages_to_wire(rec.profile.stages),
            })
            .collect(),
    }
}

#[cfg(test)]
fn presentation_domain_interval<'a>(
    outputs: impl IntoIterator<Item = &'a tessera_desktop::output::OutputInfo>,
) -> std::time::Duration {
    // One canonical derivation of *both* which outputs form the domain and the
    // period they present at, shared with the `wp_presentation` feedback that
    // clients pace against (`presentation_domain_period_ns`). Keeping a second
    // copy here is how the compositor's cadence and its advertised refresh
    // drifted apart — twice: once in the arithmetic (`min` vs `max`) and once
    // in the input set (virtual outputs included only here).
    // `FALLBACK_REFRESH_INTERVAL` is only the "no real rate" estimate for a
    // nested/headless domain that owns no vblank.
    tessera_desktop::output::presentation_domain_period_ns(outputs)
        .map(std::time::Duration::from_nanos)
        .unwrap_or(FALLBACK_REFRESH_INTERVAL)
}

fn submission_pacing_anchor(
    presentation_pending: bool,
    render_started_at: std::time::Instant,
    submitted_at: std::time::Instant,
) -> std::time::Instant {
    if presentation_pending {
        // The watchdog measures ownership after KMS accepted the batch.
        submitted_at
    } else {
        // Nested FIFO presentation may already have waited for the outer
        // compositor. Anchor estimated pacing to the frame start so that wait
        // is credited instead of charging a second refresh interval.
        render_started_at
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessera_desktop::output::{OutputGeometry, OutputInfo, OutputKind, OutputMode};

    fn info(connector: &str, refresh_mhz: u32, kind: OutputKind) -> OutputInfo {
        OutputInfo {
            connector: connector.to_owned(),
            geometry: OutputGeometry {
                mode: OutputMode {
                    width: 1920,
                    height: 1080,
                    refresh_mhz,
                },
                logical_size_override: None,
                ..Default::default()
            },
            kind,
            available_modes: Vec::new(),
            color_caps: Default::default(),
            role: tessera_desktop::output::OutputRole::Extend,
            role_source: tessera_desktop::output::OutputRoleSource::Auto,
            vrr: Default::default(),
            scanout_device: Default::default(),
        }
    }

    #[test]
    fn atomic_domain_is_paced_by_its_slowest_crtc() {
        let outputs = [
            info("DP-1", 120_000, OutputKind::External),
            info("DP-2", 60_000, OutputKind::External),
        ];
        assert_eq!(
            presentation_domain_interval(&outputs),
            std::time::Duration::from_nanos(16_666_666)
        );
    }

    #[test]
    fn a_slow_virtual_output_never_paces_the_physical_domain() {
        // The compositor's own cadence and the advertised `wp_presentation`
        // refresh must agree, so both exclude virtual outputs. A 24 Hz virtual
        // capture target on a 60 Hz panel presents at 60 Hz, not 24 Hz.
        let outputs = [
            info("eDP-1", 60_000, OutputKind::Internal),
            info("VIRTUAL-1", 24_000, OutputKind::Virtual),
        ];
        assert_eq!(
            presentation_domain_interval(&outputs),
            std::time::Duration::from_nanos(16_666_666)
        );
    }

    #[test]
    fn nested_domain_uses_a_sixty_hertz_estimate() {
        let outputs = [info("nested", 0, OutputKind::External)];
        assert_eq!(
            presentation_domain_interval(&outputs),
            FALLBACK_REFRESH_INTERVAL
        );
        // A headless desktop driving only virtual outputs owns no vblank.
        let virtual_only = [info("VIRTUAL-1", 60_000, OutputKind::Virtual)];
        assert_eq!(
            presentation_domain_interval(&virtual_only),
            FALLBACK_REFRESH_INTERVAL
        );
    }

    #[test]
    fn nested_fifo_wait_counts_toward_the_estimated_interval() {
        let render_started_at = std::time::Instant::now();
        let submitted_at = render_started_at + FALLBACK_REFRESH_INTERVAL;
        assert_eq!(
            submission_pacing_anchor(false, render_started_at, submitted_at),
            render_started_at
        );
        assert_eq!(
            submission_pacing_anchor(true, render_started_at, submitted_at),
            submitted_at
        );
    }
}
