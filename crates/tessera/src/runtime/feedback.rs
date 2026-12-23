//! Semantic session events and their audible presentation (ADR-0318).
use super::CompositorRuntime;
use std::{
    collections::BTreeSet,
    sync::Arc,
    time::{Duration, Instant},
};
use tessera_audio::{Playback, Priority, RATE};
use tessera_config::{SoundConfig, SoundTheme};
use tessera_design::sound::{Cue, Palette};
use tessera_desktop::system::{BluetoothLinkState, SystemStatus, WifiLinkState};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Event {
    VolumeAdjusted,
    SoundPreview,
    NotificationPosted,
    WifiLink { connected: bool },
    BluetoothLink { connected: bool },
    ScreenshotSaved,
    BatteryLow { critical: bool },
    PowerSource { on_battery: bool },
}

type Bank = [Arc<[i16]>; Cue::ALL.len()];

fn bank(palette: Palette) -> Bank {
    Cue::ALL.map(|cue| palette.render(cue, RATE))
}

fn priority(cue: Cue) -> Priority {
    match cue {
        Cue::Slide
        | Cue::Tick
        | Cue::Arrival
        | Cue::Saved
        | Cue::WifiConnected
        | Cue::WifiDisconnected
        | Cue::BluetoothConnected
        | Cue::BluetoothDisconnected
        | Cue::PowerConnected
        | Cue::PowerDisconnected => Priority::Interaction,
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
    wifi: Option<bool>,
    bluetooth: Option<BTreeSet<String>>,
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
            wifi: None,
            bluetooth: None,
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

    // Track authoritative revisions separately from SystemStatus. A host
    // probe may already have copied the same snapshot before reconciliation.
    // Establish a silent baseline at startup and after service loss.
    pub(super) fn observe_wifi(
        &mut self,
        snapshot: &tessera_network::NetworkSnapshot,
    ) -> Option<Event> {
        if !snapshot.available || snapshot.wifi_enabled.is_none() {
            self.wifi = None;
            return None;
        }
        let connected = match snapshot.wifi_state {
            WifiLinkState::Connected => true,
            WifiLinkState::Disabled | WifiLinkState::Disconnected => false,
            WifiLinkState::Connecting => {
                self.wifi.get_or_insert(false);
                return None;
            }
            WifiLinkState::Scanning => return None,
        };
        let previous = self.wifi.replace(connected)?;
        (previous != connected).then_some(Event::WifiLink { connected })
    }

    pub(super) fn observe_bluetooth(
        &mut self,
        snapshot: &crate::bluetooth::BluetoothSnapshot,
    ) -> Option<Event> {
        if snapshot.enabled.is_none() || snapshot.state == BluetoothLinkState::Unavailable {
            self.bluetooth = None;
            return None;
        }
        let links = snapshot
            .devices
            .iter()
            .filter(|d| d.connected && snapshot.enabled == Some(true))
            .map(|d| d.address.clone())
            .collect::<BTreeSet<_>>();
        // One cue per batch. Prefer the incoming device on a handoff.
        let previous = self.bluetooth.replace(links)?;
        let current = self.bluetooth.as_ref()?;
        (current != &previous).then(|| Event::BluetoothLink {
            connected: !current.is_subset(&previous),
        })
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
            Event::WifiLink { connected } if cfg.notifications => (
                if connected {
                    Cue::WifiConnected
                } else {
                    Cue::WifiDisconnected
                },
                1200,
            ),
            Event::BluetoothLink { connected } if cfg.notifications => (
                if connected {
                    Cue::BluetoothConnected
                } else {
                    Cue::BluetoothDisconnected
                },
                1200,
            ),
            Event::BatteryLow { critical: false } if cfg.battery => (Cue::Low, 1000),
            Event::BatteryLow { critical: true } if cfg.battery => (Cue::Critical, 1000),
            Event::PowerSource { on_battery } if cfg.battery => (
                if on_battery {
                    Cue::PowerDisconnected
                } else {
                    Cue::PowerConnected
                },
                1200,
            ),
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
    fn wifi_only_announces_confirmed_edges() {
        use WifiLinkState::*;
        let mut f = Feedback::new(true);
        let mut observe = |state: Option<WifiLinkState>| {
            f.observe_wifi(&tessera_network::NetworkSnapshot {
                available: state.is_some(),
                wifi_enabled: state.map(|s| s != Disabled),
                wifi_state: state.unwrap_or_default(),
                ..Default::default()
            })
        };
        for state in [Connected, Scanning, Connected, Connecting, Connected] {
            assert_eq!(observe(Some(state)), None);
        }
        assert_eq!(
            observe(Some(Disconnected)),
            Some(Event::WifiLink { connected: false })
        );
        assert_eq!(observe(Some(Connecting)), None);
        assert_eq!(
            observe(Some(Connected)),
            Some(Event::WifiLink { connected: true })
        );
        assert_eq!(observe(None), None);
        assert_eq!(observe(Some(Disconnected)), None);
    }

    #[test]
    fn bluetooth_tracks_devices_across_reordering_and_handoffs() {
        let mut f = Feedback::new(true);
        let mut observe = |addresses: &[&str]| {
            f.observe_bluetooth(&crate::bluetooth::BluetoothSnapshot {
                enabled: Some(true),
                state: BluetoothLinkState::Connected,
                devices: addresses
                    .iter()
                    .map(|address| tessera_desktop::system::BluetoothDevice {
                        address: address.to_string(),
                        connected: true,
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            })
        };
        let up = Some(Event::BluetoothLink { connected: true });
        assert_eq!(observe(&["a"]), None);
        assert_eq!(observe(&["a", "b"]), up);
        assert_eq!(observe(&["b", "a"]), None);
        assert_eq!(
            observe(&["b"]),
            Some(Event::BluetoothLink { connected: false })
        );
        assert_eq!(observe(&["c"]), up);
        assert_eq!(f.observe_bluetooth(&Default::default()), None);
    }

    #[test]
    fn wireless_and_posts_share_opt_in_but_have_distinct_cues_and_cooldowns() {
        let mut f = Feedback::new(true);
        let now = Instant::now();
        for (event, cue) in [
            (Event::WifiLink { connected: true }, Cue::WifiConnected),
            (Event::WifiLink { connected: false }, Cue::WifiDisconnected),
            (
                Event::BluetoothLink { connected: true },
                Cue::BluetoothConnected,
            ),
            (
                Event::BluetoothLink { connected: false },
                Cue::BluetoothDisconnected,
            ),
            (Event::NotificationPosted, Cue::Arrival),
        ] {
            f.settings = Some(SoundConfig::default());
            assert_eq!(f.select(event, now, now), None);
            let cfg = SoundConfig {
                notifications: true,
                ..Default::default()
            };
            f.settings = Some(cfg);
            assert_eq!(f.select(event, now, now), Some((cue, cfg)));
            assert_eq!(f.select(event, now, now), None);
        }
    }

    #[test]
    fn power_source_events_follow_battery_opt_in_with_distinct_cues_and_cooldowns() {
        let mut f = Feedback::new(true);
        let now = Instant::now();
        for (event, cue) in [
            (
                Event::PowerSource { on_battery: false },
                Cue::PowerConnected,
            ),
            (
                Event::PowerSource { on_battery: true },
                Cue::PowerDisconnected,
            ),
        ] {
            f.settings = Some(SoundConfig {
                battery: false,
                ..Default::default()
            });
            assert_eq!(f.select(event, now, now), None);
            let cfg = SoundConfig {
                battery: true,
                ..Default::default()
            };
            f.settings = Some(cfg);
            assert_eq!(f.select(event, now, now), Some((cue, cfg)));
            assert_eq!(f.select(event, now, now), None);
            let after = now + Duration::from_millis(1200);
            assert_eq!(f.select(event, after, after), Some((cue, cfg)));
        }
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
