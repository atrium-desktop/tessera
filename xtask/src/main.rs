//! Repository automation for the Tessera workspace: architecture gates and
//! i18n codegen. Run as `cargo run -p xtask -- <command>` (or `cargo xtask`)
//! from anywhere in the checkout.

mod error;
mod tasks;
mod workspace;

use crate::error::{Result, bail};

fn print_usage() {
    println!(
        "Tessera workspace automation\n\n\
         Usage: cargo xtask <COMMAND>\n\n\
         Commands:\n  \
           package-conformity\n  \
           check-boundaries\n  \
           check-vtables\n  \
           check-adrs\n  \
           check-docs\n  \
           i18n [--write]"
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
        "package-conformity" => tasks::package_conformity::run(),
        "check-boundaries" => tasks::check_boundaries::run(),
        "check-vtables" => tasks::check_vtables::run(),
        "check-adrs" => tasks::check_adrs::run(),
        "check-docs" => tasks::check_docs::run(),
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
        other => bail!("unknown xtask command: {other}"),
    }
}
