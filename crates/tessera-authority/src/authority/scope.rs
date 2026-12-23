use crate::interaction_domain::InteractionDomainId;
use tessera_desktop::window::WindowId;
use tessera_desktop::workspace::OutputId;
use tessera_desktop::workspace::WorkspaceId;

use super::{ActorCapability, AuthorizationDecision};

/// Transport-neutral operation and GUI-resource ceiling for one Actor.
///
/// `None` on a resource axis means every resource on that axis. Operations
/// are intentionally asymmetric: ordinary trusted-local compatibility may
/// use `None`, but high-risk Actor operations must always be named explicitly
/// by the adapter that authorizes them.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ActorScope {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub windows: Option<Vec<WindowId>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspaces: Option<Vec<WorkspaceId>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outputs: Option<Vec<OutputId>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interaction_domains: Option<Vec<InteractionDomainId>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ops: Option<Vec<ActorCapability>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask_ops: Option<Vec<ActorCapability>>,
}

impl ActorScope {
    pub fn unscoped() -> Self {
        Self::default()
    }

    /// The built-in owner-admin scope (`LOCAL_OWNER_ADMIN_SCOPE`): the
    /// observation and desktop/session surface native owner tools such as the
    /// `tessera` CLI use. Anonymous connections hold no observation
    /// capability (fail-closed), so an owner tool names this scope. This is
    /// the single definition: the compositor resolves the scope to it and
    /// test fakes reuse it, so the two cannot drift.
    /// The built-in agent-administration scope (`LOCAL_AGENT_ADMIN_SCOPE`):
    /// principal and grant management only. Single definition, as for
    /// [`Self::owner_admin`].
    pub fn agent_admin() -> Self {
        use ActorCapability as Cap;
        Self {
            ops: Some(vec![
                Cap::ObserveInteractionDomains,
                Cap::ObserveJournal,
                Cap::ReadPolicy,
                Cap::WritePolicy,
            ]),
            ..Self::default()
        }
    }

    /// The built-in Interaction Domain administration scope
    /// (`LOCAL_INTERACTION_DOMAIN_ADMIN_SCOPE`). Single definition, as for
    /// [`Self::owner_admin`].
    pub fn interaction_domain_admin() -> Self {
        use ActorCapability as Cap;
        Self {
            ops: Some(vec![
                Cap::ObserveWindows,
                Cap::ObserveWorkspaces,
                Cap::ObserveOutputs,
                Cap::ObserveInteractionDomains,
                Cap::ObserveJournal,
                Cap::InjectInteractionDomainInput,
                Cap::CreateInteractionDomain,
                Cap::TransactInteractionDomain,
                Cap::RevokeInteractionDomain,
                Cap::CaptureInteractionDomain,
                Cap::ObserveInteractionDomain,
                Cap::LaunchInInteractionDomain,
            ]),
            ..Self::default()
        }
    }

    /// The built-in Settings application scope (`LOCAL_SETTINGS_SCOPE`):
    /// observe and write desktop settings, observe windows, outputs and
    /// system status, and raise only windows the peer owns
    /// (`FocusOwnWindow`). Single definition, as for [`Self::owner_admin`].
    pub fn settings_app() -> Self {
        use ActorCapability as Cap;
        let mut ops = vec![
            Cap::ObserveWindows,
            Cap::ObserveOutputs,
            Cap::ObserveSettings,
            Cap::ObserveSystem,
            Cap::FocusOwnWindow,
        ];
        ops.extend(Cap::ALL_SETTINGS_WRITE);
        Self {
            ops: Some(ops),
            ..Self::default()
        }
    }

    /// The built-in supervised shell scope (`LOCAL_SHELL_SCOPE`, ADR-0297):
    /// observation, live device controls, settings writes, and the window,
    /// workspace, launch and notification operations its components emit.
    /// Session commands are closed. Single definition, as for
    /// [`Self::owner_admin`].
    pub fn shell() -> Self {
        use ActorCapability as Cap;
        let mut ops = Vec::from(Cap::ALL_OBSERVE);
        ops.extend(Cap::ALL_LIVE_DEVICE_CONTROLS);
        ops.extend(Cap::ALL_SETTINGS_WRITE);
        ops.extend([
            Cap::Focus,
            Cap::Minimize,
            Cap::SetWindowGeometry,
            Cap::SetWindowMaximized,
            Cap::SetWindowFullscreen,
            Cap::SetWindowAlwaysOnTop,
            Cap::Close,
            Cap::SwitchWorkspace,
            Cap::ToggleVista,
            Cap::LaunchApp,
            Cap::DismissNotification,
        ]);
        Self {
            ops: Some(ops),
            ..Self::default()
        }
    }

    /// Built-in scope for Nora (`tessera-nora`, ADR-0341): full desktop
    /// observation, live device controls, persistent settings, window/workspace
    /// orchestration, notifications, and `PickConfirm` for compositor-owned
    /// confirmation of disruptive/sensitive entries. Explicitly excludes
    /// `QuitSession`, `ControlHostPower`, `InjectInput`, and policy/agent admin
    /// mutations.
    pub fn nora() -> Self {
        use ActorCapability as Cap;
        let mut ops = Vec::from(Cap::ALL_OBSERVE);
        ops.extend(Cap::ALL_LIVE_DEVICE_CONTROLS);
        ops.extend(Cap::ALL_SETTINGS_WRITE);
        ops.extend([
            Cap::Focus,
            Cap::Minimize,
            Cap::Close,
            Cap::SetWindowGeometry,
            Cap::SetWindowMaximized,
            Cap::SetWindowFullscreen,
            Cap::SetWindowAlwaysOnTop,
            Cap::SwitchWorkspace,
            Cap::MoveToWorkspace,
            Cap::Notify,
            Cap::DismissNotification,
            Cap::ToggleVista,
            Cap::LaunchApp,
            Cap::PickConfirm,
        ]);
        Self {
            ops: Some(ops),
            ..Self::default()
        }
    }

    pub fn owner_admin() -> Self {
        use ActorCapability as Cap;
        let mut ops = Vec::from(Cap::ALL_OBSERVE);
        ops.extend(Cap::ALL_LIVE_DEVICE_CONTROLS);
        ops.extend(Cap::ALL_SETTINGS_WRITE);
        ops.extend([
            Cap::Focus,
            Cap::Minimize,
            Cap::Close,
            Cap::SetWindowGeometry,
            Cap::SetWindowMaximized,
            Cap::SetWindowFullscreen,
            Cap::SetWindowAlwaysOnTop,
            Cap::SwitchWorkspace,
            Cap::MoveToWorkspace,
            Cap::ControlHostPower,
            Cap::Notify,
            Cap::DismissNotification,
            Cap::ToggleVista,
            Cap::CaptureOutput,
            Cap::ManageVirtualOutput,
            Cap::PersistVirtualOutput,
            Cap::QuitSession,
        ]);
        Self {
            ops: Some(ops),
            ..Self::default()
        }
    }

    pub fn permits_window(&self, window: WindowId) -> bool {
        allows(&self.windows, window)
    }

    pub fn permits_workspace(&self, workspace: WorkspaceId) -> bool {
        allows(&self.workspaces, workspace)
    }

    pub fn permits_output(&self, output: OutputId) -> bool {
        allows(&self.outputs, output)
    }

    pub fn permits_interaction_domain(&self, interaction_domain: InteractionDomainId) -> bool {
        allows(&self.interaction_domains, interaction_domain)
    }

    /// Strict fail-closed observation check: every caller (component, paired
    /// agent, app, or anonymous) must explicitly hold the `Observe*` capability.
    /// There is no anonymous or ambient query bypass.
    pub fn permits_observation(&self, op: ActorCapability) -> bool {
        self.pregrants(op)
    }

    /// Decide any capability without an extra resource axis.
    pub fn decide_capability(&self, capability: ActorCapability) -> AuthorizationDecision {
        if self.pregrants(capability) {
            AuthorizationDecision::Permit
        } else if self.asks(capability) {
            AuthorizationDecision::Ask(capability)
        } else {
            AuthorizationDecision::Deny
        }
    }

    /// Compile this scope into a declarative [`super::PolicySet`] for the unified PDP.
    pub fn to_policy_set(&self, lifecycle: super::GrantLifecycle) -> super::PolicySet {
        let mut policy = super::PolicySet::default();
        if let Some(ops) = &self.ops {
            for &cap in ops {
                if let Some((action, resource)) = cap.to_action_resource() {
                    policy = policy.permit(action, resource, lifecycle);
                }
            }
        }
        if let Some(ask_ops) = &self.ask_ops {
            for &cap in ask_ops {
                if let Some((action, resource)) = cap.to_action_resource() {
                    policy = policy.ask(action, resource, lifecycle);
                }
            }
        }
        policy
    }

    pub fn permits_interaction_domain_capture(
        &self,
        interaction_domain: InteractionDomainId,
    ) -> bool {
        self.pregrants(ActorCapability::CaptureInteractionDomain)
            && self.permits_interaction_domain(interaction_domain)
    }

    pub fn permits_interaction_domain_capture_target(
        &self,
        interaction_domain: InteractionDomainId,
    ) -> bool {
        self.permits_interaction_domain(interaction_domain)
    }

    pub fn pregrants(&self, op: ActorCapability) -> bool {
        self.ops
            .as_ref()
            .is_some_and(|operations| operations.contains(&op))
    }

    pub fn asks(&self, op: ActorCapability) -> bool {
        self.ask_ops
            .as_ref()
            .is_some_and(|operations| operations.contains(&op))
    }

    /// Desktop observations include all visible windows and mirrors. A resource
    /// allowlist on any axis would be violated by a whole-output capture.
    pub fn can_request_desktop_control(&self) -> bool {
        self.windows.is_none()
            && self.workspaces.is_none()
            && self.outputs.is_none()
            && self.interaction_domains.is_none()
            && self.asks(ActorCapability::ControlDesktop)
    }

    /// Decide one explicitly capability-classed Interaction Domain operation.
    /// Observation and action remain separate because the caller supplies the
    /// exact capability rather than relying on an ambient query permission.
    pub fn decide_interaction_domain_capability(
        &self,
        interaction_domain: InteractionDomainId,
        capability: ActorCapability,
    ) -> AuthorizationDecision {
        if !self.permits_interaction_domain(interaction_domain) {
            return AuthorizationDecision::Deny;
        }
        if self.pregrants(capability) {
            AuthorizationDecision::Permit
        } else if self.asks(capability) {
            AuthorizationDecision::Ask(capability)
        } else {
            AuthorizationDecision::Deny
        }
    }

    /// Decide one per-window content capture. The window axis bounds which
    /// windows may be captured; the operation itself must still be named
    /// explicitly as a pregrant or an ask.
    pub fn decide_window_capture(&self, window: WindowId) -> AuthorizationDecision {
        if !self.permits_window(window) {
            return AuthorizationDecision::Deny;
        }
        if self.pregrants(ActorCapability::CaptureWindow) {
            AuthorizationDecision::Permit
        } else if self.asks(ActorCapability::CaptureWindow) {
            AuthorizationDecision::Ask(ActorCapability::CaptureWindow)
        } else {
            AuthorizationDecision::Deny
        }
    }

    pub fn decide_interaction_domain_capture(
        &self,
        interaction_domain: InteractionDomainId,
    ) -> AuthorizationDecision {
        self.decide_interaction_domain_capability(
            interaction_domain,
            ActorCapability::CaptureInteractionDomain,
        )
    }

    pub fn decide_interaction_domain_observation(
        &self,
        interaction_domain: InteractionDomainId,
    ) -> AuthorizationDecision {
        self.decide_interaction_domain_capability(
            interaction_domain,
            ActorCapability::ObserveInteractionDomain,
        )
    }

    pub fn decide_interaction_domain_input(
        &self,
        interaction_domain: InteractionDomainId,
    ) -> AuthorizationDecision {
        self.decide_interaction_domain_capability(
            interaction_domain,
            ActorCapability::InjectInteractionDomainInput,
        )
    }
}

pub(crate) fn allows<T: PartialEq + Copy>(allowlist: &Option<Vec<T>>, value: T) -> bool {
    allowlist
        .as_ref()
        .is_none_or(|values| values.contains(&value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observation_and_action_capabilities_are_independent() {
        let scope = ActorScope {
            interaction_domains: Some(vec![InteractionDomainId(4)]),
            ops: Some(vec![ActorCapability::ObserveInteractionDomain]),
            ask_ops: Some(vec![ActorCapability::InjectInteractionDomainInput]),
            ..ActorScope::default()
        };
        assert_eq!(
            scope.decide_interaction_domain_capability(
                InteractionDomainId(4),
                ActorCapability::ObserveInteractionDomain,
            ),
            AuthorizationDecision::Permit
        );
        assert_eq!(
            scope.decide_interaction_domain_capability(
                InteractionDomainId(4),
                ActorCapability::InjectInteractionDomainInput,
            ),
            AuthorizationDecision::Ask(ActorCapability::InjectInteractionDomainInput)
        );
        assert_eq!(
            scope.decide_interaction_domain_capability(
                InteractionDomainId(9),
                ActorCapability::ObserveInteractionDomain,
            ),
            AuthorizationDecision::Deny
        );
    }

    #[test]
    fn window_capture_requires_window_and_named_operation() {
        let scope = ActorScope {
            windows: Some(vec![WindowId(7)]),
            ops: Some(vec![ActorCapability::CaptureWindow]),
            ..ActorScope::default()
        };
        assert_eq!(
            scope.decide_window_capture(WindowId(7)),
            AuthorizationDecision::Permit
        );
        assert_eq!(
            scope.decide_window_capture(WindowId(8)),
            AuthorizationDecision::Deny
        );

        let asking = ActorScope {
            ask_ops: Some(vec![ActorCapability::CaptureWindow]),
            ..ActorScope::default()
        };
        assert_eq!(
            asking.decide_window_capture(WindowId(7)),
            AuthorizationDecision::Ask(ActorCapability::CaptureWindow)
        );

        let unrelated = ActorScope {
            ops: Some(vec![ActorCapability::CaptureOutput]),
            ..ActorScope::default()
        };
        assert_eq!(
            unrelated.decide_window_capture(WindowId(7)),
            AuthorizationDecision::Deny
        );
    }
}
