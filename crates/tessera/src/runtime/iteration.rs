use super::*;

/// Background application rescan cadence. The full `.desktop` walk plus
/// icon-theme resolution runs on the worker thread; the interval keeps that
/// churn off the frame loop and off the disk on an otherwise idle session.
/// Catalog/icon snapshots gate the expensive decode, so an unchanged system
/// pays only the scan itself. Keep in sync with the seed interval in
/// `runtime.rs` (see CHANGELOG 0.0.41: 5s regressed to visible IO churn).
const APP_RESCAN_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);

/// Cadence for probing `Host::input_status`. The probe issues several
/// libinput config queries per device and builds a sorted `Vec<String>`;
/// the result only changes on hotplug or a settings write (both of which
/// refresh the cached status through their own paths), so per-frame probing
/// was pure device interrogation on the render thread.
const INPUT_STATUS_PROBE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(3);

pub(super) struct IterationWork {
    pub(super) events: Vec<tessera_primitives::input::InputEvent>,
    pub(super) text: Vec<tessera_primitives::input::TextInputEvent>,
    pub(super) gestures: Vec<tessera_primitives::input::PointerGestureEvent>,
    pub(super) pending_synthetic_input:
        Vec<(tessera_protocol::Command, u64, tessera_protocol::Origin)>,
}

/// A catalog whose icons are still uploading.
///
/// Held until the last texture exists, then pushed to the shell together with
/// the cache that names them. See [`IconUpload`].
pub(super) struct PendingCatalog {
    pub(super) apps: Vec<tessera_desktop::app::Entry>,
    pub(super) snapshot: IconSnapshot,
    pub(super) theme: String,
    pub(super) scale: u32,
}

/// Queue application discovery and icon preparation for the current appearance.
pub(super) fn queue_app_scan_parts(
    server: &tessera_wayland::Server,
    host: &Host,
    config: Option<&tessera_config::Config>,
    scanner: &tessera_shell::catalog::Scanner,
    next_app_scan: &mut std::time::Instant,
) {
    let scale = effective_icon_scale(
        server
            .output_infos()
            .first()
            .map(|output| output.geometry.scale.as_f32()),
        host.scale(),
    );
    let icon_theme = effective_desktop_preferences(config).icon_theme;
    scanner.request(tessera_shell::catalog::ScanRequest { icon_theme, scale });
    *next_app_scan = std::time::Instant::now() + APP_RESCAN_INTERVAL;
}

impl CompositorRuntime<'_> {
    /// Upload another slice of a pending icon set, and publish it when the last
    /// texture is resident.
    ///
    /// Called once per iteration, on the frame thread, so the cost lands where
    /// the loop can bound it. Returns `true` when this call published a new
    /// catalog (the caller marks chrome dirty).
    ///
    /// Nothing here frees a texture chrome may still name: the plan owns its
    /// own cache until the whole set exists, and the live cache is replaced
    /// only as part of the same publish that moves the catalog.
    pub(super) fn advance_icon_upload(&mut self) -> bool {
        let Some(upload) = self.catalog.icon_upload.as_mut() else {
            return false;
        };
        if !upload.advance(self.device, ICONS_PER_FRAME) {
            return false;
        }
        // The plan just reported completion, so it exists; taking it by value
        // avoids holding a `&mut self` field borrow across the publish below.
        let Some(upload) = self.catalog.icon_upload.take() else {
            return false;
        };
        let Some(pending) = self.catalog.pending_catalog.take() else {
            // Defensive: a plan without its catalog would publish textures
            // nothing names. Drop it rather than install a cache that chrome
            // will never be told about.
            log::warn!("launcher: icon upload completed without a pending catalog");
            return false;
        };
        let icons = upload.into_cache();
        self.shell
            .set_app_catalog(tessera_shell::component::AppCatalog {
                apps: pending.apps.clone(),
                pinned: Vec::new(),
                icons: icons.as_icon_set(),
                position: tessera_desktop::dock::DockPosition::default(),
            });
        // Components now point only at `icons`; replacing the live cache in the
        // same step is what keeps the old textures alive for exactly as long as
        // anything can still refer to them.
        self.catalog.icon_cache = icons;
        self.catalog.launcher_apps = pending.apps;
        self.catalog.icon_snapshot = pending.snapshot;
        self.catalog.icon_theme = pending.theme;
        self.catalog.icon_scale = pending.scale;
        log::info!(
            "launcher: published catalog with {} application icon(s) after a paced upload",
            self.catalog.icon_cache.application_count()
        );
        true
    }

    pub(super) fn queue_app_scan(&mut self) {
        queue_app_scan_parts(
            self.server,
            self.host,
            self.config.as_ref(),
            &self.catalog.app_scanner,
            &mut self.catalog.next_app_scan,
        );
    }

    pub(super) fn prepare_iteration(
        &mut self,
    ) -> Result<Option<IterationWork>, Box<dyn std::error::Error>> {
        if super::sched::take_rttime_demoted_notice() {
            log::warn!(
                "sched[frame]: frame loop exceeded soft RLIMIT_RTTIME budget and was safely demoted to SCHED_OTHER via SIGXCPU"
            );
        }
        self.reconcile_secure_presentation();
        // Drain hardware first. Revoke desktop input and pixel delivery before
        // servicing commands or readbacks from the same wake.
        let mut events = self.host.take_input();
        let text = self.host.take_text_input();
        let gestures = self.host.take_pointer_gestures();
        let physical = !events.is_empty() || !text.is_empty() || !gestures.is_empty();
        if physical {
            log::trace!(target:"tessera::pacing", "input_drain_us={} events={} gestures={}",
                tessera_wayland::monotonic_ns()/1000, events.len(), gestures.len());
        }
        let escape = self.desktop.consume_takeover_escape(&mut events);
        self.interrupt_desktop(physical, escape);
        // A transition is live state only until its animation deadline. The
        // animation scheduler wakes this terminal iteration even without a
        // client commit, so retire settled records before any scene,
        // occlusion, callback, or capture query observes them.
        self.server.settle_finished_transitions();
        // The host polls a mux containing both the Wayland event-loop fd and
        // the capture worker's completion eventfd. Drain readiness only after
        // server dispatch, then consume the completion channel below. This
        // preserves event-driven idle sleep without turning worker activity
        // into compositor animation.
        self.capture.capture_worker.drain_wakeup();
        self.idle_process.maintain();
        self.shell_process.maintain(&mut *self.server);
        self.input_method_process.maintain(&mut *self.server);
        self.execute_shell_requests();
        self.sync_shell_dock();
        self.evaluate_night_light();
        let outputs_powered = self.host.outputs_powered();
        if !self.server.session_locked() && !outputs_powered {
            self.idle_process
                .require_output_wake(session::OutputWakeReason::SessionUnlock);
        }
        if let Some(wake_reason) = self.idle_process.output_wake_due(outputs_powered) {
            match self.host.set_outputs_powered(true) {
                Ok(()) => self.idle_process.output_wake_succeeded(),
                Err(error) => {
                    self.idle_process.output_wake_failed();
                    log::warn!(
                        "session: could not wake outputs for {}: {error}",
                        wake_reason.description()
                    );
                }
            }
        }
        self.capture
            .capture_worker
            .set_allowed(!self.server.session_locked() && self.host.is_active());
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
        // Reclaim streams and release slots even when the VT is inactive.
        self.drain_stream_controls();
        // Drain prompt cancellations and idle cleanup even while the VT
        // is inactive. Each prompt validates the current VT before opening.
        self.drain_idle_controls();
        self.drain_pick_controls();
        self.drain_app_pick_controls();
        self.drain_secret_prompt_controls();
        self.drain_confirm_pick_controls();
        self.drain_capability_pick_controls();
        self.interrupt_desktop(false, false);
        self.refresh_feedback();
        // libseat revokes DRM/input devices while another VT owns the seat.
        // The backend continues dispatching seat events but no rendering or
        // client input may occur until the enable event restores ownership.
        if !self.host.is_active() {
            self.advance_host_actions();
            self.publish_stream_status();
            return Ok(None);
        }
        let pending_status = self
            .probes
            .pending_status
            .try_lock()
            .ok()
            .and_then(|mut slot| slot.take());
        if let Some(mut detected) = pending_status {
            detected.do_not_disturb = self.probes.system_status.do_not_disturb;
            detected.idle_inhibited = self.probes.system_status.idle_inhibited;
            // Compositor-owned like `idle_inhibited`: the session power mode
            // (ADR-0140) must survive a host status sample.
            detected.power_mode = self.idle_process.mode();
            // Compositor-owned like `idle_inhibited`: the live capture stream
            // count and the cast/virtual-display counts (ADR-0128, ADR-0188)
            // must survive a host status sample.
            detected.capture_streams = self.probes.system_status.capture_streams;
            detected.virtual_displays = self.probes.system_status.virtual_displays;
            detected.cast_streams = self.probes.system_status.cast_streams;
            detected.cast = self
                .probes
                .casting
                .try_snapshot()
                .unwrap_or_else(|| self.probes.system_status.cast.clone());
            let mut input_status = self.host.input_status();
            // The backend has no keyboard device model; the runtime owns the
            // persisted repeat profile.
            input_status.keyboard = self.probes.system_status.input.keyboard;
            detected.input = input_status;
            detected.display = self.probes.system_status.display.clone();
            if let Some(network) = self.probes.network.try_snapshot() {
                apply_network_snapshot(&mut detected, &network);
            } else {
                detected.wifi_enabled = self.probes.system_status.wifi_enabled;
                detected.wifi_state = self.probes.system_status.wifi_state;
                detected
                    .wifi_ssid
                    .clone_from(&self.probes.system_status.wifi_ssid);
                detected
                    .wifi_networks
                    .clone_from(&self.probes.system_status.wifi_networks);
                detected.network = self.probes.system_status.network;
                detected
                    .network_interface
                    .clone_from(&self.probes.system_status.network_interface);
            }
            // The subsystem reports adapter power when a Bluetooth service
            // answered; when none did, the host's rfkill probe is the fallback
            // (`enabled()` is stably `None` only in that case, so the two never
            // alternate between ticks).
            if let Some(bluetooth) = self.probes.bluetooth.try_snapshot() {
                detected.bluetooth_enabled = bluetooth.enabled.or(detected.bluetooth_enabled);
                detected.bluetooth_state = bluetooth.state;
                detected.bluetooth_devices = bluetooth.devices;
            } else {
                detected.bluetooth_enabled = self.probes.system_status.bluetooth_enabled;
                detected.bluetooth_state = self.probes.system_status.bluetooth_state;
                detected
                    .bluetooth_devices
                    .clone_from(&self.probes.system_status.bluetooth_devices);
            }
            if detected != self.probes.system_status {
                // An output switch is acknowledged only here, where the server's
                // own default marker has actually moved. The write that asked
                // for it returned without waiting (and `pw-metadata` reports
                // success even when it cannot resolve the name), so a reading
                // raised at dispatch would announce a move that may never have
                // happened (ADR-0215).
                let moved_to = audio_output_default_change(&self.probes.system_status, &detected);
                // The material ceilings read the level and the source, never
                // the time estimate, so a moving estimate is not a power move.
                let level = |status: &tessera_desktop::system::SystemStatus| {
                    status.battery.map(|b| (b.percent, b.charging))
                };
                let power_moved = self.probes.system_status.power != detected.power
                    || level(&self.probes.system_status) != level(&detected);
                self.probes.system_status = detected;
                publish_system_status_parts(
                    &self.probes.system_status,
                    &mut self.shell,
                    &self.live,
                    &self.ipc,
                );
                // Status widgets live in the shell panel and commit their own damage.
                // The screenshot selector's output list is preserved by this probe.
                // The material's power rules (ADR-0252): a plug, a drain past
                // the low line or a profile change can move what is drawn.
                // Settings shows the outcome, so a change republishes it; the
                // revision stays, since no setting changed.
                if power_moved
                    && apply_appearance(
                        &mut self.shell,
                        &effective_desktop_preferences(self.config.as_ref()),
                    )
                {
                    self.mark_compositor_chrome_dirty();
                    self.publish_settings();
                }
                if let Some(description) = moved_to {
                    self.server
                        .send_shell_command(&tessera_wayland::ShellCommand::ShowOsd(
                            tessera_wayland::ShellOsd {
                                kind: tessera_wayland::ShellOsdKind::Output,
                                title: self.shell.localizer().audio_output(&description),
                                detail: None,
                                level: None,
                                critical: false,
                            },
                        ));
                }
            }
            // Evaluate unchanged samples too: a warning
            // skipped behind a lock or another modal retries on the next tick.
            self.poll_battery_warning();
        }

        // Reconcile real-time asynchronous network state changes (ADR-0242).
        // Gate on the lock-free atomic revision and use `try_snapshot()` so the
        // frame thread never blocks on the `nice +10` background worker
        // (no priority inversion) and performs zero allocations when unchanged.
        let net_rev = self.probes.network.revision();
        if net_rev != self.probes.last_network_revision
            && let Some(network_snapshot) = self.probes.network.try_snapshot()
        {
            self.probes.last_network_revision = net_rev;
            let mut network_changed = false;
            if network_snapshot.available {
                if self.probes.system_status.wifi_enabled != network_snapshot.wifi_enabled {
                    self.probes.system_status.wifi_enabled = network_snapshot.wifi_enabled;
                    network_changed = true;
                }
                if self.probes.system_status.wifi_state != network_snapshot.wifi_state {
                    self.probes.system_status.wifi_state = network_snapshot.wifi_state;
                    network_changed = true;
                }
                if self.probes.system_status.wifi_ssid != network_snapshot.wifi_ssid {
                    self.probes.system_status.wifi_ssid = network_snapshot.wifi_ssid.clone();
                    network_changed = true;
                }
                if self.probes.system_status.wifi_networks != network_snapshot.wifi_networks {
                    self.probes.system_status.wifi_networks =
                        network_snapshot.wifi_networks.clone();
                    network_changed = true;
                }
                if network_snapshot.network_authoritative {
                    if self.probes.system_status.network != network_snapshot.network {
                        self.probes.system_status.network = network_snapshot.network;
                        network_changed = true;
                    }
                    if self.probes.system_status.network_interface
                        != network_snapshot.network_interface
                    {
                        self.probes.system_status.network_interface =
                            network_snapshot.network_interface;
                        network_changed = true;
                    }
                }
            } else if self.probes.system_status.wifi_enabled.is_some()
                || self.probes.system_status.wifi_ssid.is_some()
                || !self.probes.system_status.wifi_networks.is_empty()
            {
                self.probes.system_status.wifi_enabled = None;
                self.probes.system_status.wifi_ssid = None;
                self.probes.system_status.wifi_state =
                    tessera_desktop::system::WifiLinkState::Disconnected;
                self.probes.system_status.wifi_networks.clear();
                network_changed = true;
            }
            if network_changed {
                publish_system_status_parts(
                    &self.probes.system_status,
                    &mut self.shell,
                    &self.live,
                    &self.ipc,
                );
            }
        }

        // Reconcile real-time asynchronous Bluetooth state changes (ADR-0175)
        // using the same lock-free revision gate + non-blocking `try_snapshot()`.
        let bt_rev = self.probes.bluetooth.revision();
        if bt_rev != self.probes.last_bluetooth_revision
            && let Some(bluetooth_snap) = self.probes.bluetooth.try_snapshot()
        {
            self.probes.last_bluetooth_revision = bt_rev;
            let mut bluetooth_changed = false;
            // Only the subsystem-owned fields reconcile here; `bluetooth_enabled`
            // comes from the host probe, matching how `wifi_enabled` is owned.
            if self.probes.system_status.bluetooth_state != bluetooth_snap.state {
                self.probes.system_status.bluetooth_state = bluetooth_snap.state;
                bluetooth_changed = true;
            }
            if self.probes.system_status.bluetooth_devices != bluetooth_snap.devices {
                self.probes.system_status.bluetooth_devices = bluetooth_snap.devices;
                bluetooth_changed = true;
            }
            if bluetooth_changed {
                publish_system_status_parts(
                    &self.probes.system_status,
                    &mut self.shell,
                    &self.live,
                    &self.ipc,
                );
            }
        }
        // Input device presence/config only moves on hotplug or a settings
        // write, and the probe interrogates libinput per device — throttle
        // it instead of running it on every frame-loop wakeup. A device
        // hotplug re-probes within the interval because the probe is due
        // whenever the last one is older than the interval; the settings
        // path below also refreshes immediately after applying a config.
        if self.probes.input_status_last_probe.elapsed() >= INPUT_STATUS_PROBE_INTERVAL {
            self.probes.input_status_last_probe = std::time::Instant::now();
            let mut input_status = self.host.input_status();
            // The backend has no keyboard device model; the runtime owns the
            // persisted repeat profile.
            input_status.keyboard = self.probes.system_status.input.keyboard;
            if input_status != self.probes.system_status.input {
                self.probes.system_status.input = input_status;
                self.publish_settings();
            }
        }
        self.poll_configuration();

        if app_scan_due(
            std::time::Instant::now(),
            self.catalog.next_app_scan,
            self.server.session_locked(),
        ) {
            self.queue_app_scan();
        }
        // A catalog rescan delivers its icons as decoded bitmaps on a worker
        // thread; the GPU upload for all of them is spread across frames here
        // rather than landing on one. Repaint compositor chrome only if it is
        // actively composing (AppPicker / Overview / WindowSwitcher).
        if self.advance_icon_upload() {
            self.mark_compositor_chrome_dirty();
        }
        while let Some(tessera_shell::catalog::ScanResult {
            icon_theme: refreshed_theme,
            scale: refreshed_scale,
            apps: refreshed,
            snapshot: refreshed_snapshot,
            decoded: refreshed_decoded,
        }) = self.catalog.app_scanner.try_result()
        {
            let catalog_changed = refreshed != self.catalog.launcher_apps;
            let icons_changed = refreshed_snapshot != self.catalog.icon_snapshot;
            let theme_changed = refreshed_theme != self.catalog.icon_theme;
            let scale_changed = refreshed_scale != self.catalog.icon_scale;
            // The catalog is published with its textures, never before them:
            // chrome draws from the most recently pushed `AppCatalog`, so
            // pushing one naming a cache that is still uploading would leave
            // components pointing at a cache the next publish frees.
            self.catalog.pending_catalog = None;
            if catalog_changed || icons_changed || theme_changed || scale_changed {
                log::info!(
                    "launcher: application catalog/icons changed ({} -> {}, theme {} -> {})",
                    self.catalog.launcher_apps.len(),
                    refreshed.len(),
                    self.catalog.icon_theme,
                    refreshed_theme
                );
                // The worker already decoded every icon off the frame loop;
                // only the GPU texture upload happens here, and it is spread
                // across frames by `advance_icon_upload`.
                self.catalog.icon_upload = Some(IconUpload::new(refreshed_decoded));
                self.catalog.pending_catalog = Some(PendingCatalog {
                    apps: refreshed.clone(),
                    snapshot: refreshed_snapshot.clone(),
                    theme: refreshed_theme.clone(),
                    scale: refreshed_scale,
                });
            } else {
                // Nothing changed: a rescan that resolved identical icons must
                // not rebuild every texture. The decoded set is dropped here.
                log::trace!("launcher: application scan found no change");
                self.catalog.launcher_apps = refreshed;
                self.catalog.icon_snapshot = refreshed_snapshot;
                self.catalog.icon_theme = refreshed_theme;
                self.catalog.icon_scale = refreshed_scale;
            }
        }

        // Expiry is timer-driven, not request-driven. Cascade it before
        // other IPC work so idle Actors lose observations and resource grants promptly.
        self.live.expire_due_actor_sessions();
        self.drain_system_confirm_requests();
        // Offscreen streams (window ADR-0127 and virtual-output ADR-0186) produce
        // independently of physical presentation: geometry re-checks, dirty-driven
        // and liveness renders into each stream's cached offscreen target.
        self.drive_offscreen_streams();
        // The recording indicator follows the live stream set after every
        // mutation above (start, stop, disconnect) — the same frame the
        // change drained in, so it paints promptly (ADR-0128).
        self.publish_stream_status();
        for index in 0.. {
            let Some(request) = self.ingress.interaction_domain_control_rx.take(index) else {
                break;
            };
            if !request.reply.admit() {
                request.reply.send(Err("request admission expired".into()));
                continue;
            }
            let committed_action = request.action.clone();
            let before_revision = self.server.interaction_domain_revision();
            let allowed_while_locked = match &request.action {
                tessera_protocol::InteractionDomainAction::Revoke { .. } => true,
                tessera_protocol::InteractionDomainAction::Transact { mutations, .. } => {
                    !mutations.is_empty()
                        && mutations.iter().all(|mutation| {
                            matches!(
                            mutation,
                            tessera_authority::interaction_domain::InteractionDomainMutation::SetState {
                                state:
                                    tessera_authority::interaction_domain::InteractionDomainState::Paused,
                                ..
                            }
                        )
                        })
                }
                tessera_protocol::InteractionDomainAction::Create { .. } => false,
            };
            let result = if self.server.session_locked() && !allowed_while_locked {
                Err("session is locked".into())
            } else {
                apply_interaction_domain_action(self.server, request.subject, request.action)
            };
            if result.is_ok() {
                // Every observation carries the global Interaction Domain authority
                // revision. Revoke all outstanding leases at the same commit
                // boundary instead of retaining tokens that can only fail.
                self.interaction_domains.observations.discard_all();
                // This path updates the interaction domain snapshot and `last_interaction_domain_revision`
                // ahead of the presentation fanout, so the signed revision
                // compare cannot see the change; flag the chrome explicitly.
                self.damage.mark_chrome_dirty();
                for interaction_domain in interaction_domains_explicitly_stopped(&committed_action)
                {
                    self.interaction_domains
                        .automatically_paused_interaction_domains
                        .remove(&interaction_domain);
                }
                let invalidated = interaction_domain_action_invalidates_capture(&committed_action);
                if !invalidated.is_empty() {
                    self.capture.capture_worker.invalidate_security_context();
                    if let Some(pending) = self
                        .interaction_domains
                        .pending_interaction_domain_capture
                        .take_if(|pending| {
                            invalidated.contains(&pending.context.interaction_domain)
                        })
                    {
                        refuse_capture_target(
                            &self.capture.capture_worker,
                            CaptureTarget::InteractionDomainReply {
                                context: pending.context,
                                reply: pending.reply,
                            },
                            "Interaction Domain authority changed before capture completed".into(),
                            &self.journal,
                            &self.ipc,
                        );
                    }
                }
                if let tessera_protocol::InteractionDomainAction::Revoke {
                    interaction_domain,
                    ..
                } = &committed_action
                {
                    self.interaction_domains
                        .interaction_domain_render_targets
                        .remove(interaction_domain);
                }
                self.interaction_domains
                    .interaction_domain_processes
                    .apply_committed_action(&committed_action);
                let snapshot = self.server.interaction_domain_snapshot();
                self.interaction_domains.last_interaction_domain_revision = Some(snapshot.revision);
                self.live.set_interaction_domains(snapshot.clone());
                self.shell.set_interaction_domains(snapshot.clone());
                if let Some(ipc) = &self.ipc {
                    ipc.broadcast(tessera_protocol::Event::InteractionDomainsChanged {
                        revision: snapshot.revision,
                    });
                }
            }
            let after_revision = self.server.interaction_domain_revision();
            let effect = match &result {
                Ok(_) => tessera_protocol::Effect::Applied,
                Err(reason) => tessera_protocol::Effect::Refused {
                    reason: reason.clone(),
                },
            };
            journal_mutation_effect_and_broadcast(
                &self.journal,
                &self.ipc,
                self.start.elapsed().as_millis() as u64,
                request.origin,
                tessera_protocol::JournalMutation::InteractionDomain {
                    action: committed_action,
                    before_revision,
                    after_revision,
                },
                effect,
            );
            request.reply.send(result);
        }
        for index in 0.. {
            let Some(request) = self.ingress.interaction_domain_observe_rx.take(index) else {
                break;
            };
            let result = if std::time::Instant::now() >= request.deadline {
                Err("observation request expired before scheduling".into())
            } else if let Err(error) = self.live.revalidate_actor_session(&request.actor) {
                Err(error)
            } else if self.server.session_locked() || !self.host.is_active() {
                Err("session is locked or inactive".into())
            } else {
                self.server
                    .interaction_domain_observation_snapshot(request.interaction_domain)
                    .map_err(|error| error.to_string())
                    .and_then(|snapshot| {
                        let scene = self.server.interaction_domain_directed_scene_snapshot(
                            request.interaction_domain,
                            None,
                        );
                        let view_cursor = self.live.actor_view_cursor(
                            request.actor.principal.as_ref(),
                            request.interaction_domain,
                        );
                        self.interaction_domains.observations.issue_with_scene(
                            request.actor,
                            snapshot,
                            Some(scene),
                            view_cursor,
                            request.max_observations,
                        )
                    })
            };
            let issued_token = result
                .as_ref()
                .ok()
                .map(|observation| observation.token.clone());
            if request.reply.send(result).is_err()
                && let Some(token) = issued_token
            {
                self.interaction_domains.observations.discard(&token);
            }
        }
        // Drain disconnects after observations: if an observe request and
        // EOF were queued in the same iteration, the just-issued token is
        // revoked before any action request can consume it.
        // Expiry also produces disconnect notices on this thread. That
        // sender must be able to enqueue while the frame loop owns the inbox.
        let mut disconnects_drained = false;
        for _ in 0..super::frame_mailbox::PER_ITERATION {
            let Ok(conn_id) = self.ingress.actor_disconnect_rx.try_recv() else {
                disconnects_drained = true;
                break;
            };
            self.interaction_domains
                .observations
                .discard_connection(conn_id);
        }
        if !disconnects_drained {
            super::capture::signal_completion(&self.capture.capture_worker.wake_handle());
        }
        let discards_drained = self
            .ingress
            .observation_discard_rx
            .drain_cleanup(|request| {
                self.interaction_domains
                    .observations
                    .discard_for_actor(&request.actor, &request.token);
            });
        // Preserve revocation ordering across partial drains. The cleanup
        // lanes rearm the loop when full, so other frame work can still run.
        for index in (0..).take_while(|_| disconnects_drained && discards_drained) {
            let Some(request) = self.ingress.actor_action_rx.take(index) else {
                break;
            };
            if !request.reply.admit() {
                request
                    .reply
                    .send(Ok(tessera_ipc::ActInInteractionDomainOutcome::Error(
                        "Actor action admission expired".into(),
                    )));
                continue;
            }
            let reserved_action_id = self
                .interaction_domains
                .observations
                .peek_action_id(&request.actor, &request.intent.observation);
            let outcome: tessera_ipc::ActInInteractionDomainOutcome = if self
                .server
                .session_locked()
                || !self.host.is_active()
            {
                self.interaction_domains
                    .observations
                    .discard_for_actor(&request.actor, &request.intent.observation);
                let refusal = tessera_protocol::ActorActionRefusal::SessionSuspended;
                if let Some(action_id) = reserved_action_id {
                    self.live.record_actor_action_refused(
                        action_id,
                        request.actor.principal.clone(),
                        request.intent.interaction_domain,
                        Some(request.intent.target_window),
                        refusal.clone(),
                    );
                }
                tessera_ipc::ActInInteractionDomainOutcome::Refused {
                    action_id: reserved_action_id,
                    refusal,
                }
            } else {
                let result: Result<
                    tessera_ipc::ActInInteractionDomainOutcome,
                    (Option<u64>, tessera_protocol::ActorActionRefusal),
                > = (|| {
                    let current_scope = match self.live.revalidate_actor_action_scope(
                        request.scope_name.as_deref(),
                        &request.actor,
                        &request.scope,
                        request.intent.interaction_domain,
                    ) {
                        Ok(scope) => scope,
                        Err(error) => {
                            self.interaction_domains
                                .observations
                                .discard_for_actor(&request.actor, &request.intent.observation);
                            return Err((
                                reserved_action_id,
                                tessera_protocol::ActorActionRefusal::UnsupportedInput {
                                    detail: error,
                                },
                            ));
                        }
                    };
                    let current = match self
                        .server
                        .interaction_domain_observation_snapshot(request.intent.interaction_domain)
                    {
                        Ok(current) => current,
                        Err(error) => {
                            self.interaction_domains
                                .observations
                                .discard_for_actor(&request.actor, &request.intent.observation);
                            return Err((
                                reserved_action_id,
                                tessera_protocol::ActorActionRefusal::UnsupportedInput {
                                    detail: error.to_string(),
                                },
                            ));
                        }
                    };
                    let current_scene = self.server.interaction_domain_directed_scene_snapshot(
                        request.intent.interaction_domain,
                        None,
                    );
                    let validated = self
                        .interaction_domains
                        .observations
                        .consume_with_scene(
                            &request.actor,
                            &request.intent,
                            &current,
                            Some(&current_scene),
                            |window| current_scope.permits_window(window),
                        )
                        .map_err(|refusal| (reserved_action_id, refusal))?;
                    let action_id = validated.action_id;
                    let interaction_domain_snapshot = self.server.interaction_domain_snapshot();
                    let interaction_domain_label = interaction_domain_snapshot
                        .interaction_domains
                        .iter()
                        .find(|interaction_domain| {
                            interaction_domain.id == request.intent.interaction_domain
                        })
                        .map(|interaction_domain| interaction_domain.label.clone())
                        .unwrap_or_else(|| {
                            format!("InteractionDomain {}", request.intent.interaction_domain.0)
                        });
                    let seat = interaction_domain_snapshot
                        .seats
                        .iter()
                        .find(|seat| {
                            seat.interaction_domain == request.intent.interaction_domain
                                && seat.enabled
                        })
                        .map(|seat| seat.id)
                        .ok_or((
                            Some(action_id),
                            tessera_protocol::ActorActionRefusal::WindowNotActionable,
                        ))?;

                    // Group contiguous Synthetic actions so multi-step drags and
                    // shortcuts are prepared and dispatched as one atomic sequence.
                    enum PreparedStep {
                        SyntheticBatch {
                            actions: Vec<tessera_primitives::input::SyntheticInputAction>,
                            events: Vec<tessera_primitives::input::InputEvent>,
                        },
                        CommitText(String),
                    }
                    let mut prepared_steps: Vec<PreparedStep> = Vec::new();
                    let mut pending_synth: Vec<tessera_primitives::input::SyntheticInputAction> =
                        Vec::new();
                    let flush_synth = |server: &tessera_wayland::Server,
                                       buf: &mut Vec<
                        tessera_primitives::input::SyntheticInputAction,
                    >,
                                       out: &mut Vec<PreparedStep>|
                     -> Result<
                        (),
                        (Option<u64>, tessera_protocol::ActorActionRefusal),
                    > {
                        if buf.is_empty() {
                            return Ok(());
                        }
                        let actions = std::mem::take(buf);
                        let events = server
                            .prepare_agent_synthetic_input(seat, validated.window, &actions)
                            .ok_or((
                                Some(action_id),
                                tessera_protocol::ActorActionRefusal::GeometryChanged,
                            ))?;
                        out.push(PreparedStep::SyntheticBatch { actions, events });
                        Ok(())
                    };
                    for step in &validated.resolved_actions {
                        match step {
                            tessera_protocol::ResolvedActorAction::Synthetic(action) => {
                                pending_synth.push(*action);
                            }
                            tessera_protocol::ResolvedActorAction::CommitText { text } => {
                                flush_synth(self.server, &mut pending_synth, &mut prepared_steps)?;
                                prepared_steps.push(PreparedStep::CommitText(text.clone()));
                            }
                        }
                    }
                    flush_synth(self.server, &mut pending_synth, &mut prepared_steps)?;

                    // ADR-0301: Reserve terminal receipt capacity and mark Pending BEFORE
                    // producing any outbound input.
                    self.live
                        .mark_actor_action_pending(
                            action_id,
                            request.actor.principal.clone(),
                            request.intent.interaction_domain,
                            validated.window,
                        )
                        .map_err(|refusal| (Some(action_id), refusal))?;

                    let cursor_shape = self.server.seat_cursor_shape(seat);
                    let mut applied: u32 = 0;
                    for step in prepared_steps {
                        match step {
                            PreparedStep::SyntheticBatch { actions, events } => {
                                if let Err(error) = self.server.forward_agent_input_to(
                                    seat,
                                    validated.window,
                                    &events,
                                ) {
                                    let detail = error.to_string();
                                    if applied > 0 {
                                        self.live.record_actor_action_uncertain(
                                            action_id,
                                            applied,
                                            detail.clone(),
                                        );
                                        return Ok(
                                            tessera_ipc::ActInInteractionDomainOutcome::Uncertain {
                                                action_id,
                                                applied_count: applied,
                                                reason: detail,
                                            },
                                        );
                                    }
                                    return Err((
                                        Some(action_id),
                                        tessera_protocol::ActorActionRefusal::UnsupportedInput {
                                            detail,
                                        },
                                    ));
                                }
                                for activity in agent_activities_from_applied_input(
                                    request.intent.interaction_domain,
                                    &interaction_domain_label,
                                    validated.window,
                                    &actions,
                                    &events,
                                    &mut self.interaction_domains.agent_activity_sequence,
                                    cursor_shape,
                                ) {
                                    self.shell.report_agent_activity(activity);
                                }
                                applied = applied.saturating_add(actions.len() as u32);
                            }
                            PreparedStep::CommitText(text) => {
                                if let Err(detail) =
                                    self.server.commit_agent_text(seat, validated.window, &text)
                                {
                                    if applied > 0 {
                                        self.live.record_actor_action_uncertain(
                                            action_id,
                                            applied,
                                            detail.clone(),
                                        );
                                        return Ok(
                                            tessera_ipc::ActInInteractionDomainOutcome::Uncertain {
                                                action_id,
                                                applied_count: applied,
                                                reason: detail,
                                            },
                                        );
                                    }
                                    return Err((
                                        Some(action_id),
                                        tessera_protocol::ActorActionRefusal::UnsupportedInput {
                                            detail,
                                        },
                                    ));
                                }
                                applied = applied.saturating_add(1);
                            }
                        }
                    }

                    let view_cursor = self.live.actor_view_cursor(
                        request.actor.principal.as_ref(),
                        request.intent.interaction_domain,
                    );
                    let receipt = tessera_protocol::ActorActionReceipt {
                        action_id,
                        compositor_lifetime: validated.compositor_lifetime,
                        interaction_domain: request.intent.interaction_domain,
                        target_window: validated.window,
                        authority_revision: validated.authority_revision,
                        actions_applied: applied,
                        committed_mono_ms: self.start.elapsed().as_millis() as u64,
                        view_cursor,
                    };
                    // ADR-0301: Publish terminal disposition BEFORE sending the IPC reply.
                    self.live.record_actor_action_dispatched(receipt.clone());
                    Ok(tessera_ipc::ActInInteractionDomainOutcome::Committed(
                        receipt,
                    ))
                })();
                match result {
                    Ok(outcome) => outcome,
                    Err((action_id, refusal)) => {
                        if let Some(id) = action_id {
                            self.live.record_actor_action_refused(
                                id,
                                request.actor.principal.clone(),
                                request.intent.interaction_domain,
                                Some(request.intent.target_window),
                                refusal.clone(),
                            );
                        }
                        tessera_ipc::ActInInteractionDomainOutcome::Refused { action_id, refusal }
                    }
                }
            };
            let ts = match &outcome {
                tessera_ipc::ActInInteractionDomainOutcome::Committed(receipt) => {
                    receipt.committed_mono_ms
                }
                _ => self.start.elapsed().as_millis() as u64,
            };
            let (action_id, target_window, authority_revision, effect) = match &outcome {
                tessera_ipc::ActInInteractionDomainOutcome::Committed(receipt) => (
                    Some(receipt.action_id),
                    receipt.target_window,
                    Some(receipt.authority_revision),
                    tessera_protocol::Effect::Applied,
                ),
                tessera_ipc::ActInInteractionDomainOutcome::Refused { action_id, refusal } => (
                    *action_id,
                    request.intent.target_window,
                    None,
                    tessera_protocol::Effect::Refused {
                        reason: refusal.to_string(),
                    },
                ),
                tessera_ipc::ActInInteractionDomainOutcome::Uncertain {
                    action_id,
                    applied_count,
                    reason,
                } => (
                    Some(*action_id),
                    request.intent.target_window,
                    None,
                    tessera_protocol::Effect::Refused {
                        reason: format!("uncertain after {applied_count} action(s): {reason}"),
                    },
                ),
                tessera_ipc::ActInInteractionDomainOutcome::Error(reason) => (
                    reserved_action_id,
                    request.intent.target_window,
                    None,
                    tessera_protocol::Effect::Refused {
                        reason: reason.clone(),
                    },
                ),
            };
            journal_mutation_effect_and_broadcast(
                &self.journal,
                &self.ipc,
                ts,
                request.origin,
                tessera_protocol::JournalMutation::ActorAction {
                    action_id,
                    interaction_domain: request.intent.interaction_domain,
                    target_window,
                    input: tessera_protocol::journal::audit_actor_input_actions(
                        &request.intent.actions,
                    ),
                    actions_truncated: false,
                    authority_revision,
                },
                effect,
            );
            request.reply.send(Ok(outcome));
        }
        self.drain_settings();
        self.config_worker.probe_if_due();

        if std::mem::take(&mut self.wallpaper_reload_pending) && !wallpaper_source_overridden() {
            self.wallpaper_loader.configure(
                self.config.as_ref(),
                self.config_path.as_deref(),
                self.host.physical_size(),
            );
        }
        self.advance_wallpaper();
        self.advance_host_actions();

        for index in 0.. {
            let Some(request) = self.ingress.system_control_rx.take(index) else {
                break;
            };
            if !request.reply.admit() {
                request.reply.send(Err("request admission expired".into()));
                continue;
            }
            let action = request.action;
            if action_uses_host_service(&action) {
                self.enqueue_host_action(HostActionRequest {
                    action,
                    origin: Some(request.origin),
                    reply: Some(request.reply),
                    show_osd: true,
                });
                continue;
            }
            // Correlate every event produced while applying this live-system
            // control request. `debug_span` is elided at the default `info`
            // level, so it is free in production and active under RUST_LOG.
            log::debug!("ipc kind=system_control action={action:?}");
            let command = tessera_protocol::Command::System {
                action: action.clone(),
            };
            let allowed_while_locked = matches!(
                &action,
                tessera_protocol::SystemAction::SetOutputPower { .. }
            );
            let applied_action = action.clone();
            let result = if self.server.session_locked() && !allowed_while_locked {
                Err("session is locked".into())
            } else {
                apply_system_action(
                    self.server,
                    self.host,
                    &self.notif_queue,
                    &mut self.probes.system_status,
                    &mut self.idle_process,
                    &self.probes.network,
                    &self.probes.bluetooth,
                    &self.probes.casting,
                    action,
                )
            };
            if result.is_ok() {
                publish_system_status_parts(
                    &self.probes.system_status,
                    &mut self.shell,
                    &self.live,
                    &self.ipc,
                );
                // A reading acknowledges a completed action, so it is raised
                // here — after the action applied, against the value the
                // machine actually reached. Actions with their own visible
                // outcome report nothing.
                if let Some(params) = super::system::osd_for_action(
                    &applied_action,
                    &self.probes.system_status,
                    self.shell.localizer(),
                ) {
                    self.server
                        .send_shell_command(&tessera_wayland::ShellCommand::ShowOsd(params));
                }
                // Status widgets live in the shell client and commit their own
                // surface damage; only repaint compositor chrome if active.
                self.mark_compositor_chrome_dirty();
                let _ = self.probes.status_refresh_tx.try_send(());
            }
            let effect = match &result {
                Ok(()) => tessera_protocol::Effect::Applied,
                Err(reason) => tessera_protocol::Effect::Refused {
                    reason: reason.clone(),
                },
            };
            journal_effect_and_broadcast(
                &self.journal,
                &self.ipc,
                self.start.elapsed().as_millis() as u64,
                request.origin,
                command,
                effect,
            );
            request.reply.send(result);
        }
        let mut pending_synthetic_input = Vec::new();
        for index in 0.. {
            let Some(request) = self.ingress.ipc_cmd_rx.take(index) else {
                break;
            };
            let cmd = request.command;
            let origin = request.origin;
            let ts = self.start.elapsed().as_millis() as u64;
            let allowed_while_locked = matches!(
                &cmd,
                tessera_protocol::Command::System {
                    action: tessera_protocol::SystemAction::SetOutputPower { .. }
                }
            );
            let expired = !self
                .live
                .command_generation_valid(request.desktop_generation);
            if expired || (self.server.session_locked() && !allowed_while_locked) {
                journal_effect_and_broadcast(
                    &self.journal,
                    &self.ipc,
                    ts,
                    origin,
                    cmd,
                    tessera_protocol::Effect::Refused {
                        reason: if expired {
                            "desktop control expired"
                        } else {
                            "session is locked"
                        }
                        .into(),
                    },
                );
                continue;
            }
            if let tessera_protocol::Command::System { action } = &cmd {
                if action_uses_host_service(action) {
                    self.enqueue_host_action(HostActionRequest {
                        action: action.clone(),
                        origin: Some(origin),
                        reply: None,
                        show_osd: false,
                    });
                    continue;
                }
                let effect = match apply_system_action(
                    self.server,
                    self.host,
                    &self.notif_queue,
                    &mut self.probes.system_status,
                    &mut self.idle_process,
                    &self.probes.network,
                    &self.probes.bluetooth,
                    &self.probes.casting,
                    action.clone(),
                ) {
                    Ok(()) => {
                        publish_system_status_parts(
                            &self.probes.system_status,
                            &mut self.shell,
                            &self.live,
                            &self.ipc,
                        );
                        self.mark_compositor_chrome_dirty();
                        let _ = self.probes.status_refresh_tx.try_send(());
                        tessera_protocol::Effect::Applied
                    }
                    Err(reason) => tessera_protocol::Effect::Refused { reason },
                };
                journal_effect_and_broadcast(&self.journal, &self.ipc, ts, origin, cmd, effect);
                continue;
            }
            if let tessera_protocol::Command::LaunchInInteractionDomain {
                interaction_domain,
                desktop_id,
                background_workspace,
            } = &cmd
            {
                let effect = match self
                    .catalog
                    .launcher_apps
                    .iter()
                    .find(|entry| entry.id == *desktop_id)
                {
                    Some(entry) => {
                        let launched =
                            (|| -> Result<tessera_launch_services::ManagedLaunch, String> {
                                let portal = self
                                    .server
                                    .prepare_interaction_domain_portal(*interaction_domain)
                                    .map_err(|error| error.to_string())?;
                                let wayland_listener = portal
                                    .try_clone_listener()
                                    .map_err(|error| error.to_string())?;
                                let wayland_socket_path = portal.path().to_path_buf();
                                let sandbox_policy = self
                                    .config
                                    .as_ref()
                                    .map(|config| {
                                        config.interaction_domain_sandbox.policy_for(&entry.id)
                                    })
                                    .unwrap_or_else(|| {
                                        tessera_config::InteractionDomainSandboxConfig::default()
                                            .policy_for(&entry.id)
                                    });
                                let opts = tessera_launch_services::LaunchOpts {
                                sandbox: Some(tessera_launch_services::InteractionDomainSandbox {
                                    interaction_domain_id: interaction_domain.0,
                                    wayland_listener,
                                    wayland_socket_path,
                                    app_id: entry.id.clone(),
                                    limits: tessera_launch_services::InteractionDomainResourceLimits {
                                        memory_max_bytes: sandbox_policy.memory_max_bytes,
                                        pids_max: sandbox_policy.pids_max,
                                        cpu_weight: sandbox_policy.cpu_weight,
                                    },
                                }),
                                ..Default::default()
                            };
                                let launch = tessera_launch_services::launch_managed(entry, &opts)
                                    .map_err(|error| error.to_string())?;
                                self.server
                                    .activate_interaction_domain_portal(portal)
                                    .map_err(|error| error.to_string())?;
                                if *background_workspace {
                                    self.server
                                        .reserve_interaction_domain_workspace(*interaction_domain);
                                }
                                Ok(launch)
                            })();
                        match launched {
                            Ok(launch) => {
                                log::info!(
                                    "InteractionDomain {}: launched {} in sandbox cgroup (supervisor {})",
                                    interaction_domain.0,
                                    entry.id,
                                    launch.report().pid
                                );
                                self.interaction_domains
                                    .interaction_domain_processes
                                    .insert(*interaction_domain, launch);
                                tessera_protocol::Effect::Applied
                            }
                            Err(reason) => tessera_protocol::Effect::Refused { reason },
                        }
                    }
                    None => tessera_protocol::Effect::Refused {
                        reason: format!("unknown desktop entry {desktop_id:?}"),
                    },
                };
                journal_effect_and_broadcast(&self.journal, &self.ipc, ts, origin, cmd, effect);
                continue;
            }
            // A plain desktop launch; the optional placement is held pending
            // and applied to the app's first mapped window (ADR-0118).
            if let tessera_protocol::Command::LaunchApp {
                desktop_id,
                placement,
            } = &cmd
            {
                let effect = match self
                    .catalog
                    .launcher_apps
                    .iter()
                    .find(|entry| entry.id == *desktop_id)
                {
                    Some(entry) => {
                        let opts = tessera_launch_services::LaunchOpts {
                            wayland_display: Some(self.server.socket().to_owned()),
                            ..Default::default()
                        };
                        match tessera_launch_services::launch(entry, &opts) {
                            Ok(report) => {
                                log::info!("launcher: spawned {} (pid {})", entry.id, report.pid);
                                if let Some(placement) = placement {
                                    // Cover the common app_id spellings the
                                    // case-sensitive first-map matcher sees.
                                    let mut app_ids: Vec<String> = Vec::new();
                                    for candidate in [
                                        entry.startup_wm_class.clone(),
                                        desktop_id.strip_suffix(".desktop").map(str::to_string),
                                        Some(desktop_id.clone()),
                                    ]
                                    .into_iter()
                                    .flatten()
                                    {
                                        if !candidate.is_empty() && !app_ids.contains(&candidate) {
                                            app_ids.push(candidate);
                                        }
                                    }
                                    self.server.register_launch_placement(
                                        app_ids,
                                        Some(report.pid),
                                        placement.clone(),
                                    );
                                }
                                tessera_protocol::Effect::Applied
                            }
                            Err(error) => tessera_protocol::Effect::Refused {
                                reason: error.to_string(),
                            },
                        }
                    }
                    None => tessera_protocol::Effect::Refused {
                        reason: format!("unknown desktop entry {desktop_id:?}"),
                    },
                };
                journal_effect_and_broadcast(&self.journal, &self.ipc, ts, origin, cmd, effect);
                continue;
            }
            if matches!(
                cmd,
                tessera_protocol::Command::InjectInput { .. }
                    | tessera_protocol::Command::InjectOutputInput { .. }
            ) {
                pending_synthetic_input.push((cmd, ts, origin));
                continue;
            }
            // The overview lives in the shell; toggling it is a presentation
            // change, not a server mutation, but it still passes the journal.
            if matches!(cmd, tessera_protocol::Command::ToggleOverview) {
                shell_client::toggle_overview(&mut self.shell, self.server);
                journal_and_broadcast(&self.journal, &self.ipc, ts, origin, cmd);
                continue;
            }
            apply_command_and_journal(
                self.server,
                &self.notif_queue,
                &mut self.quit_requested,
                cmd,
                &self.ipc,
                &self.journal,
                ts,
                origin,
            );
        }
        // Pre-authorized transaction batches (ADR-0125): preconditions are
        // checked at this commit boundary, then ops apply in order through
        // the same chokepoint as `Do` and each returns its own journal
        // sequence number and effect as the receipt.
        for index in 0.. {
            let Some(request) = self.ingress.transact_rx.take(index) else {
                break;
            };
            if !request.reply.admit() {
                request.reply.send(Err("request admission expired".into()));
                continue;
            }
            if !self
                .live
                .command_generation_valid(request.desktop_generation)
            {
                request.reply.send(Err("desktop control expired".into()));
                continue;
            }
            let result = apply_transact_batch(
                self.server,
                &self.notif_queue,
                &mut self.quit_requested,
                &self.ipc,
                &self.journal,
                self.start.elapsed().as_millis() as u64,
                request.origin,
                request.expected_journal_seq,
                request.expected_interaction_domain_revision,
                request.ops,
            );
            request.reply.send(result);
        }
        // Age out expired notifications without blocking the frame thread on
        // background IPC/notification writers (avoids priority inversion).
        let mut posted = None;
        if let Ok(mut queue) = self.notif_queue.try_lock() {
            queue.expire(self.start.elapsed().as_millis() as u64);
            // One invalidation per iteration covers every mutation path
            // (post, dismissal, expiry, do-not-disturb): history readers
            // such as the shell's Control Center re-query (ADR-0297).
            let revision = queue.revision();
            if self.published_notifications_revision != Some(revision) {
                self.published_notifications_revision = Some(revision);
                if let Some(n) = queue.recent().last()
                    && self.feedback.observe_post(n.id)
                    && !queue.do_not_disturb()
                {
                    posted = self
                        .start
                        .checked_add(std::time::Duration::from_millis(n.at_ms));
                }
                if let Some(ipc) = self.ipc.as_ref() {
                    ipc.broadcast(tessera_protocol::Event::NotificationsChanged { revision });
                }
            }
        }

        self.refresh_feedback();
        if let Some(issued) = posted {
            self.feedback_event(super::feedback::Event::NotificationPosted, issued);
        }

        Ok(Some(IterationWork {
            events,
            text,
            gestures,
            pending_synthetic_input,
        }))
    }

    /// Night light: pace a 1 Hz evaluation of the configured schedule and
    /// fade the CRTC gamma ramp toward the target temperature. This is
    /// KMS-level channel gain — the render pipeline is untouched.
    pub(super) fn evaluate_night_light(&mut self) {
        use tessera_desktop::night_light as nl;
        if self.probes.night_light_last_eval.elapsed() < std::time::Duration::from_secs(1) {
            return;
        }
        self.probes.night_light_last_eval = std::time::Instant::now();
        let config = self
            .config
            .as_ref()
            .map(|c| c.night_light.clone())
            .unwrap_or_default();
        let scheduled = match (&config.start, &config.end) {
            (Some(start), Some(end)) => {
                match (
                    nl::ClockTime::from_hhmm(start),
                    nl::ClockTime::from_hhmm(end),
                ) {
                    (Some(start), Some(end)) => nl::schedule_active(start, end, local_clock_now()),
                    _ => false,
                }
            }
            // No schedule: the enable switch alone decides.
            _ => true,
        };
        let target = (config.enable && scheduled).then_some(config.temperature as f32);
        let fade_seconds = config.fade_seconds.max(1) as f32;
        let step = ((nl::NEUTRAL_KELVIN - config.temperature as f32).abs() / fade_seconds).max(1.0);
        if let Some(gains) = self.probes.night_light.step(target, step) {
            self.host
                .set_gamma_gains(self.probes.night_light.active.then_some(gains));
        }
    }
}

fn app_scan_due(
    now: std::time::Instant,
    next_scan: std::time::Instant,
    session_locked: bool,
) -> bool {
    !session_locked && now >= next_scan
}

/// User-initiated screenshots may update the clipboard and play a save cue.
/// IPC and internal captures remain side-effect-free across the Interaction Domain boundary.
pub(super) fn is_interactive_screenshot(origin: &tessera_protocol::Origin) -> bool {
    matches!(
        origin,
        tessera_protocol::Origin::Chrome | tessera_protocol::Origin::Keybinding
    )
}

/// Local wall-clock time for the night-light schedule.
fn local_clock_now() -> tessera_desktop::night_light::ClockTime {
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        tessera_desktop::night_light::ClockTime {
            minutes: (tm.tm_hour as u32) * 60 + tm.tm_min as u32,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn periodic_app_scan_is_suppressed_while_locked() {
        let now = std::time::Instant::now();
        let due = now - APP_RESCAN_INTERVAL;
        assert!(app_scan_due(now, due, false));
        assert!(!app_scan_due(now, due, true));
        assert!(!app_scan_due(now, now + APP_RESCAN_INTERVAL, false));
    }
}
