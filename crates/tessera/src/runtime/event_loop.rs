use super::*;
use tessera_wayland::PresentedSurfaces;

const MAINTENANCE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);
const FALLBACK_REFRESH_INTERVAL: std::time::Duration = std::time::Duration::from_micros(16_667);
const MODEL_WALLPAPER_INTERVAL: std::time::Duration = std::time::Duration::from_micros(16_667);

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
        match self.presentation.set_availability(availability) {
            ActivationChange::None => {}
            ActivationChange::Suspended(reason) => {
                // Queued visual work belongs to the presentation epoch in
                // which it was accepted. Never replay chrome edges or a
                // screenshot across a target-availability boundary.
                self.refuse_suspended_frame();
                self.primary_plane_state.invalidate();
                self.retained_output_fences.clear();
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
                self.refuse_suspended_frame();
                self.primary_plane_state.invalidate();
                self.retained_output_fences.clear();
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
                self.damage.force_full_redraw = true;
                self.retained_output_fences.clear();
                self.vblank_wait_groups.clear();
                // The display content did not survive the VT round-trip. gfx
                // must not let an image epoch claim otherwise.
                self.invalidate_all_surface_damage();
                self.damage.reset_cursor_baseline();
                self.previous_render_at = now;
            }
        }
        if availability == PresentationAvailability::Available {
            self.tick_display_revert();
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
                self.direct_outputs.clear();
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

    fn invalidate_input_epoch(&mut self) {
        // A VT/session round-trip may omit release edges. Clear
        // compositor-side ownership and level state before a new backend
        // presentation epoch starts.
        self.input_acc.mouse_down.fill(false);
        self.keyboard_capture = Default::default();
        self.chrome_pointer_captured = false;
        self.synthetic_pointer_active = false;
    }

    fn refuse_suspended_frame(&mut self) {
        let Some(frame) = self.pending_frame.take() else {
            return;
        };
        self.refuse_unpresentable_frame(frame);
    }

    fn refuse_unpresentable_frame(&self, frame: FrameState) {
        for request in frame.pending_screenshots {
            let PendingScreenshot {
                command,
                ts_mono_ms,
                origin,
                ..
            } = request;
            journal_effect_and_broadcast(
                &self.journal,
                &self.ipc,
                ts_mono_ms,
                origin,
                command,
                tessera_protocol::Effect::Refused {
                    reason: "presentation target became unavailable before capture".into(),
                },
            );
        }
    }

    fn idle_wait(&self) -> std::time::Duration {
        // A live output stream paces the loop at its negotiated max-fps
        // (ADR-0130): a due stream forces a presentation, so the loop wakes
        // at the stream's next frame deadline even on a static screen.
        // Window streams (ADR-0127) render independently of presentation:
        // the loop additionally wakes at a dirty window stream's max-fps
        // deadline. While a frame is already traversing the SHM readback
        // lane (readback bound, or the worker converting it), the capture
        // worker's completion eventfd is registered in the backend poll set
        // (the worker signals *before* sending through the channel), so the
        // completion itself wakes the loop — no poll quantum is needed and
        // none may be added: a floor here would re-introduce the 1 kHz
        // dispatch churn the eventfd was wired up to remove. Streams are
        // not served while the session is locked or the backend is
        // inactive, so they must not keep the loop awake then either.
        let stream_wait = if !self.server.session_locked() && self.host.is_active() {
            self.streams.next_stream_wake_in(std::time::Instant::now())
        } else {
            None
        };
        // Compositor-owned timed visual changes (a toast leaving its window)
        // announce the exact instant they need a frame. They are not
        // animations, so they must not pump the loop meanwhile; waking once at
        // the deadline clears the strip with a single frame.
        let chrome_deadline = self.shell.next_animation_deadline();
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
        if wallpaper.has_model() {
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
        self.reconcile_presentation_state();
        let timeout = self
            .presentation
            .wait_timeout(self.idle_wait(), std::time::Instant::now());
        let alive = if timeout.is_zero() {
            self.host.dispatch_nonblocking()
        } else {
            self.host.dispatch_timeout(timeout)
        };
        self.reconcile_presentation_state();
        alive && !self.shell.should_quit() && !self.quit_requested
    }

    /// Refresh interval of the host's atomic presentation domain.
    ///
    /// Tessera currently commits every active CRTC as one ownership batch, so
    /// the slowest active output bounds when the whole batch retires. Nested
    /// mode has no authoritative output mode and uses a 60 Hz estimate.
    /// The result is cached against `outputs_revision` — this sits on the
    /// per-frame pacing path and a hotplug is the only event that can move
    /// it.
    fn presentation_interval(&mut self) -> std::time::Duration {
        let groups = self.presentation_groups();
        let interval = groups
            .iter()
            .filter_map(tessera_desktop::output::PresentationGroup::period_ns)
            .min()
            .map(std::time::Duration::from_nanos)
            .unwrap_or(FALLBACK_REFRESH_INTERVAL);
        self.cached_presentation_interval = (self.server.outputs_revision(), interval);
        interval
    }

    /// Cached presentation-group plan for the current output generation.
    ///
    /// The plan merges outputs that a single window spans, so it can only move
    /// when a window's placement or the output set does. Both are frame
    /// derivations, so this reuses the frame's own window snapshot instead of
    /// re-walking the surface table for a hash.
    pub(super) fn presentation_groups(&mut self) -> &[tessera_desktop::output::PresentationGroup] {
        let revision = self.server.outputs_revision();
        let windows = (
            self.windows.signature.placement,
            self.windows.signature.membership,
        );
        if self.cached_presentation_groups.0 != revision
            || self.cached_presentation_groups.1 != windows
        {
            let groups = tessera_desktop::output::presentation_groups_for_windows(
                self.server.output_infos(),
                &self.windows.windows,
            );
            self.cached_presentation_groups = (revision, windows, groups);
            if let Some(fastest) = self
                .cached_presentation_groups
                .2
                .iter()
                .filter_map(tessera_desktop::output::PresentationGroup::period_ns)
                .min()
            {
                self.cached_presentation_interval =
                    (revision, std::time::Duration::from_nanos(fastest));
            }
        }
        &self.cached_presentation_groups.2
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
            // forces a full redraw.
            self.refuse_unpresentable_frame(frame);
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
    /// - Non-DRM hosts (nested) own no KMS flip events and return `false`,
    ///   using `WaitingForEstimatedVblank`.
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
        let groups = self.presentation_groups().to_vec();
        if groups.is_empty() {
            return self.host.presentation_pending();
        }
        if groups.len() == 1 {
            self.vblank_wait_groups.clear();
            let single = [groups[0].outputs.clone()];
            return tessera_composite::presentation::presentation_groups_pending(
                &single,
                |connector| self.host.output_presentation_pending(connector),
            );
        }
        if !self.vblank_wait_groups.is_empty() {
            let pending = tessera_composite::presentation::presentation_groups_pending(
                &self.vblank_wait_groups,
                |connector| self.host.output_presentation_pending(connector),
            );
            if !pending {
                self.vblank_wait_groups.clear();
            }
            return pending;
        }
        let all_groups: Vec<Vec<String>> = groups.into_iter().map(|g| g.outputs).collect();
        tessera_composite::presentation::presentation_groups_pending(&all_groups, |connector| {
            self.host.output_presentation_pending(connector)
        })
    }

    pub(super) fn run_loop(mut self) -> Result<(), Box<dyn std::error::Error>> {
        // Arm the frame thread's realtime/pin schedule before the first
        // frame. This is the exact main-thread boundary where the frame loop's
        // CPU the system should treat as ours, distinct from every compile or
        // scan worker. No-op when `[compositor]` realtime scheduling is off.
        sched::arm_frame_thread(&self.sched_plan);
        // Pre-allocate per-output DRM render targets before frame 1's pacing
        // window starts so initial Vulkan surface + Canvas creation does not
        // consume the first frame's render budget.
        self.sync_output_targets();
        self.previous_render_at = std::time::Instant::now();
        while self.wait_for_work() {
            let work = match self.prepare_iteration() {
                Ok(Some(work)) => work,
                Ok(None) => continue,
                Err(error) => {
                    log::warn!("compositor: iteration preparation error: {error}");
                    continue;
                }
            };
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
                if is_cursor_fast_path && let Some(pending) = self.pending_frame.as_ref() {
                    let allow = self.vrr_cursor_throttle.allow_cursor_only_commit(
                        std::time::Instant::now(),
                        self.pointer_on_vrr_output(),
                        true,
                    );
                    if matches!(
                        allow,
                        tessera_composite::presentation::CursorCommitDecision::CommitNow
                    ) {
                        let (session_locked, cursor_hidden, cursor_shape) = (
                            pending.session_locked,
                            pending.cursor_hidden,
                            pending.cursor_shape,
                        );
                        let _ = self.present_pointer_cursor(
                            session_locked,
                            cursor_hidden,
                            cursor_shape,
                        );
                    }
                }
                continue;
            }
            self.presentation.begin_redraw();
            let mut frame = self
                .pending_frame
                .take()
                .expect("queued redraw has accumulated frame state");
            let was_animating = self.animating;
            let refresh_interval = self.presentation_interval();
            let render_at = std::time::Instant::now();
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

            self.last_submission_was_cursor_only = false;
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
            self.update_animation_state();
            if matches!(outcome, PresentationOutcome::Submitted)
                || (matches!(outcome, PresentationOutcome::NoDamage { .. })
                    && (was_animating || self.animating))
            {
                self.previous_render_at = render_at;
            }
            let now = std::time::Instant::now();
            let execution_time = now.saturating_duration_since(render_at);

            // Observe execution time and active animation pacing stalls under
            // compile or IO load without false positives during idle sleep.
            // Gate the pacing check on `was_animating` (whether the loop was
            // already animating across `previous_render_at..render_at`) rather
            // than post-frame `self.animating`, which just turned `true` on the
            // first frame after an idle wait.
            if let Some(watchdog) = self.sched_watchdog.as_ref() {
                if let Some(stall) = watchdog.check_execution_stall(execution_time) {
                    log::warn!(
                        "compositor: frame render/presentation took {stall:?} (exceeding {}ms watchdog budget)",
                        watchdog.budget().as_millis()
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
                    if !self.last_submission_was_cursor_only {
                        self.vrr_cursor_throttle.note_content_present(now);
                    }
                    let presentation_pending = self.backend_presentation_pending();
                    let pacing_anchor =
                        submission_pacing_anchor(presentation_pending, render_at, now);
                    self.presentation.submitted(
                        presentation_pending,
                        self.animating,
                        pacing_anchor,
                        refresh_interval,
                    );
                }
                PresentationOutcome::NoDamage { callbacks_sent } => {
                    self.vblank_wait_groups.clear();
                    self.presentation.no_damage(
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
                    // each real flip. Bounding the fallback deadline to the
                    // watchdog while a flip is pending stops input wakeups from
                    // spinning the loop during vblank.
                    let presentation_pending = self.backend_presentation_pending();
                    let at = PresentationScheduler::retry_deadline(
                        wait,
                        presentation_pending,
                        now,
                        refresh_interval,
                    );
                    self.presentation.retry_at(at, wait)
                }
                PresentationOutcome::RetryAt { at } => {
                    self.presentation.retry_at(at, RetryWait::Deadline);
                }
            }
        }

        log::info!(
            "tessera: {} session ended after {} frames",
            self.host.name(),
            self.frame_count
        );
        self.device.wait_idle();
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
