//! Short, memory-resident mono PCM cues. Only the playback worker owns
//! PipeWire objects. Session policy and sound design belong to the caller.
#![forbid(unsafe_code)]

mod output;

use crossbeam_queue::ArrayQueue;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

pub const RATE: usize = 48_000;
pub const MAX_LATENESS: Duration = Duration::from_millis(180);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    Interaction,
    Warning,
    Critical,
}

/// Dropping the owner interrupts only this scheduled cue.
#[must_use]
pub struct ScheduledCue(Arc<AtomicBool>);

impl Drop for ScheduledCue {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

struct Voice {
    cancelled: Option<Arc<AtomicBool>>,
    samples: Arc<[i16]>,
    priority: Priority,
    gain: i32,
    epoch: u64,
    issued: Instant,
    offset: usize,
}

impl Voice {
    fn valid(&self, now: Instant, epoch: u64) -> bool {
        !self
            .cancelled
            .as_ref()
            .is_some_and(|c| c.load(Ordering::Acquire))
            && self.epoch == epoch
            && now.duration_since(self.issued)
                <= MAX_LATENESS + Duration::from_secs_f64(self.offset as f64 / RATE as f64)
    }
}

// Coalesce pending events within a priority. A single wake token covers
// every lane, so an interaction burst cannot consume an alert's capacity.
struct Pending([ArrayQueue<Voice>; 3]);

impl Pending {
    fn new() -> Self {
        Self(std::array::from_fn(|_| ArrayQueue::new(1)))
    }

    fn drain(&self, mixer: &mut Mixer, now: Instant, epoch: &AtomicU64) {
        for lane in self.0.iter().rev() {
            if let Some(v) = lane
                .pop()
                .filter(|v| v.valid(now, epoch.load(Ordering::Acquire)))
            {
                mixer.insert(v);
            }
        }
    }
}

/// One bounded producer per desktop. Dropping it stops the worker.
pub struct Playback {
    tx: mpsc::SyncSender<()>,
    pending: Arc<Pending>,
    epoch: Arc<AtomicU64>,
}

impl Playback {
    pub fn start(init_worker: fn()) -> std::io::Result<Self> {
        let (tx, rx) = mpsc::sync_channel(1);
        let pending = Arc::new(Pending::new());
        let inbox = pending.clone();
        let epoch = Arc::new(AtomicU64::new(0));
        let current = epoch.clone();
        std::thread::Builder::new()
            .name("tessera-playback".into())
            .spawn(move || {
                init_worker();
                let mut retry = Instant::now();
                while rx.recv().is_ok() {
                    let now = Instant::now();
                    let mut mixer = Mixer::default();
                    inbox.drain(&mut mixer, now, &current);
                    if now < retry || mixer.voices.iter().all(Option::is_none) {
                        continue;
                    }
                    if let Err(error) = output::run(mixer, &rx, &inbox, &current) {
                        log::debug!("feedback audio unavailable: {error}");
                        retry = Instant::now() + Duration::from_secs(1);
                    }
                }
            })?;
        Ok(Self { tx, pending, epoch })
    }

    /// Keep the latest pending request per priority. Gain is a percentage of authored level.
    pub fn submit(&self, samples: Arc<[i16]>, priority: Priority, gain: u8) {
        self.submit_at(Instant::now(), samples, priority, gain);
    }

    /// Preserve the original event time across worker and compositor queues.
    /// Future timestamps are invalid. This API does not schedule future playback.
    pub fn submit_at(&self, issued: Instant, samples: Arc<[i16]>, priority: Priority, gain: u8) {
        if !Instant::now()
            .checked_duration_since(issued)
            .is_some_and(|d| d <= MAX_LATENESS)
        {
            return;
        }
        self.enqueue(issued, samples, priority, gain, None);
    }

    /// Start priming now. The first audible sample targets a near-future instant.
    pub fn schedule(&self, target: Instant, samples: Arc<[i16]>, gain: u8) -> Option<ScheduledCue> {
        let until = target.checked_duration_since(Instant::now())?;
        if until > Duration::from_millis(500) {
            return None;
        }
        let token = ScheduledCue(Arc::new(AtomicBool::new(false)));
        self.enqueue(
            target,
            samples,
            Priority::Interaction,
            gain,
            Some(token.0.clone()),
        )
        .then_some(token)
    }

    fn enqueue(
        &self,
        issued: Instant,
        samples: Arc<[i16]>,
        priority: Priority,
        gain: u8,
        cancelled: Option<Arc<AtomicBool>>,
    ) -> bool {
        if gain == 0 || samples.is_empty() || samples.len() > RATE {
            return false;
        }
        self.pending.0[priority as usize].force_push(Voice {
            cancelled,
            samples,
            priority,
            gain: gain.min(100).into(),
            epoch: self.epoch.load(Ordering::Relaxed),
            issued,
            offset: 0,
        });
        !matches!(
            self.tx.try_send(()),
            Err(mpsc::TrySendError::Disconnected(()))
        )
    }

    /// Invalidate queued and in-flight audio, including during connection setup.
    pub fn cancel(&self) {
        self.epoch.fetch_add(1, Ordering::Release);
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        self.cancel();
    }
}

// At most one voice per class. A warning takes precedence over a gesture.
#[derive(Default)]
struct Mixer {
    voices: [Option<Voice>; 3],
}

impl Mixer {
    fn insert(&mut self, voice: Voice) {
        let index = voice.priority as usize;
        if self.voices[index + 1..].iter().any(Option::is_some) {
            return;
        }
        self.voices[index] = Some(voice);
    }

    fn render(&mut self, out: &mut [u8], now: Instant, epoch: u64, latency: Duration) {
        out.fill(0);
        for slot in &mut self.voices {
            let Some(v) = slot else { continue };
            if !v.valid(now, epoch) {
                *slot = None;
                continue;
            }
            // Only schedule the onset. Later buffers must remain contiguous
            // even if graph delay changes or the worker wakes early.
            let skip = if v.cancelled.is_some() && v.offset == 0 {
                let audible = now + latency;
                if audible.saturating_duration_since(v.issued) > Duration::from_millis(32) {
                    *slot = None;
                    continue;
                }
                let lead = v.issued.saturating_duration_since(audible);
                (lead.as_nanos() * RATE as u128).div_ceil(1_000_000_000) as usize
            } else {
                0
            };
            for (frame, sample) in out
                .as_chunks_mut::<2>()
                .0
                .iter_mut()
                .skip(skip)
                .zip(&v.samples[v.offset..])
            {
                let old = i16::from_le_bytes(*frame);
                let scaled = (i32::from(*sample) * v.gain / 100) as i16;
                *frame = old.saturating_add(scaled).to_le_bytes();
                v.offset += 1;
            }
            if v.offset == v.samples.len() {
                *slot = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn voice(priority: Priority, now: Instant) -> Voice {
        Voice {
            cancelled: None,
            samples: Arc::from([30000, -30000, 100]),
            priority,
            gain: 100,
            epoch: 0,
            issued: now,
            offset: 0,
        }
    }

    #[test]
    fn timed_onset_compensates_latency_and_interrupts() {
        let now = Instant::now();
        let mut mix = Mixer::default();
        let mut v = voice(Priority::Interaction, now + Duration::from_millis(11));
        let token = ScheduledCue(Arc::new(AtomicBool::new(false)));
        v.cancelled = Some(token.0.clone());
        mix.insert(v);
        let mut block = [1; 98];
        mix.render(&mut block, now, 0, Duration::from_millis(10));
        assert_eq!(&block[..96], &[0; 96]);
        assert_eq!(&block[96..], &30000i16.to_le_bytes());
        drop(token);
        mix.render(&mut block, now, 0, Duration::ZERO);
        assert_eq!(block, [0; 98]);
    }

    #[test]
    fn mix_saturates_advances_and_zero_fills() {
        let mut mix = Mixer::default();
        let now = Instant::now();
        mix.insert(voice(Priority::Interaction, now));
        mix.insert(voice(Priority::Warning, now));
        let mut out = [1; 4];
        mix.render(&mut out, now, 0, Duration::ZERO);
        assert_eq!(out, [255, 127, 0, 128]);
        mix.render(&mut out, now, 0, Duration::ZERO);
        assert_eq!(out, [200, 0, 0, 0]);
        assert!(mix.voices.iter().all(Option::is_none));
    }

    #[test]
    fn stale_cancelled_and_lower_priority_are_silent() {
        let mut mix = Mixer::default();
        let now = Instant::now();
        mix.insert(voice(Priority::Critical, now));
        mix.insert(voice(Priority::Interaction, now));
        let mut out = [0; 2];
        mix.render(&mut out, now, 0, Duration::ZERO);
        assert_eq!(i16::from_le_bytes(out), 30000);
        mix.render(&mut out, now, 1, Duration::ZERO);
        assert_eq!(out, [0, 0]);
        mix.insert(voice(Priority::Interaction, now));
        mix.render(&mut out, now + Duration::from_secs(1), 0, Duration::ZERO);
        assert_eq!(out, [0, 0]);
    }

    #[test]
    fn bursts_coalesce_independently_and_cancel_invalidates_pending_work() {
        let (tx, rx) = mpsc::sync_channel(1);
        let p = Playback {
            tx,
            pending: Arc::new(Pending::new()),
            epoch: Arc::new(AtomicU64::new(0)),
        };
        for issued in [
            Instant::now() - Duration::from_secs(1),
            Instant::now() + Duration::from_secs(1),
        ] {
            p.submit_at(issued, Arc::from([400]), Priority::Critical, 100);
        }
        assert!(rx.try_recv().is_err());
        for gain in 0..=100 {
            p.submit(Arc::from([400]), Priority::Interaction, gain);
        }
        p.submit(Arc::from([400]), Priority::Critical, 25);
        p.submit(Arc::from([400]), Priority::Warning, 50);
        rx.try_recv().unwrap();
        assert!(rx.try_recv().is_err());
        let mut mix = Mixer::default();
        p.pending.drain(&mut mix, Instant::now(), &p.epoch);
        assert!(mix.voices[0].is_none() && mix.voices[1].is_none());
        assert_eq!(mix.voices[2].as_ref().unwrap().gain, 25);

        p.submit(Arc::from([400]), Priority::Critical, 100);
        p.cancel();
        for gain in [25, 100, 0] {
            p.submit(Arc::from([400]), Priority::Interaction, gain);
        }
        let mut mix = Mixer::default();
        p.pending.drain(&mut mix, Instant::now(), &p.epoch);
        assert!(mix.voices[2].is_none());
        assert_eq!(mix.voices[0].as_ref().unwrap().gain, 100);
    }
}
