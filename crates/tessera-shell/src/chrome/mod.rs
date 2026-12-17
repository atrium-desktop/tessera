//! Chrome components built on the [`crate::Chrome`] seam.
//!
//! Each module is one chrome component: it reads the shared snapshot and input,
//! draws itself through an `optics-ui` frame, and pushes user intents into
//! [`crate::ChromeEvents`]. The core [`crate::Shell`] host is agnostic to which
//! process hosts which set.
//!
//! Runtime ownership follows ADR-0297:
//! - **Compositor-owned trusted / scene-dependent chrome** (`tessera`):
//!   [`Overview`], [`WindowSwitcher`], [`AgentFeedback`],
//!   [`ControlledWindowGuard`], [`ScreenshotSelector`], [`AppPicker`],
//!   [`CapabilityPrompt`], [`ConfirmPrompt`], [`SecretPrompt`], [`HotZones`],
//!   [`PrivacyIndicator`] (always on top while a capture is live, ADR-0313).
//! - **Supervised shell-process ordinary chrome** (`tessera-shell-client`):
//!   [`BatteryAlert`], [`GlanceHud`] (moments and the card, ADR-0312), [`crate::Toast`], alongside
//!   `components::{dock, pivot, control_center}` and `tray`.

mod agent_feedback;
mod annotation;
mod app_picker;
mod battery_alert;
mod capability_prompt;
mod confirm_prompt;
mod controlled_window_guard;
mod glance;
mod glance_hud;
mod hot_zones;
mod overview;
mod privacy_indicator;
mod screenshot;
mod secret_prompt;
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
pub use glance_hud::GlanceHud;
pub use hot_zones::HotZones;
pub use overview::Overview;
pub use privacy_indicator::PrivacyIndicator;
pub use screenshot::ScreenshotSelector;
pub use secret_prompt::SecretPrompt;
pub use window_switcher::WindowSwitcher;
