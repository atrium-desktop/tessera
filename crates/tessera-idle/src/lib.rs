//! Pure staged-idle policy used by the daemon and tests.

#![forbid(unsafe_code)]

use std::time::Duration;
use tessera_desktop::power::IdleStageSelector;
use tessera_desktop::power::PowerMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdlePolicy {
    pub dim_after: Option<Duration>,
    pub lock_after: Option<Duration>,
    pub display_off_after: Option<Duration>,
    pub suspend_after: Option<Duration>,
    pub dim_percent: u8,
    /// Session power mode (ADR-0140): which stages stay armed. The mode
    /// filters the armed set at [`IdlePolicy::stages`]; timeouts and the
    /// security validation remain the mode-free product policy.
    pub mode: PowerMode,
}

impl Default for IdlePolicy {
    fn default() -> Self {
        Self {
            dim_after: Some(Duration::from_secs(5 * 60)),
            lock_after: Some(Duration::from_secs(10 * 60)),
            display_off_after: Some(Duration::from_secs(11 * 60)),
            suspend_after: Some(Duration::from_secs(30 * 60)),
            dim_percent: 30,
            mode: PowerMode::Balanced,
        }
    }
}

impl IdlePolicy {
    pub fn validate(self) -> Result<Self, &'static str> {
        if !(1..=100).contains(&self.dim_percent) {
            return Err("idle dim percentage must be inside 1..=100");
        }
        let maximum = Duration::from_secs(u64::from(
            tessera_desktop::settings::IdleSettings::MAX_TIMEOUT_SECONDS,
        ));
        if [
            self.dim_after,
            self.lock_after,
            self.display_off_after,
            self.suspend_after,
        ]
        .into_iter()
        .flatten()
        .any(|timeout| timeout > maximum)
        {
            return Err("idle timeout is longer than seven days");
        }
        if (self.display_off_after.is_some() || self.suspend_after.is_some())
            && self.lock_after.is_none()
        {
            return Err("locking must be enabled before output power-off or suspend");
        }
        let stages = [
            self.dim_after,
            self.lock_after,
            self.display_off_after,
            self.suspend_after,
        ];
        let ordered = stages
            .into_iter()
            .flatten()
            .try_fold(Duration::ZERO, |previous, current| {
                (current > previous).then_some(current)
            })
            .is_some();
        if ordered {
            Ok(self)
        } else {
            Err("enabled idle stages must be strictly increasing")
        }
    }

    pub fn stages(self) -> impl Iterator<Item = (IdleStage, Duration)> {
        self.stages_unfiltered()
            .filter(|(stage, _)| self.mode_armed(*stage))
            .collect::<Vec<_>>()
            .into_iter()
    }

    /// Every stage whose product timeout is enabled, ignoring the session
    /// power mode. Validation and re-arm decisions use this set so a mode can
    /// never weaken the security ordering of the underlying policy.
    pub fn stages_unfiltered(self) -> impl Iterator<Item = (IdleStage, Duration)> {
        [
            self.dim_after.map(|timeout| (IdleStage::Dim, timeout)),
            self.lock_after.map(|timeout| (IdleStage::Lock, timeout)),
            self.display_off_after
                .map(|timeout| (IdleStage::DisplayOff, timeout)),
            self.suspend_after
                .map(|timeout| (IdleStage::Suspend, timeout)),
        ]
        .into_iter()
        .flatten()
    }

    /// Whether the session power mode keeps `stage` armed (ADR-0140). The
    /// product timeouts are unchanged: a disarmed stage simply never arms a
    /// notification, so its timer never starts.
    fn mode_armed(self, stage: IdleStage) -> bool {
        let selector = match stage {
            IdleStage::Dim => IdleStageSelector::Dim,
            IdleStage::Lock => IdleStageSelector::Lock,
            IdleStage::DisplayOff => IdleStageSelector::DisplayOff,
            IdleStage::Suspend => IdleStageSelector::Suspend,
        };
        self.mode.armed_stages().contains(&selector)
    }

    /// The stages this policy arms, as a count for diagnostics.
    pub fn armed_stage_count(self) -> usize {
        self.stages().count()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IdleStage {
    Dim,
    Lock,
    DisplayOff,
    Suspend,
}

/// One `org.freedesktop.ScreenSaver.Inhibit` holder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenSaverInhibitor {
    /// Unique bus name of the caller (`:1.42`); its disappearance releases
    /// every cookie it holds.
    pub owner: String,
    pub application: String,
    pub reason: String,
}

/// Cookie registry behind the session-bus `org.freedesktop.ScreenSaver`
/// bridge (ADR-0271). Pure: the D-Bus thread feeds it calls and
/// `NameOwnerChanged` departures, and forwards [`Self::is_active`] to the
/// compositor as one connection-scoped idle inhibitor.
#[derive(Debug, Default)]
pub struct ScreenSaverInhibits {
    next_cookie: u32,
    entries: std::collections::BTreeMap<u32, ScreenSaverInhibitor>,
}

impl ScreenSaverInhibits {
    /// Register an inhibitor and return its cookie: non-zero and not in use.
    pub fn inhibit(&mut self, inhibitor: ScreenSaverInhibitor) -> u32 {
        loop {
            self.next_cookie = self.next_cookie.wrapping_add(1);
            if self.next_cookie != 0 && !self.entries.contains_key(&self.next_cookie) {
                break;
            }
        }
        self.entries.insert(self.next_cookie, inhibitor);
        self.next_cookie
    }

    /// Release `cookie` if `owner` holds it. A peer cannot release another
    /// peer's inhibitor by guessing its cookie.
    pub fn uninhibit(&mut self, owner: &str, cookie: u32) -> bool {
        if self
            .entries
            .get(&cookie)
            .is_some_and(|entry| entry.owner == owner)
        {
            self.entries.remove(&cookie);
            true
        } else {
            false
        }
    }

    /// The peer left the bus: drop everything it held. Returns how many
    /// cookies were released.
    pub fn owner_vanished(&mut self, owner: &str) -> usize {
        let before = self.entries.len();
        self.entries.retain(|_, entry| entry.owner != owner);
        before - self.entries.len()
    }

    /// Forget every cookie (the bus connection itself was lost).
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn is_active(&self) -> bool {
        !self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_security_ordered() {
        IdlePolicy::default().validate().unwrap();
    }

    #[test]
    fn refuses_power_off_before_lock() {
        let policy = IdlePolicy {
            lock_after: Some(Duration::from_secs(60)),
            display_off_after: Some(Duration::from_secs(30)),
            ..IdlePolicy::default()
        };
        assert!(policy.validate().is_err());
    }

    #[test]
    fn refuses_power_stages_without_a_lock_boundary() {
        let policy = IdlePolicy {
            lock_after: None,
            ..IdlePolicy::default()
        };
        assert!(policy.validate().is_err());
    }

    #[test]
    fn refuses_timeouts_outside_the_shared_product_policy() {
        let policy = IdlePolicy {
            suspend_after: Some(Duration::from_secs(
                u64::from(tessera_desktop::settings::IdleSettings::MAX_TIMEOUT_SECONDS) + 1,
            )),
            ..IdlePolicy::default()
        };
        assert!(policy.validate().is_err());
    }

    #[test]
    fn awake_mode_disarms_every_security_stage_but_dim() {
        let policy = IdlePolicy {
            mode: tessera_desktop::power::PowerMode::Awake,
            ..IdlePolicy::default()
        };
        let stages: Vec<_> = policy.stages().map(|(stage, _)| stage).collect();
        assert_eq!(stages, vec![IdleStage::Dim]);
        // The underlying policy still validates: a mode filters, it never
        // rewrites the product timeouts or their ordering.
        assert!(policy.validate().is_ok());
        assert_eq!(policy.stages_unfiltered().count(), 4);
    }

    #[test]
    fn secure_mode_arms_lock_and_dim_only() {
        let policy = IdlePolicy {
            mode: tessera_desktop::power::PowerMode::Secure,
            ..IdlePolicy::default()
        };
        let stages: Vec<_> = policy.stages().map(|(stage, _)| stage).collect();
        assert_eq!(stages, vec![IdleStage::Dim, IdleStage::Lock]);
    }

    #[test]
    fn modes_cannot_disable_dim_when_it_is_the_only_armed_stage() {
        // Awake keeps Dim armed: the display always has *some* idle
        // response, so a forgotten mode cannot burn a static image in.
        for mode in tessera_desktop::power::PowerMode::ALL {
            let policy = IdlePolicy {
                mode,
                ..IdlePolicy::default()
            };
            assert!(policy.stages().count() >= 1, "{mode:?} arms nothing");
        }
    }

    fn holder(owner: &str) -> ScreenSaverInhibitor {
        ScreenSaverInhibitor {
            owner: owner.to_owned(),
            application: "mpv".to_owned(),
            reason: "playing".to_owned(),
        }
    }

    #[test]
    fn test_inv_arch_167_screensaver_cookies_are_owner_checked() {
        let mut inhibits = ScreenSaverInhibits::default();
        let first = inhibits.inhibit(holder(":1.10"));
        let second = inhibits.inhibit(holder(":1.11"));
        assert_ne!(first, 0);
        assert_ne!(first, second);
        assert!(inhibits.is_active());
        // Another peer cannot release a cookie it does not hold.
        assert!(!inhibits.uninhibit(":1.11", first));
        assert_eq!(inhibits.len(), 2);
        assert!(inhibits.uninhibit(":1.10", first));
        assert!(!inhibits.uninhibit(":1.10", first));
        assert!(inhibits.uninhibit(":1.11", second));
        assert!(!inhibits.is_active());
    }

    #[test]
    fn test_inv_arch_167_a_vanished_peer_releases_all_of_its_cookies() {
        let mut inhibits = ScreenSaverInhibits::default();
        inhibits.inhibit(holder(":1.10"));
        inhibits.inhibit(holder(":1.10"));
        let kept = inhibits.inhibit(holder(":1.11"));
        assert_eq!(inhibits.owner_vanished(":1.10"), 2);
        assert!(inhibits.is_active());
        assert_eq!(inhibits.owner_vanished(":1.99"), 0);
        assert!(inhibits.uninhibit(":1.11", kept));
        assert!(!inhibits.is_active());
    }

    #[test]
    fn cookies_skip_zero_and_live_values_when_wrapping() {
        let mut inhibits = ScreenSaverInhibits {
            next_cookie: u32::MAX - 1,
            ..ScreenSaverInhibits::default()
        };
        let live = inhibits.inhibit(holder(":1.1"));
        assert_eq!(live, u32::MAX);
        let wrapped = inhibits.inhibit(holder(":1.1"));
        assert_eq!(wrapped, 1, "zero is never issued");
        inhibits.next_cookie = u32::MAX - 1;
        assert_eq!(
            inhibits.inhibit(holder(":1.1")),
            2,
            "live cookies are skipped"
        );
    }
}
