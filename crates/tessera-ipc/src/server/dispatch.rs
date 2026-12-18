use super::*;

/// The compositor-owned built-in scope names (ADR-0090). Claims of
/// these scopes are bound to kernel-verified peer process identity
/// (ADR-0128) before they may resolve.
fn is_builtin_scope_name(name: &str) -> bool {
    matches!(
        name,
        LOCAL_AGENT_ADMIN_SCOPE
            | LOCAL_OWNER_ADMIN_SCOPE
            | LOCAL_INTERACTION_DOMAIN_ADMIN_SCOPE
            | LOCAL_PORTAL_SCOPE
            | LOCAL_SETTINGS_SCOPE
            | LOCAL_IDLE_SCOPE
            | LOCAL_SHELL_SCOPE
    )
}

/// Apply the same connection-class check to individual and batched commands.
/// The operation and resource decision below still checks actual ownership.
fn permits_command_class(
    granted: ConnectionCapabilities,
    scope: Option<&Scope>,
    cmd: &Command,
) -> bool {
    let need = cmd.required_cap();
    granted.intersect(need) == need
        || (matches!(cmd, Command::Focus { .. })
            && scope.is_some_and(|s| {
                !s.pregrants(ActorCapability::Focus) && s.pregrants(ActorCapability::FocusOwnWindow)
            }))
}

/// The query-gated, scope-filtered output list shared by `GetOutputs`,
/// `EnumerateOutputs`, and the `Observe` outputs class (ADR-0126). `None`
/// means the connection may not observe outputs.
fn permitted_outputs<H: Handler>(
    handler: &H,
    live_scope: &LiveScopeBinding,
) -> Option<Vec<tessera_protocol::schema::OutputInfo>> {
    let scope = live_scope.resolve(handler)?;
    if !scope.permits_observation(ActorCapability::ObserveOutputs) {
        return None;
    }
    let mut outputs = handler.enumerate_outputs();
    if scope.outputs.is_some() {
        let allowed_connectors = handler
            .workspaces()
            .outputs
            .into_iter()
            .filter(|output| scope.permits_output(output.id))
            .map(|output| output.connector)
            .collect::<std::collections::HashSet<_>>();
        outputs.retain(|output| allowed_connectors.contains(&output.connector));
    }
    Some(outputs)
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
    const MIN_LEASE_MS: u64 = 1_000;
    const MAX_LEASE_MS: u64 = 86_400_000;
    let (
        granted,
        granted_scope,
        scope_name,
        mut active_lease,
        principal,
        delegated_subject,
        agent_reply,
        version,
    ) = match read_msg::<_, Request>(read) {
        Ok(Request::Hello {
            version,
            caps,
            scope,
            lease,
            agent,
            delegated_subject,
        }) => {
            if version > PROTOCOL_VERSION {
                let _ = tx.send(Outbound::Response(Response::Error {
                    message: format!(
                        "unsupported protocol version {version} (server supports {PROTOCOL_VERSION})"
                    ),
                }));
                return (None, None, false);
            }
            if scope
                .as_deref()
                .is_some_and(|name| !bounded_identifier_text(name, 256))
                || agent
                    .as_ref()
                    .is_some_and(|agent| !valid_agent_hello(agent))
                || delegated_subject
                    .as_ref()
                    .is_some_and(|subject| subject.validate().is_err())
            {
                let _ = tx.send(Outbound::Response(Response::Error {
                    message: "invalid scope name, Agent declaration, or delegated subject".into(),
                }));
                return (None, None, false);
            }
            // Resolve a declared scope first: an explicitly named but
            // unknown scope is refused before any pairing happens. A
            // built-in scope additionally binds to the peer's
            // kernel-verified process identity (ADR-0128): the name
            // alone grants nothing, an unidentifiable peer fails
            // closed, and the check runs before resolution so a refused
            // claim never reaches a session — the refusal is journaled
            // like every other security decision.
            let declared = match scope.as_deref() {
                Some(name) => {
                    if is_builtin_scope_name(name) {
                        let peer_exe = handler.peer_executable(peer_pid);
                        if !handler.builtin_scope_permitted(name, peer_exe.as_deref()) {
                            handler.audit_refusal(
                                conn_id,
                                None,
                                JournalMutation::ScopeClaim {
                                    scope: name.to_owned(),
                                },
                                format!("scope '{name}' is not available to this process"),
                            );
                            let _ = tx.send(Outbound::Response(Response::Error {
                                message: format!("scope '{name}' is not available to this process"),
                            }));
                            return (None, None, false);
                        }
                    }
                    match handler.resolve_scope(name) {
                        Some(scope) => Some(scope),
                        None => {
                            let _ = tx.send(Outbound::Response(Response::Error {
                                message: format!("unknown scope '{name}'"),
                            }));
                            return (None, None, false);
                        }
                    }
                }
                None => None,
            };
            // Pairing (ADR-0088): an agent self-declaration is bound to a
            // principal before any request runs. Built-in scopes are
            // platform components and never pair. `builtin` doubles as
            // the lockdown exemption below; the identity gate above
            // already refused the connection when the claim did not
            // match the peer's verified executable, so a true value here
            // always means name *and* identity matched (ADR-0128).
            let builtin = scope.as_deref().is_some_and(is_builtin_scope_name);
            let mut principal = None;
            let mut agent_reply = None;
            let mut registry_ceiling = None;
            if let Some(agent_hello) = agent
                && !builtin
            {
                let identity = agent_hello
                    .credential
                    .as_deref()
                    .and_then(|credential| handler.agent_lookup(credential));
                match identity {
                    Some(identity) => {
                        principal = Some(identity.principal.clone());
                        registry_ceiling = Some((identity.pregranted, identity.gated));
                        agent_reply = Some(AgentIssued {
                            principal: identity.principal.to_string(),
                            credential: None,
                        });
                    }
                    None => {
                        match handler.pair_agent(
                            conn_id,
                            agent_hello.label.as_deref(),
                            &agent_hello.requested,
                        ) {
                            Ok(mut paired) => {
                                agent_reply = Some(AgentIssued {
                                    principal: paired.principal.to_string(),
                                    credential: Some(std::mem::take(&mut paired.credential)),
                                });
                                principal = Some(paired.principal.clone());
                                registry_ceiling =
                                    Some((paired.pregranted.clone(), paired.gated.clone()));
                            }
                            Err(message) => {
                                let _ = tx.send(Outbound::Response(Response::Error { message }));
                                return (None, None, false);
                            }
                        }
                    }
                }
            }
            // A declared scope is the ceiling when present; a paired
            // self-declared agent gets a synthetic scope from its approved
            // ceiling; anything else is an anonymous empty scope (default-deny).
            let base_scope = declared.unwrap_or_else(|| match registry_ceiling {
                Some((pregranted, gated)) => Scope {
                    ops: Some(pregranted),
                    ask_ops: Some(gated),
                    ..Scope::default()
                },
                None => Scope::unscoped(),
            });
            // Delegated brokers (e.g. xdg-desktop-portal acting for an app)
            // are strictly attenuated to `Policy(broker) ∩ Policy(subject)`.
            let gs = match delegated_subject.as_ref() {
                Some(subject) => handler.attenuate_delegated_scope(base_scope, subject),
                None => base_scope,
            };
            let mut gc = handler.policy_caps().intersect(caps).with_query_always();
            // Synthetic input is intentionally unavailable to unscoped
            // compatibility clients. A caller must name a compositor-owned
            // scope so every injected action has a revocable resource and
            // operation bound (ADR-0035). Paired agents are treated like
            // scoped callers here: their approved ceiling, not the
            // capability class, decides what input they may inject.
            let anonymous = principal.is_none();
            if scope.is_none() && anonymous {
                gc.input = false;
            }
            // Lockdown strips privileges from connections that neither
            // present a built-in scope nor pair; platform components are
            // exempt (ADR-0088).
            if lease.is_none() || (anonymous && !builtin && handler.lockdown()) {
                gc.control = false;
                gc.input = false;
                gc.session = false;
                gc.interaction_domain = false;
            }
            let active_lease = if gc.privileged() {
                let Some(requested) = lease else {
                    let _ = tx.send(Outbound::Response(Response::Error {
                        message: "privileged capabilities require a lease".into(),
                    }));
                    return (None, None, false);
                };
                if !(MIN_LEASE_MS..=MAX_LEASE_MS).contains(&requested.ttl_ms) {
                    let _ = tx.send(Outbound::Response(Response::Error {
                        message: format!(
                            "lease ttl must be between {MIN_LEASE_MS} and {MAX_LEASE_MS} ms"
                        ),
                    }));
                    return (None, None, false);
                }
                let grant = LeaseGrant {
                    id: next_lease.fetch_add(1, Ordering::Relaxed),
                    ttl_ms: requested.ttl_ms,
                    renewable: true,
                };
                let Some(deadline) = std::time::Instant::now()
                    .checked_add(std::time::Duration::from_millis(grant.ttl_ms))
                else {
                    let _ = tx.send(Outbound::Response(Response::Error {
                        message: "lease duration overflowed".into(),
                    }));
                    return (None, None, false);
                };
                Some((grant, deadline))
            } else {
                None
            };
            (
                gc,
                gs,
                scope,
                active_lease,
                principal,
                delegated_subject,
                agent_reply,
                version,
            )
        }
        Ok(_) => {
            let _ = tx.send(Outbound::Response(Response::Error {
                message: "expected Hello first".into(),
            }));
            return (None, None, false);
        }
        Err(_) => return (None, None, false),
    };
    let session_ttl = active_lease
        .as_ref()
        .map(|(grant, _)| std::time::Duration::from_millis(grant.ttl_ms))
        .unwrap_or_else(|| std::time::Duration::from_secs(15 * 60));
    let session_policy = tessera_authority::authority::ActorSessionPolicy {
        ttl: session_ttl,
        idle_timeout: session_ttl.min(std::time::Duration::from_secs(5 * 60)),
        ..tessera_authority::authority::ActorSessionPolicy::default()
    };
    let session = match handler.start_actor_session(conn_id, principal.as_deref(), session_policy) {
        Ok(session) => session,
        Err(message) => {
            let _ = tx.send(Outbound::Response(Response::Error { message }));
            return (None, None, false);
        }
    };
    if read
        .set_read_timeout(Some(std::time::Duration::from_millis(
            session.idle_timeout_ms,
        )))
        .is_err()
    {
        return (None, None, false);
    }
    // Older clients are answered at their own version; version-gated
    // behavior (such as dmabuf streams and v40 computer-use operations)
    // keys off the negotiated version.
    let negotiated_version = version.min(PROTOCOL_VERSION);
    if tx
        .send(Outbound::Response(Response::Hello {
            version: negotiated_version,
            caps: granted,
            scope: wire_scope(granted_scope.clone(), negotiated_version),
            lease: active_lease.as_ref().map(|(grant, _)| *grant),
            session: Some(session.clone()),
            agent: agent_reply,
        }))
        .is_err()
    {
        return (None, None, false);
    }

    // Streams outlive individual requests, so their delivery-time lease
    // check reads a deadline shared with lease renewals (ADR-0052).
    let lease_deadline_shared = Arc::new(Mutex::new(
        active_lease
            .as_ref()
            .map(|(_, deadline)| *deadline)
            .unwrap_or_else(std::time::Instant::now),
    ));
    let live_scope = LiveScopeBinding {
        connection_id: conn_id,
        session: session.id,
        name: scope_name.clone(),
        principal: principal.clone(),
        delegated_subject,
        fallback: granted_scope,
    };

    let mut sub_id: Option<SubId> = None;
    let mut journal_sub_id: Option<SubId> = None;
    // Whether this connection currently holds a global idle inhibitor;
    // released through the handler on disconnect (ADR-0075).
    let mut idle_inhibited = false;
    while let Ok(req) = read_msg::<_, Request>(read) {
        // The compositor loop can be blocked on its own event wait with no
        // Wayland traffic. Signal before dispatch so a state-changing request
        // is observed on the next loop pass, not at the maintenance timeout.
        // Queries wake once too; the signal is a single eventfd write and the
        // alternative — classifying every Handler entry point — is a second
        // request taxonomy that will drift.
        wake.signal();
        if let Err(message) = handler.authorize_actor_session(session.id) {
            let _ = tx.send(Outbound::Response(Response::Error { message }));
            break;
        }
        let lease_alive = active_lease
            .as_ref()
            .is_some_and(|(_, deadline)| std::time::Instant::now() < *deadline);
        let authorize = |decision| match decision {
            AuthorizationDecision::Permit => true,
            AuthorizationDecision::Ask(op) => {
                grant_authorize(handler, conn_id, principal.as_deref(), op).unwrap_or(false)
            }
            AuthorizationDecision::Deny => false,
        };
        let policy_scope = live_scope.resolve(handler);
        let can_read_policy = policy_scope
            .as_ref()
            .is_some_and(|scope| scope.pregrants(ActorCapability::ReadPolicy));
        let can_write_policy = policy_scope
            .as_ref()
            .is_some_and(|scope| scope.pregrants(ActorCapability::WritePolicy));
        // Set by the StreamOutputStart arm when a zero-copy stream began:
        // the reply then carries the slot table's descriptors on the blob
        // channel right after the JSON (protocol 25).
        let mut stream_start_table: Option<StreamSlotTable> = None;
        let resp = match req {
            Request::Hello { .. } => Response::Error {
                message: "Hello already exchanged".into(),
            },
            Request::RequestResourceGrant {
                resource,
                ttl_ms,
                uses,
            } => {
                let audit_resource = resource.clone();
                let current_scope = live_scope.resolve(handler);
                let capability = resource.required_capability();
                let decision =
                    current_scope
                        .as_ref()
                        .map_or(AuthorizationDecision::Deny, |scope| {
                            if scope.pregrants(capability) {
                                AuthorizationDecision::Permit
                            } else if scope.asks(capability) {
                                AuthorizationDecision::Ask(capability)
                            } else {
                                AuthorizationDecision::Deny
                            }
                        });
                let response = if !granted.control {
                    Response::Error {
                        message: "resource grants require the control capability".into(),
                    }
                } else if !lease_alive {
                    Response::Error {
                        message: "privileged capability lease expired".into(),
                    }
                } else if let Err(message) = resource.validate().map_err(str::to_owned) {
                    Response::Error { message }
                } else if decision == AuthorizationDecision::Deny {
                    Response::Error {
                        message: "resource capability is out of scope".into(),
                    }
                } else {
                    let confirm_exact_resource =
                        matches!(
                            resource,
                            tessera_authority::authority::ActorResource::PaymentRequest { .. }
                        ) || matches!(decision, AuthorizationDecision::Ask(_));
                    match handler.issue_resource_grant(
                        session.id,
                        principal.as_deref(),
                        resource,
                        std::time::Duration::from_millis(ttl_ms),
                        uses,
                        confirm_exact_resource,
                    ) {
                        Ok(grant) => Response::ResourceGranted { grant },
                        Err(message) => Response::Error { message },
                    }
                };
                if matches!(&response, Response::Error { .. }) {
                    audit_resource_grant_refusal(
                        handler,
                        conn_id,
                        principal.as_deref(),
                        session.id,
                        tessera_protocol::journal::ResourceGrantAttemptAction::Issue,
                        Some(&audit_resource),
                    );
                }
                response
            }
            Request::ConsumeResourceGrant { id, resource } => {
                let capability = resource.required_capability();
                let scope_still_allows = live_scope
                    .resolve(handler)
                    .is_some_and(|scope| scope.pregrants(capability) || scope.asks(capability));
                let response = if !granted.control {
                    Response::Error {
                        message: "resource grant consumption requires the control capability"
                            .into(),
                    }
                } else if !lease_alive {
                    Response::Error {
                        message: "privileged capability lease expired".into(),
                    }
                } else if let Err(message) = resource.validate().map_err(str::to_owned) {
                    Response::Error { message }
                } else if !scope_still_allows {
                    Response::Error {
                        message: "resource capability is out of scope".into(),
                    }
                } else {
                    match handler.consume_resource_grant(
                        session.id,
                        principal.as_deref(),
                        &id,
                        &resource,
                    ) {
                        Ok(grant) => Response::ResourceGrantConsumed { grant },
                        Err(message) => Response::Error { message },
                    }
                };
                if matches!(&response, Response::Error { .. }) {
                    audit_resource_grant_refusal(
                        handler,
                        conn_id,
                        principal.as_deref(),
                        session.id,
                        tessera_protocol::journal::ResourceGrantAttemptAction::Consume,
                        Some(&resource),
                    );
                }
                response
            }
            Request::RevokeResourceGrant { id } => {
                let response =
                    match handler.revoke_resource_grant(session.id, principal.as_deref(), &id) {
                        Ok(()) => Response::ResourceGrantRevoked {},
                        Err(message) => Response::Error { message },
                    };
                if matches!(&response, Response::Error { .. }) {
                    audit_resource_grant_refusal(
                        handler,
                        conn_id,
                        principal.as_deref(),
                        session.id,
                        tessera_protocol::journal::ResourceGrantAttemptAction::Revoke,
                        None,
                    );
                }
                response
            }
            req @ (Request::GetWindows | Request::GetAllWindows) => {
                let all = matches!(req, Request::GetAllWindows);
                if granted.query
                    && let Some(scope) = live_scope.resolve(handler)
                    && scope.permits_observation(ActorCapability::ObserveWindows)
                {
                    let windows = if all {
                        handler.all_windows()
                    } else {
                        handler.windows()
                    };
                    Response::Windows {
                        windows: filter_windows(windows, &scope),
                    }
                } else {
                    let name = if all { "GetAllWindows" } else { "GetWindows" };
                    Response::Error {
                        message: format!("{name} requires query and a live scope"),
                    }
                }
            }
            Request::GetWorkspaces => {
                if granted.query
                    && let Some(scope) = live_scope.resolve(handler)
                    && scope.permits_observation(ActorCapability::ObserveWorkspaces)
                {
                    Response::Workspaces {
                        snapshot: filter_workspaces(handler.workspaces(), &scope),
                    }
                } else {
                    Response::Error {
                        message: "GetWorkspaces requires query and a live scope".into(),
                    }
                }
            }
            Request::GetNotifications => {
                let scope = live_scope.resolve(handler);
                if granted.query
                    && scope.as_ref().is_some_and(|scope| {
                        scope.permits_observation(ActorCapability::ObserveNotifications)
                    })
                {
                    Response::Notifications {
                        notifications: handler.notifications(),
                    }
                } else {
                    Response::Error {
                        message: "GetNotifications requires the query capability".into(),
                    }
                }
            }
            Request::GetOutputs => {
                let outputs = granted
                    .query
                    .then(|| permitted_outputs(handler, &live_scope))
                    .flatten();
                match outputs {
                    Some(outputs) => Response::Outputs { outputs },
                    None => Response::Error {
                        message: "GetOutputs requires the query capability".into(),
                    },
                }
            }
            Request::EnumerateOutputs => {
                // Capture-addressing metadata (version 29, ADR-0126): gated
                // like GetOutputs, but the reply carries only the lean
                // connector/primary/physical-rect fields.
                let outputs = granted
                    .query
                    .then(|| permitted_outputs(handler, &live_scope))
                    .flatten();
                match outputs {
                    Some(mut outputs) => {
                        for output in &mut outputs {
                            output.geometry = None;
                            output.available_modes = None;
                        }
                        Response::Outputs { outputs }
                    }
                    None => Response::Error {
                        message: "EnumerateOutputs requires the query capability".into(),
                    },
                }
            }
            Request::GetJournal { since, topics } => {
                if granted.query
                    && let Some(scope) = live_scope.resolve(handler)
                    && scope.permits_observation(ActorCapability::ObserveJournal)
                {
                    let mut snapshot =
                        filter_journal(handler.journal_since(since), &scope, principal.as_deref());
                    snapshot
                        .entries
                        .retain(|entry| journal_decodable(entry, negotiated_version));
                    if let Some(topics) = topics {
                        snapshot
                            .entries
                            .retain(|entry| topics.contains(&entry.topic));
                    }
                    Response::Journal { snapshot }
                } else {
                    Response::Error {
                        message: "GetJournal requires the query capability".into(),
                    }
                }
            }
            Request::GetInteractionDomains => {
                if granted.query
                    && let Some(scope) = live_scope.resolve(handler)
                    && may_list_domains(&scope, principal.as_deref())
                {
                    Response::InteractionDomains {
                        snapshot: filter_interaction_domains(
                            handler.interaction_domains(),
                            &scope,
                            principal.as_deref(),
                        ),
                    }
                } else {
                    Response::Error {
                        message: "GetInteractionDomains requires the query capability".into(),
                    }
                }
            }
            Request::GetAgentPrincipals => {
                if can_read_policy {
                    let mut principals = handler.agent_principals();
                    if negotiated_version < tessera_protocol::SOUND_SETTINGS_VERSION {
                        for info in &mut principals {
                            info.pregranted
                                .retain(|op| *op != ActorCapability::WriteSettingsSounds);
                            info.gated
                                .retain(|op| *op != ActorCapability::WriteSettingsSounds);
                        }
                    }
                    Response::AgentPrincipals { principals }
                } else {
                    Response::Error {
                        message: "GetAgentPrincipals requires the ReadPolicy capability".into(),
                    }
                }
            }
            Request::Observe => {
                let scope = live_scope.resolve(handler);
                if !granted.query {
                    Response::Error {
                        message: "Observe requires the query capability".into(),
                    }
                } else if let Some(scope) = scope.as_ref() {
                    let observe = |op| scope.permits_observation(op);
                    let windows = observe(ActorCapability::ObserveWindows)
                        .then(|| filter_windows(handler.windows(), scope));
                    let workspaces = observe(ActorCapability::ObserveWorkspaces)
                        .then(|| filter_workspaces(handler.workspaces(), scope));
                    let outputs = observe(ActorCapability::ObserveOutputs)
                        .then(|| permitted_outputs(handler, &live_scope))
                        .flatten();
                    let notifications = observe(ActorCapability::ObserveNotifications)
                        .then(|| handler.notifications());
                    let interaction_domains =
                        may_list_domains(scope, principal.as_deref()).then(|| {
                            filter_interaction_domains(
                                handler.interaction_domains(),
                                scope,
                                principal.as_deref(),
                            )
                        });
                    let journal_cursor = observe(ActorCapability::ObserveJournal).then(|| {
                        let snapshot = handler.journal_since(u64::MAX);
                        tessera_protocol::schema::JournalCursor {
                            oldest_seq: snapshot.oldest_seq,
                            latest_seq: snapshot.latest_seq,
                        }
                    });
                    Response::Observed {
                        snapshot: tessera_protocol::schema::ObserveSnapshot {
                            windows,
                            workspaces,
                            outputs,
                            notifications,
                            interaction_domains,
                            journal_cursor,
                        },
                    }
                } else {
                    Response::Error {
                        message: "Observe requires query and a live scope".into(),
                    }
                }
            }
            Request::GetConnectionState => {
                // The connection's own grant is never sensitive to itself;
                // the scope is re-resolved so administrative ceiling changes
                // are visible without reconnecting (ADR-0125).
                Response::ConnectionState {
                    caps: granted,
                    scope: wire_scope(
                        live_scope.resolve(handler).unwrap_or_default(),
                        negotiated_version,
                    ),
                    lease: active_lease.as_ref().map(|(grant, _)| *grant),
                    session: Some(session.clone()),
                }
            }
            Request::GetAgentGrants { principal: filter } => {
                if filter
                    .as_deref()
                    .is_some_and(|principal| !valid_principal_id(principal))
                {
                    Response::Error {
                        message: "invalid Actor principal".into(),
                    }
                } else if can_read_policy {
                    let mut grants = handler.agent_grants(filter.as_deref());
                    if negotiated_version < tessera_protocol::SOUND_SETTINGS_VERSION {
                        grants.retain(|grant| grant.op != ActorCapability::WriteSettingsSounds);
                    }
                    Response::AgentGrants { grants }
                } else {
                    Response::Error {
                        message: "GetAgentGrants requires the ReadPolicy capability".into(),
                    }
                }
            }
            Request::RenameAgentPrincipal {
                principal: id,
                label,
            } => {
                if !granted.control {
                    Response::Error {
                        message: "RenameAgentPrincipal requires the control capability".into(),
                    }
                } else if !can_write_policy {
                    Response::Error {
                        message: "RenameAgentPrincipal requires the WritePolicy capability".into(),
                    }
                } else if !lease_alive {
                    Response::Error {
                        message: "privileged capability lease expired".into(),
                    }
                } else if !valid_principal_id(&id)
                    || label
                        .as_deref()
                        .is_some_and(|label| !bounded_identifier_text(label, 256))
                {
                    Response::Error {
                        message: "invalid Actor principal or display label".into(),
                    }
                } else {
                    match handler.rename_agent_principal(&id, label.as_deref()) {
                        Ok(()) => Response::Ok,
                        Err(message) => Response::Error { message },
                    }
                }
            }
            Request::ForgetAgentPrincipal { principal: id } => {
                if !granted.control {
                    Response::Error {
                        message: "ForgetAgentPrincipal requires the control capability".into(),
                    }
                } else if !can_write_policy {
                    Response::Error {
                        message: "ForgetAgentPrincipal requires the WritePolicy capability".into(),
                    }
                } else if !lease_alive {
                    Response::Error {
                        message: "privileged capability lease expired".into(),
                    }
                } else if !valid_principal_id(&id) {
                    Response::Error {
                        message: "invalid Actor principal".into(),
                    }
                } else {
                    match handler.forget_agent_principal(&id) {
                        Ok(()) => Response::Ok,
                        Err(message) => Response::Error { message },
                    }
                }
            }
            Request::SetAgentCeiling {
                principal: id,
                pregranted,
                gated,
            } => {
                if !granted.control {
                    Response::Error {
                        message: "SetAgentCeiling requires the control capability".into(),
                    }
                } else if !can_write_policy {
                    Response::Error {
                        message: "SetAgentCeiling requires the WritePolicy capability".into(),
                    }
                } else if !lease_alive {
                    Response::Error {
                        message: "privileged capability lease expired".into(),
                    }
                } else if !valid_principal_id(&id)
                    || !valid_capability_list(&pregranted)
                    || !valid_capability_list(&gated)
                {
                    Response::Error {
                        message: "invalid Actor principal or capability ceiling".into(),
                    }
                } else {
                    match handler.set_agent_ceiling(&id, &pregranted, &gated) {
                        Ok(()) => Response::Ok,
                        Err(message) => Response::Error { message },
                    }
                }
            }
            Request::RegisterAgent {
                label,
                pregranted,
                gated,
            } => {
                if !granted.control {
                    Response::Error {
                        message: "RegisterAgent requires the control capability".into(),
                    }
                } else if !can_write_policy {
                    Response::Error {
                        message: "RegisterAgent requires the WritePolicy capability".into(),
                    }
                } else if !lease_alive {
                    Response::Error {
                        message: "privileged capability lease expired".into(),
                    }
                } else if label
                    .as_deref()
                    .is_some_and(|label| !bounded_identifier_text(label, 256))
                    || !valid_capability_list(&pregranted)
                    || !valid_capability_list(&gated)
                {
                    Response::Error {
                        message: "invalid Agent label or capability ceiling".into(),
                    }
                } else {
                    match handler.register_agent(label.as_deref(), &pregranted, &gated) {
                        Ok((principal, credential)) => Response::AgentRegistered {
                            principal,
                            credential,
                        },
                        Err(message) => Response::Error { message },
                    }
                }
            }
            Request::RevokeAgentGrant { principal: id, op } => {
                if !granted.control {
                    Response::Error {
                        message: "RevokeAgentGrant requires the control capability".into(),
                    }
                } else if !can_write_policy {
                    Response::Error {
                        message: "RevokeAgentGrant requires the WritePolicy capability".into(),
                    }
                } else if !lease_alive {
                    Response::Error {
                        message: "privileged capability lease expired".into(),
                    }
                } else if !valid_principal_id(&id) {
                    Response::Error {
                        message: "invalid Actor principal".into(),
                    }
                } else {
                    match handler.revoke_agent_grant(&id, op) {
                        Ok(()) => Response::Ok,
                        Err(message) => Response::Error { message },
                    }
                }
            }
            Request::GetSettings => {
                let scope = live_scope.resolve(handler);
                if granted.query
                    && scope.as_ref().is_some_and(|scope| {
                        scope.permits_observation(ActorCapability::ObserveSettings)
                    })
                {
                    Response::Settings {
                        snapshot: handler.settings(),
                    }
                } else {
                    Response::Error {
                        message: "GetSettings requires the query capability".into(),
                    }
                }
            }
            Request::GetSystemStatus => {
                let scope = live_scope.resolve(handler);
                if granted.query
                    && scope.as_ref().is_some_and(|scope| {
                        scope.permits_observation(ActorCapability::ObserveSystem)
                    })
                {
                    Response::SystemStatus {
                        snapshot: handler.system_status(),
                    }
                } else {
                    Response::Error {
                        message: "GetSystemStatus requires the query capability".into(),
                    }
                }
            }
            Request::GetFrameStats => {
                let scope = live_scope.resolve(handler);
                if granted.query
                    && scope.as_ref().is_some_and(|scope| {
                        scope.permits_observation(ActorCapability::ObserveSystem)
                    })
                {
                    Response::FrameStats {
                        snapshot: handler.frame_stats(),
                    }
                } else {
                    Response::Error {
                        message: "GetFrameStats requires the query capability".into(),
                    }
                }
            }
            Request::FlightRecorderStart {
                facets,
                duration_ms,
                trigger,
            } => {
                let scope = live_scope.resolve(handler);
                if granted.query
                    && scope.as_ref().is_some_and(|scope| {
                        scope.permits_observation(ActorCapability::ObserveSystem)
                    })
                {
                    match handler.flight_recorder_start(facets, duration_ms, trigger) {
                        Ok(lease) => Response::FlightRecorderLease { lease },
                        Err(message) => Response::Error { message },
                    }
                } else {
                    Response::Error {
                        message: "FlightRecorderStart requires the query capability".into(),
                    }
                }
            }
            Request::FlightRecorderSnapshot {
                lease_id,
                stop,
                metadata_only,
            } => {
                let scope = live_scope.resolve(handler);
                if granted.query
                    && scope.as_ref().is_some_and(|scope| {
                        scope.permits_observation(ActorCapability::ObserveSystem)
                    })
                {
                    match handler.flight_recorder_snapshot(lease_id, stop, metadata_only) {
                        Ok(snapshot) => Response::FlightRecorderData { snapshot },
                        Err(message) => Response::Error { message },
                    }
                } else {
                    Response::Error {
                        message: "FlightRecorderSnapshot requires the query capability".into(),
                    }
                }
            }
            Request::FlightRecorderStop { lease_id } => {
                let scope = live_scope.resolve(handler);
                if granted.query
                    && scope.as_ref().is_some_and(|scope| {
                        scope.permits_observation(ActorCapability::ObserveSystem)
                    })
                {
                    let _ = handler.flight_recorder_stop(lease_id);
                    Response::Ok
                } else {
                    Response::Error {
                        message: "FlightRecorderStop requires the query capability".into(),
                    }
                }
            }
            Request::Settings {
                action: tessera_protocol::SettingsAction::SetSounds { .. },
                ..
            } if negotiated_version < tessera_protocol::SOUND_SETTINGS_VERSION => Response::Error {
                message: "Sound settings require protocol version 44".into(),
            },
            Request::Settings {
                action: tessera_protocol::SettingsAction::SetHotZones { .. },
                ..
            } if negotiated_version < 39 => Response::Error {
                message: "Hot zone settings require protocol version 39".into(),
            },
            Request::Settings {
                expected_revision,
                action,
            } => {
                let before_revision = handler.settings().revision;
                let required_cap = tessera_protocol::settings_action_capability(&action);
                let current_scope = live_scope.resolve(handler);
                // Two independent layers: the connection must hold the
                // `session` capability class (ADR-0027), and its scope must
                // permit the specific settings capability.
                let rejection = if !granted.session {
                    Some("Settings requires the session capability".to_owned())
                } else if !lease_alive {
                    Some("privileged capability lease expired".to_owned())
                } else {
                    match current_scope.as_ref() {
                        None => Some("out of scope: named scope was revoked".to_owned()),
                        Some(scope) => match scope.decide_capability(required_cap) {
                            AuthorizationDecision::Permit => {
                                action.validate().err().map(str::to_owned)
                            }
                            AuthorizationDecision::Deny => {
                                Some("out of scope: missing WriteSettings capability".to_owned())
                            }
                            AuthorizationDecision::Ask(op) => {
                                match grant_authorize(handler, conn_id, principal.as_deref(), op) {
                                    Ok(true) => action.validate().err().map(str::to_owned),
                                    Ok(false) => {
                                        Some("out of scope: the user denied this operation".into())
                                    }
                                    Err(message) => Some(message),
                                }
                            }
                        },
                    }
                };
                if let Some(message) = rejection {
                    handler.audit_refusal(
                        conn_id,
                        principal.as_deref(),
                        JournalMutation::Settings {
                            action,
                            before_revision,
                            after_revision: before_revision,
                        },
                        message.clone(),
                    );
                    Response::Error { message }
                } else {
                    match handler.settings_action(
                        conn_id,
                        principal.as_deref(),
                        expected_revision,
                        action,
                    ) {
                        Ok(receipt) => Response::SettingsApplied { receipt },
                        Err(message) => Response::Error { message },
                    }
                }
            }
            Request::InteractionDomain { action } => {
                let current_scope = live_scope.resolve(handler);
                let mut rejection = if principal.is_some()
                    && let Err(message) = action.validate_agent_transfer(negotiated_version)
                {
                    Some(message.to_owned())
                } else if !granted.interaction_domain {
                    Some("InteractionDomain requires the interaction_domain capability".to_owned())
                } else if !lease_alive {
                    Some("privileged capability lease expired".to_owned())
                } else {
                    match current_scope.as_ref() {
                        None => Some("out of scope: named scope was revoked".into()),
                        Some(scope) => match scope.decide_interaction_domain_action(&action) {
                            AuthorizationDecision::Permit => {
                                match handler.authorize_interaction_domain_action(scope, &action) {
                                    Err(message) => Some(message),
                                    Ok(()) => action.validate().err().map(str::to_owned),
                                }
                            }
                            AuthorizationDecision::Deny => Some("out of scope".into()),
                            AuthorizationDecision::Ask(op) => {
                                match grant_authorize(handler, conn_id, principal.as_deref(), op) {
                                    Ok(true) => {
                                        match handler.authorize_interaction_domain_action_granted(
                                            scope, &action,
                                        ) {
                                            Err(message) => Some(message),
                                            Ok(()) => action.validate().err().map(str::to_owned),
                                        }
                                    }
                                    Ok(false) => {
                                        Some("out of scope: the user denied this operation".into())
                                    }
                                    Err(message) => Some(message),
                                }
                            }
                        },
                    }
                };
                if rejection.is_none() {
                    rejection = handler
                        .authorize_agent_interaction_domain_action(principal.as_deref(), &action)
                        .err();
                }
                if let Some(message) = rejection {
                    let revision = handler.interaction_domains().revision;
                    handler.audit_refusal(
                        conn_id,
                        principal.as_deref(),
                        JournalMutation::InteractionDomain {
                            action,
                            before_revision: revision,
                            after_revision: revision,
                        },
                        message.clone(),
                    );
                    Response::Error { message }
                } else {
                    match handler.interaction_domain_action(conn_id, principal.as_deref(), action) {
                        Ok(result) => Response::InteractionDomain { result },
                        Err(message) => Response::Error { message },
                    }
                }
            }
            Request::Do {
                cmd:
                    Command::LaunchInInteractionDomain {
                        background_workspace: true,
                        ..
                    },
            } if negotiated_version < tessera_protocol::WORKSPACE_INPUT_MIN_PROTOCOL_VERSION => {
                Response::Error {
                    message: "background workspace requires protocol v41".into(),
                }
            }
            Request::Do { cmd } => {
                // Two independent layers: the connection must hold the
                // command's capability class (ADR-0027), and its scope must
                // permit the specific operation and resources.
                let current_scope = live_scope.resolve(handler);
                let allowed = permits_command_class(granted, current_scope.as_ref(), &cmd);
                let mut rejection = if !allowed {
                    Some("command requires a capability not granted".to_owned())
                } else if !lease_alive {
                    Some("privileged capability lease expired".to_owned())
                } else {
                    match current_scope.as_ref() {
                        None => Some("out of scope: named scope was revoked".into()),
                        Some(scope) => {
                            let decision = match &cmd {
                                Command::Focus { id, .. }
                                    if !scope.pregrants(ActorCapability::Focus)
                                        && scope.pregrants(ActorCapability::FocusOwnWindow)
                                        && handler.window_owned_by_peer(peer_pid, *id) =>
                                {
                                    AuthorizationDecision::Permit
                                }
                                Command::InjectOutputInput { connector, .. }
                                    if !scope_permits_output_connector(
                                        handler, scope, connector,
                                    ) =>
                                {
                                    AuthorizationDecision::Deny
                                }
                                _ => scope.decide_command(&cmd),
                            };
                            match decision {
                                AuthorizationDecision::Permit => {
                                    cmd.validate().err().map(str::to_owned)
                                }
                                AuthorizationDecision::Deny => Some("out of scope".to_owned()),
                                AuthorizationDecision::Ask(op) => {
                                    match grant_authorize(
                                        handler,
                                        conn_id,
                                        principal.as_deref(),
                                        op,
                                    ) {
                                        Ok(true) => {
                                            if scope.permits_resources(&cmd) {
                                                cmd.validate().err().map(str::to_owned)
                                            } else {
                                                Some("out of scope".to_owned())
                                            }
                                        }
                                        Ok(false) => Some(
                                            "out of scope: the user denied this operation".into(),
                                        ),
                                        Err(message) => Some(message),
                                    }
                                }
                            }
                        }
                    }
                };
                if rejection.is_none() {
                    rejection = handler
                        .authorize_agent_interaction_domain_command(principal.as_deref(), &cmd)
                        .err();
                }
                if let Some(message) = rejection {
                    handler.audit_refusal(
                        conn_id,
                        principal.as_deref(),
                        JournalMutation::Command {
                            cmd: tessera_protocol::journal::AuditedCommand::from(&cmd),
                        },
                        message.clone(),
                    );
                    Response::Error { message }
                } else if let Command::System { action } = cmd {
                    match handler.system_action(conn_id, principal.as_deref(), action) {
                        Ok(()) => Response::Ok,
                        Err(message) => Response::Error { message },
                    }
                } else {
                    match handler.command(conn_id, principal.as_deref(), cmd) {
                        Ok(()) => Response::Ok,
                        Err(message) => Response::Error { message },
                    }
                }
            }
            Request::Transact {
                expected_journal_seq,
                expected_interaction_domain_revision,
                ops,
            } => {
                let commands: Vec<Command> = ops.iter().map(TransactOp::command).collect();
                let current_scope = live_scope.resolve(handler);
                let mut rejection = if !lease_alive {
                    Some("privileged capability lease expired".to_owned())
                } else if ops.is_empty() || ops.len() > MAX_TRANSACT_OPS {
                    Some(format!(
                        "Transact ops must contain from 1 through {MAX_TRANSACT_OPS} entries"
                    ))
                } else {
                    None
                };
                // Preflight every op before any is applied: capability,
                // scope decision (with the interactive grant path), transport
                // validation, and credential-bound ownership — the batch
                // refuses as a unit and only the first failing op is audited.
                if rejection.is_none() {
                    match current_scope.as_ref() {
                        None => rejection = Some("out of scope: named scope was revoked".into()),
                        Some(scope) => {
                            for cmd in &commands {
                                if !permits_command_class(granted, Some(scope), cmd) {
                                    let message =
                                        "command requires a capability not granted".to_owned();
                                    handler.audit_refusal(
                                        conn_id,
                                        principal.as_deref(),
                                        JournalMutation::Command {
                                            cmd: tessera_protocol::journal::AuditedCommand::from(
                                                cmd,
                                            ),
                                        },
                                        message.clone(),
                                    );
                                    rejection = Some(message);
                                    break;
                                }
                                let decision = match cmd {
                                    Command::Focus { id, .. }
                                        if !scope.pregrants(ActorCapability::Focus)
                                            && scope.pregrants(ActorCapability::FocusOwnWindow)
                                            && handler.window_owned_by_peer(peer_pid, *id) =>
                                    {
                                        AuthorizationDecision::Permit
                                    }
                                    _ => scope.decide_command(cmd),
                                };
                                let mut op_rejection = match decision {
                                    AuthorizationDecision::Permit => {
                                        cmd.validate().err().map(str::to_owned)
                                    }
                                    AuthorizationDecision::Deny => Some("out of scope".to_owned()),
                                    AuthorizationDecision::Ask(op) => {
                                        match grant_authorize(
                                            handler,
                                            conn_id,
                                            principal.as_deref(),
                                            op,
                                        ) {
                                            Ok(true) => {
                                                if scope.permits_resources(cmd) {
                                                    cmd.validate().err().map(str::to_owned)
                                                } else {
                                                    Some("out of scope".to_owned())
                                                }
                                            }
                                            Ok(false) => Some(
                                                "out of scope: the user denied this operation"
                                                    .to_owned(),
                                            ),
                                            Err(message) => Some(message),
                                        }
                                    }
                                };
                                if op_rejection.is_none() {
                                    op_rejection = handler
                                        .authorize_agent_interaction_domain_command(
                                            principal.as_deref(),
                                            cmd,
                                        )
                                        .err();
                                }
                                if let Some(message) = op_rejection {
                                    handler.audit_refusal(
                                        conn_id,
                                        principal.as_deref(),
                                        JournalMutation::Command {
                                            cmd: tessera_protocol::journal::AuditedCommand::from(
                                                cmd,
                                            ),
                                        },
                                        message.clone(),
                                    );
                                    rejection = Some(message);
                                    break;
                                }
                            }
                        }
                    }
                }
                if let Some(message) = rejection {
                    Response::Error { message }
                } else {
                    match handler.transact(
                        conn_id,
                        principal.as_deref(),
                        expected_journal_seq,
                        expected_interaction_domain_revision,
                        commands,
                    ) {
                        Ok(result) => Response::Transact { result },
                        Err(message) => Response::Error { message },
                    }
                }
            }
            Request::Subscribe => {
                let scope = live_scope.resolve(handler);
                if !(granted.query
                    && scope
                        .as_ref()
                        .is_some_and(super::scope_permits_any_coarse_event))
                {
                    Response::Error {
                        message: "Subscribe requires the query capability".into(),
                    }
                } else {
                    if sub_id.is_none() {
                        let id = next_sub.fetch_add(1, Ordering::Relaxed);
                        subs.lock().unwrap_or_else(|e| e.into_inner()).insert(
                            id,
                            SubscriptionLane {
                                tx: tx.clone(),
                                shutdown: Some(Arc::clone(shutdown)),
                                // Every subscribed lane is filtered per event
                                // against its live scope (ADR-0125, ADR-0304).
                                filter: Some(live_scope.clone()),
                                topics: None,
                                version,
                            },
                        );
                        sub_id = Some(id);
                    }
                    Response::Subscribed
                }
            }
            Request::SubscribeJournal { topics } => {
                let scope = live_scope.resolve(handler);
                if !(granted.query
                    && scope.as_ref().is_some_and(|scope| {
                        scope.permits_observation(ActorCapability::ObserveJournal)
                    }))
                {
                    Response::Error {
                        message: "SubscribeJournal requires the query capability".into(),
                    }
                } else {
                    let mut map = journal_subs.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(id) = journal_sub_id {
                        if let Some(lane) = map.get_mut(&id) {
                            lane.topics = topics;
                        }
                    } else {
                        let id = next_sub.fetch_add(1, Ordering::Relaxed);
                        map.insert(
                            id,
                            SubscriptionLane {
                                tx: tx.clone(),
                                shutdown: Some(Arc::clone(shutdown)),
                                // Journal entries pass through the same subject
                                // and scope filter as `GetJournal` for every
                                // lane (ADR-0125, ADR-0304).
                                filter: Some(live_scope.clone()),
                                topics,
                                version,
                            },
                        );
                        journal_sub_id = Some(id);
                    }
                    Response::Subscribed
                }
            }
            Request::PublishEvent {
                topic,
                source,
                kind,
                correlation_id,
                detail,
            } => {
                const MAX_EVENT_DETAIL_BYTES: usize = 16 * 1024;
                let scope = live_scope.resolve(handler);
                let detail_too_large = detail.as_ref().is_some_and(|value| {
                    serde_json::to_vec(value)
                        .map(|bytes| bytes.len() > MAX_EVENT_DETAIL_BYTES)
                        .unwrap_or(true)
                });
                if !granted.control {
                    Response::Error {
                        message: "PublishEvent requires the control capability".into(),
                    }
                } else if !lease_alive {
                    Response::Error {
                        message: "privileged capability lease expired".into(),
                    }
                } else if scope.is_none() {
                    Response::Error {
                        message: "PublishEvent refused: connection scope is no longer valid".into(),
                    }
                } else if !bounded_identifier_text(&source, 128)
                    || !bounded_identifier_text(&kind, 128)
                {
                    Response::Error {
                        message: "PublishEvent source and kind must be non-empty identifiers (<= 128 bytes)".into(),
                    }
                } else if detail_too_large {
                    Response::Error {
                        message: format!(
                            "PublishEvent detail exceeds {MAX_EVENT_DETAIL_BYTES} bytes"
                        ),
                    }
                } else {
                    match handler.publish_event(
                        conn_id,
                        principal.as_deref(),
                        topic,
                        source,
                        kind,
                        correlation_id,
                        detail,
                    ) {
                        Ok(seq) => Response::EventPublished { seq },
                        Err(message) => Response::Error { message },
                    }
                }
            }
            Request::RenewLease { ttl_ms } => {
                if !(MIN_LEASE_MS..=MAX_LEASE_MS).contains(&ttl_ms) {
                    Response::Error {
                        message: format!(
                            "lease ttl must be between {MIN_LEASE_MS} and {MAX_LEASE_MS} ms"
                        ),
                    }
                } else if !lease_alive {
                    Response::Error {
                        message: "lease is absent or already expired".into(),
                    }
                } else if let Some((grant, deadline)) = active_lease.as_mut() {
                    if let Some(new_deadline) = std::time::Instant::now()
                        .checked_add(std::time::Duration::from_millis(ttl_ms))
                    {
                        grant.ttl_ms = ttl_ms;
                        *deadline = new_deadline;
                        *lease_deadline_shared
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()) = *deadline;
                        Response::LeaseRenewed { lease: *grant }
                    } else {
                        Response::Error {
                            message: "lease duration overflowed".into(),
                        }
                    }
                } else {
                    Response::Error {
                        message: "lease is absent or already expired".into(),
                    }
                }
            }
            Request::DesktopControl { operation } => {
                use tessera_protocol::{CapabilityUseAction as Audit, DesktopAction as Op};
                let action = match &operation {
                    Op::Start => Audit::Start,
                    Op::End => Audit::Stop,
                    Op::Pause => Audit::Disable,
                    Op::Status | Op::Observe => Audit::Observe,
                    Op::Act { .. } => Audit::Apply,
                };
                let response = match (principal.as_deref(), active_lease.as_ref()) {
                    (Some(subject), Some((_, deadline)))
                        if lease_alive
                            && granted.control
                            && granted.input
                            && negotiated_version >= tessera_protocol::DESKTOP_CONTROL_VERSION
                            && policy_scope
                                .as_ref()
                                .is_some_and(|s| live_scope.desktop_permitted(s)) =>
                    {
                        // Bind observations before calling the frame thread so that
                        // a later pause and resume can never validate an older view.
                        let generation = if matches!(operation, Op::Observe) {
                            handler.desktop_generation(conn_id, subject)
                        } else {
                            None
                        };
                        match handler.desktop_control(conn_id, subject, *deadline, operation) {
                            Ok(report) if report.observation.is_some() => {
                                if let Some(generation) = generation {
                                    if tx
                                        .send(Outbound::DesktopObservation {
                                            report,
                                            scope: live_scope.clone(),
                                            generation,
                                            deadline: *deadline,
                                        })
                                        .is_err()
                                    {
                                        break;
                                    }
                                    continue;
                                }
                                Response::Error {
                                    message: "desktop observation requires active control".into(),
                                }
                            }
                            Ok(report) => Response::DesktopControl { report },
                            Err(message) => Response::Error { message },
                        }
                    }
                    _ => Response::Error {
                        message: "desktop control requires a live paired v42 desktop grant".into(),
                    },
                };
                audit_capability_response(
                    handler,
                    &live_scope,
                    ActorCapability::ControlDesktop,
                    action,
                    &response,
                );
                response
            }
            Request::CaptureOutput { region } => {
                // Component capture and temporary desktop control use distinct grants.
                let desktop_generation = if negotiated_version
                    >= tessera_protocol::DESKTOP_CONTROL_VERSION
                    && granted.input
                    && policy_scope
                        .as_ref()
                        .is_some_and(|s| live_scope.desktop_permitted(s))
                {
                    principal
                        .as_deref()
                        .and_then(|subject| handler.desktop_generation(conn_id, subject))
                } else {
                    None
                };
                let op_allowed = live_scope.output_authorized(handler, desktop_generation);
                let response = if !granted.control {
                    Response::Error {
                        message: "CaptureOutput requires the control capability".into(),
                    }
                } else if !lease_alive {
                    Response::Error {
                        message: "privileged capability lease expired".into(),
                    }
                } else if !op_allowed {
                    Response::Error {
                        message: "out of scope".into(),
                    }
                } else {
                    match handler.capture_output(region) {
                        Ok(payload) => {
                            let scope_still_allows =
                                live_scope.output_authorized(handler, desktop_generation);
                            if !scope_still_allows {
                                Response::Error {
                                    message: "out of scope before capture delivery".into(),
                                }
                            } else if let Some((_, lease_deadline)) = active_lease.as_ref() {
                                let lease_deadline = *lease_deadline;
                                if std::time::Instant::now() >= lease_deadline {
                                    Response::Error {
                                        message: "privileged capability lease expired".into(),
                                    }
                                } else {
                                    if tx
                                        .send(Outbound::CaptureOutput {
                                            desktop_generation,
                                            payload,
                                            lease_deadline,
                                            scope: live_scope.clone(),
                                        })
                                        .is_err()
                                    {
                                        break;
                                    }
                                    continue;
                                }
                            } else {
                                Response::Error {
                                    message: "privileged capability lease expired".into(),
                                }
                            }
                        }
                        Err(message) => Response::Error { message },
                    }
                };
                audit_capability_response(
                    handler,
                    &live_scope,
                    ActorCapability::CaptureOutput,
                    tessera_protocol::journal::CapabilityUseAction::Capture,
                    &response,
                );
                response
            }
            Request::CaptureInteractionDomain {
                interaction_domain,
                region,
            } if negotiated_version < tessera_protocol::COMPUTER_USE_MIN_PROTOCOL_VERSION => {
                let _ = (interaction_domain, region);
                Response::Error {
                    message: format!(
                        "unsupported computer-use contract: negotiated protocol v{negotiated_version}, require v{}",
                        tessera_protocol::COMPUTER_USE_MIN_PROTOCOL_VERSION
                    ),
                }
            }
            Request::CaptureInteractionDomain {
                interaction_domain,
                region,
            } => {
                let current_scope = live_scope.resolve(handler);
                let authorized = current_scope.filter(|scope| {
                    granted.interaction_domain
                        && lease_alive
                        && authorize(scope.decide_interaction_domain_capture(interaction_domain))
                });
                let response = if !granted.interaction_domain {
                    Response::Error {
                        message:
                            "CaptureInteractionDomain requires the interaction_domain capability"
                                .into(),
                    }
                } else if !lease_alive {
                    Response::Error {
                        message: "privileged capability lease expired".into(),
                    }
                } else if let Some(authorized) = authorized {
                    match handler
                        .authorize_agent_interaction_domain_capture(
                            principal.as_deref(),
                            interaction_domain,
                        )
                        .and_then(|()| {
                            handler.capture_interaction_domain(
                                conn_id,
                                principal.as_deref(),
                                interaction_domain,
                                region,
                            )
                        }) {
                        Ok(payload) if payload.capture.interaction_domain == interaction_domain => {
                            if let Some((_, lease_deadline)) = active_lease.as_ref() {
                                let lease_deadline = *lease_deadline;
                                if tx
                                    .send(Outbound::CaptureInteractionDomain {
                                        payload,
                                        lease_deadline,
                                        scope: live_scope.clone(),
                                        authorized,
                                    })
                                    .is_err()
                                {
                                    break;
                                } else {
                                    continue;
                                }
                            } else {
                                handler.discard_observation(
                                    conn_id,
                                    principal.as_deref(),
                                    &payload.capture.observation.token,
                                );
                                Response::Error {
                                    message: "privileged capability lease expired".into(),
                                }
                            }
                        }
                        Ok(payload) => {
                            handler.discard_observation(
                                conn_id,
                                principal.as_deref(),
                                &payload.capture.observation.token,
                            );
                            Response::Error {
                                message: "capture handler returned a different InteractionDomain"
                                    .into(),
                            }
                        }
                        Err(message) => Response::Error { message },
                    }
                } else {
                    Response::Error {
                        message: "out of scope".into(),
                    }
                };
                audit_capability_response(
                    handler,
                    &live_scope,
                    ActorCapability::CaptureInteractionDomain,
                    tessera_protocol::journal::CapabilityUseAction::Capture,
                    &response,
                );
                response
            }
            Request::CaptureWindow { window } => {
                // Per-window pixel capture is fail-closed like CaptureOutput:
                // `control` plus an explicit CaptureWindow scope decision for
                // this exact window — never inherited through None-means-all.
                let current_scope = live_scope.resolve(handler);
                // A takeover principal must not read the physical desktop one
                // window at a time after the user has paused screen access.
                let takeover = current_scope
                    .as_ref()
                    .is_some_and(|scope| scope.asks(ActorCapability::ControlDesktop));
                let current_generation = || {
                    principal
                        .as_deref()
                        .and_then(|p| handler.desktop_generation(conn_id, p))
                };
                let mut desktop_generation = None;
                let decision = current_scope
                    .as_ref()
                    .map_or(AuthorizationDecision::Deny, |scope| {
                        scope.decide_window_capture(window)
                    });
                let via_grant = matches!(decision, AuthorizationDecision::Ask(_));
                let response = if !granted.control {
                    Response::Error {
                        message: "CaptureWindow requires the control capability".into(),
                    }
                } else if !lease_alive {
                    Response::Error {
                        message: "privileged capability lease expired".into(),
                    }
                } else if takeover && current_generation().is_none() {
                    Response::Error {
                        message: "desktop capture requires active control".into(),
                    }
                } else if !authorize(decision)
                    || (takeover && {
                        // A first-use prompt can explicitly resume control.
                        // Bind the generation after consent and before reading pixels.
                        desktop_generation = current_generation();
                        desktop_generation.is_none()
                            || !live_scope.output_authorized(handler, desktop_generation)
                    })
                {
                    Response::Error {
                        message: "out of scope".into(),
                    }
                } else {
                    match handler.capture_window(conn_id, principal.as_deref(), window) {
                        Ok(payload) if payload.capture.window == window => {
                            if let Some((_, lease_deadline)) = active_lease.as_ref() {
                                let lease_deadline = *lease_deadline;
                                if std::time::Instant::now() >= lease_deadline {
                                    Response::Error {
                                        message: "privileged capability lease expired".into(),
                                    }
                                } else if tx
                                    .send(Outbound::CaptureWindow {
                                        desktop_generation,
                                        payload,
                                        lease_deadline,
                                        scope: live_scope.clone(),
                                        via_grant,
                                    })
                                    .is_err()
                                {
                                    break;
                                } else {
                                    continue;
                                }
                            } else {
                                Response::Error {
                                    message: "privileged capability lease expired".into(),
                                }
                            }
                        }
                        Ok(payload) => Response::Error {
                            message: format!(
                                "capture handler returned window {} for requested window {}",
                                payload.capture.window.0, window.0
                            ),
                        },
                        Err(message) => Response::Error { message },
                    }
                };
                audit_capability_response(
                    handler,
                    &live_scope,
                    ActorCapability::CaptureWindow,
                    tessera_protocol::journal::CapabilityUseAction::Capture,
                    &response,
                );
                response
            }
            Request::ObserveInteractionDomain { .. }
                if negotiated_version < tessera_protocol::COMPUTER_USE_MIN_PROTOCOL_VERSION =>
            {
                Response::Error {
                    message: format!(
                        "unsupported computer-use contract: negotiated protocol v{negotiated_version}, require v{}",
                        tessera_protocol::COMPUTER_USE_MIN_PROTOCOL_VERSION
                    ),
                }
            }
            Request::ObserveInteractionDomain { interaction_domain } => {
                let current_scope = live_scope.resolve(handler);
                let authorized = current_scope.filter(|scope| {
                    granted.query
                        && authorize(
                            scope.decide_interaction_domain_observation(interaction_domain),
                        )
                });
                let response = if !granted.query {
                    Response::Error {
                        message: "ObserveInteractionDomain requires the query capability".into(),
                    }
                } else if let Some(authorized) = authorized {
                    match handler
                        .authorize_agent_interaction_domain_capture(
                            principal.as_deref(),
                            interaction_domain,
                        )
                        .and_then(|()| {
                            handler.observe_interaction_domain(
                                conn_id,
                                principal.as_deref(),
                                interaction_domain,
                            )
                        }) {
                        Ok(observation)
                            if observation.snapshot.interaction_domain == interaction_domain =>
                        {
                            if tx
                                .send(Outbound::Observation {
                                    observation,
                                    scope: live_scope.clone(),
                                    authorized,
                                })
                                .is_err()
                            {
                                break;
                            }
                            continue;
                        }
                        Ok(observation) => {
                            handler.discard_observation(
                                conn_id,
                                principal.as_deref(),
                                &observation.token,
                            );
                            Response::Error {
                                message:
                                    "observation handler returned a different InteractionDomain"
                                        .into(),
                            }
                        }
                        Err(message) => Response::Error { message },
                    }
                } else {
                    Response::Error {
                        message: "out of scope".into(),
                    }
                };
                audit_capability_response(
                    handler,
                    &live_scope,
                    ActorCapability::ObserveInteractionDomain,
                    tessera_protocol::journal::CapabilityUseAction::Observe,
                    &response,
                );
                response
            }
            Request::ActInInteractionDomain {
                intent:
                    ActorActionIntent {
                        coordinate_space: tessera_protocol::ActorCoordinateSpace::WorkspaceLocal,
                        ..
                    },
            }
            | Request::WaitForInteractionDomainChange {
                predicate: tessera_protocol::ActorWaitPredicate::WindowOpened,
                ..
            } if negotiated_version < tessera_protocol::WORKSPACE_INPUT_MIN_PROTOCOL_VERSION => {
                Response::Error {
                    message: "workspace input and window_opened require protocol v41".into(),
                }
            }
            Request::ActInInteractionDomain { .. }
                if negotiated_version < tessera_protocol::COMPUTER_USE_MIN_PROTOCOL_VERSION =>
            {
                Response::Error {
                    message: format!(
                        "unsupported computer-use contract: negotiated protocol v{negotiated_version}, require v{}",
                        tessera_protocol::COMPUTER_USE_MIN_PROTOCOL_VERSION
                    ),
                }
            }
            Request::ActInInteractionDomain { intent } => {
                let validation = intent.validate().map_err(str::to_owned);
                let current_scope = live_scope.resolve(handler);
                let mut rejection = validation.err();
                if rejection.is_none() && !granted.input {
                    rejection = Some("ActInInteractionDomain requires the input capability".into());
                }
                if rejection.is_none() && !lease_alive {
                    rejection = Some("privileged capability lease expired".into());
                }
                if rejection.is_none() {
                    rejection = match current_scope.as_ref().map(|scope| {
                        scope.decide_interaction_domain_input(intent.interaction_domain)
                    }) {
                        Some(AuthorizationDecision::Permit) => None,
                        Some(AuthorizationDecision::Deny) | None => Some("out of scope".into()),
                        Some(AuthorizationDecision::Ask(op)) => {
                            match grant_authorize(handler, conn_id, principal.as_deref(), op) {
                                Ok(true) => None,
                                Ok(false) => {
                                    Some("out of scope: the user denied this operation".into())
                                }
                                Err(message) => Some(message),
                            }
                        }
                    };
                }
                if rejection.is_none() {
                    rejection = handler
                        .authorize_agent_interaction_domain_capture(
                            principal.as_deref(),
                            intent.interaction_domain,
                        )
                        .err();
                }
                if let Some(message) = rejection {
                    if (32..=128).contains(&intent.observation.0.len()) {
                        handler.discard_observation(
                            conn_id,
                            principal.as_deref(),
                            &intent.observation,
                        );
                    }
                    let actions_truncated = intent.actions.len() > 64;
                    handler.audit_refusal(
                        conn_id,
                        principal.as_deref(),
                        JournalMutation::ActorAction {
                            action_id: None,
                            interaction_domain: intent.interaction_domain,
                            target_window: intent.target_window,
                            input: tessera_protocol::journal::audit_actor_input_actions(
                                &intent.actions.iter().take(64).cloned().collect::<Vec<_>>(),
                            ),
                            actions_truncated,
                            authority_revision: None,
                        },
                        message.clone(),
                    );
                    Response::Error { message }
                } else if let Some(scope) = current_scope {
                    let expected_interaction_domain = intent.interaction_domain;
                    let expected_target = intent.target_window;
                    let expected_actions = intent.actions.len() as u32;
                    match handler.act_in_interaction_domain(
                        conn_id,
                        principal.as_deref(),
                        scope_name.as_deref(),
                        scope,
                        intent,
                    ) {
                        super::handler::ActInInteractionDomainOutcome::Committed(receipt)
                            if receipt.action_id != 0
                                && receipt.interaction_domain == expected_interaction_domain
                                && receipt.target_window == expected_target
                                && receipt.actions_applied == expected_actions =>
                        {
                            Response::ActorActionCommitted { receipt }
                        }
                        super::handler::ActInInteractionDomainOutcome::Committed(_) => {
                            Response::Error {
                                message: "action handler returned an inconsistent receipt".into(),
                            }
                        }
                        super::handler::ActInInteractionDomainOutcome::Refused {
                            action_id,
                            refusal,
                        } => Response::ActorActionRefused { action_id, refusal },
                        super::handler::ActInInteractionDomainOutcome::Uncertain {
                            action_id,
                            applied_count,
                            reason,
                        } => Response::ActorActionUncertain {
                            action_id,
                            applied_count,
                            reason,
                        },
                        super::handler::ActInInteractionDomainOutcome::Error(message) => {
                            Response::Error { message }
                        }
                    }
                } else {
                    Response::Error {
                        message: "out of scope: named scope was revoked".into(),
                    }
                }
            }
            Request::LookupActorAction { .. }
                if negotiated_version < tessera_protocol::COMPUTER_USE_MIN_PROTOCOL_VERSION =>
            {
                Response::Error {
                    message: format!(
                        "unsupported computer-use contract: negotiated protocol v{negotiated_version}, require v{}",
                        tessera_protocol::COMPUTER_USE_MIN_PROTOCOL_VERSION
                    ),
                }
            }
            Request::LookupActorAction {
                interaction_domain,
                key,
            } => {
                let current_scope = live_scope.resolve(handler);
                let authorized = match current_scope
                    .as_ref()
                    .map(|scope| scope.decide_interaction_domain_observation(interaction_domain))
                {
                    Some(AuthorizationDecision::Permit) => true,
                    Some(AuthorizationDecision::Ask(op)) => {
                        grant_authorize(handler, conn_id, principal.as_deref(), op).unwrap_or(false)
                    }
                    _ => false,
                };
                if !granted.query {
                    Response::Error {
                        message: "LookupActorAction requires the query capability".into(),
                    }
                } else if !authorized {
                    Response::Error {
                        message: "out of scope".into(),
                    }
                } else if let Err(message) = handler.authorize_agent_interaction_domain_capture(
                    principal.as_deref(),
                    interaction_domain,
                ) {
                    Response::Error { message }
                } else if let Some(scope) = current_scope {
                    match handler.lookup_actor_action(
                        conn_id,
                        principal.as_deref(),
                        scope_name.as_deref(),
                        scope,
                        interaction_domain,
                        key,
                    ) {
                        Ok(disposition) => Response::ActorActionDisposition { disposition },
                        Err(message) => Response::Error { message },
                    }
                } else {
                    Response::Error {
                        message: "out of scope: named scope was revoked".into(),
                    }
                }
            }
            Request::WaitForInteractionDomainChange { .. }
                if negotiated_version < tessera_protocol::COMPUTER_USE_MIN_PROTOCOL_VERSION =>
            {
                Response::Error {
                    message: format!(
                        "unsupported computer-use contract: negotiated protocol v{negotiated_version}, require v{}",
                        tessera_protocol::COMPUTER_USE_MIN_PROTOCOL_VERSION
                    ),
                }
            }
            Request::WaitForInteractionDomainChange {
                interaction_domain,
                after_cursor,
                predicate,
                timeout_ms,
            } => {
                let current_scope = live_scope.resolve(handler);
                let authorized = current_scope.as_ref().is_some_and(|scope| {
                    granted.query
                        && authorize(
                            scope.decide_interaction_domain_observation(interaction_domain),
                        )
                        && (!predicate.requires_pixel_grant()
                            || authorize(
                                scope.decide_interaction_domain_capture(interaction_domain),
                            ))
                });
                if !granted.query {
                    Response::Error {
                        message: "WaitForInteractionDomainChange requires the query capability"
                            .into(),
                    }
                } else if !authorized {
                    Response::Error {
                        message: "out of scope".into(),
                    }
                } else if let Err(message) = handler.authorize_agent_interaction_domain_capture(
                    principal.as_deref(),
                    interaction_domain,
                ) {
                    Response::Error { message }
                } else if let Some(scope) = current_scope {
                    match handler.wait_for_interaction_domain_change(
                        conn_id,
                        principal.as_deref(),
                        scope_name.as_deref(),
                        scope.clone(),
                        interaction_domain,
                        after_cursor,
                        predicate.clone(),
                        timeout_ms,
                    ) {
                        Ok(outcome) => {
                            let delivery = writer::ActorWaitDelivery {
                                binding: live_scope.clone(),
                                authorized: scope,
                                domain: interaction_domain,
                                predicate,
                                outcome,
                            };
                            if tx.send(Outbound::ActorWait(delivery)).is_err() {
                                break;
                            }
                            continue;
                        }
                        Err(message) => Response::Error { message },
                    }
                } else {
                    Response::Error {
                        message: "out of scope: named scope was revoked".into(),
                    }
                }
            }
            Request::StreamOutputStart {
                max_fps,
                target,
                dmabuf,
                cursor,
            } => {
                // Fail-closed exactly like CaptureOutput: `control`, a live
                // lease, and an explicit StreamOutput op in the granted
                // scope — never inherited through None-means-all (ADR-0052).
                let current_scope = live_scope.resolve(handler);
                let op_allowed = current_scope
                    .as_ref()
                    .is_some_and(|scope| scope_permits_stream(handler, scope, &target));
                let response = if !granted.control {
                    Response::Error {
                        message: "StreamOutputStart requires the control capability".into(),
                    }
                } else if !lease_alive {
                    Response::Error {
                        message: "privileged capability lease expired".into(),
                    }
                } else if !op_allowed {
                    Response::Error {
                        message: "out of scope".into(),
                    }
                } else if !handler.capture_security_active() {
                    Response::Error {
                        message: "session is locked or inactive".into(),
                    }
                } else {
                    // The zero-copy transport requires an explicit opt-in at
                    // protocol 25 or later: a client that did not opt in must
                    // never receive a dmabuf announcement, or its framing
                    // desynchronizes.
                    let allow_dmabuf = dmabuf == Some(true) && version >= 25;
                    let cursor = cursor.unwrap_or_default();
                    match handler.stream_output_start(
                        conn_id,
                        max_fps,
                        target.clone(),
                        allow_dmabuf,
                        cursor,
                    ) {
                        Ok(info) => {
                            streams.lock().unwrap_or_else(|e| e.into_inner()).insert(
                                info.stream_id,
                                StreamLane {
                                    conn_id,
                                    tx: tx.clone(),
                                    scope: live_scope.clone(),
                                    target,
                                    version,
                                    lease_deadline: Arc::clone(&lease_deadline_shared),
                                    queued: Arc::new(AtomicU32::new(0)),
                                },
                            );
                            match info.slots {
                                Some(table) => {
                                    let slots = table.fds.len() as u32;
                                    let slot_stride = table.stride;
                                    let slot_bytes = table.byte_len;
                                    stream_start_table = Some(table);
                                    Response::StreamOutputStarted {
                                        stream_id: info.stream_id,
                                        width: info.width,
                                        height: info.height,
                                        format: info.format,
                                        slots: Some(slots),
                                        slot_stride: Some(slot_stride),
                                        slot_bytes: Some(slot_bytes),
                                    }
                                }
                                None => Response::StreamOutputStarted {
                                    stream_id: info.stream_id,
                                    width: info.width,
                                    height: info.height,
                                    format: info.format,
                                    slots: None,
                                    slot_stride: None,
                                    slot_bytes: None,
                                },
                            }
                        }
                        Err(message) => Response::Error { message },
                    }
                };
                audit_capability_response(
                    handler,
                    &live_scope,
                    ActorCapability::StreamOutput,
                    tessera_protocol::journal::CapabilityUseAction::Start,
                    &response,
                );
                response
            }
            Request::StreamBufferRelease { stream_id, slot } => {
                // A connection may release slots only of a stream it owns
                // (same ownership rule as StreamOutputStop). Releases arrive
                // per consumed frame, so they are deliberately not journaled.
                let owned = streams
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&stream_id)
                    .is_some_and(|lane| lane.conn_id == conn_id);
                if owned {
                    handler.stream_buffer_release(stream_id, slot);
                    Response::StreamBufferReleased { stream_id, slot }
                } else {
                    Response::Error {
                        message: format!("unknown stream {stream_id}"),
                    }
                }
            }
            Request::StreamOutputStop { stream_id } => {
                // A connection may stop only a stream it owns.
                let owned = streams
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&stream_id)
                    .is_some_and(|lane| lane.conn_id == conn_id);
                let response = if owned {
                    streams
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&stream_id);
                    handler.stream_output_stop(stream_id);
                    Response::StreamOutputStopped { stream_id }
                } else {
                    Response::Error {
                        message: format!("unknown stream {stream_id}"),
                    }
                };
                audit_capability_response(
                    handler,
                    &live_scope,
                    ActorCapability::StreamOutput,
                    tessera_protocol::journal::CapabilityUseAction::Stop,
                    &response,
                );
                response
            }
            Request::StreamOutputRenegotiate {
                stream_id,
                max_fps,
                dmabuf,
            } => {
                let target = {
                    let guard = streams.lock().unwrap_or_else(|e| e.into_inner());
                    guard
                        .get(&stream_id)
                        .filter(|lane| lane.conn_id == conn_id)
                        .map(|lane| lane.target.clone())
                };
                let current_scope = live_scope.resolve(handler);
                let op_allowed = target.as_ref().is_some_and(|target| {
                    current_scope
                        .as_ref()
                        .is_some_and(|scope| scope_permits_stream(handler, scope, target))
                });
                let response = if !granted.control {
                    Response::Error {
                        message: "StreamOutputRenegotiate requires the control capability".into(),
                    }
                } else if !lease_alive {
                    Response::Error {
                        message: "privileged capability lease expired".into(),
                    }
                } else if target.is_none() {
                    Response::Error {
                        message: format!("unknown stream {stream_id}"),
                    }
                } else if !op_allowed {
                    Response::Error {
                        message: "out of scope".into(),
                    }
                } else if !handler.capture_security_active() {
                    Response::Error {
                        message: "session is locked or inactive".into(),
                    }
                } else {
                    let allow_dmabuf = dmabuf == Some(true) && version >= 25;
                    match handler.stream_output_renegotiate(
                        conn_id,
                        stream_id,
                        max_fps,
                        allow_dmabuf,
                    ) {
                        Ok(info) => {
                            if let Some(lane) = streams
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .get_mut(&stream_id)
                            {
                                lane.queued.store(0, Ordering::Release);
                            }
                            match info.slots {
                                Some(table) => {
                                    let slots = table.fds.len() as u32;
                                    let slot_stride = table.stride;
                                    let slot_bytes = table.byte_len;
                                    stream_start_table = Some(table);
                                    Response::StreamOutputStarted {
                                        stream_id: info.stream_id,
                                        width: info.width,
                                        height: info.height,
                                        format: info.format,
                                        slots: Some(slots),
                                        slot_stride: Some(slot_stride),
                                        slot_bytes: Some(slot_bytes),
                                    }
                                }
                                None => Response::StreamOutputStarted {
                                    stream_id: info.stream_id,
                                    width: info.width,
                                    height: info.height,
                                    format: info.format,
                                    slots: None,
                                    slot_stride: None,
                                    slot_bytes: None,
                                },
                            }
                        }
                        Err(message) => Response::Error { message },
                    }
                };
                audit_capability_response(
                    handler,
                    &live_scope,
                    ActorCapability::StreamOutput,
                    tessera_protocol::journal::CapabilityUseAction::Start,
                    &response,
                );
                response
            }
            Request::CreateVirtualOutput { spec } => {
                let current_scope = live_scope.resolve(handler);
                let required_cap = if spec.persistent {
                    ActorCapability::PersistVirtualOutput
                } else {
                    ActorCapability::ManageVirtualOutput
                };
                let op_allowed = current_scope.as_ref().is_some_and(|scope| {
                    scope.pregrants(required_cap)
                        || (!spec.persistent
                            && scope.pregrants(ActorCapability::PersistVirtualOutput))
                });
                let response = if !lease_alive {
                    Response::Error {
                        message: "privileged capability lease expired".into(),
                    }
                } else if !op_allowed {
                    Response::Error {
                        message: "out of scope".into(),
                    }
                } else if let Err(reason) = spec.validate() {
                    Response::Error {
                        message: reason.into(),
                    }
                } else if !handler.capture_security_active() {
                    Response::Error {
                        message: "session is locked or inactive".into(),
                    }
                } else {
                    match handler.create_virtual_output(conn_id, spec) {
                        Ok(output) => Response::VirtualOutputCreated { output },
                        Err(message) => Response::Error { message },
                    }
                };
                audit_capability_response(
                    handler,
                    &live_scope,
                    required_cap,
                    tessera_protocol::journal::CapabilityUseAction::Apply,
                    &response,
                );
                response
            }
            Request::ResizeVirtualOutput {
                connector,
                mode,
                scale,
                logical_origin,
            } => {
                let current_scope = live_scope.resolve(handler);
                let op_allowed = current_scope.as_ref().is_some_and(|scope| {
                    scope.pregrants(ActorCapability::ManageVirtualOutput)
                        || scope.pregrants(ActorCapability::PersistVirtualOutput)
                });
                let check_scale = scale.unwrap_or(tessera_desktop::output::Scale::IDENTITY);
                let response = if !granted.control {
                    Response::Error {
                        message: "ResizeVirtualOutput requires the control capability".into(),
                    }
                } else if !lease_alive {
                    Response::Error {
                        message: "privileged capability lease expired".into(),
                    }
                } else if !op_allowed {
                    Response::Error {
                        message: "out of scope".into(),
                    }
                } else if !tessera_desktop::output::valid_virtual_connector_name(&connector) {
                    Response::Error {
                        message: "virtual output connector must match VIRTUAL-<name>".into(),
                    }
                } else if let Err(reason) =
                    tessera_desktop::output::validate_virtual_output_mode_and_scale(
                        mode,
                        check_scale,
                    )
                {
                    Response::Error {
                        message: reason.into(),
                    }
                } else if !handler.capture_security_active() {
                    Response::Error {
                        message: "session is locked or inactive".into(),
                    }
                } else {
                    match handler.resize_virtual_output(
                        conn_id,
                        connector,
                        mode,
                        scale,
                        logical_origin,
                    ) {
                        Ok(output) => Response::VirtualOutputResized { output },
                        Err(message) => Response::Error { message },
                    }
                };
                audit_capability_response(
                    handler,
                    &live_scope,
                    ActorCapability::ManageVirtualOutput,
                    tessera_protocol::journal::CapabilityUseAction::Apply,
                    &response,
                );
                response
            }
            Request::DestroyVirtualOutput { connector } => {
                let current_scope = live_scope.resolve(handler);
                let op_allowed = current_scope.as_ref().is_some_and(|scope| {
                    scope.pregrants(ActorCapability::ManageVirtualOutput)
                        || scope.pregrants(ActorCapability::PersistVirtualOutput)
                });
                let response = if !granted.control {
                    Response::Error {
                        message: "DestroyVirtualOutput requires the control capability".into(),
                    }
                } else if !lease_alive {
                    Response::Error {
                        message: "privileged capability lease expired".into(),
                    }
                } else if !op_allowed {
                    Response::Error {
                        message: "out of scope".into(),
                    }
                } else if !tessera_desktop::output::valid_virtual_connector_name(&connector) {
                    Response::Error {
                        message: "virtual output connector must match VIRTUAL-<name>".into(),
                    }
                } else {
                    match handler.destroy_virtual_output(conn_id, connector) {
                        Ok(connector) => Response::VirtualOutputDestroyed { connector },
                        Err(message) => Response::Error { message },
                    }
                };
                audit_capability_response(
                    handler,
                    &live_scope,
                    ActorCapability::ManageVirtualOutput,
                    tessera_protocol::journal::CapabilityUseAction::Apply,
                    &response,
                );
                response
            }
            Request::SetIdleInhibit { inhibit } => {
                // Fail-closed exactly like StreamOutputStart: `control`, a
                // live lease, and an explicit IdleInhibit op in the granted
                // scope — never inherited through None-means-all (ADR-0075).
                let current_scope = live_scope.resolve(handler);
                let op_allowed = current_scope.as_ref().is_some_and(|scope| {
                    scope
                        .ops
                        .as_ref()
                        .is_some_and(|ops| ops.contains(&ActorCapability::IdleInhibit))
                });
                let response = if !granted.control {
                    Response::Error {
                        message: "SetIdleInhibit requires the control capability".into(),
                    }
                } else if !lease_alive {
                    Response::Error {
                        message: "privileged capability lease expired".into(),
                    }
                } else if !op_allowed {
                    Response::Error {
                        message: "out of scope".into(),
                    }
                } else {
                    match handler.set_idle_inhibit(conn_id, inhibit) {
                        Ok(inhibited) => {
                            idle_inhibited = inhibited;
                            Response::IdleInhibitSet { inhibited }
                        }
                        Err(message) => Response::Error { message },
                    }
                };
                audit_capability_response(
                    handler,
                    &live_scope,
                    ActorCapability::IdleInhibit,
                    if inhibit {
                        tessera_protocol::journal::CapabilityUseAction::Enable
                    } else {
                        tessera_protocol::journal::CapabilityUseAction::Disable
                    },
                    &response,
                );
                response
            }
            Request::SimulateUserActivity => {
                // Fail-closed behind the exact same IdleInhibit scope gate as
                // SetIdleInhibit so only authorized idle bridges may reset
                // compositor inactivity timers (ADR-0271).
                let current_scope = live_scope.resolve(handler);
                let op_allowed = current_scope.as_ref().is_some_and(|scope| {
                    scope
                        .ops
                        .as_ref()
                        .is_some_and(|ops| ops.contains(&ActorCapability::IdleInhibit))
                });
                let response = if !granted.control {
                    Response::Error {
                        message: "SimulateUserActivity requires the control capability".into(),
                    }
                } else if !lease_alive {
                    Response::Error {
                        message: "privileged capability lease expired".into(),
                    }
                } else if !op_allowed {
                    Response::Error {
                        message: "out of scope".into(),
                    }
                } else {
                    match handler.simulate_user_activity(conn_id) {
                        Ok(()) => Response::UserActivitySimulated,
                        Err(message) => Response::Error { message },
                    }
                };
                audit_capability_response(
                    handler,
                    &live_scope,
                    ActorCapability::IdleInhibit,
                    tessera_protocol::journal::CapabilityUseAction::Apply,
                    &response,
                );
                response
            }
            Request::PickTarget { kind } => {
                // Fail-closed exactly like StreamOutputStart (ADR-0054):
                // `control`, a live lease, and an explicit PickTarget op in
                // the granted scope — never inherited — plus the lock/VT
                // gate, since a pick presents and reads screen content. The
                // user's click is the interactive half of the authorization.
                let current_scope = live_scope.resolve(handler);
                let op_allowed = current_scope.as_ref().is_some_and(|scope| {
                    scope
                        .ops
                        .as_ref()
                        .is_some_and(|ops| ops.contains(&ActorCapability::PickTarget))
                });
                let response = if !granted.control {
                    Response::Error {
                        message: "PickTarget requires the control capability".into(),
                    }
                } else if !lease_alive {
                    Response::Error {
                        message: "privileged capability lease expired".into(),
                    }
                } else if !op_allowed {
                    Response::Error {
                        message: "out of scope".into(),
                    }
                } else if !handler.capture_security_active() {
                    Response::Error {
                        message: "session is locked or inactive".into(),
                    }
                } else {
                    match handler.pick_target(conn_id, kind) {
                        Ok(result) => {
                            // The pick blocked on user interaction; policy may
                            // have changed meanwhile, so re-check before
                            // delivering the picked content (ADR-0054).
                            let scope_still_allows =
                                live_scope.resolve(handler).is_some_and(|scope| {
                                    scope.ops.as_ref().is_some_and(|ops| {
                                        ops.contains(&ActorCapability::PickTarget)
                                    })
                                });
                            if !scope_still_allows {
                                Response::Error {
                                    message: "out of scope before pick delivery".into(),
                                }
                            } else if active_lease
                                .as_ref()
                                .is_some_and(|(_, deadline)| std::time::Instant::now() >= *deadline)
                            {
                                Response::Error {
                                    message: "privileged capability lease expired".into(),
                                }
                            } else {
                                Response::Picked { result }
                            }
                        }
                        Err(message) => Response::Error { message },
                    }
                };
                audit_capability_response(
                    handler,
                    &live_scope,
                    ActorCapability::PickTarget,
                    tessera_protocol::journal::CapabilityUseAction::Pick,
                    &response,
                );
                response
            }
            Request::PickApp {
                choices,
                subject,
                last_choice,
            } => {
                // Fail-closed like the other interactive prompts: `control`, a live lease,
                // an explicit PickApp op (never inherited), the lock/VT gate,
                // and a scope+lease re-check before delivery.
                let current_scope = live_scope.resolve(handler);
                let op_allowed = current_scope.as_ref().is_some_and(|scope| {
                    scope
                        .ops
                        .as_ref()
                        .is_some_and(|ops| ops.contains(&ActorCapability::PickApp))
                });
                let request_valid =
                    valid_app_pick_request(&choices, subject.as_deref(), last_choice.as_deref());
                let response = if !granted.control {
                    Response::Error {
                        message: "PickApp requires the control capability".into(),
                    }
                } else if !lease_alive {
                    Response::Error {
                        message: "privileged capability lease expired".into(),
                    }
                } else if !op_allowed {
                    Response::Error {
                        message: "out of scope".into(),
                    }
                } else if !request_valid {
                    Response::Error {
                            message: "application picker request is empty, oversized, duplicate, or inconsistent".into(),
                        }
                } else if !handler.capture_security_active() {
                    Response::Error {
                        message: "session is locked or inactive".into(),
                    }
                } else {
                    match handler.pick_app(conn_id, choices, subject, last_choice) {
                        Ok(result) => {
                            let scope_still_allows =
                                live_scope.resolve(handler).is_some_and(|scope| {
                                    scope
                                        .ops
                                        .as_ref()
                                        .is_some_and(|ops| ops.contains(&ActorCapability::PickApp))
                                });
                            if !scope_still_allows {
                                Response::Error {
                                    message: "out of scope before pick delivery".into(),
                                }
                            } else if active_lease
                                .as_ref()
                                .is_some_and(|(_, deadline)| std::time::Instant::now() >= *deadline)
                            {
                                Response::Error {
                                    message: "privileged capability lease expired".into(),
                                }
                            } else {
                                Response::AppPicked { result }
                            }
                        }
                        Err(message) => Response::Error { message },
                    }
                };
                audit_capability_response(
                    handler,
                    &live_scope,
                    ActorCapability::PickApp,
                    tessera_protocol::journal::CapabilityUseAction::Pick,
                    &response,
                );
                response
            }
            Request::PromptSecret {
                resource_grant,
                title,
                reason,
            } => {
                // Fail-closed like the other interactive prompts: `control`, a live lease,
                // an explicit PromptSecret op (never inherited), the lock/VT
                // gate, and a scope+lease re-check before delivery.
                let current_scope = live_scope.resolve(handler);
                let op_allowed = current_scope.as_ref().is_some_and(|scope| {
                    scope
                        .ops
                        .as_ref()
                        .is_some_and(|ops| ops.contains(&ActorCapability::PromptSecret))
                });
                let prompt_valid = bounded_text(&title, 256, false)
                    && reason
                        .as_deref()
                        .is_none_or(|value| bounded_text(value, 256, true));
                let response = if !granted.control {
                    Response::Error {
                        message: "PromptSecret requires the control capability".into(),
                    }
                } else if !lease_alive {
                    Response::Error {
                        message: "privileged capability lease expired".into(),
                    }
                } else if !op_allowed {
                    Response::Error {
                        message: "out of scope".into(),
                    }
                } else if !prompt_valid {
                    Response::Error {
                        message: "secret prompt labels are empty, oversized, or contain NUL".into(),
                    }
                } else if !handler.capture_security_active() {
                    Response::Error {
                        message: "session is locked or inactive".into(),
                    }
                } else {
                    let resource = tessera_authority::authority::ActorResource::secret_prompt(
                        &title,
                        reason.as_deref(),
                    );
                    match handler.consume_resource_grant(
                        session.id,
                        principal.as_deref(),
                        &resource_grant,
                        &resource,
                    ) {
                        Err(message) => {
                            audit_resource_grant_refusal(
                                handler,
                                conn_id,
                                principal.as_deref(),
                                session.id,
                                tessera_protocol::journal::ResourceGrantAttemptAction::Consume,
                                Some(&resource),
                            );
                            Response::Error { message }
                        }
                        Ok(_) => match handler.prompt_secret(conn_id, title, reason) {
                            Ok(result) => {
                                let scope_still_allows =
                                    live_scope.resolve(handler).is_some_and(|scope| {
                                        scope.ops.as_ref().is_some_and(|ops| {
                                            ops.contains(&ActorCapability::PromptSecret)
                                        })
                                    });
                                if !scope_still_allows {
                                    Response::Error {
                                        message: "out of scope before prompt delivery".into(),
                                    }
                                } else if active_lease.as_ref().is_some_and(|(_, deadline)| {
                                    std::time::Instant::now() >= *deadline
                                }) {
                                    Response::Error {
                                        message: "privileged capability lease expired".into(),
                                    }
                                } else {
                                    Response::SecretPrompted { result }
                                }
                            }
                            Err(message) => Response::Error { message },
                        },
                    }
                };
                audit_capability_response(
                    handler,
                    &live_scope,
                    ActorCapability::PromptSecret,
                    tessera_protocol::journal::CapabilityUseAction::Prompt,
                    &response,
                );
                response
            }
            Request::PickConfirm {
                title,
                body,
                accept_label,
                remember_label,
            } => {
                // Fail-closed exactly like the other picks: `control`, a
                // live lease, an explicit PickConfirm op (never
                // inherited), the lock/VT gate, and a scope+lease
                // re-check before delivery.
                let current_scope = live_scope.resolve(handler);
                let op_allowed = current_scope.as_ref().is_some_and(|scope| {
                    scope
                        .ops
                        .as_ref()
                        .is_some_and(|ops| ops.contains(&ActorCapability::PickConfirm))
                });
                let prompt_valid = bounded_text(&title, 256, false)
                    && bounded_text(&body, 4_096, false)
                    && accept_label
                        .as_deref()
                        .is_none_or(|value| bounded_text(value, 128, false))
                    && remember_label
                        .as_deref()
                        .is_none_or(|value| bounded_text(value, 128, false));
                let response = if !granted.control {
                    Response::Error {
                        message: "PickConfirm requires the control capability".into(),
                    }
                } else if !lease_alive {
                    Response::Error {
                        message: "privileged capability lease expired".into(),
                    }
                } else if !op_allowed {
                    Response::Error {
                        message: "out of scope".into(),
                    }
                } else if !prompt_valid {
                    Response::Error {
                        message: "confirmation labels are empty, oversized, or contain NUL".into(),
                    }
                } else if !handler.capture_security_active() {
                    Response::Error {
                        message: "session is locked or inactive".into(),
                    }
                } else {
                    match handler.pick_confirm(conn_id, title, body, accept_label, remember_label) {
                        Ok(result) => {
                            let scope_still_allows =
                                live_scope.resolve(handler).is_some_and(|scope| {
                                    scope.ops.as_ref().is_some_and(|ops| {
                                        ops.contains(&ActorCapability::PickConfirm)
                                    })
                                });
                            if !scope_still_allows {
                                Response::Error {
                                    message: "out of scope before confirm delivery".into(),
                                }
                            } else if active_lease
                                .as_ref()
                                .is_some_and(|(_, deadline)| std::time::Instant::now() >= *deadline)
                            {
                                Response::Error {
                                    message: "privileged capability lease expired".into(),
                                }
                            } else {
                                Response::ConfirmPicked { result }
                            }
                        }
                        Err(message) => Response::Error { message },
                    }
                };
                audit_capability_response(
                    handler,
                    &live_scope,
                    ActorCapability::PickConfirm,
                    tessera_protocol::journal::CapabilityUseAction::Pick,
                    &response,
                );
                response
            }
            Request::SetWallpaper { path } => {
                // Mutation gate: `control`, a live lease, an explicit
                // SetWallpaper op (never inherited), and the lock/VT
                // gate. The reply is the main loop's authoritative
                // decode-and-swap receipt.
                let current_scope = live_scope.resolve(handler);
                let op_allowed = current_scope.as_ref().is_some_and(|scope| {
                    scope
                        .ops
                        .as_ref()
                        .is_some_and(|ops| ops.contains(&ActorCapability::SetWallpaper))
                });
                let path_valid = valid_wallpaper_path(&path);
                let response = if !granted.control {
                    Response::Error {
                        message: "SetWallpaper requires the control capability".into(),
                    }
                } else if !lease_alive {
                    Response::Error {
                        message: "privileged capability lease expired".into(),
                    }
                } else if !op_allowed {
                    Response::Error {
                        message: "out of scope".into(),
                    }
                } else if !path_valid {
                    Response::Error {
                        message:
                            "wallpaper path must be bounded, absolute, and lexically normalized"
                                .into(),
                    }
                } else if !handler.capture_security_active() {
                    Response::Error {
                        message: "session is locked or inactive".into(),
                    }
                } else {
                    match handler.set_wallpaper(conn_id, path) {
                        Ok(()) => Response::WallpaperSet {},
                        Err(message) => Response::Error { message },
                    }
                };
                audit_capability_response(
                    handler,
                    &live_scope,
                    ActorCapability::SetWallpaper,
                    tessera_protocol::journal::CapabilityUseAction::Apply,
                    &response,
                );
                response
            }
        };
        let outbound = match stream_start_table {
            Some(table) => Outbound::StreamStarted {
                response: resp,
                table,
            },
            None => Outbound::Response(resp),
        };
        if tx.send(outbound).is_err() {
            break;
        }
    }
    (sub_id, journal_sub_id, idle_inhibited)
}
