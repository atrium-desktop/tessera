//! Bundled wallpaper asset and optional compositor renderer.
//! Enable the default `renderer` feature for drawing and decoding.

/// Built-in fallback wallpaper image bytes bundled with `tessera-wallpaper`.
pub const DEFAULT_WALLPAPER_BYTES: &[u8] = include_bytes!("../assets/procedural-generation.png");

#[cfg(feature = "renderer")]
mod renderer;
#[cfg(feature = "renderer")]
pub use renderer::*;
