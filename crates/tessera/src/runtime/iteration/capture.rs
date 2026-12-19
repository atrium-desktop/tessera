use super::*;

impl CompositorRuntime<'_> {
    pub(super) fn reconcile_agent_suspension(&mut self) {
        let agent_suspended = self.server.session_locked() || !self.host.is_active();
        if agent_suspended && !self.interaction_domains.previous_agent_suspended {
            // `[INV-ARCH-81]` (ADR-0189): suspending presentation must also end
            // every live stream, or a mirror/cast keeps showing the last
            // delivered frame after the boundary.
            self.end_streams_for_suspension();
            self.interaction_domains.observations.discard_all();
            self.live
                .cancel_all_actor_waiters("session locked or VT inactive");
            let snapshot = self.server.interaction_domain_snapshot();
            for interaction_domain in
                snapshot
                    .interaction_domains
                    .into_iter()
                    .filter(|interaction_domain| {
                        interaction_domain.kind
                        == tessera_authority::interaction_domain::InteractionDomainKind::Agent
                        && interaction_domain.state
                            == tessera_authority::interaction_domain::InteractionDomainState::Active
                    })
            {
                if self
                    .server
                    .pause_interaction_domain(interaction_domain.id)
                    .is_ok()
                {
                    self.interaction_domains
                        .interaction_domain_processes
                        .pause(interaction_domain.id);
                    self.interaction_domains
                        .automatically_paused_interaction_domains
                        .insert(interaction_domain.id);
                }
            }
        } else if !agent_suspended && self.interaction_domains.previous_agent_suspended {
            for interaction_domain in std::mem::take(
                &mut self
                    .interaction_domains
                    .automatically_paused_interaction_domains,
            ) {
                if self
                    .server
                    .resume_interaction_domain(interaction_domain)
                    .is_ok()
                {
                    self.interaction_domains
                        .interaction_domain_processes
                        .resume(interaction_domain);
                }
            }
        }
        self.interaction_domains.previous_agent_suspended = agent_suspended;
        if self.server.session_locked() {
            if let Some(pending) = self.capture.pending_capture.take() {
                refuse_capture_target(
                    &self.capture.capture_worker,
                    pending.target,
                    "session locked before capture completed".into(),
                    &self.journal,
                    &self.ipc,
                );
            }
            if let Some(pending) = self
                .interaction_domains
                .pending_interaction_domain_capture
                .take()
            {
                refuse_capture_target(
                    &self.capture.capture_worker,
                    CaptureTarget::InteractionDomainReply {
                        context: pending.context,
                        reply: pending.reply,
                    },
                    "session locked before Interaction Domain capture completed".into(),
                    &self.journal,
                    &self.ipc,
                );
            }
            if let Some(pending) = self.capture.pending_window_capture.take() {
                refuse_capture_target(
                    &self.capture.capture_worker,
                    CaptureTarget::WindowReply {
                        context: pending.context,
                        reply: pending.reply,
                    },
                    "session locked before window capture completed".into(),
                    &self.journal,
                    &self.ipc,
                );
            }
            // A pick presents screen content through chrome; the lock must
            // not cover a live picker (ADR-0054).
            self.abandon_pending_pick("session locked before the pick completed");
            self.abandon_pending_app_pick("session locked before the app pick completed");
            self.abandon_pending_secret_prompt("session locked before the secret prompt completed");
            self.abandon_pending_confirm_pick("session locked before the confirmation completed");
            self.abandon_pending_capability_pick(
                "session locked before the capability pick completed",
            );
        }
    }

    pub(super) fn drain_capture_completions(&mut self) {
        self.drain_capture_worker_mailbox();
        self.poll_pending_capture_readbacks();
        self.drive_offscreen_capture_handoff();
    }

    fn drain_capture_worker_mailbox(&mut self) {
        for index in 0..super::frame_mailbox::PER_ITERATION {
            let Ok(completion) = self.capture.capture_worker.completions.try_recv() else {
                break;
            };
            if index + 1 == super::frame_mailbox::PER_ITERATION {
                super::capture::signal_completion(&self.capture.capture_worker.wake_handle());
            }
            let finishes_reserved_job = completion.finishes_reserved_job();
            match completion {
                CaptureCompletion::ScreenshotEncoded {
                    path,
                    origin,
                    security_generation,
                    encoded,
                } => {
                    if self.capture.capture_worker.permits(security_generation)
                        && is_interactive_screenshot(&origin)
                    {
                        match encoded {
                            Ok(png) => {
                                // Publish the immutable PNG immediately. The
                                // worker retains the same Arc while it performs
                                // the independent atomic file write.
                                if let Err(error) = self.server.set_clipboard_data_shared(
                                    tessera_authority::interaction_domain::HUMAN_SEAT,
                                    vec![("image/png".to_owned(), png)],
                                ) {
                                    log::warn!(
                                        "screenshot clipboard publication failed for {path}: {error}"
                                    );
                                }
                            }
                            Err(error) => {
                                log::warn!("screenshot encoding failed for {path}: {error}");
                            }
                        }
                    }
                }
                CaptureCompletion::ScreenshotSaved {
                    completed_at,
                    path,
                    mutation,
                    ts_mono_ms,
                    origin,
                    security_generation,
                    png,
                    written,
                } => {
                    let result = if self.capture.capture_worker.permits(security_generation) {
                        written.map(|()| {
                            // The durable file now exists. Refresh the early
                            // image-only selection with its URI convenience,
                            // sharing the same PNG allocation rather than
                            // copying the multi-megabyte payload again.
                            if is_interactive_screenshot(&origin)
                                && let Some(png) = png
                            {
                                let mut payloads = vec![("image/png".to_owned(), png)];
                                match screenshot_uri_list(&path) {
                                    Ok(uri_list) => payloads.push((
                                        "text/uri-list".to_owned(),
                                        std::sync::Arc::from(uri_list),
                                    )),
                                    Err(error) => {
                                        log::warn!("screenshot clipboard URI unavailable: {error}");
                                    }
                                }
                                if let Err(error) = self.server.set_clipboard_data_shared(
                                    tessera_authority::interaction_domain::HUMAN_SEAT,
                                    payloads,
                                ) {
                                    // Saving remains successful. Clipboard
                                    // publication is a desktop convenience
                                    // and cannot rewrite an applied capture.
                                    log::warn!("screenshot clipboard publication failed: {error}");
                                }
                            }
                        })
                    } else {
                        Err("capture authority changed before delivery".into())
                    };
                    let effect = match result {
                        Ok(()) => {
                            if is_interactive_screenshot(&origin) {
                                self.feedback_event(
                                    super::feedback::Event::ScreenshotSaved,
                                    completed_at,
                                );
                            }
                            log::info!("screenshot: wrote {path}");
                            tessera_protocol::Effect::Applied
                        }
                        Err(reason) => tessera_protocol::Effect::Refused { reason },
                    };
                    journal_mutation_effect_and_broadcast(
                        &self.journal,
                        &self.ipc,
                        ts_mono_ms,
                        origin,
                        mutation,
                        effect,
                    );
                }
                CaptureCompletion::Reply {
                    reply,
                    security_generation,
                    encoded,
                } => {
                    let result = if self.capture.capture_worker.permits(security_generation) {
                        encoded
                    } else {
                        Err("capture authority changed before delivery".into())
                    };
                    let _ = reply.send(result);
                }
                CaptureCompletion::InteractionDomainReply {
                    reply,
                    security_generation,
                    observation_token,
                    encoded,
                } => {
                    let current_revision = self.server.interaction_domain_revision();
                    let result = if !self.capture.capture_worker.permits(security_generation) {
                        Err("Interaction Domain capture authority changed before delivery".into())
                    } else {
                        encoded.and_then(|capture| {
                            let captured_revision = capture.capture.revision;
                            (captured_revision == current_revision)
                                .then_some(capture)
                                .ok_or_else(|| {
                                    format!(
                                        "Interaction Domain authority changed before delivery \
                                         (captured r{captured_revision}, current r{current_revision})"
                                    )
                                })
                        })
                    };
                    let result = match result {
                        Ok(mut capture) => self
                            .interaction_domains
                            .observations
                            .refresh_for_delivery(&observation_token)
                            .map(|observation| {
                                capture.capture.observation = observation;
                                capture
                            }),
                        Err(reason) => {
                            self.interaction_domains
                                .observations
                                .discard(&observation_token);
                            Err(reason)
                        }
                    };
                    let delivered_token = result
                        .as_ref()
                        .ok()
                        .map(|capture| capture.capture.observation.token.clone());
                    if reply.send(result).is_err()
                        && let Some(token) = delivered_token
                    {
                        self.interaction_domains.observations.discard(&token);
                    }
                }
                CaptureCompletion::WindowReply {
                    reply,
                    security_generation,
                    encoded,
                } => {
                    let result = if self.capture.capture_worker.permits(security_generation) {
                        encoded
                    } else {
                        Err("capture authority changed before delivery".into())
                    };
                    let _ = reply.send(result);
                }
                CaptureCompletion::Pixel {
                    reply,
                    security_generation,
                    picked,
                } => {
                    let result = if self.capture.capture_worker.permits(security_generation) {
                        picked
                    } else {
                        Err("capture authority changed before delivery".into())
                    };
                    let _ = reply.send(result);
                }
                CaptureCompletion::Stream {
                    security_generation,
                    pixels,
                } => {
                    self.capture.stream_job_in_flight = false;
                    if self.capture.capture_worker.permits(security_generation)
                        && let Ok(frame) = pixels
                    {
                        self.deliver_stream_frame(frame);
                    }
                    if self.capture.streams.any_output_live() {
                        self.presentation.queue_redraw();
                    }
                }
                CaptureCompletion::StreamWindow {
                    stream_id,
                    security_generation,
                    pixels,
                } => {
                    self.deliver_offscreen_stream_frame(stream_id, security_generation, pixels);
                }
            }
            if finishes_reserved_job {
                self.capture.capture_worker.release();
            }
        }
    }

    fn poll_pending_capture_readbacks(&mut self) {
        if self.capture.pending_capture.is_some() {
            let readiness = self
                .surface
                .read_pixels_ready()
                .map_err(|error| format!("shot readback readiness: {error}"));
            match readiness {
                Ok(false) => {}
                Ok(true) => {
                    if let Some(pending) = self.capture.pending_capture.take() {
                        let is_stream = matches!(pending.target, CaptureTarget::Stream);
                        match read_captured_pixels(self.surface, pending.readback) {
                            Ok(capture) => {
                                // The stream lane is one frame deep: no new
                                // stream readback binds until this job's
                                // completion arrives.
                                if is_stream {
                                    self.capture.stream_job_in_flight = true;
                                }
                                queue_captured_pixels(
                                    &self.capture.capture_worker,
                                    capture,
                                    pending.target,
                                    &self.journal,
                                    &self.ipc,
                                );
                            }
                            Err(reason) => refuse_capture_target(
                                &self.capture.capture_worker,
                                pending.target,
                                reason,
                                &self.journal,
                                &self.ipc,
                            ),
                        }
                    }
                }
                Err(reason) => {
                    if let Some(pending) = self.capture.pending_capture.take() {
                        refuse_capture_target(
                            &self.capture.capture_worker,
                            pending.target,
                            reason,
                            &self.journal,
                            &self.ipc,
                        );
                    }
                }
            }
        }
        // Zero-copy streams (IPC protocol 25): deliver every slot frame whose
        // acquire fence signaled since the last iteration.
        self.poll_dmabuf_stream_fences();
        if let Some(pending_ref) = self.capture.pending_window_capture.as_ref() {
            let readiness = pending_ref
                .surface
                .read_pixels_ready()
                .map_err(|error| format!("window capture readback readiness: {error}"));
            match readiness {
                Ok(false) => {}
                Ok(true) => {
                    if let Some(pending) = self.capture.pending_window_capture.take() {
                        let reply_target = CaptureTarget::WindowReply {
                            context: pending.context,
                            reply: pending.reply,
                        };
                        // The per-capture offscreen target is a require_readback
                        // surface: gfx keeps its staging surface-owned and refuses
                        // take_readback there, so copy the completed frame into an
                        // owned buffer instead of detaching it.
                        match read_captured_pixels_owned(&pending.surface, pending.readback) {
                            Ok(capture) => queue_captured_pixels(
                                &self.capture.capture_worker,
                                capture,
                                reply_target,
                                &self.journal,
                                &self.ipc,
                            ),
                            Err(reason) => refuse_capture_target(
                                &self.capture.capture_worker,
                                reply_target,
                                reason,
                                &self.journal,
                                &self.ipc,
                            ),
                        }
                    }
                }
                Err(reason) => {
                    if let Some(pending) = self.capture.pending_window_capture.take() {
                        refuse_capture_target(
                            &self.capture.capture_worker,
                            CaptureTarget::WindowReply {
                                context: pending.context,
                                reply: pending.reply,
                            },
                            reason,
                            &self.journal,
                            &self.ipc,
                        );
                    }
                }
            }
        }
    }

    fn drive_offscreen_capture_handoff(&mut self) {
        // Offscreen streams (ADR-0127, ADR-0186): completed offscreen readbacks leave
        // for the capture worker's conversion lane here; their deliveries
        // arrive as `CaptureCompletion::StreamWindow` above.
        self.poll_offscreen_stream_readbacks();
        if let Some(interaction_domain) = self
            .interaction_domains
            .pending_interaction_domain_capture
            .as_ref()
            .map(|pending| pending.context.interaction_domain)
        {
            let readiness = self
                .interaction_domains
                .interaction_domain_render_targets
                .get(&interaction_domain)
                .ok_or_else(|| {
                    format!(
                        "interaction_domain {} render target disappeared",
                        interaction_domain.0
                    )
                })
                .and_then(|target| {
                    target.surface.read_pixels_ready().map_err(|error| {
                        format!(
                            "interaction_domain {} readback readiness: {error}",
                            interaction_domain.0
                        )
                    })
                });
            match readiness {
                Ok(false) => {}
                Ok(true) => {
                    if let Some(pending) = self
                        .interaction_domains
                        .pending_interaction_domain_capture
                        .take()
                    {
                        let reply_target = CaptureTarget::InteractionDomainReply {
                            context: pending.context,
                            reply: pending.reply,
                        };
                        if let Some(target) = self
                            .interaction_domains
                            .interaction_domain_render_targets
                            .get(&interaction_domain)
                        {
                            // The Interaction Domain render target is a require_readback
                            // offscreen surface: gfx keeps its staging surface-owned and
                            // refuses take_readback there, so copy the completed frame into
                            // an owned buffer instead of detaching it.
                            match read_captured_pixels_owned(&target.surface, pending.readback) {
                                Ok(capture) => queue_captured_pixels(
                                    &self.capture.capture_worker,
                                    capture,
                                    reply_target,
                                    &self.journal,
                                    &self.ipc,
                                ),
                                Err(reason) => refuse_capture_target(
                                    &self.capture.capture_worker,
                                    reply_target,
                                    reason,
                                    &self.journal,
                                    &self.ipc,
                                ),
                            }
                        } else {
                            refuse_capture_target(
                                &self.capture.capture_worker,
                                reply_target,
                                format!(
                                    "interaction_domain {} render target disappeared",
                                    interaction_domain.0
                                ),
                                &self.journal,
                                &self.ipc,
                            );
                        }
                    }
                }
                Err(reason) => {
                    if let Some(pending) = self
                        .interaction_domains
                        .pending_interaction_domain_capture
                        .take()
                    {
                        refuse_capture_target(
                            &self.capture.capture_worker,
                            CaptureTarget::InteractionDomainReply {
                                context: pending.context,
                                reply: pending.reply,
                            },
                            reason,
                            &self.journal,
                            &self.ipc,
                        );
                    }
                }
            }
        }
    }
}
