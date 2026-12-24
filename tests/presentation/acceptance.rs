//! Invocation verdict. Phase records alone cannot certify teardown or remapping.
use super::{Desktop, Mode, Options, Result};
use serde_json::json;
use std::{collections::BTreeMap, env, fmt, fs, path::Path, process::ExitCode};

#[derive(Debug)]
pub enum Evidence {
    Missing(String),
    Incomplete(String),
}

impl fmt::Display for Evidence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(message) | Self::Incomplete(message) => f.write_str(message),
        }
    }
}
impl std::error::Error for Evidence {}

fn verdict(result: &Result<()>) -> (&'static str, u8) {
    match result {
        Ok(()) => ("PASS", 0),
        Err(error) => match error.downcast_ref::<Evidence>() {
            Some(Evidence::Missing(_)) => ("SKIP", 77),
            Some(Evidence::Incomplete(_)) => ("INCONCLUSIVE", 2),
            None => ("FAIL", 1),
        },
    }
}

pub fn finish(options: Option<&Options>, power: Option<&Power>, result: Result<()>) -> ExitCode {
    let (status, code) = verdict(&result);
    let record = json!({
        "schema_version": 1, "status": status, "reason": result.err().map(|e| e.to_string()),
        "mode": options.map(|o| o.mode),
        "session": options.map(Options::backend),
        "runner_version": env!("CARGO_PKG_VERSION"),
        "debug_assertions": cfg!(debug_assertions),
        "kernel": read(Path::new("/proc/sys/kernel/osrelease")),
        "automation_trace": env::var_os("TESSERA_AUTOMATION_TRACE_DIR").is_some(),
        "profile_detail": env::var_os("TESSERA_PROFILE_DETAIL").is_some(),
        "presentation_mode": options.filter(|o| !matches!(o.desktop, Desktop::Borrowed {..})).and_then(|_| env::var("TESSERA_PRESENTATION_MODE").ok()),
        "wayland_debug": env::var_os("WAYLAND_DEBUG").is_some(),
        "power": power,
    });
    eprintln!("{record}");
    ExitCode::from(code)
}

impl Options {
    pub fn backend(&self) -> &'static str {
        match self.desktop {
            Desktop::Borrowed { .. } => "borrowed",
            Desktop::Drm => "drm",
            Desktop::Headless(_) => "headless",
        }
    }

    pub fn preflight(&self) -> Result<()> {
        if matches!(self.mode, Mode::Chrome | Mode::Mpv) {
            let player = if self.mode == Mode::Mpv {
                Path::new("mpv")
            } else {
                self.browser.as_deref().unwrap_or(Path::new("flatpak"))
            };
            for program in [player, Path::new("ffmpeg")] {
                let found = if program.components().count() > 1 {
                    program.try_exists()?
                } else {
                    env::split_paths(&env::var_os("PATH").unwrap_or_default())
                        .any(|dir| dir.join(program).exists())
                };
                if !found {
                    return Err(Evidence::Missing(format!(
                        "missing optional executable {}",
                        program.display()
                    ))
                    .into());
                }
            }
        }
        if self.scenes.iter().any(|s| s.format != super::Format::Shm)
            && let Some(card) = &self.card
            && !card.try_exists()?
        {
            return Err(Evidence::Missing(format!("missing DRM node {}", card.display())).into());
        }
        Ok(())
    }
}

pub type Power = BTreeMap<String, String>;

fn read(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_owned())
}

// Only configuration, never live battery draw or identifying device metadata.
pub fn baseline(mode: Mode) -> Option<Power> {
    matches!(mode, Mode::Bench | Mode::Mpv | Mode::Chrome).then(power)
}

fn power() -> Power {
    let mut values = Power::new();
    if let Some(profile) = read(Path::new("/sys/firmware/acpi/platform_profile")) {
        values.insert("platform_profile".into(), profile);
    }
    for supply in fs::read_dir("/sys/class/power_supply")
        .into_iter()
        .flatten()
        .flatten()
    {
        let path = supply.path();
        if let Some(online) = read(&path.join("online")) {
            let name = supply.file_name();
            let name = name.to_string_lossy();
            values.insert(format!("{name}/online"), online);
            for field in ["current_max", "voltage_max", "power_max"] {
                if let Some(value) = read(&path.join(field)) {
                    values.insert(format!("{name}/{field}"), value);
                }
            }
        }
    }
    values
}

pub fn check_power(baseline: Option<&Power>) -> Result<()> {
    if let Some(before) = baseline {
        let after = power();
        if before != &after {
            return Err(
                Evidence::Incomplete(format!("power configuration changed to {after:?}")).into(),
            );
        }
    }
    Ok(())
}

#[test]
fn only_completed_runs_pass() {
    assert_eq!(verdict(&Ok(())), ("PASS", 0));
    assert_eq!(verdict(&Err("bad pixel".into())), ("FAIL", 1));
    assert_eq!(
        verdict(&Err(Evidence::Missing("player".into()).into())),
        ("SKIP", 77)
    );
    let changed = Power::from([("fake".into(), "1".into())]);
    assert_eq!(verdict(&check_power(Some(&changed))), ("INCONCLUSIVE", 2));
}
