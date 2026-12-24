//! Desktop session composition and application use cases.

use tessera_platform::Backend;
use tessera_platform::drm::DrmError;
use tessera_platform::host::{BackendKind, HardwareCursor, Host, HostError};

mod casting;
mod cursor;
mod runtime;

pub use runtime::run;

/// Persistent (level) input state carried across frames. Per-frame edges
/// (mouse pressed/released, scroll, text, key events) are *not* held here;
/// they are built fresh each frame from backend events and live only for the
/// iteration. This matches optics-ui's contract that the host owns edge derivation
/// (see the `optics_ui::Input` docstring) and mirrors window's wayland host
/// `drain_input` pattern. Keeping level state separate from per-frame edges
/// guarantees a press/release edge can never leak into the next frame and
/// trigger phantom clicks in immediate-mode widgets.
struct InputAccumulator {
    cursor: (f32, f32),
    mouse_down: [bool; 3],
    display_size: (f32, f32),
}

impl InputAccumulator {
    fn new(display_size: (f32, f32)) -> Self {
        // The first frame already evaluates hot zones before any pointer motion.
        Self {
            cursor: (display_size.0 * 0.5, display_size.1 * 0.5),
            mouse_down: [false; 3],
            display_size,
        }
    }

    /// Mirror of `optics_ui::Input::set_mouse_down` so callers can update the
    /// level state alongside the per-frame snapshot through the same
    /// `optics_ui::MouseButton` key.
    fn set_mouse_down(&mut self, b: optics_ui::MouseButton, down: bool) {
        let idx = match b {
            optics_ui::MouseButton::Left => 0,
            optics_ui::MouseButton::Right => 1,
            optics_ui::MouseButton::Middle => 2,
        };
        self.mouse_down[idx] = down;
    }
}

mod engine;
mod registry;

pub mod audio;
pub mod bluetooth;
mod host_command;
mod host_system;
pub mod network;

#[test]
fn startup_cursor_is_centered_in_logical_space() {
    let input = InputAccumulator::new((1280.0, 720.0));
    assert_eq!(input.cursor, (640.0, 360.0));
}
