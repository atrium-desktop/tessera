//! Window layout role vocabulary (ADR-0024).
//!
//! Tessera is a floating-first compositor; `LayoutRole` is retained as part of
//! the `Window` and `WindowRule` (`schema_version = 2`) data model.

/// Whether a toplevel is laid out by free floating placement (the default) or
/// marked for compositor-managed placement in window rules.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LayoutRole {
    /// Free placement. The user (or the application) chooses position and
    /// size; the compositor does not override them.
    #[default]
    Floating,
    /// Compositor-managed layout role (retained for `WindowRule` compatibility).
    Tiled,
}

pub mod grid;
