//! Decoupled native Linux accessibility implementation for Tessera Shell (ADR-0166, ADR-0349).

pub mod auth;
pub mod dbus;
pub mod tree;

pub use auth::PeerAuthenticator;
pub use dbus::ShellA11yService;
pub use tree::ShellSemanticTree;
