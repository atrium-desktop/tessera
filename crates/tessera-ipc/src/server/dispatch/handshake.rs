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
            | LOCAL_NORA_SCOPE
    )
}

pub(super) fn perform<'a, H: Handler>(
    read: &mut UnixStream,
    tx: &'a SyncSender<Outbound>,
    handler: &'a H,
    subs: &'a Mutex<HashMap<SubId, SubscriptionLane>>,
    journal_subs: &'a Mutex<HashMap<SubId, SubscriptionLane>>,
    streams: &'a Mutex<HashMap<u64, StreamLane>>,
    next_sub: &'a AtomicU64,
    next_lease: &AtomicU64,
    shutdown: &'a Arc<UnixStream>,
    conn_id: u64,
    peer_pid: u32,
) -> Option<DispatchCtx<'a, H>> {
    let (
        granted,
        granted_scope,
        scope_name,
        active_lease,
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
                return None;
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
                return None;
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
                            return None;
                        }
                    }
                    match handler.resolve_scope(name) {
                        Some(scope) => Some(scope),
                        None => {
                            let _ = tx.send(Outbound::Response(Response::Error {
                                message: format!("unknown scope '{name}'"),
                            }));
                            return None;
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
                                return None;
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
                    return None;
                };
                if !(MIN_LEASE_MS..=MAX_LEASE_MS).contains(&requested.ttl_ms) {
                    let _ = tx.send(Outbound::Response(Response::Error {
                        message: format!(
                            "lease ttl must be between {MIN_LEASE_MS} and {MAX_LEASE_MS} ms"
                        ),
                    }));
                    return None;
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
                    return None;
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
            return None;
        }
        Err(_) => return None,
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
            return None;
        }
    };
    if read
        .set_read_timeout(Some(std::time::Duration::from_millis(
            session.idle_timeout_ms,
        )))
        .is_err()
    {
        return None;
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
        return None;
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
    Some(DispatchCtx {
        tx,
        handler,
        subs,
        journal_subs,
        streams,
        next_sub,
        shutdown,
        conn_id,
        peer_pid,
        granted,
        scope_name,
        active_lease,
        lease_deadline_shared,
        principal,
        live_scope,
        session,
        client_version: version,
        negotiated_version,
        sub_id: None,
        journal_sub_id: None,
        idle_inhibited: false,
    })
}
