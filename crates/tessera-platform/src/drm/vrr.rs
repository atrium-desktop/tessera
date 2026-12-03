//! CRTC `VRR_ENABLED` (adaptive sync) state for one output (ADR-0272).
//!
//! The property is only programmed for a connector whose immutable
//! `vrr_capable` reads 1. Every primary commit restates the last value the
//! kernel accepted; a change is first proven with a CRTC-only `TEST_ONLY`, so
//! a driver that refuses it never turns presentation into a commit-failure
//! loop. The initial value is "off", which also clears whatever a previous
//! DRM master left enabled.

/// Wanted and last-accepted `VRR_ENABLED` values for one CRTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct VrrState {
    pub(super) wanted: bool,
    pub(super) written: bool,
}

impl VrrState {
    /// The value every commit carries: only a proven value.
    pub(super) fn commit_value(&self) -> u64 {
        u64::from(self.written)
    }

    /// Record a new wish. Returns `true` when it differs from the accepted
    /// value and therefore needs a proof.
    pub(super) fn request(&mut self, enabled: bool) -> bool {
        self.wanted = enabled;
        self.wanted != self.written
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_inv_arch_168_commits_carry_only_the_accepted_vrr_value() {
        let mut state = VrrState::default();
        assert_eq!(state.commit_value(), 0, "sessions start with VRR off");
        assert!(state.request(true), "a change needs a TEST_ONLY proof");
        // Until the proof succeeds, commits keep the accepted value.
        assert_eq!(state.commit_value(), 0);
        state.written = state.wanted;
        assert_eq!(state.commit_value(), 1);
        assert!(!state.request(true), "an unchanged wish needs no proof");
        assert!(state.request(false));
    }
}
