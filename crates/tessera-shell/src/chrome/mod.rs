//! Chrome components built on the [`crate::Chrome`] seam.
//!
//! Each module is one chrome component: it reads the shared snapshot and input,
//! draws itself through an `optics-ui` frame, and pushes user intents into
//! [`crate::ChromeEvents`]. The core [`crate::Shell`] host is agnostic to which
//! process hosts which set.
//!
//! Runtime ownership follows ADR-0297:
//! - **Compositor-owned trusted / scene-dependent chrome** (`tessera`):
//!   [`Vista`], [`WindowSwitcher`], [`AgentFeedback`],
//!   [`ControlledWindowGuard`], [`ScreenshotSelector`], [`AppPicker`],
//!   [`CapabilityPrompt`], [`ConfirmPrompt`], [`SecretPrompt`], [`HotZones`],
//!   [`PrivacyIndicator`] (always on top while a capture is live, ADR-0313).
//! - **Supervised shell-process ordinary chrome** (`tessera-shell-client`):
//!   [`BatteryAlert`], [`Skylight`] (moments and the card, ADR-0312), [`crate::Toast`], alongside
//!   `components::{dock, pivot, control_center}` and `tray`.

mod agent_feedback;
mod annotation;
mod app_picker;
mod battery_alert;
mod capability_prompt;
mod confirm_prompt;
mod controlled_window_guard;
mod hot_zones;
mod privacy_indicator;
mod screenshot;
mod secret_prompt;
mod skylight;
mod skylight_model;
mod vista;
mod window_switcher;

pub use agent_feedback::AgentFeedback;
pub use annotation::{
    AnnotationAction, AnnotationMode, AnnotationStroke, AnnotationText, AnnotationTool,
    ScreenAnnotation,
};
pub use app_picker::AppPicker;
pub use battery_alert::BatteryAlert;
pub use capability_prompt::CapabilityPrompt;
pub use confirm_prompt::ConfirmPrompt;
pub use controlled_window_guard::ControlledWindowGuard;
pub use hot_zones::HotZones;
pub use privacy_indicator::PrivacyIndicator;
pub use screenshot::ScreenshotSelector;
pub use secret_prompt::SecretPrompt;
pub use skylight::Skylight;
pub use vista::Vista;
pub use window_switcher::WindowSwitcher;
