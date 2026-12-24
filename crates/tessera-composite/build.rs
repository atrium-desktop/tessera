//! Propagate the gfx native-library path to this crate's test harness.

fn main() {
    optics_build::relay_rpaths(&["DEP_OPTICS_GFX_RS_RPATHS"], false);
}
