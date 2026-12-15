//! Repository automation for the Tessera workspace: architecture gates,
//! i18n codegen, installation staging, and release-pin management. Run as
//! `cargo run -p xtask -- <command>` (or `cargo xtask`) from anywhere in the
//! checkout. Workspace tests run directly through `cargo nextest run`.

mod error;
mod tasks;
mod workspace;

use crate::error::{Result, bail};

fn print_usage() {
    println!(
        "Tessera workspace automation\n\n\
         Usage: cargo xtask <COMMAND>\n\n\
         Commands:\n  \
           package-conformity [--fix]\n  \
           check-boundaries\n  \
           check-bootstrap-admission\n  \
           check-vtables\n  \
           check-adrs\n  \
           check-docs\n  \
           check-install-manifest\n  \
           install --destdir <DIR> [OPTIONS]\n  \
           check-panics [--update]\n  \
           check-profile\n  \
           i18n [--write]\n  \
           optics [--tag-only | --set <TAG>]"
    );
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let Some(cmd) = args.next() else {
        print_usage();
        return Ok(());
    };
    match cmd.as_str() {
        "-h" | "--help" | "help" => {
            print_usage();
            Ok(())
        }
        "package-conformity" => {
            let mut parsed = tasks::package_conformity::Args::default();
            for arg in args {
                match arg.as_str() {
                    "--fix" => parsed.fix = true,
                    other => bail!("unknown argument for package-conformity: {other}"),
                }
            }
            tasks::package_conformity::run(parsed)
        }
        "check-boundaries" => tasks::check_boundaries::run(),
        "check-bootstrap-admission" => tasks::check_bootstrap_admission::run(),
        "check-vtables" => tasks::check_vtables::run(),
        "check-adrs" => tasks::check_adrs::run(),
        "check-docs" => tasks::check_docs::run(),
        "check-install-manifest" => tasks::check_install_manifest::run(),
        "install" => {
            let mut parsed = tasks::install::Args::default();
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "-h" | "--help" => {
                        tasks::install::print_usage();
                        return Ok(());
                    }
                    "--destdir" => {
                        let val = args.next().ok_or("--destdir requires DIR")?;
                        parsed.destdir = Some(val.into());
                    }
                    s if s.starts_with("--destdir=") => {
                        parsed.destdir = Some(s["--destdir=".len()..].into());
                    }
                    "--prefix" => {
                        parsed.prefix = Some(args.next().ok_or("--prefix requires PATH")?);
                    }
                    s if s.starts_with("--prefix=") => {
                        parsed.prefix = Some(s["--prefix=".len()..].to_owned());
                    }
                    "--bindir" => {
                        parsed.bindir = Some(args.next().ok_or("--bindir requires PATH")?);
                    }
                    s if s.starts_with("--bindir=") => {
                        parsed.bindir = Some(s["--bindir=".len()..].to_owned());
                    }
                    "--datadir" => {
                        parsed.datadir = Some(args.next().ok_or("--datadir requires PATH")?);
                    }
                    s if s.starts_with("--datadir=") => {
                        parsed.datadir = Some(s["--datadir=".len()..].to_owned());
                    }
                    "--sysconfdir" => {
                        parsed.sysconfdir = Some(args.next().ok_or("--sysconfdir requires PATH")?);
                    }
                    s if s.starts_with("--sysconfdir=") => {
                        parsed.sysconfdir = Some(s["--sysconfdir=".len()..].to_owned());
                    }
                    "--systemd-user-unit-dir" => {
                        parsed.systemd_user_unit_dir =
                            Some(args.next().ok_or("--systemd-user-unit-dir requires PATH")?);
                    }
                    s if s.starts_with("--systemd-user-unit-dir=") => {
                        parsed.systemd_user_unit_dir =
                            Some(s["--systemd-user-unit-dir=".len()..].to_owned());
                    }
                    "--systemd-system-unit-dir" => {
                        parsed.systemd_system_unit_dir = Some(
                            args.next()
                                .ok_or("--systemd-system-unit-dir requires PATH")?,
                        );
                    }
                    s if s.starts_with("--systemd-system-unit-dir=") => {
                        parsed.systemd_system_unit_dir =
                            Some(s["--systemd-system-unit-dir=".len()..].to_owned());
                    }
                    "--bin-dir" => {
                        let val = args.next().ok_or("--bin-dir requires DIR")?;
                        parsed.bin_dir = Some(val.into());
                    }
                    s if s.starts_with("--bin-dir=") => {
                        parsed.bin_dir = Some(s["--bin-dir=".len()..].into());
                    }
                    "--component" => {
                        parsed
                            .components
                            .push(args.next().ok_or("--component requires NAME")?);
                    }
                    s if s.starts_with("--component=") => {
                        parsed.components.push(s["--component=".len()..].to_owned());
                    }
                    "--data-only" => parsed.data_only = true,
                    "--dry-run" => parsed.dry_run = true,
                    other => bail!("unknown argument for install: {other}"),
                }
            }
            tasks::install::run(parsed)
        }
        "check-panics" => {
            let mut parsed = tasks::check_panics::Args::default();
            for arg in args {
                match arg.as_str() {
                    "--update" => parsed.update = true,
                    other => bail!("unknown argument for check-panics: {other}"),
                }
            }
            tasks::check_panics::run(parsed)
        }
        "check-profile" => tasks::check_profile::run(),
        "i18n" => {
            let mut parsed = tasks::i18n::Args::default();
            for arg in args {
                match arg.as_str() {
                    "--write" => parsed.write = true,
                    other => bail!("unknown argument for i18n: {other}"),
                }
            }
            tasks::i18n::run(parsed)
        }
        "optics" => {
            let mut parsed = tasks::optics::Args::default();
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "-t" | "--tag-only" => parsed.tag_only = true,
                    "--set" => {
                        let tag = args.next().ok_or("--set requires TAG")?;
                        parsed.set = Some(tag);
                    }
                    s if s.starts_with("--set=") => {
                        parsed.set = Some(s["--set=".len()..].to_string());
                    }
                    other => bail!("unknown argument for optics: {other}"),
                }
            }
            if parsed.tag_only && parsed.set.is_some() {
                bail!("--tag-only conflicts with --set");
            }
            tasks::optics::run(parsed)
        }
        other => bail!("unknown xtask command: {other}"),
    }
}
