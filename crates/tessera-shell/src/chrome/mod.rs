//! Chrome components built on the [`crate::Chrome`] seam.
//!
//! Each module is one chrome component: it reads the shared snapshot and input,
//! draws itself through an `optics-ui` frame, and pushes user intents into
//! [`crate::ChromeEvents`]. The core [`crate::Shell`] host is agnostic to which
//! process hosts which set.
//!
//! Runtime ownership follows ADR-0297:
//! - **Compositor-owned trusted / scene-dependent chrome** (`tessera`):
//!   [`Vista`], [`Reel`], [`Ink`], [`AgentFeedback`],
//!   [`ControlledWindowGuard`], [`Aperture`], [`AppPicker`],
//!   [`CapabilityPrompt`], [`ConfirmPrompt`], [`SecretPrompt`], [`HotZones`],
//!   [`PrivacyIndicator`] (always on top while a capture is live, ADR-0313).
//! - **Supervised shell-process ordinary chrome** (`tessera-shell-client`):
//!   [`BatteryAlert`], [`Skylight`] (moments and the card, ADR-0312), [`crate::EchoToast`], alongside
//!   `components::{dock, pivot, control_center, echo}` and `tray`.

mod agent_feedback;
mod aperture;
mod app_picker;
mod battery_alert;
mod capability_prompt;
mod confirm_prompt;
mod controlled_window_guard;
mod hot_zones;
mod ink;
mod privacy_indicator;
mod reel;
mod secret_prompt;
mod skylight;
mod skylight_model;
mod vista;

pub use agent_feedback::AgentFeedback;
pub use aperture::Aperture;
pub use app_picker::AppPicker;
pub use battery_alert::BatteryAlert;
pub use capability_prompt::CapabilityPrompt;
pub use confirm_prompt::ConfirmPrompt;
pub use controlled_window_guard::ControlledWindowGuard;
pub use hot_zones::HotZones;
pub use ink::{Ink, InkAction, InkMode, InkStroke, InkText, InkTool};
pub use privacy_indicator::PrivacyIndicator;
pub use reel::Reel;
pub use secret_prompt::SecretPrompt;
pub use skylight::Skylight;
pub use vista::Vista;
