//! Measure snapshot construction separately from TOML parsing and rendering.
use std::{hint::black_box, time::Instant};
use tessera_theme::{ColorTheme, Variant};
fn main() {
    let theme = ColorTheme::default();
    let count = 10_000;
    let start = Instant::now();
    for i in 0..count {
        let (palette, variant) = if i % 2 == 0 {
            (theme.dark, Variant::Dark)
        } else {
            (theme.light, Variant::Light)
        };
        black_box(black_box(palette).resolve(variant, None, i % 4 >= 2));
    }
    println!(
        "Mean resolution time across {count} palettes = {:?}",
        start.elapsed() / count
    );
}
