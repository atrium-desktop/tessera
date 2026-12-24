//! Physical keyboard accessibility filters: Bounce Keys, Slow Keys, and Sticky Keys.
//!
//! Enforced in accordance with ADR-0166 (Decoupled Native Accessibility Architecture
//! Across Compositor and Optics).

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};
use tessera_primitives::input::{ButtonState, InputEvent};

use tessera_primitives::accessibility::KeyboardAccessibilityConfig;

/// EVDEV Linux keycodes for common modifier keys.
pub const KEY_LEFTSHIFT: u32 = 42;
pub const KEY_RIGHTSHIFT: u32 = 54;
pub const KEY_LEFTCTRL: u32 = 29;
pub const KEY_RIGHTCTRL: u32 = 97;
pub const KEY_LEFTALT: u32 = 56;
pub const KEY_RIGHTALT: u32 = 100;
pub const KEY_LEFTMETA: u32 = 125;
pub const KEY_RIGHTMETA: u32 = 126;

/// State tracking for sticky modifier keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StickyState {
    /// Modifier is released and inactive.
    Inactive,
    /// Modifier is latched for the next single non-modifier key press.
    Latched,
    /// Modifier is locked (double-tapped) until explicitly unlocked.
    Locked,
}

/// State machine tracking Bounce, Slow, and Sticky keys.
#[derive(Debug, Clone, Default)]
pub struct KeyboardAccessibilityFilter {
    config: KeyboardAccessibilityConfig,
    /// Last release timestamp per evdev code (for Bounce Keys).
    last_release: HashMap<u32, Instant>,
    /// Ordered by press, including chords received in one dispatch.
    pending: Vec<(u32, Instant)>,
    /// A rejected press owns its release even after a policy change.
    rejected: HashSet<u32>,
    /// Sticky modifier states per evdev code.
    sticky_modifiers: HashMap<u32, StickyState>,
}

impl KeyboardAccessibilityFilter {
    /// Create a new filter with the specified configuration.
    #[must_use]
    pub fn new(config: KeyboardAccessibilityConfig) -> Self {
        Self {
            config,
            ..Self::default()
        }
    }

    /// Update filter configuration at runtime.
    pub fn set_config(&mut self, config: KeyboardAccessibilityConfig) {
        if config.slow_keys_ms != self.config.slow_keys_ms {
            self.cancel_pending();
        }
        if config.bounce_keys_ms != self.config.bounce_keys_ms {
            self.last_release.clear();
        }
        self.config = config;
        if !self.config.sticky_keys {
            self.sticky_modifiers.clear();
        }
    }

    /// Check if an evdev code corresponds to a modifier key.
    #[must_use]
    pub fn is_modifier(evdev_code: u32) -> bool {
        matches!(
            evdev_code,
            KEY_LEFTSHIFT
                | KEY_RIGHTSHIFT
                | KEY_LEFTCTRL
                | KEY_RIGHTCTRL
                | KEY_LEFTALT
                | KEY_RIGHTALT
                | KEY_LEFTMETA
                | KEY_RIGHTMETA
        )
    }

    pub(crate) fn cancel_pending(&mut self) {
        self.rejected
            .extend(self.pending.drain(..).map(|(code, _)| code));
    }

    fn deadline(&self) -> Option<Instant> {
        self.pending.first().map(|(_, deadline)| *deadline)
    }

    /// Resolve whole physical sequences before XKB, shortcut matching or IME
    /// routing. Synthetic input never shares the physical debounce clock.
    fn filter(&mut self, events: &mut Vec<InputEvent>, now: Instant) {
        let due = self
            .pending
            .partition_point(|(_, deadline)| *deadline <= now);
        if due != 0 {
            events.extend(self.pending.drain(..due).map(|(code, _)| InputEvent::Key {
                code,
                state: ButtonState::Pressed,
            }));
            events.rotate_right(due);
        }
        let mut ready = due;
        events.retain(|event| {
            if ready > 0 {
                ready -= 1;
                return true;
            }
            let InputEvent::Key { code, state } = *event else {
                return true;
            };
            if state.is_pressed() {
                if self.config.bounce_keys_ms > 0
                    && self.last_release.get(&code).is_some_and(|last| {
                        now.duration_since(*last)
                            < Duration::from_millis(self.config.bounce_keys_ms.into())
                    })
                {
                    self.rejected.insert(code);
                    return false;
                }
                if self.config.slow_keys_ms > 0 {
                    self.pending.push((
                        code,
                        now + Duration::from_millis(self.config.slow_keys_ms.into()),
                    ));
                    return false;
                }
                return true;
            }
            if self.rejected.remove(&code) {
                return false;
            }
            if let Some(i) = self.pending.iter().position(|(key, _)| *key == code) {
                self.pending.remove(i);
                return false;
            }
            if self.config.bounce_keys_ms > 0 {
                self.last_release.insert(code, now);
            }
            self.process_release(code);
            true
        });
    }

    fn process_release(&mut self, evdev_code: u32) {
        if self.config.sticky_keys && Self::is_modifier(evdev_code) {
            let current = self
                .sticky_modifiers
                .get(&evdev_code)
                .copied()
                .unwrap_or(StickyState::Inactive);

            let next = match current {
                StickyState::Inactive => StickyState::Latched,
                StickyState::Latched => StickyState::Locked,
                StickyState::Locked => StickyState::Inactive,
            };

            self.sticky_modifiers.insert(evdev_code, next);
        }
    }

    /// Query the sticky state of a modifier.
    #[must_use]
    pub fn sticky_state(&self, evdev_code: u32) -> StickyState {
        self.sticky_modifiers
            .get(&evdev_code)
            .copied()
            .unwrap_or(StickyState::Inactive)
    }

    /// Consume latched modifiers after delivering a non-modifier key event.
    pub fn consume_latched_modifiers(&mut self) {
        if !self.config.sticky_keys {
            return;
        }

        self.sticky_modifiers.retain(|_, state| match state {
            StickyState::Latched => false, // Unlatch after non-modifier press
            StickyState::Locked => true,   // Remain locked
            StickyState::Inactive => false,
        });
    }
}

impl crate::Server {
    /// Apply physical keyboard policy once, before classifying the batch.
    pub fn filter_physical_keys(&mut self, events: &mut Vec<InputEvent>) {
        self.state
            .keyboard_accessibility
            .filter(events, Instant::now());
    }

    /// Cancel unaccepted holds when the seat becomes unavailable.
    pub fn cancel_pending_keys(&mut self) {
        self.state.keyboard_accessibility.cancel_pending();
    }

    /// Wake an idle desktop at the first pending slow-key deadline.
    pub fn next_keyboard_wake_in(&self) -> Option<Duration> {
        self.state
            .keyboard_accessibility
            .deadline()
            .map(|t| t.saturating_duration_since(Instant::now()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: u32, state: ButtonState) -> InputEvent {
        InputEvent::Key { code, state }
    }

    #[test]
    fn bounce_rejects_both_edges_then_accepts_the_next_pair() {
        use ButtonState::{Pressed, Released};
        let mut filter = KeyboardAccessibilityFilter::new(KeyboardAccessibilityConfig {
            bounce_keys_ms: 100,
            ..Default::default()
        });
        let now = Instant::now();
        for (ms, expected) in [(0, 2), (30, 0), (150, 2)] {
            let mut events = vec![key(30, Pressed), key(30, Released)];
            filter.filter(&mut events, now + Duration::from_millis(ms));
            assert_eq!(events.len(), expected);
        }
    }

    #[test]
    fn slow_keys_never_leave_an_unpaired_modifier_in_xkb() {
        use ButtonState::{Pressed, Released};
        let mut server = crate::Server::new_without_listener().unwrap();
        server.set_keyboard_accessibility(KeyboardAccessibilityConfig {
            slow_keys_ms: 300,
            ..Default::default()
        });
        let now = Instant::now();
        let map = tessera_desktop::keybind::Keymap::defaults();
        let mut events = vec![
            key(29, Pressed),
            key(29, Released),
            key(125, Pressed),
            key(15, Pressed),
        ];
        server.state.keyboard_accessibility.filter(&mut events, now);
        assert!(events.is_empty());
        assert_eq!(
            server.state.keyboard_accessibility.deadline(),
            Some(now + Duration::from_millis(300))
        );
        server
            .state
            .keyboard_accessibility
            .filter(&mut events, now + Duration::from_millis(300));
        assert_eq!(
            server.forward_input(&events, &map),
            [tessera_desktop::keybind::Action::CycleFocus]
        );
        let mut ups = vec![key(15, Released), key(125, Released)];
        server
            .state
            .keyboard_accessibility
            .filter(&mut ups, now + Duration::from_millis(400));
        server.forward_input(&ups, &map);
        assert_eq!(server.depressed_modifiers().0, 0);
        assert!(server.state.client_pressed_keys.is_empty());
    }

    #[test]
    fn suspend_cancels_pending_hold_even_if_release_arrives_after_deadline() {
        let mut filter = KeyboardAccessibilityFilter::new(KeyboardAccessibilityConfig {
            slow_keys_ms: 300,
            ..Default::default()
        });
        let now = Instant::now();
        let mut events = vec![key(29, ButtonState::Pressed)];
        filter.filter(&mut events, now);
        filter.cancel_pending();
        events.push(key(29, ButtonState::Released));
        filter.filter(&mut events, now + Duration::from_secs(1));
        assert!(events.is_empty());
        assert!(filter.deadline().is_none());
    }

    #[test]
    fn sticky_keys_cycles_latched_and_locked() {
        let mut filter = KeyboardAccessibilityFilter::new(KeyboardAccessibilityConfig {
            sticky_keys: true,
            ..Default::default()
        });

        // 1st Shift press & release: Latched
        filter.process_release(KEY_LEFTSHIFT);
        assert_eq!(filter.sticky_state(KEY_LEFTSHIFT), StickyState::Latched);

        // Non-modifier key consumed: Latched is cleared
        filter.consume_latched_modifiers();
        assert_eq!(filter.sticky_state(KEY_LEFTSHIFT), StickyState::Inactive);

        // Double tap: Latched -> Locked
        filter.process_release(KEY_LEFTSHIFT);
        assert_eq!(filter.sticky_state(KEY_LEFTSHIFT), StickyState::Latched);

        filter.process_release(KEY_LEFTSHIFT);
        assert_eq!(filter.sticky_state(KEY_LEFTSHIFT), StickyState::Locked);

        // Non-modifier key consumed: Locked REMAINS Locked
        filter.consume_latched_modifiers();
        assert_eq!(filter.sticky_state(KEY_LEFTSHIFT), StickyState::Locked);

        // 3rd press: Unlocked to Inactive
        filter.process_release(KEY_LEFTSHIFT);
        assert_eq!(filter.sticky_state(KEY_LEFTSHIFT), StickyState::Inactive);
    }
}
