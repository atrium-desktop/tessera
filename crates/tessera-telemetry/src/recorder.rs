//! Global zero-overhead-when-off Flight Recorder ring buffer and lease manager
//! (ADR-0329 `[INV-ARCH-184]`, `[INV-ARCH-185]`, `[INV-ARCH-186]`).

use crate::event::{EventKind, FlightEvent};
use crate::facets::Facet;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

/// Server-enforced upper bound on any live diagnostic lease (`[INV-ARCH-186]`).
pub const MAX_LEASE_DURATION_MS: u32 = 60_000;

/// Grace window after lease expiry during which a frozen snapshot remains
/// readable before the compositor reaps the ring buffer fail-closed.
pub const EXPIRED_GRACE_US: u64 = 5_000_000;

/// Default bounded ring-buffer capacity while a lease is armed (~512 KiB).
pub const DEFAULT_RING_CAPACITY: usize = 8192;

/// Global facet bitmask. Read via a single relaxed atomic load on every probe.
static ACTIVE_MASK: AtomicU32 = AtomicU32::new(0);

/// True while a session (either armed or frozen in its post-expiry grace
/// window) holds a ring buffer. Read via a single relaxed atomic load by
/// `expire_if_due` so idle frames perform zero locks.
static HAS_SESSION: AtomicBool = AtomicBool::new(false);

/// Monotonically increasing lease identifier generator.
static NEXT_LEASE_ID: AtomicU64 = AtomicU64::new(1);

/// Count of events dropped because `record()` encountered lock contention
/// (non-blocking `try_lock` failed) or ring capacity overflow.
static DROPPED_EVENTS: AtomicU64 = AtomicU64::new(0);

static RECORDER: Mutex<Option<ActiveSession>> = Mutex::new(None);

/// Optional trigger that turns the recorder into a rolling flight recorder:
/// it keeps rolling in memory until the trigger fires, then records trailing
/// context for `post_trigger_ms` before marking the snapshot ready.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FlightTrigger {
    /// Trigger on any multi-vblank gap >= `min_vblanks`.
    VblankGap { min_vblanks: u32 },
    /// Trigger on consecutive untracked retries >= `min_streak`.
    RetryStreak { min_streak: u32 },
    /// Trigger on client acquire-fence hold >= `min_ms`.
    AcquireHoldMs { min_ms: u32 },
    /// Trigger on any of: vblank gap >= 3, retry streak >= 3, or acquire hold >= 25 ms.
    AnyStutter,
}

impl FlightTrigger {
    fn matches(self, event: &FlightEvent) -> bool {
        match (self, event.kind) {
            (Self::VblankGap { min_vblanks }, EventKind::VblankGap) => event.d >= min_vblanks,
            (Self::RetryStreak { min_streak }, EventKind::Retry) => event.d >= min_streak,
            (Self::AcquireHoldMs { min_ms }, EventKind::AppPromote) => {
                event.a >= u64::from(min_ms) * 1_000_000
            }
            (Self::AnyStutter, EventKind::VblankGap) => event.d >= 3,
            (Self::AnyStutter, EventKind::Retry) => event.d >= 3,
            (Self::AnyStutter, EventKind::AppPromote) => event.a >= 25_000_000,
            _ => false,
        }
    }
}

/// Active lease receipt returned when a flight-recorder session starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlightLease {
    pub lease_id: u64,
    pub facets: u32,
    pub duration_ms: u32,
}

/// Snapshot exported over IPC when inspecting or stopping a flight-recorder lease.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlightSnapshot {
    pub lease_id: u64,
    pub facets: u32,
    pub started_mono_us: u64,
    /// End of the recorded interval. A later read cannot extend a frozen lease.
    pub snapshot_mono_us: u64,
    pub active: bool,
    pub triggered: bool,
    pub triggered_mono_us: Option<u64>,
    pub dropped_events: u64,
    pub events: Vec<FlightEvent>,
}

struct ActiveSession {
    lease_id: u64,
    facets: u32,
    started_mono_us: u64,
    expires_mono_us: u64,
    trigger: Option<FlightTrigger>,
    triggered_mono_us: Option<u64>,
    post_trigger_us: u64,
    capacity: usize,
    ring: VecDeque<FlightEvent>,
    evicted_events: u64,
}

impl ActiveSession {
    fn push(&mut self, event: FlightEvent) {
        if self.ring.len() >= self.capacity {
            self.ring.pop_front();
            self.evicted_events = self.evicted_events.saturating_add(1);
        }
        self.ring.push_back(event);
        if self.triggered_mono_us.is_none()
            && let Some(trigger) = self.trigger
            && trigger.matches(&event)
        {
            self.triggered_mono_us = Some(event.mono_us);
            let post_deadline = event.mono_us.saturating_add(self.post_trigger_us);
            if post_deadline < self.expires_mono_us {
                self.expires_mono_us = post_deadline;
            }
        }
    }
}

/// Current active facet bitmask (0 when disabled).
#[inline(always)]
#[must_use]
pub fn active_mask() -> u32 {
    ACTIVE_MASK.load(Ordering::Relaxed)
}

/// Fast-path probe gate (`[INV-ARCH-184]`).
///
/// Compiles to a single relaxed atomic load and bitmask test. Callers must
/// guard clock reads and payload construction behind this check.
#[inline(always)]
#[must_use]
pub fn is_enabled(facet: u32) -> bool {
    ACTIVE_MASK.load(Ordering::Relaxed) & facet != 0
}

/// Non-blocking hot-path event recording (`[INV-ARCH-185]`).
///
/// Never allocates, never formats strings, and never blocks on mutex
/// contention: if an IPC snapshot currently holds the lock, the event is
/// dropped and counted in `dropped_events`.
#[inline]
pub fn record(event: FlightEvent) {
    if !is_enabled(event.facet) {
        return;
    }
    let Ok(mut guard) = RECORDER.try_lock() else {
        DROPPED_EVENTS.fetch_add(1, Ordering::Relaxed);
        return;
    };
    let Some(session) = guard.as_mut() else {
        ACTIVE_MASK.store(0, Ordering::Release);
        HAS_SESSION.store(false, Ordering::Release);
        return;
    };
    if event.mono_us >= session.expires_mono_us {
        // Immediately disarm hot-path probes ([INV-ARCH-184]) while preserving
        // the frozen ring buffer for EXPIRED_GRACE_US so the client can read
        // the completed capture before expire_if_due reaps it.
        ACTIVE_MASK.store(0, Ordering::Release);
        return;
    }
    if session.facets & event.facet != 0 {
        session.push(event);
    }
}

/// Start (or replace) the active diagnostic lease with a server-capped deadline
/// (`[INV-ARCH-186]`). Returns `None` if `facets` contains no valid facet bits.
pub fn start_lease(
    facets: u32,
    duration_ms: u32,
    trigger: Option<FlightTrigger>,
    now_mono_us: u64,
) -> Option<FlightLease> {
    let clamped_facets = facets & Facet::ALL;
    if clamped_facets == 0 {
        return None;
    }
    let clamped_ms = duration_ms.clamp(100, MAX_LEASE_DURATION_MS);
    let lease_id = NEXT_LEASE_ID.fetch_add(1, Ordering::Relaxed);
    let expires_mono_us = now_mono_us.saturating_add(u64::from(clamped_ms) * 1_000);
    let session = ActiveSession {
        lease_id,
        facets: clamped_facets,
        started_mono_us: now_mono_us,
        expires_mono_us,
        trigger,
        triggered_mono_us: None,
        post_trigger_us: 1_000_000, // 1 s post-trigger context
        capacity: DEFAULT_RING_CAPACITY,
        ring: VecDeque::with_capacity(DEFAULT_RING_CAPACITY),
        evicted_events: 0,
    };

    if let Ok(mut guard) = RECORDER.lock() {
        DROPPED_EVENTS.store(0, Ordering::Relaxed);
        *guard = Some(session);
        HAS_SESSION.store(true, Ordering::Release);
        ACTIVE_MASK.store(clamped_facets, Ordering::Release);
    }
    Some(FlightLease {
        lease_id,
        facets: clamped_facets,
        duration_ms: clamped_ms,
    })
}

/// Disarm an active lease when its recording deadline elapses, and reap the
/// frozen ring buffer fail-closed once [`EXPIRED_GRACE_US`] has elapsed. Safe
/// to call from the frame loop; returns immediately with a single atomic load
/// when idle.
#[inline]
pub fn expire_if_due(now_mono_us: u64) {
    if !HAS_SESSION.load(Ordering::Relaxed) {
        return;
    }
    let Ok(mut guard) = RECORDER.try_lock() else {
        return;
    };
    let Some(session) = guard.as_ref() else {
        ACTIVE_MASK.store(0, Ordering::Release);
        HAS_SESSION.store(false, Ordering::Release);
        return;
    };
    if now_mono_us >= session.expires_mono_us {
        ACTIVE_MASK.store(0, Ordering::Release);
        if now_mono_us >= session.expires_mono_us.saturating_add(EXPIRED_GRACE_US) {
            *guard = None;
            HAS_SESSION.store(false, Ordering::Release);
        }
    }
}

/// Snapshot the active (or grace-window frozen) lease if `lease_id` matches
/// (or `0` for any session).
///
/// When `metadata_only` is true, returns header metadata (`active`,
/// `triggered`, `dropped_events`) with an empty `events` vector so polling
/// clients do not clone or serialize the full ring buffer.
///
/// When `stop` is true (or `!metadata_only` and the lease has already expired),
/// disarms the recorder and frees the ring buffer immediately.
pub fn snapshot_lease(
    lease_id: u64,
    stop: bool,
    metadata_only: bool,
    now_mono_us: u64,
) -> Option<FlightSnapshot> {
    let Ok(mut guard) = RECORDER.lock() else {
        return None;
    };
    let session = guard.as_ref()?;
    if lease_id != 0 && session.lease_id != lease_id {
        return None;
    }
    let expired = now_mono_us >= session.expires_mono_us;
    if expired {
        ACTIVE_MASK.store(0, Ordering::Release);
    }
    let reap = stop || (expired && !metadata_only);
    let dropped_contention = DROPPED_EVENTS.load(Ordering::Relaxed);

    let snapshot = FlightSnapshot {
        lease_id: session.lease_id,
        facets: session.facets,
        started_mono_us: session.started_mono_us,
        snapshot_mono_us: now_mono_us.min(session.expires_mono_us),
        active: !(stop || expired),
        triggered: session.triggered_mono_us.is_some(),
        triggered_mono_us: session.triggered_mono_us,
        dropped_events: dropped_contention.saturating_add(session.evicted_events),
        events: if metadata_only {
            Vec::new()
        } else {
            session.ring.iter().copied().collect()
        },
    };

    if reap {
        ACTIVE_MASK.store(0, Ordering::Release);
        *guard = None;
        HAS_SESSION.store(false, Ordering::Release);
    }
    Some(snapshot)
}

/// Stop an active (or grace-window frozen) lease (if `lease_id == 0` or
/// matches the session) and free its ring buffer immediately.
pub fn stop_lease(lease_id: u64) -> bool {
    let Ok(mut guard) = RECORDER.lock() else {
        return false;
    };
    let Some(session) = guard.as_ref() else {
        ACTIVE_MASK.store(0, Ordering::Release);
        HAS_SESSION.store(false, Ordering::Release);
        return false;
    };
    if lease_id != 0 && session.lease_id != lease_id {
        return false;
    }
    ACTIVE_MASK.store(0, Ordering::Release);
    *guard = None;
    HAS_SESSION.store(false, Ordering::Release);
    true
}
