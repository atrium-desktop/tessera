//! Install completeness gate: every shipped binary is listed in the install
//! manifest, and every manifest binary exists in the workspace.
//!
//! `check-system-files` covers the `system/` tree. The product binaries are
//! shipped from `target/release/` and live outside that tree, so a new trusted
//! sibling could be added to the workspace while the install manifest silently
//! omitted it.
//!
//! This gate makes the two sources of truth agree:
//!
//! 1. **Workspace** — every binary target Cargo builds for a shipping package.
//! 2. **Manifest** — the `target/release/<name>` rows of the install manifest in
//!    `docs/how-to/build-and-run.md`.
//!
//! Every binary the workspace builds must appear in the manifest unless it is
//! explicitly declared development-only below, and every name in the manifest
//! must correspond to a real binary target.

use crate::error::{Context, Result, bail};
use crate::workspace;
use std::collections::BTreeSet;
use std::fs;

const MANIFEST: &str = "docs/how-to/build-and-run.md";
const PACKAGE: &str = "tessera";

/// Binary targets that are not distribution artifacts.
///
/// `xtask` is repository automation. Contributor-only executables such as the
/// lock and Settings previews are Cargo examples (ADR-0278), not `bin`
/// targets, so they never reach this list or `target/release/`.
const DEV_ONLY: [&str; 1] = ["xtask"];

/// `target/release/<name>` sources in the install manifest table.
fn manifest_binaries(markdown: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for line in markdown.lines() {
        let cells: Vec<&str> = line.split('|').map(str::trim).collect();
        let Some(source) = cells.get(1) else { continue };
        let source = source.trim_matches('`');
        if let Some(name) = source.strip_prefix("target/release/")
            && !name.is_empty()
            && !name.contains('/')
        {
            found.insert(name.to_owned());
        }
    }
    found
}

/// Binary targets Cargo builds for the shipping package(s).
///
/// `workspace::packages` resolves members, renames, and target kinds, so this
/// set cannot disagree with what `cargo build --workspace --bins` produces.
fn workspace_binaries() -> Result<BTreeSet<String>> {
    let packages = workspace::packages()?;
    let mut found = BTreeSet::new();
    for package in &packages {
        // Only the product packages ship; test support and the test entry
        // package are workspace members without installable binaries anyway.
        if package.name == "tessera-tests" || package.name == "tessera-test-support" {
            continue;
        }
        for target in &package.targets {
            if target.kind.iter().any(|kind| kind == "bin")
                && !DEV_ONLY.contains(&target.name.as_str())
            {
                found.insert(target.name.clone());
            }
        }
    }
    Ok(found)
}

pub fn run() -> Result<()> {
    let root = workspace::root();
    let manifest_path = root.join(MANIFEST);
    let manifest = fs::read_to_string(&manifest_path)
        .with_context(|| format!("reading {}", manifest_path.display()))?;

    let built = workspace_binaries()?;
    let packaged = manifest_binaries(&manifest);
    let mut violations = Vec::new();

    for name in &built {
        if !packaged.contains(name) {
            violations.push(format!(
                "{MANIFEST}: has no row for `target/release/{name}`"
            ));
        }
    }
    for name in &packaged {
        if !built.contains(name) {
            violations.push(format!(
                "{MANIFEST}: lists `target/release/{name}`, which is not a built binary"
            ));
        }
    }

    if !manifest.contains(&format!("`{PACKAGE}`")) {
        violations.push(format!(
            "{MANIFEST}: does not mention the `{PACKAGE}` package"
        ));
    }

    if !violations.is_empty() {
        for violation in &violations {
            eprintln!("install manifest: {violation}");
        }
        bail!("{} install manifest violation(s)", violations.len());
    }
    println!(
        "Install manifest: OK ({} shipped binaries agree across the workspace and manifest)",
        built.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_binary_rows_of_the_manifest_are_read() {
        let markdown = "| Source | Destination |\n|---|---|\n\
                        | `target/release/tessera` | `/usr/bin/tessera` | core |\n\
                        | `system/bin/tessera-session` | `/usr/bin/tessera-session` | core |\n\
                        | `LICENSE` | `/usr/share/licenses/tessera/LICENSE` | core |\n";
        assert_eq!(
            manifest_binaries(markdown),
            ["tessera".to_owned()].into_iter().collect::<BTreeSet<_>>()
        );
    }

    #[test]
    fn development_only_targets_are_named_explicitly() {
        // A new dev-only `bin` must be added here deliberately, not silently
        // shipped or silently dropped; contributor tools belong in examples.
        assert_eq!(DEV_ONLY, ["xtask"]);
    }
}
