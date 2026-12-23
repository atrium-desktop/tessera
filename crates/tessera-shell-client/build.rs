#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Link the Wayland client library and preserve local Optics rpaths.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // The scanner reads this XML from a sibling crate at macro expansion.
    // Cargo otherwise has no dependency edge from this client to the file.
    println!("cargo:rerun-if-changed=../tessera-wayland-protocols/protocols/tessera-shell-v1.xml");
    let mut local_link_dirs = Vec::new();
    for var in [
        "DEP_OPTICS_UI_LINK_PATHS",
        "DEP_OPTICS_GFX_LINK_PATHS",
        "DEP_OPTICS_UI_RPATHS",
        "DEP_OPTICS_GFX_RPATHS",
    ] {
        if let Ok(paths) = std::env::var(var) {
            for dir in paths.split(';').filter(|path| !path.is_empty()) {
                if !local_link_dirs.iter().any(|existing| existing == dir) {
                    local_link_dirs.push(dir.to_owned());
                }
            }
        }
    }

    // In local Optics mode an older system liboptics_gfx may still live in
    // `/usr/lib`. Put the binding-published Meson directories first so the
    // linker selects the intended native build.
    for dir in &local_link_dirs {
        println!("cargo:rustc-link-search=native={dir}");
    }

    pkg_config::Config::new()
        .atleast_version("1.20")
        .probe("wayland-client")
        .expect("tessera-shell-client requires wayland-client");

    let mut local_rpaths = Vec::new();
    for var in ["DEP_OPTICS_UI_RPATHS", "DEP_OPTICS_GFX_RPATHS"] {
        if let Ok(rpaths) = std::env::var(var) {
            for dir in rpaths.split(';').filter(|path| !path.is_empty()) {
                if !local_rpaths.iter().any(|existing| existing == dir) {
                    local_rpaths.push(dir.to_owned());
                }
            }
        }
    }
    if !local_rpaths.is_empty() {
        if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
            println!("cargo:rustc-link-arg=-Wl,--disable-new-dtags");
        }
        for dir in local_rpaths {
            println!("cargo:rustc-link-arg=-Wl,-rpath,{dir}");
        }
    }
}
