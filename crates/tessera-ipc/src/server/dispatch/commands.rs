use super::*;
use std::path::PathBuf;
use tessera_primitives::geometry::Point;
use tessera_protocol::schema::{DesktopAction, VirtualOutputSpec};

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

pub(super) fn settings<H: Handler>(
    ctx: &mut DispatchCtx<'_, H>,
    state: &RequestCtx<'_>,
    expected_revision: Option<u64>,
    action: SettingsAction,
) -> Response {
    if ctx.negotiated_version < tessera_protocol::SOUND_SETTINGS_VERSION
        && matches!(action, tessera_protocol::SettingsAction::SetSounds { .. })
    {
        return Response::Error {
            message: "Sound settings require protocol version 44".into(),
        };
    }
    if ctx.negotiated_version < 39
        && matches!(action, tessera_protocol::SettingsAction::SetHotZones { .. })
    {
        return Response::Error {
            message: "Hot zone settings require protocol version 39".into(),
        };
    }
    {
        let before_revision = ctx.handler.settings().revision;
        let required_cap = tessera_protocol::settings_action_capability(&action);
        let current_scope = ctx.live_scope.resolve(ctx.handler);
        // Two independent layers: the connection must hold the
        // `session` capability class (ADR-0027), and its scope must
        // permit the specific settings capability.
        let rejection = if !ctx.granted.session {
            Some("Settings requires the session capability".to_owned())
        } else if !state.lease_alive {
            Some("privileged capability lease expired".to_owned())
        } else {
            match current_scope.as_ref() {
                None => Some("out of scope: named scope was revoked".to_owned()),
                Some(scope) => match scope.decide_capability(required_cap) {
                    AuthorizationDecision::Permit => action.validate().err().map(str::to_owned),
                    AuthorizationDecision::Deny => {
                        Some("out of scope: missing WriteSettings capability".to_owned())
                    }
                    AuthorizationDecision::Ask(op) => {
                        match grant_authorize(
                            ctx.handler,
                            ctx.conn_id,
                            ctx.principal.as_deref(),
                            op,
                        ) {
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
            ctx.handler.audit_refusal(
                ctx.conn_id,
                ctx.principal.as_deref(),
                JournalMutation::Settings {
                    action,
                    before_revision,
                    after_revision: before_revision,
                },
                message.clone(),
            );
            Response::Error { message }
        } else {
            match ctx.handler.settings_action(
                ctx.conn_id,
                ctx.principal.as_deref(),
                expected_revision,
                action,
            ) {
                Ok(receipt) => Response::SettingsApplied { receipt },
                Err(message) => Response::Error { message },
            }
        }
    }
}

pub(super) fn interaction_domain<H: Handler>(
    ctx: &DispatchCtx<'_, H>,
    state: &RequestCtx<'_>,
    action: InteractionDomainAction,
) -> Response {
    let current_scope = ctx.live_scope.resolve(ctx.handler);
    let mut rejection = if ctx.principal.is_some()
        && let Err(message) = action.validate_agent_transfer(ctx.negotiated_version)
    {
        Some(message.to_owned())
    } else if !ctx.granted.interaction_domain {
        Some("InteractionDomain requires the interaction_domain capability".to_owned())
    } else if !state.lease_alive {
        Some("privileged capability lease expired".to_owned())
    } else {
        match current_scope.as_ref() {
            None => Some("out of scope: named scope was revoked".into()),
            Some(scope) => match scope.decide_interaction_domain_action(&action) {
                AuthorizationDecision::Permit => {
                    match ctx
                        .handler
                        .authorize_interaction_domain_action(scope, &action)
                    {
                        Err(message) => Some(message),
                        Ok(()) => action.validate().err().map(str::to_owned),
                    }
                }
                AuthorizationDecision::Deny => Some("out of scope".into()),
                AuthorizationDecision::Ask(op) => {
                    match grant_authorize(ctx.handler, ctx.conn_id, ctx.principal.as_deref(), op) {
                        Ok(true) => {
                            match ctx
                                .handler
                                .authorize_interaction_domain_action_granted(scope, &action)
                            {
                                Err(message) => Some(message),
                                Ok(()) => action.validate().err().map(str::to_owned),
                            }
                        }
                        Ok(false) => Some("out of scope: the user denied this operation".into()),
                        Err(message) => Some(message),
                    }
                }
            },
        }
    };
    if rejection.is_none() {
        rejection = ctx
            .handler
            .authorize_agent_interaction_domain_action(ctx.principal.as_deref(), &action)
            .err();
    }
    if let Some(message) = rejection {
        let revision = ctx.handler.interaction_domains().revision;
        ctx.handler.audit_refusal(
            ctx.conn_id,
            ctx.principal.as_deref(),
            JournalMutation::InteractionDomain {
                action,
                before_revision: revision,
                after_revision: revision,
            },
            message.clone(),
        );
        Response::Error { message }
    } else {
        match ctx
            .handler
            .interaction_domain_action(ctx.conn_id, ctx.principal.as_deref(), action)
        {
            Ok(result) => Response::InteractionDomain { result },
            Err(message) => Response::Error { message },
        }
    }
}

pub(super) fn do_cmd<H: Handler>(
    ctx: &mut DispatchCtx<'_, H>,
    state: &RequestCtx<'_>,
    cmd: Command,
) -> Response {
    if ctx.negotiated_version < tessera_protocol::WORKSPACE_INPUT_MIN_PROTOCOL_VERSION
        && matches!(
            cmd,
            Command::LaunchInInteractionDomain {
                background_workspace: true,
                ..
            }
        )
    {
        return {
            Response::Error {
                message: "background workspace requires protocol v41".into(),
            }
        };
    }
    {
        // Two independent layers: the connection must hold the
        // command's capability class (ADR-0027), and its scope must
        // permit the specific operation and resources.
        let current_scope = ctx.live_scope.resolve(ctx.handler);
        let allowed = permits_command_class(ctx.granted, current_scope.as_ref(), &cmd);
        let mut rejection = if !allowed {
            Some("command requires a capability not granted".to_owned())
        } else if !state.lease_alive {
            Some("privileged capability lease expired".to_owned())
        } else {
            match current_scope.as_ref() {
                None => Some("out of scope: named scope was revoked".into()),
                Some(scope) => {
                    let decision = match &cmd {
                        Command::Focus { id, .. }
                            if !scope.pregrants(ActorCapability::Focus)
                                && scope.pregrants(ActorCapability::FocusOwnWindow)
                                && ctx.handler.window_owned_by_peer(ctx.peer_pid, *id) =>
                        {
                            AuthorizationDecision::Permit
                        }
                        Command::InjectOutputInput { connector, .. }
                            if !scope_permits_output_connector(ctx.handler, scope, connector) =>
                        {
                            AuthorizationDecision::Deny
                        }
                        _ => scope.decide_command(&cmd),
                    };
                    match decision {
                        AuthorizationDecision::Permit => cmd.validate().err().map(str::to_owned),
                        AuthorizationDecision::Deny => Some("out of scope".to_owned()),
                        AuthorizationDecision::Ask(op) => {
                            match grant_authorize(
                                ctx.handler,
                                ctx.conn_id,
                                ctx.principal.as_deref(),
                                op,
                            ) {
                                Ok(true) => {
                                    if scope.permits_resources(&cmd) {
                                        cmd.validate().err().map(str::to_owned)
                                    } else {
                                        Some("out of scope".to_owned())
                                    }
                                }
                                Ok(false) => {
                                    Some("out of scope: the user denied this operation".into())
                                }
                                Err(message) => Some(message),
                            }
                        }
                    }
                }
            }
        };
        if rejection.is_none() {
            rejection = ctx
                .handler
                .authorize_agent_interaction_domain_command(ctx.principal.as_deref(), &cmd)
                .err();
        }
        if let Some(message) = rejection {
            ctx.handler.audit_refusal(
                ctx.conn_id,
                ctx.principal.as_deref(),
                JournalMutation::Command {
                    cmd: tessera_protocol::journal::AuditedCommand::from(&cmd),
                },
                message.clone(),
            );
            Response::Error { message }
        } else if let Command::System { action } = cmd {
            match ctx
                .handler
                .system_action(ctx.conn_id, ctx.principal.as_deref(), action)
            {
                Ok(()) => Response::Ok,
                Err(message) => Response::Error { message },
            }
        } else {
            match ctx
                .handler
                .command(ctx.conn_id, ctx.principal.as_deref(), cmd)
            {
                Ok(()) => Response::Ok,
                Err(message) => Response::Error { message },
            }
        }
    }
}

pub(super) fn transact<H: Handler>(
    ctx: &DispatchCtx<'_, H>,
    state: &RequestCtx<'_>,
    expected_journal_seq: Option<u64>,
    expected_interaction_domain_revision: Option<u64>,
    ops: Vec<TransactOp>,
) -> Response {
    let commands: Vec<Command> = ops.iter().map(TransactOp::command).collect();
    let current_scope = ctx.live_scope.resolve(ctx.handler);
    let mut rejection = if !state.lease_alive {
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
                    if !permits_command_class(ctx.granted, Some(scope), cmd) {
                        let message = "command requires a capability not granted".to_owned();
                        ctx.handler.audit_refusal(
                            ctx.conn_id,
                            ctx.principal.as_deref(),
                            JournalMutation::Command {
                                cmd: tessera_protocol::journal::AuditedCommand::from(cmd),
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
                                && ctx.handler.window_owned_by_peer(ctx.peer_pid, *id) =>
                        {
                            AuthorizationDecision::Permit
                        }
                        _ => scope.decide_command(cmd),
                    };
                    let mut op_rejection = match decision {
                        AuthorizationDecision::Permit => cmd.validate().err().map(str::to_owned),
                        AuthorizationDecision::Deny => Some("out of scope".to_owned()),
                        AuthorizationDecision::Ask(op) => {
                            match grant_authorize(
                                ctx.handler,
                                ctx.conn_id,
                                ctx.principal.as_deref(),
                                op,
                            ) {
                                Ok(true) => {
                                    if scope.permits_resources(cmd) {
                                        cmd.validate().err().map(str::to_owned)
                                    } else {
                                        Some("out of scope".to_owned())
                                    }
                                }
                                Ok(false) => {
                                    Some("out of scope: the user denied this operation".to_owned())
                                }
                                Err(message) => Some(message),
                            }
                        }
                    };
                    if op_rejection.is_none() {
                        op_rejection = ctx
                            .handler
                            .authorize_agent_interaction_domain_command(
                                ctx.principal.as_deref(),
                                cmd,
                            )
                            .err();
                    }
                    if let Some(message) = op_rejection {
                        ctx.handler.audit_refusal(
                            ctx.conn_id,
                            ctx.principal.as_deref(),
                            JournalMutation::Command {
                                cmd: tessera_protocol::journal::AuditedCommand::from(cmd),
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
        match ctx.handler.transact(
            ctx.conn_id,
            ctx.principal.as_deref(),
            expected_journal_seq,
            expected_interaction_domain_revision,
            commands,
        ) {
            Ok(result) => Response::Transact { result },
            Err(message) => Response::Error { message },
        }
    }
}

pub(super) fn desktop_control<H: Handler>(
    ctx: &DispatchCtx<'_, H>,
    state: &RequestCtx<'_>,
    operation: DesktopAction,
) -> DispatchFlow {
    use tessera_protocol::{CapabilityUseAction as Audit, DesktopAction as Op};
    let action = match &operation {
        Op::Start => Audit::Start,
        Op::End => Audit::Stop,
        Op::Pause => Audit::Disable,
        Op::Status | Op::Observe => Audit::Observe,
        Op::Act { .. } => Audit::Apply,
    };
    let response = match (ctx.principal.as_deref(), ctx.active_lease.as_ref()) {
        (Some(subject), Some((_, deadline)))
            if state.lease_alive
                && ctx.granted.control
                && ctx.granted.input
                && ctx.negotiated_version >= tessera_protocol::DESKTOP_CONTROL_VERSION
                && state
                    .policy_scope
                    .as_ref()
                    .is_some_and(|s| ctx.live_scope.desktop_permitted(s)) =>
        {
            // Bind observations before calling the frame thread so that
            // a later pause and resume can never validate an older view.
            let generation = if matches!(operation, Op::Observe) {
                ctx.handler.desktop_generation(ctx.conn_id, subject)
            } else {
                None
            };
            match ctx
                .handler
                .desktop_control(ctx.conn_id, subject, *deadline, operation)
            {
                Ok(report) if report.observation.is_some() => {
                    if let Some(generation) = generation {
                        if ctx
                            .tx
                            .send(Outbound::DesktopObservation {
                                report,
                                scope: ctx.live_scope.clone(),
                                generation,
                                deadline: *deadline,
                            })
                            .is_err()
                        {
                            return DispatchFlow::Close;
                        }
                        return DispatchFlow::Sent;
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
        ctx.handler,
        &ctx.live_scope,
        ActorCapability::ControlDesktop,
        action,
        &response,
    );
    DispatchFlow::Respond(response)
}

pub(super) fn create_virtual_output<H: Handler>(
    ctx: &DispatchCtx<'_, H>,
    state: &RequestCtx<'_>,
    spec: VirtualOutputSpec,
) -> Response {
    let current_scope = ctx.live_scope.resolve(ctx.handler);
    let required_cap = if spec.persistent {
        ActorCapability::PersistVirtualOutput
    } else {
        ActorCapability::ManageVirtualOutput
    };
    let op_allowed = current_scope.as_ref().is_some_and(|scope| {
        scope.pregrants(required_cap)
            || (!spec.persistent && scope.pregrants(ActorCapability::PersistVirtualOutput))
    });
    let response = if !state.lease_alive {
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
    } else if !ctx.handler.capture_security_active() {
        Response::Error {
            message: "session is locked or inactive".into(),
        }
    } else {
        match ctx.handler.create_virtual_output(ctx.conn_id, spec) {
            Ok(output) => Response::VirtualOutputCreated { output },
            Err(message) => Response::Error { message },
        }
    };
    audit_capability_response(
        ctx.handler,
        &ctx.live_scope,
        required_cap,
        tessera_protocol::journal::CapabilityUseAction::Apply,
        &response,
    );
    response
}

pub(super) fn resize_virtual_output<H: Handler>(
    ctx: &DispatchCtx<'_, H>,
    state: &RequestCtx<'_>,
    connector: String,
    mode: tessera_desktop::output::OutputMode,
    scale: Option<tessera_desktop::output::Scale>,
    logical_origin: Option<Point>,
) -> Response {
    let current_scope = ctx.live_scope.resolve(ctx.handler);
    let op_allowed = current_scope.as_ref().is_some_and(|scope| {
        scope.pregrants(ActorCapability::ManageVirtualOutput)
            || scope.pregrants(ActorCapability::PersistVirtualOutput)
    });
    let check_scale = scale.unwrap_or(tessera_desktop::output::Scale::IDENTITY);
    let response = if !ctx.granted.control {
        Response::Error {
            message: "ResizeVirtualOutput requires the control capability".into(),
        }
    } else if !state.lease_alive {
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
        tessera_desktop::output::validate_virtual_output_mode_and_scale(mode, check_scale)
    {
        Response::Error {
            message: reason.into(),
        }
    } else if !ctx.handler.capture_security_active() {
        Response::Error {
            message: "session is locked or inactive".into(),
        }
    } else {
        match ctx
            .handler
            .resize_virtual_output(ctx.conn_id, connector, mode, scale, logical_origin)
        {
            Ok(output) => Response::VirtualOutputResized { output },
            Err(message) => Response::Error { message },
        }
    };
    audit_capability_response(
        ctx.handler,
        &ctx.live_scope,
        ActorCapability::ManageVirtualOutput,
        tessera_protocol::journal::CapabilityUseAction::Apply,
        &response,
    );
    response
}

pub(super) fn destroy_virtual_output<H: Handler>(
    ctx: &DispatchCtx<'_, H>,
    state: &RequestCtx<'_>,
    connector: String,
) -> Response {
    let current_scope = ctx.live_scope.resolve(ctx.handler);
    let op_allowed = current_scope.as_ref().is_some_and(|scope| {
        scope.pregrants(ActorCapability::ManageVirtualOutput)
            || scope.pregrants(ActorCapability::PersistVirtualOutput)
    });
    let response = if !ctx.granted.control {
        Response::Error {
            message: "DestroyVirtualOutput requires the control capability".into(),
        }
    } else if !state.lease_alive {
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
        match ctx.handler.destroy_virtual_output(ctx.conn_id, connector) {
            Ok(connector) => Response::VirtualOutputDestroyed { connector },
            Err(message) => Response::Error { message },
        }
    };
    audit_capability_response(
        ctx.handler,
        &ctx.live_scope,
        ActorCapability::ManageVirtualOutput,
        tessera_protocol::journal::CapabilityUseAction::Apply,
        &response,
    );
    response
}

pub(super) fn set_idle_inhibit<H: Handler>(
    ctx: &mut DispatchCtx<'_, H>,
    state: &RequestCtx<'_>,
    inhibit: bool,
) -> DispatchFlow {
    // Fail-closed exactly like StreamOutputStart: `control`, a
    // live lease, and an explicit IdleInhibit op in the granted
    // scope — never inherited through None-means-all (ADR-0075).
    let current_scope = ctx.live_scope.resolve(ctx.handler);
    let op_allowed = current_scope.as_ref().is_some_and(|scope| {
        scope
            .ops
            .as_ref()
            .is_some_and(|ops| ops.contains(&ActorCapability::IdleInhibit))
    });
    let response = if !ctx.granted.control {
        Response::Error {
            message: "SetIdleInhibit requires the control capability".into(),
        }
    } else if !state.lease_alive {
        Response::Error {
            message: "privileged capability lease expired".into(),
        }
    } else if !op_allowed {
        Response::Error {
            message: "out of scope".into(),
        }
    } else {
        match ctx.handler.set_idle_inhibit(ctx.conn_id, inhibit) {
            Ok(inhibited) => {
                ctx.idle_inhibited = inhibited;
                Response::IdleInhibitSet { inhibited }
            }
            Err(message) => Response::Error { message },
        }
    };
    audit_capability_response(
        ctx.handler,
        &ctx.live_scope,
        ActorCapability::IdleInhibit,
        if inhibit {
            tessera_protocol::journal::CapabilityUseAction::Enable
        } else {
            tessera_protocol::journal::CapabilityUseAction::Disable
        },
        &response,
    );
    DispatchFlow::Respond(response)
}

pub(super) fn simulate_user_activity<H: Handler>(
    ctx: &DispatchCtx<'_, H>,
    state: &RequestCtx<'_>,
) -> Response {
    // Fail-closed behind the exact same IdleInhibit scope gate as
    // SetIdleInhibit so only authorized idle bridges may reset
    // compositor inactivity timers (ADR-0271).
    let current_scope = ctx.live_scope.resolve(ctx.handler);
    let op_allowed = current_scope.as_ref().is_some_and(|scope| {
        scope
            .ops
            .as_ref()
            .is_some_and(|ops| ops.contains(&ActorCapability::IdleInhibit))
    });
    let response = if !ctx.granted.control {
        Response::Error {
            message: "SimulateUserActivity requires the control capability".into(),
        }
    } else if !state.lease_alive {
        Response::Error {
            message: "privileged capability lease expired".into(),
        }
    } else if !op_allowed {
        Response::Error {
            message: "out of scope".into(),
        }
    } else {
        match ctx.handler.simulate_user_activity(ctx.conn_id) {
            Ok(()) => Response::UserActivitySimulated,
            Err(message) => Response::Error { message },
        }
    };
    audit_capability_response(
        ctx.handler,
        &ctx.live_scope,
        ActorCapability::IdleInhibit,
        tessera_protocol::journal::CapabilityUseAction::Apply,
        &response,
    );
    response
}

pub(super) fn set_wallpaper<H: Handler>(
    ctx: &DispatchCtx<'_, H>,
    state: &RequestCtx<'_>,
    path: PathBuf,
) -> Response {
    // Mutation gate: `control`, a live lease, an explicit
    // SetWallpaper op (never inherited), and the lock/VT
    // gate. The reply is the main loop's authoritative
    // decode-and-swap receipt.
    let current_scope = ctx.live_scope.resolve(ctx.handler);
    let op_allowed = current_scope.as_ref().is_some_and(|scope| {
        scope
            .ops
            .as_ref()
            .is_some_and(|ops| ops.contains(&ActorCapability::SetWallpaper))
    });
    let path_valid = valid_wallpaper_path(&path);
    let response = if !ctx.granted.control {
        Response::Error {
            message: "SetWallpaper requires the control capability".into(),
        }
    } else if !state.lease_alive {
        Response::Error {
            message: "privileged capability lease expired".into(),
        }
    } else if !op_allowed {
        Response::Error {
            message: "out of scope".into(),
        }
    } else if !path_valid {
        Response::Error {
            message: "wallpaper path must be bounded, absolute, and lexically normalized".into(),
        }
    } else if !ctx.handler.capture_security_active() {
        Response::Error {
            message: "session is locked or inactive".into(),
        }
    } else {
        match ctx.handler.set_wallpaper(ctx.conn_id, path) {
            Ok(()) => Response::WallpaperSet {},
            Err(message) => Response::Error { message },
        }
    };
    audit_capability_response(
        ctx.handler,
        &ctx.live_scope,
        ActorCapability::SetWallpaper,
        tessera_protocol::journal::CapabilityUseAction::Apply,
        &response,
    );
    response
}
