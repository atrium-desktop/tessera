//! Opaque theme inputs and semantic colors independent of rendering and I/O.
#![forbid(unsafe_code)]

mod definition;
mod model;
mod resolve;
pub use definition::valid_name;
pub use model::{ColorTheme, Rgb, ThemePalette};
pub use resolve::{Accent, Semantic, Variant};

// Only validated, fully typed constants enter the deployed binary.
include!(concat!(env!("OUT_DIR"), "/catalog.rs"));

impl Default for ColorTheme {
    fn default() -> Self {
        DEFAULT
    }
}

/// Validate a standalone file with the same schema as the build-time catalog.
pub fn parse(text: &str) -> Result<ColorTheme, String> {
    definition::decode(text, Some(DEFAULT))
}

pub fn builtin(name: &str) -> Option<ColorTheme> {
    BUILTINS
        .iter()
        .find(|(id, _)| *id == name)
        .map(|(_, palette)| *palette)
}
