#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Propagate the Optics native-library paths to this crate's test harness.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let manifest_dir = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("Cargo sets CARGO_MANIFEST_DIR"),
    );
    let debug_assets = std::env::var_os("TESSERA_AVATAR_DEBUG_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| manifest_dir.join("../tessera-avatar/assets/debug"));
    let debug_vrm = debug_assets.join("avatar.vrm");
    let debug_vrma = debug_assets.join("avatar.vrma");
    let debug_motions = debug_assets.join("motions");
    // Watch the parent directory, never a path that may not exist. Cargo treats
    // an unreadable `rerun-if-changed` path as a permanently stale build-script
    // fingerprint, which re-ran this script (and re-linked tessera-shell) on
    // every single build. The parent exists, so the fingerprint stays stable
    // and dropping in `avatar.vrm`/`motions/` later still triggers a rerun.
    println!("cargo:rerun-if-changed={}", debug_assets.display());
    println!("cargo:rerun-if-env-changed=TESSERA_AVATAR_DEBUG_DIR");
    if std::env::var_os("CARGO_FEATURE_PERSONA").is_some() && debug_vrm.is_file() {
        let motion = if debug_motions.is_dir() {
            " with motion library"
        } else if debug_vrma.is_file() {
            " with companion avatar.vrma"
        } else {
            ""
        };
        println!(
            "cargo:warning=tessera-shell: local persona avatar detected{motion}; preview with \
             TESSERA_AVATAR_DEBUG_ASSETS=1 TESSERA_AVATAR_DEBUG_DUMP=/tmp/tessera-avatar.png \
             TESSERA_AVATAR_DEBUG_TIME=1 cargo run -p tessera-shell --features persona --example \
             debug_avatar"
        );
    }

    let mut rpath_dirs = Vec::new();
    for var in ["DEP_OPTICS_UI_RS_RPATHS", "DEP_OPTICS_GFX_RS_RPATHS"] {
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
