//! Unified test-only presentation runner. No production executable depends on it.
mod acceptance;
#[path = "../fixtures/action.rs"]
mod action;
#[path = "../common/mod.rs"]
mod common;
#[path = "../fixtures/control.rs"]
mod control;
mod media;
mod observe;
mod pixels;
mod session;
mod synthetic;

use control::{Format, Layout, Scene};
use session::Session;
use std::{path::PathBuf, thread::sleep, time::Duration};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Test,
    Demo,
    Bench,
    Chrome,
    Mpv,
}

const FORMATS: [Format; 4] = [Format::Shm, Format::Xr24, Format::Nv12, Format::P010];
const LAYOUTS: [Layout; 4] = [Layout::Child, Layout::Root, Layout::Layer, Layout::Cropped];
const RATES: [u32; 4] = [24, 30, 60, 120];

fn matrix() -> Vec<Scene> {
    // Rotate layouts across formats and rates. Use independent bits for fullscreen.
    FORMATS
        .into_iter()
        .enumerate()
        .flat_map(|(i, format)| {
            RATES.into_iter().enumerate().map(move |(j, fps)| Scene {
                format,
                fps,
                layout: LAYOUTS[(i + j) % LAYOUTS.len()],
                fullscreen: (i ^ (j >> 1)) & 1 != 0,
            })
        })
        .collect()
}

enum Desktop {
    Headless(Option<String>),
    Drm,
    Borrowed { socket: PathBuf, display: PathBuf },
}

struct Options {
    mode: Mode,
    desktop: Desktop,
    scenes: Vec<Scene>,
    card: Option<PathBuf>,
    seconds: u32,
    repeat: u32,
    hide_video: bool,
    browser: Option<PathBuf>,
    clear: Option<String>,
    covered: Option<String>,
}

fn parse(mut args: impl Iterator<Item = String>) -> Result<Options> {
    let mode = match args.next().as_deref() {
        Some("test") => Mode::Test,
        Some("demo") => Mode::Demo,
        Some("bench") => Mode::Bench,
        Some("chrome") => Mode::Chrome,
        Some("mpv") => Mode::Mpv,
        _ => return Err("expected test, demo, bench, chrome or mpv".into()),
    };
    let media = matches!(mode, Mode::Chrome | Mode::Mpv);
    let mut scene = Scene {
        format: Format::Shm,
        layout: Layout::Child,
        fps: 30,
        fullscreen: false,
    };
    let mut options = Options {
        mode,
        desktop: Desktop::Headless(None),
        scenes: Vec::new(),
        card: None,
        seconds: if media { 2 } else { 1 },
        repeat: 1,
        hide_video: false,
        browser: None,
        clear: None,
        covered: None,
    };
    let (mut socket, mut display) = (None, None);
    let mut all = false;
    let mut drm = false;
    let mut headless_output = None;
    let mut individual = false;
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value"));
        if matches!(
            arg.as_str(),
            "--format" | "--layout" | "--fps" | "--fullscreen" | "--expect-path" | "--covered-path"
        ) {
            individual = true;
        }
        match arg.as_str() {
            "--drm" if mode != Mode::Demo => drm = true,
            "--socket" => socket = Some(PathBuf::from(value()?)),
            "--display" => display = Some(PathBuf::from(value()?)),
            "--headless-output" if mode != Mode::Demo => {
                let spec = value()?;
                if spec.trim().is_empty() || spec.starts_with('-') || headless_output.is_some() {
                    return Err("supply one headless output specification".into());
                }
                headless_output = Some(spec);
            }
            "--repeat" => options.repeat = value()?.parse()?,
            "--browser" if mode == Mode::Chrome => {
                let executable = value()?;
                if executable.is_empty() || executable.starts_with('-') || options.browser.is_some()
                {
                    return Err("supply one browser executable name or path".into());
                }
                options.browser = Some(executable.into());
            }
            "--hide-video" if mode == Mode::Chrome => options.hide_video = true,
            _ if media => return Err(format!("unsupported media option {arg}").into()),
            "--matrix" => all = true,
            "--fullscreen" => scene.fullscreen = true,
            "--card" => options.card = Some(value()?.into()),
            "--layout" => scene.layout = serde_json::from_value(value()?.into())?,
            "--format" => scene.format = serde_json::from_value(value()?.into())?,
            "--fps" => scene.fps = value()?.parse()?,
            "--seconds" => options.seconds = value()?.parse()?,
            "--expect-path" | "--covered-path" => {
                let path = value()?;
                if !matches!(
                    path.as_str(),
                    "composited" | "overlay" | "underlay" | "direct_scanout"
                ) {
                    return Err("unknown presentation path".into());
                }
                if arg == "--expect-path" {
                    options.clear = Some(path)
                } else {
                    options.covered = Some(path)
                }
            }
            _ => return Err(format!("unknown option {arg}").into()),
        }
    }
    options.desktop = match (socket, display, drm, headless_output) {
        (Some(socket), Some(display), false, None)
            if !socket.as_os_str().is_empty() && !display.as_os_str().is_empty() =>
        {
            Desktop::Borrowed { socket, display }
        }
        (None, None, true, None) => Desktop::Drm,
        (None, None, false, spec) => Desktop::Headless(spec),
        _ => {
            return Err(
                "choose one desktop: --socket with --display, --drm, or --headless-output".into(),
            );
        }
    };
    if matches!(options.desktop, Desktop::Headless(_))
        && (mode == Mode::Demo || options.clear.is_some() || options.covered.is_some())
    {
        return Err("demo and path expectations require an explicit session".into());
    }
    if all && individual {
        return Err("--matrix cannot be combined with single-case options".into());
    }
    if !RATES.contains(&scene.fps)
        || !(1..=60).contains(&options.seconds)
        || !(1..=100).contains(&options.repeat)
    {
        return Err("expected 24/30/60/120 fps, 1..60 seconds, 1..100 repetitions".into());
    }
    if (all || scene.format != Format::Shm) && options.card.is_none() {
        return Err("DMA-BUF requires --card /dev/dri/cardN".into());
    }
    options.scenes = if all { matrix() } else { vec![scene] };
    Ok(options)
}

fn main() -> std::process::ExitCode {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!(
            "tessera-presentation test|bench|demo [--matrix | --format shm|XR24|NV12|P010 --layout root|child|layer|cropped --fps 24|30|60|120 --fullscreen] [--card PATH] [--seconds N] [--expect-path PATH] [--covered-path PATH]\ntessera-presentation chrome [--browser EXECUTABLE] [--hide-video]\ntessera-presentation mpv\nAll modes accept --repeat N and --socket PATH --display NAME for an empty test desktop. Demo requires an explicit desktop. Private desktops accept --headless-output WxH@Hz@scale or --drm on an active text VT with TESSERA_PROFILE_CONNECTOR."
        );
        return std::process::ExitCode::SUCCESS;
    }
    let options = match parse(args.into_iter()) {
        Ok(options) => options,
        Err(error) => return acceptance::finish(None, None, Err(error)),
    };
    let power = acceptance::baseline(options.mode);
    let result = options
        .preflight()
        .and_then(|()| run(&options, power.as_ref()));
    acceptance::finish(Some(&options), power.as_ref(), result)
}

fn run(options: &Options, power: Option<&acceptance::Power>) -> Result<()> {
    for repetition in 1..=options.repeat {
        if matches!(options.mode, Mode::Mpv | Mode::Chrome) {
            media::run(options, power, repetition)?;
        } else {
            for scene in &options.scenes {
                Session::run(&options.desktop, power, |session| {
                    synthetic::run(session, options, *scene, repetition)
                })
                .inspect_err(|_| eprintln!("scene {scene:?}, repetition {repetition}"))?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matrix_covers_all_pairs() {
        let rows = matrix();
        assert_eq!(rows.len(), FORMATS.len() * RATES.len());
        for format in FORMATS {
            for fps in RATES {
                assert!(rows.iter().any(|s| s.format == format && s.fps == fps));
            }
            for layout in LAYOUTS {
                assert!(
                    rows.iter()
                        .any(|s| s.format == format && s.layout == layout)
                );
            }
            for fullscreen in [true, false] {
                assert!(
                    rows.iter()
                        .any(|s| s.format == format && s.fullscreen == fullscreen)
                );
            }
        }
        for fps in RATES {
            for layout in LAYOUTS {
                assert!(rows.iter().any(|s| s.fps == fps && s.layout == layout));
            }
            for fullscreen in [true, false] {
                assert!(
                    rows.iter()
                        .any(|s| s.fps == fps && s.fullscreen == fullscreen)
                );
            }
        }
        for layout in LAYOUTS {
            for fullscreen in [true, false] {
                assert!(
                    rows.iter()
                        .any(|s| s.layout == layout && s.fullscreen == fullscreen)
                );
            }
        }
    }
    #[test]
    fn browser_override_is_a_single_executable() {
        let options = parse(
            ["chrome", "--browser", "/opt/test browser", "--hide-video"]
                .into_iter()
                .map(String::from),
        )
        .unwrap();
        assert_eq!(options.browser, Some("/opt/test browser".into()));
        assert!(options.hide_video);
    }

    #[test]
    fn reject_ambiguous_or_unattached_cases_before_launch() {
        for cmd in [
            "demo",
            "demo --drm",
            "bench --drm --headless-output x",
            "test --drm --socket a --display b",
            "test --headless-output 1280x720 --socket /tmp/ipc --display wayland-0",
            "chrome --headless-output 1280x720 --headless-output 1280x720",
            "demo --socket /tmp/ipc --display wayland-0 --headless-output 1280x720",
            "mpv --hide-video",
            "mpv --browser chromium",
            "chrome --browser --hide-video",
            "chrome --browser chromium --browser other",
            "test --browser chromium",
            "bench --hide-video",
            "test --format P010",
            "test --display wayland-0",
            "test --socket /tmp/ipc",
            "test --expect-path overlay",
            "test --matrix --card /dev/dri/card1 --layout root",
            "bench --repeat 0",
            "test --seconds 61",
        ] {
            assert!(
                parse(cmd.split_whitespace().map(String::from)).is_err(),
                "{cmd}"
            );
        }
    }
}
