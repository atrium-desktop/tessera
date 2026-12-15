use super::*;

impl CompositorRuntime<'_> {
    /// Keep the backdrop executor and the shell's material in agreement
    /// (ADR-0253, [INV-MAT-05]).
    ///
    /// A material that does not sample the backdrop holds no filter and no
    /// capture target. A backdrop that failed demotes the shell to the
    /// translucent material, the most expensive one that needs no capture,
    /// rather than leaving glass-tuned bodies over an unblurred desktop.
    /// Runs before the shell builds its frame, so the demotion is drawn on
    /// the frame after the failure, and re-applies after a configuration
    /// reload asks for glass again.
    pub(in crate::runtime) fn enforce_backdrop_capability(&mut self) {
        let design = self.shell.design();
        if !design.material.samples_backdrop() {
            self.backdrop.release();
            self.freeze_backdrop.release();
            return;
        }
        if !self.backdrop.available() {
            let scheme = design.scheme;
            let contrast = design.contrast;
            log::warn!(
                "appearance: material {} drawn as translucent (backdrop unavailable)",
                design.material.as_str()
            );
            self.backdrop.release();
            self.shell.set_appearance(
                scheme,
                tessera_desktop::settings::Material::Translucent,
                contrast,
            );
            // Settings explains it the way it explains every other ceiling.
            if let Some(resolution) = self.shell.material_resolution() {
                self.shell
                    .set_material_resolution(tessera_desktop::settings::ResolvedMaterial {
                        effective: tessera_desktop::settings::Material::Translucent,
                        limited_by: Some(
                            tessera_desktop::settings::MaterialCeilingReason::Renderer,
                        ),
                        ..resolution
                    });
                self.publish_settings();
            }
        }
    }

    /// Drain all shell chrome events emitted during `prepare_frame`.
    ///
    /// Called on every presentation path (including `render_output_targets`
    /// and fast paths) so Dock/Pivot launches, pin edits, window actions, and
    /// portal answers are never dropped when the union render path is bypassed.
    pub(in crate::runtime) fn drain_shell_chrome_events(&mut self) {
        drain_shell_chrome_events_parts(ShellChromeDrainParts {
            shell: &mut self.shell,
            server: self.server,
            host: self.host,
            start: self.start,
            notif_queue: &self.notif_queue,
            quit_requested: &mut self.quit_requested,
            ipc: &self.ipc,
            journal: &self.journal,
            live: &self.live,
            screenshot_freeze: &mut self.capture.screenshot_freeze,
            input_acc: &mut self.input_acc,
            pending_app_pick: &mut self.prompts.pending_app_pick,
            pending_secret_prompt: &mut self.prompts.pending_secret_prompt,
            pending_confirm_pick: &mut self.prompts.pending_confirm_pick,
            pending_system_action: &mut self.prompts.pending_system_action,
            pending_capability_pick: &mut self.prompts.pending_capability_pick,
            system_confirm_requests: &mut self.prompts.system_confirm_requests,
            system_status: &mut self.probes.system_status,
            ipc_idle_inhibits: &mut self.ipc_idle_inhibits,
            idle_process: &mut self.idle_process,
            network: &self.probes.network,
            bluetooth: &self.probes.bluetooth,
            casting: &self.probes.casting,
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
    }
}

pub(super) struct ShellChromeDrainParts<'a> {
    pub(super) shell: &'a mut tessera_shell::Shell,
    pub(super) server: &'a mut tessera_wayland::Server,
    pub(super) host: &'a mut Host,
    pub(super) start: std::time::Instant,
    pub(super) notif_queue:
        &'a std::sync::Arc<std::sync::Mutex<tessera_desktop::notify::NotificationQueue>>,
    pub(super) quit_requested: &'a mut bool,
    pub(super) ipc: &'a Option<tessera_ipc::Server>,
    pub(super) journal: &'a std::sync::Arc<
        std::sync::Mutex<tessera_audit::AuditLog<tessera_audit::journal::Entry>>,
    >,
    pub(super) live: &'a std::sync::Arc<LiveState>,
    pub(super) screenshot_freeze: &'a mut ScreenshotFreeze,
    pub(super) input_acc: &'a mut InputAccumulator,
    pub(super) pending_app_pick: &'a mut Option<PendingAppPick>,
    pub(super) pending_secret_prompt: &'a mut Option<PendingSecretPrompt>,
    pub(super) pending_confirm_pick: &'a mut Option<PendingConfirmPick>,
    pub(super) pending_system_action: &'a mut Option<tessera_desktop::system::SystemAction>,
    pub(super) pending_capability_pick: &'a mut Option<PendingCapabilityPick>,
    pub(super) system_confirm_requests: &'a mut Vec<tessera_desktop::system::SystemAction>,
    pub(super) system_status: &'a mut tessera_shell::component::SystemStatus,
    pub(super) ipc_idle_inhibits: &'a mut IdleInhibits,
    pub(super) idle_process: &'a mut session::IdleProcess,
    pub(super) network: &'a crate::network::NetworkHandle,
    pub(super) bluetooth: &'a crate::bluetooth::BluetoothHandle,
    pub(super) casting: &'a crate::casting::CastHandle,
    pub(super) host_actions: &'a mut HostActions,
    pub(super) status_refresh_tx: &'a std::sync::mpsc::SyncSender<()>,
    pub(super) damage: &'a mut DamageTracking,
    pub(super) automatically_paused_interaction_domains: &'a mut std::collections::BTreeSet<
        tessera_authority::interaction_domain::InteractionDomainId,
    >,
    pub(super) capture_worker: &'a CaptureWorker,
    pub(super) pending_interaction_domain_capture: &'a mut Option<PendingInteractionDomainCapture>,
    pub(super) interaction_domain_render_targets: &'a mut std::collections::BTreeMap<
        tessera_authority::interaction_domain::InteractionDomainId,
        InteractionDomainRenderTarget,
    >,
    pub(super) interaction_domain_processes: &'a mut InteractionDomainProcesses,
    pub(super) last_interaction_domain_revision: &'a mut Option<u64>,
    pub(super) observations: &'a mut tessera_authority::authority::ObservationLeaseRegistry,
}

pub(super) fn drain_shell_chrome_events_parts(parts: ShellChromeDrainParts<'_>) {
    // App-pick delivery (the AppChooser portal's compositor side).
    if let Some(id) = parts.shell.take_app_pick_confirmed()
        && let Some(pick) = parts.pending_app_pick.take()
    {
        let _ = pick
            .reply
            .send(Ok(tessera_protocol::AppPickResult::App { id }));
    }
    if parts.shell.take_app_pick_cancelled()
        && let Some(pick) = parts.pending_app_pick.take()
    {
        let _ = pick
            .reply
            .send(Ok(tessera_protocol::AppPickResult::Cancelled));
    }
    if parts.pending_app_pick.is_some()
        && !parts.shell.app_pick_active()
        && let Some(pick) = parts.pending_app_pick.take()
    {
        let _ = pick
            .reply
            .send(Ok(tessera_protocol::AppPickResult::Cancelled));
    }
    // Secret-prompt delivery (the vault password unlock's compositor side).
    if let Some(value) = parts.shell.take_secret_prompt_confirmed()
        && let Some(pick) = parts.pending_secret_prompt.take()
    {
        let _ = pick
            .reply
            .send(Ok(tessera_protocol::SecretPromptResult::Secret { value }));
    }
    if parts.shell.take_secret_prompt_cancelled()
        && let Some(pick) = parts.pending_secret_prompt.take()
    {
        let _ = pick
            .reply
            .send(Ok(tessera_protocol::SecretPromptResult::Cancelled));
    }
    if parts.pending_secret_prompt.is_some()
        && !parts.shell.secret_prompt_active()
        && let Some(pick) = parts.pending_secret_prompt.take()
    {
        let _ = pick
            .reply
            .send(Ok(tessera_protocol::SecretPromptResult::Cancelled));
    }
    // Confirmation delivery (portal consent dialogs and ADR-0088 runtime grants).
    let confirm_answer = parts.shell.take_confirm_pick_answered();
    if let Some(answer) = confirm_answer
        && let Some(pick) = parts.pending_confirm_pick.take()
    {
        let _ = pick.reply.send(Ok(answer));
    }
    if parts.pending_confirm_pick.is_some()
        && !parts.shell.confirm_pick_active()
        && let Some(pick) = parts.pending_confirm_pick.take()
    {
        let _ = pick
            .reply
            .send(Ok(tessera_shell::component::ConfirmAnswer::Cancelled));
    }
    // Destructive system actions parked behind the same consent chrome.
    if let Some(answer) = confirm_answer
        && let Some(action) = parts.pending_system_action.take()
        && matches!(
            answer,
            tessera_shell::component::ConfirmAnswer::Confirmed
                | tessera_shell::component::ConfirmAnswer::AllowOnce
        )
        && parts
            .host_actions
            .enqueue(HostActionRequest {
                action,
                origin: None,
                reply: None,
                show_osd: false,
            })
            .is_some()
    {
        log::warn!("system control: host action queue is full");
    }
    if parts.pending_system_action.is_some() && !parts.shell.confirm_pick_active() {
        *parts.pending_system_action = None;
    }
    // Capability-checklist delivery (ADR-0088 agent pairing).
    if let Some(result) = parts.shell.take_capability_pick_answered()
        && let Some(pick) = parts.pending_capability_pick.take()
    {
        let _ = pick.reply.send(Ok(result));
    }
    if parts.pending_capability_pick.is_some()
        && !parts.shell.capability_pick_active()
        && let Some(pick) = parts.pending_capability_pick.take()
    {
        let _ = pick
            .reply
            .send(Ok(tessera_shell::component::CapabilityPickResult {
                approved: None,
            }));
    }
    // Drain chrome interactions and forward through the apply
    // chokepoint (ADR-0033) so the journal records them.
    let ts = parts.start.elapsed().as_millis() as u64;
    let origin = tessera_protocol::Origin::Chrome;
    if let Some(id) = parts.shell.take_window_switcher_pick() {
        parts.server.cancel_window_switcher();
        parts.shell.finish_window_switcher();
        apply_chrome_window_command(
            parts.server,
            parts.notif_queue,
            parts.quit_requested,
            tessera_protocol::Command::Focus { id, reveal: true },
            parts.ipc,
            parts.journal,
            ts,
        );
    }
    if parts.shell.take_window_switcher_cancel() {
        parts.server.cancel_window_switcher();
        parts.shell.finish_window_switcher();
    }
    if let Some(id) = parts.shell.take_clicked_window() {
        apply_chrome_window_command(
            parts.server,
            parts.notif_queue,
            parts.quit_requested,
            tessera_protocol::Command::Focus { id, reveal: true },
            parts.ipc,
            parts.journal,
            ts,
        );
    }
    // Overview intents (M9): a thumbnail pick focuses its window;
    // a rail tile switches workspace while the overview stays open.
    if let Some(id) = parts.shell.take_overview_pick() {
        apply_chrome_window_command(
            parts.server,
            parts.notif_queue,
            parts.quit_requested,
            tessera_protocol::Command::Focus { id, reveal: true },
            parts.ipc,
            parts.journal,
            ts,
        );
    }
    if let Some(id) = parts.shell.take_overview_switch() {
        let cmd = tessera_protocol::Command::SwitchWorkspaceTo { id };
        apply_command_and_journal(
            parts.server,
            parts.notif_queue,
            parts.quit_requested,
            cmd,
            parts.ipc,
            parts.journal,
            ts,
            origin.clone(),
        );
    }
    for action in parts.shell.take_window_actions() {
        let cmd = match action {
            tessera_shell::component::WindowAction::Focus(id) => {
                tessera_protocol::Command::Focus { id, reveal: true }
            }
            tessera_shell::component::WindowAction::Minimize(id) => {
                tessera_protocol::Command::Minimize { id }
            }
            tessera_shell::component::WindowAction::SetMaximized(id, maximized) => {
                tessera_protocol::Command::SetMaximized { id, maximized }
            }
            tessera_shell::component::WindowAction::SetAlwaysOnTop(id, on_top) => {
                tessera_protocol::Command::SetAlwaysOnTop { id, on_top }
            }
            tessera_shell::component::WindowAction::Close(id) => {
                tessera_protocol::Command::Close { id }
            }
        };
        apply_chrome_window_command(
            parts.server,
            parts.notif_queue,
            parts.quit_requested,
            cmd,
            parts.ipc,
            parts.journal,
            ts,
        );
    }
    // Mirror-guard drags move a read-only mirror's presentation
    // position. Like a title-bar move grab this is a
    // chrome-owned gesture, not a journaled command.
    if let Some(mirror_move) = parts.shell.take_mirror_move() {
        parts
            .server
            .start_mirror_move(mirror_move.window, mirror_move.cursor);
    }
    if let Some(id) = parts.shell.take_switch_workspace() {
        let cmd = tessera_protocol::Command::SwitchWorkspaceTo { id };
        apply_command_and_journal(
            parts.server,
            parts.notif_queue,
            parts.quit_requested,
            cmd,
            parts.ipc,
            parts.journal,
            ts,
            origin.clone(),
        );
    }
    for id in parts.shell.take_dismissed_notifications() {
        let cmd = tessera_protocol::Command::DismissNotification { id };
        apply_command_and_journal(
            parts.server,
            parts.notif_queue,
            parts.quit_requested,
            cmd,
            parts.ipc,
            parts.journal,
            ts,
            origin.clone(),
        );
    }
    if let Some(app) = parts.shell.take_open_builtin() {
        // The selector opens through the freeze session so the
        // trigger frame (chrome included) is snapshotted first.
        if app == tessera_desktop::app::BuiltInApplication::ScreenshotSelector {
            let cursor = CompositorRuntime::capture_cursor_state_parts(
                parts.input_acc.cursor,
                parts.input_acc.display_size,
                parts.server,
                parts.shell,
            );
            parts.screenshot_freeze.request_open(Some(cursor));
        } else {
            parts.shell.open_builtin(app);
        }
    }
    for intent in parts.shell.take_interaction_domain_intents() {
        let action = interaction_domain_intent_to_action(intent);
        let before_revision = parts.server.interaction_domain_revision();
        let result = apply_interaction_domain_action(parts.server, None, action.clone());
        match &result {
            Ok(_) => {
                // ADR-0299: Invalidate all outstanding Actor observations on any
                // chrome-initiated Interaction Domain authority change.
                parts.observations.discard_all();
                for interaction_domain in interaction_domains_explicitly_stopped(&action) {
                    parts
                        .automatically_paused_interaction_domains
                        .remove(&interaction_domain);
                }
                let invalidated = interaction_domain_action_invalidates_capture(&action);
                if !invalidated.is_empty() {
                    parts.capture_worker.invalidate_security_context();
                    if parts
                        .pending_interaction_domain_capture
                        .as_ref()
                        .is_some_and(|pending| {
                            invalidated.contains(&pending.context.interaction_domain)
                        })
                    {
                        let pending = parts
                            .pending_interaction_domain_capture
                            .take()
                            .expect("capture invalidation predicate checked");
                        refuse_capture_target(
                            parts.capture_worker,
                            CaptureTarget::InteractionDomainReply {
                                context: pending.context,
                                reply: pending.reply,
                            },
                            "Interaction Domain authority changed before capture completed".into(),
                            parts.journal,
                            parts.ipc,
                        );
                    }
                }
                if let tessera_protocol::InteractionDomainAction::Revoke {
                    interaction_domain,
                    ..
                } = &action
                {
                    parts
                        .interaction_domain_render_targets
                        .remove(interaction_domain);
                }
                parts
                    .interaction_domain_processes
                    .apply_committed_action(&action);
                let snapshot = parts.server.interaction_domain_snapshot();
                *parts.last_interaction_domain_revision = Some(snapshot.revision);
                parts.live.set_interaction_domains(snapshot.clone());
                parts.shell.set_interaction_domains(snapshot.clone());
                if let Some(ipc) = parts.ipc {
                    ipc.broadcast(tessera_protocol::Event::InteractionDomainsChanged {
                        revision: snapshot.revision,
                    });
                }
            }
            Err(error) => {
                log::warn!("Interaction Domain action from shell refused: {error}");
                let notification = parts
                    .notif_queue
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(
                        "Interaction Domain",
                        error.clone(),
                        Some("tessera".into()),
                        ts,
                    );
                if let Some(ipc) = parts.ipc {
                    ipc.broadcast(tessera_protocol::Event::Notified { notification });
                }
            }
        }
        let after_revision = parts.server.interaction_domain_revision();
        let effect = match result {
            Ok(_) => tessera_protocol::Effect::Applied,
            Err(reason) => tessera_protocol::Effect::Refused { reason },
        };
        journal_mutation_effect_and_broadcast(
            parts.journal,
            parts.ipc,
            ts,
            tessera_protocol::Origin::Chrome,
            tessera_protocol::JournalMutation::InteractionDomain {
                action,
                before_revision,
                after_revision,
            },
            effect,
        );
    }
    let system_actions = parts.shell.take_system_actions();
    if !system_actions.is_empty() {
        let mut applied = false;
        for action in system_actions {
            // The reading describes the request that succeeds, so it
            // needs the action after the call that consumes it.
            let applied_action = action.clone();
            // Destructive lifecycle transitions route through the
            // system-level confirmation first: the same consent
            // chrome the portal flows use, so a stray click on the
            // panel's power knob never powers the machine off.
            // The consent chrome opens in the iteration loop right
            // after this frame (the gfx frame's borrow below
            // forbids the `&mut parts` call here).
            if matches!(
                action,
                tessera_desktop::system::SystemAction::PowerOff
                    | tessera_desktop::system::SystemAction::Reboot
                    | tessera_desktop::system::SystemAction::Suspend
            ) && parts.pending_system_action.is_none()
            {
                parts.system_confirm_requests.push(action);
                continue;
            }
            let command = tessera_protocol::Command::System {
                action: action.clone(),
            };
            if action_uses_host_service(&action) {
                if parts
                    .host_actions
                    .enqueue(HostActionRequest {
                        action,
                        origin: Some(origin.clone()),
                        reply: None,
                        show_osd: true,
                    })
                    .is_some()
                {
                    journal_effect_and_broadcast(
                        parts.journal,
                        parts.ipc,
                        ts,
                        origin.clone(),
                        command,
                        tessera_protocol::Effect::Refused {
                            reason: "host action queue is full".into(),
                        },
                    );
                }
                continue;
            }
            let effect = match apply_system_action(
                parts.server,
                parts.host,
                parts.notif_queue,
                parts.system_status,
                parts.ipc_idle_inhibits,
                parts.idle_process,
                parts.network,
                parts.bluetooth,
                parts.casting,
                action,
            ) {
                Ok(()) => {
                    applied = true;
                    // A reading acknowledges a completed action, so
                    // it is raised against the value the machine
                    // reached rather than the one it was asked for.
                    if let Some(params) = super::system::osd_for_action(
                        &applied_action,
                        parts.system_status,
                        parts.shell.localizer(),
                    ) {
                        parts
                            .server
                            .send_shell_command(&tessera_wayland::ShellCommand::ShowOsd(params));
                    }
                    tessera_protocol::Effect::Applied
                }
                Err(reason) => {
                    log::warn!("system control: {reason}");
                    tessera_protocol::Effect::Refused { reason }
                }
            };
            journal_effect_and_broadcast(
                parts.journal,
                parts.ipc,
                ts,
                origin.clone(),
                command,
                effect,
            );
        }
        if applied {
            publish_system_status_parts(parts.system_status, parts.shell, parts.live, parts.ipc);
            // Reconcile the optimistic hardware state out of
            // cycle: `apply_system_action` already published
            // optimistic values, and the poller thread
            // re-probes the host right away so the main loop never
            // blocks on a subprocess.
            let _ = parts.status_refresh_tx.try_send(());
        }
    }
    if parts.shell.has_settings_actions() {
        signal_completion(&parts.capture_worker.wake_handle());
    }
    // The Control Center's Lock now row: lock immediately through
    // the same idle-process path as the Super+L binding.
    if parts.shell.take_lock() {
        parts.idle_process.lock_now();
    }
    // Adaptive Hot Zone activation (ADR-0254).
    if let Some((slot, target)) = parts.shell.take_hot_zone_summon() {
        use tessera_desktop::hot_zone::HotZoneTarget;
        match target {
            HotZoneTarget::Dock => {
                parts
                    .server
                    .send_shell_command(&tessera_wayland::ShellCommand::SummonDock(
                        shell_client::hot_zone_slot(slot),
                    ));
            }
            HotZoneTarget::GlanceHud => {
                parts
                    .server
                    .send_shell_command(&tessera_wayland::ShellCommand::Present {
                        surface: tessera_wayland::ShellSurface::Glance,
                        mode: tessera_wayland::ShellPresentMode::Toggle,
                    });
                let _ = parts.status_refresh_tx.try_send(());
            }
            HotZoneTarget::Overview => shell_client::toggle_overview(parts.shell, parts.server),
            HotZoneTarget::ControlCenter => {
                shell_client::present_shell_surface(
                    parts.shell,
                    parts.server,
                    tessera_wayland::ShellSurface::ControlCenter,
                    tessera_wayland::ShellPresentMode::Open,
                );
                let _ = parts.status_refresh_tx.try_send(());
            }
            HotZoneTarget::Notifications => shell_client::present_shell_surface(
                parts.shell,
                parts.server,
                tessera_wayland::ShellSurface::Notifications,
                tessera_wayland::ShellPresentMode::Open,
            ),
            HotZoneTarget::Pivot => shell_client::present_shell_surface(
                parts.shell,
                parts.server,
                tessera_wayland::ShellSurface::Pivot,
                tessera_wayland::ShellPresentMode::Toggle,
            ),
            HotZoneTarget::ShowDesktop => {
                let mut changed = false;
                if parts.shell.overview_active() {
                    parts.shell.toggle_overview();
                    changed = true;
                }
                shell_client::close_sheets(parts.server);
                if parts.server.toggle_show_desktop() {
                    changed = true;
                }
                if changed {
                    parts.damage.mark_chrome_dirty();
                }
            }
        }
    }
    // The dock's Pivot tile was clicked: toggle Pivot.
    if parts.shell.take_toggle_pivot() {
        shell_client::present_shell_surface(
            parts.shell,
            parts.server,
            tessera_wayland::ShellSurface::Pivot,
            tessera_wayland::ShellPresentMode::Toggle,
        );
    }
    if parts.shell.take_toggle_overview() {
        shell_client::toggle_overview(parts.shell, parts.server);
    }
    // Launch the application the launcher's clicked row asked for.
    // The child is detached (setsid) and inherits the Wayland/XDG
    // environment, so it connects back to this compositor and
    // survives it exiting. See tessera-launch / ADR-0022.
    if let Some(entry) = parts.shell.take_spawn() {
        let opts = tessera_launch_services::LaunchOpts {
            wayland_display: Some(parts.server.socket().to_owned()),
            ..Default::default()
        };
        match tessera_launch_services::launch(&entry, &opts) {
            Ok(report) => {
                log::info!("launcher: spawned {} (pid {})", entry.id, report.pid)
            }
            Err(e) => log::warn!("launcher: failed to spawn {}: {e}", entry.id),
        }
    }
}
