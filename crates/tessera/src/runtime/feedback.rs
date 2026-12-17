//! Semantic session events and their audible presentation (ADR-0318).
use super::CompositorRuntime;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tessera_audio::{Playback, Priority, RATE};
use tessera_config::{SoundConfig, SoundTheme};
use tessera_design::sound::{Cue, Palette};
use tessera_desktop::system::SystemStatus;

#[derive(Clone, Copy)]
pub(super) enum Event {
    VolumeAdjusted,
    SoundPreview,
    NotificationPosted,
    ScreenshotSaved,
    BatteryLow { critical: bool },
}

type Bank = [Arc<[i16]>; Cue::ALL.len()];

fn bank(palette: Palette) -> Bank {
    Cue::ALL.map(|cue| palette.render(cue, RATE))
}

fn priority(cue: Cue) -> Priority {
    match cue {
        Cue::Slide | Cue::Tick | Cue::Arrival | Cue::Saved => Priority::Interaction,
        Cue::Low => Priority::Warning,
        Cue::Critical => Priority::Critical,
    }
}

pub(super) struct Feedback {
    output: Option<Playback>,
    classic: Bank,
    soft: Bank,
    settings: Option<SoundConfig>,
    slide: Option<Instant>,
    flight: Option<tessera_audio::ScheduledCue>,
    last_post: Option<u64>,
    last_preview: Option<Instant>,
    last_played: [Option<Instant>; Cue::ALL.len()],
}

fn policy(config: SoundConfig, status: &SystemStatus, unavailable: bool) -> Option<SoundConfig> {
    (config.enabled
        && config.volume > 0
        && !unavailable
        && !status.do_not_disturb
        && !status.muted
        && status.volume.is_some_and(|v| v > 0))
    .then_some(config)
}

impl Feedback {
    pub(super) fn new(preview: bool) -> Self {
        let output = if preview {
            None
        } else {
            Playback::start(super::sched::mark_background)
                .map_err(|e| log::warn!("feedback worker unavailable: {e}"))
                .ok()
        };
        Self {
            output,
            settings: None,
            slide: None,
            flight: None,
            last_post: None,
            last_preview: None,
            last_played: [None; Cue::ALL.len()],
            classic: bank(Palette::Classic),
            soft: bank(Palette::Soft),
        }
    }

    fn samples(&self, cue: Cue, theme: SoundTheme) -> Arc<[i16]> {
        let bank = match theme {
            SoundTheme::Classic => &self.classic,
            SoundTheme::Soft => &self.soft,
        };
        bank[cue as usize].clone()
    }

    // Record the high-water mark even when suppressed. Dismissing the
    // newest entry must never announce its predecessor.
    pub(super) fn observe_post(&mut self, id: u64) -> bool {
        if self.last_post.is_some_and(|last| id <= last) {
            return false;
        }
        self.last_post = Some(id);
        true
    }

    fn select(
        &mut self,
        event: Event,
        issued: Instant,
        now: Instant,
    ) -> Option<(Cue, SoundConfig)> {
        if now.checked_duration_since(issued)? > tessera_audio::MAX_LATENESS {
            return None;
        }
        let cfg = self.settings?;
        let (cue, interval) = match event {
            Event::SoundPreview => (Cue::Saved, 100),
            Event::VolumeAdjusted if cfg.adjustments => (Cue::Tick, 85),
            Event::ScreenshotSaved if cfg.screenshots => (Cue::Saved, 200),
            Event::NotificationPosted if cfg.notifications => (Cue::Arrival, 600),
            Event::BatteryLow { critical: false } if cfg.battery => (Cue::Low, 1000),
            Event::BatteryLow { critical: true } if cfg.battery => (Cue::Critical, 1000),
            _ => return None,
        };
        let last = match event {
            Event::SoundPreview => &mut self.last_preview,
            _ => &mut self.last_played[cue as usize],
        };
        if last.is_some_and(|t| now.duration_since(t) < Duration::from_millis(interval)) {
            return None;
        }
        *last = Some(now);
        Some((cue, cfg))
    }
}

// At 40% of ease-out-quint time the strip has covered 92% of its distance.
// Quantize to the first refresh displaying that sample. Without a recent
// hardware phase use one estimated frame of presentation delay.
fn landing(
    start: Instant,
    duration: Duration,
    period: Duration,
    phase: Option<Instant>,
) -> Instant {
    let sample = start + duration * 2 / 5;
    let Some(anchor) = phase.filter(|_| !period.is_zero()) else {
        return sample + period;
    };
    let count = sample
        .saturating_duration_since(anchor)
        .as_nanos()
        .div_ceil(period.as_nanos());
    anchor + period * count as u32
}

impl CompositorRuntime<'_> {
    /// Arm once, only after an actual scene submission. A reversal drops
    /// the previous ticket even if this frame needs a retry.
    pub(super) fn workspace_feedback(&mut self, submitted: bool, fallback: Duration) {
        let Some((start, duration, rect)) = self.server.workspace_slide_timing() else {
            self.feedback.slide = None;
            self.feedback.flight = None;
            return;
        };
        if self.feedback.slide == Some(start) {
            return;
        }
        self.feedback.flight = None;
        if !submitted {
            return;
        }
        self.feedback.slide = Some(start);
        self.refresh_feedback();
        let Some(cfg) = self.feedback.settings.filter(|s| s.workspaces) else {
            return;
        };
        let Some(output) = &self.feedback.output else {
            return;
        };
        let display = self
            .server
            .output_infos()
            .iter()
            .find(|o| o.geometry.logical_rect() == rect);
        let period = display
            .and_then(|o| {
                tessera_desktop::output::domain_refresh_period_ns([o.geometry.mode.refresh_mhz])
            })
            .map(Duration::from_nanos)
            .unwrap_or(fallback);
        let now = Instant::now();
        let phase = match (&*self.host, display) {
            (super::Host::Drm(drm), Some(o)) => drm
                .last_flip_mono_us(&o.connector)
                .and_then(|us| tessera_wayland::monotonic_ns().checked_sub(us.saturating_mul(1000)))
                .map(Duration::from_nanos)
                .filter(|age| *age <= period.saturating_mul(4))
                .and_then(|age| now.checked_sub(age)),
            _ => None,
        };
        let target = landing(start, duration, period, phase);
        self.feedback.flight = output.schedule(
            target,
            self.feedback.samples(Cue::Slide, cfg.theme),
            cfg.volume,
        );
    }

    pub(super) fn refresh_feedback(&mut self) {
        let cfg = self.config.as_ref().map(|c| c.sounds).unwrap_or_default();
        let next = policy(
            cfg,
            &self.probes.system_status,
            self.desktop_unavailable() || self.protected_desktop(),
        );
        if self.feedback.settings != next {
            self.feedback.settings = next;
            if let Some(output) = &self.feedback.output {
                output.cancel();
            }
        }
    }

    pub(super) fn feedback_event(&mut self, event: Event, issued: Instant) {
        self.refresh_feedback();
        if let Some((cue, cfg)) = self.feedback.select(event, issued, Instant::now())
            && let Some(output) = &self.feedback.output
        {
            output.submit_at(
                issued,
                self.feedback.samples(cue, cfg.theme),
                priority(cue),
                cfg.volume,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn landing_uses_output_phase_and_falls_back_without_a_flip() {
        let start = Instant::now();
        let ms = Duration::from_millis;
        assert_eq!(
            landing(start, ms(280), ms(16), Some(start + ms(3))),
            start + ms(115)
        );
        assert_eq!(landing(start, ms(280), ms(16), None), start + ms(128));
    }

    #[test]
    fn silence_is_global() {
        let mut status = SystemStatus {
            volume: Some(60),
            ..Default::default()
        };
        let mut cfg = SoundConfig::default();
        assert_eq!(policy(cfg, &status, false), Some(cfg));
        assert_eq!(policy(cfg, &status, true), None);
        status.muted = true;
        assert_eq!(policy(cfg, &status, false), None);
        status.muted = false;
        status.do_not_disturb = true;
        assert_eq!(policy(cfg, &status, false), None);
        status.do_not_disturb = false;
        cfg.volume = 0;
        assert_eq!(policy(cfg, &status, false), None);
    }

    #[test]
    fn no_replay_and_independent_cooldowns() {
        let mut f = Feedback::new(true);
        assert!(f.output.is_none());
        assert!(f.observe_post(0));
        assert!(!f.observe_post(0));
        assert!(f.observe_post(4));
        assert!(!f.observe_post(3));
        f.settings = Some(SoundConfig::default());
        let now = Instant::now();
        assert!(f.select(Event::NotificationPosted, now, now).is_none());
        assert!(f.select(Event::ScreenshotSaved, now, now).is_none());
        assert!(f.select(Event::VolumeAdjusted, now, now).is_some());
        assert!(f.select(Event::VolumeAdjusted, now, now).is_none());
        for critical in [false, true] {
            assert!(f.select(Event::BatteryLow { critical }, now, now).is_some());
        }
        let later = now + Duration::from_millis(85);
        assert!(f.select(Event::VolumeAdjusted, later, later).is_some());
    }

    #[test]
    fn stale_events_do_not_consume_the_new_themes_cooldown() {
        let mut f = Feedback::new(true);
        let cfg = SoundConfig {
            screenshots: true,
            theme: SoundTheme::Soft,
            ..Default::default()
        };
        f.settings = Some(cfg);
        let issued = Instant::now();
        let now = issued + tessera_audio::MAX_LATENESS + Duration::from_millis(1);
        assert!(f.select(Event::ScreenshotSaved, issued, now).is_none());
        assert!(f.select(Event::SoundPreview, now, now).is_some());
        assert!(f.select(Event::SoundPreview, now, now).is_none());
        assert_eq!(
            f.select(Event::ScreenshotSaved, now, now),
            Some((Cue::Saved, cfg))
        );
    }
}
