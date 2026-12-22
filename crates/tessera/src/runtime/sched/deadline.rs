//! Wall-clock observability for active frames.
/// A per-thread deadline watchdog that observes frame execution and frame
/// pacing stalls under load.
///
/// Unlike naive timers that trip during normal idle sleeps, this watchdog
/// measures active frame execution time and inter-frame intervals while
/// animations or redraws are in-flight.
#[derive(Debug)]
pub struct DeadlineWatchdog {
    budget: std::time::Duration,
}

impl DeadlineWatchdog {
    /// Create a watchdog with the given stall budget.
    pub fn new(budget: std::time::Duration) -> Self {
        Self { budget }
    }

    /// Configured budget.
    pub fn budget(&self) -> std::time::Duration {
        self.budget
    }

    /// Check if a single frame iteration (processing input + layout + render)
    /// exceeded the stall budget.
    pub fn check_execution_stall(
        &self,
        elapsed: std::time::Duration,
    ) -> Option<std::time::Duration> {
        (elapsed > self.budget).then_some(elapsed)
    }

    /// Check if the interval between frames during active redraw/animation
    /// exceeded the stall budget.
    pub fn check_pacing_stall(
        &self,
        animating: bool,
        elapsed: std::time::Duration,
    ) -> Option<std::time::Duration> {
        (animating && elapsed > self.budget).then_some(elapsed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watchdog_evaluates_active_stalls_without_idle_false_positives() {
        let w = DeadlineWatchdog::new(std::time::Duration::from_millis(50));
        // Under budget: no stall
        assert!(
            w.check_execution_stall(std::time::Duration::from_millis(16))
                .is_none()
        );
        // Over budget: stall reported
        assert_eq!(
            w.check_execution_stall(std::time::Duration::from_millis(80)),
            Some(std::time::Duration::from_millis(80))
        );
        // Idle (not animating): long interval does NOT trigger stall
        assert!(
            w.check_pacing_stall(false, std::time::Duration::from_millis(1000))
                .is_none()
        );
        // Active animating: long interval DOES trigger stall
        assert_eq!(
            w.check_pacing_stall(true, std::time::Duration::from_millis(120)),
            Some(std::time::Duration::from_millis(120))
        );
    }
}
