//! Unified install contract gate (ADR-0311, `[INV-ARCH-182]`).
//!
//! `data/manifest.toml` is the single machine-readable source of truth for
//! every artifact Tessera installs: workspace binaries, system integration
//! files under `data/`, templates, file modes, and `LICENSE`.
//!
//! This gate fails closed on any drift across:
//!
//! 1. **Workspace binaries** — every shipping Cargo `bin` target (outside
//!    `DEV_ONLY`) has exactly one `[[binary]]` entry in `data/manifest.toml`,
//!    and every `[[binary]]` names a real workspace binary with a valid
//!    component.
//! 2. **`data/` tree, modes, templates & desktop entries** — every file under
//!    `data/` (except `data/manifest.toml`) sits inside a known functional
//!    directory (`applications`, `avatars`, `bin`, `icons`, `pam`, `systemd`), appears in
//!    `[[file]]` exactly once, matches its declared POSIX mode on disk,
//!    respects the `.in` template contract (no hardcoded
//!    `ExecStart=/usr/bin/tessera`, no unexpanded `@var@` placeholders), and
//!    every desktop entry's `Exec`/`TryExec`/`Icon`/`StartupWMClass` matches a
//!    shipped executable, icon, and reverse-DNS application ID.
//! 3. **Documented Install Manifest** — every row of the Install Manifest table
//!    in `docs/how-to/build-and-run.md` matches `data/manifest.toml` 1:1
//!    (source, default `/usr` expanded destination, and component).
//! 4. **Living Markdown references** — every `data/<subdir>…` path or glob
//!    quoted in living Markdown resolves on disk, and retired `system/…` and
//!    root `assets/…` paths do not linger in living docs.

use crate::error::{Context, Result, bail};
use crate::tasks::install_manifest::{
    InstallManifest, InstallPaths, MANIFEST_DOC, MANIFEST_FILE, contains_known_placeholder,
    find_placeholder, parse_mode,
};
use crate::workspace;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

const PACKAGE: &str = "tessera";

/// Binary targets that are not distribution artifacts.
///
/// `xtask` is repository automation. Contributor-only executables such as the
/// lock and Settings previews are Cargo examples (ADR-0278), not `bin`
/// targets, so they never reach this list or `target/release/`.
const DEV_ONLY: [&str; 1] = ["xtask"];

/// Declared subpackage components permitted in `data/manifest.toml`.
const KNOWN_COMPONENTS: [&str; 3] = ["core", "agent", "casting"];

/// Functional subdirectories allowed under `data/`.
const DATA_SUBDIRS: [&str; 6] = ["applications", "avatars", "bin", "icons", "pam", "systemd"];

/// Retired `system/` prefix directories checked against living docs.
const RETIRED_SYSTEM_DIRS: [&str; 6] = ["bin", "etc", "lib", "libexec", "sbin", "share"];

/// Retired root `assets/` subdirectories checked against living docs.
const RETIRED_ASSETS_DIRS: [&str; 4] = ["cursors", "debug", "icons", "wallpapers"];

#[derive(Debug, Clone, PartialEq, Eq)]
struct DocRow {
    source: String,
    dest: String,
    component: String,
}

fn in_data_subdir(relative: &str) -> bool {
    let first = relative.split('/').next().unwrap_or_default();
    first.is_empty() || first == "manifest.toml" || DATA_SUBDIRS.contains(&first)
}

fn workspace_binaries() -> Result<BTreeSet<String>> {
    let packages = workspace::packages()?;
    let mut found = BTreeSet::new();
    for package in &packages {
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

/// Extract all `| Source | Destination | Component |` rows from the Install
/// Manifest table in `docs/how-to/build-and-run.md`.
fn parse_doc_manifest_rows(markdown: &str) -> Vec<DocRow> {
    let mut rows = Vec::new();
    let mut in_table = false;
    for line in markdown.lines() {
        let trimmed = line.trim();
        if trimmed == "| Source | Destination | Component |" {
            in_table = true;
            continue;
        }
        if !in_table {
            continue;
        }
        if !trimmed.starts_with('|') {
            break;
        }
        let cells: Vec<&str> = trimmed.split('|').map(str::trim).collect();
        let (Some(source), Some(dest), Some(component)) =
            (cells.get(1), cells.get(2), cells.get(3))
        else {
            continue;
        };
        if source.chars().all(|c| c == '-' || c == ':') {
            continue;
        }
        rows.push(DocRow {
            source: source.trim_matches('`').to_owned(),
            dest: dest.trim_matches('`').to_owned(),
            component: component.trim_matches('`').to_owned(),
        });
    }
    rows
}

/// Extract key/value pairs from the `[Desktop Entry]` group of a `.desktop` file.
fn parse_desktop_entry_fields(content: &str) -> BTreeMap<String, String> {
    let mut fields = BTreeMap::new();
    let mut in_group = false;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_group = trimmed == "[Desktop Entry]";
            continue;
        }
        if in_group && let Some((key, value)) = trimmed.split_once('=') {
            fields.insert(key.trim().to_owned(), value.trim().to_owned());
        }
    }
    fields
}

/// Cross-check a `.desktop` entry against the manifest's shipped executables
/// and icons (`docs/dev/first-party-applications.md`).
fn validate_desktop_entry(
    source: &str,
    content: &str,
    shipped_executables: &BTreeSet<String>,
    shipped_icon_stems: &BTreeSet<String>,
) -> Vec<String> {
    let mut violations = Vec::new();
    let fields = parse_desktop_entry_fields(content);
    let stem = Path::new(source)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();

    match fields.get("Exec").and_then(|v| v.split_whitespace().next()) {
        Some(exec) if shipped_executables.contains(exec) => {}
        Some(exec) => violations.push(format!(
            "{source}: `Exec={exec}` does not match any shipped executable in {MANIFEST_FILE}"
        )),
        None => violations.push(format!("{source}: missing `Exec=` in [Desktop Entry]")),
    }
    match fields.get("TryExec") {
        Some(exec) if shipped_executables.contains(exec) => {}
        Some(exec) => violations.push(format!(
            "{source}: `TryExec={exec}` does not match any shipped executable in {MANIFEST_FILE}"
        )),
        None => violations.push(format!("{source}: missing `TryExec=` in [Desktop Entry]")),
    }
    match fields.get("Icon") {
        Some(icon) if shipped_icon_stems.contains(icon) => {}
        Some(icon) => violations.push(format!(
            "{source}: `Icon={icon}` has no matching icon shipped under `data/icons/`"
        )),
        None => violations.push(format!("{source}: missing `Icon=` in [Desktop Entry]")),
    }
    match fields.get("StartupWMClass") {
        Some(wm_class) if wm_class == stem => {}
        Some(wm_class) => violations.push(format!(
            "{source}: `StartupWMClass={wm_class}` does not match desktop entry ID `{stem}`"
        )),
        None => violations.push(format!(
            "{source}: missing `StartupWMClass=` in [Desktop Entry]"
        )),
    }
    violations
}

/// Extract path tokens starting with `prefix` (e.g. `"data/"`) from Markdown,
/// skipping placeholders containing `<` and embedded substrings.
fn path_references(
    markdown: &str,
    prefix: &str,
    accept_relative: impl Fn(&str) -> bool,
) -> Vec<(usize, String)> {
    let mut found = Vec::new();
    for (index, line) in markdown.lines().enumerate() {
        let mut offset = 0;
        while let Some(position) = line[offset..].find(prefix) {
            let start = offset + position;
            offset = start + prefix.len();
            let preceded = line[..start].chars().next_back();
            if preceded.is_some_and(|c| c.is_alphanumeric() || matches!(c, '/' | '-' | '_' | '.')) {
                continue;
            }
            let token: String = line[start..]
                .chars()
                .take_while(|c| {
                    !c.is_whitespace() && !matches!(c, '`' | '"' | '\'' | ')' | ']' | ',')
                })
                .collect();
            let token = token.trim_end_matches(['.', ':', ';']);
            let relative = &token[prefix.len()..];
            if !token.contains('<') && accept_relative(relative) {
                found.push((index + 1, token.to_owned()));
            }
        }
    }
    found
}

/// Whether a referenced path exists. A `*` in the last segment is a glob that
/// must match at least one entry.
fn resolves(root: &Path, reference: &str) -> bool {
    let path = root.join(reference.trim_end_matches('/'));
    let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
        return false;
    };
    let Some((prefix, suffix)) = name.split_once('*') else {
        return path.exists();
    };
    let Some(Ok(entries)) = path.parent().map(fs::read_dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let entry = entry.file_name().to_string_lossy().into_owned();
        entry.len() >= prefix.len() + suffix.len()
            && entry.starts_with(prefix)
            && entry.ends_with(suffix)
    })
}

pub fn run() -> Result<()> {
    let root = workspace::root();
    let manifest = InstallManifest::load(&root)?;
    let default_paths = InstallPaths::default();
    let custom_paths = InstallPaths::from_prefix("/usr/local");

    let mut violations = Vec::new();
    let mut seen_destinations: BTreeMap<String, String> = BTreeMap::new();
    let mut expected_doc_rows: BTreeMap<String, DocRow> = BTreeMap::new();
    let mut shipped_executables: BTreeSet<String> = BTreeSet::new();
    let mut shipped_icon_stems: BTreeSet<String> = BTreeSet::new();

    // 1. Validate binaries against Cargo workspace targets.
    let built = workspace_binaries()?;
    let mut manifest_bins = BTreeSet::new();
    for entry in &manifest.binary {
        if !KNOWN_COMPONENTS.contains(&entry.component.as_str()) {
            violations.push(format!(
                "{MANIFEST_FILE}: binary `{}` has unknown component `{}` (expected one of {KNOWN_COMPONENTS:?})",
                entry.name, entry.component
            ));
        }
        if !manifest_bins.insert(entry.name.clone()) {
            violations.push(format!(
                "{MANIFEST_FILE}: duplicate [[binary]] entry `{}`",
                entry.name
            ));
        }
        shipped_executables.insert(entry.name.clone());
        if !built.contains(&entry.name) {
            violations.push(format!(
                "{MANIFEST_FILE}: lists binary `{}`, which is not a built workspace binary",
                entry.name
            ));
        }
        match default_paths.expand(&entry.dest) {
            Ok(dest) => {
                if let Some(prev) = seen_destinations.insert(dest.clone(), entry.name.clone()) {
                    violations.push(format!(
                        "{MANIFEST_FILE}: duplicate destination `{dest}` (claimed by `{prev}` and `{}`)",
                        entry.name
                    ));
                }
                let source = format!("target/release/{}", entry.name);
                expected_doc_rows.insert(
                    source.clone(),
                    DocRow {
                        source,
                        dest,
                        component: entry.component.clone(),
                    },
                );
            }
            Err(err) => violations.push(format!(
                "{MANIFEST_FILE}: binary `{}` has invalid dest `{}`: {err}",
                entry.name, entry.dest
            )),
        }
    }
    for name in &built {
        if !manifest_bins.contains(name) {
            violations.push(format!(
                "{MANIFEST_FILE}: missing [[binary]] entry for workspace binary `{name}`"
            ));
        }
    }

    // 2. Validate data/ tree and every [[file]] entry.
    let data_dir = root.join("data");
    let data_files = workspace::files(&data_dir, |_| true)?;
    let mut unreferenced_data: BTreeSet<String> = BTreeSet::new();
    for file in &data_files {
        let relative = file
            .strip_prefix(&data_dir)
            .expect("walked under data/")
            .to_string_lossy()
            .replace('\\', "/");
        if relative == "manifest.toml" {
            continue;
        }
        if !in_data_subdir(&relative) {
            violations.push(format!(
                "data/{relative} is outside the functional directories {DATA_SUBDIRS:?}"
            ));
        }
        unreferenced_data.insert(format!("data/{relative}"));
    }
    if unreferenced_data.is_empty() {
        bail!("data/ contains no installable files");
    }

    let mut seen_file_sources = BTreeSet::new();
    let mut desktop_entries: Vec<(String, String)> = Vec::new();
    for entry in &manifest.file {
        if !KNOWN_COMPONENTS.contains(&entry.component.as_str()) {
            violations.push(format!(
                "{MANIFEST_FILE}: `{}` has unknown component `{}` (expected one of {KNOWN_COMPONENTS:?})",
                entry.source, entry.component
            ));
        }
        if !seen_file_sources.insert(entry.source.clone()) {
            violations.push(format!(
                "{MANIFEST_FILE}: duplicate [[file]] entry for `{}`",
                entry.source
            ));
        }
        unreferenced_data.remove(&entry.source);

        if entry.source.starts_with("data/bin/")
            && let Some(name) = Path::new(&entry.source)
                .file_name()
                .and_then(|n| n.to_str())
        {
            shipped_executables.insert(name.to_owned());
        }
        if entry.source.starts_with("data/icons/")
            && let Some(stem) = Path::new(&entry.source)
                .file_stem()
                .and_then(|s| s.to_str())
        {
            shipped_icon_stems.insert(stem.to_owned());
        }

        let disk_path = root.join(&entry.source);
        if !disk_path.is_file() {
            violations.push(format!(
                "{MANIFEST_FILE}: source `{}` does not exist",
                entry.source
            ));
            continue;
        }

        let mode = match parse_mode(&entry.mode) {
            Ok(mode) => Some(mode),
            Err(err) => {
                violations.push(format!("{MANIFEST_FILE}: `{}`: {err}", entry.source));
                None
            }
        };

        if let Some(expected_mode) = mode {
            let expected_exec = expected_mode & 0o111 != 0;
            let actual_exec = fs::metadata(&disk_path)?.permissions().mode() & 0o111 != 0;
            if entry.source.starts_with("data/bin/") && !expected_exec {
                violations.push(format!(
                    "{MANIFEST_FILE}: `{}` under data/bin/ must have mode `0755`",
                    entry.source
                ));
            }
            if !entry.source.starts_with("data/bin/") && expected_exec {
                violations.push(format!(
                    "{MANIFEST_FILE}: `{}` outside data/bin/ must have mode `0644`",
                    entry.source
                ));
            }
            if expected_exec != actual_exec {
                violations.push(format!(
                    "{}: file mode on disk does not match manifest mode `{}`",
                    entry.source, entry.mode
                ));
            }
        }

        let is_in_suffix = entry.source.ends_with(".in");
        if is_in_suffix != entry.template {
            violations.push(format!(
                "{MANIFEST_FILE}: `{}` must pair `.in` suffix with `template = true`",
                entry.source
            ));
        }

        if entry.source.starts_with("data/avatars/")
            && matches!(
                disk_path.extension().and_then(|ext| ext.to_str()),
                Some("vrm" | "vrma")
            )
        {
            use std::io::Read;
            let mut header = [0; 12];
            let mut file = fs::File::open(&disk_path)?;
            if file.read_exact(&mut header).is_err()
                || &header[..8] != b"glTF\x02\0\0\0"
                || u64::from(u32::from_le_bytes(header[8..].try_into().unwrap()))
                    != file.metadata()?.len()
            {
                violations.push(format!(
                    "{}: invalid binary glTF header or size",
                    entry.source
                ));
            }
        } else if entry.source.starts_with("data/") {
            let content = fs::read_to_string(&disk_path)
                .with_context(|| format!("reading {}", disk_path.display()))?;
            if entry.template {
                if !contains_known_placeholder(&content) {
                    violations.push(format!(
                        "{}: marked `template = true` but contains no known @var@ placeholder",
                        entry.source
                    ));
                }
                for paths in [&default_paths, &custom_paths] {
                    if let Err(err) = paths.expand(&content) {
                        violations.push(format!(
                            "{}: template expansion failed: {err}",
                            entry.source
                        ));
                    }
                }
            } else if let Some(token) = find_placeholder(&content) {
                violations.push(format!(
                    "{}: contains template placeholder `{token}` without `template = true`",
                    entry.source
                ));
            }

            if entry.source.starts_with("data/systemd/")
                && content
                    .lines()
                    .any(|line| line.trim() == "ExecStart=/usr/bin/tessera")
            {
                violations.push(format!(
                    "{}: hardcodes `ExecStart=/usr/bin/tessera`; use `ExecStart=@bindir@/tessera` in a `.in` template",
                    entry.source
                ));
            }

            if entry.source.starts_with("data/applications/") && entry.source.ends_with(".desktop")
            {
                desktop_entries.push((entry.source.clone(), content));
            }
        }

        match default_paths.expand(&entry.dest) {
            Ok(dest) => {
                if let Some(prev) = seen_destinations.insert(dest.clone(), entry.source.clone()) {
                    violations.push(format!(
                        "{MANIFEST_FILE}: duplicate destination `{dest}` (claimed by `{prev}` and `{}`)",
                        entry.source
                    ));
                }
                expected_doc_rows.insert(
                    entry.source.clone(),
                    DocRow {
                        source: entry.source.clone(),
                        dest,
                        component: entry.component.clone(),
                    },
                );
            }
            Err(err) => violations.push(format!(
                "{MANIFEST_FILE}: `{}` has invalid dest `{}`: {err}",
                entry.source, entry.dest
            )),
        }
    }

    for extra in unreferenced_data {
        violations.push(format!("{extra} is not listed in {MANIFEST_FILE}"));
    }

    for (source, content) in &desktop_entries {
        violations.extend(validate_desktop_entry(
            source,
            content,
            &shipped_executables,
            &shipped_icon_stems,
        ));
    }

    // 3. Validate Install Manifest table in docs/how-to/build-and-run.md.
    let doc_path = root.join(MANIFEST_DOC);
    let doc_markdown =
        fs::read_to_string(&doc_path).with_context(|| format!("reading {}", doc_path.display()))?;
    if !doc_markdown.contains(&format!("`{PACKAGE}`")) {
        violations.push(format!(
            "{MANIFEST_DOC}: does not mention the `{PACKAGE}` package"
        ));
    }
    let doc_rows = parse_doc_manifest_rows(&doc_markdown);
    if doc_rows.is_empty() {
        violations.push(format!(
            "{MANIFEST_DOC}: Install Manifest table is missing or empty"
        ));
    }
    let mut remaining_expected = expected_doc_rows.clone();
    for row in &doc_rows {
        match remaining_expected.remove(&row.source) {
            None => violations.push(format!(
                "{MANIFEST_DOC}: row `{}` is not in {MANIFEST_FILE} (or is duplicated)",
                row.source
            )),
            Some(expected) => {
                if row.dest != expected.dest {
                    violations.push(format!(
                        "{MANIFEST_DOC}: `{}` installs to `{}`; {MANIFEST_FILE} implies `{}`",
                        row.source, row.dest, expected.dest
                    ));
                }
                if row.component != expected.component {
                    violations.push(format!(
                        "{MANIFEST_DOC}: `{}` has component `{}`; {MANIFEST_FILE} declares `{}`",
                        row.source, row.component, expected.component
                    ));
                }
            }
        }
    }
    for missing in remaining_expected.keys() {
        violations.push(format!(
            "{MANIFEST_DOC}: missing Install Manifest row for `{missing}`"
        ));
    }

    // 4. Validate living Markdown references to data/ and ensure retired
    //    system/ and assets/ root paths do not linger.
    let docs = workspace::files(&root, |path| path.extension().is_some_and(|e| e == "md"))?;
    for doc in docs {
        let shown = workspace::display(&doc);
        if shown.starts_with("docs/adr/") || shown == "CHANGELOG.md" {
            continue;
        }
        let content = fs::read_to_string(&doc)?;
        for (line, reference) in path_references(&content, "data/", in_data_subdir) {
            if !resolves(&root, &reference) {
                violations.push(format!("{shown}:{line}: `{reference}` does not exist"));
            }
        }
        for (line, reference) in path_references(&content, "system/", |rel| {
            let first = rel.split('/').next().unwrap_or_default();
            !first.is_empty() && RETIRED_SYSTEM_DIRS.contains(&first)
        }) {
            violations.push(format!(
                "{shown}:{line}: retired path `{reference}` (migrated to `data/` in ADR-0311)"
            ));
        }
        for (line, reference) in path_references(&content, "assets/", |rel| {
            let first = rel.split('/').next().unwrap_or_default();
            !first.is_empty() && RETIRED_ASSETS_DIRS.contains(&first)
        }) {
            violations.push(format!(
                "{shown}:{line}: retired root path `{reference}` (relocated to owning crates/fixtures in ADR-0311)"
            ));
        }
    }

    if !violations.is_empty() {
        for violation in &violations {
            eprintln!("install manifest: {violation}");
        }
        bail!("{} install manifest violation(s)", violations.len());
    }

    println!(
        "Install manifest: OK ({} binaries, {} data/license files, docs and references in sync)",
        manifest.binary.len(),
        manifest.file.len(),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_inv_arch_182_parses_install_manifest_table_rows() {
        let markdown = "## Install Manifest\n\n\
                        | Source | Destination | Component |\n\
                        |--------|-------------|-----------|\n\
                        | `target/release/tessera` | `/usr/bin/tessera` | core |\n\
                        | `data/bin/tessera-session` | `/usr/bin/tessera-session` | core |\n\n\
                        Trailing text.\n";
        let rows = parse_doc_manifest_rows(markdown);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].source, "target/release/tessera");
        assert_eq!(rows[0].dest, "/usr/bin/tessera");
        assert_eq!(rows[0].component, "core");
        assert_eq!(rows[1].source, "data/bin/tessera-session");
    }

    #[test]
    fn test_inv_arch_182_desktop_entry_cross_validation_rejects_drift() {
        let bins: BTreeSet<String> = ["tessera-settings".to_owned()].into_iter().collect();
        let icons: BTreeSet<String> = ["com.hihusky.Tessera.Settings".to_owned()]
            .into_iter()
            .collect();

        let valid = "[Desktop Entry]\n\
                     Exec=tessera-settings\n\
                     TryExec=tessera-settings\n\
                     Icon=com.hihusky.Tessera.Settings\n\
                     StartupWMClass=com.hihusky.Tessera.Settings\n";
        assert!(
            validate_desktop_entry(
                "data/applications/com.hihusky.Tessera.Settings.desktop",
                valid,
                &bins,
                &icons,
            )
            .is_empty()
        );

        let drifted = "[Desktop Entry]\n\
                       Exec=nonexistent-bin\n\
                       TryExec=missing-bin\n\
                       Icon=missing-icon\n\
                       StartupWMClass=wrong.AppId\n";
        let errors = validate_desktop_entry(
            "data/applications/com.hihusky.Tessera.Settings.desktop",
            drifted,
            &bins,
            &icons,
        );
        assert_eq!(errors.len(), 4, "{errors:?}");
    }

    #[test]
    fn development_only_targets_are_named_explicitly() {
        assert_eq!(DEV_ONLY, ["xtask"]);
    }

    #[test]
    fn globs_must_match_an_entry() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("applications")).unwrap();
        fs::write(dir.path().join("applications/a.desktop"), "").unwrap();
        assert!(resolves(dir.path(), "applications/*.desktop"));
        assert!(resolves(dir.path(), "applications/*"));
        assert!(resolves(dir.path(), "applications/"));
        assert!(!resolves(dir.path(), "applications/*.svg"));
        assert!(!resolves(dir.path(), "missing/*"));
    }

    #[test]
    fn references_skip_placeholders_and_foreign_prefixes() {
        let found = path_references(
            "install `data/pam/x` and data/applications/*.\n\
             `data/<path>` maps; target/data/y and my-data/z are not ours;\n\
             read data/metadata prose.",
            "data/",
            in_data_subdir,
        );
        let tokens: Vec<_> = found.iter().map(|(_, t)| t.as_str()).collect();
        assert_eq!(tokens, ["data/pam/x", "data/applications/*"]);
    }

    #[test]
    fn test_inv_arch_182_live_repository_satisfies_install_manifest() {
        run().expect("live repository must satisfy the unified install manifest gate");
    }
}
