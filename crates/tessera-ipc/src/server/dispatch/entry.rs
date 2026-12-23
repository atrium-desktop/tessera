//! Unified Desktop Entry & Context IPC dispatcher (ADR-0340).
//!
//! Composes directly over the existing authorized `queries::*` and `commands::*`
//! dispatchers so every entry call enforces the exact same `tessera-authority`
//! capability, scope, lease, and audit-journal invariants (`[INV-ENTRY-02]`).

use serde_json::json;
use tessera_protocol::{
    ConnectionCapabilities, DesktopContextSnapshot, EntryCall, EntryDescriptor, EntryKind,
    EntryQuery, UNIFIED_ENTRY_VERSION,
};

use super::*;

fn caps_satisfied(granted: ConnectionCapabilities, required: ConnectionCapabilities) -> bool {
    (!required.query || granted.query)
        && (!required.control || granted.control)
        && (!required.input || granted.input)
        && (!required.session || granted.session)
        && (!required.interaction_domain || granted.interaction_domain)
}

fn check_unified_entry_version(negotiated_version: u32) -> Option<String> {
    if negotiated_version < UNIFIED_ENTRY_VERSION {
        return Some(format!(
            "Unified desktop entry requires protocol v{UNIFIED_ENTRY_VERSION} (negotiated v{negotiated_version})"
        ));
    }
    None
}

fn scope_permits_entry(scope: &Scope, principal: Option<&str>, entry: &EntryDescriptor) -> bool {
    if entry.id == "desktop.context" {
        return ActorCapability::ALL_OBSERVE
            .iter()
            .any(|&op| scope.permits_observation(op));
    }
    if entry.id == "privacy.interaction_domains" {
        return may_list_domains(scope, principal);
    }
    let Some(cap) = tessera_protocol::entry_required_actor_capability(&entry.id) else {
        return false;
    };
    if entry.kind == EntryKind::Query {
        return scope.permits_observation(cap);
    }
    if entry.id == "window.focus" && scope.pregrants(ActorCapability::FocusOwnWindow) {
        return true;
    }
    scope.decide_capability(cap) != AuthorizationDecision::Deny
}

pub(super) fn list_entries<H: Handler>(
    ctx: &DispatchCtx<'_, H>,
    state: &RequestCtx<'_>,
) -> Response {
    if let Some(message) = check_unified_entry_version(ctx.negotiated_version) {
        return Response::Error { message };
    }
    let Some(scope) = state.policy_scope.as_ref() else {
        return Response::Entries {
            entries: Vec::new(),
        };
    };
    let principal = ctx.principal.as_deref();
    let entries = tessera_protocol::entry_catalog()
        .into_iter()
        .filter(|entry| {
            caps_satisfied(ctx.granted, entry.required_caps)
                && scope_permits_entry(scope, principal, entry)
        })
        .collect();
    Response::Entries { entries }
}

pub(super) fn get_desktop_context<H: Handler>(ctx: &DispatchCtx<'_, H>) -> Response {
    if let Some(message) = check_unified_entry_version(ctx.negotiated_version) {
        return Response::Error { message };
    }
    if !ctx.granted.query {
        return Response::Error {
            message: "GetDesktopContext requires the query capability".into(),
        };
    }

    let mut context = DesktopContextSnapshot::default();

    if let Response::Outputs { outputs } = queries::get_outputs(ctx) {
        context.outputs = Some(outputs);
    }
    if let Response::Workspaces { snapshot } = queries::get_workspaces(ctx) {
        context.workspaces = Some(snapshot);
    }
    if let Response::Windows { windows } = queries::get_windows(ctx, true) {
        context.focused_window_id = windows.iter().find(|w| w.state.activated).map(|w| w.id);
        context.windows = Some(windows);
    }
    if let Response::SystemStatus { snapshot } = queries::get_system_status(ctx) {
        context.system = Some(snapshot);
    }
    if let Response::Settings { snapshot } = queries::get_settings(ctx) {
        context.settings = Some(snapshot);
    }
    if let Response::Notifications { notifications } = queries::get_notifications(ctx) {
        context.notifications = Some(notifications);
    }
    if let Response::InteractionDomains { snapshot } = queries::get_interaction_domains(ctx) {
        context.interaction_domains = Some(snapshot);
    }

    Response::DesktopContext { context }
}

pub(super) fn invoke_entry<H: Handler>(
    ctx: &mut DispatchCtx<'_, H>,
    state: &RequestCtx<'_>,
    id: String,
    params: serde_json::Value,
    expected_settings_revision: Option<u64>,
) -> Response {
    if let Some(message) = check_unified_entry_version(ctx.negotiated_version) {
        return Response::Error { message };
    }

    let call = match tessera_protocol::decode_entry(&id, params) {
        Ok(call) => call,
        Err(message) => return Response::Error { message },
    };
    let risk = call.risk();

    match call {
        EntryCall::Query(query) => {
            let inner = match query {
                EntryQuery::DesktopContext => get_desktop_context(ctx),
                EntryQuery::Windows { all } => queries::get_windows(ctx, all),
                EntryQuery::Workspaces => queries::get_workspaces(ctx),
                EntryQuery::Outputs => queries::get_outputs(ctx),
                EntryQuery::Notifications => queries::get_notifications(ctx),
                EntryQuery::SystemStatus => queries::get_system_status(ctx),
                EntryQuery::Settings => queries::get_settings(ctx),
                EntryQuery::InteractionDomains => queries::get_interaction_domains(ctx),
            };
            match inner {
                Response::Error { message } => Response::Error { message },
                Response::DesktopContext { context } => serialize_entry_result(id, risk, &context),
                Response::Windows { windows } => serialize_entry_result(id, risk, &windows),
                Response::Workspaces { snapshot } => serialize_entry_result(id, risk, &snapshot),
                Response::Outputs { outputs } => serialize_entry_result(id, risk, &outputs),
                Response::Notifications { notifications } => {
                    serialize_entry_result(id, risk, &notifications)
                }
                Response::SystemStatus { snapshot } => serialize_entry_result(id, risk, &snapshot),
                Response::Settings { snapshot } => serialize_entry_result(id, risk, &snapshot),
                Response::InteractionDomains { snapshot } => {
                    serialize_entry_result(id, risk, &snapshot)
                }
                other => Response::Error {
                    message: format!("unexpected query response for entry '{id}': {other:?}"),
                },
            }
        }
        EntryCall::Command(cmd) => match commands::do_cmd(ctx, state, cmd) {
            Response::Ok => Response::EntryResult {
                id,
                risk,
                result: json!({ "ok": true }),
            },
            Response::Error { message } => Response::Error { message },
            other => Response::Error {
                message: format!("unexpected command response for entry '{id}': {other:?}"),
            },
        },
        EntryCall::Settings(action) => {
            match commands::settings(ctx, state, expected_settings_revision, action) {
                Response::SettingsApplied { receipt } => serialize_entry_result(id, risk, &receipt),
                Response::Error { message } => Response::Error { message },
                other => Response::Error {
                    message: format!("unexpected settings response for entry '{id}': {other:?}"),
                },
            }
        }
    }
}

fn serialize_entry_result<T: serde::Serialize>(
    id: String,
    risk: tessera_protocol::EntryRisk,
    value: &T,
) -> Response {
    match serde_json::to_value(value) {
        Ok(result) => Response::EntryResult { id, risk, result },
        Err(err) => Response::Error {
            message: format!("failed to serialize result for entry '{id}': {err}"),
        },
    }
}
