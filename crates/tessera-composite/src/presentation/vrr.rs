//! Adaptive-sync (VRR) policy per output (ADR-0272).
//!
//! VRR helps when one client paces the output at its own rate (a game, a
//! video) and hurts on an ordinary desktop: a mostly static scene lets the
//! refresh rate fall to the panel's floor, where some panels (notably OLED)
//! flicker or shift gamma, and pointer motion becomes uneven. `Automatic`
//! therefore follows the same stable signal as the connector content type:
//! a fullscreen window owning the output. It deliberately ignores the
//! direct-scanout decision, which flips whenever the cursor or chrome
//! appears.

use std::time::{Duration, Instant};

use tessera_desktop::output::VrrMode;
use tessera_primitives::ContentType;

/// Minimum interval between cursor-only atomic commits on a VRR-engaged output
/// (~60 Hz cap so high-polling-rate mice never spike a 144/240 Hz panel).
const MIN_VRR_CURSOR_INTERVAL: Duration = Duration::from_millis(16);
/// Upper bound on VRR cursor-only throttling (~24 Hz floor so pointer motion
/// never stalls during low-framerate scenes).
const MAX_VRR_CURSOR_INTERVAL: Duration = Duration::from_millis(42);
/// Active-client freshness window: content intervals older than this treat the
/// client as paused/idle and cap cursor commits at `MIN_VRR_CURSOR_INTERVAL`.
const ACTIVE_CLIENT_WINDOW: Duration = Duration::from_millis(250);
/// Plausible single-frame client interval range for cadence smoothing (4–250 Hz).
const MIN_SAMPLED_CLIENT_INTERVAL: Duration = Duration::from_millis(4);

/// Whether a cursor-only commit should be issued immediately or deferred to
/// avoid driving refresh-rate spikes on a VRR-engaged output (ADR-0272).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorCommitDecision {
    /// Issue the cursor-only atomic commit now.
    CommitNow,
    /// Defer the cursor-only commit. When `Some(deadline)`, wake and commit
    /// the latest cursor position once `deadline` elapses; when `None`, an
    /// in-flight content flip will carry or wake the cursor update.
    Defer(Option<Instant>),
}

/// Pure cadence tracker for pacing cursor-only commits on both fixed-refresh
/// and VRR outputs (ADR-0272).
///
/// Defers concurrent cursor-only commits while a primary content flip is in
/// flight, paces fixed-refresh outputs to the display's refresh interval so
/// high-polling-rate mice never flood the kernel with superfluous atomic
/// commits, and tracks client cadence under VRR.
#[derive(Debug, Default, Clone)]
pub struct VrrCursorThrottle {
    last_content_present_at: Option<Instant>,
    smoothed_content_interval: Option<Duration>,
    last_cursor_commit_at: Option<Instant>,
}

impl VrrCursorThrottle {
    /// Record a non-cursor content presentation so the throttle tracks the
    /// client's recent frame rate.
    pub fn note_content_present(&mut self, now: Instant) {
        if let Some(previous) = self.last_content_present_at {
            let gap = now.saturating_duration_since(previous);
            if gap >= MIN_SAMPLED_CLIENT_INTERVAL && gap <= ACTIVE_CLIENT_WINDOW {
                self.smoothed_content_interval = Some(match self.smoothed_content_interval {
                    Some(prev) => {
                        // 75/25 exponential smoothing resists single-frame jitter.
                        let nanos = (prev.as_nanos() * 3 + gap.as_nanos()) / 4;
                        Duration::from_nanos(nanos.min(u128::from(u64::MAX)) as u64)
                    }
                    None => gap,
                });
            }
        }
        self.last_content_present_at = Some(now);
        // A primary commit already refreshed the output (with the cursor
        // state included), so anchor cursor pacing to it as well.
        self.last_cursor_commit_at = Some(now);
    }

    /// Record that a cursor-only commit succeeded at `now`.
    pub fn note_cursor_commit(&mut self, now: Instant) {
        self.last_cursor_commit_at = Some(now);
    }

    /// Decide whether a cursor-only commit may proceed at `now`.
    ///
    /// - When a content flip is already in flight (`content_flip_in_flight`),
    ///   always defer to its completion wake (`Defer(None)`) rather than
    ///   issuing a concurrent cursor-only atomic commit that contends for the
    ///   CRTC's kernel modeset lock (a primary source of 100–500 ms DRM stalls
    ///   when CPU load starves kernel commit workers).
    /// - On fixed-refresh outputs (`!vrr_engaged`), pace cursor-only commits
    ///   to `refresh_interval` so high-polling-rate mice (1000–4000 Hz)
    ///   coalesce to at most one DRM atomic commit per physical panel refresh
    ///   instead of flooding the kernel with superfluous commits.
    /// - On VRR-engaged outputs (`vrr_engaged`), pace to the smoothed client
    ///   cadence clamped to `MIN_VRR_CURSOR_INTERVAL..=MAX_VRR_CURSOR_INTERVAL`.
    pub fn allow_cursor_only_commit(
        &self,
        now: Instant,
        vrr_engaged: bool,
        content_flip_in_flight: bool,
        refresh_interval: Duration,
    ) -> CursorCommitDecision {
        if content_flip_in_flight {
            return CursorCommitDecision::Defer(None);
        }
        let min_interval = if vrr_engaged {
            let client_active = self
                .last_content_present_at
                .is_some_and(|at| now.saturating_duration_since(at) <= ACTIVE_CLIENT_WINDOW);
            if client_active {
                self.smoothed_content_interval
                    .unwrap_or(MIN_VRR_CURSOR_INTERVAL)
                    .clamp(MIN_VRR_CURSOR_INTERVAL, MAX_VRR_CURSOR_INTERVAL)
            } else {
                MIN_VRR_CURSOR_INTERVAL
            }
        } else {
            if refresh_interval.is_zero() {
                return CursorCommitDecision::CommitNow;
            }
            refresh_interval
        };
        let Some(last) = self.last_cursor_commit_at else {
            return CursorCommitDecision::CommitNow;
        };
        let elapsed = now.saturating_duration_since(last);
        if elapsed >= min_interval {
            CursorCommitDecision::CommitNow
        } else {
            CursorCommitDecision::Defer(Some(last + min_interval))
        }
    }
}

/// Whether `output` should run with adaptive sync. `fullscreen_owner` is the
/// content type of the fullscreen window owning the output, or `None` when
/// no window owns it.
pub fn vrr_wanted(mode: VrrMode, capable: bool, fullscreen_owner: Option<ContentType>) -> bool {
    capable
        && match mode {
            VrrMode::Off => false,
            VrrMode::On => true,
            // A fullscreen still image would only drop the panel to its
            // low-refresh floor; everything else that owns an output paces it.
            VrrMode::Automatic => {
                fullscreen_owner.is_some_and(|content| content != ContentType::Photo)
            }
        }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_inv_arch_168_vrr_policy_across_modes_and_content() {
        let owners = [
            None,
            Some(ContentType::None),
            Some(ContentType::Photo),
            Some(ContentType::Video),
            Some(ContentType::Game),
        ];
        for owner in owners {
            // Never on an incapable connector, whatever the policy.
            for mode in [VrrMode::Off, VrrMode::On, VrrMode::Automatic] {
                assert!(!vrr_wanted(mode, false, owner), "{mode:?} {owner:?}");
            }
            assert!(!vrr_wanted(VrrMode::Off, true, owner));
            assert!(vrr_wanted(VrrMode::On, true, owner));
        }
        // Automatic: the plain desktop stays fixed-rate...
        assert!(!vrr_wanted(VrrMode::Automatic, true, None));
        // ...a fullscreen owner engages it, declared type or not...
        assert!(vrr_wanted(
            VrrMode::Automatic,
            true,
            Some(ContentType::None)
        ));
        assert!(vrr_wanted(
            VrrMode::Automatic,
            true,
            Some(ContentType::Video)
        ));
        assert!(vrr_wanted(
            VrrMode::Automatic,
            true,
            Some(ContentType::Game)
        ));
        // ...except a still image, which would only sink to the panel floor.
        assert!(!vrr_wanted(
            VrrMode::Automatic,
            true,
            Some(ContentType::Photo)
        ));
    }

    #[test]
    fn cursor_throttle_paces_fixed_refresh_and_vrr_and_defers_mid_flip() {
        let mut throttle = VrrCursorThrottle::default();
        let t0 = Instant::now();
        let refresh_120hz = Duration::from_micros(8_333);

        // Mid-flip cursor-only commits always defer to the flip completion wake
        // (both fixed-refresh and VRR) to avoid contending on the CRTC atomic lock.
        assert_eq!(
            throttle.allow_cursor_only_commit(t0, false, true, refresh_120hz),
            CursorCommitDecision::Defer(None)
        );
        assert_eq!(
            throttle.allow_cursor_only_commit(t0, true, true, refresh_120hz),
            CursorCommitDecision::Defer(None)
        );

        // First fixed-refresh cursor commit proceeds immediately.
        assert_eq!(
            throttle.allow_cursor_only_commit(t0, false, false, refresh_120hz),
            CursorCommitDecision::CommitNow
        );
        throttle.note_cursor_commit(t0);

        // 1 ms later (1000 Hz mouse poll) on a 120 Hz fixed-refresh panel:
        // deferred until t0 + 8.333 ms instead of flooding DRM atomic_commit.
        assert_eq!(
            throttle.allow_cursor_only_commit(
                t0 + Duration::from_millis(1),
                false,
                false,
                refresh_120hz,
            ),
            CursorCommitDecision::Defer(Some(t0 + refresh_120hz))
        );
        // Once one refresh interval elapses, the next cursor commit proceeds.
        assert_eq!(
            throttle.allow_cursor_only_commit(t0 + refresh_120hz, false, false, refresh_120hz),
            CursorCommitDecision::CommitNow
        );

        // Track a 30 fps client (~33 ms interval) under VRR.
        let t1 = t0 + Duration::from_millis(33);
        let t2 = t1 + Duration::from_millis(33);
        throttle.note_content_present(t0);
        throttle.note_content_present(t1);
        throttle.note_content_present(t2);

        // 10 ms after content present: deferred until t2 + 33 ms.
        assert_eq!(
            throttle.allow_cursor_only_commit(
                t2 + Duration::from_millis(10),
                true,
                false,
                refresh_120hz,
            ),
            CursorCommitDecision::Defer(Some(t2 + Duration::from_millis(33)))
        );
        // Once the client's cadence elapses, the cursor commits and updates its anchor.
        let t3 = t2 + Duration::from_millis(33);
        assert_eq!(
            throttle.allow_cursor_only_commit(t3, true, false, refresh_120hz),
            CursorCommitDecision::CommitNow
        );
        throttle.note_cursor_commit(t3);

        // Very low client cadence (e.g. 10 fps / 100 ms) is clamped to the 42 ms floor.
        let mut slow = VrrCursorThrottle::default();
        slow.note_content_present(t0);
        slow.note_content_present(t0 + Duration::from_millis(100));
        assert_eq!(
            slow.allow_cursor_only_commit(
                t0 + Duration::from_millis(110),
                true,
                false,
                refresh_120hz,
            ),
            CursorCommitDecision::Defer(Some(t0 + Duration::from_millis(142)))
        );

        // Once the client pauses (>250 ms idle), cursor pacing relaxes to 16 ms (~60 Hz cap).
        let idle = t0 + Duration::from_millis(500);
        assert_eq!(
            slow.allow_cursor_only_commit(idle, true, false, refresh_120hz),
            CursorCommitDecision::CommitNow
        );
        slow.note_cursor_commit(idle);
        assert_eq!(
            slow.allow_cursor_only_commit(
                idle + Duration::from_millis(5),
                true,
                false,
                refresh_120hz,
            ),
            CursorCommitDecision::Defer(Some(idle + Duration::from_millis(16)))
        );
    }
}
