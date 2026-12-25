//! Skylight floating status HUD, wall-clock calendar formatter, and the
//! low-battery barrier (ADR-0214, ADR-0312, ADR-0327, ADR-0349).

pub mod battery_alert;
pub mod clock;
mod skylight;
mod skylight_model;

pub use battery_alert::{BatteryAlert, BatteryAlertParams};
pub use skylight::Skylight;

/// What a transient system OSD moment is reporting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OsdKind {
    /// The battery crossed a level worth mentioning.
    Battery,
    /// A wireless link came up, went down, or changed network.
    Wireless,
    /// A Bluetooth peripheral connected or disconnected.
    Bluetooth,
    /// Playback moved to another audio output (ADR-0215).
    Output,
    /// Output volume moved or was muted.
    Volume,
    /// Output brightness moved.
    Brightness,
    /// External power was connected.
    PowerConnected,
    /// External power was disconnected (running on battery).
    PowerDisconnected,
}

impl OsdKind {
    /// Whether this kind's reading is a percentage (drives the gauge).
    #[must_use]
    pub fn is_level(self) -> bool {
        matches!(
            self,
            OsdKind::Battery
                | OsdKind::Volume
                | OsdKind::Brightness
                | OsdKind::PowerConnected
                | OsdKind::PowerDisconnected
        )
    }
}

/// One transient system OSD moment shown by [`Skylight::show_osd`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OsdParams {
    pub kind: OsdKind,
    /// Short headline, already localized by the caller.
    pub title: String,
    /// Optional second line (a network name, a device name).
    pub detail: Option<String>,
    /// Percentage for a level kind.
    pub level: Option<u8>,
    /// Escalated tone for a battery reading close to the end of the session.
    pub critical: bool,
}
