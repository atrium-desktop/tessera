//! Unified Policy Decision Point (PDP) for Tessera.
//!
//! Every authorization decision across Wayland, IPC, xdg-desktop-portal, MCP,
//! and CLI reduces to one pure evaluation:
//!
//! `Authorize(Principal, Action, Resource, Context) -> PolicyDecision`
//!
//! Design invariants:
//! - Default-deny: an unmatched request is always refused.
//! - Explicit-deny precedence: any matching `Deny` rule overrides `Permit` and `Ask`.
//! - Attenuation only: a `Delegated { broker, subject }` principal receives the
//!   strict intersection of its broker's policy and its subject's policy.
//! - Ownership predicates (`Owner::SelfOwned`) eliminate scope-name special cases
//!   from transport dispatchers.
//! - Session lock and VT activity gates are evaluated uniformly inside the PDP.

use std::collections::BTreeMap;

use tessera_desktop::window::WindowId;
use tessera_desktop::workspace::{OutputId, WorkspaceId};

use crate::interaction_domain::InteractionDomainId;

use super::{ActorPrincipal, ActorResource};

const MAX_DELEGATION_DEPTH: usize = 8;

/// Validated identifier for a first-party system component (e.g. `tessera-shell`,
/// `atrium-portal`, `tessera-settings`, `tessera-idle`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize)]
#[serde(transparent)]
pub struct ComponentId(String);

impl ComponentId {
    pub fn new(value: impl Into<String>) -> Result<Self, &'static str> {
        let value = value.into();
        if value.is_empty()
            || value.len() > 128
            || !value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        {
            return Err("component id is empty, oversized, or contains unsafe characters");
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for ComponentId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl<'de> serde::Deserialize<'de> for ComponentId {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::new(value).map_err(serde::de::Error::custom)
    }
}

/// Verified desktop application identity (from `wp_security_context_v1`,
/// portal D-Bus credentials, or kernel `SO_PEERCRED` + cgroup/desktop-id).
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub struct AppIdentity {
    pub app_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox_engine: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<String>,
}

impl AppIdentity {
    pub fn new(app_id: impl Into<String>) -> Result<Self, &'static str> {
        let app_id = app_id.into();
        if app_id.is_empty()
            || app_id.len() > 256
            || app_id.chars().any(char::is_control)
            || app_id.contains('\0')
        {
            return Err("app_id is empty, oversized, or contains control characters");
        }
        Ok(Self {
            app_id,
            sandbox_engine: None,
            instance_id: None,
        })
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if self.app_id.is_empty()
            || self.app_id.len() > 256
            || self.app_id.chars().any(char::is_control)
        {
            return Err("app_id is invalid");
        }
        if let Some(engine) = &self.sandbox_engine
            && (engine.is_empty() || engine.len() > 128 || engine.chars().any(char::is_control))
        {
            return Err("sandbox_engine is invalid");
        }
        if let Some(instance) = &self.instance_id
            && (instance.is_empty()
                || instance.len() > 256
                || instance.chars().any(char::is_control))
        {
            return Err("instance_id is invalid");
        }
        Ok(())
    }
}

/// Authenticated caller identity across all desktop transports.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Principal {
    /// First-party desktop component authenticated via pre-authenticated fd or
    /// kernel-verified executable identity.
    Component { id: ComponentId },
    /// Desktop application (sandboxed or host).
    App { identity: AppIdentity },
    /// User-paired automation / MCP agent.
    Agent { id: ActorPrincipal },
    /// Broker acting on behalf of a downstream subject (e.g. `atrium-portal`
    /// acting for `org.mozilla.firefox`). Effective authority is the strict
    /// intersection of broker and subject policies.
    Delegated {
        broker: Box<Principal>,
        subject: Box<Principal>,
    },
    /// Unauthenticated local peer. Holds zero default privileges.
    Anonymous,
}

impl Principal {
    pub fn component(id: impl Into<String>) -> Result<Self, &'static str> {
        Ok(Self::Component {
            id: ComponentId::new(id)?,
        })
    }

    pub fn app(app_id: impl Into<String>) -> Result<Self, &'static str> {
        Ok(Self::App {
            identity: AppIdentity::new(app_id)?,
        })
    }

    pub fn agent(id: ActorPrincipal) -> Self {
        Self::Agent { id }
    }

    pub fn delegated(broker: Principal, subject: Principal) -> Result<Self, &'static str> {
        let candidate = Self::Delegated {
            broker: Box::new(broker),
            subject: Box::new(subject),
        };
        if candidate.delegation_depth() > MAX_DELEGATION_DEPTH {
            return Err("delegation chain exceeds maximum depth");
        }
        Ok(candidate)
    }

    pub fn is_anonymous(&self) -> bool {
        matches!(self, Self::Anonymous)
    }

    /// The ultimate subject on whose behalf an operation is performed.
    pub fn effective_subject(&self) -> &Principal {
        match self {
            Self::Delegated { subject, .. } => subject.effective_subject(),
            other => other,
        }
    }

    pub fn delegation_depth(&self) -> usize {
        match self {
            Self::Delegated { broker, subject } => {
                1 + broker.delegation_depth().max(subject.delegation_depth())
            }
            _ => 0,
        }
    }

    /// Stable, log-safe canonical string key for audit and policy indexing.
    pub fn canonical_key(&self) -> String {
        match self {
            Self::Component { id } => format!("component:{id}"),
            Self::App { identity } => match &identity.sandbox_engine {
                Some(engine) => format!("app:{engine}:{}", identity.app_id),
                None => format!("app:{}", identity.app_id),
            },
            Self::Agent { id } => format!("agent:{id}"),
            Self::Delegated { broker, subject } => {
                format!(
                    "delegated({}->{})",
                    broker.canonical_key(),
                    subject.canonical_key()
                )
            }
            Self::Anonymous => "anonymous".to_owned(),
        }
    }
}

/// Ownership predicate for resource selectors.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "owner", rename_all = "snake_case")]
pub enum Owner {
    Any,
    /// Matches iff the concrete resource is owned by the requesting principal's
    /// effective subject.
    SelfOwned,
    Specific {
        principal: Principal,
    },
}

impl Owner {
    fn matches(&self, requester: &Principal, resource_owner: Option<&Principal>) -> bool {
        match self {
            Self::Any => true,
            Self::SelfOwned => {
                let subject = requester.effective_subject();
                !subject.is_anonymous() && resource_owner == Some(subject)
            }
            Self::Specific { principal } => resource_owner == Some(principal),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "match", rename_all = "snake_case")]
pub enum WindowSelector {
    Any,
    Id { id: WindowId },
    OwnedBy { owner: Owner },
    InDomain { domain: InteractionDomainId },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "match", rename_all = "snake_case")]
pub enum WorkspaceSelector {
    Any,
    Id { id: WorkspaceId },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "match", rename_all = "snake_case")]
pub enum OutputSelector {
    Any,
    Id { id: OutputId },
    Virtual { owner: Owner },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "match", rename_all = "snake_case")]
pub enum DomainSelector {
    Any,
    Id { id: InteractionDomainId },
    OwnedBy { owner: Owner },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "match", rename_all = "snake_case")]
pub enum NotificationSelector {
    Any,
    Id { id: u64 },
    OwnedBy { owner: Owner },
}

/// Orthogonal desktop settings namespaces matching `tessera_desktop::settings::SettingsAction`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingNamespace {
    Sounds,
    Any,
    Input,
    Display,
    Preferences,
    Idle,
    Dock,
    HotZones,
    Wallpaper,
}

impl SettingNamespace {
    pub fn matches(self, target: Self) -> bool {
        self == Self::Any || self == target
    }
}

/// Orthogonal live hardware / system device classes (replaces monolithic `SystemControl`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceClass {
    Any,
    AudioOutput,
    AudioInput,
    Backlight,
    KeyboardBacklight,
    Wifi,
    Bluetooth,
    Cast,
    DoNotDisturb,
    PowerMode,
    HostPower,
}

impl DeviceClass {
    pub fn matches(self, target: Self) -> bool {
        self == Self::Any || self == target
    }
}

/// Strongly-typed target resource governed by the PDP.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Resource {
    Window(WindowSelector),
    Workspace(WorkspaceSelector),
    Output(OutputSelector),
    InteractionDomain(DomainSelector),
    Notification(NotificationSelector),
    Setting { namespace: SettingNamespace },
    Device { class: DeviceClass },
    Session,
    Audit,
    External { resource: ActorResource },
}

/// Window state mutation sub-kind (splits previous `SetWindowGeometry` grab-bag).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowStateKind {
    Any,
    Maximized,
    Fullscreen,
    AlwaysOnTop,
}

impl WindowStateKind {
    pub fn matches(self, target: Self) -> bool {
        self == Self::Any || self == target
    }
}

/// User-consent interactive prompt categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptKind {
    Target,
    App,
    Confirm,
    Secret,
}

/// Atomic, orthogonal desktop actions.
///
/// Every action represents one indivisible observation or side-effect primitive.
/// Granularity comes from the Cartesian product `Action × Resource`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(tag = "verb", rename_all = "snake_case")]
pub enum Action {
    /// Read metadata / state of the targeted resource.
    Observe,
    /// Capture framebuffer pixels of a Window, Output, or InteractionDomain.
    CapturePixels,
    /// Stream continuous framebuffer frames of a Window or Output.
    StreamPixels,
    /// Inject synthetic pointer/keyboard input into a Window, Output, or InteractionDomain.
    InputInject,
    /// Launch a desktop application (into the Session/Workspace or an InteractionDomain).
    LaunchApp,

    // Window mutations
    WindowFocus,
    WindowMinimize,
    WindowClose,
    WindowMove,
    WindowSetGeometry,
    WindowSetState {
        kind: WindowStateKind,
    },
    WindowCycle,

    // Workspace mutations
    WorkspaceSwitch,
    WorkspaceAssignWindow,

    // Output mutations
    OutputManageVirtual {
        persistent: bool,
    },

    // InteractionDomain mutations
    DomainCreate,
    DomainTransferControl,
    DomainSetState,
    DomainSetObserver,
    DomainConfigure,
    DomainRevoke,

    // Device & Settings mutations
    DeviceControl,
    SettingsWrite,

    // Notification mutations
    NotificationPost,
    NotificationDismiss,

    // Session-level operations
    SessionLock,
    SessionQuit,
    SessionInhibitIdle,
    SessionSetWallpaper,
    SessionToggleOverview,
    SessionPromptUser {
        kind: PromptKind,
    },
    /// Background clipboard observation and mutation without window focus
    /// (`ext_data_control_manager_v1`).
    ClipboardControl,

    // Policy & Governance
    PolicyRead,
    PolicyWrite,

    // External OCap resource consumption
    ExternalUse,
}

impl Action {
    /// Whether this rule action covers `requested`.
    pub fn matches(self, requested: Self) -> bool {
        match (self, requested) {
            (Self::WindowSetState { kind: rule }, Self::WindowSetState { kind: req }) => {
                rule.matches(req)
            }
            // Permission to manage persistent virtual outputs also covers ephemeral ones.
            (Self::OutputManageVirtual { persistent: true }, Self::OutputManageVirtual { .. }) => {
                true
            }
            (a, b) => a == b,
        }
    }

    /// Whether this action requires an unlocked, active session (VT active and not locked).
    pub fn requires_unlocked_session(self, resource: &Resource) -> bool {
        match self {
            // Session lock/unlock, quit, idle inhibition, settings read, and policy/audit
            // reads are explicitly permitted or handled by their own invariants while locked.
            Self::SessionLock
            | Self::SessionQuit
            | Self::SessionInhibitIdle
            | Self::PolicyRead
            | Self::PolicyWrite => false,
            Self::Observe => matches!(
                resource,
                Resource::Window(_) | Resource::InteractionDomain(_) | Resource::Notification(_)
            ),
            Self::DeviceControl => !matches!(
                resource,
                Resource::Device {
                    class: DeviceClass::Backlight
                        | DeviceClass::KeyboardBacklight
                        | DeviceClass::AudioOutput
                        | DeviceClass::PowerMode
                        | DeviceClass::HostPower
                }
            ),
            _ => true,
        }
    }
}

/// Effect of one declarative policy rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicyEffect {
    Permit,
    Ask,
    Deny,
}

/// Bounded lifetime of an authorization grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrantLifecycle {
    /// Single-use / one-shot OCap token.
    Once,
    /// Valid for the current live session/connection; revoked on disconnect or lock.
    Session,
    /// Persisted until explicitly revoked.
    Persistent,
}

/// One declarative authorization rule.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PolicyRule {
    pub action: Action,
    pub resource: Resource,
    pub effect: PolicyEffect,
    pub lifecycle: GrantLifecycle,
}

/// Live environmental facts evaluated alongside policy rules.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AuthorizationContext {
    /// Whether the session lock screen is currently active.
    pub locked: bool,
    /// Whether the compositor's VT / DRM session is currently active.
    pub vt_active: bool,
    /// Principal that owns the concrete target resource (for `Owner::SelfOwned`).
    pub resource_owner: Option<Principal>,
    /// Controlling interaction domain of the target window (for `WindowSelector::InDomain`).
    pub resource_domain: Option<InteractionDomainId>,
    /// Whether the target output is a virtual output (for `OutputSelector::Virtual`).
    pub is_virtual_output: bool,
}

impl AuthorizationContext {
    pub fn active() -> Self {
        Self {
            locked: false,
            vt_active: true,
            resource_owner: None,
            resource_domain: None,
            is_virtual_output: false,
        }
    }

    pub fn with_owner(mut self, owner: Principal) -> Self {
        self.resource_owner = Some(owner);
        self
    }

    pub fn with_domain(mut self, domain: InteractionDomainId) -> Self {
        self.resource_domain = Some(domain);
        self
    }

    pub fn with_virtual_output(mut self, is_virtual: bool) -> Self {
        self.is_virtual_output = is_virtual;
        self
    }
}

/// Structured reason for a policy denial.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DenyReason {
    DefaultDeny,
    ExplicitDeny,
    SessionLockedOrInactive,
    DelegationDepthExceeded,
    UnknownPrincipal,
}

/// Outcome of evaluating `Authorize(Principal, Action, Resource, Context)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyDecision {
    Permit { lifecycle: GrantLifecycle },
    Ask { action: Action, resource: Resource },
    Deny { reason: DenyReason },
}

impl PolicyDecision {
    pub fn is_permitted(&self) -> bool {
        matches!(self, Self::Permit { .. })
    }
}

/// A principal's ordered declarative policy set.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PolicySet {
    pub rules: Vec<PolicyRule>,
}

impl PolicySet {
    pub fn new(rules: Vec<PolicyRule>) -> Self {
        Self { rules }
    }

    pub fn permit(mut self, action: Action, resource: Resource, lifecycle: GrantLifecycle) -> Self {
        self.rules.push(PolicyRule {
            action,
            resource,
            effect: PolicyEffect::Permit,
            lifecycle,
        });
        self
    }

    pub fn ask(mut self, action: Action, resource: Resource, lifecycle: GrantLifecycle) -> Self {
        self.rules.push(PolicyRule {
            action,
            resource,
            effect: PolicyEffect::Ask,
            lifecycle,
        });
        self
    }

    pub fn deny(mut self, action: Action, resource: Resource) -> Self {
        self.rules.push(PolicyRule {
            action,
            resource,
            effect: PolicyEffect::Deny,
            lifecycle: GrantLifecycle::Persistent,
        });
        self
    }

    /// Evaluate this policy set for a single non-delegated principal.
    ///
    /// Precedence: Context lock/VT hard-gate -> Explicit `Deny` -> `Permit` -> `Ask` -> `DefaultDeny`.
    pub fn evaluate(
        &self,
        principal: &Principal,
        action: Action,
        resource: &Resource,
        ctx: &AuthorizationContext,
    ) -> PolicyDecision {
        if (ctx.locked || !ctx.vt_active) && action.requires_unlocked_session(resource) {
            return PolicyDecision::Deny {
                reason: DenyReason::SessionLockedOrInactive,
            };
        }

        let mut permitted: Option<GrantLifecycle> = None;
        let mut asked = false;

        for rule in &self.rules {
            if !rule.action.matches(action) {
                continue;
            }
            if !resource_matches(&rule.resource, resource, principal, ctx) {
                continue;
            }
            match rule.effect {
                PolicyEffect::Deny => {
                    return PolicyDecision::Deny {
                        reason: DenyReason::ExplicitDeny,
                    };
                }
                PolicyEffect::Permit => {
                    permitted = Some(match permitted {
                        Some(existing) => stronger_lifecycle(existing, rule.lifecycle),
                        None => rule.lifecycle,
                    });
                }
                PolicyEffect::Ask => {
                    asked = true;
                }
            }
        }

        if let Some(lifecycle) = permitted {
            PolicyDecision::Permit { lifecycle }
        } else if asked {
            PolicyDecision::Ask {
                action,
                resource: resource.clone(),
            }
        } else {
            PolicyDecision::Deny {
                reason: DenyReason::DefaultDeny,
            }
        }
    }
}

/// Authoritative policy registry mapping every known principal to its `PolicySet`.
#[derive(Debug, Clone, Default)]
pub struct PolicyEngine {
    policies: BTreeMap<String, PolicySet>,
}

impl PolicyEngine {
    pub fn set_policy(&mut self, principal: &Principal, policy: PolicySet) {
        self.policies.insert(principal.canonical_key(), policy);
    }

    pub fn remove_policy(&mut self, principal: &Principal) -> Option<PolicySet> {
        self.policies.remove(&principal.canonical_key())
    }

    pub fn policy_for(&self, principal: &Principal) -> Option<&PolicySet> {
        self.policies.get(&principal.canonical_key())
    }

    /// Single Policy Decision Point (PDP) entry point.
    ///
    /// For `Principal::Delegated { broker, subject }`, computes the strict
    /// intersection of `broker` and `subject` decisions so delegation can
    /// attenuate authority but never amplify it.
    pub fn authorize(
        &self,
        principal: &Principal,
        action: Action,
        resource: &Resource,
        ctx: &AuthorizationContext,
    ) -> PolicyDecision {
        if principal.delegation_depth() > MAX_DELEGATION_DEPTH {
            return PolicyDecision::Deny {
                reason: DenyReason::DelegationDepthExceeded,
            };
        }
        self.authorize_inner(principal, action, resource, ctx)
    }

    fn authorize_inner(
        &self,
        principal: &Principal,
        action: Action,
        resource: &Resource,
        ctx: &AuthorizationContext,
    ) -> PolicyDecision {
        match principal {
            Principal::Delegated { broker, subject } => {
                let broker_decision = self.authorize_inner(broker, action, resource, ctx);
                let subject_decision = self.authorize_inner(subject, action, resource, ctx);
                intersect_decisions(broker_decision, subject_decision)
            }
            _ => {
                let Some(policy) = self.policy_for(principal) else {
                    if (ctx.locked || !ctx.vt_active) && action.requires_unlocked_session(resource)
                    {
                        return PolicyDecision::Deny {
                            reason: DenyReason::SessionLockedOrInactive,
                        };
                    }
                    return PolicyDecision::Deny {
                        reason: DenyReason::DefaultDeny,
                    };
                };
                policy.evaluate(principal, action, resource, ctx)
            }
        }
    }
}

fn intersect_decisions(a: PolicyDecision, b: PolicyDecision) -> PolicyDecision {
    match (a, b) {
        (PolicyDecision::Deny { reason }, _) | (_, PolicyDecision::Deny { reason }) => {
            PolicyDecision::Deny { reason }
        }
        (PolicyDecision::Permit { lifecycle: la }, PolicyDecision::Permit { lifecycle: lb }) => {
            PolicyDecision::Permit {
                lifecycle: weaker_lifecycle(la, lb),
            }
        }
        (PolicyDecision::Ask { action, resource }, _)
        | (_, PolicyDecision::Ask { action, resource }) => PolicyDecision::Ask { action, resource },
    }
}

fn stronger_lifecycle(a: GrantLifecycle, b: GrantLifecycle) -> GrantLifecycle {
    match (a, b) {
        (GrantLifecycle::Persistent, _) | (_, GrantLifecycle::Persistent) => {
            GrantLifecycle::Persistent
        }
        (GrantLifecycle::Session, _) | (_, GrantLifecycle::Session) => GrantLifecycle::Session,
        (GrantLifecycle::Once, GrantLifecycle::Once) => GrantLifecycle::Once,
    }
}

fn weaker_lifecycle(a: GrantLifecycle, b: GrantLifecycle) -> GrantLifecycle {
    match (a, b) {
        (GrantLifecycle::Once, _) | (_, GrantLifecycle::Once) => GrantLifecycle::Once,
        (GrantLifecycle::Session, _) | (_, GrantLifecycle::Session) => GrantLifecycle::Session,
        (GrantLifecycle::Persistent, GrantLifecycle::Persistent) => GrantLifecycle::Persistent,
    }
}

fn resource_matches(
    rule: &Resource,
    requested: &Resource,
    principal: &Principal,
    ctx: &AuthorizationContext,
) -> bool {
    match (rule, requested) {
        (Resource::Window(rule_sel), Resource::Window(req_sel)) => match (rule_sel, req_sel) {
            (WindowSelector::Any, _) => true,
            (WindowSelector::Id { id: a }, WindowSelector::Id { id: b }) => a == b,
            (WindowSelector::OwnedBy { owner }, _) => {
                owner.matches(principal, ctx.resource_owner.as_ref())
            }
            (WindowSelector::InDomain { domain }, WindowSelector::InDomain { domain: req_d }) => {
                domain == req_d
            }
            (WindowSelector::InDomain { domain }, _) => ctx.resource_domain == Some(*domain),
            _ => false,
        },
        (Resource::Workspace(rule_sel), Resource::Workspace(req_sel)) => {
            match (rule_sel, req_sel) {
                (WorkspaceSelector::Any, _) => true,
                (WorkspaceSelector::Id { id: a }, WorkspaceSelector::Id { id: b }) => a == b,
                _ => false,
            }
        }
        (Resource::Output(rule_sel), Resource::Output(req_sel)) => match (rule_sel, req_sel) {
            (OutputSelector::Any, _) => true,
            (OutputSelector::Id { id: a }, OutputSelector::Id { id: b }) => a == b,
            (OutputSelector::Virtual { owner }, _) => {
                ctx.is_virtual_output && owner.matches(principal, ctx.resource_owner.as_ref())
            }
            _ => false,
        },
        (Resource::InteractionDomain(rule_sel), Resource::InteractionDomain(req_sel)) => {
            match (rule_sel, req_sel) {
                (DomainSelector::Any, _) => true,
                (DomainSelector::Id { id: a }, DomainSelector::Id { id: b }) => a == b,
                (DomainSelector::OwnedBy { owner }, _) => {
                    owner.matches(principal, ctx.resource_owner.as_ref())
                }
                _ => false,
            }
        }
        (Resource::Notification(rule_sel), Resource::Notification(req_sel)) => {
            match (rule_sel, req_sel) {
                (NotificationSelector::Any, _) => true,
                (NotificationSelector::Id { id: a }, NotificationSelector::Id { id: b }) => a == b,
                (NotificationSelector::OwnedBy { owner }, _) => {
                    owner.matches(principal, ctx.resource_owner.as_ref())
                }
                _ => false,
            }
        }
        (Resource::Setting { namespace: rule_ns }, Resource::Setting { namespace: req_ns }) => {
            rule_ns.matches(*req_ns)
        }
        (Resource::Device { class: rule_cls }, Resource::Device { class: req_cls }) => {
            rule_cls.matches(*req_cls)
        }
        (Resource::Session, Resource::Session) => true,
        (Resource::Audit, Resource::Audit) => true,
        (Resource::External { resource: a }, Resource::External { resource: b }) => a == b,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_deny_and_anonymous_has_zero_privileges() {
        let engine = PolicyEngine::default();
        let ctx = AuthorizationContext::active();
        assert_eq!(
            engine.authorize(
                &Principal::Anonymous,
                Action::Observe,
                &Resource::Window(WindowSelector::Any),
                &ctx,
            ),
            PolicyDecision::Deny {
                reason: DenyReason::DefaultDeny,
            }
        );
    }

    #[test]
    fn explicit_deny_overrides_permit_and_ask() {
        let agent = Principal::agent(ActorPrincipal::new("agent_1").unwrap());
        let policy = PolicySet::default()
            .permit(
                Action::DeviceControl,
                Resource::Device {
                    class: DeviceClass::Any,
                },
                GrantLifecycle::Persistent,
            )
            .deny(
                Action::DeviceControl,
                Resource::Device {
                    class: DeviceClass::HostPower,
                },
            );
        let mut engine = PolicyEngine::default();
        engine.set_policy(&agent, policy);
        let ctx = AuthorizationContext::active();

        assert_eq!(
            engine.authorize(
                &agent,
                Action::DeviceControl,
                &Resource::Device {
                    class: DeviceClass::AudioOutput,
                },
                &ctx,
            ),
            PolicyDecision::Permit {
                lifecycle: GrantLifecycle::Persistent,
            }
        );
        assert_eq!(
            engine.authorize(
                &agent,
                Action::DeviceControl,
                &Resource::Device {
                    class: DeviceClass::HostPower,
                },
                &ctx,
            ),
            PolicyDecision::Deny {
                reason: DenyReason::ExplicitDeny,
            }
        );
    }

    #[test]
    fn self_owned_predicate_eliminates_settings_self_focus_special_case() {
        let settings = Principal::component("tessera-settings").unwrap();
        let other = Principal::app("org.example.editor").unwrap();
        let policy = PolicySet::default().permit(
            Action::WindowFocus,
            Resource::Window(WindowSelector::OwnedBy {
                owner: Owner::SelfOwned,
            }),
            GrantLifecycle::Session,
        );
        let mut engine = PolicyEngine::default();
        engine.set_policy(&settings, policy);

        let own_window = AuthorizationContext::active().with_owner(settings.clone());
        let foreign_window = AuthorizationContext::active().with_owner(other);

        assert!(
            engine
                .authorize(
                    &settings,
                    Action::WindowFocus,
                    &Resource::Window(WindowSelector::Id { id: WindowId(7) }),
                    &own_window,
                )
                .is_permitted()
        );
        assert_eq!(
            engine.authorize(
                &settings,
                Action::WindowFocus,
                &Resource::Window(WindowSelector::Id { id: WindowId(8) }),
                &foreign_window,
            ),
            PolicyDecision::Deny {
                reason: DenyReason::DefaultDeny,
            }
        );
    }

    #[test]
    fn delegated_principal_attenuates_and_never_amplifies() {
        let portal = Principal::component("atrium-portal").unwrap();
        let firefox = Principal::app("org.mozilla.firefox").unwrap();
        let delegated = Principal::delegated(portal.clone(), firefox.clone()).unwrap();

        let mut engine = PolicyEngine::default();
        // Portal may stream any output on behalf of callers, with persistent broker trust.
        engine.set_policy(
            &portal,
            PolicySet::default().permit(
                Action::StreamPixels,
                Resource::Output(OutputSelector::Any),
                GrantLifecycle::Persistent,
            ),
        );
        // Firefox only has an `Ask` rule for streaming output.
        engine.set_policy(
            &firefox,
            PolicySet::default().ask(
                Action::StreamPixels,
                Resource::Output(OutputSelector::Any),
                GrantLifecycle::Session,
            ),
        );

        let ctx = AuthorizationContext::active();
        assert_eq!(
            engine.authorize(
                &delegated,
                Action::StreamPixels,
                &Resource::Output(OutputSelector::Id { id: OutputId(1) }),
                &ctx,
            ),
            PolicyDecision::Ask {
                action: Action::StreamPixels,
                resource: Resource::Output(OutputSelector::Id { id: OutputId(1) }),
            }
        );

        // If Firefox has no policy at all, Portal cannot amplify it.
        let ungranted_app = Principal::app("org.example.untrusted").unwrap();
        let delegated_untrusted = Principal::delegated(portal, ungranted_app).unwrap();
        assert_eq!(
            engine.authorize(
                &delegated_untrusted,
                Action::StreamPixels,
                &Resource::Output(OutputSelector::Id { id: OutputId(1) }),
                &ctx,
            ),
            PolicyDecision::Deny {
                reason: DenyReason::DefaultDeny,
            }
        );
    }

    #[test]
    fn locked_session_blocks_sensitive_actions_uniformly() {
        let portal = Principal::component("atrium-portal").unwrap();
        let mut engine = PolicyEngine::default();
        engine.set_policy(
            &portal,
            PolicySet::default()
                .permit(
                    Action::CapturePixels,
                    Resource::Output(OutputSelector::Any),
                    GrantLifecycle::Session,
                )
                .permit(
                    Action::Observe,
                    Resource::Setting {
                        namespace: SettingNamespace::Any,
                    },
                    GrantLifecycle::Session,
                ),
        );

        let locked_ctx = AuthorizationContext {
            locked: true,
            vt_active: true,
            ..AuthorizationContext::default()
        };
        assert_eq!(
            engine.authorize(
                &portal,
                Action::CapturePixels,
                &Resource::Output(OutputSelector::Id { id: OutputId(1) }),
                &locked_ctx,
            ),
            PolicyDecision::Deny {
                reason: DenyReason::SessionLockedOrInactive,
            }
        );
        // Settings read remains available while locked.
        assert!(
            engine
                .authorize(
                    &portal,
                    Action::Observe,
                    &Resource::Setting {
                        namespace: SettingNamespace::Preferences,
                    },
                    &locked_ctx,
                )
                .is_permitted()
        );
    }
}
