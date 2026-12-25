//! Enforce hard architectural dependency boundaries over `cargo metadata`
//! and per-crate lint policy invariants (ADR-0207, ADR-0283, ADR-0338, ADR-0339,
//! ADR-0349, INV-ARCH-49).

use crate::error::{Result, bail};
use crate::workspace::{self, Package};
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

/// The compositor package is an application, not a library. Only the root
/// external test suite may depend on it, to exercise the production binaries.
const APPLICATION: &str = "tessera";
const APPLICATION_CONSUMER: &str = "tessera-tests";

/// Dev-only preview harness package (ADR-0278, ADR-0349). Must never appear
/// as a `normal` dependency in any workspace crate.
const SHELL_PREVIEW: &str = "tessera-shell-preview";

/// Pure core chrome host crate (ADR-0021, ADR-0349).
const SHELL_CORE: &str = "tessera-shell";

/// Supervised ordinary-chrome shell client process (ADR-0297).
const SHELL_CLIENT: &str = "tessera-shell-client";

/// Compositor-owned trusted/scene-dependent chrome crate (ADR-0349).
const SHELL_COMPOSITOR: &str = "tessera-shell-compositor";

/// Native-free AT-SPI accessibility crate (ADR-0166, ADR-0349).
const SHELL_A11Y: &str = "tessera-shell-a11y";

/// Ordinary shell-client chrome crates that the `tessera` compositor binary
/// must never link (ADR-0297, ADR-0349).
const ORDINARY_CHROME_CRATES: &[&str] = &[
    "tessera-shell-dial",
    "tessera-shell-dock",
    "tessera-shell-echo",
    "tessera-shell-pivot",
    "tessera-shell-skylight",
    SHELL_A11Y,
];

/// Sibling chrome component crates that must stay decoupled from one another,
/// with the single explicit exception `tessera-shell-dial -> tessera-shell-echo`.
const CHROME_COMPONENT_CRATES: &[&str] = &[
    "tessera-shell-echo",
    "tessera-shell-dial",
    "tessera-shell-dock",
    "tessera-shell-pivot",
    "tessera-shell-skylight",
    SHELL_COMPOSITOR,
];

/// Dependencies forbidden in the pure `tessera-shell` core crate (ADR-0349).
const SHELL_CORE_FORBIDDEN_DEPS: &[&str] = &[
    "tessera-dbus",
    "tessera-launch-services",
    "tessera-assets",
    "tessera-avatar",
    "zeroize",
    "calendrical_calculations",
    "base64",
    "percent-encoding",
];

fn violations(packages: &[Package]) -> BTreeSet<String> {
    let mut errors = BTreeSet::new();
    for package in packages {
        let name = package.name.as_str();
        for dep in &package.dependencies {
            let kind = dep.kind();
            let target = dep.name.as_str();

            if target == APPLICATION && name != APPLICATION_CONSUMER {
                errors.insert(format!("forbidden {kind} dependency: {name} -> {target}"));
            }
            if name == "tessera-i18n" {
                errors.insert(format!(
                    "tessera-i18n must stay dependency-free (ADR-0283): {kind} -> {target}"
                ));
            }
            if target == SHELL_PREVIEW && kind == "normal" {
                errors.insert(format!(
                    "{SHELL_PREVIEW} is dev-only and forbidden as a normal dependency in {name} (ADR-0349)"
                ));
            }
            if kind == "normal" {
                if name == SHELL_CORE
                    && (SHELL_CORE_FORBIDDEN_DEPS.contains(&target)
                        || target.starts_with("tessera-shell-"))
                {
                    errors.insert(format!(
                        "{SHELL_CORE} core must stay pure and component-agnostic (ADR-0349): forbidden dependency -> {target}"
                    ));
                }
                if name == APPLICATION && ORDINARY_CHROME_CRATES.contains(&target) {
                    errors.insert(format!(
                        "{APPLICATION} compositor must not depend on ordinary shell chrome crate {target} (ADR-0297, ADR-0349)"
                    ));
                }
                if name == SHELL_CLIENT && target == SHELL_COMPOSITOR {
                    errors.insert(format!(
                        "{SHELL_CLIENT} must not depend on compositor-only chrome crate {SHELL_COMPOSITOR} (ADR-0297, ADR-0349)"
                    ));
                }
                if CHROME_COMPONENT_CRATES.contains(&name)
                    && CHROME_COMPONENT_CRATES.contains(&target)
                    && !(name == "tessera-shell-dial" && target == "tessera-shell-echo")
                {
                    errors.insert(format!(
                        "chrome component sibling crates must stay isolated (ADR-0349): {name} -> {target}"
                    ));
                }
                if name == SHELL_A11Y && (target == "optics-ui" || target == "optics-gfx") {
                    errors.insert(format!(
                        "{SHELL_A11Y} must stay native-free without Optics (ADR-0349): forbidden dependency -> {target}"
                    ));
                }
                match (name, target) {
                    (APPLICATION, "tessera-dbus") => {
                        errors.insert(
                            "tessera must never depend on tessera-dbus (ADR-0207, ADR-0339)".into(),
                        );
                    }
                    ("tessera-avatar", "libc") => (),
                    ("tessera-avatar" | "tessera-wallpaper", _) if !dep.optional => {
                        errors.insert(format!(
                            "heavyweight dependency in minimal {name}: {target}"
                        ));
                    }
                    (_, "tessera-cast") if !dep.optional => {
                        errors.insert(format!(
                            "optional-only Miracast module must remain optional in {name}: {target}"
                        ));
                    }
                    _ => (),
                }
            }
        }
    }
    errors
}

/// Verify that `tessera-shell` and every chrome component crate carries a local
/// `clippy.toml` enforcing `INV-ARCH-49` (disallowing raw `f32::exp`/`f64::exp`).
/// Clippy reads only the nearest `clippy.toml` without merging parent files.
fn motion_lint_violations(root: &Path) -> BTreeSet<String> {
    let mut errors = BTreeSet::new();
    for crate_name in std::iter::once(SHELL_CORE).chain(CHROME_COMPONENT_CRATES.iter().copied()) {
        let path = root.join("crates").join(crate_name).join("clippy.toml");
        match fs::read_to_string(&path) {
            Ok(content) => {
                for forbidden in ["f32::exp", "f64::exp"] {
                    if !content.contains(forbidden) {
                        errors.insert(format!(
                            "{} must disallow `{forbidden}` (INV-ARCH-49, ADR-0349)",
                            path.display()
                        ));
                    }
                }
            }
            Err(_) => {
                errors.insert(format!(
                    "missing {} enforcing INV-ARCH-49 motion lint for {crate_name} (ADR-0349)",
                    path.display()
                ));
            }
        }
    }
    errors
}

pub fn run() -> Result<()> {
    let packages = workspace::packages()?;
    let mut errors = violations(&packages);
    errors.extend(motion_lint_violations(&workspace::root()));
    if !errors.is_empty() {
        bail!("{}", errors.into_iter().collect::<Vec<_>>().join("\n"));
    }
    println!(
        "Crate dependency boundaries: OK ({} packages)",
        packages.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Dependency;

    fn package(name: &str, edges: &[(&str, Option<&str>, bool)]) -> Package {
        Package {
            name: name.to_owned(),
            manifest_path: "Cargo.toml".into(),
            dependencies: edges
                .iter()
                .map(|(dep, kind, optional)| Dependency {
                    name: (*dep).to_owned(),
                    kind: kind.map(str::to_owned),
                    optional: *optional,
                })
                .collect(),
        }
    }

    #[test]
    fn compositor_must_never_depend_on_dbus() {
        let packages = [package("tessera", &[("tessera-dbus", None, false)])];
        assert_eq!(
            violations(&packages),
            ["tessera must never depend on tessera-dbus (ADR-0207, ADR-0339)"]
                .map(String::from)
                .into()
        );
    }

    #[test]
    fn i18n_must_remain_dependency_free() {
        let packages = [package("tessera-i18n", &[("serde", None, false)])];
        assert_eq!(violations(&packages).len(), 1);
    }

    #[test]
    fn minimal_consumers_cannot_silently_acquire_rendering() {
        let mut packages = [package("tessera-avatar", &[("log", None, false)])];
        assert_eq!(violations(&packages).len(), 1);
        packages[0].dependencies[0].optional = true;
        assert!(violations(&packages).is_empty());
    }

    #[test]
    fn miracast_dependency_must_remain_optional() {
        let mut packages = [package("tessera", &[("tessera-cast", None, false)])];
        assert_eq!(violations(&packages).len(), 1);
        packages[0].dependencies[0].optional = true;
        assert!(violations(&packages).is_empty());
    }

    #[test]
    fn only_the_external_suite_may_depend_on_the_application() {
        let packages = [
            package("shell", &[(APPLICATION, None, false)]),
            package(APPLICATION_CONSUMER, &[(APPLICATION, None, false)]),
        ];
        assert_eq!(
            violations(&packages),
            ["forbidden normal dependency: shell -> tessera".into()].into()
        );
    }

    #[test]
    fn shell_preview_is_dev_only() {
        let bad = [package(
            "tessera-shell-dial",
            &[(SHELL_PREVIEW, None, false)],
        )];
        assert_eq!(violations(&bad).len(), 1);

        let ok = [package(
            "tessera-shell-dial",
            &[(SHELL_PREVIEW, Some("dev"), false)],
        )];
        assert!(violations(&ok).is_empty());
    }

    #[test]
    fn shell_core_forbids_domain_and_component_crates() {
        let bad = [package(
            SHELL_CORE,
            &[
                ("tessera-dbus", None, false),
                ("tessera-shell-dock", None, false),
            ],
        )];
        assert_eq!(violations(&bad).len(), 2);
    }

    #[test]
    fn compositor_and_shell_client_chrome_boundaries_are_enforced() {
        let bad = [
            package(APPLICATION, &[("tessera-shell-dial", None, false)]),
            package(SHELL_CLIENT, &[(SHELL_COMPOSITOR, None, false)]),
            package(SHELL_A11Y, &[("optics-ui", None, false)]),
        ];
        assert_eq!(violations(&bad).len(), 3);
    }

    #[test]
    fn chrome_sibling_isolation_allows_only_dial_to_echo() {
        let ok = [package(
            "tessera-shell-dial",
            &[("tessera-shell-echo", None, false)],
        )];
        assert!(violations(&ok).is_empty());

        let bad = [
            package(
                "tessera-shell-dock",
                &[("tessera-shell-pivot", None, false)],
            ),
            package(
                "tessera-shell-skylight",
                &[("tessera-shell-compositor", None, false)],
            ),
        ];
        assert_eq!(violations(&bad).len(), 2);
    }
}
