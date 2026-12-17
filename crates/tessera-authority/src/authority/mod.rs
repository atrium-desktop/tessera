//! Transport-neutral Actor authority primitives.
//!
//! This crate owns identities bound to live broker sessions, window
//! observation leases, optimistic action-transaction validation, transient
//! receipt recovery, and scoped change-wait primitives. It has no IPC,
//! Wayland, renderer, shell, or agent-runtime dependency. Transport adapters
//! serialize these values; the compositor main loop remains the only place
//! that may commit validated GUI actions.

mod capability;
mod desktop;
pub use desktop::{DESKTOP_CONTROL_LIMIT, DesktopLease};
mod identity;
mod observation;
mod policy;
mod receipt;
mod resource;
mod scope;
mod session;
mod wait;

pub use capability::{ActorCapability, AuthorizationDecision};
pub use identity::{ActorPrincipal, AgentIdentity, PairedAgent};
pub use observation::{
    ActorActionIntent, ActorActionReceipt, ActorActionRefusal, ActorBinding, ActorCoordinateSpace,
    ActorInputAction, CaptureImageMapping, DirectedSceneSnapshot, InteractionDomainObservation,
    MAX_COMMIT_TEXT_BYTES, ObservationLeaseRegistry, ObservationSnapshot, ObservationToken,
    ObservedSurfaceRecord, ObservedWindow, ResolvedActorAction, ValidatedActorAction,
};
pub use policy::{
    Action, AppIdentity, AuthorizationContext, ComponentId, DenyReason, DeviceClass,
    DomainSelector, GrantLifecycle, NotificationSelector, OutputSelector, Owner, PolicyDecision,
    PolicyEffect, PolicyEngine, PolicyRule, PolicySet, Principal, PromptKind, Resource,
    SettingNamespace, WindowSelector, WindowStateKind, WorkspaceSelector,
};
pub use receipt::{ActionDisposition, ActionDispositionRegistry, ActorActionKey};
pub use resource::{
    ActorResource, FilesystemAccess, ResourceGrant, ResourceGrantId, ResourceGrantRegistry,
};
pub use scope::ActorScope;
pub use session::{
    ActorSessionId, ActorSessionPolicy, ActorSessionRegistry, ActorSessionSnapshot,
    ActorSessionState,
};
pub use wait::{
    ActorChangeFact, ActorChangeLog, ActorWaitOutcome, ActorWaitPredicate, fact_matches_predicate,
};
