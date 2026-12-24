//! Compositor backends.
//!
//! A backend owns the presentation target and the raw input stream. The
//! *nested* backend runs as a client of an existing Wayland session. The
//! *drm* backend drives atomic KMS directly, with libinput and libseat for
//! bare-TTY operation.
//!
//! Both implement [`Backend`], so the server, renderer, and shell are written
//! once against the abstraction.

use std::time::Duration;
use tessera_desktop::output::OutputGeometry;
use tessera_desktop::output::OutputInfo;
use tessera_desktop::output::OutputMode;
use tessera_desktop::output::Scale;
use tessera_primitives::Size;
use tessera_primitives::input::InputEvent;
use tessera_primitives::input::InputStatus;
use tessera_primitives::input::PointerGestureEvent;
use tessera_primitives::input::TextInputEvent;
use tessera_primitives::input::TextInputState;

/// A presentation + input target the compositor drives each frame.
pub trait Backend {
    /// Current size of the presentation target in compositor logical pixels.
    /// Backend-specific accessors expose the physical render extent when it
    /// differs (for example, a nested HiDPI Wayland surface).
    fn size(&self) -> Size;

    /// Current physical render extent in device pixels.
    fn physical_size(&self) -> (u32, u32) {
        let size = self.size();
        (size.w.max(1) as u32, size.h.max(1) as u32)
    }

    /// Logical-to-physical scale for this target.
    fn scale(&self) -> f32 {
        1.0
    }

    /// Logical extent as unsigned dimensions.
    fn size_u32(&self) -> (u32, u32) {
        let size = self.size();
        (size.w.max(1) as u32, size.h.max(1) as u32)
    }

    /// Connected outputs and their global logical geometry.
    fn output_infos(&self) -> Vec<OutputInfo> {
        let (width, height) = self.physical_size();
        vec![OutputInfo {
            connector: "unknown".to_owned(),
            geometry: OutputGeometry {
                mode: OutputMode {
                    width: width as i32,
                    height: height as i32,
                    refresh_mhz: 0,
                },
                scale: Scale(self.scale()),
                transform: tessera_primitives::Transform::Normal,
                logical_origin: tessera_primitives::Point::default(),
                logical_size_override: None,
            },
            kind: tessera_desktop::output::OutputKind::External,
            available_modes: Vec::new(),
            color_caps: tessera_primitives::edid::EdidColorCapabilities::default(),
            role: tessera_desktop::output::OutputRole::Extend,
            role_source: tessera_desktop::output::OutputRoleSource::Auto,
            vrr: Default::default(),
            scanout_device: Default::default(),
        }]
    }

    /// Install the session topology policy and per-connector output policies
    /// from `[display]` / `[[output]]` (ADR-0243). The DRM backend resolves
    /// explicit roles and primary anchoring into scanout aliases; the default
    /// is a no-op.
    fn set_configured_topology(
        &mut self,
        _topology: tessera_desktop::output::DisplayTopology,
        _policies: std::collections::HashMap<String, tessera_desktop::output::OutputPolicy>,
    ) {
    }

    /// Install the per-connector display-mode requests from the config's
    /// `[[output]]` entries (ADR-0028), keyed by connector name. Only the
    /// DRM backend can act on them; the default is a no-op so backends
    /// without modesetting (nested) ignore the policy.
    fn set_configured_modes(
        &mut self,
        _modes: std::collections::HashMap<String, tessera_desktop::output::ModeSpec>,
    ) {
    }

    /// Install the per-connector color policy (the `hdr` / `deep_color`
    /// fields of `[[output]]` entries), keyed by connector name. Only the
    /// DRM backend can act on it; the default is a no-op.
    fn set_configured_color_policies(
        &mut self,
        _policies: std::collections::HashMap<String, tessera_desktop::output::ColorPolicy>,
    ) {
    }

    /// Install per-connector ICC profile paths (the `icc_profile` field of
    /// `[[output]]` entries). Only the DRM backend can act on them.
    fn set_configured_icc_profiles(
        &mut self,
        _profiles: std::collections::HashMap<String, String>,
    ) {
    }

    /// The session color pipeline currently in effect. Backends without
    /// color negotiation report SDR.
    fn color_pipeline(&self) -> tessera_desktop::output::ColorPipeline {
        tessera_desktop::output::ColorPipeline::Sdr
    }

    /// Program per-channel output gains through the CRTC `GAMMA_LUT`
    /// (night light). `None` restores the driver's default ramp. Backends
    /// without gamma tables ignore the call.
    fn set_gamma_gains(&mut self, _gains: Option<[f32; 3]>) {}

    /// Install the complete input profile (touchpad, mouse, keyboard) and
    /// return the resulting live status.
    fn set_input_config(&mut self, config: tessera_primitives::input::InputConfig) -> InputStatus {
        InputStatus {
            touchpad: tessera_primitives::input::TouchpadStatus {
                config: config.touchpad,
                ..tessera_primitives::input::TouchpadStatus::default()
            },
            mouse: tessera_primitives::input::MouseStatus {
                config: config.mouse,
                ..tessera_primitives::input::MouseStatus::default()
            },
            keyboard: config.keyboard,
            ..InputStatus::default()
        }
    }

    /// Describe attached input devices and the profiles currently selected.
    fn input_status(&self) -> InputStatus {
        InputStatus::default()
    }

    /// Pump backend events (input, resize, redraw requests). Returns `false`
    /// when the backend has been asked to shut down.
    fn dispatch(&mut self) -> bool;

    /// Drain already-readable backend events without blocking. Used while a
    /// chrome animation is in flight so the render loop keeps ticking frames
    /// to advance it instead of sleeping on the host event queue. Default
    /// falls back to the blocking [`dispatch`](Self::dispatch); backends that
    /// can poll non-blocking override this.
    fn dispatch_nonblocking(&mut self) -> bool {
        self.dispatch()
    }

    /// Wait for backend events for at most `timeout`. Timer-driven chrome
    /// (clock/status refresh) uses this to wake an otherwise idle compositor
    /// without forcing the animation-rate non-blocking loop. Backends without
    /// timed polling may keep the blocking default.
    fn dispatch_timeout(&mut self, _timeout: Duration) -> bool {
        self.dispatch()
    }

    /// Register the compositor's Wayland server event-loop fd so client
    /// requests (surface commits) wake the timed/blocking dispatches
    /// alongside input and hotplug. Readability is only a wakeup — the main
    /// loop dispatches the server itself. The default ignores the fd for
    /// backends that cannot multiplex extra fds.
    fn set_wakeup_fd(&mut self, _fd: std::os::fd::RawFd) {}

    /// Drain buffered input events since the last call. Drained events are
    /// routed by the main loop: the focused client receives them via
    /// `wl_seat`, with a copy to the chrome when the pointer is over it.
    fn take_input(&mut self) -> Vec<InputEvent>;

    /// Take a pending resize, if the host reconfigured the window since the
    /// last call. The size is in compositor logical pixels.
    fn take_resize(&mut self) -> Option<Size>;

    /// Whether the presentation surface must be recreated rather than resized
    /// because backend buffer constraints changed. Direct KMS reports this
    /// when a hotplug alters the plane-modifier intersection the gfx surface
    /// was created with; nested surfaces only ever resize, hence the default.
    fn surface_needs_recreate(&self) -> bool {
        false
    }

    /// Apply text-input state to an outer IME. Direct-display backends leave
    /// this to a future compositor-owned input-method implementation.
    fn set_text_input_state(&mut self, _state: TextInputState) {}

    /// Drain IME events from the backend.
    fn take_text_input(&mut self) -> Vec<TextInputEvent> {
        Vec::new()
    }

    /// Drain high-level touchpad gesture events.
    fn take_pointer_gestures(&mut self) -> Vec<PointerGestureEvent> {
        Vec::new()
    }

    /// Forward a cursor-shape request to an outer compositor. A direct KMS
    /// backend renders or scans out its own cursor and therefore ignores this.
    fn set_cursor_shape(&mut self, _shape: u32) {}

    /// Hide an outer compositor cursor. No-op for direct display.
    fn hide_cursor(&mut self) {}

    /// Advertise a nested buffer scale. No-op for direct display.
    fn set_buffer_scale(&self) {}

    /// Whether the backend currently owns an active presentation session.
    /// Direct-display sessions become inactive while switched away from their
    /// VT; nested sessions remain active until their host closes the window.
    fn is_active(&self) -> bool {
        true
    }

    /// Whether scanout is currently powered. This is independent from
    /// [`Backend::is_active`]: input and Wayland dispatch must continue while
    /// outputs are off so physical activity can wake a locked session.
    fn outputs_powered(&self) -> bool {
        true
    }

    /// Whether the backend currently has a renderable presentation target.
    /// A direct-display backend can remain active for input while all
    /// connectors are unplugged or a replacement target is being prepared.
    fn presentation_target_ready(&self) -> bool {
        true
    }

    /// Enable or disable physical scanout without changing output topology.
    /// Nested backends cannot control their host compositor's monitors.
    fn set_outputs_powered(&mut self, powered: bool) -> Result<(), String> {
        if powered {
            Ok(())
        } else {
            Err("output power control is unavailable on this backend".into())
        }
    }

    /// Whether one connector's primary-plane slot still has an atomic commit
    /// in flight. Nested presentation owns no per-output slots and reports
    /// false.
    fn output_presentation_pending(&self, _connector: &str) -> bool {
        false
    }

    /// Whether this presentation domain has an atomic commit in flight.
    ///
    /// The runtime uses this as an ownership boundary: it may continue
    /// dispatching input and client protocol traffic, but it must not submit
    /// another frame until the backend reports completion. Nested WSI owns
    /// its own queueing and therefore keeps the default `false`.
    fn presentation_pending(&self) -> bool {
        false
    }

    /// Ask the session manager to switch to virtual terminal `vt` (1-based).
    /// Direct-display backends forward to libseat; the nested backend is a
    /// client of the host session and cannot switch VTs, so it ignores this.
    fn switch_vt(&mut self, _vt: i32) {}
}

pub mod drm;
pub mod headless;
pub mod host;
pub mod nested;
mod poll;
mod seat_keys;
pub mod sync;

fn monotonic_time() -> Option<std::time::Duration> {
    let mut now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: clock_gettime writes a timespec into valid stack storage.
    (unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) } == 0)
        .then(|| std::time::Duration::new(now.tv_sec as u64, now.tv_nsec as u32))
}
