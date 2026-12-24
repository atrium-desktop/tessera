//! Propagate the gfx native-library paths to this crate's test
//! harness.

fn main() {
    optics_build::relay_rpaths(&["DEP_OPTICS_GFX_RS_RPATHS"], false);
}
