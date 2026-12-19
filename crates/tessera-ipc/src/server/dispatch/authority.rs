use super::*;
use tessera_authority::authority::{ActorResource, ResourceGrantId};

pub(super) fn request_resource_grant<H: Handler>(
    ctx: &DispatchCtx<'_, H>,
    state: &RequestCtx<'_>,
    resource: ActorResource,
    ttl_ms: u64,
    uses: u32,
) -> Response {
    let audit_resource = resource.clone();
    let current_scope = ctx.live_scope.resolve(ctx.handler);
    let capability = resource.required_capability();
    let decision = current_scope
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
    let response = if !ctx.granted.control {
        Response::Error {
            message: "resource grants require the control capability".into(),
        }
    } else if !state.lease_alive {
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
        let confirm_exact_resource = matches!(
            resource,
            tessera_authority::authority::ActorResource::PaymentRequest { .. }
        ) || matches!(decision, AuthorizationDecision::Ask(_));
        match ctx.handler.issue_resource_grant(
            ctx.session.id,
            ctx.principal.as_deref(),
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
            ctx.handler,
            ctx.conn_id,
            ctx.principal.as_deref(),
            ctx.session.id,
            tessera_protocol::journal::ResourceGrantAttemptAction::Issue,
            Some(&audit_resource),
        );
    }
    response
}

pub(super) fn consume_resource_grant<H: Handler>(
    ctx: &DispatchCtx<'_, H>,
    state: &RequestCtx<'_>,
    id: ResourceGrantId,
    resource: ActorResource,
) -> Response {
    let capability = resource.required_capability();
    let scope_still_allows = ctx
        .live_scope
        .resolve(ctx.handler)
        .is_some_and(|scope| scope.pregrants(capability) || scope.asks(capability));
    let response = if !ctx.granted.control {
        Response::Error {
            message: "resource grant consumption requires the control capability".into(),
        }
    } else if !state.lease_alive {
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
        match ctx.handler.consume_resource_grant(
            ctx.session.id,
            ctx.principal.as_deref(),
            &id,
            &resource,
        ) {
            Ok(grant) => Response::ResourceGrantConsumed { grant },
            Err(message) => Response::Error { message },
        }
    };
    if matches!(&response, Response::Error { .. }) {
        audit_resource_grant_refusal(
            ctx.handler,
            ctx.conn_id,
            ctx.principal.as_deref(),
            ctx.session.id,
            tessera_protocol::journal::ResourceGrantAttemptAction::Consume,
            Some(&resource),
        );
    }
    response
}

pub(super) fn revoke_resource_grant<H: Handler>(
    ctx: &DispatchCtx<'_, H>,
    id: ResourceGrantId,
) -> Response {
    let response =
        match ctx
            .handler
            .revoke_resource_grant(ctx.session.id, ctx.principal.as_deref(), &id)
        {
            Ok(()) => Response::ResourceGrantRevoked {},
            Err(message) => Response::Error { message },
        };
    if matches!(&response, Response::Error { .. }) {
        audit_resource_grant_refusal(
            ctx.handler,
            ctx.conn_id,
            ctx.principal.as_deref(),
            ctx.session.id,
            tessera_protocol::journal::ResourceGrantAttemptAction::Revoke,
            None,
        );
    }
    response
}

pub(super) fn rename_agent_principal<H: Handler>(
    ctx: &DispatchCtx<'_, H>,
    state: &RequestCtx<'_>,
    id: String,
    label: Option<String>,
) -> Response {
    if !ctx.granted.control {
        Response::Error {
            message: "RenameAgentPrincipal requires the control capability".into(),
        }
    } else if !state.can_write_policy {
        Response::Error {
            message: "RenameAgentPrincipal requires the WritePolicy capability".into(),
        }
    } else if !state.lease_alive {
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
        match ctx.handler.rename_agent_principal(&id, label.as_deref()) {
            Ok(()) => Response::Ok,
            Err(message) => Response::Error { message },
        }
    }
}

pub(super) fn forget_agent_principal<H: Handler>(
    ctx: &DispatchCtx<'_, H>,
    state: &RequestCtx<'_>,
    id: String,
) -> Response {
    if !ctx.granted.control {
        Response::Error {
            message: "ForgetAgentPrincipal requires the control capability".into(),
        }
    } else if !state.can_write_policy {
        Response::Error {
            message: "ForgetAgentPrincipal requires the WritePolicy capability".into(),
        }
    } else if !state.lease_alive {
        Response::Error {
            message: "privileged capability lease expired".into(),
        }
    } else if !valid_principal_id(&id) {
        Response::Error {
            message: "invalid Actor principal".into(),
        }
    } else {
        match ctx.handler.forget_agent_principal(&id) {
            Ok(()) => Response::Ok,
            Err(message) => Response::Error { message },
        }
    }
}

pub(super) fn set_agent_ceiling<H: Handler>(
    ctx: &DispatchCtx<'_, H>,
    state: &RequestCtx<'_>,
    id: String,
    pregranted: Vec<ActorCapability>,
    gated: Vec<ActorCapability>,
) -> Response {
    if !ctx.granted.control {
        Response::Error {
            message: "SetAgentCeiling requires the control capability".into(),
        }
    } else if !state.can_write_policy {
        Response::Error {
            message: "SetAgentCeiling requires the WritePolicy capability".into(),
        }
    } else if !state.lease_alive {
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
        match ctx.handler.set_agent_ceiling(&id, &pregranted, &gated) {
            Ok(()) => Response::Ok,
            Err(message) => Response::Error { message },
        }
    }
}

pub(super) fn register_agent<H: Handler>(
    ctx: &DispatchCtx<'_, H>,
    state: &RequestCtx<'_>,
    label: Option<String>,
    pregranted: Vec<ActorCapability>,
    gated: Vec<ActorCapability>,
) -> Response {
    if !ctx.granted.control {
        Response::Error {
            message: "RegisterAgent requires the control capability".into(),
        }
    } else if !state.can_write_policy {
        Response::Error {
            message: "RegisterAgent requires the WritePolicy capability".into(),
        }
    } else if !state.lease_alive {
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
        match ctx
            .handler
            .register_agent(label.as_deref(), &pregranted, &gated)
        {
            Ok((principal, credential)) => Response::AgentRegistered {
                principal,
                credential,
            },
            Err(message) => Response::Error { message },
        }
    }
}

pub(super) fn revoke_agent_grant<H: Handler>(
    ctx: &DispatchCtx<'_, H>,
    state: &RequestCtx<'_>,
    id: String,
    op: ActorCapability,
) -> Response {
    if !ctx.granted.control {
        Response::Error {
            message: "RevokeAgentGrant requires the control capability".into(),
        }
    } else if !state.can_write_policy {
        Response::Error {
            message: "RevokeAgentGrant requires the WritePolicy capability".into(),
        }
    } else if !state.lease_alive {
        Response::Error {
            message: "privileged capability lease expired".into(),
        }
    } else if !valid_principal_id(&id) {
        Response::Error {
            message: "invalid Actor principal".into(),
        }
    } else {
        match ctx.handler.revoke_agent_grant(&id, op) {
            Ok(()) => Response::Ok,
            Err(message) => Response::Error { message },
        }
    }
}

pub(super) fn renew_lease<H: Handler>(
    ctx: &mut DispatchCtx<'_, H>,
    state: &RequestCtx<'_>,
    ttl_ms: u64,
) -> Response {
    if !(MIN_LEASE_MS..=MAX_LEASE_MS).contains(&ttl_ms) {
        Response::Error {
            message: format!("lease ttl must be between {MIN_LEASE_MS} and {MAX_LEASE_MS} ms"),
        }
    } else if !state.lease_alive {
        Response::Error {
            message: "lease is absent or already expired".into(),
        }
    } else if let Some((grant, deadline)) = ctx.active_lease.as_mut() {
        if let Some(new_deadline) =
            std::time::Instant::now().checked_add(std::time::Duration::from_millis(ttl_ms))
        {
            grant.ttl_ms = ttl_ms;
            *deadline = new_deadline;
            *ctx.lease_deadline_shared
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
