#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Re-emit the Optics native-library rpaths for the root test harnesses.
//!
//! The suites link the compositor stack, whose shared libraries are only
//! resolved at run time. `rustc-link-arg` does not cross crate boundaries, so
//! the terminal test binaries must restate the search paths published by
//! `optics-ui` (`DEP_OPTICS_UI_RS_RPATHS`, which includes `optics-gfx`).

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let mut rpath_dirs = Vec::new();
    for var in ["DEP_OPTICS_UI_RS_RPATHS"] {
        if let Ok(rpaths) = std::env::var(var) {
            for dir in rpaths.split(';').filter(|path| !path.is_empty()) {
                if !rpath_dirs.iter().any(|existing| existing == dir) {
                    rpath_dirs.push(dir.to_owned());
                }
            }
        }
    }
    if !rpath_dirs.is_empty() {
        if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
            println!("cargo:rustc-link-arg=-Wl,--disable-new-dtags");
        }
        for dir in &rpath_dirs {
            println!("cargo:rustc-link-arg=-Wl,-rpath,{dir}");
        }
    }
}
