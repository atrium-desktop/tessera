//! Product-specific design policy for tessera chrome.
//!
//! Themes, materials, motion profiles and glyphs are shared across surfaces.
//! Material helpers compose Optics nodes without retaining application state.
//! Components own input, animation state, presentation and application intents.

#![forbid(unsafe_code)]

pub mod colors;
pub mod device;
pub mod icons;
pub mod materials;
pub mod motion;
pub mod settings;
pub mod sound;
pub mod themes;
pub mod tokens;

pub use colors::{DialColors, DockColors, ProductColors, SceneColors};
pub use settings::{PageTint, SettingsColors, SettingsMetrics};
pub use tokens::{
    AvatarRole, DefaultPortraitColors, Design, PreviewSelectionStyle, SelectionStyles, SurfaceRole,
    SurfaceStyle, SurfaceStyles,
};
