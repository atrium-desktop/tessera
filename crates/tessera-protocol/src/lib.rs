//! Versioned Tessera wire schema and audit vocabulary. No sockets or persistence.
#![forbid(unsafe_code)]
pub mod entry;
pub mod journal;
pub mod schema;

pub use entry::{
    DesktopContextSnapshot, EntryCall, EntryDescriptor, EntryKind, EntryQuery, EntryRisk,
    catalog as entry_catalog, decode_entry, descriptor as entry_descriptor,
    required_actor_capability as entry_required_actor_capability,
};
pub use tessera_authority::authority::{
    Action, ActorPrincipal, ActorResource, ActorSessionId, ActorSessionPolicy,
    ActorSessionSnapshot, ActorSessionState, AppIdentity, AuthorizationContext, ComponentId,
    DenyReason, DeviceClass, DomainSelector, FilesystemAccess, GrantLifecycle,
    NotificationSelector, OutputSelector, Owner, PolicyDecision, PolicyEffect, PolicyEngine,
    PolicyRule, PolicySet, Principal, PromptKind, Resource, ResourceGrant, ResourceGrantId,
    SettingNamespace, WindowSelector, WindowStateKind, WorkspaceSelector,
};

pub use journal::{
    ActorSessionAuditAction, AgentAuthAction, AuditedCommand, AuditedInputAction,
    CapabilityUseAction, Effect, EventTopic, GrantPersistence, JournalEntry, JournalMutation,
    JournalSnapshot, Origin, ResourceGrantAttemptAction, ResourceGrantAuditAction, ResourceKind,
    audit_actor_input_actions, audit_input_actions,
};
pub use schema::{
    ActionDisposition, ActorActionIntent, ActorActionKey, ActorActionReceipt, ActorActionRefusal,
    ActorCapability, ActorChangeFact, ActorCoordinateSpace, ActorInputAction, ActorWaitOutcome,
    ActorWaitPredicate, AgentGrantDecision, AgentGrantInfo, AgentHello, AgentIssued,
    AgentPrincipalInfo, AppPickResult, AuthorizationDecision, CAST_VIDEO_SETTINGS_VERSION,
    COMPUTER_USE_MIN_PROTOCOL_VERSION, CaptureImageMapping, Command, CommandScopePolicy,
    ConfirmPickResult, ConnectionCapabilities, DESKTOP_CONTROL_VERSION, DesktopAction,
    DesktopObservation, DesktopReport, DesktopState, DirectedSceneSnapshot, Event, FlipWindowStats,
    FramePathCounts, FrameStageStats, FrameStatsSnapshot, InteractionDomainAction,
    InteractionDomainActionResult, InteractionDomainCapture, InteractionDomainObservation,
    JournalCursor, LOCAL_AGENT_ADMIN_SCOPE, LOCAL_IDLE_SCOPE, LOCAL_INTERACTION_DOMAIN_ADMIN_SCOPE,
    LOCAL_NORA_SCOPE, LOCAL_OWNER_ADMIN_SCOPE, LOCAL_PORTAL_SCOPE, LOCAL_SETTINGS_SCOPE,
    LOCAL_SHELL_SCOPE, LeaseGrant, LeaseRequest, MAX_TRANSACT_OPS, ObservationSnapshot,
    ObservationToken, ObserveSnapshot, ObservedSurfaceRecord, ObservedWindow, OutputFlipSample,
    OutputInfo, OutputKind, OutputRole, OutputScanoutStatus, OutputVrrStatus, PROTOCOL_VERSION,
    PickKind, PickResult, PlaneInventory, PlaneRejectionStats, Request, ResolvedActorAction,
    Response, SOUND_SETTINGS_VERSION, Scope, SecretPromptResult, SettingsAction, SettingsReceipt,
    SettingsSnapshot, SlowFrameEntry, StreamCursorMode, StreamPixelFormat, StreamTarget,
    SystemAction, SystemStatus, TransactOp, TransactOpResult, TransactPrecondition,
    TransactReceipt, TransactResult, UNIFIED_ENTRY_VERSION, VirtualOutputSpec,
    WORKSPACE_AUTHORITY_VERSION, WORKSPACE_INPUT_MIN_PROTOCOL_VERSION, WindowCapture,
    check_settings_version, settings_action_capability, system_action_capability,
};
