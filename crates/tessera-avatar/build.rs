//! Propagate the Optics native-library paths to this crate's test harness.
//!
//! The avatar runtime links gfx; relay the rpaths published by the binding
//! crates so test binaries load the same native libraries the build linked.

fn main() {
    optics_build::relay_rpaths(&["DEP_OPTICS_GFX_RS_RPATHS"], false);
}
