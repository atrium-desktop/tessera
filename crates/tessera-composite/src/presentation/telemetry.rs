//! Zero-allocation frame profiling and ring-buffered presentation telemetry.
//!
//! Every frame records a compact, stack-allocated [`FrameProfile`] containing
//! total execution time, inter-frame interval, per-stage microsecond breakdown,
//! presentation path, and diagnostic flags. [`FrameTelemetry`] retains a fixed
//! ring of recent frames (for live P50/P95/P99 and refresh-budget miss rates,
//! closing the blind spot between one refresh interval and the watchdog
//! threshold) plus a bounded ring of slow-frame snapshots for post-hoc
//! attribution.

use std::fmt;
use std::time::Duration;

/// Number of recent frames retained for rolling percentile and stage statistics.
pub const FRAME_WINDOW_CAPACITY: usize = 256;

/// Number of recent slow frames (exceeding the watchdog budget) retained in
/// memory for live IPC inspection.
pub const SLOW_FRAME_CAPACITY: usize = 16;

/// Convert a [`Duration`] to saturating `u32` microseconds (capped at ~4294s).
#[inline]
pub fn duration_to_us(duration: Duration) -> u32 {
    duration.as_micros().min(u32::MAX as u128) as u32
}

/// High-level presentation path taken by a frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FramePath {
    /// Full or partial GPU compositing into a compositor render target.
    #[default]
    Composited,
    /// Client dmabuf bypassed GPU compositing onto the primary KMS plane.
    DirectScanout,
    /// Composited primary plane paired with a hardware KMS overlay plane.
    Overlay,
    /// Composited primary plane paired with a hardware KMS video underlay plane.
    Underlay,
    /// No visible damage; no new frame submitted.
    NoDamage,
    /// Hardware cursor plane update only.
    CursorOnly,
    /// Transient acquire/commit failure; frame will be retried.
    Retry,
}

impl FramePath {
    /// One frame may submit several output groups. Report a stable auxiliary
    /// path independent of group order, matching the aggregate commit rule.
    pub fn note_aux_commit(&mut self, underlay: bool) {
        if underlay {
            *self = Self::Underlay;
        } else if *self != Self::Underlay {
            *self = Self::Overlay;
        }
    }

    /// Stable lowercase identifier for logs and IPC snapshots.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Composited => "composited",
            Self::DirectScanout => "direct_scanout",
            Self::Overlay => "overlay",
            Self::Underlay => "underlay",
            Self::NoDamage => "no_damage",
            Self::CursorOnly => "cursor_only",
            Self::Retry => "retry",
        }
    }
}

impl fmt::Display for FramePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Compact bitset of diagnostic conditions observed during a frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameFlags(u16);

impl FrameFlags {
    /// No flags set.
    pub const NONE: Self = Self(0);
    /// The frame performed a full-output repaint rather than partial damage.
    pub const DAMAGE_FULL: Self = Self(1 << 0);
    /// The frame ran a backdrop capture/blur pass beneath frosted/glass chrome.
    pub const HAD_BACKDROP: Self = Self(1 << 1);
    /// The frame performed a screenshot or stream capture readback/blit.
    pub const HAD_CAPTURE: Self = Self(1 << 2);
    /// The frame synchronously waited on one or more GPU/KMS fences.
    pub const HAD_SYNC_WAIT: Self = Self(1 << 3);
    /// The frame escalated to a full Vulkan `device.wait_idle()`.
    pub const HAD_WAIT_IDLE: Self = Self(1 << 4);
    /// Active compositor animation was running during this frame.
    pub const ANIMATING: Self = Self(1 << 5);

    /// Construct from raw bits.
    #[inline]
    pub const fn from_bits(bits: u16) -> Self {
        Self(bits)
    }

    /// Raw bit representation.
    #[inline]
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// Return `true` if all bits in `other` are set.
    #[inline]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// Set all bits in `other`.
    #[inline]
    pub fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }

    /// Return the union of `self` and `other`.
    #[inline]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Return `true` when no flags are set.
    #[inline]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl fmt::Display for FrameFlags {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_empty() {
            return f.write_str("none");
        }
        let entries = [
            (Self::DAMAGE_FULL, "damage_full"),
            (Self::HAD_BACKDROP, "backdrop"),
            (Self::HAD_CAPTURE, "capture"),
            (Self::HAD_SYNC_WAIT, "sync_wait"),
            (Self::HAD_WAIT_IDLE, "wait_idle"),
            (Self::ANIMATING, "animating"),
        ];
        let mut first = true;
        for (flag, name) in entries {
            if self.contains(flag) {
                if !first {
                    f.write_str(",")?;
                }
                f.write_str(name)?;
                first = false;
            }
        }
        Ok(())
    }
}

/// Per-stage microsecond breakdown of a single frame's execution.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameStages {
    /// From host dispatch return to render start in the submitting iteration.
    /// Excluded from render execution time.
    pub dispatch_to_render_us: u32,
    /// Hardware cursor plane preparation and commit.
    pub cursor_us: u32,
    /// Shell UI tick, layout, and draw-list submission.
    pub shell_us: u32,
    /// Render target acquisition (`begin_frame`).
    pub acquire_us: u32,
    /// Scene/client compositing, backdrop capture/blur, and shadow recording.
    pub render_us: u32,
    /// GPU command submission (`frame.submit`) and dmabuf export.
    pub submit_us: u32,
    /// Display presentation (`atomic_commit` / `present`).
    pub commit_us: u32,
    /// Synchronous waits (`fence.wait_all`, `device.wait_idle`, capture readback).
    pub sync_wait_us: u32,
}

impl FrameStages {
    /// Sum of all attributed stages (saturating).
    #[inline]
    pub const fn attributed_sum_us(&self) -> u32 {
        self.cursor_us
            .saturating_add(self.shell_us)
            .saturating_add(self.acquire_us)
            .saturating_add(self.render_us)
            .saturating_add(self.submit_us)
            .saturating_add(self.commit_us)
            .saturating_add(self.sync_wait_us)
    }

    /// Time in `total_us` not accounted for by any named stage.
    #[inline]
    pub const fn unattributed_us(&self, total_us: u32) -> u32 {
        total_us.saturating_sub(self.attributed_sum_us())
    }
}

/// Physical pixel counts for acquired render targets. Direct scanout and
/// plane-only flips have no target and contribute zero to all three counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FramePixels {
    pub damage: u64,
    pub repaint: u64,
    pub target: u64,
}

impl FramePixels {
    pub fn accumulate(&mut self, sample: Self) {
        self.damage = self.damage.saturating_add(sample.damage);
        self.repaint = self.repaint.saturating_add(sample.repaint);
        self.target = self.target.saturating_add(sample.target);
    }
}

/// Complete, zero-allocation timing profile of one rendered/presented frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameProfile {
    pub pixels: FramePixels,
    /// Total wall-clock execution time of `render_and_present` in microseconds.
    pub total_us: u32,
    /// Wall-clock interval since the previous render start in microseconds.
    pub interval_us: u32,
    /// Per-stage breakdown in microseconds.
    pub stages: FrameStages,
    /// Presentation path taken by this frame.
    pub path: FramePath,
    /// Diagnostic flags set during this frame.
    pub flags: FrameFlags,
}

impl fmt::Display for FrameProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = &self.stages;
        let other_us = s.unattributed_us(self.total_us);
        write!(
            f,
            "total={:.1}ms dispatch_to_render={:.1}ms [cursor={:.1}ms shell={:.1}ms acquire={:.1}ms render={:.1}ms submit={:.1}ms commit={:.1}ms sync_wait={:.1}ms other={:.1}ms] path={} flags={}",
            self.total_us as f64 / 1000.0,
            s.dispatch_to_render_us as f64 / 1000.0,
            s.cursor_us as f64 / 1000.0,
            s.shell_us as f64 / 1000.0,
            s.acquire_us as f64 / 1000.0,
            s.render_us as f64 / 1000.0,
            s.submit_us as f64 / 1000.0,
            s.commit_us as f64 / 1000.0,
            s.sync_wait_us as f64 / 1000.0,
            other_us as f64 / 1000.0,
            self.path,
            self.flags,
        )
    }
}

/// A recorded slow frame whose execution exceeded the watchdog budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlowFrameRecord {
    /// Monotonic milliseconds elapsed since compositor startup.
    pub since_start_ms: u64,
    /// Watchdog budget in microseconds that was exceeded.
    pub budget_us: u32,
    /// Detailed frame profile.
    pub profile: FrameProfile,
}

/// Frame counts broken down by presentation/bypass path.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FramePathCounts {
    /// GPU composited frames without hardware plane offload.
    pub composited: u64,
    /// Full-output direct scanout frames bypassing GPU composition.
    pub direct_scanout: u64,
    /// Frames presenting a client on a hardware KMS overlay plane.
    pub overlay: u64,
    /// Frames presenting a client on a hardware KMS underlay plane.
    pub underlay: u64,
    /// Hardware cursor-only commits.
    pub cursor_only: u64,
    /// Other outcomes recorded (e.g. stalled `no_damage` or `retry`).
    pub other: u64,
}

impl FramePathCounts {
    /// Increment the counter corresponding to `path`.
    #[inline]
    pub fn increment(&mut self, path: FramePath) {
        match path {
            FramePath::Composited => self.composited = self.composited.saturating_add(1),
            FramePath::DirectScanout => {
                self.direct_scanout = self.direct_scanout.saturating_add(1);
            }
            FramePath::Overlay => self.overlay = self.overlay.saturating_add(1),
            FramePath::Underlay => self.underlay = self.underlay.saturating_add(1),
            FramePath::CursorOnly => self.cursor_only = self.cursor_only.saturating_add(1),
            FramePath::NoDamage | FramePath::Retry => {
                self.other = self.other.saturating_add(1);
            }
        }
    }
}

/// Aggregated snapshot produced by [`FrameTelemetry::summary`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameTelemetrySummary {
    /// Total frames recorded since compositor startup.
    pub total_frames: u64,
    /// Number of frames in the rolling window (`<= FRAME_WINDOW_CAPACITY`).
    pub window_frames: u32,
    /// Configured refresh budget in microseconds (e.g. `8333` at 120 Hz).
    pub refresh_budget_us: u32,
    /// Configured watchdog stall threshold in microseconds (`0` if disabled).
    pub watchdog_budget_us: u32,
    /// Total frames whose execution exceeded `refresh_budget_us`.
    pub budget_miss_frames: u64,
    /// Total frames whose execution exceeded `watchdog_budget_us`.
    pub stall_frames: u64,
    /// Presentation path taken by the most recently recorded frame.
    pub last_path: FramePath,
    /// Cumulative frame counts by presentation/bypass path since startup.
    pub path_counts_total: FramePathCounts,
    /// Rolling-window frame counts by presentation/bypass path.
    pub path_counts_window: FramePathCounts,
    pub pixels_window: FramePixels,
    /// Rolling-window average total frame execution time in microseconds.
    pub avg_us: u32,
    /// Rolling-window 50th percentile execution time in microseconds.
    pub p50_us: u32,
    /// Rolling-window 95th percentile execution time in microseconds.
    pub p95_us: u32,
    /// Rolling-window 99th percentile execution time in microseconds.
    pub p99_us: u32,
    /// Rolling-window maximum execution time in microseconds.
    pub max_us: u32,
    /// Rolling-window per-stage averages in microseconds.
    pub stage_avg: FrameStages,
    /// Rolling-window per-stage maximums in microseconds.
    pub stage_max: FrameStages,
    /// Recent slow frames in chronological order (oldest first).
    pub recent_slow_frames: Vec<SlowFrameRecord>,
}

/// Fixed-capacity ring-buffered frame telemetry collector.
///
/// Zero heap allocation on [`Self::record`]; safe to update on the realtime
/// frame thread on every frame.
#[derive(Debug)]
pub struct FrameTelemetry {
    window: [FrameProfile; FRAME_WINDOW_CAPACITY],
    window_len: usize,
    window_next: usize,
    slow_frames: [Option<SlowFrameRecord>; SLOW_FRAME_CAPACITY],
    slow_len: usize,
    slow_next: usize,
    total_frames: u64,
    budget_miss_frames: u64,
    stall_frames: u64,
    last_path: FramePath,
    path_counts_total: FramePathCounts,
}

impl Default for FrameTelemetry {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameTelemetry {
    /// Create an empty telemetry collector with preallocated fixed rings.
    pub const fn new() -> Self {
        Self {
            window: [FrameProfile {
                pixels: FramePixels {
                    damage: 0,
                    repaint: 0,
                    target: 0,
                },
                total_us: 0,
                interval_us: 0,
                stages: FrameStages {
                    cursor_us: 0,
                    shell_us: 0,
                    acquire_us: 0,
                    render_us: 0,
                    submit_us: 0,
                    commit_us: 0,
                    sync_wait_us: 0,
                    dispatch_to_render_us: 0,
                },
                path: FramePath::Composited,
                flags: FrameFlags::NONE,
            }; FRAME_WINDOW_CAPACITY],
            window_len: 0,
            window_next: 0,
            slow_frames: [None; SLOW_FRAME_CAPACITY],
            slow_len: 0,
            slow_next: 0,
            total_frames: 0,
            budget_miss_frames: 0,
            stall_frames: 0,
            last_path: FramePath::Composited,
            path_counts_total: FramePathCounts {
                composited: 0,
                direct_scanout: 0,
                overlay: 0,
                underlay: 0,
                cursor_only: 0,
                other: 0,
            },
        }
    }

    /// Record one completed frame. Returns `Some(SlowFrameRecord)` if the frame
    /// exceeded `watchdog_budget_us` (when `watchdog_budget_us > 0`).
    pub fn record(
        &mut self,
        profile: FrameProfile,
        refresh_budget_us: u32,
        watchdog_budget_us: u32,
        since_start_ms: u64,
    ) -> Option<SlowFrameRecord> {
        self.total_frames = self.total_frames.saturating_add(1);
        self.last_path = profile.path;
        self.path_counts_total.increment(profile.path);
        if refresh_budget_us > 0 && profile.total_us > refresh_budget_us {
            self.budget_miss_frames = self.budget_miss_frames.saturating_add(1);
        }

        self.window[self.window_next] = profile;
        self.window_next = (self.window_next + 1) % FRAME_WINDOW_CAPACITY;
        if self.window_len < FRAME_WINDOW_CAPACITY {
            self.window_len += 1;
        }

        if watchdog_budget_us > 0 && profile.total_us > watchdog_budget_us {
            self.stall_frames = self.stall_frames.saturating_add(1);
            let record = SlowFrameRecord {
                since_start_ms,
                budget_us: watchdog_budget_us,
                profile,
            };
            self.slow_frames[self.slow_next] = Some(record);
            self.slow_next = (self.slow_next + 1) % SLOW_FRAME_CAPACITY;
            if self.slow_len < SLOW_FRAME_CAPACITY {
                self.slow_len += 1;
            }
            return Some(record);
        }

        None
    }

    /// Compute a point-in-time summary of the rolling window and recent stalls.
    pub fn summary(
        &self,
        refresh_budget_us: u32,
        watchdog_budget_us: u32,
    ) -> FrameTelemetrySummary {
        let mut sorted = [0u32; FRAME_WINDOW_CAPACITY];
        let mut total_sum: u64 = 0;
        let mut dispatch_to_render_sum: u64 = 0;
        let mut cursor_sum: u64 = 0;
        let mut shell_sum: u64 = 0;
        let mut acquire_sum: u64 = 0;
        let mut render_sum: u64 = 0;
        let mut submit_sum: u64 = 0;
        let mut commit_sum: u64 = 0;
        let mut sync_wait_sum: u64 = 0;
        let mut stage_max = FrameStages::default();
        let mut pixels_window = FramePixels::default();
        let mut path_counts_window = FramePathCounts::default();

        for (slot, profile) in sorted
            .iter_mut()
            .zip(self.window.iter())
            .take(self.window_len)
        {
            *slot = profile.total_us;
            total_sum += profile.total_us as u64;
            path_counts_window.increment(profile.path);
            pixels_window.accumulate(profile.pixels);

            let s = &profile.stages;
            dispatch_to_render_sum += s.dispatch_to_render_us as u64;
            cursor_sum += s.cursor_us as u64;
            shell_sum += s.shell_us as u64;
            acquire_sum += s.acquire_us as u64;
            render_sum += s.render_us as u64;
            submit_sum += s.submit_us as u64;
            commit_sum += s.commit_us as u64;
            sync_wait_sum += s.sync_wait_us as u64;

            stage_max.dispatch_to_render_us =
                stage_max.dispatch_to_render_us.max(s.dispatch_to_render_us);
            stage_max.cursor_us = stage_max.cursor_us.max(s.cursor_us);
            stage_max.shell_us = stage_max.shell_us.max(s.shell_us);
            stage_max.acquire_us = stage_max.acquire_us.max(s.acquire_us);
            stage_max.render_us = stage_max.render_us.max(s.render_us);
            stage_max.submit_us = stage_max.submit_us.max(s.submit_us);
            stage_max.commit_us = stage_max.commit_us.max(s.commit_us);
            stage_max.sync_wait_us = stage_max.sync_wait_us.max(s.sync_wait_us);
        }

        let count = self.window_len;
        let (avg_us, p50_us, p95_us, p99_us, max_us, stage_avg) = if count == 0 {
            (0, 0, 0, 0, 0, FrameStages::default())
        } else {
            let active = &mut sorted[..count];
            active.sort_unstable();
            let count_u64 = count as u64;
            (
                (total_sum / count_u64) as u32,
                percentile(active, 50),
                percentile(active, 95),
                percentile(active, 99),
                active[count - 1],
                FrameStages {
                    cursor_us: (cursor_sum / count_u64) as u32,
                    shell_us: (shell_sum / count_u64) as u32,
                    acquire_us: (acquire_sum / count_u64) as u32,
                    render_us: (render_sum / count_u64) as u32,
                    submit_us: (submit_sum / count_u64) as u32,
                    commit_us: (commit_sum / count_u64) as u32,
                    sync_wait_us: (sync_wait_sum / count_u64) as u32,
                    dispatch_to_render_us: (dispatch_to_render_sum / count_u64) as u32,
                },
            )
        };

        let mut recent_slow_frames = Vec::with_capacity(self.slow_len);
        if self.slow_len > 0 {
            let start = if self.slow_len == SLOW_FRAME_CAPACITY {
                self.slow_next
            } else {
                0
            };
            for offset in 0..self.slow_len {
                let idx = (start + offset) % SLOW_FRAME_CAPACITY;
                if let Some(rec) = self.slow_frames[idx] {
                    recent_slow_frames.push(rec);
                }
            }
        }

        FrameTelemetrySummary {
            total_frames: self.total_frames,
            window_frames: count as u32,
            refresh_budget_us,
            watchdog_budget_us,
            budget_miss_frames: self.budget_miss_frames,
            stall_frames: self.stall_frames,
            last_path: self.last_path,
            path_counts_total: self.path_counts_total,
            path_counts_window,
            pixels_window,
            avg_us,
            p50_us,
            p95_us,
            p99_us,
            max_us,
            stage_avg,
            stage_max,
            recent_slow_frames,
        }
    }
}

/// Nearest-rank percentile on a non-empty ascending slice (`p` in `1..=100`).
fn percentile(sorted: &[u32], p: usize) -> u32 {
    debug_assert!(!sorted.is_empty());
    let rank = (sorted.len() * p).div_ceil(100);
    let idx = rank.saturating_sub(1).min(sorted.len() - 1);
    sorted[idx]
}

#[cfg(test)]
mod tests {
    #[test]
    fn auxiliary_only_commits_are_distinct_from_gpu_composition() {
        let mut path = FramePath::default();
        path.note_aux_commit(false);
        assert_eq!(path, FramePath::Overlay);
        path.note_aux_commit(true);
        path.note_aux_commit(false);
        assert_eq!(path, FramePath::Underlay);
    }

    use super::*;

    fn sample_profile(total_us: u32, commit_us: u32, path: FramePath) -> FrameProfile {
        FrameProfile {
            pixels: FramePixels::default(),
            total_us,
            interval_us: 8_333,
            stages: FrameStages {
                cursor_us: 100,
                shell_us: 200,
                acquire_us: 300,
                render_us: 400,
                submit_us: 500,
                commit_us,
                sync_wait_us: 0,
                dispatch_to_render_us: 0,
            },
            path,
            flags: FrameFlags::DAMAGE_FULL,
        }
    }

    #[test]
    fn pixel_totals_follow_the_same_rolling_window_as_bypass_counts() {
        let mut telemetry = FrameTelemetry::new();
        let mut frame = sample_profile(100, 10, FramePath::Composited);
        frame.pixels.accumulate(FramePixels {
            damage: 10,
            repaint: 15,
            target: 100,
        });
        frame.pixels.accumulate(FramePixels {
            damage: 20,
            repaint: 30,
            target: 200,
        });
        telemetry.record(frame, 8333, 0, 0);
        let direct = sample_profile(20, 10, FramePath::DirectScanout);
        for _ in 1..FRAME_WINDOW_CAPACITY {
            telemetry.record(direct, 8333, 0, 0);
        }
        assert_eq!(
            telemetry.summary(8333, 0).pixels_window,
            FramePixels {
                damage: 30,
                repaint: 45,
                target: 300
            }
        );
        telemetry.record(direct, 8333, 0, 0);
        assert_eq!(
            telemetry.summary(8333, 0).pixels_window,
            FramePixels::default()
        );
    }

    #[test]
    fn empty_summary_is_zeroed() {
        let telemetry = FrameTelemetry::new();
        let summary = telemetry.summary(8_333, 100_000);
        assert_eq!(summary.total_frames, 0);
        assert_eq!(summary.window_frames, 0);
        assert_eq!(summary.p50_us, 0);
        assert_eq!(summary.p95_us, 0);
        assert_eq!(summary.p99_us, 0);
        assert_eq!(summary.max_us, 0);
        assert!(summary.recent_slow_frames.is_empty());
    }

    #[test]
    fn percentiles_and_budget_misses_track_sub_watchdog_stutters() {
        let mut telemetry = FrameTelemetry::new();
        // 100 frames: 1..=100 ms (in us). Refresh budget is 8.333ms, watchdog is 100ms.
        for ms in 1..=100u32 {
            let mut p = sample_profile(ms * 1_000, ms * 500, FramePath::Composited);
            p.stages.dispatch_to_render_us = ms * 100;
            let slow = telemetry.record(p, 8_333, 100_000, ms as u64 * 10);
            assert!(slow.is_none(), "100ms is not strictly greater than 100ms");
        }
        // One 150ms stall.
        let stall = telemetry.record(
            sample_profile(150_000, 140_000, FramePath::Composited),
            8_333,
            100_000,
            2_000,
        );
        assert!(stall.is_some());

        let summary = telemetry.summary(8_333, 100_000);
        assert_eq!(summary.total_frames, 101);
        assert_eq!(summary.window_frames, 101);
        // Frames 9..=100 (92 frames) + 150ms frame = 93 budget misses.
        assert_eq!(summary.budget_miss_frames, 93);
        assert_eq!(summary.stall_frames, 1);
        assert_eq!(summary.p50_us, 51_000);
        assert_eq!(summary.p95_us, 96_000);
        assert_eq!(summary.p99_us, 100_000);
        assert_eq!(summary.max_us, 150_000);
        assert_eq!(summary.stage_avg.dispatch_to_render_us, 5_000);
        assert_eq!(summary.stage_max.dispatch_to_render_us, 10_000);
        assert_eq!(summary.recent_slow_frames.len(), 1);
        assert_eq!(summary.recent_slow_frames[0].since_start_ms, 2_000);
    }

    #[test]
    fn slow_frame_ring_wraps_chronologically() {
        let mut telemetry = FrameTelemetry::new();
        for i in 0..(SLOW_FRAME_CAPACITY + 5) {
            let ts = (i as u64 + 1) * 1_000;
            let p = sample_profile(200_000 + i as u32 * 1_000, 180_000, FramePath::Composited);
            let rec = telemetry.record(p, 8_333, 100_000, ts);
            assert!(rec.is_some());
        }
        let summary = telemetry.summary(8_333, 100_000);
        assert_eq!(summary.stall_frames, (SLOW_FRAME_CAPACITY + 5) as u64);
        assert_eq!(summary.recent_slow_frames.len(), SLOW_FRAME_CAPACITY);
        assert_eq!(summary.recent_slow_frames[0].since_start_ms, 6_000);
        assert_eq!(
            summary.recent_slow_frames[SLOW_FRAME_CAPACITY - 1].since_start_ms,
            (SLOW_FRAME_CAPACITY as u64 + 5) * 1_000
        );
    }

    #[test]
    fn profile_display_includes_stages_path_and_flags() {
        let mut flags = FrameFlags::DAMAGE_FULL;
        flags.insert(FrameFlags::HAD_WAIT_IDLE);
        let profile = FrameProfile {
            pixels: FramePixels::default(),
            total_us: 250_000,
            interval_us: 8_333,
            stages: FrameStages {
                cursor_us: 100,
                shell_us: 1_200,
                acquire_us: 400,
                render_us: 2_100,
                submit_us: 1_000,
                commit_us: 5_200,
                sync_wait_us: 239_000,
                dispatch_to_render_us: 0,
            },
            path: FramePath::Composited,
            flags,
        };
        let rendered = profile.to_string();
        assert!(rendered.contains("total=250.0ms"));
        assert!(rendered.contains("sync_wait=239.0ms"));
        assert!(rendered.contains("other=1.0ms"));
        assert!(rendered.contains("path=composited"));
        assert!(rendered.contains("flags=damage_full,wait_idle"));
    }

    #[test]
    fn path_counts_track_bypass_modes_across_window_and_totals() {
        let mut telemetry = FrameTelemetry::new();
        for path in [
            FramePath::DirectScanout,
            FramePath::DirectScanout,
            FramePath::Overlay,
            FramePath::Underlay,
            FramePath::Composited,
            FramePath::CursorOnly,
        ] {
            telemetry.record(sample_profile(1_000, 100, path), 8_333, 100_000, 10);
        }
        let summary = telemetry.summary(8_333, 100_000);
        assert_eq!(summary.last_path, FramePath::CursorOnly);
        assert_eq!(summary.path_counts_total.direct_scanout, 2);
        assert_eq!(summary.path_counts_total.overlay, 1);
        assert_eq!(summary.path_counts_total.underlay, 1);
        assert_eq!(summary.path_counts_total.composited, 1);
        assert_eq!(summary.path_counts_total.cursor_only, 1);
        assert_eq!(summary.path_counts_window, summary.path_counts_total);
    }
}
