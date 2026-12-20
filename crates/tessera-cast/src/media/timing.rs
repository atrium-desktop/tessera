//! One output, one monotonic clock. Enqueue is the last locally observable
//! event. Neither the kernel's transmit time nor presentation is inferred.

use rustix::time::{ClockId, clock_gettime};
use std::time::Duration;

use super::adaptation::CaptureFeedback;

#[derive(Clone, Copy)]
pub(super) struct Budget {
    pub lead: Duration,
    decoder: Duration,
}

impl Budget {
    pub fn new(
        longest_interval: Duration,
        low_latency: bool,
        audio: bool,
        decoder_ms: Option<u16>,
    ) -> Self {
        // Hold PTS-PCR constant across adaptation. Grouped AAC alone can
        // take 171 ms. Only opt-in video-only streams use the shorter lead.
        let floor = Duration::from_millis(if low_latency && !audio { 100 } else { 250 });
        let decoder = Duration::from_millis(decoder_ms.unwrap_or(0).into());
        let lead = floor.max(longest_interval + decoder + Duration::from_millis(10));
        Self { lead, decoder }
    }
}

// Nearest-rank percentiles in 1 ms buckets. Retain the true maximum
// even when a stall overflows the last bucket.
struct Histogram {
    counts: Box<[u64]>,
    samples: u64,
    max: Duration,
}

impl Default for Histogram {
    fn default() -> Self {
        Self {
            counts: vec![0; 1001].into_boxed_slice(),
            samples: 0,
            max: Duration::ZERO,
        }
    }
}

impl Histogram {
    fn push(&mut self, d: Duration) {
        self.counts[d.as_millis().min(1000) as usize] += 1;
        self.samples += 1;
        self.max = self.max.max(d);
    }
    fn percentile(&self, n: u64) -> Option<usize> {
        if self.samples == 0 {
            return None;
        }
        let rank = (self.samples * n).div_ceil(100);
        let mut seen = 0;
        self.counts.iter().position(|v| {
            seen += v;
            seen >= rank
        })
    }
}

#[derive(Default)]
pub(super) struct Timings {
    pending: Histogram,
    import: Histogram,
    encode: Histogram,
    socket: Histogram,
    enqueue_age: Histogram,
    gap: Histogram,
    last: Option<Duration>,
    repeated: u64,
    stale: u64,
    late: u64,
}

impl Timings {
    pub fn record(
        &mut self,
        capture: CaptureFeedback,
        period: Duration,
        pressure: Duration,
        output: Duration,
        budget: Budget,
    ) {
        let now = clock_gettime(ClockId::Monotonic);
        let now = Duration::new(now.tv_sec as u64, now.tv_nsec as u32);
        self.encode.push(capture.encode);
        self.socket.push(pressure);
        self.late += u64::from(output + budget.decoder > budget.lead);
        self.record_age(capture, period, now);
    }

    fn record_age(&mut self, capture: CaptureFeedback, period: Duration, now: Duration) {
        if let Some(last) = self.last.replace(now) {
            self.gap.push(now.saturating_sub(last));
        }
        if capture.repeated {
            self.repeated += 1;
            return;
        }
        self.pending.push(capture.age);
        self.import.push(capture.import);
        if !capture.queued_at.is_zero()
            && let Some(age) = now.checked_sub(capture.queued_at)
        {
            self.enqueue_age.push(age);
            // Allow one period each for latest-only capture, processing,
            // and paced transmission. Never drop an encoded reference.
            self.stale += u64::from(age > period * 3);
        }
    }

    pub fn report(&self, budget: Budget) {
        log::info!(
            "cast: PTS lead={:?}, decoder reserve={:?}, repeats={}, fresh frames over 3 periods={}, output over budget={}",
            budget.lead,
            budget.decoder,
            self.repeated,
            self.stale,
            self.late
        );
        for (stage, h) in [
            ("pending", &self.pending),
            ("import", &self.import),
            ("encode", &self.encode),
            ("socket", &self.socket),
            ("enqueue_age", &self.enqueue_age),
            ("enqueue_gap", &self.gap),
        ] {
            if let (Some(p50), Some(p95), Some(p99)) =
                (h.percentile(50), h.percentile(95), h.percentile(99))
            {
                log::info!(
                    "cast: {stage} n={} p50/p95/p99={p50}/{p95}/{p99} ms (capped at 1000), max={:?}",
                    h.samples,
                    h.max
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Duration as D;
    #[test]
    fn presentation_reserves_are_constant_even_when_skipping() {
        let interval = D::from_millis(80);
        assert_eq!(
            Budget::new(interval, true, false, None).lead,
            D::from_millis(100)
        );
        assert_eq!(
            Budget::new(interval, true, false, Some(50)).lead,
            D::from_millis(140)
        );
        assert_eq!(
            Budget::new(interval, true, true, None).lead,
            D::from_millis(250)
        );
        assert_eq!(
            Budget::new(interval, false, false, None).lead,
            D::from_millis(250)
        );
    }
    #[test]
    fn repeats_do_not_inflate_age_and_overflow_preserves_longest_stall() {
        let mut t = Timings::default();
        let period = D::from_millis(20);
        assert_eq!(t.enqueue_age.percentile(50), None);
        for i in 1..=100 {
            let queued_at = D::from_secs(i);
            t.record_age(
                CaptureFeedback {
                    queued_at,
                    ..Default::default()
                },
                period,
                queued_at + D::from_millis(i),
            );
        }
        t.record_age(
            CaptureFeedback {
                repeated: true,
                queued_at: D::from_secs(1),
                ..Default::default()
            },
            period,
            D::from_secs(105),
        );
        assert_eq!((t.stale, t.repeated), (40, 1));
        assert_eq!(t.gap.max, D::from_millis(4900));
        for pct in [50, 95, 99] {
            assert_eq!(t.gap.percentile(pct), Some(1000));
            assert_eq!(t.enqueue_age.percentile(pct), Some(pct as usize));
        }
    }
}
