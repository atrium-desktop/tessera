#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Link libwayland-client for the nested host window. The xdg-shell interface
//! tables come from the shared `tessera-wayland-protocols` crate, so they are not generated
//! here.

fn main() {
    pkg_config::Config::new()
        .probe("wayland-client")
        .expect("pkg-config: wayland-client not found");
    optics_build::relay_rpaths(&["DEP_OPTICS_GFX_RS_RPATHS"], false);
}
