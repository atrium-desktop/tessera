//! Shared declarative install manifest model, GNU path resolution, and
//! `@var@` template rendering (ADR-0311).
//!
//! `data/manifest.toml` is the single machine-readable source of truth shared
//! by `xtask install` (and the root `Makefile`) and `xtask check-install-manifest`.

use crate::error::{Context, Result, bail};
use serde::Deserialize;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

/// Workspace-relative path of the declarative install manifest.
pub const MANIFEST_FILE: &str = "data/manifest.toml";

/// Workspace-relative path of the user-facing Install Manifest documentation.
pub const MANIFEST_DOC: &str = "docs/how-to/build-and-run.md";

/// Known template placeholders expanded at install time.
pub const KNOWN_PLACEHOLDERS: [&str; 6] = [
    "@prefix@",
    "@bindir@",
    "@datadir@",
    "@sysconfdir@",
    "@systemduserunitdir@",
    "@systemdsystemunitdir@",
];

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallManifest {
    #[serde(default)]
    pub binary: Vec<BinaryEntry>,
    #[serde(default)]
    pub file: Vec<FileEntry>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BinaryEntry {
    pub name: String,
    pub dest: String,
    pub component: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileEntry {
    pub source: String,
    pub dest: String,
    pub mode: String,
    pub component: String,
    #[serde(default)]
    pub template: bool,
}

impl InstallManifest {
    pub fn load(root: &Path) -> Result<Self> {
        let path = root.join(MANIFEST_FILE);
        let raw =
            fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
        toml::from_str(&raw).with_context(|| format!("parsing {}", path.display()))
    }

    pub fn components(&self) -> BTreeSet<String> {
        self.binary
            .iter()
            .map(|entry| entry.component.clone())
            .chain(self.file.iter().map(|entry| entry.component.clone()))
            .collect()
    }
}

/// Standard GNU / systemd destination directories used to expand manifest
/// destinations and `.in` file templates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallPaths {
    pub prefix: String,
    pub bindir: String,
    pub datadir: String,
    pub sysconfdir: String,
    pub systemd_user_unit_dir: String,
    pub systemd_system_unit_dir: String,
}

impl Default for InstallPaths {
    fn default() -> Self {
        Self::from_prefix("/usr")
    }
}

impl InstallPaths {
    pub fn from_prefix(prefix: &str) -> Self {
        let prefix = normalize_abs_dir(prefix);
        Self {
            bindir: join_abs(&prefix, "bin"),
            datadir: join_abs(&prefix, "share"),
            sysconfdir: "/etc".to_owned(),
            systemd_user_unit_dir: join_abs(&prefix, "lib/systemd/user"),
            systemd_system_unit_dir: join_abs(&prefix, "lib/systemd/system"),
            prefix,
        }
    }

    /// Validate that every configured installation directory is an absolute
    /// path without parent-traversal segments.
    pub fn validate(&self) -> Result<()> {
        for (name, value) in [
            ("prefix", &self.prefix),
            ("bindir", &self.bindir),
            ("datadir", &self.datadir),
            ("sysconfdir", &self.sysconfdir),
            ("systemd-user-unit-dir", &self.systemd_user_unit_dir),
            ("systemd-system-unit-dir", &self.systemd_system_unit_dir),
        ] {
            validate_abs_path(name, value)?;
        }
        Ok(())
    }

    /// Expand all known `@var@` placeholders in `text` and fail closed if any
    /// unknown `@token@` placeholder remains.
    pub fn expand(&self, text: &str) -> Result<String> {
        let expanded = text
            .replace("@prefix@", &self.prefix)
            .replace("@bindir@", &self.bindir)
            .replace("@datadir@", &self.datadir)
            .replace("@sysconfdir@", &self.sysconfdir)
            .replace("@systemduserunitdir@", &self.systemd_user_unit_dir)
            .replace("@systemdsystemunitdir@", &self.systemd_system_unit_dir);
        if let Some(unknown) = find_placeholder(&expanded) {
            bail!("unexpanded template placeholder `{unknown}`");
        }
        Ok(expanded)
    }
}

/// Normalize an absolute directory path by trimming trailing `/` (except `/`).
pub fn normalize_abs_dir(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        "/".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn join_abs(base: &str, rel: &str) -> String {
    if base == "/" {
        format!("/{rel}")
    } else {
        format!("{base}/{rel}")
    }
}

/// Validate that `value` is an absolute path without `..` components.
pub fn validate_abs_path(label: &str, value: &str) -> Result<()> {
    if !value.starts_with('/') {
        bail!("{label} must be an absolute path, got `{value}`");
    }
    for component in Path::new(value).components() {
        if matches!(component, Component::ParentDir) {
            bail!("{label} must not contain `..`, got `{value}`");
        }
    }
    Ok(())
}

/// Map an expanded absolute destination path (e.g. `/usr/bin/tessera`) under a
/// staging `destdir` (e.g. `<destdir>/usr/bin/tessera`).
pub fn stage_path(destdir: &Path, expanded_dest: &str) -> Result<PathBuf> {
    validate_abs_path("destination", expanded_dest)?;
    let relative = expanded_dest.trim_start_matches('/');
    if relative.is_empty() {
        bail!("destination cannot be `/`");
    }
    Ok(destdir.join(relative))
}

/// Parse an octal file mode from the manifest (`"0644"` or `"0755"`).
pub fn parse_mode(mode: &str) -> Result<u32> {
    match mode {
        "0644" => Ok(0o644),
        "0755" => Ok(0o755),
        other => bail!("unsupported install mode `{other}` (expected `0644` or `0755`)"),
    }
}

/// Return the first `@[a-z_]+@` placeholder token found in `text`, if any.
pub fn find_placeholder(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'@' {
            let start = index + 1;
            let mut end = start;
            while end < bytes.len() && (bytes[end].is_ascii_lowercase() || bytes[end] == b'_') {
                end += 1;
            }
            if end > start && end < bytes.len() && bytes[end] == b'@' {
                return Some(text[index..=end].to_owned());
            }
        }
        index += 1;
    }
    None
}

/// Whether `text` contains at least one known `@var@` placeholder.
pub fn contains_known_placeholder(text: &str) -> bool {
    KNOWN_PLACEHOLDERS.iter().any(|token| text.contains(token))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_paths_expand_standard_gnu_locations() {
        let paths = InstallPaths::default();
        assert_eq!(
            paths.expand("@bindir@/tessera").unwrap(),
            "/usr/bin/tessera"
        );
        assert_eq!(
            paths
                .expand("@systemduserunitdir@/tessera.service")
                .unwrap(),
            "/usr/lib/systemd/user/tessera.service"
        );
        assert_eq!(
            paths.expand("@sysconfdir@/pam.d/tessera-lock").unwrap(),
            "/etc/pam.d/tessera-lock"
        );
    }

    #[test]
    fn custom_prefix_retargets_all_prefix_dirs_but_keeps_sysconfdir() {
        let paths = InstallPaths::from_prefix("/usr/local/");
        assert_eq!(paths.bindir, "/usr/local/bin");
        assert_eq!(paths.datadir, "/usr/local/share");
        assert_eq!(paths.systemd_user_unit_dir, "/usr/local/lib/systemd/user");
        assert_eq!(
            paths.systemd_system_unit_dir,
            "/usr/local/lib/systemd/system"
        );
        assert_eq!(paths.sysconfdir, "/etc");
    }

    #[test]
    fn unknown_placeholder_fails_closed() {
        let paths = InstallPaths::default();
        assert!(paths.expand("@libexecdir@/foo").is_err());
        // Email-like strings or systemd `@` unit names are not `@[a-z_]+@` placeholders.
        assert_eq!(
            paths.expand("user@.service.d/50-tessera.conf").unwrap(),
            "user@.service.d/50-tessera.conf"
        );
    }

    #[test]
    fn stage_path_rejects_traversal_and_root() {
        let destdir = Path::new("/tmp/stage");
        assert_eq!(
            stage_path(destdir, "/usr/bin/tessera").unwrap(),
            PathBuf::from("/tmp/stage/usr/bin/tessera")
        );
        assert!(stage_path(destdir, "usr/bin/tessera").is_err());
        assert!(stage_path(destdir, "/usr/../etc/passwd").is_err());
        assert!(stage_path(destdir, "/").is_err());
    }
}
