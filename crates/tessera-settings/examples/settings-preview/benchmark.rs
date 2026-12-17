//! Repeatable CPU workloads. Use the window trace for GPU and event-loop timings.
use std::time::Instant;

use optics_ui::{Input, Ui};
use tessera_i18n::Localizer;
use tessera_settings::SettingsHost;

use super::Preset;

const WARMUP: usize = 40;
const SAMPLES: usize = 240;

pub(super) fn run(preset: Preset) -> Result<(), Box<dyn std::error::Error>> {
    let locale = Localizer::new("en");
    println!("scenario,build_p50_us,build_p95_us,snapshot_p50_us,snapshot_p95_us,snapshots,total");
    for scenario in ["motion", "scroll", "navigation", "resize"] {
        let mut host = SettingsHost::new(Some("display"));
        host.apply_snapshot(preset.initial_snapshot());
        let mut ui = Ui::headless()?;
        tessera_design::icons::install(&mut ui)?;
        let mut builds = Vec::with_capacity(SAMPLES);
        let mut snapshots = Vec::with_capacity(SAMPLES);
        for n in 0..WARMUP + SAMPLES {
            let phase = (n % 80).abs_diff(40) as f32;
            let width = if scenario == "resize" {
                520. + 12. * phase
            } else {
                960.
            };
            let size = (width, 480.);
            let mut input = Input::new(size, 1. / 120.);
            input.set_cursor(350. + phase, 28.);
            match scenario {
                "navigation" => {
                    let page = ["input", "appearance", "display", "accessibility"][n % 4];
                    assert!(host.navigate(page));
                }
                "scroll" => {
                    let dy = if n % 80 < 40 { -5. } else { 5. };
                    input.set_cursor(480., 280.).set_scroll_pixels(0., dy);
                }
                _ => {}
            }
            let start = Instant::now();
            ui.frame(&input, |f| host.render(f, size, &locale));
            let built = Instant::now();
            if n >= WARMUP {
                builds.push((built - start).as_nanos());
            }
            // SAFETY: the frame has ended and the next build hasn't started.
            let damaged = unsafe { optics_ui::sys::optics_ui_frame_needs_repaint(ui.as_raw()) };
            if n == 0 || damaged || matches!(scenario, "resize" | "navigation") {
                let snapshot = ui.snapshot()?;
                ui.activate(&snapshot)?;
                if n >= WARMUP {
                    snapshots.push(built.elapsed().as_nanos());
                }
            }
        }
        builds.sort_unstable();
        snapshots.sort_unstable();
        println!(
            "{scenario},{},{},{},{},{},{}",
            percentile(&builds, 50),
            percentile(&builds, 95),
            percentile(&snapshots, 50),
            percentile(&snapshots, 95),
            snapshots.len(),
            builds.len()
        );
    }
    Ok(())
}

fn percentile(sorted: &[u128], percent: usize) -> String {
    if sorted.is_empty() {
        return "n/a".into();
    }
    let ns = sorted[(sorted.len() * percent).div_ceil(100) - 1];
    format!("{:.1}", ns as f64 / 1000.)
}
