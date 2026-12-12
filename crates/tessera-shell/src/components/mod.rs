//! Built-in shell surfaces, compiled independently through features.
#[cfg(feature = "chrome-control-center")]
pub mod control_center;
#[cfg(feature = "chrome-dock")]
pub mod dock;
pub mod notifications;
#[cfg(feature = "chrome-pivot")]
pub mod pivot;
pub(crate) mod sheet;
