use tessera_theme::{ColorTheme, Rgb, Variant, builtin, parse};

#[test]
fn bundled_definitions_use_the_public_schema() {
    for (name, src) in [
        ("default", include_str!("../themes/default.toml")),
        ("forest", include_str!("../themes/forest.toml")),
        ("ocean", include_str!("../themes/ocean.toml")),
    ] {
        assert_eq!(builtin(name), Some(parse(src).unwrap()));
        for invalid in [
            src.replace("schema_version = 1", "schema_version = 2"),
            src.replace("schema_version = 1", ""),
            src.replace("background =", "extra ="),
        ] {
            assert!(parse(&invalid).is_err());
        }
    }
    assert_eq!(builtin("default"), Some(ColorTheme::default()));
    assert_eq!(builtin("pine"), None);
}

#[test]
fn srgb_reference_values_and_strict_input() {
    let black = Rgb::parse_hex("#000000").unwrap();
    let white = Rgb::parse_hex("#ffffff").unwrap();
    assert!((black.contrast_ratio(white) - 21.).abs() < 1e-6);
    assert!((Rgb::parse_hex("#808080").unwrap().luminance() - 0.215861).abs() < 1e-6);
    for text in ["#a界ab", "#-1+2+3", "#fff", "ff0000", "#ababab00"] {
        assert!(Rgb::parse_hex(text).is_err());
    }
}

#[test]
fn quantized_roles_are_readable_across_the_rgb_cube() {
    for name in std::iter::once("default").chain(tessera_theme::PRESETS.iter().map(|p| p.0)) {
        let theme = builtin(name).unwrap();
        for (palette, variant) in [(theme.dark, Variant::Dark), (theme.light, Variant::Light)] {
            for high in [false, true] {
                let reference = palette.resolve(variant, None, high);
                let minimum = if high { 7. } else { 4.5 };
                let edge = if high { 4.5 } else { 3. };
                // 6 levels per channel including the eight cube corners.
                for i in 0..216 {
                    let seed = Rgb {
                        red: ((i / 36) * 51) as u8,
                        green: ((i / 6 % 6) * 51) as u8,
                        blue: ((i % 6) * 51) as u8,
                    };
                    let s = palette.resolve(variant, Some(seed), high);
                    assert_eq!(s, palette.resolve(variant, Some(seed), high));
                    assert_eq!(
                        (s.danger, s.success, s.warning),
                        (reference.danger, reference.success, reference.warning)
                    );
                    for plane in [
                        s.background,
                        s.surface,
                        s.control,
                        s.hover,
                        s.pressed,
                        s.recessed,
                        s.accent.subtle,
                    ] {
                        for ink in [
                            s.text,
                            s.secondary,
                            s.accent.foreground,
                            s.success,
                            s.danger,
                            s.warning,
                        ] {
                            assert!(
                                ink.contrast_ratio(plane) >= minimum,
                                "{name} {variant:?} {seed:?} {ink:?} over {plane:?}"
                            );
                        }
                        assert!(s.border.contrast_ratio(plane) >= edge);
                        assert!(s.accent.focus.contrast_ratio(plane) >= edge);
                    }
                    for fill in [s.accent.solid, s.accent.hover, s.accent.pressed] {
                        assert!(fill.contrast_ratio(s.accent.on_solid) >= minimum);
                        assert!(fill.contrast_ratio(s.surface) >= edge);
                        assert!(fill.contrast_ratio(s.background) >= edge);
                    }
                }
                // The default accent of every bundled preset must produce a clearly
                // tinted subtle wash in both schemes rather than collapsing into the
                // neutral surface.
                let channel_delta = |a: Rgb, b: Rgb| {
                    a.red.abs_diff(b.red) as u16
                        + a.green.abs_diff(b.green) as u16
                        + a.blue.abs_diff(b.blue) as u16
                };
                assert!(
                    channel_delta(reference.accent.subtle, reference.surface) >= 30,
                    "{name} {variant:?} subtle {:?} too close to surface {:?}",
                    reference.accent.subtle,
                    reference.surface
                );
                assert!(
                    channel_delta(reference.accent.subtle, reference.control) >= 30,
                    "{name} {variant:?} subtle {:?} too close to control {:?}",
                    reference.accent.subtle,
                    reference.control
                );
            }
        }
    }
}
