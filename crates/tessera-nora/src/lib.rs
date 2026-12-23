//! Nora — First-party out-of-process AI desktop steward for Tessera (ADR-0341).
#![forbid(unsafe_code)]

pub mod planner;
pub mod policy;
pub mod session;
pub mod steward;

pub use planner::{
    LocalIntentProvider, NoraProvider, OpenAiCompatibleConfig, OpenAiCompatibleProvider,
    PlanOutcome, PlannedStep,
};
pub use policy::{NoraPolicy, PolicyDecision};
pub use session::{DEFAULT_MAX_HISTORY, NoraSession, TurnRecord};
pub use steward::{
    ConfirmationHandler, DesktopBackend, IpcBackend, StepExecution, StepStatus, Steward,
    StewardReport,
};
