//! The Tessera lock screen: product logic and the production renderer.
//!
//! [`LockState`] and its siblings are the pure, headless product logic shared
//! by the secure locker host and its tests. [`render`] is the gfx/optics-ui
//! renderer that draws that state onto lock-content surfaces; its per-style
//! compositions (`style`) are private to it.
//!
//! Authentication is deliberately not here: PAM lives in the `tessera-lock`
//! binary, so the `lock-preview` example (ADR-0278), which links only this
//! library, cannot reach it.
//!
//! Unsafe code is denied crate-wide and forbidden outright in the product
//! logic. Only the FFI boundaries, [`render`] (Vulkan and Wayland surfaces)
//! and [`profile`] (libc `localtime_r`/`strftime`), opt back in.

#![deny(unsafe_code)]

#[allow(unsafe_code)]
pub mod profile;
#[allow(unsafe_code)]
pub mod render;
#[forbid(unsafe_code)]
mod secret;
#[forbid(unsafe_code)]
mod state;
#[forbid(unsafe_code)]
mod style;
#[forbid(unsafe_code)]
mod ui;

pub use secret::Secret;
pub use state::{AuthResult, LockAction, LockState, PresentationMode};
pub use ui::{
    BsodLayout, BsodTypeScale, LockLayout, LockScreenStyle, bsod_layout, bsod_type_scale,
    lock_layout, lock_layout_for,
};
