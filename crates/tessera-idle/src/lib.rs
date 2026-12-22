//! Pure staged-idle policy used by the daemon and tests.

#![forbid(unsafe_code)]

pub use tessera_desktop::settings::IdleSettings as IdlePolicy;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdleStage {
    Dim,
    Lock,
    DisplayOff,
    Suspend,
}

/// The display notification is created only after a secure frame. The
/// suspend notification continues measuring inactivity across this boundary.
pub fn stages(policy: IdlePolicy) -> impl Iterator<Item = (IdleStage, u32)> {
    [
        (IdleStage::Dim, policy.dim_after_seconds),
        (IdleStage::Lock, policy.lock_after_seconds),
        (IdleStage::Suspend, policy.suspend_after_seconds),
    ]
    .into_iter()
    .filter(move |(_, seconds)| policy.enabled && *seconds > 0)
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
    fn display_off_has_no_unlocked_notification() {
        let p = IdlePolicy::default();
        assert_eq!(
            stages(p).collect::<Vec<_>>(),
            [(IdleStage::Dim, 300), (IdleStage::Lock, 600)]
        );
        let manual = IdlePolicy {
            lock_after_seconds: 0,
            ..p
        };
        manual.validate().unwrap();
        assert_eq!(stages(manual).count(), 1);
        assert!(
            IdlePolicy {
                suspend_after_seconds: 900,
                ..manual
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn nested_ownership_retains_only_lock() {
        let p = IdlePolicy {
            suspend_after_seconds: 900,
            ..Default::default()
        };
        assert_eq!(
            stages(p.effective(true)).collect::<Vec<_>>(),
            [(IdleStage::Lock, 600)]
        );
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
