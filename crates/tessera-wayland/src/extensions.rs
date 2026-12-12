//! Wayland extension protocol globals and request handlers.
//!
//! Each extension advertised by the compositor lives here: a bind callback
//! creating the resource, and request vtables. Several are fully functional
//! (xdg-output, fractional-scale, relative-pointer,
//! pointer-constraints, cursor-shape, idle-inhibit, ext-idle-notify,
//! ext-foreign-toplevel-list, xdg-foreign-v2, text-input-v3, input-method-v2, and
//! virtual-keyboard-v1), while others accept requests but defer some
//! compositor-side behavior (ext-session-lock surfaces). Every advertised
//! protocol still owns a complete object lifecycle so clients do not fail
//! with protocol errors. Presentation-time is advertised; its feedback is
//! tied to the surface commit that reaches the display (ADR-0122).
//!
//! Every global stores `State*` in its resource user-data (or derives it
//! from a bound object), matching the core protocol handlers in lib.rs.

#![allow(non_upper_case_globals, dead_code)]

use std::ffi::{CStr, CString, c_void};
use std::os::raw::c_int;

use crate::{State, SurfaceRec, ffi};

pub(crate) mod activation;
mod alpha_modifier;
mod color_management;
mod color_representation;
mod commit_timing;
mod content_type;
mod cursor_shape;
mod decoration;
pub(crate) mod drm_syncobj;
mod fifo;
mod foreign_toplevel;
mod fractional_scale;
mod idle;
mod input_method;
mod keyboard_shortcuts;
mod output;
mod pointer_constraints;
mod pointer_gestures;
mod pointer_warp;
mod presentation;
mod relative_pointer;
mod security_context;
mod session_lock;
mod shell;
mod single_pixel_buffer;
mod tablet;
mod tearing_control;
mod text_input;
pub(crate) mod toplevel_drag;
mod xdg_dialog;
mod xdg_foreign;
mod xdg_toplevel_icon;
mod xdg_toplevel_tag;

pub(crate) use activation::*;
pub(crate) use alpha_modifier::*;
pub(crate) use color_management::*;
pub(crate) use color_representation::*;
pub(crate) use commit_timing::*;
pub(crate) use content_type::*;
pub(crate) use cursor_shape::*;
pub(crate) use decoration::*;
pub(crate) use drm_syncobj::*;
pub(crate) use fifo::*;
pub(crate) use foreign_toplevel::*;
pub(crate) use fractional_scale::*;
pub(crate) use idle::*;
pub(crate) use input_method::*;
pub(crate) use keyboard_shortcuts::*;
pub(crate) use output::*;
pub(crate) use pointer_constraints::*;
pub(crate) use pointer_gestures::*;
pub(crate) use pointer_warp::*;
pub(crate) use presentation::*;
pub(crate) use relative_pointer::*;
pub use security_context::SecurityContextMetadata;
pub(crate) use security_context::*;
pub(crate) use session_lock::*;
pub use shell::{
    ShellBackdropBody, ShellCommand, ShellDock, ShellDockEdge, ShellHotZoneSlot, ShellLiveness,
    ShellOsd, ShellOsdKind, ShellPresentMode, ShellRequest, ShellReservation, ShellSessionAction,
    ShellSurface,
};
pub(crate) use shell::{
    is_presented_shell_panel, is_shell_client, is_shell_panel_surface, shell_bind,
    shell_panel_buffer_promoted, shell_panel_holds_keyboard, shell_panel_presented,
    shell_panel_surface_committed, shell_panel_surface_destroyed,
};
pub(crate) use single_pixel_buffer::*;
pub(crate) use tablet::*;
pub(crate) use tearing_control::*;
pub(crate) use text_input::*;
pub(crate) use toplevel_drag::*;
pub(crate) use xdg_dialog::*;
pub(crate) use xdg_foreign::*;
pub(crate) use xdg_toplevel_icon::*;
pub(crate) use xdg_toplevel_tag::*;
