//! Standardized ADR-0278 CLI parser for shell component previews.

use std::path::PathBuf;

const MAX_DIMENSION: u32 = 16_384;

/// Static descriptor for one standalone component preview.
#[derive(Debug, Clone, Copy)]
pub struct PreviewMeta {
    /// Example binary name (e.g. `"dial-preview"`).
    pub example: &'static str,
    /// Workspace package name (e.g. `"tessera-shell-dial"`).
    pub package: &'static str,
    /// Stable Wayland `app_id` (e.g. `"dev.tessera.DialPreview"`).
    pub app_id: &'static str,
    /// Window title (e.g. `"Tessera Dial Preview"`).
    pub title: &'static str,
    /// Short one-line description.
    pub summary: &'static str,
    /// Default logical window size `(width, height)`.
    pub default_size: (u32, u32),
    /// Optional component-specific flags & shortcuts help block.
    pub extra_help: &'static str,
}

/// Common CLI options shared by every chrome preview (ADR-0278, `previews.md`).
#[derive(Debug, Clone)]
pub struct CommonArgs {
    pub dark: bool,
    pub high_contrast: bool,
    pub reduced_motion: bool,
    pub size: Option<(u32, u32)>,
    pub scale: f32,
    pub ready_fd: Option<i32>,
    pub png: Option<PathBuf>,
    /// Override attached Inspector drawer visibility (`None` = expanded in
    /// interactive runs, collapsed when `--ready-fd` is set).
    pub inspector: Option<bool>,
}

impl Default for CommonArgs {
    fn default() -> Self {
        Self {
            dark: true,
            high_contrast: false,
            reduced_motion: false,
            size: None,
            scale: 2.0,
            ready_fd: None,
            png: None,
            inspector: None,
        }
    }
}

impl CommonArgs {
    /// Whether the attached Inspector drawer should start expanded.
    #[must_use]
    pub fn open_inspector(&self) -> bool {
        if self.png.is_some() {
            return false;
        }
        self.inspector.unwrap_or(self.ready_fd.is_none())
    }
}

/// Outcome of an example-specific CLI option parser hook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtraFlagOutcome {
    Handled,
    Unhandled,
    Error(String),
}

/// Outcome of [`parse_cli`].
#[derive(Debug)]
pub enum CliAction {
    Run(CommonArgs),
    ExitSuccess,
    ExitFailure(String),
}

/// Parse standard ADR-0278 preview flags plus example-specific flags via `extra`.
pub fn parse_cli<I>(
    meta: PreviewMeta,
    args: I,
    mut extra: impl FnMut(&str, &mut dyn Iterator<Item = String>) -> ExtraFlagOutcome,
) -> CliAction
where
    I: IntoIterator<Item = String>,
{
    let mut common = CommonArgs::default();
    let mut iter = args.into_iter();

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print_help(meta);
                return CliAction::ExitSuccess;
            }
            "-V" | "--version" => {
                println!("{} {}", meta.example, env!("CARGO_PKG_VERSION"));
                return CliAction::ExitSuccess;
            }
            "--theme" => {
                let Some(val) = iter.next() else {
                    return CliAction::ExitFailure("--theme requires 'dark' or 'light'".into());
                };
                match val.as_str() {
                    "dark" => common.dark = true,
                    "light" => common.dark = false,
                    other => {
                        return CliAction::ExitFailure(format!(
                            "unknown theme '{other}' (expected 'dark' or 'light')"
                        ));
                    }
                }
            }
            "--high-contrast" => common.high_contrast = true,
            "--reduced-motion" => common.reduced_motion = true,
            "--size" => {
                let Some(val) = iter.next() else {
                    return CliAction::ExitFailure("--size requires WIDTHxHEIGHT".into());
                };
                match parse_size(&val) {
                    Ok(size) => common.size = Some(size),
                    Err(err) => return CliAction::ExitFailure(err),
                }
            }
            "--scale" => {
                let Some(val) = iter.next() else {
                    return CliAction::ExitFailure("--scale requires a float in 1.0..=4.0".into());
                };
                match val.parse::<f32>() {
                    Ok(v) if v.is_finite() && (1.0..=4.0).contains(&v) => common.scale = v,
                    _ => {
                        return CliAction::ExitFailure(format!(
                            "invalid scale '{val}' (expected 1.0..=4.0)"
                        ));
                    }
                }
            }
            "--ready-fd" => {
                let Some(val) = iter.next() else {
                    return CliAction::ExitFailure("--ready-fd requires a file descriptor".into());
                };
                match val.parse::<i32>() {
                    Ok(fd) if fd >= 0 => common.ready_fd = Some(fd),
                    _ => {
                        return CliAction::ExitFailure(format!(
                            "invalid --ready-fd '{val}' (expected non-negative integer)"
                        ));
                    }
                }
            }
            "--png" => {
                let Some(val) = iter.next() else {
                    return CliAction::ExitFailure("--png requires an output path".into());
                };
                common.png = Some(PathBuf::from(val));
            }
            "--inspector" => common.inspector = Some(true),
            "--no-inspector" => common.inspector = Some(false),
            other => match extra(other, &mut iter) {
                ExtraFlagOutcome::Handled => {}
                ExtraFlagOutcome::Unhandled => {
                    return CliAction::ExitFailure(format!(
                        "unknown option '{other}' (pass --help for usage)"
                    ));
                }
                ExtraFlagOutcome::Error(msg) => return CliAction::ExitFailure(msg),
            },
        }
    }

    CliAction::Run(common)
}

/// Parse `WIDTHxHEIGHT` (case-insensitive `x`) within bounded logical dimensions.
pub fn parse_size(raw: &str) -> Result<(u32, u32), String> {
    let (w, h) = raw
        .split_once('x')
        .or_else(|| raw.split_once('X'))
        .ok_or_else(|| format!("invalid size '{raw}' (expected WIDTHxHEIGHT)"))?;
    let width: u32 = w
        .parse()
        .map_err(|_| format!("invalid width '{w}' in --size"))?;
    let height: u32 = h
        .parse()
        .map_err(|_| format!("invalid height '{h}' in --size"))?;
    if width == 0 || height == 0 || width > MAX_DIMENSION || height > MAX_DIMENSION {
        return Err(format!(
            "size {width}x{height} out of bounds (1..={MAX_DIMENSION})"
        ));
    }
    Ok((width, height))
}

fn print_help(meta: PreviewMeta) {
    println!("{} — {}\n", meta.title, meta.summary);
    println!("USAGE:");
    println!(
        "  cargo run -p {} --example {} -- [OPTIONS]\n",
        meta.package, meta.example
    );
    println!("STANDARD OPTIONS:");
    println!("  --theme dark|light     Initial appearance (default: dark)");
    println!("  --high-contrast        Enable high-contrast tokens");
    println!("  --reduced-motion       Enable reduced-motion policy");
    println!(
        "  --size WIDTHxHEIGHT    Initial logical window size (default: {}x{})",
        meta.default_size.0, meta.default_size.1
    );
    println!("  --scale <FLOAT>        Scale factor for --png export (1.0..=4.0, default: 2.0)");
    println!("  --ready-fd <FD>        Write '1' and close FD after first presented frame");
    println!("  --png <PATH>           Render headless Dark+Light comparison PNG and exit");
    println!("  --inspector            Expand attached Inspector drawer (default interactively)");
    println!(
        "  --no-inspector         Start with only the pure preview stage (press F12 to toggle)"
    );
    println!("  -h, --help             Show this help");
    println!("  -V, --version          Show version");
    println!("\nGLOBAL SHORTCUTS:");
    println!("  F12                    Toggle attached Inspector drawer");
    println!("  Space / Click empty    Reopen component when retracted");
    println!("  Ctrl+T                 Toggle Dark / Light theme");
    println!("  Ctrl+H                 Toggle High Contrast");
    println!("  Ctrl+M                 Toggle Reduced Motion");
    println!("  Ctrl+P                 Export Dark+Light PNG to /tmp/tessera-<example>.png");
    println!("  Ctrl+Q                 Quit preview");
    if !meta.extra_help.is_empty() {
        println!("\n{}", meta.extra_help.trim_end());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_META: PreviewMeta = PreviewMeta {
        example: "test-preview",
        package: "tessera-shell-preview",
        app_id: "dev.tessera.TestPreview",
        title: "Test Preview",
        summary: "Unit test preview",
        default_size: (800, 600),
        extra_help: "",
    };

    #[test]
    fn parses_standard_options_and_rejects_bad_values() {
        let action = parse_cli(
            TEST_META,
            [
                "--theme",
                "light",
                "--high-contrast",
                "--reduced-motion",
                "--size",
                "1024x768",
                "--scale",
                "1.5",
                "--ready-fd",
                "3",
                "--png",
                "/tmp/out.png",
            ]
            .into_iter()
            .map(String::from),
            |_, _| ExtraFlagOutcome::Unhandled,
        );
        let CliAction::Run(args) = action else {
            panic!("expected Run");
        };
        assert!(!args.dark);
        assert!(args.high_contrast);
        assert!(args.reduced_motion);
        assert_eq!(args.size, Some((1024, 768)));
        assert!((args.scale - 1.5).abs() < 1e-6);
        assert_eq!(args.ready_fd, Some(3));
        assert_eq!(args.png, Some(PathBuf::from("/tmp/out.png")));

        assert!(matches!(
            parse_cli(
                TEST_META,
                ["--size", "0x500"].into_iter().map(String::from),
                |_, _| ExtraFlagOutcome::Unhandled,
            ),
            CliAction::ExitFailure(_)
        ));
        assert!(matches!(
            parse_cli(
                TEST_META,
                ["--theme", "neon"].into_iter().map(String::from),
                |_, _| ExtraFlagOutcome::Unhandled,
            ),
            CliAction::ExitFailure(_)
        ));
    }
}
