//! Enforce hard architectural dependency boundaries over `cargo metadata`.

use crate::error::{Result, bail};
use crate::workspace::{self, Package};
use std::collections::BTreeSet;

/// The compositor package is an application, not a library. Only the root
/// external test suite may depend on it, to exercise the production binaries.
const APPLICATION: &str = "tessera";
const APPLICATION_CONSUMER: &str = "tessera-tests";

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
            if kind == "normal" {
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

pub fn run() -> Result<()> {
    let packages = workspace::packages()?;
    let errors = violations(&packages);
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
}
