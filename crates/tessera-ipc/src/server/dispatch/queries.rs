use super::*;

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

pub(super) fn get_windows<H: Handler>(ctx: &DispatchCtx<'_, H>, all: bool) -> Response {
    if ctx.granted.query
        && let Some(scope) = ctx.live_scope.resolve(ctx.handler)
        && scope.permits_observation(ActorCapability::ObserveWindows)
    {
        let windows = if all {
            ctx.handler.all_windows()
        } else {
            ctx.handler.windows()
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

pub(super) fn get_workspaces<H: Handler>(ctx: &DispatchCtx<'_, H>) -> Response {
    if ctx.granted.query
        && let Some(scope) = ctx.live_scope.resolve(ctx.handler)
        && scope.permits_observation(ActorCapability::ObserveWorkspaces)
    {
        Response::Workspaces {
            snapshot: filter_workspaces(ctx.handler.workspaces(), &scope),
        }
    } else {
        Response::Error {
            message: "GetWorkspaces requires query and a live scope".into(),
        }
    }
}

pub(super) fn get_notifications<H: Handler>(ctx: &DispatchCtx<'_, H>) -> Response {
    let scope = ctx.live_scope.resolve(ctx.handler);
    if ctx.granted.query
        && scope
            .as_ref()
            .is_some_and(|scope| scope.permits_observation(ActorCapability::ObserveNotifications))
    {
        Response::Notifications {
            notifications: ctx.handler.notifications(),
        }
    } else {
        Response::Error {
            message: "GetNotifications requires the query capability".into(),
        }
    }
}

pub(super) fn get_outputs<H: Handler>(ctx: &DispatchCtx<'_, H>) -> Response {
    let outputs = ctx
        .granted
        .query
        .then(|| permitted_outputs(ctx.handler, &ctx.live_scope))
        .flatten();
    match outputs {
        Some(outputs) => Response::Outputs { outputs },
        None => Response::Error {
            message: "GetOutputs requires the query capability".into(),
        },
    }
}

pub(super) fn enumerate_outputs<H: Handler>(ctx: &DispatchCtx<'_, H>) -> Response {
    // Capture-addressing metadata (version 29, ADR-0126): gated
    // like GetOutputs, but the reply carries only the lean
    // connector/primary/physical-rect fields.
    let outputs = ctx
        .granted
        .query
        .then(|| permitted_outputs(ctx.handler, &ctx.live_scope))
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

pub(super) fn get_journal<H: Handler>(
    ctx: &DispatchCtx<'_, H>,
    since: u64,
    topics: Option<Vec<tessera_protocol::journal::EventTopic>>,
) -> Response {
    if ctx.granted.query
        && let Some(scope) = ctx.live_scope.resolve(ctx.handler)
        && scope.permits_observation(ActorCapability::ObserveJournal)
    {
        let mut snapshot = filter_journal(
            ctx.handler.journal_since(since),
            &scope,
            ctx.principal.as_deref(),
        );
        snapshot
            .entries
            .retain(|entry| journal_decodable(entry, ctx.negotiated_version));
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

pub(super) fn get_interaction_domains<H: Handler>(ctx: &DispatchCtx<'_, H>) -> Response {
    if ctx.granted.query
        && let Some(scope) = ctx.live_scope.resolve(ctx.handler)
        && may_list_domains(&scope, ctx.principal.as_deref())
    {
        Response::InteractionDomains {
            snapshot: filter_interaction_domains(
                ctx.handler.interaction_domains(),
                &scope,
                ctx.principal.as_deref(),
            ),
        }
    } else {
        Response::Error {
            message: "GetInteractionDomains requires the query capability".into(),
        }
    }
}

pub(super) fn get_agent_principals<H: Handler>(
    ctx: &DispatchCtx<'_, H>,
    state: &RequestCtx<'_>,
) -> Response {
    if state.can_read_policy {
        let mut principals = ctx.handler.agent_principals();
        if ctx.negotiated_version < tessera_protocol::SOUND_SETTINGS_VERSION {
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

pub(super) fn observe<H: Handler>(ctx: &DispatchCtx<'_, H>) -> Response {
    let scope = ctx.live_scope.resolve(ctx.handler);
    if !ctx.granted.query {
        Response::Error {
            message: "Observe requires the query capability".into(),
        }
    } else if let Some(scope) = scope.as_ref() {
        let observe = |op| scope.permits_observation(op);
        let windows = observe(ActorCapability::ObserveWindows)
            .then(|| filter_windows(ctx.handler.windows(), scope));
        let workspaces = observe(ActorCapability::ObserveWorkspaces)
            .then(|| filter_workspaces(ctx.handler.workspaces(), scope));
        let outputs = observe(ActorCapability::ObserveOutputs)
            .then(|| permitted_outputs(ctx.handler, &ctx.live_scope))
            .flatten();
        let notifications =
            observe(ActorCapability::ObserveNotifications).then(|| ctx.handler.notifications());
        let interaction_domains = may_list_domains(scope, ctx.principal.as_deref()).then(|| {
            filter_interaction_domains(
                ctx.handler.interaction_domains(),
                scope,
                ctx.principal.as_deref(),
            )
        });
        let journal_cursor = observe(ActorCapability::ObserveJournal).then(|| {
            let snapshot = ctx.handler.journal_since(u64::MAX);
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

pub(super) fn get_connection_state<H: Handler>(ctx: &DispatchCtx<'_, H>) -> Response {
    // The connection's own grant is never sensitive to itself;
    // the scope is re-resolved so administrative ceiling changes
    // are visible without reconnecting (ADR-0125).
    Response::ConnectionState {
        caps: ctx.granted,
        scope: wire_scope(
            ctx.live_scope.resolve(ctx.handler).unwrap_or_default(),
            ctx.negotiated_version,
        ),
        lease: ctx.active_lease.as_ref().map(|(grant, _)| *grant),
        session: Some(ctx.session.clone()),
    }
}

pub(super) fn get_agent_grants<H: Handler>(
    ctx: &DispatchCtx<'_, H>,
    state: &RequestCtx<'_>,
    filter: Option<String>,
) -> Response {
    if filter
        .as_deref()
        .is_some_and(|principal| !valid_principal_id(principal))
    {
        Response::Error {
            message: "invalid Actor principal".into(),
        }
    } else if state.can_read_policy {
        let mut grants = ctx.handler.agent_grants(filter.as_deref());
        if ctx.negotiated_version < tessera_protocol::SOUND_SETTINGS_VERSION {
            grants.retain(|grant| grant.op != ActorCapability::WriteSettingsSounds);
        }
        Response::AgentGrants { grants }
    } else {
        Response::Error {
            message: "GetAgentGrants requires the ReadPolicy capability".into(),
        }
    }
}

pub(super) fn get_settings<H: Handler>(ctx: &DispatchCtx<'_, H>) -> Response {
    let scope = ctx.live_scope.resolve(ctx.handler);
    if ctx.granted.query
        && scope
            .as_ref()
            .is_some_and(|scope| scope.permits_observation(ActorCapability::ObserveSettings))
    {
        Response::Settings {
            snapshot: ctx.handler.settings(),
        }
    } else {
        Response::Error {
            message: "GetSettings requires the query capability".into(),
        }
    }
}

pub(super) fn get_system_status<H: Handler>(ctx: &DispatchCtx<'_, H>) -> Response {
    let scope = ctx.live_scope.resolve(ctx.handler);
    if ctx.granted.query
        && scope
            .as_ref()
            .is_some_and(|scope| scope.permits_observation(ActorCapability::ObserveSystem))
    {
        Response::SystemStatus {
            snapshot: ctx.handler.system_status(),
        }
    } else {
        Response::Error {
            message: "GetSystemStatus requires the query capability".into(),
        }
    }
}

pub(super) fn get_frame_stats<H: Handler>(ctx: &DispatchCtx<'_, H>) -> Response {
    let scope = ctx.live_scope.resolve(ctx.handler);
    if ctx.granted.query
        && scope
            .as_ref()
            .is_some_and(|scope| scope.permits_observation(ActorCapability::ObserveSystem))
    {
        Response::FrameStats {
            snapshot: ctx.handler.frame_stats(),
        }
    } else {
        Response::Error {
            message: "GetFrameStats requires the query capability".into(),
        }
    }
}
