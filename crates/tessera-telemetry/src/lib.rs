//! Native, zero-overhead-when-off Flight Recorder and diagnostic analyzers for
//! Tessera (ADR-0329).
//!
//! Hot-path probes gate behind [`is_enabled`], which compiles to a single
//! relaxed atomic bitmask test (`ACTIVE_MASK.load(Relaxed) & facet != 0`).
//! When no lease is active, the recorder holds no ring-buffer allocation and
//! performs zero clock reads, locks, or I/O.

pub mod analyze;
pub mod event;
pub mod facets;
pub mod fence;
pub mod recorder;

pub use analyze::{DiagnosisReport, Finding, Severity, diagnose_snapshot};
pub use event::{EventKind, FlightEvent, FramePathCode};
pub use facets::{DiagnosticProfile, Facet, format_facets, parse_facets_csv};
pub use recorder::{
    DEFAULT_RING_CAPACITY, FlightLease, FlightSnapshot, FlightTrigger, MAX_LEASE_DURATION_MS,
    active_mask, expire_if_due, is_enabled, record, snapshot_lease, start_lease, stop_lease,
};
