//! Low-battery reporting, in two tiers.
//!
//! A configured `[battery] warn_at` threshold means "tell the user their charge
//! crossed this line". That is not the same as "stop what they are doing", and
//! treating it as though it were is how a status readout turns into an
//! interruption: the previous design raised a full-screen modal barrier on every
//! threshold, so a user typing mid-drop was stopped to be told something a skylight
//! would have covered.
//!
//! The tiers are therefore:
//!
//! * **Every threshold above the lowest** raises the transient system OSD — a
//!   reading in the corner for a couple of seconds that never takes the
//!   pointer or the keyboard.
//! * **The lowest threshold** raises the barrier, because that is the crossing
//!   after which the session actually ends.
//!
//! Both are presented by the shell client (ADR-0297). A crossing observed
//! while no shell panel is bound is not latched, so a restarted shell still
//! receives it on the next sample.
//!
//! Once per threshold per discharge cycle, recovery rearm, and charge reset all
//! live in the tested latch (`tessera_desktop::system::BatteryWarningLatches`);
//! this module only gates and forwards.

use super::*;

/// External power transition observed across system status samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PowerTransition {
    /// External power was connected (`on_battery`: `true` -> `false`).
    PluggedIn,
    /// External power was disconnected (`on_battery`: `false` -> `true`).
    Unplugged,
}

/// Tracks external power source transitions for Skylight and audible feedback.
///
/// Uses `power.on_battery` rather than `battery.charging` so charge-limit
/// thresholds (e.g. holding at 80%) or full batteries never emit false
/// unplug/plug events.
#[derive(Debug, Default)]
pub(super) struct PowerSourceTracker {
    last_on_battery: Option<bool>,
}

impl PowerSourceTracker {
    /// Establish a silent startup baseline from the initial system status.
    pub(super) fn seed(has_battery: bool, on_battery: bool) -> Self {
        Self {
            last_on_battery: has_battery.then_some(on_battery),
        }
    }

    /// Observe a sample and report a transition only when external power
    /// actually flips on a machine with a system battery.
    pub(super) fn observe(
        &mut self,
        has_battery: bool,
        on_battery: bool,
    ) -> Option<PowerTransition> {
        if !has_battery {
            self.last_on_battery = None;
            return None;
        }
        let previous = self.last_on_battery.replace(on_battery)?;
        match (previous, on_battery) {
            (true, false) => Some(PowerTransition::PluggedIn),
            (false, true) => Some(PowerTransition::Unplugged),
            _ => None,
        }
    }
}

impl CompositorRuntime<'_> {
    /// Report external power connection/disconnection to Skylight and feedback,
    /// and cancel any open low-battery modal barrier on plug-in.
    ///
    /// Transitions observed while the session is locked or protected still
    /// advance the baseline so unlocking later never replays stale plug events.
    pub(super) fn poll_power_source_change(&mut self) {
        let battery = self.probes.system_status.battery;
        let on_battery = self.probes.system_status.power.on_battery;
        let Some(transition) = self
            .probes
            .power_source_tracker
            .observe(battery.is_some(), on_battery)
        else {
            return;
        };
        let Some(battery) = battery else {
            return;
        };
        if transition == PowerTransition::PluggedIn && self.server.shell_panel_bound() {
            self.server
                .send_shell_command(&tessera_wayland::ShellCommand::CancelBatteryAlert);
        }
        if self.desktop_unavailable()
            || self.protected_desktop()
            || self.shell.reel_active()
            || !self.server.shell_panel_bound()
        {
            return;
        }
        let on_battery = transition == PowerTransition::Unplugged;
        self.feedback_event(
            super::feedback::Event::PowerSource { on_battery },
            std::time::Instant::now(),
        );
        let kind = if on_battery {
            tessera_wayland::ShellOsdKind::PowerDisconnected
        } else {
            tessera_wayland::ShellOsdKind::PowerConnected
        };
        self.server
            .send_shell_command(&tessera_wayland::ShellCommand::ShowOsd(
                tessera_wayland::ShellOsd {
                    kind,
                    title: self.shell.localizer().osd_power_source(
                        on_battery,
                        battery.charging,
                        battery.percent,
                    ),
                    detail: None,
                    level: Some(battery.percent),
                    critical: false,
                },
            ));
    }
    /// Evaluate the latest battery sample against the live `[battery]`
    /// thresholds and open the alert chrome on a fresh crossing.
    ///
    /// Skipped without latching while the session is locked or inactive, or
    /// while another modal owns the chrome layer (the same predicates the
    /// pick/prompt control paths enforce, plus the exclusive keyboard
    /// surfaces); the status cadence retries a skipped warning on the next
    /// sample. An already-open alert is not a gate: a deeper crossing
    /// escalates it in place to the critical wording.
    pub(super) fn poll_battery_warning(&mut self) {
        let Some(battery) = self.probes.system_status.battery else {
            return;
        };
        if self.desktop_unavailable() {
            return;
        }
        if self.protected_desktop() || self.shell.reel_active() || !self.server.shell_panel_bound()
        {
            return;
        }
        let thresholds = self
            .config
            .as_ref()
            .map(|config| config.battery.warn_at.as_slice())
            .unwrap_or(&[]);
        let Some(threshold) =
            self.probes
                .battery_latches
                .poll(battery.percent, battery.charging, thresholds)
        else {
            return;
        };
        // The lowest configured threshold is the one that ends the session.
        let critical = thresholds.iter().min().copied() == Some(threshold);
        self.feedback_event(
            super::feedback::Event::BatteryLow { critical },
            std::time::Instant::now(),
        );
        if critical {
            self.server
                .send_shell_command(&tessera_wayland::ShellCommand::BatteryAlert {
                    percent: battery.percent,
                    critical,
                });
        } else {
            self.server
                .send_shell_command(&tessera_wayland::ShellCommand::ShowOsd(
                    tessera_wayland::ShellOsd {
                        kind: tessera_wayland::ShellOsdKind::Battery,
                        title: self
                            .shell
                            .localizer()
                            .osd_battery_low(battery.percent, false),
                        detail: None,
                        level: Some(battery.percent),
                        critical: false,
                    },
                ));
        }
    }
}

#[cfg(test)]
mod tests {
    use tessera_desktop::settings::BatterySettings;
    use tessera_desktop::system::BatteryWarningLatches;

    /// The tier a crossing belongs to. The compositor's `poll_battery_warning`
    /// reads the same two facts, so this pins the policy the user actually
    /// experiences: a skylight for every threshold, a barrier only for the one
    /// that ends the session.
    fn tier_for(crossed: u8, thresholds: &[u8]) -> &'static str {
        if thresholds.iter().min().copied() == Some(crossed) {
            "barrier"
        } else {
            "osd"
        }
    }

    #[test]
    fn every_threshold_above_the_lowest_is_a_skylight_not_a_barrier() {
        let thresholds = BatterySettings::default().warn_at;
        assert_eq!(thresholds, vec![20, 5], "the shipped policy is unchanged");
        assert_eq!(tier_for(20, &thresholds), "osd");
        assert_eq!(tier_for(5, &thresholds), "barrier");
    }

    #[test]
    fn a_three_tier_policy_puts_exactly_one_barrier_at_the_end() {
        let thresholds = vec![30, 15, 5];
        assert_eq!(tier_for(30, &thresholds), "osd");
        assert_eq!(tier_for(15, &thresholds), "osd");
        assert_eq!(tier_for(5, &thresholds), "barrier");
        // One barrier per configured policy, no matter how many thresholds.
        let barriers = thresholds
            .iter()
            .filter(|percent| tier_for(**percent, &thresholds) == "barrier")
            .count();
        assert_eq!(barriers, 1);
    }

    #[test]
    fn a_fast_drop_reports_one_reading_at_the_worst_crossing() {
        let thresholds = vec![20, 5];
        let mut latches = BatteryWarningLatches::default();
        // Dropping through both thresholds in one sample reports the lower one
        // once; the softer reading is not owed to the user afterwards.
        assert_eq!(latches.poll(3, false, &thresholds), Some(5));
        assert_eq!(latches.poll(3, false, &thresholds), None);
        assert_eq!(latches.poll(19, false, &thresholds), None);
    }

    #[test]
    fn charging_rearms_the_next_discharge() {
        let thresholds = vec![20, 5];
        let mut latches = BatteryWarningLatches::default();
        assert_eq!(latches.poll(20, false, &thresholds), Some(20));
        assert_eq!(latches.poll(20, false, &thresholds), None);
        // Plugging in clears the latches, so the next discharge reports again.
        assert_eq!(latches.poll(90, true, &thresholds), None);
        assert_eq!(latches.poll(20, false, &thresholds), Some(20));
    }

    #[test]
    fn an_empty_threshold_list_reports_nothing() {
        let mut latches = BatteryWarningLatches::default();
        assert_eq!(latches.poll(1, false, &[]), None);
    }

    #[test]
    fn power_source_tracker_establishes_silent_baseline_and_detects_flips() {
        use super::{PowerSourceTracker, PowerTransition};

        let mut tracker = PowerSourceTracker::default();
        assert_eq!(tracker.observe(true, true), None);
        assert_eq!(tracker.observe(true, true), None);
        assert_eq!(
            tracker.observe(true, false),
            Some(PowerTransition::PluggedIn)
        );
        assert_eq!(tracker.observe(true, false), None);
        assert_eq!(
            tracker.observe(true, true),
            Some(PowerTransition::Unplugged)
        );
    }

    #[test]
    fn power_source_tracker_seeded_ignores_steady_state_and_desktops() {
        use super::{PowerSourceTracker, PowerTransition};

        let mut laptop = PowerSourceTracker::seed(true, false);
        assert_eq!(laptop.observe(true, false), None);
        assert_eq!(laptop.observe(true, true), Some(PowerTransition::Unplugged));

        // Desktop without a system battery never emits transitions.
        let mut desktop = PowerSourceTracker::seed(false, false);
        assert_eq!(desktop.observe(false, false), None);
        assert_eq!(desktop.observe(false, true), None);

        // Losing the battery resets the baseline; re-attaching does not spuriously fire.
        assert_eq!(laptop.observe(false, false), None);
        assert_eq!(laptop.observe(true, false), None);
    }
}
