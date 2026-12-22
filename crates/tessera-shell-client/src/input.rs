//! Seat input for the panel: pointer events folded into one optics-ui input
//! snapshot per frame, and keyboard presses resolved to chrome key events
//! with client-side repeat (`wl_keyboard.repeat_info`).

use std::time::{Duration, Instant};

use optics_ui::{Input, MouseButton};
use tessera_primitives::input::{KeyChar, Mods};
use tessera_wl_client::{AxisScroll, BTN_LEFT, BTN_MIDDLE, BTN_RIGHT, KeyEvent};

/// Pixels one discrete wheel notch scrolls when the device reports only
/// notches.
const LINE_PIXELS: f32 = 48.0;
const BUTTONS: [MouseButton; 3] = [MouseButton::Left, MouseButton::Right, MouseButton::Middle];
/// Where the cursor is reported while it is not over the panel's input
/// region, so no widget is hovered.
const AWAY: (f32, f32) = (-10_000.0, -10_000.0);

fn button_index(button: u32) -> Option<usize> {
    match button {
        BTN_LEFT => Some(0),
        BTN_RIGHT => Some(1),
        BTN_MIDDLE => Some(2),
        _ => None,
    }
}

/// Pointer state between two frames. Levels (cursor, held buttons) persist;
/// edges (presses, releases, scroll) are consumed by [`Pointer::take_frame`].
#[derive(Default)]
pub struct Pointer {
    cursor: Option<(f32, f32)>,
    down: [bool; 3],
    pressed: [bool; 3],
    released: [bool; 3],
    scroll: (f32, f32),
}

impl Pointer {
    pub fn moved(&mut self, position: (f64, f64)) {
        self.cursor = Some((position.0 as f32, position.1 as f32));
    }

    pub fn left(&mut self) {
        self.cursor = None;
        // A button held across the region edge must not stay latched.
        for index in 0..3 {
            if self.down[index] {
                self.down[index] = false;
                self.released[index] = true;
            }
        }
    }

    pub fn button(&mut self, button: u32, pressed: bool) {
        let Some(index) = button_index(button) else {
            return;
        };
        self.down[index] = pressed;
        if pressed {
            self.pressed[index] = true;
        } else {
            self.released[index] = true;
        }
    }

    pub fn axis(&mut self, horizontal: AxisScroll, vertical: AxisScroll) {
        let pixels = |axis: AxisScroll| {
            if axis.absolute != 0.0 {
                axis.absolute as f32
            } else {
                axis.discrete as f32 * LINE_PIXELS
            }
        };
        // Wayland reports movement into the document (right/down positive).
        // Optics accepts the displacement of the content (left/up negative).
        self.scroll.0 -= pixels(horizontal);
        self.scroll.1 -= pixels(vertical);
    }

    pub fn position(&self) -> Option<(f32, f32)> {
        self.cursor
    }

    /// Build this frame's optics-ui input and reset the edges.
    pub fn take_frame(&mut self, size: (f32, f32), dt: f32) -> Input {
        let mut input = Input::new(size, dt);
        let (x, y) = self.cursor.unwrap_or(AWAY);
        input.set_cursor(x, y);
        for (index, button) in BUTTONS.into_iter().enumerate() {
            input.set_mouse_down(button, self.down[index]);
            input.set_mouse_pressed(button, self.pressed[index]);
            input.set_mouse_released(button, self.released[index]);
        }
        if self.scroll != (0.0, 0.0) {
            input.set_scroll_pixels(self.scroll.0, self.scroll.1);
        }
        self.pressed = [false; 3];
        self.released = [false; 3];
        self.scroll = (0.0, 0.0);
        input
    }
}

/// Chrome key events from the panel's keyboard focus, with repeat.
pub struct Keyboard {
    depressed: u32,
    /// `(rate per second, delay)`; a zero rate disables repeat.
    repeat: (u32, Duration),
    held: Option<Held>,
}

struct Held {
    raw_code: u32,
    key: KeyChar,
    next: Instant,
}

impl Default for Keyboard {
    fn default() -> Self {
        Self {
            depressed: 0,
            // The protocol default until the compositor says otherwise.
            repeat: (25, Duration::from_millis(600)),
            held: None,
        }
    }
}

impl Keyboard {
    pub fn modifiers(&mut self, depressed: u32) {
        self.depressed = depressed;
    }

    pub fn repeat_info(&mut self, rate: i32, delay: i32) {
        self.repeat = (
            u32::try_from(rate).unwrap_or(0),
            Duration::from_millis(u64::try_from(delay).unwrap_or(0)),
        );
    }

    /// Focus left the panel: nothing is held any more.
    pub fn left(&mut self) {
        self.held = None;
    }

    /// Resolve a key edge. A press yields its chrome event and arms repeat
    /// when `repeatable` is true; a release yields nothing and stops repeating
    /// that key. Non-repeatable keys (such as modifiers) never arm repeat or
    /// disturb an already-held repeatable key.
    pub fn key(
        &mut self,
        event: &KeyEvent,
        pressed: bool,
        repeatable: bool,
        now: Instant,
    ) -> Option<KeyChar> {
        if !pressed {
            if self
                .held
                .as_ref()
                .is_some_and(|held| held.raw_code == event.raw_code)
            {
                self.held = None;
            }
            return None;
        }
        let key = KeyChar {
            keysym: event.keysym.raw(),
            ch: event.utf8.as_deref().and_then(single_printable),
            mods: Mods(self.depressed),
        };
        if repeatable {
            self.held = (self.repeat.0 > 0).then(|| Held {
                raw_code: event.raw_code,
                key,
                next: now + self.repeat.1,
            });
        }
        Some(key)
    }

    /// Repeats due at `now`, in order.
    pub fn repeats(&mut self, now: Instant) -> Vec<KeyChar> {
        let mut due = Vec::new();
        let interval = Duration::from_secs(1) / self.repeat.0.max(1);
        if let Some(held) = self.held.as_mut() {
            while held.next <= now && due.len() < 64 {
                due.push(held.key);
                held.next += interval;
            }
        }
        due
    }

    /// When the next repeat falls due.
    pub fn next_repeat(&self) -> Option<Instant> {
        self.held.as_ref().map(|held| held.next)
    }
}

/// The character a press produced, when it is exactly one printable one.
fn single_printable(text: &str) -> Option<char> {
    let mut chars = text.chars();
    let first = chars.next()?;
    (chars.next().is_none() && !first.is_control()).then_some(first)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessera_wl_client::Keysym;

    fn event(raw_code: u32, utf8: Option<&str>) -> KeyEvent {
        KeyEvent {
            raw_code,
            keysym: Keysym::a,
            utf8: utf8.map(str::to_owned),
            time: 0,
        }
    }

    #[test]
    fn a_press_resolves_text_and_modifiers_and_a_release_resolves_nothing() {
        let mut keyboard = Keyboard::default();
        keyboard.modifiers(Mods::SHIFT.0);
        let now = Instant::now();
        let key = keyboard
            .key(&event(38, Some("A")), true, true, now)
            .unwrap();
        assert_eq!(key.ch, Some('A'));
        assert!(key.mods.has(Mods::SHIFT));
        assert!(keyboard.key(&event(38, None), false, true, now).is_none());
        assert!(keyboard.next_repeat().is_none());
    }

    #[test]
    fn control_text_is_not_a_character() {
        let mut keyboard = Keyboard::default();
        let key = keyboard
            .key(&event(9, Some("\u{1b}")), true, true, Instant::now())
            .unwrap();
        assert_eq!(key.ch, None);
    }

    #[test]
    fn a_held_key_repeats_after_the_delay_at_the_rate() {
        let mut keyboard = Keyboard::default();
        keyboard.repeat_info(10, 500);
        let now = Instant::now();
        keyboard.key(&event(22, None), true, true, now);
        assert!(
            keyboard
                .repeats(now + Duration::from_millis(499))
                .is_empty()
        );
        assert_eq!(keyboard.repeats(now + Duration::from_millis(500)).len(), 1);
        assert_eq!(keyboard.repeats(now + Duration::from_millis(800)).len(), 3);
        keyboard.left();
        assert!(keyboard.repeats(now + Duration::from_secs(5)).is_empty());
    }

    #[test]
    fn non_repeatable_keys_never_arm_repeat_or_clobber_a_held_key() {
        let mut keyboard = Keyboard::default();
        keyboard.repeat_info(10, 500);
        let now = Instant::now();
        keyboard.key(&event(50, None), true, false, now);
        assert!(keyboard.next_repeat().is_none());
        assert!(keyboard.repeats(now + Duration::from_secs(2)).is_empty());

        // Holding a repeatable key and pressing a modifier keeps repeating the
        // original repeatable key.
        keyboard.key(&event(22, Some("a")), true, true, now);
        keyboard.key(
            &event(50, None),
            true,
            false,
            now + Duration::from_millis(100),
        );
        let due = keyboard.repeats(now + Duration::from_millis(500));
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].ch, Some('a'));
    }

    #[test]
    fn a_zero_rate_disables_repeat() {
        let mut keyboard = Keyboard::default();
        keyboard.repeat_info(0, 100);
        keyboard.key(&event(22, None), true, true, Instant::now());
        assert!(keyboard.next_repeat().is_none());
    }

    #[test]
    fn leaving_releases_held_buttons_as_edges() {
        let mut pointer = Pointer::default();
        pointer.moved((5.0, 5.0));
        pointer.button(BTN_LEFT, true);
        let _ = pointer.take_frame((100.0, 100.0), 0.0);
        pointer.left();
        assert!(pointer.position().is_none());
        let input = pointer.take_frame((100.0, 100.0), 0.0);
        assert!(input.mouse_released(MouseButton::Left));
        assert!(!input.mouse_down(MouseButton::Left));
    }
}
