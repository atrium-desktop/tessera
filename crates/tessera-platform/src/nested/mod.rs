//! Nested backend: tessera as a client of a host Wayland session.
//!
//! Brings up an xdg-shell toplevel over raw libwayland-client and creates a
//! `VkSurfaceKHR` on gfx's Vulkan instance via `ash`, so gfx can present into
//! the host window. This is the development backend; a DRM/KMS backend replaces
//! it for bare-TTY operation.

mod ffi;
mod listeners;
mod protocol;
mod runtime;

use std::ffi::{CStr, CString, c_void};
use std::ptr;

use ash::vk::Handle;
use tessera_primitives::Size;
use tessera_primitives::input::InputEvent;
use tessera_primitives::input::PointerAxis;
use tessera_primitives::input::PointerAxisFrame;
use tessera_primitives::input::PointerAxisRelativeDirection;
use tessera_primitives::input::PointerAxisSource;
use tessera_primitives::input::PointerGestureEvent;
use tessera_primitives::input::TextInputEvent;
use tessera_primitives::input::TextInputState;

use crate::Backend;

/// Vulkan instance extensions gfx must enable for a nested Wayland surface.
pub const INSTANCE_EXTENSIONS: [&CStr; 2] = [c"VK_KHR_surface", c"VK_KHR_wayland_surface"];

/// Vulkan device extensions gfx must enable to present (swapchain).
pub const DEVICE_EXTENSIONS: [&CStr; 1] = [c"VK_KHR_swapchain"];

/// Errors bringing up the nested backend.
#[derive(Debug)]
pub enum NestedError {
    /// Could not connect to the host Wayland display (`$WAYLAND_DISPLAY`).
    Connect,
    /// A required global was not advertised by the host.
    MissingGlobal(&'static str),
    /// A `wl_display_roundtrip` failed.
    Roundtrip,
    /// Vulkan surface creation failed.
    Vulkan,
}

impl std::fmt::Display for NestedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Connect => {
                f.write_str("cannot connect to host Wayland display (is WAYLAND_DISPLAY set?)")
            }
            Self::MissingGlobal(global) => {
                write!(f, "host does not advertise required global: {global}")
            }
            Self::Roundtrip => f.write_str("wl_display_roundtrip failed"),
            Self::Vulkan => f.write_str("VkSurfaceKHR creation failed"),
        }
    }
}

impl std::error::Error for NestedError {}

/// Mutable state shared with the C event callbacks via a stable heap pointer.
struct State {
    compositor: *mut ffi::wl_proxy,
    wm_base: *mut ffi::wl_proxy,
    viewporter: *mut ffi::wl_proxy,
    fractional_scale_manager: *mut ffi::wl_proxy,
    cursor_shape_manager: *mut ffi::wl_proxy,
    cursor_shape_device: *mut ffi::wl_proxy,
    pointer_gestures_manager: *mut ffi::wl_proxy,
    gesture_swipe: *mut ffi::wl_proxy,
    gesture_pinch: *mut ffi::wl_proxy,
    gesture_hold: *mut ffi::wl_proxy,
    text_input_manager: *mut ffi::wl_proxy,
    text_input: *mut ffi::wl_proxy,
    seat: *mut ffi::wl_proxy,
    pointer: *mut ffi::wl_proxy,
    keyboard: *mut ffi::wl_proxy,
    last_pointer_serial: u32,
    /// Last absolute position the host pointer reported, used to derive
    /// relative deltas for `InputEvent::PointerMotion`. `None` before the
    /// first enter and after the pointer leaves the window.
    last_pointer_position: Option<(f32, f32)>,
    configured: bool,
    width: i32,
    height: i32,
    pending_width: i32,
    pending_height: i32,
    resized: bool,
    should_close: bool,
    /// Bound `wl_output` globals and the `(scale, refresh_mhz)` each last
    /// advertised. The nested window reads the scale and refresh rate of the
    /// output it currently sits on (`current_output`).
    outputs: Vec<(*mut ffi::wl_proxy, i32, u32)>,
    /// The output the surface most recently entered, or null before the first
    /// `wl_surface.enter`.
    current_output: *mut ffi::wl_proxy,
    /// Effective integer buffer scale (>= 1) for the current output.
    scale: i32,
    /// Refresh rate in millihertz advertised by the host output's
    /// `wl_output.mode`, or 0 before the host has reported one. This is the
    /// nested window's only source of truth for how fast the *outer*
    /// compositor presents, so the inner desktop must pace and publish from it
    /// instead of assuming 60 Hz (Optics ADR-0122, tessera ADR-0196).
    refresh_mhz: u32,
    /// Preferred surface scale in 120ths, supplied by
    /// `wp_fractional_scale_v1`. Used only while `fractional_active` is true.
    preferred_scale_120: u32,
    /// True once both a fractional-scale object and viewport have been
    /// created for the host surface.
    fractional_active: bool,
    /// Set when `scale` changed (output scale event, or the window moved to a
    /// differently-scaled output); drained by `take_resize` so the main loop
    /// rebuilds the swapchain at the new physical size.
    scale_changed: bool,
    /// Set when `refresh_mhz` changed; drained by `take_resize` so the main
    /// loop refreshes `server.set_outputs` with the outer host's cadence.
    mode_changed: bool,
    /// Active `wl_surface.frame` callback proxy while waiting for the outer
    /// compositor to latch our most recently presented frame.
    frame_callback: *mut ffi::wl_proxy,
    /// Safety expiration for `frame_callback` so an occluded or unfocused
    /// nested window whose outer compositor withholds `wl_callback.done` never
    /// stalls the inner event loop.
    frame_callback_deadline: Option<std::time::Instant>,
    /// Input events drained by `take_input`. Pointer motion and button state
    /// changes accumulate here each dispatch; the main loop drains once per
    /// frame.
    input_events: Vec<InputEvent>,
    seat_keys: crate::seat_keys::SeatKeys<()>,
    /// Axis callbacks accumulated until the host's `wl_pointer.frame`.
    pending_pointer_axis: PointerAxisFrame,
    pointer_gesture_events: Vec<PointerGestureEvent>,
    text_input_events: Vec<TextInputEvent>,
    text_input_entered: bool,
    text_input_state: TextInputState,
}

/// A nested host window and its Vulkan surface.
pub struct NestedHost {
    display: *mut ffi::wl_display,
    registry: *mut ffi::wl_proxy,
    surface: *mut ffi::wl_proxy,
    xdg_surface: *mut ffi::wl_proxy,
    toplevel: *mut ffi::wl_proxy,
    viewport: *mut ffi::wl_proxy,
    fractional_scale: *mut ffi::wl_proxy,
    // Boxed so the address handed to the C callbacks stays stable across moves.
    state: Box<State>,
    // Retained so the surface can be destroyed on drop. The `ash::Instance` is
    // `load`ed (not created) from gfx's instance, so dropping it does not
    // destroy gfx's instance.
    ash: Option<(ash::Entry, ash::Instance)>,
    vk_surface: u64,
    /// Persisted profile for direct-display sessions. The outer compositor
    /// owns the physical devices while this backend is nested.
    input_config: tessera_primitives::input::InputConfig,
    /// The compositor's Wayland server event-loop fd, registered via
    /// `Backend::set_wakeup_fd`. Polled for readability only — the main loop
    /// dispatches the server itself once the wait wakes.
    wakeup_fd: Option<std::os::fd::RawFd>,
}

/// The compositor callback timestamp is in an unspecified clock domain.
/// Use the local monotonic receipt time for matching against render stages.
fn trace_callback(event: &str) {
    log::trace!(target: "tessera::pacing", "callback={event} mono_us={}",
        crate::monotonic_time().unwrap_or_default().as_micros());
}
