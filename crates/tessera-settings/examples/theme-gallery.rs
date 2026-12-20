//! Render the actual Appearance page to PNG on a CPU canvas, without a session.
//! cargo run -p tessera-settings --example theme-gallery -- /tmp/themes zh-CN
use optics_gfx::{Canvas, CanvasPassOptions, rgba};
use optics_ui::{Input, Ui};
use tessera_desktop::settings::{ColorScheme, Contrast, SettingsSnapshot};
use tessera_i18n::Localizer;
use tessera_image::RgbaImage;
use tessera_settings::SettingsHost;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn page(snapshot: SettingsSnapshot, locale: &Localizer) -> Result<RgbaImage> {
    let mut host = SettingsHost::new(Some("appearance"));
    host.apply_snapshot(snapshot);
    let (w, h) = (1080, 800);
    let mut ui = Ui::headless()?;
    tessera_design::icons::install(&mut ui)?;
    ui.set_theme(tessera_design::themes::application_base(host.design()));
    let size = (w as f32, h as f32);
    let input = Input::new(size, 1. / 60.);
    for _ in 0..2 {
        ui.frame(&input, |f| host.render(f, size, locale));
        let snapshot = ui.snapshot()?;
        ui.activate(&snapshot)?;
    }
    ui.frame(&input, |f| host.render(f, size, locale));
    let frame = ui.snapshot()?;
    let bg = host.background();
    let mut canvas = Canvas::new_cpu(w, h, 1.)?;
    let session = canvas.begin_session(
        (),
        CanvasPassOptions {
            clear: Some(rgba(bg.r(), bg.g(), bg.b(), 255)),
            ..Default::default()
        },
    )?;
    // SAFETY: the CPU canvas session remains active until submit completes.
    unsafe {
        frame.submit(session.as_raw().cast())?;
    }
    session.end()?;
    let (_, _, stride, bytes) = canvas.read_pixels().ok_or("CPU readback failed")?;
    if stride != w * 4 {
        return Err("unexpected pixel stride".into());
    }
    RgbaImage::from_raw(w, h, bytes).ok_or_else(|| "invalid canvas dimensions".into())
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let dir = std::path::PathBuf::from(args.next().ok_or("supply an output directory")?);
    let locale = Localizer::new(&args.next().unwrap_or_else(|| "en-US".into()));
    std::fs::create_dir_all(&dir)?;
    for name in
        std::iter::once("default").chain(tessera_design::themes::PRESETS.iter().map(|p| p.0))
    {
        for (scheme, mode) in [(ColorScheme::Dark, "dark"), (ColorScheme::Light, "light")] {
            for (contrast, suffix) in [(Contrast::Normal, ""), (Contrast::High, "-high")] {
                let mut snapshot = SettingsSnapshot::default();
                snapshot.preferences.color_scheme = scheme;
                snapshot.preferences.theme = Some(name.into());
                snapshot.preferences.contrast = contrast;
                page(snapshot, &locale)?
                    .save_png(dir.join(format!("{name}-{mode}{suffix}.png")))?;
            }
        }
    }
    Ok(())
}

#[test]
fn appearance_paints_the_selected_palette() -> Result<()> {
    use tessera_design::{Design, SettingsColors};
    let locale = Localizer::new("en-US");
    for (name, scheme) in [("forest", ColorScheme::Dark), ("ocean", ColorScheme::Light)] {
        let mut snapshot = SettingsSnapshot::default();
        snapshot.preferences.theme = Some(name.into());
        snapshot.preferences.color_scheme = scheme;
        let colors = SettingsColors::for_design(&Design::for_preferences(&snapshot.preferences));
        let image = page(snapshot, &locale)?;
        // Count solid interiors independently of font metrics and antialiasing.
        for (color, minimum) in [
            (colors.canvas, 10000),
            (colors.card, 10000),
            (colors.accent, 100),
        ] {
            let rgba = [color.r(), color.g(), color.b(), 255];
            let count = image
                .as_raw()
                .chunks_exact(4)
                .filter(|px| *px == rgba)
                .count();
            assert!(
                count >= minimum,
                "{name} {rgba:?} covered only {count} pixels"
            );
        }
    }
    Ok(())
}
