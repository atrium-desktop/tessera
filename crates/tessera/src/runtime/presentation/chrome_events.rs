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

    /// Drain all compositor-owned shell chrome events emitted during
    /// `prepare_frame`.
    ///
    /// Called on every presentation path (including `render_output_targets`
    /// and fast paths) so overview picks, hot-zone summons, interaction-domain
    /// intents, and portal answers are never dropped when the union render path
    /// is bypassed.
    pub(in crate::runtime) fn drain_shell_chrome_events(&mut self) {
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
    }
}

pub(super) struct ShellChromeDrainParts<'a> {
    pub(super) shell: &'a mut tessera_shell::Shell,
    pub(super) server: &'a mut tessera_wayland::Server,
    pub(super) start: std::time::Instant,
    pub(super) notif_queue:
        &'a std::sync::Arc<std::sync::Mutex<tessera_desktop::notify::NotificationQueue>>,
    pub(super) quit_requested: &'a mut bool,
    pub(super) ipc: &'a Option<tessera_ipc::Server>,
    pub(super) journal: &'a std::sync::Arc<
        std::sync::Mutex<tessera_audit::AuditLog<tessera_audit::journal::Entry>>,
    >,
    pub(super) live: &'a std::sync::Arc<LiveState>,
    pub(super) pending_app_pick: &'a mut Option<PendingAppPick>,
    pub(super) pending_secret_prompt: &'a mut Option<PendingSecretPrompt>,
    pub(super) desktop: &'a mut DesktopRuntime,
    pub(super) pending_confirm_pick: &'a mut Option<PendingConfirmPick>,
    pub(super) pending_capability_pick: &'a mut Option<PendingCapabilityPick>,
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
    let answer = parts.shell.take_confirm_pick_answered().or_else(|| {
        (!parts.shell.confirm_pick_active())
            .then_some(tessera_shell::component::ConfirmAnswer::Cancelled)
    });
    if let Some(answer) = answer
        && let Some(pick) = parts.pending_confirm_pick.take()
        && let Some(action) = pick.resolve(answer, parts.desktop.advance_consent_epoch())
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
            origin,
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
                    if let Some(pending) =
                        parts.pending_interaction_domain_capture.take_if(|pending| {
                            invalidated.contains(&pending.context.interaction_domain)
                        })
                    {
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
    // Flexible Hot Zone activation.
    while let Some((place, target)) = parts.shell.take_hot_zone_summon() {
        use tessera_desktop::hot_zone::HotZoneTarget;
        match target {
            HotZoneTarget::Dock => {
                if let Some(edge) = place.dock_edge() {
                    parts
                        .server
                        .send_shell_command(&tessera_wayland::ShellCommand::SummonDock(
                            shell_client::dock_hot_zone_slot(edge),
                        ));
                }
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
}
