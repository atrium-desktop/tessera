use super::*;

impl CompositorRuntime<'_> {
    pub(super) fn drain_actor_actions(&mut self, cleanup_drained: bool) {
        let (disconnects_drained, discards_drained) = (cleanup_drained, cleanup_drained);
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
    }

    pub(super) fn drain_system_control_requests(&mut self) {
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
                    self.config.as_ref().map(|c| &c.cast.video),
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
    }

    pub(super) fn drain_ipc_commands_and_transactions(
        &mut self,
    ) -> Vec<(tessera_protocol::Command, u64, tessera_protocol::Origin)> {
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
                    self.config.as_ref().map(|c| &c.cast.video),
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
            // The vista lives in the shell; toggling it is a presentation
            // change, not a server mutation, but it still passes the journal.
            if matches!(cmd, tessera_protocol::Command::ToggleVista) {
                shell_client::toggle_vista(&mut self.shell, self.server);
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
        pending_synthetic_input
    }
}
