//! The schema for the tessera IPC.
//!
//! One major version ([`PROTOCOL_VERSION`]); a client offering a NEWER
//! major version is refused at the handshake, while an older client is
//! answered at its own version (the server speaks the minimum of the two).
//! Messages are internally
//! tagged (`{"type": "..."}`) so the wire is self-describing and new
//! variants add without renaming existing fields. See
//! [ADR-0027](../../docs/adr/0027-ipc-and-introspection.md).

use std::path::PathBuf;

pub use tessera_authority::authority::{
    Action, ActionDisposition, ActorActionIntent, ActorActionKey, ActorActionReceipt,
    ActorActionRefusal, ActorCapability, ActorChangeFact, ActorCoordinateSpace, ActorInputAction,
    ActorResource, ActorWaitOutcome, ActorWaitPredicate, AppIdentity, AuthorizationContext,
    AuthorizationDecision, CaptureImageMapping, ComponentId, DenyReason, DeviceClass,
    DirectedSceneSnapshot, DomainSelector, GrantLifecycle, InteractionDomainObservation,
    NotificationSelector, ObservationSnapshot, ObservationToken, ObservedSurfaceRecord,
    ObservedWindow, OutputSelector, Owner, PolicyDecision, PolicyEffect, PolicyEngine, PolicyRule,
    PolicySet, Principal, PromptKind, ResolvedActorAction, Resource, ResourceGrant,
    ResourceGrantId, SettingNamespace, WindowSelector, WindowStateKind, WorkspaceSelector,
};
use tessera_authority::interaction_domain::InteractionDomainBundle;
use tessera_authority::interaction_domain::InteractionDomainId;
use tessera_authority::interaction_domain::InteractionDomainMutation;
use tessera_authority::interaction_domain::InteractionDomainRevocation;
use tessera_authority::interaction_domain::InteractionDomainSnapshot;
use tessera_authority::interaction_domain::InteractionDomainTransactionReceipt;
use tessera_authority::interaction_domain::InteractionDomainWindowPlacement;
use tessera_authority::interaction_domain::SeatCapabilities;
use tessera_authority::interaction_domain::VirtualOutput;
use tessera_desktop::notify::Notification;
pub use tessera_desktop::output::{OutputKind, OutputRole, VirtualOutputSpec};
pub use tessera_desktop::settings::SettingsAction;
pub use tessera_desktop::settings::SettingsReceipt;
pub use tessera_desktop::settings::SettingsSnapshot;
pub use tessera_desktop::system::SystemAction;
pub use tessera_desktop::system::SystemStatus;
use tessera_desktop::window::SpaceUse;
use tessera_desktop::window::Window;
use tessera_desktop::window::WindowId;
use tessera_desktop::workspace::LaunchPlacement;
use tessera_desktop::workspace::Switch;
use tessera_desktop::workspace::WorkspaceId;
use tessera_desktop::workspace::WorkspaceSnapshot;
use tessera_primitives::Point;
use tessera_primitives::Rect;
use tessera_primitives::input::SyntheticInputAction;

use crate::journal::{JournalEntry, JournalSnapshot};

/// The protocol major version this build speaks. A client offering a newer
/// major version is refused at the [`Request::Hello`] handshake; an older
/// client is answered at its own version. Version 34 adds physical output roles
/// (`OutputInfo::role`, `DisplaySettings::role`) and the extend-or-mirror
/// topology (ADR-0243). Version 33 adds the audio **capture**
/// half (`SystemAction::SetAudioInput`, `SetMicrophoneVolume`,
/// `ToggleMicrophoneMute`) and the `SystemStatus` capture readings (ADR-0216).
///
/// Version 33 is not vanity. The `SystemStatus` half is additive in both
/// directions — a peer that predates it deserializes the same snapshot without
/// the keys — but a new **variant of a tagged `SystemAction` enum** is not: a
/// server built before it cannot decode the request at all, and the failure
/// surfaces as a transport deserialization error rather than a refusal. Bumping
/// the version is what turns that into an honest handshake rejection against a
/// client that believes it may use the new verbs. Version 32 adds session-scoped
/// virtual extend outputs (`CreateVirtualOutput`, `ResizeVirtualOutput`,
/// `DestroyVirtualOutput`), in-place stream geometry renegotiation
/// (`StreamOutputRenegotiate`), output-bounded remote input
/// (`Command::InjectOutputInput`), and `OutputInfo::kind` (ADR-0186).
/// Version 31 renames the settings
/// snapshot's `touchpad` field to `input` and replaces the `SetTouchpad`
/// action with `SetInput`, carrying the complete keyboard, mouse, and
/// touchpad profile (repeat rate/delay, mouse pointer and scroll speed,
/// touchpad scroll speed) in one transaction. Version 30 adds
/// compositor-managed
/// fullscreen (`Command::SetFullscreen` and its `TransactOp` mirror): the
/// same output-covering state a client's own
/// `xdg_toplevel.set_fullscreen` request produces, driven from chrome, key
/// bindings, or the IPC. Version 29 makes output frame
/// streams output-addressed and renegotiable (ADR-0126):
/// `EnumerateOutputs` reports each connector's physical rectangle in
/// desktop coordinates, `StreamTarget::Output` accepts an optional
/// connector selector, `StreamOutputStart` accepts an optional cursor
/// mode, window targets may opt into the dmabuf transport, and the new
/// [`Event::StreamGeometryChanged`] freezes a stream whose target geometry
/// changed instead of ending it. Stream pacing is now damage-driven with a
/// one-second liveness tick in place of the forced max-fps cadence, and
/// the `max_fps` clamp rises from 60 to 240. Version 28 adds the agent
/// primitive families (ADR-0125): `Observe` (one multi-class
/// snapshot with the journal cursor, in a single round trip),
/// `GetConnectionState` (the connection's own grant with a re-resolved
/// scope), `Transact` (an authorized, ordered
/// op batch with journal-cursor and Interaction Domain revision preconditions
/// and an authoritative per-op receipt), and scope-filtered `Subscribe`/
/// `SubscribeJournal` lanes for principal-bound agent connections. Version 27 adds workspace-directed
/// application launching (`LaunchApp` with an optional `LaunchPlacement` that
/// never switches the user's view) and the additive `reveal` flag on `Focus`
/// (ADR-0118). Version 26 adds per-window content
/// capture (`CaptureWindow` → `WindowCapture`): one authorized window's real
/// pixels, offscreen-rendered wherever the window lives. Version 25 adds the zero-copy
/// dmabuf slot streaming protocol (slot descriptors on
/// `StreamOutputStarted`, slot-referenced frames, `StreamBufferRelease`)
/// and the handshake downgrade. Version 24 binds
/// accessibility windows to kernel-authenticated Wayland process ids before
/// accepting AT-SPI trees. Version 23 adds
/// explicit Actor sessions, exact resource-grant handles, and the bounded
/// accessibility tree/action adapter protocol. Version 22 renamed the
/// compositor authority boundary from Realm to Interaction Domain and moved
/// observation-bound action contracts into the transport-neutral authority
/// kernel. Version 21 made
/// Interaction Domain input observation-bound and synchronous: window observations and
/// captures issue short-lived, connection-bound tokens consumed by
/// `ActInInteractionDomain`, which returns an authoritative main-loop receipt. Version 20
/// removes compositor filesystem selection (`PickFile`, `FilePicked`, and
/// their scope/types); FileChooser is now a portal-owned process boundary.
/// Version 19 binds
/// Agent Interaction Domains to authenticated subjects, reauthorizes live agent ceilings,
/// and separates owner, Interaction Domain, and Agent administration scopes. Version 18 adds
/// agent identity pairing (`Hello.agent`) and runtime-grantable `ask`
/// operations on scopes (ADR-0088). Version 17 adds
/// wallpaper mutation (`SetWallpaper` → `WallpaperSet`). Version 16 adds
/// user-consent yes/no confirmation (`PickConfirm` → `ConfirmPicked`).
/// Version 15 adds
/// user-consent secret prompting (`PromptSecret` → `SecretPrompted`).
/// Version 14 adds
/// user-consent application picking (`PickApp` → `AppPicked`). Version 13
/// adds user-consent file picking (`PickFile` → `FilePicked`). Version 12 adds
/// the staged idle-policy snapshot and transaction. Version 11 makes live
/// system-control replies authoritative main-loop receipts. Version 10 adds
/// the complete effective desktop-preferences snapshot and transaction.
/// Version 9 adds compositor maximize/restore commands. Version 8 adds explicit
/// output-space-use transition events. Version 7 adds
/// live system-status queries and immediate system-control commands. Version
/// 6 adds user-consent interactive picking (`PickTarget` → `Picked`, ADR-0054)
/// and the window target on `StreamOutputStart`. Version 5 adds continuous
/// physical-output frame streaming (`StreamOutputStart`,
/// `Event::StreamFrame`, `Event::StreamEnded`, `StreamOutputStop`,
/// ADR-0052). Version 4 adds revisioned desktop-settings snapshots,
/// subscriptions, and confirmed settings transactions.
/// Version 35 (ADR-0260) upgrades the mutation journal into a unified
/// in-memory observability event bus with `EventTopic`, `ts_wall_ms`,
/// `correlation_id`, topic-filtered `GetJournal`/`SubscribeJournal`, and
/// `PublishEvent`/`EventPublished` for `JournalMutation::External`.
/// Version 36 (ADR-0272, ADR-0271, ADR-0276) adds per-output VRR capability
/// and runtime engaged state (`OutputInfo::vrr`, `DisplaySettings::vrr`,
/// `DisplayStatus::vrr_modes`), `Request::SimulateUserActivity` /
/// `Response::UserActivitySimulated` for forwarding ScreenSaver activity
/// resets through the `tessera-idle` scope, and per-output scanout GPU
/// ownership (`OutputInfo::scanout_device`, `dev_id`/`foreign`) for multi-GPU
/// introspection.
/// Version 37 (ADR-0297) adds `Event::NotificationsChanged`, delivered only to
/// subscriptions that negotiated version 37 or later, and the built-in
/// `tessera-shell` scope of the supervised shell process.
/// Version 38 (ADR-0299, ADR-0300, ADR-0301, RFC-0001) cuts over the native
/// computer-use Actor contract: pre-reserved action IDs, compositor lifetime
/// identifiers, opaque view cursors, capture-pixel scene-bound input, typed
/// action refusals, `Request::LookupActorAction`,
/// `Request::WaitForInteractionDomainChange`, and domain-seat `CommitText`.
/// Version 39 (ADR-0308) adds independent hot zone bindings to Settings.
/// Version 40 binds receipt lookup to a compositor lifetime and requires
/// paired transfers to commit the exact reviewed revision and member set.
/// Version 41 adds private workspace coordinates and the window_opened wait predicate.
/// Version 42 adds ephemeral desktop control for a paired connection.
/// Version 43 adds own-domain discovery and state-only workspace transactions.
/// Version 44 adds scoped sound preferences.
/// Version 45 adds offscreen workspace streaming (`StreamTarget::Workspace`)
/// and three-tier interactive picking (`PickKind::Workspace`, `PickResult::Workspace`).
/// Version 46 (ADR-0328) adds explicit persistence opt-in (`remember_label` and
/// `ConfirmPickResult::ConfirmedAndRemember`) to `Request::PickConfirm`.
/// Version 47 (ADR-0329) adds the flight recorder.
/// Version 48 (ADR-0330) adds receiver-aware video settings.
/// Version 49 adds in-place pacing of an owned capture stream.
/// Version 50 replaces fixed power modes and flat idle settings with profiles.
/// Version 51 (ADR-0340) adds the Unified Desktop Entry and Context Contract
/// (`Request::ListEntries`, `Request::GetDesktopContext`, `Request::InvokeEntry`
/// and their matching replies).
pub const PROTOCOL_VERSION: u32 = 51;
pub const UNIFIED_ENTRY_VERSION: u32 = 51;
pub const POWER_PROFILES_VERSION: u32 = 50;
pub const CAST_VIDEO_SETTINGS_VERSION: u32 = 48;
pub const WORKSPACE_STREAM_VERSION: u32 = 45;
pub const SOUND_SETTINGS_VERSION: u32 = 44;
pub const WORKSPACE_AUTHORITY_VERSION: u32 = 43;
pub const DESKTOP_CONTROL_VERSION: u32 = 42;
pub const WORKSPACE_INPUT_MIN_PROTOCOL_VERSION: u32 = 41;
/// Minimum negotiated protocol revision required for the v40 computer-use
/// Actor operations (`ObserveInteractionDomain`, `CaptureInteractionDomain`,
/// `ActInInteractionDomain`, `LookupActorAction`,
/// `WaitForInteractionDomainChange`, RFC-0001).
pub const COMPUTER_USE_MIN_PROTOCOL_VERSION: u32 = 40;
/// Built-in owner-only scope used by native `tessera` commands for Interaction Domain
/// recovery and administration. The Unix socket remains user-private; naming
/// this scope opts the connection into the high-risk Interaction Domain operation allowlist
/// and its time-bounded lease.
pub const LOCAL_INTERACTION_DOMAIN_ADMIN_SCOPE: &str = "tessera-interaction-domain-admin";
/// Built-in owner-only scope dedicated to agent identity and grant
/// administration. Keeping this separate from ordinary query/control
/// connections prevents ambient local clients from enumerating credentials'
/// metadata or changing capability ceilings.
pub const LOCAL_AGENT_ADMIN_SCOPE: &str = "tessera-agent-admin";
/// Built-in scope for explicitly trusted owner tools such as native `tessera`
/// domain commands. Anonymous connections hold no observation or command
/// capability (fail-closed, ADR-0304); naming this scope opts a local owner
/// tool into the observation, desktop and session capability surface
/// ([`crate::Scope::owner_admin`]).
pub const LOCAL_OWNER_ADMIN_SCOPE: &str = "tessera-owner-admin";
/// Built-in owner-only scope used by the xdg-desktop-portal backend
/// (`xdg-desktop-portal-atrium`, ADR-0095). It resolves to an explicit
/// allowlist covering
/// capture and streaming, idle inhibition, user-consent pickers and prompts,
/// notifications, and wallpaper changes — and nothing else. Like the Interaction Domain
/// administration
/// scope it does not weaken the socket's owner-only `0600` boundary; it opts
/// the connection into an explicit high-risk operation allowlist and its
/// time-bounded lease.
pub const LOCAL_PORTAL_SCOPE: &str = "atrium-portal";
/// Built-in scope for the Settings application (`tessera-settings`). Its
/// session capability and lease authorize revisioned settings transactions
/// (`Request::Settings`), which carry their own validation and audit, plus
/// one command: `Focus` targeting a window whose app id is Settings, so a
/// later invocation can raise the running window. Every other command is
/// refused by name.
pub const LOCAL_SETTINGS_SCOPE: &str = "tessera-settings";
/// Built-in scope for the idle daemon (`tessera-idle`, ADR-0271). Its only
/// operation is [`ActorCapability::IdleInhibit`]: the daemon forwards the
/// session-bus `org.freedesktop.ScreenSaver` inhibitors it serves into one
/// connection-scoped compositor inhibitor. The compositor process itself
/// stays D-Bus-free (ADR-0207).
pub const LOCAL_IDLE_SCOPE: &str = "tessera-idle";
/// Built-in scope for the supervised desktop shell (`tessera-shell`,
/// ADR-0297): the window, workspace, launch, notification and system
/// operations its components emit, plus revisioned settings transactions.
/// Session commands are closed by name.
pub const LOCAL_SHELL_SCOPE: &str = "tessera-shell";
/// Built-in IPC scope for Nora, the first-party out-of-process AI desktop
/// steward (ADR-0341). Bound to the `tessera-nora` executable by kernel peer
/// identity (ADR-0128).
pub const LOCAL_NORA_SCOPE: &str = "tessera-nora";

/// The capability classes a client may hold (ADR-0027).
///
/// `query` is always granted (read state + subscribe); `control`, `input`,
/// and `session` require the server's policy to allow them. Serialized as an
/// object so tool authors read it without decoding a bitmask. New fields use
/// serde defaults so a version-2 peer that predates them negotiates them off.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ConnectionCapabilities {
    /// Read state and subscribe to events. Always granted.
    pub query: bool,
    /// Mutate windows, workspaces, and input focus.
    pub control: bool,
    /// Inject bounded, target-local input actions. Named scope required.
    #[serde(default)]
    pub input: bool,
    /// Session-level actions: quit, reload config, change outputs.
    pub session: bool,
    /// Create, configure, transfer, pause, and revoke Interaction Domain authority.
    #[serde(default)]
    pub interaction_domain: bool,
}

impl ConnectionCapabilities {
    /// Query only.
    pub const QUERY: Self = Self {
        query: true,
        control: false,
        input: false,
        session: false,
        interaction_domain: false,
    };

    /// Intersection of two capability sets. Used to fold the client's request
    /// against the server's policy.
    pub fn intersect(self, other: Self) -> Self {
        Self {
            query: self.query && other.query,
            control: self.control && other.control,
            input: self.input && other.input,
            session: self.session && other.session,
            interaction_domain: self.interaction_domain && other.interaction_domain,
        }
    }

    /// Force `query` on, per the ADR's "always allowed" rule.
    pub fn with_query_always(self) -> Self {
        Self {
            query: true,
            ..self
        }
    }

    pub fn privileged(self) -> bool {
        self.control || self.input || self.session || self.interaction_domain
    }
}

/// Requested duration for the connection's privileged capability lease.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LeaseRequest {
    pub ttl_ms: u64,
}

impl Default for LeaseRequest {
    fn default() -> Self {
        Self { ttl_ms: 900_000 }
    }
}

/// Server-issued, connection-bound lease. The id is audit metadata; clients
/// do not echo it on each request, so it cannot be replayed on another
/// connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LeaseGrant {
    pub id: u64,
    pub ttl_ms: u64,
    pub renewable: bool,
}

/// IPC command-policy adapter for the transport-neutral [`Scope`].
/// Resource axes and capability decisions live in `tessera-security::authority`; only
/// knowledge of this protocol's concrete command vocabulary remains here.
pub trait CommandScopePolicy {
    fn permits_interaction_domain_action(&self, action: &InteractionDomainAction) -> bool;
    fn permits_interaction_domain_action_resources(&self, action: &InteractionDomainAction)
    -> bool;
    fn permits(&self, command: &Command) -> bool;
    fn permits_resources(&self, command: &Command) -> bool;
    fn decide_command(&self, command: &Command) -> AuthorizationDecision;
    fn decide_interaction_domain_action(
        &self,
        action: &InteractionDomainAction,
    ) -> AuthorizationDecision;
}

pub use tessera_authority::authority::ActorScope as Scope;

impl CommandScopePolicy for Scope {
    fn permits_interaction_domain_action(&self, action: &InteractionDomainAction) -> bool {
        self.ops
            .as_ref()
            .is_some_and(|ops| action.accepted_capabilities().any(|op| ops.contains(&op)))
            && self.permits_interaction_domain_action_resources(action)
    }

    /// The resource-allowlist half of [`Self::permits_interaction_domain_action`],
    /// separated so the ask path enforces Interaction Domain and window allowlists
    /// independently of the operation lists (ADR-0088). This is also the
    /// check applied once a runtime grant has authorized the operation
    /// itself.
    fn permits_interaction_domain_action_resources(
        &self,
        action: &InteractionDomainAction,
    ) -> bool {
        match action {
            InteractionDomainAction::Create { .. } => true,
            InteractionDomainAction::Transact { mutations, .. } => {
                mutations.iter().all(|mutation| {
                    let interaction_domain = match mutation {
                        InteractionDomainMutation::TransferWindow { target, .. } => *target,
                        InteractionDomainMutation::SetObserver {
                            interaction_domain, ..
                        }
                        | InteractionDomainMutation::ConfigureOutput {
                            interaction_domain, ..
                        }
                        | InteractionDomainMutation::SetState {
                            interaction_domain, ..
                        } => *interaction_domain,
                    };
                    self.permits_interaction_domain(interaction_domain)
                        && match mutation {
                            InteractionDomainMutation::TransferWindow {
                                window,
                                expected_members,
                                ..
                            } => {
                                self.permits_window(*window)
                                    && expected_members.as_ref().is_none_or(|members| {
                                        members.iter().all(|member| self.permits_window(*member))
                                    })
                            }
                            _ => true,
                        }
                })
            }
            InteractionDomainAction::Revoke {
                interaction_domain,
                fallback,
                ..
            } => {
                self.permits_interaction_domain(*interaction_domain)
                    && self.permits_interaction_domain(*fallback)
            }
        }
    }

    /// Whether this scope permits the given command. Strictly fail-closed:
    /// every command — including session commands (`Quit`) and device controls —
    /// must be explicitly pregranted in `ops` and pass resource allowlists.
    fn permits(&self, cmd: &Command) -> bool {
        let op = cmd.op_class();
        let op_ok = self.pregrants(op)
            || matches!(
                cmd,
                Command::InjectOutputInput { connector, .. }
                    if (tessera_desktop::output::valid_virtual_connector_name(connector)
                        || connector == "nested")
                        && (self.pregrants(ActorCapability::ManageVirtualOutput)
                            || self.pregrants(ActorCapability::PersistVirtualOutput))
            );
        op_ok && self.permits_resources(cmd)
    }

    /// The resource-allowlist half of [`Self::permits`], separated so the
    /// ask path enforces window/workspace/Interaction Domain allowlists independently of
    /// the operation lists (ADR-0088). This is also the check applied once
    /// a runtime grant has authorized the operation itself.
    fn permits_resources(&self, cmd: &Command) -> bool {
        match cmd {
            Command::Focus { id, .. }
            | Command::Minimize { id }
            | Command::SetMaximized { id, .. }
            | Command::SetFullscreen { id, .. }
            | Command::SetAlwaysOnTop { id, .. }
            | Command::Close { id }
            | Command::Move { id }
            | Command::SetWindowGeometry { id, .. }
            | Command::InjectInput { id, .. } => self.permits_window(*id),
            Command::LaunchInInteractionDomain {
                interaction_domain, ..
            } => self.permits_interaction_domain(*interaction_domain),
            Command::MoveToWorkspace { window, workspace } => {
                self.permits_window(*window) && self.permits_workspace(*workspace)
            }
            Command::SwitchWorkspaceTo { id } => self.permits_workspace(*id),
            Command::LaunchApp {
                placement: Some(LaunchPlacement::Workspace { id }),
                ..
            } => self.permits_workspace(*id),
            Command::LaunchApp { .. } => true,
            _ => true,
        }
    }

    /// Three-way command decision: a pre-granted command wins; a command named
    /// in `ask_ops` whose resource allowlists pass is requestable through an
    /// interactive grant; anything else is refused (fail-closed).
    fn decide_command(&self, cmd: &Command) -> AuthorizationDecision {
        if self.permits(cmd) {
            return AuthorizationDecision::Permit;
        }
        if self.asks(cmd.op_class()) && self.permits_resources(cmd) {
            AuthorizationDecision::Ask(cmd.op_class())
        } else {
            AuthorizationDecision::Deny
        }
    }

    /// Three-way Interaction Domain-action decision, mirroring [`Self::decide_command`].
    fn decide_interaction_domain_action(
        &self,
        action: &InteractionDomainAction,
    ) -> AuthorizationDecision {
        if self.permits_interaction_domain_action(action) {
            return AuthorizationDecision::Permit;
        }
        if let Some(op) = action.accepted_capabilities().find(|op| self.asks(*op))
            && self.permits_interaction_domain_action_resources(action)
        {
            AuthorizationDecision::Ask(op)
        } else {
            AuthorizationDecision::Deny
        }
    }
}

/// Synchronous Interaction Domain lifecycle operation. Unlike ordinary compositor
/// commands, the response confirms commit and carries its authoritative
/// receipt.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type")]
pub enum InteractionDomainAction {
    Create {
        label: String,
        capabilities: SeatCapabilities,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<VirtualOutput>,
    },
    Transact {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_revision: Option<u64>,
        mutations: Vec<InteractionDomainMutation>,
    },
    Revoke {
        interaction_domain: InteractionDomainId,
        fallback: InteractionDomainId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_revision: Option<u64>,
    },
}

impl InteractionDomainAction {
    /// Validate the paired caller's handoff preconditions before requesting a grant.
    /// The authority model compares both against live state again at commit.
    pub fn validate_agent_transfer(&self, version: u32) -> Result<(), &'static str> {
        if let Self::Transact {
            expected_revision,
            mutations,
        } = self
        {
            for mutation in mutations {
                if let InteractionDomainMutation::TransferWindow {
                    window,
                    expected_members,
                    ..
                } = mutation
                {
                    if version < COMPUTER_USE_MIN_PROTOCOL_VERSION {
                        return Err("unsupported computer-use contract for agent transfer");
                    }
                    if expected_revision.is_none()
                        || !expected_members
                            .as_ref()
                            .is_some_and(|members| members.len() <= 256 && members.contains(window))
                    {
                        return Err(
                            "agent transfer requires the reviewed authority revision and group members",
                        );
                    }
                }
            }
        }
        Ok(())
    }

    /// Prefer the narrow grant. Existing transaction administrators retain
    /// state changes, but a state grant never covers a mixed transaction.
    fn accepted_capabilities(&self) -> impl Iterator<Item = ActorCapability> {
        let state_only = matches!(self, Self::Transact { mutations, .. }
            if !mutations.is_empty() && mutations.iter().all(|m| matches!(m, InteractionDomainMutation::SetState { .. })));
        state_only
            .then_some(ActorCapability::SetInteractionDomainState)
            .into_iter()
            .chain(std::iter::once(self.op_class()))
    }

    pub fn op_class(&self) -> ActorCapability {
        match self {
            Self::Create { .. } => ActorCapability::CreateInteractionDomain,
            Self::Transact { .. } => ActorCapability::TransactInteractionDomain,
            Self::Revoke { .. } => ActorCapability::RevokeInteractionDomain,
        }
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        match self {
            Self::Create {
                label,
                capabilities,
                output,
            } => {
                if label.trim().is_empty() || label.len() > 128 {
                    return Err("interaction_domain label length is out of range");
                }
                if !capabilities.pointer && !capabilities.keyboard && !capabilities.touch {
                    return Err("interaction_domain must expose at least one input capability");
                }
                if output.is_some_and(|output| !output.validate()) {
                    return Err("virtual output parameters are invalid");
                }
                Ok(())
            }
            Self::Transact { mutations, .. } if mutations.is_empty() || mutations.len() > 64 => {
                Err("interaction_domain transaction size is out of range")
            }
            Self::Transact { mutations, .. } => {
                if mutations.iter().any(|mutation| {
                    matches!(
                        mutation,
                        InteractionDomainMutation::SetState {
                            state:
                                tessera_authority::interaction_domain::InteractionDomainState::Revoked,
                            ..
                        }
                    )
                }) {
                    return Err("revocation is a separate lifecycle operation");
                }
                Ok(())
            }
            Self::Revoke {
                interaction_domain,
                fallback,
                ..
            } if interaction_domain == fallback => {
                Err("interaction_domain and fallback must differ")
            }
            Self::Revoke { .. } => Ok(()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type")]
pub enum InteractionDomainActionResult {
    Created {
        bundle: InteractionDomainBundle,
    },
    TransactionCommitted {
        receipt: InteractionDomainTransactionReceipt,
    },
    Revoked {
        receipt: InteractionDomainRevocation,
    },
}

/// A mutation the compositor applies on its main loop. Mirrors the operations
/// the chrome and the key bindings already perform. Serialized as a tagged
/// table so new commands add without renaming existing ones.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type")]
pub enum Command {
    /// Focus (activate) a toplevel by id. `control`.
    /// `reveal` (additive since protocol 27, defaults to `true` for older
    /// peers): when `false` the compositor must not switch the view to the
    /// window's workspace; a hidden window is only raised within its own
    /// workspace and never steals the physical seat's keyboard focus.
    Focus {
        id: WindowId,
        #[serde(default = "default_reveal")]
        reveal: bool,
    },
    /// Minimize a toplevel by id while keeping it mapped. `control`.
    Minimize { id: WindowId },
    /// Set or clear compositor-managed maximization for a toplevel. `control`.
    SetMaximized { id: WindowId, maximized: bool },
    /// Set or clear compositor-managed fullscreen for a toplevel (protocol
    /// 30). Mirrors the client's `xdg_toplevel.set_fullscreen` request from
    /// the compositor side, so chrome, key bindings, and remote clients can
    /// put any window into the output-covering fullscreen state. `control`.
    SetFullscreen { id: WindowId, fullscreen: bool },
    /// Set or clear the compositor-internal always-on-top flag for a
    /// toplevel. `control`.
    SetAlwaysOnTop { id: WindowId, on_top: bool },
    /// Close a toplevel by id. `control`.
    Close { id: WindowId },
    /// Begin an interactive move of a toplevel by id. `control`.
    Move { id: WindowId },
    /// Set a floating toplevel's geometry in compositor logical coordinates.
    /// The server validates and clamps the requested size to client hints.
    /// `control`.
    SetWindowGeometry { id: WindowId, rect: Rect },
    /// Deliver self-contained input actions in target-window-local logical
    /// coordinates. Requires the separate `input` capability and a named
    /// scope that grants both this operation and the target window.
    InjectInput {
        id: WindowId,
        actions: Vec<SyntheticInputAction>,
    },
    /// Deliver self-contained input actions in output-local logical
    /// coordinates (`0..logical_w × 0..logical_h` of `connector`, ADR-0186).
    /// Requires the `input` capability and an explicit `InjectInput` or
    /// `ManageVirtualOutput` scope operation. Refused when `connector` is
    /// unknown, any coordinate falls outside the output's logical extent, or
    /// the session is locked (`[INV-ARCH-78]`).
    InjectOutputInput {
        connector: String,
        actions: Vec<SyntheticInputAction>,
    },
    /// Launch a desktop entry through a private mount-scoped Wayland portal
    /// and Linux namespace sandbox.
    LaunchInInteractionDomain {
        interaction_domain: InteractionDomainId,
        desktop_id: String,
        /// Place sandbox mirrors on the domain's own background workspace (v41).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        background_workspace: bool,
    },
    /// Launch a desktop entry on the desktop (no Interaction Domain sandbox),
    /// optionally directing its first toplevel to a workspace at map time.
    /// A placement never switches the user's current view; the window opens
    /// on the target workspace even while it is hidden. `control`.
    LaunchApp {
        desktop_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        placement: Option<LaunchPlacement>,
    },
    /// Cycle keyboard focus. `forward = true` for next, `false` for previous. `control`.
    Cycle { forward: bool },
    /// Switch to an adjacent workspace on the focused output. `control`.
    SwitchWorkspace { dir: Switch },
    /// Switch directly to a workspace by id (ADR-0025). `control`.
    SwitchWorkspaceTo { id: WorkspaceId },
    /// Move a toplevel to a workspace (ADR-0025). `control`.
    MoveToWorkspace {
        window: WindowId,
        workspace: WorkspaceId,
    },
    /// Apply one immediate live-system control. `control`.
    System { action: SystemAction },
    /// Post a notification (M9, delivered over the IPC). `control`.
    /// `external_id` carries the sender's own notification id (the
    /// Notification portal's per-application id) so a later withdrawal can
    /// be matched; additive since protocol 14, defaulted for older peers.
    Notify {
        summary: String,
        body: String,
        app_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        external_id: Option<String>,
    },
    /// Dismiss a notification by id before its TTL elapses. `control`.
    DismissNotification { id: u64 },
    /// Toggle the window/workspace vista (M9). `control`.
    ToggleVista,
    /// Quit the compositor. `session`.
    Quit,
}

/// Serde default for [`Command::Focus::reveal`]: peers predating protocol 27
/// expect the historical focus-and-reveal behavior.
fn default_reveal() -> bool {
    true
}

impl Command {
    /// The capability a client must hold to issue this command.
    pub fn required_cap(&self) -> ConnectionCapabilities {
        match self {
            Command::Quit => ConnectionCapabilities {
                query: false,
                control: false,
                input: false,
                session: true,
                interaction_domain: false,
            },
            Command::InjectInput { .. } | Command::InjectOutputInput { .. } => {
                ConnectionCapabilities {
                    query: false,
                    control: false,
                    input: true,
                    session: false,
                    interaction_domain: false,
                }
            }
            Command::LaunchInInteractionDomain { .. } => ConnectionCapabilities {
                query: false,
                control: false,
                input: false,
                session: false,
                interaction_domain: true,
            },
            _ => ConnectionCapabilities {
                query: false,
                control: true,
                input: false,
                session: false,
                interaction_domain: false,
            },
        }
    }

    /// Validate transport-level bounds before a command reaches the main
    /// loop. Resource state (window existence, visibility, and local pointer
    /// bounds) remains the compositor's responsibility at apply time.
    pub fn validate(&self) -> Result<(), &'static str> {
        const MAX_GEOMETRY_EXTENT: i32 = 32_768;
        const MAX_INPUT_ACTIONS: usize = 64;
        const MAX_SCROLL_DELTA: f32 = 1_000.0;
        match self {
            Command::Notify {
                summary,
                body,
                app_id,
                external_id,
            } if summary.trim().is_empty()
                || summary.len() > 1_024
                || body.len() > 16_384
                || app_id.as_ref().is_some_and(|value| value.len() > 512)
                || external_id.as_ref().is_some_and(|value| value.len() > 512)
                || summary.contains('\0')
                || body.contains('\0')
                || app_id.as_ref().is_some_and(|value| value.contains('\0'))
                || external_id
                    .as_ref()
                    .is_some_and(|value| value.contains('\0')) =>
            {
                Err("notification fields are empty, oversized, or contain NUL")
            }
            Command::SetWindowGeometry { rect, .. }
                if !(1..=MAX_GEOMETRY_EXTENT).contains(&rect.size.w)
                    || !(1..=MAX_GEOMETRY_EXTENT).contains(&rect.size.h)
                    || rect.origin.x.checked_add(rect.size.w).is_none()
                    || rect.origin.y.checked_add(rect.size.h).is_none() =>
            {
                Err("geometry size is out of range")
            }
            Command::InjectOutputInput { connector, .. }
                if connector.trim().is_empty()
                    || connector.len() > 64
                    || connector.chars().any(char::is_control) =>
            {
                Err("output connector is empty, oversized, or malformed")
            }
            Command::InjectInput { actions, .. } | Command::InjectOutputInput { actions, .. }
                if actions.is_empty() || actions.len() > MAX_INPUT_ACTIONS =>
            {
                Err("input action count is out of range")
            }
            Command::InjectInput { actions, .. } | Command::InjectOutputInput { actions, .. } => {
                for action in actions {
                    match *action {
                        SyntheticInputAction::Click { button, .. }
                            if !(0x110..=0x117).contains(&button) =>
                        {
                            return Err("input button code is out of range");
                        }
                        SyntheticInputAction::Scroll { dx, dy, .. }
                            if !dx.is_finite()
                                || !dy.is_finite()
                                || dx.abs() > MAX_SCROLL_DELTA
                                || dy.abs() > MAX_SCROLL_DELTA =>
                        {
                            return Err("input scroll delta is out of range");
                        }
                        SyntheticInputAction::KeyPress { code } if code > 0x2ff => {
                            return Err("input key code is out of range");
                        }
                        _ => {}
                    }
                }
                Ok(())
            }
            Command::LaunchInInteractionDomain { desktop_id, .. }
            | Command::LaunchApp { desktop_id, .. }
                if desktop_id.trim().is_empty()
                    || desktop_id.len() > 512
                    || desktop_id
                        .chars()
                        .any(|character| matches!(character, '\0' | '/' | '\\'))
                    || desktop_id == "."
                    || desktop_id == ".." =>
            {
                Err("desktop id is empty, oversized, or malformed")
            }
            Command::LaunchApp {
                placement: Some(LaunchPlacement::FreshWorkspace { label: Some(label) }),
                ..
            } if label.trim().is_empty() || label.len() > 128 || label.contains('\0') => {
                Err("workspace label is empty, oversized, or contains NUL")
            }
            Command::System { action } => action.validate(),
            _ => Ok(()),
        }
    }

    /// The atomic, orthogonal [`ActorCapability`] this command requires.
    pub fn op_class(&self) -> ActorCapability {
        match self {
            Command::Focus { .. } => ActorCapability::Focus,
            Command::Minimize { .. } => ActorCapability::Minimize,
            Command::SetMaximized { .. } => ActorCapability::SetWindowMaximized,
            Command::SetFullscreen { .. } => ActorCapability::SetWindowFullscreen,
            Command::SetAlwaysOnTop { .. } => ActorCapability::SetWindowAlwaysOnTop,
            Command::Close { .. } => ActorCapability::Close,
            Command::Move { .. } => ActorCapability::Move,
            Command::SetWindowGeometry { .. } => ActorCapability::SetWindowGeometry,
            Command::InjectInput { .. } | Command::InjectOutputInput { .. } => {
                ActorCapability::InjectInput
            }
            Command::LaunchInInteractionDomain { .. } => ActorCapability::LaunchInInteractionDomain,
            Command::LaunchApp { .. } => ActorCapability::LaunchApp,
            Command::Cycle { .. } => ActorCapability::Cycle,
            Command::SwitchWorkspace { .. } | Command::SwitchWorkspaceTo { .. } => {
                ActorCapability::SwitchWorkspace
            }
            Command::MoveToWorkspace { .. } => ActorCapability::MoveToWorkspace,
            Command::System { action } => system_action_capability(action),
            Command::Notify { .. } => ActorCapability::Notify,
            Command::DismissNotification { .. } => ActorCapability::DismissNotification,
            Command::ToggleVista => ActorCapability::ToggleVista,
            Command::Quit => ActorCapability::QuitSession,
        }
    }
}

/// Map a live [`SystemAction`] onto its exact orthogonal [`ActorCapability`].
pub fn system_action_capability(action: &SystemAction) -> ActorCapability {
    match action {
        SystemAction::ToggleMute
        | SystemAction::StepVolume { .. }
        | SystemAction::SetVolume { .. }
        | SystemAction::SetAudioOutput { .. }
        | SystemAction::SetAudioProfile { .. } => ActorCapability::ControlAudioOutput,
        SystemAction::SetAudioInput { .. }
        | SystemAction::SetMicrophoneVolume { .. }
        | SystemAction::ToggleMicrophoneMute => ActorCapability::ControlAudioInput,
        SystemAction::SetBrightness { .. } | SystemAction::SetOutputPower { .. } => {
            ActorCapability::ControlBacklight
        }
        SystemAction::SetKeyboardBrightness { .. } | SystemAction::StepKeyboardBrightness => {
            ActorCapability::ControlKeyboardBacklight
        }
        SystemAction::SetWifi { .. }
        | SystemAction::ScanWifi
        | SystemAction::ConnectWifi { .. }
        | SystemAction::DisconnectWifi
        | SystemAction::ForgetWifi { .. }
        | SystemAction::SetWifiAutoConnect { .. } => ActorCapability::ControlWifi,
        SystemAction::SetBluetooth { .. }
        | SystemAction::ScanBluetooth
        | SystemAction::ConnectBluetooth { .. }
        | SystemAction::DisconnectBluetooth { .. }
        | SystemAction::PairBluetooth { .. }
        | SystemAction::ForgetBluetooth { .. } => ActorCapability::ControlBluetooth,
        SystemAction::ScanCast
        | SystemAction::StopCastDiscovery
        | SystemAction::ConnectCast { .. }
        | SystemAction::DisconnectCast { .. } => ActorCapability::ControlCast,
        SystemAction::SetDoNotDisturb { .. } => ActorCapability::ControlDoNotDisturb,
        SystemAction::SetPowerProfile { .. } => ActorCapability::ControlPowerMode,
        SystemAction::Suspend | SystemAction::Reboot | SystemAction::PowerOff => {
            ActorCapability::ControlHostPower
        }
    }
}

impl Command {
    /// Keep client preflight, single requests and transactions in sync.
    pub fn check_wire_version(&self, version: u32) -> Result<(), &'static str> {
        match self {
            Self::LaunchInInteractionDomain {
                background_workspace: true,
                ..
            } if version < WORKSPACE_INPUT_MIN_PROTOCOL_VERSION => {
                Err("background workspace requires protocol v41")
            }
            Self::System {
                action: SystemAction::SetPowerProfile { .. },
            } if version < POWER_PROFILES_VERSION => Err("power profiles require protocol v50"),
            _ => Ok(()),
        }
    }
}

/// Keep request admission and journal delivery on the same wire boundary.
pub fn check_settings_version(action: &SettingsAction, version: u32) -> Result<(), String> {
    let (name, required) = match action {
        SettingsAction::SetIdle { .. } => ("Power profile", POWER_PROFILES_VERSION),
        SettingsAction::SetHotZones { .. } => ("Hot zone", 39),
        SettingsAction::SetSounds { .. } => ("Sound", SOUND_SETTINGS_VERSION),
        SettingsAction::SetCastVideo { .. } => ("Cast video", CAST_VIDEO_SETTINGS_VERSION),
        _ => return Ok(()),
    };
    if version < required {
        return Err(format!(
            "{name} settings require protocol version {required}"
        ));
    }
    Ok(())
}

/// Map a [`SettingsAction`] onto its exact orthogonal [`ActorCapability`].
pub fn settings_action_capability(action: &SettingsAction) -> ActorCapability {
    match action {
        SettingsAction::SetInput { .. } => ActorCapability::WriteSettingsInput,
        SettingsAction::SetCastVideo { .. }
        | SettingsAction::SetDisplay { .. }
        | SettingsAction::SetDisplayTopology { .. }
        | SettingsAction::ConfirmDisplay => ActorCapability::WriteSettingsDisplay,
        SettingsAction::SetDesktopPreferences { .. } => ActorCapability::WriteSettingsPreferences,
        SettingsAction::SetIdle { .. } => ActorCapability::WriteSettingsIdle,
        SettingsAction::SetHotZones { .. } => ActorCapability::WriteSettingsHotZones,
        SettingsAction::SetSounds { .. } => ActorCapability::WriteSettingsSounds,
        SettingsAction::SetDock { .. } => ActorCapability::WriteSettingsDock,
        SettingsAction::SetWallpaper { .. } => ActorCapability::WriteSettingsWallpaper,
    }
}

/// The maximum op count of one [`Request::Transact`] batch (version 28).
pub const MAX_TRANSACT_OPS: usize = 64;

/// One mutation op inside a [`Request::Transact`] batch (version 28,
/// ADR-0125). Every op mirrors one [`Command`] variant and is authorized,
/// validated, and journaled exactly like it; the batch adds preflight
/// atomicity (no op applies unless every op authorizes) and an
/// authoritative per-op receipt, not rollback — applied ops stay applied
/// and the receipt reports each op's effect.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type")]
pub enum TransactOp {
    Focus {
        id: WindowId,
        #[serde(default = "default_reveal")]
        reveal: bool,
    },
    Minimize {
        id: WindowId,
    },
    SetMaximized {
        id: WindowId,
        maximized: bool,
    },
    SetFullscreen {
        id: WindowId,
        fullscreen: bool,
    },
    SetAlwaysOnTop {
        id: WindowId,
        on_top: bool,
    },
    Close {
        id: WindowId,
    },
    SetWindowGeometry {
        id: WindowId,
        rect: Rect,
    },
    SwitchWorkspace {
        dir: Switch,
    },
    SwitchWorkspaceTo {
        id: WorkspaceId,
    },
    MoveToWorkspace {
        window: WindowId,
        workspace: WorkspaceId,
    },
    Notify {
        summary: String,
        body: String,
        app_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        external_id: Option<String>,
    },
    DismissNotification {
        id: u64,
    },
}

impl TransactOp {
    /// The equivalent command, reused for capability, scope, validation,
    /// and main-loop application so an op can never drift from the command
    /// it mirrors.
    pub fn command(&self) -> Command {
        match self {
            Self::Focus { id, reveal } => Command::Focus {
                id: *id,
                reveal: *reveal,
            },
            Self::Minimize { id } => Command::Minimize { id: *id },
            Self::SetMaximized { id, maximized } => Command::SetMaximized {
                id: *id,
                maximized: *maximized,
            },
            Self::SetFullscreen { id, fullscreen } => Command::SetFullscreen {
                id: *id,
                fullscreen: *fullscreen,
            },
            Self::SetAlwaysOnTop { id, on_top } => Command::SetAlwaysOnTop {
                id: *id,
                on_top: *on_top,
            },
            Self::Close { id } => Command::Close { id: *id },
            Self::SetWindowGeometry { id, rect } => Command::SetWindowGeometry {
                id: *id,
                rect: *rect,
            },
            Self::SwitchWorkspace { dir } => Command::SwitchWorkspace { dir: *dir },
            Self::SwitchWorkspaceTo { id } => Command::SwitchWorkspaceTo { id: *id },
            Self::MoveToWorkspace { window, workspace } => Command::MoveToWorkspace {
                window: *window,
                workspace: *workspace,
            },
            Self::Notify {
                summary,
                body,
                app_id,
                external_id,
            } => Command::Notify {
                summary: summary.clone(),
                body: body.clone(),
                app_id: app_id.clone(),
                external_id: external_id.clone(),
            },
            Self::DismissNotification { id } => Command::DismissNotification { id: *id },
        }
    }

    /// The op mirroring one command, when the command belongs to the
    /// transaction vocabulary (version 28). Interactive, input, capture,
    /// launch, session, and shell-owned commands stay outside it.
    pub fn from_command(cmd: &Command) -> Option<Self> {
        Some(match cmd {
            Command::Focus { id, reveal } => Self::Focus {
                id: *id,
                reveal: *reveal,
            },
            Command::Minimize { id } => Self::Minimize { id: *id },
            Command::SetMaximized { id, maximized } => Self::SetMaximized {
                id: *id,
                maximized: *maximized,
            },
            Command::SetFullscreen { id, fullscreen } => Self::SetFullscreen {
                id: *id,
                fullscreen: *fullscreen,
            },
            Command::SetAlwaysOnTop { id, on_top } => Self::SetAlwaysOnTop {
                id: *id,
                on_top: *on_top,
            },
            Command::Close { id } => Self::Close { id: *id },
            Command::SetWindowGeometry { id, rect } => Self::SetWindowGeometry {
                id: *id,
                rect: *rect,
            },
            Command::SwitchWorkspace { dir } => Self::SwitchWorkspace { dir: *dir },
            Command::SwitchWorkspaceTo { id } => Self::SwitchWorkspaceTo { id: *id },
            Command::MoveToWorkspace { window, workspace } => Self::MoveToWorkspace {
                window: *window,
                workspace: *workspace,
            },
            Command::Notify {
                summary,
                body,
                app_id,
                external_id,
            } => Self::Notify {
                summary: summary.clone(),
                body: body.clone(),
                app_id: app_id.clone(),
                external_id: external_id.clone(),
            },
            Command::DismissNotification { id } => Self::DismissNotification { id: *id },
            _ => return None,
        })
    }
}

/// One applied op's journaled outcome inside a [`TransactReceipt`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TransactOpResult {
    /// The journal sequence number of this op's own entry.
    pub seq: u64,
    /// The privacy-minimized effect recorded in that entry.
    pub effect: crate::journal::Effect,
}

/// The precondition currency that failed at a [`Request::Transact`] commit
/// boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type")]
pub enum TransactPrecondition {
    /// The journal's `latest_seq` moved since the caller's snapshot.
    JournalSeq,
    /// The Interaction Domain authority revision moved since the caller's
    /// snapshot.
    InteractionDomainRevision,
}

/// Authoritative main-loop receipt for a committed [`Request::Transact`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TransactReceipt {
    /// The journal's `latest_seq` when the batch reached the commit
    /// boundary.
    pub before_seq: u64,
    /// The journal's `latest_seq` after the last op's entry.
    pub after_seq: u64,
    /// Per-op outcomes in application order.
    pub results: Vec<TransactOpResult>,
}

/// The commit outcome of a [`Request::Transact`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type")]
pub enum TransactResult {
    /// The batch committed; the receipt reports each op's effect.
    Committed { receipt: TransactReceipt },
    /// A precondition failed at the commit boundary; no op was applied and
    /// nothing was journaled.
    PreconditionConflict {
        precondition: TransactPrecondition,
        expected: u64,
        actual: u64,
    },
}

/// The journal ring's sequence cursor at read time (version 28). Use
/// `latest_seq` as a [`Request::Transact`] precondition or a
/// [`Request::GetJournal`] baseline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct JournalCursor {
    pub oldest_seq: u64,
    pub latest_seq: u64,
}

/// Per-output adaptive-sync (VRR) capability and runtime engagement reported
/// over IPC (version 36, ADR-0272).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct OutputVrrStatus {
    /// The connector advertises `vrr_capable` and its CRTC exposes `VRR_ENABLED`.
    #[serde(default)]
    pub capable: bool,
    /// The kernel accepted `VRR_ENABLED = 1` for this output right now.
    #[serde(default)]
    pub engaged: bool,
}

impl OutputVrrStatus {
    pub fn is_default(&self) -> bool {
        !self.capable && !self.engaged
    }
}

/// Scanout GPU ownership of one output as reported over IPC (version 36,
/// ADR-0276, `[INV-ARCH-173]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct OutputScanoutStatus {
    /// Linux DRM `dev_t` of the KMS card owning this output's CRTC.
    #[serde(default)]
    pub dev_id: u64,
    /// True when that card differs from the compositor's single render device,
    /// so cross-device copies or direct peer imports happen for this output.
    #[serde(default)]
    pub foreign: bool,
}

impl OutputScanoutStatus {
    pub fn is_default(&self) -> bool {
        self.dev_id == 0 && !self.foreign
    }
}

/// One output as the IPC reports it — the payload of [`Response::Outputs`]
/// for both [`Request::GetOutputs`] and [`Request::EnumerateOutputs`]
/// (version 29, ADR-0126). `connector` is the stable identity, `primary`
/// marks the focused output, and `rect` is the output's physical-pixel
/// rectangle in desktop (framebuffer) coordinates. `geometry` and
/// `available_modes` carry the rich pre-29 form and are populated only for
/// `GetOutputs`/[`Request::Observe`] replies; `EnumerateOutputs` omits
/// them. `role` and `role_source` (version 34) separate an extended output
/// from a mirror and say whether the role was explicit or automatic; a
/// mirror's `rect` is exactly its source's. `vrr` (version 36, ADR-0272)
/// carries hardware capability and live engagement.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OutputInfo {
    pub connector: String,
    /// Whether this is the primary (focused) output.
    #[serde(default)]
    pub primary: bool,
    /// Physical-pixel rectangle in desktop coordinates (or the virtual
    /// output's own physical mode size at its scaled origin for
    /// [`OutputKind::Virtual`]).
    #[serde(default)]
    pub rect: Rect,
    /// Placement and backing class (`Internal`, `External`, or `Virtual`,
    /// version 32, ADR-0186). Skipped when `External` so pre-32 lean wire
    /// fixtures stay identical.
    #[serde(default, skip_serializing_if = "OutputKind::is_default")]
    pub kind: OutputKind,
    /// Mode/scale/transform/position, populated for `GetOutputs` and
    /// [`Request::Observe`] replies only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geometry: Option<tessera_desktop::output::OutputGeometry>,
    /// Modes the connector advertises, populated for `GetOutputs` and
    /// [`Request::Observe`] replies only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available_modes: Option<Vec<tessera_desktop::output::OutputMode>>,
    /// Whether this output extends the desktop or presents another output
    /// (version 34, ADR-0243). A mirror's `rect` is exactly its source's.
    #[serde(default)]
    pub role: OutputRole,
    /// Whether `role` was pinned by configuration or chosen by the automatic
    /// topology policy. Settings uses this to offer and restore `Automatic`.
    #[serde(default)]
    pub role_source: tessera_desktop::output::OutputRoleSource,
    /// Adaptive-sync capability and runtime engaged state (version 36, ADR-0272).
    /// Skipped when neither capable nor engaged so pre-36 lean wire fixtures
    /// stay identical.
    #[serde(default, skip_serializing_if = "OutputVrrStatus::is_default")]
    pub vrr: OutputVrrStatus,
    /// Scanout GPU ownership (version 36, ADR-0276). Skipped when unknown so
    /// single-GPU wire fixtures stay identical.
    #[serde(default, skip_serializing_if = "OutputScanoutStatus::is_default")]
    pub scanout_device: OutputScanoutStatus,
}

impl OutputInfo {
    /// Project the model's rich output list into the IPC shape. The first
    /// entry is the primary (focused) output by compositor convention, and
    /// every physical rectangle is the output's logical rectangle scaled by
    /// the desktop render scale — the primary output's scale, the single
    /// scale the desktop frame renders at (the same mapping window crops
    /// use, so an output's rectangle always contains its windows). Virtual
    /// outputs (`OutputKind::Virtual`, ADR-0186) render into their own
    /// offscreen surface at their own physical mode extent, so their `rect`
    /// size is their own physical mode size. Entries are sorted by connector
    /// name, mirroring the deterministic connector order the DRM backend
    /// selects outputs in. The rich `geometry` and `available_modes` fields
    /// are populated; `EnumerateOutputs` strips them before replying.
    pub fn project(infos: &[tessera_desktop::output::OutputInfo]) -> Vec<Self> {
        Self::project_with_vrr(infos, &std::collections::BTreeMap::new())
    }

    /// Project outputs into the IPC shape with each connector's runtime VRR
    /// engagement state (ADR-0272).
    pub fn project_with_vrr(
        infos: &[tessera_desktop::output::OutputInfo],
        vrr_engaged: &std::collections::BTreeMap<String, bool>,
    ) -> Vec<Self> {
        let render_scale = infos
            .first()
            .map(|output| output.geometry.scale.as_f32())
            .filter(|scale| scale.is_finite() && *scale > 0.0)
            .unwrap_or(1.0);
        let scale = f64::from(render_scale);
        let mut projected: Vec<Self> = infos
            .iter()
            .enumerate()
            .map(|(index, output)| {
                let logical = output.geometry.logical_rect();
                let physical = |value: i32| (value as f64 * scale).round() as i32;
                let size = if output.kind.is_virtual() {
                    let (w, h) = if output.geometry.transform.swap_axes() {
                        (output.geometry.mode.height, output.geometry.mode.width)
                    } else {
                        (output.geometry.mode.width, output.geometry.mode.height)
                    };
                    tessera_primitives::Size {
                        w: w.max(0),
                        h: h.max(0),
                    }
                } else {
                    tessera_primitives::Size {
                        w: physical(logical.size.w),
                        h: physical(logical.size.h),
                    }
                };
                OutputInfo {
                    connector: output.connector.clone(),
                    primary: index == 0,
                    rect: Rect {
                        origin: tessera_primitives::Point {
                            x: physical(logical.origin.x),
                            y: physical(logical.origin.y),
                        },
                        size,
                    },
                    kind: output.kind,
                    geometry: Some(output.geometry),
                    available_modes: Some(output.available_modes.clone()),
                    role: output.role.clone(),
                    role_source: output.role_source,
                    vrr: OutputVrrStatus {
                        capable: output.vrr.capable,
                        engaged: output.vrr.capable
                            && vrr_engaged.get(&output.connector).copied().unwrap_or(false),
                    },
                    scanout_device: OutputScanoutStatus {
                        dev_id: output.scanout_device.dev_id,
                        foreign: output.scanout_device.foreign,
                    },
                }
            })
            .collect();
        projected.sort_by(|left, right| left.connector.cmp(&right.connector));
        projected
    }
}

/// A multi-class snapshot read in a single round trip (version 28,
/// ADR-0125). Every class is gated independently by the connection's live
/// scope: a refused class comes back `None`, exactly as if the matching
/// `Get*` request had been refused. Class contents are scope-filtered like
/// the individual queries.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ObserveSnapshot {
    pub windows: Option<Vec<Window>>,
    pub workspaces: Option<WorkspaceSnapshot>,
    pub outputs: Option<Vec<OutputInfo>>,
    pub notifications: Option<Vec<Notification>>,
    pub interaction_domains: Option<InteractionDomainSnapshot>,
    pub journal_cursor: Option<JournalCursor>,
}

/// A server-pushed event, delivered to connections that sent [`Request::Subscribe`].
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type")]
pub enum Event {
    /// The set of visible toplevels changed (a window mapped, unmapped,
    /// closed, focused, or retitled, or the current workspace switched).
    /// The client re-queries with [`Request::GetWindows`] for the new snapshot.
    WindowsChanged,
    /// The strongest visible output-space consumer changed. Maximized and
    /// fullscreen remain distinct so shell surfaces and external observers do
    /// not infer fullscreen behavior from a maximized window.
    SpaceUseChanged { state: SpaceUse },
    /// The workspace model changed (switch, a toplevel placed on or removed
    /// from a workspace, a workspace created or reaped). Re-query with
    /// [`Request::GetWorkspaces`].
    WorkspaceChanged,
    /// A notification was posted (via [`Request::Do`] / `Notify`). Carries
    /// the notification itself; the queue is also queryable with
    /// [`Request::GetNotifications`].
    Notified { notification: Notification },
    /// The retained notification history changed: a post, a dismissal, an
    /// expiry, or do-not-disturb (version 37). Consumers re-query with
    /// [`Request::GetNotifications`] and discard snapshots older than
    /// `revision`.
    NotificationsChanged { revision: u64 },
    /// A mutation was applied and recorded in the journal (ADR-0033). Pushed
    /// only to connections that sent [`Request::SubscribeJournal`].
    Journal { entry: JournalEntry },
    /// Interaction Domain authority, lifecycle, or presentation changed. Consumers re-query
    /// the snapshot and can use `revision` to discard stale state.
    InteractionDomainsChanged { revision: u64 },
    /// Persistent compositor settings changed. Consumers re-query with
    /// [`Request::GetSettings`] and discard snapshots older than `revision`.
    SettingsChanged { revision: u64 },
    /// Live host or compositor-owned session status changed. Consumers
    /// re-query with [`Request::GetSystemStatus`].
    SystemStatusChanged,
    /// An Interaction Domain-directed scene changed. Damage is expressed in that Interaction Domain's
    /// virtual-output logical coordinates and is conservative: every changed
    /// pixel is included, but topology changes may invalidate the full output.
    /// Pixels remain pull-based through `CaptureInteractionDomain`.
    InteractionDomainDamaged {
        interaction_domain: InteractionDomainId,
        sequence: u64,
        revision: u64,
        damage: Vec<Rect>,
    },
    /// One presented output frame for a stream opened with
    /// [`Request::StreamOutputStart`] (ADR-0052). For SHM streams the JSON
    /// event is followed immediately by one sealed memfd of `byte_len`
    /// tightly packed pixels transferred with `SCM_RIGHTS`, reusing the
    /// one-shot capture blob channel (ADR-0041). For dmabuf streams
    /// (version 25) `slot` names one of the descriptors transferred once at
    /// start and no blob follows; the slot stays owned by the consumer
    /// until [`Request::StreamBufferRelease`]. `dropped` is the cumulative
    /// count of frames the stream dropped to backpressure since it started.
    /// `damage` describes, in the stream's own coordinate space, the
    /// regions that changed since the last frame the consumer received; it
    /// is conservative — a forced (liveness) frame, a moved crop origin, or
    /// damage that never intersected the target all report one full-frame
    /// rectangle (ADR-0127).
    StreamFrame {
        stream_id: u64,
        sequence: u64,
        width: u32,
        height: u32,
        stride: u32,
        format: StreamPixelFormat,
        damage: Vec<Rect>,
        dropped: u64,
        byte_len: u64,
        /// dmabuf slot index (version 25); absent on SHM frames.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        slot: Option<u32>,
    },
    /// The server ended a stream: the connection's scope was revoked or
    /// narrowed, its lease expired, the streamed window closed, the
    /// streamed connector disappeared, or the compositor is shutting down.
    /// Session-lock pauses delivery instead of ending the stream. A pure
    /// geometry change no longer ends a stream since version 29; it freezes
    /// it with [`Event::StreamGeometryChanged`] instead.
    StreamEnded { stream_id: u64, reason: String },
    /// The stream's target geometry changed (version 29, ADR-0126): the
    /// desktop was resized, the streamed connector's mode changed, or the
    /// streamed window's size changed. `width`/`height` carry the new
    /// physical-pixel extent. After emitting this event the compositor
    /// produces NO further frames for the stream: it stays registered but
    /// frozen until the client restarts it (`StreamOutputStop` followed by
    /// a fresh `StreamOutputStart`, which re-negotiates at the new
    /// geometry). The event is only sent to connections that negotiated
    /// version 29 or later; an older client simply observes frames stop.
    StreamGeometryChanged {
        stream_id: u64,
        width: u32,
        height: u32,
    },
}

impl Event {
    /// The protocol version a connection must have negotiated to decode this
    /// event. Coarse subscriptions on older versions do not receive it.
    #[must_use]
    pub fn min_version(&self) -> u32 {
        match self {
            Event::NotificationsChanged { .. } => 37,
            _ => 0,
        }
    }
}

pub use tessera_primitives::stream::{StreamCursorMode, StreamPixelFormat, StreamTarget};

/// The kind of interactive pick a [`Request::PickTarget`] asks the user for
/// (ADR-0054). The compositor freezes the screen and opens the matching
/// chrome selector; the user's choice (or cancellation) is the response.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type")]
pub enum PickKind {
    /// Drag out a screen region (the Print-key selector's interaction).
    Region,
    /// Click one screen point; the compositor reads back its colour.
    Pixel,
    /// Pick a window, workspace, or output in Vista.
    Window,
    /// Click an output to pick it by connector (version 29, ADR-0128).
    Output,
    /// Pick a workspace in Vista (version 45).
    Workspace,
}

/// The outcome of a [`Request::PickTarget`], delivered as
/// [`Response::Picked`]. The user's click is the authorization: a pick
/// returns exactly what the user pointed at and nothing more (ADR-0054).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type")]
pub enum PickResult {
    /// A picked region in compositor logical pixels.
    Region { rect: Rect },
    /// A picked point in compositor logical pixels and the straight-alpha
    /// RGB of the presented frame at that point.
    Pixel {
        point: tessera_primitives::Point,
        rgb: [u8; 3],
    },
    /// A picked toplevel.
    Window { id: WindowId },
    /// A picked workspace (version 45).
    Workspace { id: WorkspaceId },
    /// A picked output. `connector` names the clicked connector for an
    /// output-mode pick (version 29, ADR-0128); it is absent for the legacy
    /// whole-output answer a window-mode pick produces with Enter or a
    /// click on empty desktop, keeping the bare `{"type":"Output"}` wire
    /// shape in both directions.
    Output {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        connector: Option<String>,
    },
    /// The user dismissed the selector without picking (Escape, or Enter
    /// with no staged region).
    Cancelled,
}

/// The outcome of a [`Request::PickApp`], delivered as
/// [`Response::AppPicked`]. The user's confirmation is the authorization:
/// the result is exactly the one application id the user approved.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type")]
pub enum AppPickResult {
    /// The confirmed application's desktop file id.
    App { id: String },
    /// The user dismissed the picker without confirming.
    Cancelled,
}

/// The outcome of a [`Request::PromptSecret`], delivered as
/// [`Response::SecretPrompted`]. The value is the user's typed secret (a
/// password, PIN, …). The transport zeroizes its serialization buffers and
/// the compositor zeroizes its response copy after sending; callers must
/// zeroize the returned value immediately after use.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type")]
pub enum SecretPromptResult {
    /// The confirmed secret value.
    Secret { value: String },
    /// The user dismissed the prompt without confirming.
    Cancelled,
}

impl std::fmt::Debug for SecretPromptResult {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Secret { .. } => formatter.write_str("SecretPromptResult::Secret([REDACTED])"),
            Self::Cancelled => formatter.write_str("SecretPromptResult::Cancelled"),
        }
    }
}

impl SecretPromptResult {
    /// Erase a returned secret in place after its downstream consumer has
    /// completed.
    pub fn zeroize(&mut self) {
        use zeroize::Zeroize as _;
        if let Self::Secret { value } = self {
            value.zeroize();
        }
    }
}

impl Drop for SecretPromptResult {
    fn drop(&mut self) {
        self.zeroize();
    }
}

/// The outcome of a [`Request::PickConfirm`], delivered as
/// [`Response::ConfirmPicked`]: the user's yes/no decision, plus whether
/// they opted in to persisting it when `remember_label` was offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type")]
pub enum ConfirmPickResult {
    /// The user accepted for this request only.
    Confirmed,
    /// The user accepted and explicitly opted in to remembering the choice
    /// (only returned when `Request::PickConfirm::remember_label` was set).
    ConfirmedAndRemember,
    /// The user declined or dismissed the dialog.
    Cancelled,
}

/// One atomic observation of an Interaction Domain's directed virtual output.
///
/// `region` and every placement use virtual-output logical coordinates.
/// `width` and `height` are the encoded PNG's physical-pixel extent after
/// applying `scale_milli`. The placement snapshot, pixels, and authority
/// `revision` are captured together on the compositor thread, so callers can
/// safely map a pixel observation back to target-local input coordinates.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct InteractionDomainCapture {
    pub interaction_domain: InteractionDomainId,
    pub width: u32,
    pub height: u32,
    pub scale_milli: u32,
    pub region: Rect,
    pub placements: Vec<InteractionDomainWindowPlacement>,
    /// Observation state captured in the same compositor transaction as the
    /// directed pixels. Its token is bound to the authenticated connection,
    /// expires quickly, and is consumed by one [`Request::ActInInteractionDomain`].
    pub observation: InteractionDomainObservation,
    /// Byte length of the sealed PNG memfd sent immediately after this JSON
    /// response through `SCM_RIGHTS`.
    pub png_bytes: u64,
    pub revision: u64,
}

/// One atomic pixel observation of a single window (version 26).
///
/// The window's real surface tree is rendered offscreen, so the capture
/// carries true content whether the window is visible, occluded, minimized,
/// or on another workspace. `rect` is the toplevel's logical rectangle at
/// capture time; the image's origin is the toplevel's origin, so popups
/// extending past the toplevel bounds are clipped (mirroring
/// [`StreamTarget::Window`] semantics). `width` and `height` are the encoded
/// PNG's physical-pixel extent after applying `scale_milli`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WindowCapture {
    pub window: WindowId,
    pub width: u32,
    pub height: u32,
    pub scale_milli: u32,
    pub rect: Rect,
    /// Byte length of the sealed PNG memfd sent immediately after this JSON
    /// response through `SCM_RIGHTS`.
    pub png_bytes: u64,
}

/// Agent self-declaration carried on [`Request::Hello`] (ADR-0088). The
/// declaration is a *request*, never a grant: the compositor sanitizes the
/// requested set, the user approves first contact through the pairing
/// prompt, and the approved ceiling is enforced server-side on every
/// request.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AgentHello {
    /// Display label for prompts and the permission manager. Cosmetic only:
    /// it authenticates nothing and the user may rename the principal at any
    /// time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// The operation families the agent wants to borrow. The compositor
    /// filters this against the agent-requestable set before prompting.
    #[serde(default)]
    pub requested: Vec<ActorCapability>,
    /// The credential issued at an earlier pairing, if this installation
    /// holds one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential: Option<String>,
}

impl std::fmt::Debug for AgentHello {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AgentHello")
            .field("label", &self.label)
            .field("requested", &self.requested)
            .field(
                "credential",
                &self.credential.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
}

impl Drop for AgentHello {
    fn drop(&mut self) {
        use zeroize::Zeroize as _;
        if let Some(credential) = &mut self.credential {
            credential.zeroize();
        }
    }
}

/// The compositor's pairing reply carried on [`Response::Hello`]
/// (ADR-0088). `credential` is present only when a new principal was issued
/// during this handshake; the agent must persist it in durable owner-only
/// storage and present it on every later connection.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AgentIssued {
    /// The opaque principal id this connection is bound to.
    pub principal: String,
    /// The newly issued credential; absent when the presented credential was
    /// recognized.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential: Option<String>,
}

impl std::fmt::Debug for AgentIssued {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AgentIssued")
            .field("principal", &self.principal)
            .field(
                "credential",
                &self.credential.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
}

impl Drop for AgentIssued {
    fn drop(&mut self) {
        use zeroize::Zeroize as _;
        if let Some(credential) = &mut self.credential {
            credential.zeroize();
        }
    }
}

/// A paired agent principal as reported by [`Response::AgentPrincipals`]
/// (ADR-0088).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AgentPrincipalInfo {
    /// The opaque principal id.
    pub principal: String,
    /// The display label (cosmetic, user-renameable).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Ceiling operations usable immediately.
    pub pregranted: Vec<ActorCapability>,
    /// Ceiling operations routed through the interactive runtime grant.
    pub gated: Vec<ActorCapability>,
    /// Pairing time, unix epoch seconds.
    pub created_at: u64,
}

/// The decision recorded for one runtime grant (ADR-0088).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type")]
pub enum AgentGrantDecision {
    /// The operation is allowed.
    Allow,
    /// The operation is refused without prompting again.
    Deny,
}

/// One recorded runtime grant as reported by [`Response::AgentGrants`]
/// (ADR-0088).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AgentGrantInfo {
    /// The principal the grant belongs to.
    pub principal: String,
    /// The operation family the grant covers.
    pub op: ActorCapability,
    /// The recorded decision.
    pub decision: AgentGrantDecision,
    /// Decision time, unix epoch seconds.
    pub granted_at: u64,
}

/// One operation on the caller's connection-bound desktop session.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum DesktopAction {
    /// Start or resume after fresh confirmation in trusted compositor chrome.
    Start,
    Status,
    Pause,
    End,
    Observe,
    /// Positions are signed global logical coordinates across active outputs.
    Act {
        target_window_id: WindowId,
        observation_token: ObservationToken,
        actions: Vec<ActorInputAction>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DesktopState {
    Inactive,
    Active,
    Paused,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DesktopObservation {
    pub observation_token: ObservationToken,
    pub ttl_ms: u64,
    pub windows: Vec<Window>,
    pub workspaces: WorkspaceSnapshot,
    pub outputs: Vec<OutputInfo>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DesktopReport {
    pub state: DesktopState,
    pub remaining_ms: u64,
    pub actions_dispatched: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observation: Option<DesktopObservation>,
}

/// A client → server message.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type")]
pub enum Request {
    DesktopControl {
        operation: DesktopAction,
    },
    /// Handshake opener. Sent exactly once, before any other request.
    Hello {
        /// The major protocol version the client speaks.
        version: u32,
        /// The capabilities the client wants.
        caps: ConnectionCapabilities,
        /// Optional scope name (ADR-0034). Resolved by the server from its
        /// configuration; `None` means unscoped (back-compat).
        #[serde(default)]
        scope: Option<String>,
        /// Required to retain any privileged capability. Query-only
        /// connections may omit it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lease: Option<LeaseRequest>,
        /// Agent self-declaration for capability borrowing (ADR-0088).
        /// `None` keeps the connection anonymous within its capability
        /// classes.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<AgentHello>,
        /// Optional downstream subject identity when a trusted broker (such as
        /// `xdg-desktop-portal`) acts on behalf of an application. Effective
        /// privileges are strictly attenuated to `Policy(broker) ∩ Policy(subject)`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        delegated_subject: Option<AppIdentity>,
    },
    /// Fetch the live toplevel snapshot on the visible workspace, in z-order. Requires `query`.
    GetWindows,
    /// Fetch the workspace-global live toplevel snapshot across all workspaces,
    /// in z-order. Replies with [`Response::Windows`]. Requires `query`.
    GetAllWindows,
    /// Fetch the live workspace/output snapshot. Requires `query`.
    GetWorkspaces,
    /// Fetch the live notification queue. Requires `query`.
    GetNotifications,
    /// Fetch the live output list (connector + geometry). Requires `query`.
    GetOutputs,
    /// Enumerate the live outputs for capture addressing (version 29,
    /// ADR-0126): each output's connector, primary flag, and physical-pixel
    /// rectangle in desktop coordinates. Requires `query`, like
    /// [`Request::GetSettings`]. The reply is [`Response::Outputs`] without
    /// the rich `geometry`/`available_modes` fields.
    EnumerateOutputs,
    /// Fetch journal entries with `seq > since` (ADR-0033, ADR-0260). Requires `query`.
    /// When `topics` is `Some`, only entries matching one of the listed topics are returned.
    /// The response carries the ring's `oldest_seq` and `latest_seq` so the
    /// client detects gaps from evicted entries.
    GetJournal {
        since: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        topics: Option<Vec<crate::journal::EventTopic>>,
    },
    /// Fetch the complete authority snapshot.
    GetInteractionDomains,
    /// List paired agent principals (ADR-0088). Requires `query`.
    GetAgentPrincipals,
    /// List recorded runtime grants, optionally filtered to one principal
    /// (ADR-0088). Requires `query`.
    GetAgentGrants {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        principal: Option<String>,
    },
    /// Rename a principal's display label (`None` clears it). Requires
    /// `control` and a live lease.
    RenameAgentPrincipal {
        principal: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    /// Forget a principal: its credential dies immediately and its recorded
    /// grants are dropped. Requires `control` and a live lease.
    ForgetAgentPrincipal {
        principal: String,
    },
    /// Replace a principal's approved ceiling. Requires `control` and a
    /// live lease.
    SetAgentCeiling {
        principal: String,
        pregranted: Vec<ActorCapability>,
        gated: Vec<ActorCapability>,
    },
    /// Register a principal ahead of time (administrator pre-provisioning).
    /// The reply carries the issued credential to plant in the agent's
    /// identity store. Requires `control` and a live lease.
    RegisterAgent {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        pregranted: Vec<ActorCapability>,
        gated: Vec<ActorCapability>,
    },
    /// Drop one recorded runtime grant. Requires `control` and a live lease.
    RevokeAgentGrant {
        principal: String,
        op: ActorCapability,
    },
    /// Ask the authority broker for a short-lived, exact resource handle.
    /// A capability ceiling alone never becomes filesystem, network,
    /// secret, or payment authority without this session-bound grant.
    RequestResourceGrant {
        resource: ActorResource,
        ttl_ms: u64,
        uses: u32,
    },
    /// Consume one use of an exact resource grant. The expected resource is
    /// echoed to prevent a leaked opaque id from becoming ambient authority.
    ConsumeResourceGrant {
        id: ResourceGrantId,
        resource: ActorResource,
    },
    /// Revoke one resource grant owned by this Actor session.
    RevokeResourceGrant {
        id: ResourceGrantId,
    },
    /// Fetch the compositor-owned persistent settings snapshot.
    GetSettings,
    /// Fetch live host and compositor-owned session status.
    GetSystemStatus,
    /// Fetch rolling compositor frame-timing telemetry and recent slow frames.
    GetFrameStats,
    /// Arm the compositor's zero-overhead-when-off Flight Recorder with a
    /// server-capped fail-closed lease (ADR-0329).
    FlightRecorderStart {
        facets: u32,
        duration_ms: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trigger: Option<tessera_telemetry::FlightTrigger>,
    },
    /// Snapshot (and optionally stop) an active Flight Recorder lease (ADR-0329).
    FlightRecorderSnapshot {
        lease_id: u64,
        #[serde(default)]
        stop: bool,
        #[serde(default)]
        metadata_only: bool,
    },
    /// Immediately stop an active Flight Recorder lease and free its buffer.
    FlightRecorderStop {
        lease_id: u64,
    },
    /// Persist and apply one settings edit on the compositor main loop. The
    /// response confirms completion and carries the new revision.
    Settings {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_revision: Option<u64>,
        action: SettingsAction,
    },
    /// Commit an Interaction Domain lifecycle operation and return its receipt.
    InteractionDomain {
        action: InteractionDomainAction,
    },
    /// Submit a [`Command`]. Fire-and-forget: the server acknowledges queuing
    /// with [`Response::Ok`], not completion. Requires the command's capability.
    Do {
        cmd: Command,
    },
    /// Opt into server-pushed [`Event`]s on this connection. Idempotent.
    Subscribe,
    /// Opt into server-pushed [`Event::Journal`] entries (ADR-0033, ADR-0260). Separate
    /// from [`Subscribe`](Self::Subscribe) so status bars that only need the
    /// coarse re-query signal are not flooded with per-command entries.
    /// When `topics` is `Some`, only entries matching one of the listed topics are pushed.
    SubscribeJournal {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        topics: Option<Vec<crate::journal::EventTopic>>,
    },
    /// Publish an external semantic event onto the unified observability bus
    /// (ADR-0260). Requires `control` capability; intended for trusted platform
    /// services such as `tessera-mcp` to expose multi-dimensional telemetry.
    PublishEvent {
        topic: crate::journal::EventTopic,
        source: String,
        kind: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        correlation_id: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<serde_json::Value>,
    },
    /// Renew the connection-bound privileged lease. A lease cannot outlive
    /// this connection and is capped by server policy.
    RenewLease {
        ttl_ms: u64,
    },
    /// Capture the focused output as a PNG (M10 pixel capture). The response
    /// metadata is followed by a sealed memfd sent with `SCM_RIGHTS`.
    /// Privacy-sensitive: requires `control`, an explicit
    /// [`ActorCapability::CaptureOutput`] entry in a named scope's `ops` (never
    /// inherited), and is refused while the session is locked.
    /// When `region` is present, only that logical-pixel rectangle is captured.
    CaptureOutput {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        region: Option<Rect>,
    },
    /// Capture one Interaction Domain's directed virtual output. Coordinates are Interaction Domain
    /// logical pixels and never include compositor chrome or another Interaction Domain.
    CaptureInteractionDomain {
        interaction_domain: InteractionDomainId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        region: Option<Rect>,
    },
    /// Capture one window's real content as a PNG (version 26). The window
    /// is rendered offscreen, so foreground, occluded, minimized, and
    /// foreign-workspace windows all capture; popups past the toplevel
    /// bounds are clipped. Authorization mirrors [`Request::CaptureOutput`]:
    /// `control`, a live lease, and an explicit
    /// [`ActorCapability::CaptureWindow`] scope decision for this window —
    /// never inherited — and it is refused while the session is locked.
    CaptureWindow {
        window: WindowId,
    },
    /// Read window observation state for one Interaction Domain without receiving framebuffer
    /// pixels. The returned observation is a short-lived precondition lease,
    /// not action authority.
    ObserveInteractionDomain {
        interaction_domain: InteractionDomainId,
    },
    /// Commit one observation-bound input intent. Unlike [`Request::Do`],
    /// this waits for main-loop validation and returns an authoritative
    /// receipt or a typed refusal; the observation token is single-use.
    ActInInteractionDomain {
        intent: ActorActionIntent,
    },
    /// Look up the retained disposition of a pre-reserved Actor action ID
    /// within the current compositor lifetime (ADR-0301). Re-checks live
    /// domain/window read grants and never leaks other principals' records.
    LookupActorAction {
        interaction_domain: InteractionDomainId,
        key: ActorActionKey,
    },
    /// Wait after an opaque Actor view cursor for one scoped compositor change
    /// predicate with a bounded deadline (ADR-0301).
    WaitForInteractionDomainChange {
        interaction_domain: InteractionDomainId,
        after_cursor: String,
        predicate: ActorWaitPredicate,
        timeout_ms: u64,
    },
    /// Start a continuous frame stream of the focused output (ADR-0052).
    /// Authorization mirrors [`Request::CaptureOutput`]: `control`, a live
    /// lease, and an explicit [`ActorCapability::StreamOutput`] entry in the
    /// connection's named scope — never inherited. Frames arrive as
    /// [`Event::StreamFrame`] until [`Request::StreamOutputStop`],
    /// disconnect, or [`Event::StreamEnded`]. `max_fps` throttles delivery;
    /// `None` means the server default (30 fps, clamped to 1–240 since
    /// version 29).
    /// `target` (version 6) selects the whole output or one window
    /// (ADR-0054); a window id the compositor does not know is refused.
    /// Window streams render the window's surface tree offscreen, so an
    /// occluded, minimized, or foreign-workspace window keeps streaming its
    /// real content (ADR-0127). Version 29 adds the optional connector
    /// selector on [`StreamTarget::Output`] (an unknown connector is
    /// refused) and the renegotiation contract: a stream whose target
    /// geometry changes is frozen with [`Event::StreamGeometryChanged`] and
    /// must be restarted (ADR-0126).
    StreamOutputStart {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_fps: Option<u32>,
        #[serde(default, skip_serializing_if = "StreamTarget::is_output")]
        target: StreamTarget,
        /// Opt in to a zero-copy dmabuf stream (version 25): the reply may
        /// announce [`StreamPixelFormat::Dmabuf`] and carry the slot table.
        /// Absent or `Some(false)` keeps the sealed-memfd SHM stream. A
        /// client that did not opt in never sees a dmabuf announcement, so
        /// its framing stays synchronized. Since version 29 a window target
        /// may opt in too; the runtime honors it wherever an exportable
        /// capture surface is available and falls back to SHM with a
        /// warning otherwise (ADR-0127).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dmabuf: Option<bool>,
        /// Cursor mode for the stream (version 29, ADR-0127). Absent means
        /// `Hidden`, the pre-29 behavior. `Embedded` composites the theme
        /// cursor into the stream wherever its position falls inside the
        /// captured region; see [`StreamCursorMode`] for the exact
        /// semantics, including the software-cursor fallback caveat.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cursor: Option<StreamCursorMode>,
    },
    /// Set the production ceiling of an existing stream (protocol 49).
    /// Zero suspends new work. Existing buffers remain consumer-owned.
    StreamOutputPace {
        stream_id: u64,
        max_fps: u32,
    },
    /// Stop a stream owned by this connection.
    StreamOutputStop {
        stream_id: u64,
    },
    /// Renegotiate a stream owned by this connection in place after a target
    /// geometry change (`Event::StreamGeometryChanged`, version 32, ADR-0186).
    /// Rebuilds the backing dmabuf slot ring (when `dmabuf` is `Some(true)`)
    /// or SHM readback surface at the target's current physical dimensions,
    /// preserving `stream_id`, `sequence`, and `dropped` counters, and
    /// replies with [`Response::StreamOutputStarted`].
    StreamOutputRenegotiate {
        stream_id: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_fps: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dmabuf: Option<bool>,
    },
    /// Release a dmabuf stream slot (version 25) after the consumer finished
    /// reading it. The compositor must not reuse a slot between delivering
    /// its frame and receiving this release.
    StreamBufferRelease {
        stream_id: u64,
        slot: u32,
    },
    /// Create a dynamic virtual extend output in the human interaction domain
    /// (`VIRTUAL-*`, version 32, ADR-0186). Requires `control`, a live lease,
    /// and an explicit [`ActorCapability::ManageVirtualOutput`] scope entry.
    /// Unless `spec.persistent` is set by an owner-admin caller, the output
    /// is bound to this connection and automatically destroyed on disconnect
    /// (`[INV-ARCH-75]`).
    CreateVirtualOutput {
        spec: VirtualOutputSpec,
    },
    /// Resize or reposition a live virtual extend output (`VIRTUAL-*`,
    /// version 32, ADR-0186). Live streams targeting the connector freeze
    /// with [`Event::StreamGeometryChanged`] and may renegotiate in place via
    /// [`Request::StreamOutputRenegotiate`].
    ResizeVirtualOutput {
        connector: String,
        mode: tessera_desktop::output::OutputMode,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scale: Option<tessera_desktop::output::Scale>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        logical_origin: Option<Point>,
    },
    /// Destroy a live virtual extend output (`VIRTUAL-*`, version 32,
    /// ADR-0186), ending any stream targeting it and relocating its
    /// workspaces and windows back to the primary physical output.
    DestroyVirtualOutput {
        connector: String,
    },
    /// Set or clear this connection's global idle inhibitor (the Inhibit
    /// portal, ADR-0075). Authorization mirrors
    /// [`Request::StreamOutputStart`]: `control`, a live lease, and an
    /// explicit [`ActorCapability::IdleInhibit`] entry in the connection's named
    /// scope — never inherited. The inhibitor is surfaceless: while any
    /// connection holds one, idle notifications stay resumed. The server
    /// releases the inhibitor automatically when the owning connection
    /// disconnects.
    SetIdleInhibit {
        inhibit: bool,
    },
    /// Reset compositor idle notification timers as user activity (version 36,
    /// ADR-0271). Uses the exact same fail-closed authorization as
    /// [`Request::SetIdleInhibit`]: `control`, a live lease, and an explicit
    /// [`ActorCapability::IdleInhibit`] entry in the connection's named scope.
    SimulateUserActivity,
    /// Ask the user to interactively pick a screen target through
    /// compositor chrome (ADR-0054). The screen freezes, the matching
    /// selector opens, and the connection blocks until the user confirms or
    /// cancels (or the compositor's interaction timeout elapses). The user's
    /// choice is the authorization, but the request is still fail-closed:
    /// `control`, a live lease, and an explicit [`ActorCapability::PickTarget`]
    /// entry in the connection's named scope — never inherited — and it is
    /// refused while the session is locked. One pick at a time compositor-
    /// wide; a concurrent request is refused.
    PickTarget {
        kind: PickKind,
    },
    /// Ask the user to choose one application out of `choices` (desktop file
    /// ids) through compositor chrome (the AppChooser portal's compositor
    /// side). `subject` is a human-readable context line ("the file or
    /// content the app is chosen for"), `last_choice` pre-highlights the
    /// previously used app. It uses fail-closed authorization and permits
    /// only one compositor prompt at a time; no screen capture is involved.
    PickApp {
        choices: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subject: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        last_choice: Option<String>,
    },
    /// Ask the user for a secret (password, PIN, …) through a masked
    /// compositor prompt (the secret vault's password unlock). `title` and
    /// `reason` label the prompt; the typed value returns as
    /// [`SecretPromptResult::Secret`]. It uses fail-closed authorization and
    /// permits only one compositor prompt at a time; no capture is involved.
    PromptSecret {
        resource_grant: ResourceGrantId,
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// Ask the user a yes/no consent question through compositor chrome
    /// (portal consent dialogs: Account, Access, DynamicLauncher). `title`
    /// heads the dialog, `body` explains the request, `accept_label`
    /// overrides the affirmative button's label. It uses fail-closed
    /// authorization and permits only one compositor prompt at a time.
    PickConfirm {
        title: String,
        body: String,
        accept_label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remember_label: Option<String>,
    },
    /// Replace the desktop wallpaper with the image at `path` (the
    /// Wallpaper portal). Decodes on the compositor main loop and swaps
    /// live; the reply is an authoritative receipt, not a queue
    /// acknowledgment. Fail-closed like the picks: `control`, a live lease,
    /// and an explicit [`ActorCapability::SetWallpaper`] entry in the connection's
    /// named scope — never inherited.
    SetWallpaper {
        path: PathBuf,
    },
    /// Read a multi-class snapshot with the journal cursor in a single
    /// round trip (version 28, ADR-0125; the Observe primitive). Requires
    /// `query`; every class is gated by the live scope exactly like the
    /// matching `Get*` request.
    Observe,
    /// Atomically authorize and apply an ordered batch of mutation ops with
    /// an optional journal-cursor precondition (version 28, ADR-0125; the
    /// Transact primitive). Authorization, validation, and resource
    /// allowlists are preflighted for every op before any is applied, and
    /// the reply is the main loop's authoritative per-op receipt — unlike
    /// [`Request::Do`], which acknowledges queueing only. Requires `control`
    /// and a live lease.
    Transact {
        /// Optimistic-concurrency precondition: the batch commits only when
        /// the journal's `latest_seq` still equals this value at the commit
        /// boundary. Read it from [`ObserveSnapshot::journal_cursor`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_journal_seq: Option<u64>,
        /// Second precondition currency: the Interaction Domain authority
        /// revision read from a snapshot. Every specified precondition must
        /// hold at the commit boundary; the conflict names the currency
        /// that failed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_interaction_domain_revision: Option<u64>,
        ops: Vec<TransactOp>,
    },
    /// Read this connection's live grant: the negotiated capabilities, the
    /// re-resolved scope (so a paired agent observes administrative ceiling
    /// changes without reconnecting), the lease, and the Actor session
    /// (version 28; the Observe primitive over connection state).
    GetConnectionState,
    /// List canonical desktop entries available to this connection (version 51,
    /// ADR-0340).
    ListEntries,
    /// Fetch the unified semantic desktop context in one round trip (version 51,
    /// ADR-0340). Sections outside the caller's scope are omitted fail-closed.
    GetDesktopContext,
    /// Invoke one canonical desktop entry by id and JSON parameters (version 51,
    /// ADR-0340). Enforces the exact same authority, scope, lease, and audit
    /// checks as the underlying native IPC verb.
    InvokeEntry {
        id: String,
        #[serde(default = "default_empty_object")]
        params: serde_json::Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_settings_revision: Option<u64>,
    },
}

fn default_empty_object() -> serde_json::Value {
    serde_json::json!({})
}

/// A server → client message.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type")]
pub enum Response {
    DesktopControl {
        report: DesktopReport,
    },
    /// Handshake reply. Carries the negotiated version and the capabilities
    /// the server actually granted.
    Hello {
        version: u32,
        caps: ConnectionCapabilities,
        /// The scope the server actually granted (ADR-0034). Unscoped if the
        /// client did not request a scope name.
        #[serde(default = "Scope::unscoped")]
        scope: Scope,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lease: Option<LeaseGrant>,
        /// Explicit bounded Actor execution context. Unlike durable pairing,
        /// this session expires and is revoked on disconnect.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<tessera_authority::authority::ActorSessionSnapshot>,
        /// The pairing outcome when the client presented `Hello.agent`
        /// (ADR-0088). Carries a new credential only when one was issued.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<AgentIssued>,
    },
    /// Reply to [`Request::GetWindows`].
    Windows {
        windows: Vec<Window>,
    },
    /// Reply to [`Request::GetWorkspaces`].
    Workspaces {
        snapshot: WorkspaceSnapshot,
    },
    /// Reply to [`Request::GetNotifications`].
    Notifications {
        notifications: Vec<Notification>,
    },
    /// Reply to [`Request::GetOutputs`] and [`Request::EnumerateOutputs`].
    /// `GetOutputs` (and the [`Request::Observe`] outputs class) populate
    /// every field; `EnumerateOutputs` replies carry only `connector`,
    /// `primary`, and `rect` per output.
    Outputs {
        outputs: Vec<OutputInfo>,
    },
    /// Reply to [`Request::GetJournal`] (ADR-0033, ADR-0260).
    Journal {
        snapshot: JournalSnapshot,
    },
    /// Reply to [`Request::PublishEvent`] (ADR-0260).
    EventPublished {
        seq: u64,
    },
    InteractionDomains {
        snapshot: InteractionDomainSnapshot,
    },
    /// Reply to [`Request::GetAgentPrincipals`].
    AgentPrincipals {
        principals: Vec<AgentPrincipalInfo>,
    },
    /// Reply to [`Request::GetAgentGrants`].
    AgentGrants {
        grants: Vec<AgentGrantInfo>,
    },
    /// Reply to [`Request::RegisterAgent`]: the issued credential to plant
    /// in the agent's identity store.
    AgentRegistered {
        principal: String,
        credential: String,
    },
    ResourceGranted {
        grant: ResourceGrant,
    },
    ResourceGrantConsumed {
        grant: ResourceGrant,
    },
    ResourceGrantRevoked {},
    Settings {
        snapshot: SettingsSnapshot,
    },
    /// Reply to [`Request::GetSystemStatus`].
    SystemStatus {
        snapshot: SystemStatus,
    },
    /// Reply to [`Request::GetFrameStats`].
    FrameStats {
        snapshot: FrameStatsSnapshot,
    },
    /// Reply to [`Request::FlightRecorderStart`].
    FlightRecorderLease {
        lease: tessera_telemetry::FlightLease,
    },
    /// Reply to [`Request::FlightRecorderSnapshot`].
    FlightRecorderData {
        snapshot: tessera_telemetry::FlightSnapshot,
    },
    SettingsApplied {
        receipt: SettingsReceipt,
    },
    InteractionDomain {
        result: InteractionDomainActionResult,
    },
    /// Reply to [`Request::Observe`] (version 28).
    Observed {
        snapshot: ObserveSnapshot,
    },
    /// Reply to [`Request::Transact`] (version 28).
    Transact {
        result: TransactResult,
    },
    /// Reply to [`Request::GetConnectionState`] (version 28).
    ConnectionState {
        caps: ConnectionCapabilities,
        /// The connection's scope, re-resolved at request time.
        scope: Scope,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lease: Option<LeaseGrant>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<tessera_authority::authority::ActorSessionSnapshot>,
    },
    /// Reply to [`Request::CaptureOutput`]: the output's physical size and
    /// length of the sealed PNG memfd that immediately follows it.
    CaptureOutput {
        width: u32,
        height: u32,
        /// Byte length of the sealed PNG memfd that follows this metadata.
        png_bytes: u64,
    },
    CaptureInteractionDomain {
        capture: InteractionDomainCapture,
    },
    /// Reply to [`Request::CaptureWindow`] (version 26): the captured
    /// window's geometry metadata; the sealed PNG memfd follows immediately.
    CaptureWindow {
        capture: WindowCapture,
    },
    /// Reply to [`Request::ObserveInteractionDomain`].
    InteractionDomainObserved {
        observation: InteractionDomainObservation,
    },
    /// Reply to [`Request::ActInInteractionDomain`] when admitted and dispatched.
    ActorActionCommitted {
        receipt: ActorActionReceipt,
    },
    /// Reply to [`Request::ActInInteractionDomain`] when refused before
    /// producing any outbound input (ADR-0300, ADR-0301).
    ActorActionRefused {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        action_id: Option<u64>,
        refusal: ActorActionRefusal,
    },
    /// Reply to [`Request::ActInInteractionDomain`] when a failure occurred
    /// after partial outbound delivery; callers must not auto-retry and must
    /// re-observe or verify application state first (ADR-0301).
    ActorActionUncertain {
        action_id: u64,
        applied_count: u32,
        reason: String,
    },
    /// Reply to [`Request::LookupActorAction`] (ADR-0301).
    ActorActionDisposition {
        disposition: ActionDisposition,
    },
    /// Reply to [`Request::WaitForInteractionDomainChange`] (ADR-0301).
    InteractionDomainChangeWaited {
        outcome: ActorWaitOutcome,
    },
    /// Reply to [`Request::StreamOutputStart`]: the stream id and the
    /// output's physical size and pixel format at start time. When `format`
    /// is [`StreamPixelFormat::Dmabuf`] (version 25), the reply is followed
    /// immediately by `slots` fixed-size dmabuf descriptors on the blob
    /// channel (one `0xfd`-marked `SCM_RIGHTS` message per slot, each
    /// `slot_bytes` long with rows of `slot_stride` bytes); frames then
    /// reference slots by index and carry no descriptor.
    StreamOutputStarted {
        stream_id: u64,
        width: u32,
        height: u32,
        format: StreamPixelFormat,
        /// dmabuf slot count (version 25); absent on SHM streams.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        slots: Option<u32>,
        /// dmabuf slot row stride in bytes (version 25).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        slot_stride: Option<u32>,
        /// dmabuf slot byte length (version 25).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        slot_bytes: Option<u64>,
    },
    /// Reply to [`Request::StreamOutputStop`].
    StreamOutputStopped {
        stream_id: u64,
    },
    /// Reply to [`Request::StreamBufferRelease`] (version 25).
    StreamBufferReleased {
        stream_id: u64,
        slot: u32,
    },
    /// Reply to [`Request::CreateVirtualOutput`] (version 32, ADR-0186).
    VirtualOutputCreated {
        output: OutputInfo,
    },
    /// Reply to [`Request::ResizeVirtualOutput`] (version 32, ADR-0186).
    VirtualOutputResized {
        output: OutputInfo,
    },
    /// Reply to [`Request::DestroyVirtualOutput`] (version 32, ADR-0186).
    VirtualOutputDestroyed {
        connector: String,
    },
    /// Reply to [`Request::SetIdleInhibit`]: the inhibitor state this
    /// connection now holds.
    IdleInhibitSet {
        inhibited: bool,
    },
    /// Reply to [`Request::SimulateUserActivity`] (version 36): the
    /// compositor reset its idle timers.
    UserActivitySimulated,
    /// Reply to [`Request::PickTarget`] (ADR-0054): what the user picked,
    /// or [`PickResult::Cancelled`].
    Picked {
        result: PickResult,
    },
    /// Reply to [`Request::PickApp`]: the application id the user confirmed,
    /// or [`AppPickResult::Cancelled`].
    AppPicked {
        result: AppPickResult,
    },
    /// Reply to [`Request::PromptSecret`]: the secret the user confirmed,
    /// or [`SecretPromptResult::Cancelled`].
    SecretPrompted {
        result: SecretPromptResult,
    },
    /// Reply to [`Request::PickConfirm`]: the user's yes/no decision.
    ConfirmPicked {
        result: ConfirmPickResult,
    },
    /// Reply to [`Request::SetWallpaper`]: the wallpaper was decoded and
    /// swapped (an authoritative main-loop receipt).
    WallpaperSet {},
    LeaseRenewed {
        lease: LeaseGrant,
    },
    /// Acknowledgment of a queued [`Request::Do`].
    Ok,
    /// Reply to [`Request::Subscribe`]: events will now be pushed.
    Subscribed,
    /// Reply to [`Request::ListEntries`] (version 51, ADR-0340).
    Entries {
        entries: Vec<crate::entry::EntryDescriptor>,
    },
    /// Reply to [`Request::GetDesktopContext`] (version 51, ADR-0340).
    DesktopContext {
        context: crate::entry::DesktopContextSnapshot,
    },
    /// Reply to [`Request::InvokeEntry`] (version 51, ADR-0340).
    EntryResult {
        id: String,
        risk: crate::entry::EntryRisk,
        result: serde_json::Value,
    },
    /// An error servicing a request. The connection stays open unless the
    /// error is a protocol violation (wrong version, missing handshake).
    Error {
        message: String,
    },
}

impl std::fmt::Debug for Response {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let variant = match self {
            Self::Hello { .. } => "Hello",
            Self::Windows { .. } => "Windows",
            Self::DesktopControl { .. } => "DesktopControl",
            Self::Workspaces { .. } => "Workspaces",
            Self::Notifications { .. } => "Notifications",
            Self::Outputs { .. } => "Outputs",
            Self::Journal { .. } => "Journal",
            Self::EventPublished { .. } => "EventPublished",
            Self::InteractionDomains { .. } => "InteractionDomains",
            Self::AgentPrincipals { .. } => "AgentPrincipals",
            Self::AgentGrants { .. } => "AgentGrants",
            Self::AgentRegistered { .. } => "AgentRegistered",
            Self::ResourceGranted { .. } => "ResourceGranted",
            Self::ResourceGrantConsumed { .. } => "ResourceGrantConsumed",
            Self::ResourceGrantRevoked { .. } => "ResourceGrantRevoked",
            Self::Settings { .. } => "Settings",
            Self::SystemStatus { .. } => "SystemStatus",
            Self::FrameStats { .. } => "FrameStats",
            Self::Entries { .. } => "Entries",
            Self::DesktopContext { .. } => "DesktopContext",
            Self::EntryResult { .. } => "EntryResult",
            Self::FlightRecorderLease { .. } => "FlightRecorderLease",
            Self::FlightRecorderData { .. } => "FlightRecorderData",
            Self::SettingsApplied { .. } => "SettingsApplied",
            Self::InteractionDomain { .. } => "InteractionDomain",
            Self::Observed { .. } => "Observed",
            Self::Transact { .. } => "Transact",
            Self::ConnectionState { .. } => "ConnectionState",
            Self::CaptureOutput { .. } => "CaptureOutput",
            Self::CaptureInteractionDomain { .. } => "CaptureInteractionDomain",
            Self::CaptureWindow { .. } => "CaptureWindow",
            Self::InteractionDomainObserved { .. } => "InteractionDomainObserved",
            Self::ActorActionCommitted { .. } => "ActorActionCommitted",
            Self::ActorActionRefused { .. } => "ActorActionRefused",
            Self::ActorActionUncertain { .. } => "ActorActionUncertain",
            Self::ActorActionDisposition { .. } => "ActorActionDisposition",
            Self::InteractionDomainChangeWaited { .. } => "InteractionDomainChangeWaited",
            Self::StreamOutputStarted { .. } => "StreamOutputStarted",
            Self::StreamBufferReleased { .. } => "StreamBufferReleased",
            Self::StreamOutputStopped { .. } => "StreamOutputStopped",
            Self::VirtualOutputCreated { .. } => "VirtualOutputCreated",
            Self::VirtualOutputResized { .. } => "VirtualOutputResized",
            Self::VirtualOutputDestroyed { .. } => "VirtualOutputDestroyed",
            Self::IdleInhibitSet { .. } => "IdleInhibitSet",
            Self::UserActivitySimulated => "UserActivitySimulated",
            Self::Picked { .. } => "Picked",
            Self::AppPicked { .. } => "AppPicked",
            Self::SecretPrompted { .. } => "SecretPrompted",
            Self::ConfirmPicked { .. } => "ConfirmPicked",
            Self::WallpaperSet { .. } => "WallpaperSet",
            Self::LeaseRenewed { .. } => "LeaseRenewed",
            Self::Ok => "Ok",
            Self::Subscribed => "Subscribed",
            Self::Error { .. } => "Error",
        };
        formatter.write_str(variant)
    }
}

impl Response {
    /// Erase credentials and secrets retained by the sending side after the
    /// framed response has been serialized. Public clients still own any
    /// credential or secret they deliberately extract from a received
    /// response and must store or consume it under their own secret policy.
    pub fn zeroize_sensitive(&mut self) {
        use zeroize::Zeroize as _;
        match self {
            Self::Hello {
                agent:
                    Some(AgentIssued {
                        credential: Some(credential),
                        ..
                    }),
                ..
            }
            | Self::AgentRegistered { credential, .. } => credential.zeroize(),
            Self::SecretPrompted { result } => result.zeroize(),
            _ => {}
        }
    }
}

/// Per-stage frame execution timing in microseconds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FrameStageStats {
    /// Time from host dispatch return to render start in the submitting iteration.
    #[serde(default)]
    pub dispatch_to_render_us: u32,
    #[serde(default)]
    pub cursor_us: u32,
    #[serde(default)]
    pub shell_us: u32,
    #[serde(default)]
    pub acquire_us: u32,
    #[serde(default)]
    pub render_us: u32,
    #[serde(default)]
    pub submit_us: u32,
    #[serde(default)]
    pub commit_us: u32,
    #[serde(default)]
    pub sync_wait_us: u32,
}

/// One recorded slow frame whose execution exceeded the watchdog threshold.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SlowFrameEntry {
    #[serde(default)]
    pub since_start_ms: u64,
    #[serde(default)]
    pub budget_us: u32,
    #[serde(default)]
    pub total_us: u32,
    #[serde(default)]
    pub interval_us: u32,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub flags: String,
    #[serde(default)]
    pub stages: FrameStageStats,
}

/// Frame counts broken down by presentation/bypass path.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FramePathCounts {
    #[serde(default)]
    pub composited: u64,
    #[serde(default)]
    pub direct_scanout: u64,
    #[serde(default)]
    pub overlay: u64,
    #[serde(default)]
    pub underlay: u64,
    #[serde(default)]
    pub cursor_only: u64,
    #[serde(default)]
    pub other: u64,
}

/// Fixed-size rolling samples of one hardware timing metric.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FlipWindowStats {
    pub samples: u32,
    pub p99_us: u64,
    pub max_us: u64,
}

/// Latest hardware page flip observed for a DRM output.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OutputFlipSample {
    pub connector: String,
    pub crtc: u32,
    pub sequence: u32,
    /// Time from entering atomic commit to the kernel's flip timestamp.
    /// Absent when the DRM device cannot supply monotonic timestamps.
    pub commit_to_flip_us: Option<u64>,
    /// Time since the previous observed flip on this CRTC, including idle time.
    pub interval_us: Option<u64>,
    /// Kernel flip timestamp on CLOCK_MONOTONIC when the device supports it.
    #[serde(default)]
    pub flip_mono_us: Option<u64>,
    /// Most recent multi-vblank interval in this output's current history.
    /// Includes idle time between submissions.
    #[serde(default)]
    pub last_vblank_gap: Option<OutputVblankGap>,
    #[serde(default)]
    pub commit_to_flip: FlipWindowStats,
    #[serde(default)]
    pub intervals: FlipWindowStats,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OutputVblankGap {
    pub sequence: u32,
    pub vblanks: u32,
    pub interval_us: u64,
    pub flip_mono_us: Option<u64>,
}

/// Cumulative plane bypass rejection counts by reason since compositor startup.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PlaneRejectionStats {
    /// Active blocker holding a plausible fullscreen candidate off DirectScanout, if any.
    #[serde(default)]
    pub direct_current_block: Option<String>,
    #[serde(default)]
    pub direct: std::collections::BTreeMap<String, u64>,
    #[serde(default)]
    pub overlay: std::collections::BTreeMap<String, u64>,
    #[serde(default)]
    pub underlay: std::collections::BTreeMap<String, u64>,
}

/// Inventory after DRM discovery. Counts describe prerequisites, not TEST_ONLY success.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PlaneInventory {
    pub auxiliary: u32,
    pub below_primary: u32,
    pub underlay_capable: u32,
    pub nv12: u32,
    pub p010: u32,
}

/// Point-in-time rolling compositor frame-timing telemetry snapshot.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FrameStatsSnapshot {
    #[serde(default)]
    pub compositor_pid: u32,
    #[serde(default)]
    pub total_frames: u64,
    #[serde(default)]
    pub window_frames: u32,
    #[serde(default)]
    pub refresh_budget_us: u32,
    #[serde(default)]
    pub watchdog_budget_us: u32,
    #[serde(default)]
    pub budget_miss_frames: u64,
    #[serde(default)]
    pub stall_frames: u64,
    /// Cumulative presentation retries (e.g. transient KMS `EBUSY`).
    #[serde(default)]
    pub retry_frames: u64,
    /// Longest consecutive streak of untracked backend retries observed.
    #[serde(default)]
    pub max_retry_streak: u32,
    #[serde(default)]
    pub last_path: String,
    #[serde(default)]
    pub path_counts_total: FramePathCounts,
    #[serde(default)]
    pub path_counts_window: FramePathCounts,
    /// Cumulative plane bypass rejection breakdown. Absent on older compositors.
    #[serde(default)]
    pub plane_rejections: PlaneRejectionStats,
    /// Current inventory per physical source, separate from cumulative rejections.
    #[serde(default)]
    pub plane_inventory: std::collections::BTreeMap<String, PlaneInventory>,
    /// Rolling sums across acquired GPU targets. Absent on older compositors.
    #[serde(default)]
    pub damage_px_window: u64,
    #[serde(default)]
    pub repaint_px_window: u64,
    #[serde(default)]
    pub target_px_window: u64,
    #[serde(default)]
    pub avg_us: u32,
    #[serde(default)]
    pub p50_us: u32,
    #[serde(default)]
    pub p95_us: u32,
    #[serde(default)]
    pub p99_us: u32,
    #[serde(default)]
    pub max_us: u32,
    #[serde(default)]
    pub stage_avg: FrameStageStats,
    #[serde(default)]
    pub stage_max: FrameStageStats,
    #[serde(default)]
    pub recent_slow_frames: Vec<SlowFrameEntry>,
    #[serde(default)]
    pub output_flips: Vec<OutputFlipSample>,
}

#[cfg(test)]
mod proptest;
#[cfg(test)]
mod tests;
