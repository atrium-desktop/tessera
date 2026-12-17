//! Tessera Settings: the standalone application that edits the compositor's
//! persistent settings.
//!
//! The headless half holds everything that does not need a display server: the
//! [`module`] contract and registry, the built-in pages ([`catalog`]), and the
//! window model and layout ([`host`]). [`app`] wraps that model in a Wayland
//! toplevel and reaches the compositor only through the IPC socket — never
//! through a Rust dependency on the compositor.
//!
//! The `tessera-settings` binary is a thin argument parser over [`app::run`];
//! the `settings-preview` example drives the same [`app::run`] against an
//! in-process mock IPC server (ADR-0278).

pub mod app;
pub mod catalog;
pub mod host;
pub mod module;

mod editor;
mod kit;
mod modules;

pub use catalog::builtin_modules;
pub use host::SettingsHost;

pub use tessera_desktop::app::settings_app::{APP_ID, DESKTOP_ID, EXECUTABLE};
