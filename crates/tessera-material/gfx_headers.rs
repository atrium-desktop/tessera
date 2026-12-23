//! Shared Optics `gfx` header-discovery helper for Tessera's native C crates
//! (`tessera-material`, `tessera-scene`).
//!
//! `optics-gfx-sys` owns Optics discovery, linking, and Vulkan include probing,
//! and publishes the resolved header search directories via Cargo's `links`
//! metadata (`DEP_OPTICS_GFX_INCLUDE_PATHS`). Consuming that variable directly
//! guarantees Tessera's C sources and Slang shaders always compile against the
//! exact same headers that `optics-gfx-sys` bound and linked.

use std::path::PathBuf;

/// Locate the Optics `gfx` and Vulkan include directories published by
/// `optics-gfx-sys`.
pub(crate) fn gfx_include_dirs() -> Vec<PathBuf> {
    let raw = std::env::var("DEP_OPTICS_GFX_INCLUDE_PATHS").unwrap_or_else(|_| {
        panic!(
            "DEP_OPTICS_GFX_INCLUDE_PATHS is not set; ensure this crate depends \
             directly on `optics-gfx-sys` built with an `optics-build` that \
             publishes `cargo:include_paths`"
        )
    });

    let mut dirs = Vec::new();
    for entry in raw.split(';').filter(|s| !s.is_empty()) {
        let dir = PathBuf::from(entry);
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }

    assert!(
        dirs.iter()
            .any(|dir| dir.join("optics/gfx/core.h").exists()),
        "DEP_OPTICS_GFX_INCLUDE_PATHS ({raw}) does not contain `optics/gfx/core.h`"
    );

    dirs
}
