//! Shared Optics `gfx` header-discovery helper for Tessera's native C crates
//! (`tessera-material`, `tessera-scene`).
//!
//! Linking is owned by `optics-gfx-sys`; this module only locates the public
//! headers needed to compile Tessera's vendored C sources and run `bindgen`.

use std::path::PathBuf;

/// Locate the Optics `gfx` and Vulkan include directories.
///
/// A linked development worktree points `OPTICS_SOURCE_DIR` at the sibling
/// checkout (`.cargo/optics-local.toml`); a prebuilt prefix uses
/// `OPTICS_PREBUILT_DIR`; otherwise the installed `optics-gfx` pkg-config
/// package (or a Meson build tree named by `OPTICS_BUILD_DIR`) supplies them.
pub(crate) fn gfx_include_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(root) = std::env::var_os("OPTICS_SOURCE_DIR").map(PathBuf::from) {
        let include = root.join("libs/gfx/include");
        if include.join("optics/gfx/core.h").exists() {
            dirs.push(include);
        }
    }
    if dirs.is_empty()
        && let Some(prebuilt) = std::env::var_os("OPTICS_PREBUILT_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    {
        let include = prebuilt.join("include");
        if include.join("optics/gfx/core.h").exists() {
            dirs.push(include);
        }
        let mut pc_dirs: Vec<PathBuf> = ["lib/pkgconfig", "lib64/pkgconfig", "share/pkgconfig"]
            .into_iter()
            .map(|sub| prebuilt.join(sub))
            .filter(|dir| dir.is_dir())
            .collect();
        if !pc_dirs.is_empty() {
            let existing = std::env::var_os("PKG_CONFIG_PATH").unwrap_or_default();
            pc_dirs.extend(std::env::split_paths(&existing));
            // SAFETY: build scripts are single-threaded at this point.
            unsafe {
                std::env::set_var(
                    "PKG_CONFIG_PATH",
                    std::env::join_paths(pc_dirs).expect("PKG_CONFIG_PATH"),
                );
            }
        }
    }
    if dirs.is_empty() {
        if let Some(build) = std::env::var_os("OPTICS_BUILD_DIR").map(PathBuf::from) {
            let uninstalled = build.join("meson-uninstalled");
            let path = std::env::var_os("PKG_CONFIG_PATH").unwrap_or_default();
            let mut paths = vec![uninstalled];
            paths.extend(std::env::split_paths(&path));
            // SAFETY: build scripts are single-threaded at this point.
            unsafe {
                std::env::set_var(
                    "PKG_CONFIG_PATH",
                    std::env::join_paths(paths).expect("PKG_CONFIG_PATH"),
                );
            }
        }
        let gfx = pkg_config::Config::new()
            .cargo_metadata(false)
            .probe("optics-gfx")
            .unwrap_or_else(|err| panic!("the Optics gfx headers are required: {err}"));
        dirs.extend(gfx.include_paths);
    }
    if let Ok(vulkan) = pkg_config::Config::new()
        .cargo_metadata(false)
        .probe("vulkan")
    {
        dirs.extend(vulkan.include_paths);
    }
    dirs
}
