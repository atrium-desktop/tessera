use super::*;

/// Resolve the interactive-grant path for an askable operation (ADR-0088):
/// a recorded grant short-circuits, a recorded denial refuses without
/// prompting, anything else asks the user through the handler. Callers
/// without a bound principal (anonymous compatibility connections) have no
/// grant store and are refused outright.
pub(super) fn grant_authorize<H: Handler>(
    handler: &H,
    conn_id: u64,
    principal: Option<&str>,
    op: ActorCapability,
) -> Result<bool, String> {
    let Some(principal) = principal else {
        return Err("out of scope: operation requires a paired agent".into());
    };
    match handler.grant_for(principal, op) {
        Some(true) => Ok(true),
        Some(false) => Ok(false),
        None => handler.request_grant(conn_id, principal, op),
    }
}

pub(super) fn effective_scope<H: Handler>(
    handler: &H,
    scope_name: Option<&str>,
    granted_scope: &Scope,
    principal: Option<&str>,
    delegated_subject: Option<&tessera_protocol::AppIdentity>,
) -> Option<Scope> {
    let base = if let Some(name) = scope_name {
        handler.resolve_scope(name)?
    } else if let Some(principal) = principal {
        match handler.refresh_agent_identity(principal) {
            Ok(Some(identity)) => Scope {
                ops: Some(identity.pregranted),
                ask_ops: Some(identity.gated),
                ..Scope::default()
            },
            Ok(None) => granted_scope.clone(),
            Err(_) => return None,
        }
    } else {
        granted_scope.clone()
    };
    Some(match delegated_subject {
        Some(subject) => handler.attenuate_delegated_scope(base, subject),
        None => base,
    })
}

pub(super) fn scope_permits_output_connector<H: Handler>(
    handler: &H,
    scope: &Scope,
    connector: &str,
) -> bool {
    if scope.outputs.is_none() {
        return true;
    }
    handler
        .workspaces()
        .outputs
        .iter()
        .find(|candidate| candidate.connector == connector)
        .is_some_and(|candidate| scope.permits_output(candidate.id))
}

pub(super) fn scope_permits_stream<H: Handler>(
    handler: &H,
    scope: &Scope,
    target: &tessera_protocol::schema::StreamTarget,
) -> bool {
    scope.pregrants(ActorCapability::StreamOutput)
        && match target {
            tessera_protocol::schema::StreamTarget::Output { output } => {
                if scope.outputs.is_none() {
                    return true;
                }
                let workspaces = handler.workspaces();
                match output.as_deref() {
                    Some(connector) => workspaces
                        .outputs
                        .iter()
                        .find(|candidate| candidate.connector == connector)
                        .is_some_and(|candidate| scope.permits_output(candidate.id)),
                    None => workspaces
                        .outputs
                        .iter()
                        .any(|candidate| scope.permits_output(candidate.id)),
                }
            }
            tessera_protocol::schema::StreamTarget::Window { window } => {
                scope.permits_window(*window)
            }
            tessera_protocol::schema::StreamTarget::Workspace { workspace } => {
                scope.permits_workspace(*workspace)
            }
        }
}

pub(super) fn bounded_text(value: &str, max_bytes: usize, allow_empty: bool) -> bool {
    (allow_empty || !value.trim().is_empty()) && value.len() <= max_bytes && !value.contains('\0')
}

pub(super) fn bounded_identifier_text(value: &str, max_bytes: usize) -> bool {
    bounded_text(value, max_bytes, false) && !value.chars().any(char::is_control)
}

pub(super) fn valid_capability_list(capabilities: &[ActorCapability]) -> bool {
    capabilities.len() <= 128
        && capabilities
            .iter()
            .enumerate()
            .all(|(index, capability)| !capabilities[..index].contains(capability))
}

pub(super) fn valid_agent_hello(agent: &tessera_protocol::schema::AgentHello) -> bool {
    agent
        .label
        .as_deref()
        .is_none_or(|label| bounded_identifier_text(label, 256))
        && valid_capability_list(&agent.requested)
        && agent.credential.as_deref().is_none_or(|credential| {
            bounded_identifier_text(credential, 512) && credential.is_ascii()
        })
}

pub(super) fn valid_principal_id(principal: &str) -> bool {
    tessera_authority::authority::ActorPrincipal::new(principal.to_owned()).is_ok()
}

pub(super) fn valid_app_pick_request(
    choices: &[String],
    subject: Option<&str>,
    last_choice: Option<&str>,
) -> bool {
    (1..=256).contains(&choices.len())
        && choices
            .iter()
            .all(|choice| bounded_text(choice, 512, false))
        && choices
            .iter()
            .enumerate()
            .all(|(index, choice)| !choices[..index].contains(choice))
        && subject.is_none_or(|value| bounded_text(value, 1_024, true))
        && last_choice.is_none_or(|value| {
            bounded_text(value, 512, false) && choices.iter().any(|choice| choice == value)
        })
}

pub(super) fn valid_wallpaper_path(path: &Path) -> bool {
    tessera_authority::authority::ActorResource::FilesystemPath {
        path: path.to_path_buf(),
        access: tessera_authority::authority::FilesystemAccess::Read,
    }
    .validate()
    .is_ok()
}

pub(super) fn subject_owns_interaction_domain(
    snapshot: &tessera_authority::interaction_domain::InteractionDomainSnapshot,
    subject: &str,
    interaction_domain: tessera_authority::interaction_domain::InteractionDomainId,
) -> bool {
    let Some(interaction_domain) = snapshot
        .interaction_domains
        .iter()
        .find(|candidate| candidate.id == interaction_domain)
    else {
        return false;
    };
    snapshot
        .principals
        .iter()
        .find(|principal| principal.id == interaction_domain.controller)
        .and_then(|principal| principal.subject.as_deref())
        == Some(subject)
}

pub(super) fn filter_windows(
    windows: Vec<tessera_desktop::window::Window>,
    scope: &Scope,
) -> Vec<tessera_desktop::window::Window> {
    windows
        .into_iter()
        .filter(|window| scope.permits_window(window.id))
        .map(|mut window| {
            window.parent = None;
            window.parent_id = window.parent_id.filter(|id| scope.permits_window(*id));
            window
        })
        .collect()
}

pub(super) fn filter_workspaces(
    mut snapshot: tessera_desktop::workspace::WorkspaceSnapshot,
    scope: &Scope,
) -> tessera_desktop::workspace::WorkspaceSnapshot {
    snapshot
        .outputs
        .retain(|output| scope.permits_output(output.id));
    for output in &mut snapshot.outputs {
        output
            .workspaces
            .retain(|workspace| scope.permits_workspace(workspace.id));
        for workspace in &mut output.workspaces {
            workspace
                .toplevels
                .retain(|window| scope.permits_window(*window));
        }
        if output
            .current
            .is_some_and(|current| !scope.permits_workspace(current))
        {
            output.current = output.workspaces.first().map(|workspace| workspace.id);
        }
    }
    snapshot
}

pub(super) fn may_list_domains(scope: &Scope, subject: Option<&str>) -> bool {
    scope.permits_observation(ActorCapability::ObserveInteractionDomains)
        || (subject.is_some()
            && scope.permits_observation(ActorCapability::ObserveOwnInteractionDomains))
}

pub(super) fn filter_interaction_domains(
    mut snapshot: tessera_authority::interaction_domain::InteractionDomainSnapshot,
    scope: &Scope,
    subject: Option<&str>,
) -> tessera_authority::interaction_domain::InteractionDomainSnapshot {
    let include_human = scope.permits_observation(ActorCapability::ObserveInteractionDomains);
    let principal_subjects = snapshot
        .principals
        .iter()
        .map(|principal| (principal.id, principal.subject.as_deref()))
        .collect::<std::collections::BTreeMap<_, _>>();
    snapshot.interaction_domains.retain(|interaction_domain| {
        if !scope.permits_interaction_domain(interaction_domain.id) {
            return false;
        }
        let Some(subject) = subject else {
            return include_human;
        };
        (include_human
            && interaction_domain.kind
                == tessera_authority::interaction_domain::InteractionDomainKind::Human)
            || principal_subjects
                .get(&interaction_domain.controller)
                .copied()
                .flatten()
                == Some(subject)
    });
    let interaction_domains = snapshot
        .interaction_domains
        .iter()
        .map(|interaction_domain| interaction_domain.id)
        .collect::<std::collections::BTreeSet<_>>();
    let principals = snapshot
        .interaction_domains
        .iter()
        .map(|interaction_domain| interaction_domain.controller)
        .collect::<std::collections::BTreeSet<_>>();
    snapshot
        .principals
        .retain(|principal| principals.contains(&principal.id));
    snapshot
        .seats
        .retain(|seat| interaction_domains.contains(&seat.interaction_domain));
    snapshot.interaction_groups.retain_mut(|group| {
        if !interaction_domains.contains(&group.control_interaction_domain) {
            return false;
        }
        group
            .observer_interaction_domains
            .retain(|observer| interaction_domains.contains(observer));
        group.windows.retain(|window| scope.permits_window(*window));
        !group.windows.is_empty()
    });
    let clients = snapshot
        .interaction_groups
        .iter()
        .map(|group| group.client)
        .collect::<std::collections::BTreeSet<_>>();
    snapshot
        .clients
        .retain(|client| clients.contains(&client.id));
    snapshot
}

pub(super) fn filter_journal(
    mut snapshot: tessera_protocol::journal::JournalSnapshot,
    scope: &Scope,
    subject: Option<&str>,
) -> tessera_protocol::journal::JournalSnapshot {
    snapshot
        .entries
        .retain(|entry| journal_entry_permitted(entry, scope, subject));
    snapshot
}

/// Whether one journal entry may be delivered to a connection with this
/// scope and subject — the per-entry half of [`filter_journal`], shared with
/// the journal subscription lanes (ADR-0125).
pub(super) fn journal_entry_permitted(
    entry: &tessera_protocol::journal::JournalEntry,
    scope: &Scope,
    subject: Option<&str>,
) -> bool {
    if let Some(subject) = subject
        && let tessera_protocol::journal::Origin::Actor { principal, .. } = &entry.origin
        && principal != subject
    {
        return false;
    }
    match &entry.mutation {
        JournalMutation::Command { cmd } => cmd.permitted_by(scope),
        JournalMutation::InteractionDomain { action, .. } => {
            scope.permits_interaction_domain_action_resources(action)
        }
        JournalMutation::ActorAction {
            interaction_domain,
            target_window,
            ..
        } => {
            scope.permits_interaction_domain(*interaction_domain)
                && scope.permits_window(*target_window)
        }
        JournalMutation::Settings { .. } | JournalMutation::Screenshot { .. } => true,
        JournalMutation::AgentAuth { principal, .. } => {
            subject.is_none_or(|subject| principal == subject)
        }
        // A platform scope claim is compositor-internal: principal-bound
        // agent lanes never observe it.
        JournalMutation::ScopeClaim { .. } => subject.is_none(),
        JournalMutation::ActorSession { principal, .. }
        | JournalMutation::ResourceGrant { principal, .. }
        | JournalMutation::ResourceGrantAttempt { principal, .. }
        | JournalMutation::CapabilityUse { principal, .. } => subject.is_none_or(|subject| {
            principal
                .as_ref()
                .is_some_and(|principal| principal.as_ref() == subject)
        }),
        JournalMutation::External { .. } => true,
    }
}

pub(super) fn audit_resource_grant_refusal<H: Handler>(
    handler: &H,
    conn_id: u64,
    subject: Option<&str>,
    session: tessera_authority::authority::ActorSessionId,
    action: tessera_protocol::journal::ResourceGrantAttemptAction,
    resource: Option<&tessera_authority::authority::ActorResource>,
) {
    let reason = match action {
        tessera_protocol::journal::ResourceGrantAttemptAction::Issue => {
            "resource grant issue refused"
        }
        tessera_protocol::journal::ResourceGrantAttemptAction::Consume => {
            "resource grant consume refused"
        }
        tessera_protocol::journal::ResourceGrantAttemptAction::Revoke => {
            "resource grant revoke refused"
        }
    };
    handler.audit_refusal(
        conn_id,
        subject,
        JournalMutation::ResourceGrantAttempt {
            session,
            principal: subject
                .and_then(|value| tessera_authority::authority::ActorPrincipal::new(value).ok()),
            action,
            capability: resource
                .map(tessera_authority::authority::ActorResource::required_capability),
            resource_kind: resource.map(tessera_protocol::journal::ResourceKind::from),
        },
        reason.to_owned(),
    );
}

pub(super) fn audit_capability_response<H: Handler>(
    handler: &H,
    binding: &LiveScopeBinding,
    capability: ActorCapability,
    action: tessera_protocol::journal::CapabilityUseAction,
    response: &Response,
) {
    let effect = if matches!(response, Response::Error { .. }) {
        tessera_protocol::journal::Effect::Refused {
            reason: "capability use refused".into(),
        }
    } else {
        tessera_protocol::journal::Effect::Applied
    };
    audit_capability_effect(handler, binding, capability, action, effect);
}

pub(super) fn audit_capability_effect<H: Handler>(
    handler: &H,
    binding: &LiveScopeBinding,
    capability: ActorCapability,
    action: tessera_protocol::journal::CapabilityUseAction,
    effect: tessera_protocol::journal::Effect,
) {
    handler.audit_capability_use(
        binding.connection_id,
        binding.principal.as_ref().map(AsRef::as_ref),
        binding.session,
        capability,
        action,
        effect,
    );
}

pub(super) fn subject_may_transfer_through(
    snapshot: &tessera_authority::interaction_domain::InteractionDomainSnapshot,
    subject: &str,
    interaction_domain: tessera_authority::interaction_domain::InteractionDomainId,
) -> bool {
    interaction_domain == tessera_authority::interaction_domain::HUMAN_INTERACTION_DOMAIN
        || subject_owns_interaction_domain(snapshot, subject, interaction_domain)
}

pub(super) fn authorize_subject_interaction_domain_action(
    subject: &str,
    action: &InteractionDomainAction,
    snapshot: &tessera_authority::interaction_domain::InteractionDomainSnapshot,
) -> Result<(), String> {
    let owns =
        |interaction_domain| subject_owns_interaction_domain(snapshot, subject, interaction_domain);
    let transfer =
        |interaction_domain| subject_may_transfer_through(snapshot, subject, interaction_domain);
    let allowed = match action {
        InteractionDomainAction::Create { .. } => true,
        InteractionDomainAction::Revoke {
            interaction_domain,
            fallback,
            ..
        } => owns(*interaction_domain) && transfer(*fallback),
        InteractionDomainAction::Transact { mutations, .. } => mutations.iter().all(|mutation| {
            match mutation {
                tessera_authority::interaction_domain::InteractionDomainMutation::TransferWindow {
                    window,
                    target,
                    ..
                } => snapshot
                    .interaction_groups
                    .iter()
                    .find(|group| group.windows.contains(window))
                    .is_some_and(|group| {
                        transfer(group.control_interaction_domain) && transfer(*target)
                    }),
                tessera_authority::interaction_domain::InteractionDomainMutation::SetObserver {
                    group,
                    interaction_domain,
                    ..
                } => {
                    owns(*interaction_domain)
                        && snapshot
                            .interaction_groups
                            .iter()
                            .find(|candidate| candidate.id == *group)
                            .is_some_and(|group| transfer(group.control_interaction_domain))
                }
                tessera_authority::interaction_domain::InteractionDomainMutation::ConfigureOutput {
                    interaction_domain,
                    ..
                }
                | tessera_authority::interaction_domain::InteractionDomainMutation::SetState {
                    interaction_domain,
                    ..
                } => owns(*interaction_domain),
            }
        }),
    };
    allowed
        .then_some(())
        .ok_or_else(|| "out of scope: InteractionDomain is owned by another principal".into())
}

/// Keep wire compatibility separate from the authoritative, live grant.
pub(super) fn wire_scope(mut scope: Scope, version: u32) -> Scope {
    if version < tessera_protocol::SOUND_SETTINGS_VERSION {
        for ops in [&mut scope.ops, &mut scope.ask_ops].into_iter().flatten() {
            ops.retain(|op| *op != ActorCapability::WriteSettingsSounds);
        }
    }
    scope
}

/// Both journal snapshots and push delivery can carry new tagged variants.
pub(super) fn journal_decodable(entry: &JournalEntry, version: u32) -> bool {
    use ActorCapability::WriteSettingsSounds;
    use tessera_protocol::journal::AgentAuthAction;
    if let JournalMutation::Command {
        cmd:
            tessera_protocol::journal::AuditedCommand::System {
                action: tessera_protocol::SystemAction::SetPowerProfile { .. },
            },
    } = &entry.mutation
    {
        return version >= tessera_protocol::schema::POWER_PROFILES_VERSION;
    }
    if let JournalMutation::Settings { action, .. } = &entry.mutation {
        return tessera_protocol::check_settings_version(action, version).is_ok();
    }
    version >= tessera_protocol::SOUND_SETTINGS_VERSION
        || !matches!(
            &entry.mutation,
            JournalMutation::AgentAuth {
                action: AgentAuthAction::Granted {
                    op: WriteSettingsSounds,
                    ..
                } | AgentAuthAction::GrantRevoked {
                    op: WriteSettingsSounds
                },
                ..
            } | JournalMutation::ResourceGrant {
                capability: WriteSettingsSounds,
                ..
            } | JournalMutation::ResourceGrantAttempt {
                capability: Some(WriteSettingsSounds),
                ..
            } | JournalMutation::CapabilityUse {
                capability: WriteSettingsSounds,
                ..
            }
        )
}
