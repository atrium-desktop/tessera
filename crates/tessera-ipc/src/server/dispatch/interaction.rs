use super::*;
use tessera_authority::authority::ResourceGrantId;
use tessera_authority::interaction_domain::InteractionDomainId;
use tessera_protocol::schema::{ActorActionKey, ActorWaitPredicate, PickKind};

pub(super) fn observe_interaction_domain<H: Handler>(
    ctx: &mut DispatchCtx<'_, H>,
    interaction_domain: InteractionDomainId,
) -> DispatchFlow {
    if ctx.negotiated_version < tessera_protocol::COMPUTER_USE_MIN_PROTOCOL_VERSION {
        return DispatchFlow::Respond(Response::Error {
            message: format!(
                "unsupported computer-use contract: negotiated protocol v{}, require v{}",
                ctx.negotiated_version,
                tessera_protocol::COMPUTER_USE_MIN_PROTOCOL_VERSION
            ),
        });
    }
    let current_scope = ctx.live_scope.resolve(ctx.handler);
    let authorized = current_scope.filter(|scope| {
        ctx.granted.query
            && ctx.authorize(scope.decide_interaction_domain_observation(interaction_domain))
    });
    let response = if !ctx.granted.query {
        Response::Error {
            message: "ObserveInteractionDomain requires the query capability".into(),
        }
    } else if let Some(authorized) = authorized {
        match ctx
            .handler
            .authorize_agent_interaction_domain_capture(
                ctx.principal.as_deref(),
                interaction_domain,
            )
            .and_then(|()| {
                ctx.handler.observe_interaction_domain(
                    ctx.conn_id,
                    ctx.principal.as_deref(),
                    interaction_domain,
                )
            }) {
            Ok(observation) if observation.snapshot.interaction_domain == interaction_domain => {
                if ctx
                    .tx
                    .send(Outbound::Observation {
                        observation,
                        scope: ctx.live_scope.clone(),
                        authorized,
                    })
                    .is_err()
                {
                    return DispatchFlow::Close;
                }
                return DispatchFlow::Sent;
            }
            Ok(observation) => {
                ctx.handler.discard_observation(
                    ctx.conn_id,
                    ctx.principal.as_deref(),
                    &observation.token,
                );
                Response::Error {
                    message: "observation handler returned a different InteractionDomain".into(),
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
        ctx.handler,
        &ctx.live_scope,
        ActorCapability::ObserveInteractionDomain,
        tessera_protocol::journal::CapabilityUseAction::Observe,
        &response,
    );
    DispatchFlow::Respond(response)
}

pub(super) fn act_in_interaction_domain<H: Handler>(
    ctx: &mut DispatchCtx<'_, H>,
    state: &RequestCtx<'_>,
    intent: ActorActionIntent,
) -> Response {
    if ctx.negotiated_version < tessera_protocol::WORKSPACE_INPUT_MIN_PROTOCOL_VERSION
        && matches!(
            intent.coordinate_space,
            tessera_protocol::ActorCoordinateSpace::WorkspaceLocal
        )
    {
        return Response::Error {
            message: "workspace input and window_opened require protocol v41".into(),
        };
    }
    if ctx.negotiated_version < tessera_protocol::COMPUTER_USE_MIN_PROTOCOL_VERSION {
        return Response::Error {
            message: format!(
                "unsupported computer-use contract: negotiated protocol v{}, require v{}",
                ctx.negotiated_version,
                tessera_protocol::COMPUTER_USE_MIN_PROTOCOL_VERSION
            ),
        };
    }
    {
        let validation = intent.validate().map_err(str::to_owned);
        let current_scope = ctx.live_scope.resolve(ctx.handler);
        let mut rejection = validation.err();
        if rejection.is_none() && !ctx.granted.input {
            rejection = Some("ActInInteractionDomain requires the input capability".into());
        }
        if rejection.is_none() && !state.lease_alive {
            rejection = Some("privileged capability lease expired".into());
        }
        if rejection.is_none() {
            rejection = match current_scope
                .as_ref()
                .map(|scope| scope.decide_interaction_domain_input(intent.interaction_domain))
            {
                Some(AuthorizationDecision::Permit) => None,
                Some(AuthorizationDecision::Deny) | None => Some("out of scope".into()),
                Some(AuthorizationDecision::Ask(op)) => {
                    match grant_authorize(ctx.handler, ctx.conn_id, ctx.principal.as_deref(), op) {
                        Ok(true) => None,
                        Ok(false) => Some("out of scope: the user denied this operation".into()),
                        Err(message) => Some(message),
                    }
                }
            };
        }
        if rejection.is_none() {
            rejection = ctx
                .handler
                .authorize_agent_interaction_domain_capture(
                    ctx.principal.as_deref(),
                    intent.interaction_domain,
                )
                .err();
        }
        if let Some(message) = rejection {
            if (32..=128).contains(&intent.observation.0.len()) {
                ctx.handler.discard_observation(
                    ctx.conn_id,
                    ctx.principal.as_deref(),
                    &intent.observation,
                );
            }
            let actions_truncated = intent.actions.len() > 64;
            ctx.handler.audit_refusal(
                ctx.conn_id,
                ctx.principal.as_deref(),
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
            match ctx.handler.act_in_interaction_domain(
                ctx.conn_id,
                ctx.principal.as_deref(),
                ctx.scope_name.as_deref(),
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
                super::handler::ActInInteractionDomainOutcome::Committed(_) => Response::Error {
                    message: "action handler returned an inconsistent receipt".into(),
                },
                super::handler::ActInInteractionDomainOutcome::Refused { action_id, refusal } => {
                    Response::ActorActionRefused { action_id, refusal }
                }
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
}

pub(super) fn lookup_actor_action<H: Handler>(
    ctx: &mut DispatchCtx<'_, H>,
    interaction_domain: InteractionDomainId,
    key: ActorActionKey,
) -> Response {
    if ctx.negotiated_version < tessera_protocol::COMPUTER_USE_MIN_PROTOCOL_VERSION {
        return Response::Error {
            message: format!(
                "unsupported computer-use contract: negotiated protocol v{}, require v{}",
                ctx.negotiated_version,
                tessera_protocol::COMPUTER_USE_MIN_PROTOCOL_VERSION
            ),
        };
    }
    {
        let current_scope = ctx.live_scope.resolve(ctx.handler);
        let authorized = match current_scope
            .as_ref()
            .map(|scope| scope.decide_interaction_domain_observation(interaction_domain))
        {
            Some(AuthorizationDecision::Permit) => true,
            Some(AuthorizationDecision::Ask(op)) => {
                grant_authorize(ctx.handler, ctx.conn_id, ctx.principal.as_deref(), op)
                    .unwrap_or(false)
            }
            _ => false,
        };
        if !ctx.granted.query {
            Response::Error {
                message: "LookupActorAction requires the query capability".into(),
            }
        } else if !authorized {
            Response::Error {
                message: "out of scope".into(),
            }
        } else if let Err(message) = ctx.handler.authorize_agent_interaction_domain_capture(
            ctx.principal.as_deref(),
            interaction_domain,
        ) {
            Response::Error { message }
        } else if let Some(scope) = current_scope {
            match ctx.handler.lookup_actor_action(
                ctx.conn_id,
                ctx.principal.as_deref(),
                ctx.scope_name.as_deref(),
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
}

pub(super) fn wait_for_interaction_domain_change<H: Handler>(
    ctx: &mut DispatchCtx<'_, H>,
    interaction_domain: InteractionDomainId,
    after_cursor: String,
    predicate: ActorWaitPredicate,
    timeout_ms: u64,
) -> DispatchFlow {
    if ctx.negotiated_version < tessera_protocol::WORKSPACE_INPUT_MIN_PROTOCOL_VERSION
        && matches!(
            predicate,
            tessera_protocol::ActorWaitPredicate::WindowOpened
        )
    {
        return DispatchFlow::Respond(Response::Error {
            message: "workspace input and window_opened require protocol v41".into(),
        });
    }
    if ctx.negotiated_version < tessera_protocol::COMPUTER_USE_MIN_PROTOCOL_VERSION {
        return DispatchFlow::Respond(Response::Error {
            message: format!(
                "unsupported computer-use contract: negotiated protocol v{}, require v{}",
                ctx.negotiated_version,
                tessera_protocol::COMPUTER_USE_MIN_PROTOCOL_VERSION
            ),
        });
    }
    let current_scope = ctx.live_scope.resolve(ctx.handler);
    let authorized = current_scope.as_ref().is_some_and(|scope| {
        ctx.granted.query
            && ctx.authorize(scope.decide_interaction_domain_observation(interaction_domain))
            && (!predicate.requires_pixel_grant()
                || ctx.authorize(scope.decide_interaction_domain_capture(interaction_domain)))
    });
    let response = if !ctx.granted.query {
        Response::Error {
            message: "WaitForInteractionDomainChange requires the query capability".into(),
        }
    } else if !authorized {
        Response::Error {
            message: "out of scope".into(),
        }
    } else if let Err(message) = ctx
        .handler
        .authorize_agent_interaction_domain_capture(ctx.principal.as_deref(), interaction_domain)
    {
        Response::Error { message }
    } else if let Some(scope) = current_scope {
        match ctx.handler.wait_for_interaction_domain_change(
            ctx.conn_id,
            ctx.principal.as_deref(),
            ctx.scope_name.as_deref(),
            scope.clone(),
            interaction_domain,
            after_cursor,
            predicate.clone(),
            timeout_ms,
        ) {
            Ok(outcome) => {
                let delivery = writer::ActorWaitDelivery {
                    binding: ctx.live_scope.clone(),
                    authorized: scope,
                    domain: interaction_domain,
                    predicate,
                    outcome,
                };
                if ctx.tx.send(Outbound::ActorWait(delivery)).is_err() {
                    return DispatchFlow::Close;
                }
                return DispatchFlow::Sent;
            }
            Err(message) => Response::Error { message },
        }
    } else {
        Response::Error {
            message: "out of scope: named scope was revoked".into(),
        }
    };
    DispatchFlow::Respond(response)
}

pub(super) fn pick_target<H: Handler>(
    ctx: &DispatchCtx<'_, H>,
    state: &RequestCtx<'_>,
    kind: PickKind,
) -> Response {
    // Fail-closed exactly like StreamOutputStart (ADR-0054):
    // `control`, a live lease, and an explicit PickTarget op in
    // the granted scope — never inherited — plus the lock/VT
    // gate, since a pick presents and reads screen content. The
    // user's click is the interactive half of the authorization.
    let current_scope = ctx.live_scope.resolve(ctx.handler);
    let op_allowed = current_scope.as_ref().is_some_and(|scope| {
        scope
            .ops
            .as_ref()
            .is_some_and(|ops| ops.contains(&ActorCapability::PickTarget))
    });
    let response = if !ctx.granted.control {
        Response::Error {
            message: "PickTarget requires the control capability".into(),
        }
    } else if !state.lease_alive {
        Response::Error {
            message: "privileged capability lease expired".into(),
        }
    } else if !op_allowed {
        Response::Error {
            message: "out of scope".into(),
        }
    } else if !ctx.handler.capture_security_active() {
        Response::Error {
            message: "session is locked or inactive".into(),
        }
    } else {
        match ctx.handler.pick_target(ctx.conn_id, kind) {
            Ok(result) => {
                // The pick blocked on user interaction; policy may
                // have changed meanwhile, so re-check before
                // delivering the picked content (ADR-0054).
                let scope_still_allows = ctx.live_scope.resolve(ctx.handler).is_some_and(|scope| {
                    scope
                        .ops
                        .as_ref()
                        .is_some_and(|ops| ops.contains(&ActorCapability::PickTarget))
                });
                if !scope_still_allows {
                    Response::Error {
                        message: "out of scope before pick delivery".into(),
                    }
                } else if ctx
                    .active_lease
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
        ctx.handler,
        &ctx.live_scope,
        ActorCapability::PickTarget,
        tessera_protocol::journal::CapabilityUseAction::Pick,
        &response,
    );
    response
}

pub(super) fn pick_app<H: Handler>(
    ctx: &DispatchCtx<'_, H>,
    state: &RequestCtx<'_>,
    choices: Vec<String>,
    subject: Option<String>,
    last_choice: Option<String>,
) -> Response {
    // Fail-closed like the other interactive prompts: `control`, a live lease,
    // an explicit PickApp op (never inherited), the lock/VT gate,
    // and a scope+lease re-check before delivery.
    let current_scope = ctx.live_scope.resolve(ctx.handler);
    let op_allowed = current_scope.as_ref().is_some_and(|scope| {
        scope
            .ops
            .as_ref()
            .is_some_and(|ops| ops.contains(&ActorCapability::PickApp))
    });
    let request_valid =
        valid_app_pick_request(&choices, subject.as_deref(), last_choice.as_deref());
    let response = if !ctx.granted.control {
        Response::Error {
            message: "PickApp requires the control capability".into(),
        }
    } else if !state.lease_alive {
        Response::Error {
            message: "privileged capability lease expired".into(),
        }
    } else if !op_allowed {
        Response::Error {
            message: "out of scope".into(),
        }
    } else if !request_valid {
        Response::Error {
            message: "application picker request is empty, oversized, duplicate, or inconsistent"
                .into(),
        }
    } else if !ctx.handler.capture_security_active() {
        Response::Error {
            message: "session is locked or inactive".into(),
        }
    } else {
        match ctx
            .handler
            .pick_app(ctx.conn_id, choices, subject, last_choice)
        {
            Ok(result) => {
                let scope_still_allows = ctx.live_scope.resolve(ctx.handler).is_some_and(|scope| {
                    scope
                        .ops
                        .as_ref()
                        .is_some_and(|ops| ops.contains(&ActorCapability::PickApp))
                });
                if !scope_still_allows {
                    Response::Error {
                        message: "out of scope before pick delivery".into(),
                    }
                } else if ctx
                    .active_lease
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
        ctx.handler,
        &ctx.live_scope,
        ActorCapability::PickApp,
        tessera_protocol::journal::CapabilityUseAction::Pick,
        &response,
    );
    response
}

pub(super) fn prompt_secret<H: Handler>(
    ctx: &DispatchCtx<'_, H>,
    state: &RequestCtx<'_>,
    resource_grant: ResourceGrantId,
    title: String,
    reason: Option<String>,
) -> Response {
    // Fail-closed like the other interactive prompts: `control`, a live lease,
    // an explicit PromptSecret op (never inherited), the lock/VT
    // gate, and a scope+lease re-check before delivery.
    let current_scope = ctx.live_scope.resolve(ctx.handler);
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
    let response = if !ctx.granted.control {
        Response::Error {
            message: "PromptSecret requires the control capability".into(),
        }
    } else if !state.lease_alive {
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
    } else if !ctx.handler.capture_security_active() {
        Response::Error {
            message: "session is locked or inactive".into(),
        }
    } else {
        let resource =
            tessera_authority::authority::ActorResource::secret_prompt(&title, reason.as_deref());
        match ctx.handler.consume_resource_grant(
            ctx.session.id,
            ctx.principal.as_deref(),
            &resource_grant,
            &resource,
        ) {
            Err(message) => {
                audit_resource_grant_refusal(
                    ctx.handler,
                    ctx.conn_id,
                    ctx.principal.as_deref(),
                    ctx.session.id,
                    tessera_protocol::journal::ResourceGrantAttemptAction::Consume,
                    Some(&resource),
                );
                Response::Error { message }
            }
            Ok(_) => match ctx.handler.prompt_secret(ctx.conn_id, title, reason) {
                Ok(result) => {
                    let scope_still_allows =
                        ctx.live_scope.resolve(ctx.handler).is_some_and(|scope| {
                            scope
                                .ops
                                .as_ref()
                                .is_some_and(|ops| ops.contains(&ActorCapability::PromptSecret))
                        });
                    if !scope_still_allows {
                        Response::Error {
                            message: "out of scope before prompt delivery".into(),
                        }
                    } else if ctx
                        .active_lease
                        .as_ref()
                        .is_some_and(|(_, deadline)| std::time::Instant::now() >= *deadline)
                    {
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
        ctx.handler,
        &ctx.live_scope,
        ActorCapability::PromptSecret,
        tessera_protocol::journal::CapabilityUseAction::Prompt,
        &response,
    );
    response
}

pub(super) fn pick_confirm<H: Handler>(
    ctx: &DispatchCtx<'_, H>,
    state: &RequestCtx<'_>,
    title: String,
    body: String,
    accept_label: Option<String>,
    remember_label: Option<String>,
) -> Response {
    // Fail-closed exactly like the other picks: `control`, a
    // live lease, an explicit PickConfirm op (never
    // inherited), the lock/VT gate, and a scope+lease
    // re-check before delivery.
    let current_scope = ctx.live_scope.resolve(ctx.handler);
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
    let response = if !ctx.granted.control {
        Response::Error {
            message: "PickConfirm requires the control capability".into(),
        }
    } else if !state.lease_alive {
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
    } else if !ctx.handler.capture_security_active() {
        Response::Error {
            message: "session is locked or inactive".into(),
        }
    } else {
        match ctx
            .handler
            .pick_confirm(ctx.conn_id, title, body, accept_label, remember_label)
        {
            Ok(result) => {
                let scope_still_allows = ctx.live_scope.resolve(ctx.handler).is_some_and(|scope| {
                    scope
                        .ops
                        .as_ref()
                        .is_some_and(|ops| ops.contains(&ActorCapability::PickConfirm))
                });
                if !scope_still_allows {
                    Response::Error {
                        message: "out of scope before confirm delivery".into(),
                    }
                } else if ctx
                    .active_lease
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
        ctx.handler,
        &ctx.live_scope,
        ActorCapability::PickConfirm,
        tessera_protocol::journal::CapabilityUseAction::Pick,
        &response,
    );
    response
}
