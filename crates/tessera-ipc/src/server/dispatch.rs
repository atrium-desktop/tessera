use super::*;

mod authority;
mod capture_stream;
mod commands;
mod entry;
mod handshake;
mod interaction;
mod queries;

pub(super) const MIN_LEASE_MS: u64 = 1_000;
pub(super) const MAX_LEASE_MS: u64 = 86_400_000;

pub(super) struct DispatchCtx<'a, H: Handler> {
    pub(super) tx: &'a SyncSender<Outbound>,
    pub(super) handler: &'a H,
    pub(super) subs: &'a Mutex<HashMap<SubId, SubscriptionLane>>,
    pub(super) journal_subs: &'a Mutex<HashMap<SubId, SubscriptionLane>>,
    pub(super) streams: &'a Mutex<HashMap<u64, StreamLane>>,
    pub(super) next_sub: &'a AtomicU64,
    pub(super) shutdown: &'a Arc<UnixStream>,
    pub(super) conn_id: u64,
    pub(super) peer_pid: u32,
    pub(super) granted: ConnectionCapabilities,
    pub(super) scope_name: Option<String>,
    pub(super) active_lease: Option<(LeaseGrant, std::time::Instant)>,
    pub(super) lease_deadline_shared: Arc<Mutex<std::time::Instant>>,
    pub(super) principal: Option<tessera_authority::authority::ActorPrincipal>,
    pub(super) live_scope: LiveScopeBinding,
    pub(super) session: tessera_authority::authority::ActorSessionSnapshot,
    pub(super) client_version: u32,
    pub(super) negotiated_version: u32,
    pub(super) sub_id: Option<SubId>,
    pub(super) journal_sub_id: Option<SubId>,
    pub(super) idle_inhibited: bool,
}

impl<H: Handler> DispatchCtx<'_, H> {
    pub(super) fn authorize(&self, decision: AuthorizationDecision) -> bool {
        match decision {
            AuthorizationDecision::Permit => true,
            AuthorizationDecision::Ask(op) => {
                grant_authorize(self.handler, self.conn_id, self.principal.as_deref(), op)
                    .unwrap_or(false)
            }
            AuthorizationDecision::Deny => false,
        }
    }
}

pub(super) enum DispatchFlow {
    Respond(Response),
    Sent,
    Close,
}

impl From<Response> for DispatchFlow {
    fn from(resp: Response) -> Self {
        Self::Respond(resp)
    }
}

pub(super) struct RequestCtx<'a> {
    pub(super) lease_alive: bool,
    pub(super) policy_scope: Option<Scope>,
    pub(super) can_read_policy: bool,
    pub(super) can_write_policy: bool,
    pub(super) stream_start_table: &'a mut Option<StreamSlotTable>,
}

/// Drive the protocol on the read half. Returns `(coarse_sub_id,
/// journal_sub_id, idle_inhibited)` for cleanup; any may be absent/false.
/// `peer_pid` is the kernel-verified process id of the connection's peer
/// (SO_PEERCRED at accept), used to bind built-in scope claims to process
/// identity (ADR-0128).
pub(super) fn drive_read_loop<H: Handler>(
    read: &mut UnixStream,
    tx: &SyncSender<Outbound>,
    handler: &H,
    subs: &Mutex<HashMap<SubId, SubscriptionLane>>,
    journal_subs: &Mutex<HashMap<SubId, SubscriptionLane>>,
    streams: &Mutex<HashMap<u64, StreamLane>>,
    next_sub: &AtomicU64,
    next_lease: &AtomicU64,
    shutdown: &Arc<UnixStream>,
    wake: &crate::server::RequestWake,
    conn_id: u64,
    peer_pid: u32,
) -> (Option<SubId>, Option<SubId>, bool) {
    let Some(mut ctx) = handshake::perform(
        read,
        tx,
        handler,
        subs,
        journal_subs,
        streams,
        next_sub,
        next_lease,
        shutdown,
        conn_id,
        peer_pid,
    ) else {
        return (None, None, false);
    };

    while let Ok(req) = read_msg::<_, Request>(read) {
        // Signal before dispatch so a state-changing request is observed on the
        // next compositor loop pass, not at the maintenance timeout.
        wake.signal();
        if let Err(message) = ctx.handler.authorize_actor_session(ctx.session.id) {
            let _ = ctx.tx.send(Outbound::Response(Response::Error { message }));
            break;
        }
        let lease_alive = ctx
            .active_lease
            .as_ref()
            .is_some_and(|(_, deadline)| std::time::Instant::now() < *deadline);
        let policy_scope = ctx.live_scope.resolve(ctx.handler);
        let can_read_policy = policy_scope
            .as_ref()
            .is_some_and(|scope| scope.pregrants(ActorCapability::ReadPolicy));
        let can_write_policy = policy_scope
            .as_ref()
            .is_some_and(|scope| scope.pregrants(ActorCapability::WritePolicy));
        let mut stream_start_table: Option<StreamSlotTable> = None;
        let mut state = RequestCtx {
            lease_alive,
            policy_scope,
            can_read_policy,
            can_write_policy,
            stream_start_table: &mut stream_start_table,
        };
        let resp = match dispatch_request(&mut ctx, &mut state, req) {
            DispatchFlow::Respond(resp) => resp,
            DispatchFlow::Sent => continue,
            DispatchFlow::Close => break,
        };
        let outbound = match stream_start_table {
            Some(table) => Outbound::StreamStarted {
                response: resp,
                table,
            },
            None => Outbound::Response(resp),
        };
        if ctx.tx.send(outbound).is_err() {
            break;
        }
    }
    (ctx.sub_id, ctx.journal_sub_id, ctx.idle_inhibited)
}

fn dispatch_request<H: Handler>(
    ctx: &mut DispatchCtx<'_, H>,
    state: &mut RequestCtx<'_>,
    req: Request,
) -> DispatchFlow {
    match req {
        Request::Hello { .. } => DispatchFlow::Respond(Response::Error {
            message: "Hello already exchanged".into(),
        }),
        Request::RequestResourceGrant {
            resource,
            ttl_ms,
            uses,
        } => DispatchFlow::Respond(authority::request_resource_grant(
            ctx, state, resource, ttl_ms, uses,
        )),
        Request::ConsumeResourceGrant { id, resource } => {
            DispatchFlow::Respond(authority::consume_resource_grant(ctx, state, id, resource))
        }
        Request::RevokeResourceGrant { id } => {
            DispatchFlow::Respond(authority::revoke_resource_grant(ctx, id))
        }
        Request::RenameAgentPrincipal {
            principal: id,
            label,
        } => DispatchFlow::Respond(authority::rename_agent_principal(ctx, state, id, label)),
        Request::ForgetAgentPrincipal { principal: id } => {
            DispatchFlow::Respond(authority::forget_agent_principal(ctx, state, id))
        }
        Request::SetAgentCeiling {
            principal: id,
            pregranted,
            gated,
        } => DispatchFlow::Respond(authority::set_agent_ceiling(
            ctx, state, id, pregranted, gated,
        )),
        Request::RegisterAgent {
            label,
            pregranted,
            gated,
        } => DispatchFlow::Respond(authority::register_agent(
            ctx, state, label, pregranted, gated,
        )),
        Request::RevokeAgentGrant { principal: id, op } => {
            DispatchFlow::Respond(authority::revoke_agent_grant(ctx, state, id, op))
        }
        Request::RenewLease { ttl_ms } => {
            DispatchFlow::Respond(authority::renew_lease(ctx, state, ttl_ms))
        }
        Request::GetWindows => DispatchFlow::Respond(queries::get_windows(ctx, false)),
        Request::GetAllWindows => DispatchFlow::Respond(queries::get_windows(ctx, true)),
        Request::GetWorkspaces => DispatchFlow::Respond(queries::get_workspaces(ctx)),
        Request::GetNotifications => DispatchFlow::Respond(queries::get_notifications(ctx)),
        Request::GetOutputs => DispatchFlow::Respond(queries::get_outputs(ctx)),
        Request::EnumerateOutputs => DispatchFlow::Respond(queries::enumerate_outputs(ctx)),
        Request::GetJournal { since, topics } => {
            DispatchFlow::Respond(queries::get_journal(ctx, since, topics))
        }
        Request::GetInteractionDomains => {
            DispatchFlow::Respond(queries::get_interaction_domains(ctx))
        }
        Request::GetAgentPrincipals => {
            DispatchFlow::Respond(queries::get_agent_principals(ctx, state))
        }
        Request::Observe => DispatchFlow::Respond(queries::observe(ctx)),
        Request::GetConnectionState => DispatchFlow::Respond(queries::get_connection_state(ctx)),
        Request::GetAgentGrants { principal: filter } => {
            DispatchFlow::Respond(queries::get_agent_grants(ctx, state, filter))
        }
        Request::GetSettings => DispatchFlow::Respond(queries::get_settings(ctx)),
        Request::GetSystemStatus => DispatchFlow::Respond(queries::get_system_status(ctx)),
        Request::GetFrameStats => DispatchFlow::Respond(queries::get_frame_stats(ctx)),
        Request::Settings {
            expected_revision,
            action,
        } => DispatchFlow::Respond(commands::settings(ctx, state, expected_revision, action)),
        Request::InteractionDomain { action } => {
            DispatchFlow::Respond(commands::interaction_domain(ctx, state, action))
        }
        Request::Do { cmd } => DispatchFlow::Respond(commands::do_cmd(ctx, state, cmd)),
        Request::Transact {
            expected_journal_seq,
            expected_interaction_domain_revision,
            ops,
        } => DispatchFlow::Respond(commands::transact(
            ctx,
            state,
            expected_journal_seq,
            expected_interaction_domain_revision,
            ops,
        )),
        Request::DesktopControl { operation } => commands::desktop_control(ctx, state, operation),
        Request::CreateVirtualOutput { spec } => {
            DispatchFlow::Respond(commands::create_virtual_output(ctx, state, spec))
        }
        Request::ResizeVirtualOutput {
            connector,
            mode,
            scale,
            logical_origin,
        } => DispatchFlow::Respond(commands::resize_virtual_output(
            ctx,
            state,
            connector,
            mode,
            scale,
            logical_origin,
        )),
        Request::DestroyVirtualOutput { connector } => {
            DispatchFlow::Respond(commands::destroy_virtual_output(ctx, state, connector))
        }
        Request::SetIdleInhibit { inhibit } => commands::set_idle_inhibit(ctx, state, inhibit),
        Request::SimulateUserActivity => {
            DispatchFlow::Respond(commands::simulate_user_activity(ctx, state))
        }
        Request::SetWallpaper { path } => {
            DispatchFlow::Respond(commands::set_wallpaper(ctx, state, path))
        }
        Request::FlightRecorderStart {
            facets,
            duration_ms,
            trigger,
        } => DispatchFlow::Respond(capture_stream::flight_recorder_start(
            ctx,
            facets,
            duration_ms,
            trigger,
        )),
        Request::FlightRecorderSnapshot {
            lease_id,
            stop,
            metadata_only,
        } => DispatchFlow::Respond(capture_stream::flight_recorder_snapshot(
            ctx,
            lease_id,
            stop,
            metadata_only,
        )),
        Request::FlightRecorderStop { lease_id } => {
            DispatchFlow::Respond(capture_stream::flight_recorder_stop(ctx, lease_id))
        }
        Request::Subscribe => DispatchFlow::Respond(capture_stream::subscribe(ctx)),
        Request::SubscribeJournal { topics } => {
            DispatchFlow::Respond(capture_stream::subscribe_journal(ctx, topics))
        }
        Request::PublishEvent {
            topic,
            source,
            kind,
            correlation_id,
            detail,
        } => DispatchFlow::Respond(capture_stream::publish_event(
            ctx,
            state,
            topic,
            source,
            kind,
            correlation_id,
            detail,
        )),
        Request::CaptureOutput { region } => capture_stream::capture_output(ctx, state, region),
        Request::CaptureInteractionDomain {
            interaction_domain,
            region,
        } => capture_stream::capture_interaction_domain(ctx, state, interaction_domain, region),
        Request::CaptureWindow { window } => capture_stream::capture_window(ctx, state, window),
        Request::StreamOutputStart {
            max_fps,
            target,
            dmabuf,
            cursor,
        } => DispatchFlow::Respond(capture_stream::stream_output_start(
            ctx, state, max_fps, target, dmabuf, cursor,
        )),
        Request::StreamOutputPace { stream_id, max_fps } => DispatchFlow::Respond(
            capture_stream::stream_output_pace(ctx, state, stream_id, max_fps),
        ),
        Request::StreamBufferRelease { stream_id, slot } => {
            DispatchFlow::Respond(capture_stream::stream_buffer_release(ctx, stream_id, slot))
        }
        Request::StreamOutputStop { stream_id } => {
            DispatchFlow::Respond(capture_stream::stream_output_stop(ctx, stream_id))
        }
        Request::StreamOutputRenegotiate {
            stream_id,
            max_fps,
            dmabuf,
        } => DispatchFlow::Respond(capture_stream::stream_output_renegotiate(
            ctx, state, stream_id, max_fps, dmabuf,
        )),
        Request::ObserveInteractionDomain { interaction_domain } => {
            interaction::observe_interaction_domain(ctx, interaction_domain)
        }
        Request::ActInInteractionDomain { intent } => {
            DispatchFlow::Respond(interaction::act_in_interaction_domain(ctx, state, intent))
        }
        Request::LookupActorAction {
            interaction_domain,
            key,
        } => DispatchFlow::Respond(interaction::lookup_actor_action(
            ctx,
            interaction_domain,
            key,
        )),
        Request::WaitForInteractionDomainChange {
            interaction_domain,
            after_cursor,
            predicate,
            timeout_ms,
        } => interaction::wait_for_interaction_domain_change(
            ctx,
            interaction_domain,
            after_cursor,
            predicate,
            timeout_ms,
        ),
        Request::PickTarget { kind } => {
            DispatchFlow::Respond(interaction::pick_target(ctx, state, kind))
        }
        Request::PickApp {
            choices,
            subject,
            last_choice,
        } => DispatchFlow::Respond(interaction::pick_app(
            ctx,
            state,
            choices,
            subject,
            last_choice,
        )),
        Request::PromptSecret {
            resource_grant,
            title,
            reason,
        } => DispatchFlow::Respond(interaction::prompt_secret(
            ctx,
            state,
            resource_grant,
            title,
            reason,
        )),
        Request::PickConfirm {
            title,
            body,
            accept_label,
            remember_label,
        } => DispatchFlow::Respond(interaction::pick_confirm(
            ctx,
            state,
            title,
            body,
            accept_label,
            remember_label,
        )),
        Request::ListEntries => DispatchFlow::Respond(entry::list_entries(ctx, state)),
        Request::GetDesktopContext => DispatchFlow::Respond(entry::get_desktop_context(ctx)),
        Request::InvokeEntry {
            id,
            params,
            expected_settings_revision,
        } => DispatchFlow::Respond(entry::invoke_entry(
            ctx,
            state,
            id,
            params,
            expected_settings_revision,
        )),
    }
}
