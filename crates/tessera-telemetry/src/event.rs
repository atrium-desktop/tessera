//! Compact, fixed-size binary flight-recorder events (ADR-0329).
//!
//! Every event is `Copy` and contains zero heap allocations or string fields so
//! hot-path probes on the `SCHED_RR` frame thread remain strictly bounded and
//! non-blocking (`[INV-ARCH-185]`).

use crate::facets::Facet;
use serde::{Deserialize, Serialize};

/// Presentation path encoded as a compact integer for binary events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub enum FramePathCode {
    Composited = 0,
    DirectScanout = 1,
    Overlay = 2,
    Underlay = 3,
    CursorOnly = 4,
    NoDamage = 5,
    Retry = 6,
    Other = 7,
}

impl FramePathCode {
    #[must_use]
    pub const fn from_u32(v: u32) -> Self {
        match v {
            0 => Self::Composited,
            1 => Self::DirectScanout,
            2 => Self::Overlay,
            3 => Self::Underlay,
            4 => Self::CursorOnly,
            5 => Self::NoDamage,
            6 => Self::Retry,
            _ => Self::Other,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Composited => "composited",
            Self::DirectScanout => "direct_scanout",
            Self::Overlay => "overlay",
            Self::Underlay => "underlay",
            Self::CursorOnly => "cursor_only",
            Self::NoDamage => "no_damage",
            Self::Retry => "retry",
            Self::Other => "other",
        }
    }
}

/// Strongly-typed event discriminator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    /// Event loop wait/wake (`a = timeout_us`, `b = waited_us`).
    WaitWake,
    /// Presentation retry (`a = backoff_us`, `d = streak`, `flags = bit0: backend_pending, bit1: downgraded_to_deadline`).
    Retry,
    /// Frame submitted (`a = total_us`, `b = interval_us`, `d = FramePathCode as u32`).
    FrameSubmitted,
    /// KMS multi-vblank gap observed (`a = interval_us`, `b = flip_sequence`, `c = commit_to_flip_us`, `d = vblanks`).
    VblankGap,
    /// Client staged DMA-BUF promoted (`a = held_ns`, `b = window_id`, `d = surface_id`, `flags = bit0: acquire_ready`).
    AppPromote,
    /// Visible DMA-BUF input. Window ID, modifier, scene slot, fourcc and root flag.
    DmabufInput,
}

/// Fixed-size, allocation-free binary telemetry record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlightEvent {
    /// `CLOCK_MONOTONIC` timestamp in microseconds.
    pub mono_us: u64,
    /// Facet bit that authorized this event.
    pub facet: u32,
    /// Event discriminator.
    pub kind: EventKind,
    /// Primary payload slot A (semantics defined by `kind`).
    pub a: u64,
    /// Primary payload slot B (semantics defined by `kind`).
    pub b: u64,
    /// Primary payload slot C (semantics defined by `kind`).
    pub c: u64,
    /// Secondary u32 slot (semantics defined by `kind`).
    pub d: u32,
    /// Bitflags (semantics defined by `kind`).
    pub flags: u32,
}

impl FlightEvent {
    /// A snapshot ordinal is deliberately local to one scene. Surface resource
    /// pointers and process credentials must never cross the diagnostic API.
    #[must_use]
    pub const fn dmabuf_input(
        mono_us: u64,
        window: u64,
        modifier: u64,
        slot: u64,
        fourcc: u32,
        root: bool,
    ) -> Self {
        Self {
            mono_us,
            facet: Facet::APP_FRAME,
            kind: EventKind::DmabufInput,
            a: window,
            b: modifier,
            c: slot,
            d: fourcc,
            flags: root as u32,
        }
    }

    #[must_use]
    pub const fn wait_wake(mono_us: u64, timeout_us: u64, waited_us: u64) -> Self {
        Self {
            mono_us,
            facet: Facet::PACING,
            kind: EventKind::WaitWake,
            a: timeout_us,
            b: waited_us,
            c: 0,
            d: 0,
            flags: 0,
        }
    }

    #[must_use]
    pub const fn retry(
        mono_us: u64,
        backoff_us: u64,
        streak: u32,
        backend_pending: bool,
        downgraded_to_deadline: bool,
    ) -> Self {
        let flags = (backend_pending as u32) | ((downgraded_to_deadline as u32) << 1);
        Self {
            mono_us,
            facet: Facet::PACING,
            kind: EventKind::Retry,
            a: backoff_us,
            b: 0,
            c: 0,
            d: streak,
            flags,
        }
    }

    #[must_use]
    pub const fn frame_submitted(
        mono_us: u64,
        total_us: u64,
        interval_us: u64,
        path: FramePathCode,
    ) -> Self {
        Self {
            mono_us,
            facet: Facet::SCANOUT,
            kind: EventKind::FrameSubmitted,
            a: total_us,
            b: interval_us,
            c: 0,
            d: path as u32,
            flags: 0,
        }
    }

    #[must_use]
    pub const fn vblank_gap(
        mono_us: u64,
        interval_us: u64,
        flip_sequence: u64,
        commit_to_flip_us: u64,
        vblanks: u32,
    ) -> Self {
        Self {
            mono_us,
            facet: Facet::SCANOUT,
            kind: EventKind::VblankGap,
            a: interval_us,
            b: flip_sequence,
            c: commit_to_flip_us,
            d: vblanks,
            flags: 0,
        }
    }

    #[must_use]
    pub const fn app_promote(
        mono_us: u64,
        held_ns: u64,
        window_id: u64,
        surface_id: u32,
        acquire_ready: bool,
    ) -> Self {
        Self {
            mono_us,
            facet: Facet::APP_FRAME,
            kind: EventKind::AppPromote,
            a: held_ns,
            b: window_id,
            c: 0,
            d: surface_id,
            flags: acquire_ready as u32,
        }
    }
}
