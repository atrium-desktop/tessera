#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Root end-to-end suite.
//!
//! One test binary contains every end-to-end module. Tests that need a native
//! compositor stack or a compiled production binary are gated by the `native`
//! feature.

#[cfg(feature = "window-pacing")]
#[path = "../fixtures/action.rs"]
mod action;
#[path = "../common/mod.rs"]
mod common;

#[cfg(feature = "miracast")]
mod cast_networkmanager;
#[cfg(feature = "native")]
mod command_entry;
#[cfg(feature = "native")]
mod desktop_automation;
#[cfg(feature = "native")]
mod display_mirror;
#[cfg(feature = "native")]
mod mcp_scopes;
#[cfg(feature = "native")]
mod multi_gpu_outputs;
#[cfg(any(feature = "window-pacing", feature = "optics-window-pacing"))]
mod pace_client;
#[cfg(feature = "native")]
mod presentation;
#[cfg(feature = "native")]
mod real_wayland_mcp;
#[cfg(feature = "window-pacing")]
mod reference_window_pace;
#[cfg(feature = "native")]
mod shell_client;
#[cfg(feature = "native")]
mod tray_smoke;
#[cfg(feature = "optics-window-pacing")]
mod window_pace;
