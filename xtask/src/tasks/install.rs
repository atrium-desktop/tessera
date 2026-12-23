//! Declarative `DESTDIR`-only staging installer driven by `data/manifest.toml`
//! (ADR-0311, `[INV-ARCH-183]`).
//!
//! Upholds the ADR-0069 safety boundary: this command never builds binaries
//! implicitly and never writes into host `/` or `~/.local`. Every install must
//! stage into an explicit non-root `--destdir` directory (such as a packager's
//! `$pkgdir` or a throwaway `mktemp -d` prefix for XDG tests), using atomic
//! temporary-file replacement so pre-existing symlinks are never followed.

use crate::error::{Context, Result, bail};
use crate::tasks::install_manifest::{
    InstallManifest, InstallPaths, normalize_abs_dir, parse_mode, stage_path,
};
use crate::workspace;
use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Default)]
pub struct Args {
    pub destdir: Option<PathBuf>,
    pub prefix: Option<String>,
    pub bindir: Option<String>,
    pub datadir: Option<String>,
    pub sysconfdir: Option<String>,
    pub systemd_user_unit_dir: Option<String>,
    pub systemd_system_unit_dir: Option<String>,
    pub bin_dir: Option<PathBuf>,
    pub components: Vec<String>,
    pub data_only: bool,
    pub dry_run: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PlannedItem {
    source: PathBuf,
    target: PathBuf,
    mode: u32,
    template: bool,
}

pub fn print_usage() {
    println!(
        "Stage Tessera distribution artifacts into DESTDIR using data/manifest.toml\n\n\
         Usage: cargo run -p xtask -- install --destdir <DIR> [OPTIONS]\n\n\
         Required:\n  \
           --destdir <DIR>                  Staging root (e.g. \"$pkgdir\" or $(mktemp -d));\n  \
                                            never empty, never `/`, and never `~/.local`\n\n\
         Options:\n  \
           --prefix <PATH>                  Install prefix (default: /usr)\n  \
           --bindir <PATH>                  Executable directory (default: <prefix>/bin)\n  \
           --datadir <PATH>                 Shared data directory (default: <prefix>/share)\n  \
           --sysconfdir <PATH>              Host config directory (default: /etc)\n  \
           --systemd-user-unit-dir <PATH>   systemd user units (default: <prefix>/lib/systemd/user)\n  \
           --systemd-system-unit-dir <PATH> systemd system units (default: <prefix>/lib/systemd/system)\n  \
           --bin-dir <DIR>                  Built binary directory (default: target/release)\n  \
           --component <NAME>[,<NAME>...]   Filter components (core, agent, casting, all; default: core,agent)\n  \
           --data-only                      Install only data files and LICENSE (skip binaries)\n  \
           --dry-run                        Print planned operations without writing files"
    );
}

pub fn run(args: Args) -> Result<()> {
    let root = workspace::root();
    install_from_root(&root, &args)
}

fn resolve_paths(args: &Args) -> Result<InstallPaths> {
    let mut paths = match &args.prefix {
        Some(prefix) => InstallPaths::from_prefix(prefix),
        None => InstallPaths::default(),
    };
    if let Some(bindir) = &args.bindir {
        paths.bindir = normalize_abs_dir(bindir);
    }
    if let Some(datadir) = &args.datadir {
        paths.datadir = normalize_abs_dir(datadir);
    }
    if let Some(sysconfdir) = &args.sysconfdir {
        paths.sysconfdir = normalize_abs_dir(sysconfdir);
    }
    if let Some(user_dir) = &args.systemd_user_unit_dir {
        paths.systemd_user_unit_dir = normalize_abs_dir(user_dir);
    }
    if let Some(system_dir) = &args.systemd_system_unit_dir {
        paths.systemd_system_unit_dir = normalize_abs_dir(system_dir);
    }
    paths.validate()?;
    Ok(paths)
}

/// Normalize a path lexically without requiring it to exist on disk.
fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => out.push(prefix.as_os_str()),
            Component::RootDir => out.push("/"),
            Component::CurDir => {}
            Component::ParentDir => {
                if !matches!(out.components().next_back(), Some(Component::RootDir)) {
                    out.pop();
                }
            }
            Component::Normal(part) => out.push(part),
        }
    }
    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}

fn validate_destdir_with_env(
    destdir: Option<&Path>,
    cwd: &Path,
    home: Option<&Path>,
) -> Result<PathBuf> {
    let Some(dir) = destdir else {
        bail!(
            "--destdir <DIR> is required: Tessera stages installs into DESTDIR (e.g. a package \
             build root or `mktemp -d`) and refuses to write directly into `/` or `~/.local`"
        );
    };
    if dir.as_os_str().is_empty() {
        bail!("--destdir cannot be empty");
    }
    let abs = if dir.is_absolute() {
        normalize_lexical(dir)
    } else {
        normalize_lexical(&cwd.join(dir))
    };
    if abs == Path::new("/") {
        bail!("--destdir cannot resolve to `/`; stage into a dedicated directory or package root");
    }
    if let Some(home) = home.filter(|p| !p.as_os_str().is_empty() && p.is_absolute()) {
        let home_norm = normalize_lexical(home);
        let local_norm = home_norm.join(".local");
        if abs == home_norm || abs == local_norm || abs.starts_with(&local_norm) {
            bail!(
                "--destdir cannot target `{}` (ADR-0069 / ADR-0311 forbid writing into `~/.local`); \
                 stage into a throwaway `mktemp -d` or package build root instead",
                abs.display()
            );
        }
    }
    Ok(abs)
}

fn validate_destdir(destdir: Option<&Path>) -> Result<PathBuf> {
    let cwd = std::env::current_dir().context("reading current working directory")?;
    let home = std::env::var_os("HOME").map(PathBuf::from);
    validate_destdir_with_env(destdir, &cwd, home.as_deref())
}

/// Components staged when `--component` is omitted (ADR-0338).
///
/// `casting` (Miracast) is an opt-in component: pass `--component casting` or
/// `--component all` when building with the optional Miracast crates.
const DEFAULT_COMPONENTS: [&str; 2] = ["core", "agent"];

fn default_components(known: &BTreeSet<String>) -> BTreeSet<String> {
    DEFAULT_COMPONENTS
        .iter()
        .filter(|name| known.contains(**name))
        .map(|name| (*name).to_owned())
        .collect()
}

fn resolve_components(
    requested: &[String],
    known: &BTreeSet<String>,
) -> Result<Option<BTreeSet<String>>> {
    if requested.is_empty() {
        return Ok(Some(default_components(known)));
    }
    let mut selected = BTreeSet::new();
    for raw in requested {
        for part in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            if part == "all" {
                return Ok(None);
            }
            if !known.contains(part) {
                let valid: Vec<&str> = known.iter().map(String::as_str).collect();
                bail!(
                    "unknown component `{part}` (available components: {})",
                    valid.join(", ")
                );
            }
            selected.insert(part.to_owned());
        }
    }
    if selected.is_empty() {
        Ok(Some(default_components(known)))
    } else {
        Ok(Some(selected))
    }
}

/// Atomically stage `bytes` to `target` with exact POSIX `mode`.
///
/// Writes to a new sibling temp file in `target.parent()`, sets exact mode
/// (immune to process `umask`), and renames over `target`. Pre-existing
/// symlinks are replaced rather than followed, and read-only existing targets
/// are replaced cleanly.
fn write_staged_atomic(target: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    let parent = target
        .parent()
        .ok_or_else(|| format!("target has no parent directory: {}", target.display()))?;
    fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;

    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("staged");
    let pid = std::process::id();
    let mut temp_path = None;
    let mut file = None;
    for _ in 0..64 {
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".{file_name}.tessera-stage.{pid}.{seq}"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&candidate)
        {
            Ok(opened) => {
                temp_path = Some(candidate);
                file = Some(opened);
                break;
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(err)
                    .with_context(|| format!("creating temporary file {}", candidate.display()));
            }
        }
    }
    let (Some(temp_path), Some(mut file)) = (temp_path, file) else {
        bail!(
            "could not allocate unique staging temp file in {}",
            parent.display()
        );
    };

    let result = (|| -> Result<()> {
        file.write_all(bytes)
            .with_context(|| format!("writing {}", temp_path.display()))?;
        drop(file);
        fs::set_permissions(&temp_path, fs::Permissions::from_mode(mode))
            .with_context(|| format!("chmod {:04o} {}", mode, temp_path.display()))?;
        fs::rename(&temp_path, target).with_context(|| {
            format!(
                "replacing {} from {}",
                target.display(),
                temp_path.display()
            )
        })?;
        Ok(())
    })();

    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result
}

fn install_from_root(root: &Path, args: &Args) -> Result<()> {
    let destdir = validate_destdir(args.destdir.as_deref())?;
    let paths = resolve_paths(args)?;
    let manifest = InstallManifest::load(root)?;
    let selected = resolve_components(&args.components, &manifest.components())?;

    let bin_dir = match &args.bin_dir {
        Some(dir) if dir.is_absolute() => dir.clone(),
        Some(dir) => root.join(dir),
        None => root.join("target/release"),
    };

    let mut plan = Vec::new();
    let mut missing = Vec::new();

    if !args.data_only {
        for entry in &manifest.binary {
            if selected
                .as_ref()
                .is_some_and(|set| !set.contains(&entry.component))
            {
                continue;
            }
            let source = bin_dir.join(&entry.name);
            if !source.is_file() {
                let build_hint = if entry.component == "casting" {
                    "cargo build --locked --release -p tessera-cast -p tessera-cast-capture"
                } else {
                    "cargo build --locked --release"
                };
                missing.push(format!(
                    "{} (build with `{build_hint}` or pass --bin-dir / --data-only)",
                    source.display()
                ));
            }
            let expanded = paths.expand(&entry.dest)?;
            let target = stage_path(&destdir, &expanded)?;
            plan.push(PlannedItem {
                source,
                target,
                mode: 0o755,
                template: false,
            });
        }
    }

    for entry in &manifest.file {
        if selected
            .as_ref()
            .is_some_and(|set| !set.contains(&entry.component))
        {
            continue;
        }
        let source = root.join(&entry.source);
        if !source.is_file() {
            missing.push(source.display().to_string());
        }
        let expanded = paths.expand(&entry.dest)?;
        let target = stage_path(&destdir, &expanded)?;
        let mode = parse_mode(&entry.mode)?;
        plan.push(PlannedItem {
            source,
            target,
            mode,
            template: entry.template,
        });
    }

    if !missing.is_empty() && !args.dry_run {
        for item in &missing {
            eprintln!("install: missing source: {item}");
        }
        bail!("{} missing install source(s)", missing.len());
    }

    for item in &plan {
        if args.dry_run {
            let kind = if item.template { "render" } else { "copy" };
            println!(
                "[{kind} {:04o}] {} -> {}",
                item.mode,
                item.source.display(),
                item.target.display()
            );
            continue;
        }
        let bytes = if item.template {
            let raw = fs::read_to_string(&item.source)
                .with_context(|| format!("reading template {}", item.source.display()))?;
            let rendered = paths
                .expand(&raw)
                .map_err(|err| format!("rendering template {}: {err}", item.source.display()))?;
            rendered.into_bytes()
        } else {
            fs::read(&item.source).with_context(|| format!("reading {}", item.source.display()))?
        };
        write_staged_atomic(&item.target, &bytes, item.mode)?;
    }

    if !args.dry_run {
        println!(
            "Install: staged {} artifact(s) into {}",
            plan.len(),
            destdir.display()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn test_inv_arch_183_destdir_refuses_root_normalized_root_and_home_local() {
        let cwd = Path::new("/tmp/work");
        let home = Some(Path::new("/home/alice"));
        assert!(validate_destdir_with_env(None, cwd, home).is_err());
        assert!(validate_destdir_with_env(Some(Path::new("")), cwd, home).is_err());
        assert!(validate_destdir_with_env(Some(Path::new("/")), cwd, home).is_err());
        assert!(validate_destdir_with_env(Some(Path::new("//")), cwd, home).is_err());
        assert!(validate_destdir_with_env(Some(Path::new("/.")), cwd, home).is_err());
        assert!(validate_destdir_with_env(Some(Path::new("/tmp/..")), cwd, home).is_err());
        assert!(validate_destdir_with_env(Some(Path::new("/home/alice")), cwd, home).is_err());
        assert!(
            validate_destdir_with_env(Some(Path::new("/home/alice/.local")), cwd, home).is_err()
        );
        assert!(
            validate_destdir_with_env(Some(Path::new("/home/alice/.local/share")), cwd, home)
                .is_err()
        );
        assert_eq!(
            validate_destdir_with_env(Some(Path::new("stage")), cwd, home).unwrap(),
            PathBuf::from("/tmp/work/stage")
        );
    }

    #[test]
    fn test_inv_arch_183_staging_replaces_symlinks_and_readonly_files_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside-sentinel");
        fs::write(&outside, b"untouched").unwrap();

        let target_link = dir.path().join("stage/file");
        fs::create_dir_all(target_link.parent().unwrap()).unwrap();
        symlink(&outside, &target_link).unwrap();

        write_staged_atomic(&target_link, b"new-content", 0o644).unwrap();
        assert_eq!(fs::read(&outside).unwrap(), b"untouched");
        assert!(
            !fs::symlink_metadata(&target_link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read(&target_link).unwrap(), b"new-content");

        // Replacing an existing read-only file succeeds cleanly.
        fs::set_permissions(&target_link, fs::Permissions::from_mode(0o444)).unwrap();
        write_staged_atomic(&target_link, b"updated", 0o755).unwrap();
        assert_eq!(fs::read(&target_link).unwrap(), b"updated");
        assert_eq!(
            fs::metadata(&target_link).unwrap().permissions().mode() & 0o777,
            0o755
        );
    }

    #[test]
    fn test_inv_arch_183_stages_data_files_and_renders_service_template_for_custom_prefix() {
        let root = workspace::root();
        let destdir = tempfile::tempdir().unwrap();
        let args = Args {
            destdir: Some(destdir.path().to_path_buf()),
            prefix: Some("/usr/local".to_owned()),
            data_only: true,
            ..Args::default()
        };
        install_from_root(&root, &args).unwrap();

        let service = destdir
            .path()
            .join("usr/local/lib/systemd/user/tessera.service");
        let rendered = fs::read_to_string(&service).unwrap();
        assert!(rendered.contains("ExecStart=/usr/local/bin/tessera"));
        assert!(rendered.contains("/usr/local/lib/systemd/system/user@.service.d/"));
        assert!(rendered.contains("setcap cap_sys_nice+ep /usr/local/bin/tessera"));
        assert!(!rendered.contains("@bindir@"));
        assert!(!rendered.contains("@systemdsystemunitdir@"));

        let launcher = destdir.path().join("usr/local/bin/tessera-session");
        let launcher_mode = fs::metadata(&launcher).unwrap().permissions().mode() & 0o777;
        assert_eq!(launcher_mode, 0o755);

        let pam = destdir.path().join("etc/pam.d/tessera-lock");
        let pam_mode = fs::metadata(&pam).unwrap().permissions().mode() & 0o777;
        assert_eq!(pam_mode, 0o644);

        let license = destdir
            .path()
            .join("usr/local/share/licenses/tessera/LICENSE");
        assert!(license.is_file());
    }

    #[test]
    fn test_inv_arch_183_stages_selected_component_binaries_only() {
        let root = workspace::root();
        let destdir = tempfile::tempdir().unwrap();
        let fake_bins = tempfile::tempdir().unwrap();
        for name in ["tessera-cast", "tessera-castd", "tessera-cast-capture"] {
            fs::write(fake_bins.path().join(name), b"#!/bin/sh\n").unwrap();
        }
        let args = Args {
            destdir: Some(destdir.path().to_path_buf()),
            bin_dir: Some(fake_bins.path().to_path_buf()),
            components: vec!["casting".to_owned()],
            ..Args::default()
        };
        install_from_root(&root, &args).unwrap();

        assert!(destdir.path().join("usr/bin/tessera-cast").is_file());
        assert!(destdir.path().join("usr/bin/tessera-castd").is_file());
        assert!(
            destdir
                .path()
                .join("usr/bin/tessera-cast-capture")
                .is_file()
        );
        assert!(!destdir.path().join("usr/bin/tessera").exists());
        assert!(!destdir.path().join("etc/pam.d/tessera-lock").exists());
    }

    #[test]
    fn default_components_exclude_optional_casting() {
        let known: BTreeSet<String> = ["core", "agent", "casting"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        let default = resolve_components(&[], &known).unwrap().unwrap();
        assert!(default.contains("core"));
        assert!(default.contains("agent"));
        assert!(!default.contains("casting"));

        assert!(
            resolve_components(&["all".to_owned()], &known)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn default_install_succeeds_without_optional_casting_binaries() {
        let root = workspace::root();
        let destdir = tempfile::tempdir().unwrap();
        let fake_bins = tempfile::tempdir().unwrap();
        for name in [
            "tessera",
            "tessera-idle",
            "tessera-lock",
            "tessera-settings",
            "tessera-shell",
            "tessera-mcp",
            "tessera-nora",
            "tessera-networkd",
            "tessera-bluetoothd",
        ] {
            fs::write(fake_bins.path().join(name), b"#!/bin/sh\n").unwrap();
        }
        let args = Args {
            destdir: Some(destdir.path().to_path_buf()),
            bin_dir: Some(fake_bins.path().to_path_buf()),
            ..Args::default()
        };
        install_from_root(&root, &args).unwrap();

        assert!(destdir.path().join("usr/bin/tessera").is_file());
        assert!(destdir.path().join("usr/bin/tessera-mcp").is_file());
        assert!(destdir.path().join("usr/bin/tessera-nora").is_file());
        assert!(!destdir.path().join("usr/bin/tessera-cast").exists());
        assert!(!destdir.path().join("usr/bin/tessera-castd").exists());
        assert!(!destdir.path().join("usr/bin/tessera-cast-capture").exists());
    }

    #[test]
    fn unknown_component_fails_closed() {
        let root = workspace::root();
        let destdir = tempfile::tempdir().unwrap();
        let args = Args {
            destdir: Some(destdir.path().to_path_buf()),
            components: vec!["nonexistent".to_owned()],
            data_only: true,
            ..Args::default()
        };
        assert!(install_from_root(&root, &args).is_err());
    }
}
