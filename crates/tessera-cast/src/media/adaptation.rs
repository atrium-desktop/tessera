//! Per-output controller. One observation per completed picture. Only sources
//! that can apply a new budget before encoding the next picture opt in.

use std::time::Duration;

use tessera_desktop::cast::{Priority, VideoPolicy};

use super::rtcp::RtcpReport;

/// One pre-encode authorization. Only the media controller creates grants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grant {
    pub(super) peak: u8,
    pub(super) stride: u32,
}

impl Grant {
    pub(super) fn token(self) -> u8 {
        debug_assert!((1..=20).contains(&self.peak) && (1..=4).contains(&self.stride));
        self.peak | (((self.stride - 1) as u8) << 5)
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct CaptureFeedback {
    pub applied: u8,
    pub repeated: bool,
    /// Portal publication or local dequeue on CLOCK_MONOTONIC.
    pub queued_at: Duration,
    pub age: Duration,
    pub import: Duration,
    pub encode: Duration,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Observation {
    pub now: Duration,
    pub pressure: Duration,
    pub video_bytes: usize,
    pub capture: CaptureFeedback,
}

const WINDOW: Duration = Duration::from_secs(2);
const RECOVERY_WINDOWS: u8 = 3;

/// The session's requested and encoder-confirmed peak, plus the cadence
/// allowed by the selected receiver descriptor. All windows are local.
#[derive(Debug, Clone)]
pub struct MediaController {
    pub(crate) requested: u8,
    pub(crate) applied: u8,
    ceiling: u8,
    automatic: bool,
    nominal: Duration,
    max_stride: u32,
    pub(super) low_latency: bool,
    frames: u32,
    slow_encodes: u32,
    peak_processing: Duration,
    last_loss: Option<Duration>,
    pub(super) stride: u32,
    window_start: Duration,
    blocked: Duration,
    video_bytes: u64,
    worst_loss: Option<u8>,
    sequence: Option<u32>,
    clean: u8,
}

impl MediaController {
    pub(crate) fn new(
        policy: VideoPolicy,
        history: Option<u8>,
        throughput: Option<u16>,
        fps: u32,
        skip_ms: Option<u16>,
    ) -> Self {
        let preset = match policy.priority {
            Priority::Quality => 8,
            Priority::Motion => 6,
            Priority::LowLatency => 3,
            Priority::Auto => 4,
        };
        let limit = throughput.filter(|v| *v != 0).unwrap_or(20).min(20) as u8;
        let ceiling = policy.peak_mbps.unwrap_or(8).min(limit).max(1);
        let initial = policy
            .peak_mbps
            .or(history)
            .unwrap_or(preset)
            .clamp(1, ceiling);
        // WFD 4.10.3.1. Skip only before encoding, never drop a reference AU.
        // Each picture carries PCR. Leave scheduling headroom below 100 ms.
        let nominal = Duration::from_secs(1) / fps.max(1);
        let max_stride = if policy.timing.is_none() {
            skip_ms.map_or(1, |ms| {
                let max_gap = Duration::from_millis(if ms == 0 { 85 } else { ms.min(85).into() });
                (1..=4).rev().find(|n| nominal * *n <= max_gap).unwrap_or(1)
            })
        } else {
            1
        };
        Self {
            requested: initial,
            applied: initial,
            ceiling,
            automatic: policy.peak_mbps.is_none(),
            nominal,
            max_stride,
            frames: 0,
            slow_encodes: 0,
            peak_processing: Duration::ZERO,
            last_loss: None,
            low_latency: policy.priority == Priority::LowLatency,
            stride: 1,
            window_start: Duration::ZERO,
            blocked: Duration::ZERO,
            video_bytes: 0,
            worst_loss: None,
            sequence: None,
            clean: 0,
        }
    }

    pub(super) fn longest_interval(&self) -> Duration {
        self.nominal * self.max_stride
    }

    pub(super) fn grant(&self) -> Grant {
        Grant {
            peak: self.requested,
            stride: self.stride,
        }
    }

    fn acknowledge(&mut self, applied: u8) {
        if applied != self.requested {
            // The driver could not open a replacement. Never repeatedly
            // force an IDR or charge history for a change that did not land.
            log::warn!("cast: encoder retained {applied} Mbps, disabling adaptation");
            self.automatic = false;
            self.requested = applied;
            self.stride = 1;
        }
        self.applied = applied;
    }

    pub(super) fn report(&mut self, report: RtcpReport) {
        let seq = report.highest_sequence;
        if let Some(last) = self.sequence
            && (seq.wrapping_sub(last) as i32) <= 0
        {
            return;
        }
        self.sequence = Some(seq);
        self.worst_loss = self.worst_loss.max(Some(report.fraction_lost));
    }

    pub(super) fn observe(&mut self, observation: Observation) {
        let Observation {
            now,
            pressure,
            video_bytes: bytes,
            capture,
        } = observation;
        self.acknowledge(capture.applied);
        if !self.automatic {
            return;
        }
        self.frames += 1;
        let processing = capture.import + capture.encode;
        self.peak_processing = self.peak_processing.max(processing);
        if processing > self.nominal * self.stride {
            self.slow_encodes += 1;
        }
        self.blocked += pressure;
        self.video_bytes += bytes as u64;
        let elapsed = now.saturating_sub(self.window_start);
        if elapsed < WINDOW {
            return;
        }
        self.window_start = now;
        let blocked = std::mem::take(&mut self.blocked);
        // An idle desktop cannot demonstrate bandwidth headroom. Require
        // at least half the current peak before opening a larger encoder.
        let bits = std::mem::take(&mut self.video_bytes) * 8;
        let busy = bits >= u64::from(self.applied) * 500 * elapsed.as_millis() as u64;
        let loss = std::mem::take(&mut self.worst_loss);
        let frames = std::mem::take(&mut self.frames);
        let slow = std::mem::take(&mut self.slow_encodes);
        let overloaded = slow >= 3 && slow * 10 >= frames;
        // A clean window at half cadence need not fit the faster cadence.
        // Reserve 10% scheduling headroom before probing the next step.
        let next_period = self.nominal * self.stride.saturating_sub(1).max(1);
        let fits_next = std::mem::take(&mut self.peak_processing) <= next_period * 9 / 10;
        match loss {
            Some(0) => self.last_loss = None,
            Some(_) => self.last_loss = Some(now),
            None => {}
        }
        // Missing reports are unknown. After a lossy report wait for a
        // fresh clean sample or expiry before resuming local-only probing.
        let recovery_allowed = self
            .last_loss
            .is_none_or(|t| now.saturating_sub(t) >= WINDOW * 3);
        let previous = (self.requested, self.stride);
        // Separate decrease and recovery thresholds. 6/256 is a little
        // over 2% packet loss. Silence on RTCP still permits local control.
        if blocked >= elapsed / 20 || loss.is_some_and(|n| n >= 6) {
            self.clean = 0;
            if self.requested > 1 {
                self.requested = (self.requested * 3 / 4).max(1);
            } else {
                self.stride = (self.stride + 1).min(self.max_stride);
            }
        } else if overloaded {
            // Reducing bytes cannot fix slow pixel import or encoder service.
            self.stride = (self.stride + 1).min(self.max_stride);
            self.clean = 0;
        } else if blocked < elapsed / 100
            && fits_next
            && recovery_allowed
            && (self.stride > 1 || busy)
        {
            self.clean += 1;
            if self.clean == RECOVERY_WINDOWS {
                self.clean = 0;
                if self.stride > 1 {
                    self.stride -= 1;
                } else {
                    self.requested = (self.requested + 1).min(self.ceiling);
                }
            }
        } else {
            self.clean = 0;
        }
        if previous != (self.requested, self.stride) {
            log::info!(
                "cast: requested peak={} Mbps, frame stride={}, socket wait={blocked:?}/{elapsed:?}, RR fraction={loss:?}, slow encodes={slow}/{frames}",
                self.requested,
                self.stride
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn observe(rate: &mut MediaController, now: Duration, pressure: Duration, bytes: usize) {
        rate.observe(Observation {
            now,
            pressure,
            video_bytes: bytes,
            capture: CaptureFeedback {
                applied: rate.requested,
                ..Default::default()
            },
        });
    }

    fn step(rate: &mut MediaController, pressure_ms: u64) {
        observe(
            rate,
            rate.window_start + WINDOW,
            Duration::from_millis(pressure_ms),
            1_000_000,
        );
        rate.acknowledge(rate.requested);
    }

    #[test]
    fn encoder_overload_changes_only_sampling_within_receiver_budget() {
        for (fps, cap) in [(24, 2), (25, 2), (30, 2), (50, 4), (60, 4)] {
            let mut rate = MediaController::new(Default::default(), None, None, fps, Some(0));
            for i in 1..=100 {
                rate.observe(Observation {
                    now: Duration::from_millis(i * 100),
                    pressure: Duration::ZERO,
                    video_bytes: 1000,
                    capture: CaptureFeedback {
                        applied: 4,
                        import: Duration::from_millis(90),
                        ..Default::default()
                    },
                });
            }
            assert_eq!(rate.stride, cap);
            assert_eq!(rate.requested, 4);
            assert!(rate.nominal * rate.stride <= Duration::from_millis(85));
            for _ in 0..12 {
                step(&mut rate, 0);
            }
            assert_eq!(rate.stride, 1);
        }
    }

    #[test]
    fn sustained_local_cost_does_not_oscillate_between_cadences() {
        let mut rate = MediaController::new(Default::default(), None, None, 60, Some(0));
        // 24 ms fits 30 fps but never 60 fps.
        for i in 1..=200 {
            rate.observe(Observation {
                now: Duration::from_millis(i * 100),
                pressure: Duration::ZERO,
                video_bytes: 1000,
                capture: CaptureFeedback {
                    applied: 4,
                    encode: Duration::from_millis(24),
                    ..Default::default()
                },
            });
            if i >= 20 {
                assert_eq!(rate.stride, 2);
            }
        }
        for _ in 0..3 {
            step(&mut rate, 0);
        }
        assert_eq!(rate.stride, 1);
    }

    #[test]
    fn absence_after_loss_is_not_a_clean_receiver_report() {
        let mut rate = MediaController::new(Default::default(), None, None, 30, None);
        rate.report(RtcpReport {
            source_ssrc: 1,
            fraction_lost: 10,
            cumulative_lost: 1,
            highest_sequence: 1,
            jitter: 0,
        });
        step(&mut rate, 0);
        for _ in 0..3 {
            step(&mut rate, 0);
        }
        assert_eq!(rate.applied, 3);
        assert_eq!(rate.worst_loss, None);
        for _ in 0..2 {
            step(&mut rate, 0);
        }
        assert_eq!(rate.applied, 4);
    }

    #[test]
    fn independent_outputs_reduce_then_recover_cadence_before_bitrate() {
        let mut a = MediaController::new(VideoPolicy::default(), None, Some(3), 60, Some(500));
        let mut b = MediaController::new(VideoPolicy::default(), None, None, 30, None);
        for expected in [(2, 1), (1, 1), (1, 2)] {
            step(&mut a, 100);
            assert_eq!((a.applied, a.stride), expected);
            step(&mut b, 40);
            assert_eq!((b.applied, b.stride), (4, 1));
        }
        for _ in 0..2 {
            step(&mut a, 0);
        }
        assert_eq!(a.stride, 2);
        step(&mut a, 0);
        assert_eq!((a.applied, a.stride), (1, 1));
        for _ in 0..12 {
            step(&mut a, 0);
        }
        assert_eq!(a.applied, 3);
    }

    #[test]
    fn receiver_reports_count_once_even_across_wrap() {
        let mut rate = MediaController::new(VideoPolicy::default(), None, None, 30, None);
        let report = RtcpReport {
            source_ssrc: 1,
            fraction_lost: 6,
            cumulative_lost: 5,
            highest_sequence: u32::MAX,
            jitter: 0,
        };
        rate.report(report);
        step(&mut rate, 0);
        assert_eq!(rate.applied, 3);
        for seq in [u32::MAX, u32::MAX - 1, 12] {
            rate.report(RtcpReport {
                highest_sequence: seq,
                ..report
            });
            step(&mut rate, 0);
        }
        assert_eq!(rate.applied, 2);
    }

    #[test]
    fn no_skip_without_permission_or_with_fixed_timing_and_no_manual_override() {
        let pinned = VideoPolicy {
            timing: Some(tessera_desktop::cast::Timing {
                width: 1280,
                height: 720,
                fps: 30,
            }),
            ..Default::default()
        };
        for (policy, skip) in [
            (Default::default(), None),
            (Default::default(), Some(20)),
            (pinned, Some(0)),
        ] {
            let mut rate = MediaController::new(policy, Some(1), None, 30, skip);
            step(&mut rate, 150);
            assert_eq!(rate.stride, 1);
        }
        let mut manual = MediaController::new(
            VideoPolicy {
                peak_mbps: Some(12),
                ..Default::default()
            },
            Some(1),
            Some(9),
            30,
            Some(0),
        );
        for _ in 0..10 {
            step(&mut manual, 250);
        }
        assert_eq!((manual.applied, manual.stride), (9, 1));
    }

    #[test]
    fn idle_pictures_do_not_trigger_repeated_encoder_restarts() {
        let mut rate = MediaController::new(Default::default(), Some(2), None, 30, None);
        for window in 1..=10 {
            observe(&mut rate, WINDOW * window, Duration::ZERO, 1024);
        }
        assert_eq!(rate.requested, 2);
    }

    #[test]
    fn short_bursts_and_a_rejected_encoder_change_do_not_oscillate() {
        let mut rate = MediaController::new(VideoPolicy::default(), None, None, 30, Some(0));
        observe(
            &mut rate,
            Duration::from_secs(1),
            Duration::from_millis(110),
            0,
        );
        assert_eq!(rate.requested, 4);
        observe(&mut rate, WINDOW, Duration::ZERO, 0);
        assert_eq!(rate.requested, 3);
        rate.acknowledge(4);
        step(&mut rate, 200);
        assert_eq!((rate.requested, rate.applied), (4, 4));
    }
}
