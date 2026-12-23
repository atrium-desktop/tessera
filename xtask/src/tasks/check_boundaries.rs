//! Validate every declared dependency against explicit capability boundaries
//! (ADR-0159).
//!
//! Edges come from `cargo metadata`, so renamed, platform-specific, build, and
//! dev dependencies are all seen exactly as Cargo resolves them.

mod colors;
use crate::error::{Context, Result, bail};
use crate::workspace::{self, Package};
use std::collections::{BTreeMap, BTreeSet};

/// Allowed dependencies per package, keyed by edge kind (`normal`/`build`/`dev`).
type Policy = BTreeMap<String, BTreeMap<String, BTreeSet<String>>>;

/// The compositor package is an application, not a library. Only the root
/// external test suite may depend on it, to exercise the production binaries.
const APPLICATION: &str = "tessera";
const APPLICATION_CONSUMER: &str = "tessera-tests";

fn violations(packages: &[Package], policy: &Policy) -> BTreeSet<String> {
    let mut errors = BTreeSet::new();
    let mut unused = policy.clone();
    for package in packages {
        let name = package.name.as_str();
        let Some(rules) = policy.get(name) else {
            errors.insert(format!("unclassified package: {name}"));
            continue;
        };
        let mut stale = unused.remove(name).unwrap();
        for dependency in &package.dependencies {
            let kind = dependency.kind();
            let target = dependency.name.as_str();
            // Several platform-specific declarations can share a single rule.
            if let Some(edges) = stale.get_mut(kind) {
                edges.remove(target);
            }
            if (target == APPLICATION && name != APPLICATION_CONSUMER)
                || !rules.get(kind).is_some_and(|set| set.contains(target))
            {
                errors.insert(format!("forbidden {kind} dependency: {name} -> {target}"));
            }
            if kind == "normal" {
                match (name, target) {
                    (APPLICATION, "tessera-dbus") => {
                        errors.insert(
                            "tessera must never depend on tessera-dbus (ADR-0207, ADR-0339)".into(),
                        );
                    }
                    ("tessera-avatar", "libc") => (),
                    ("tessera-avatar" | "tessera-wallpaper", _) if !dependency.optional => {
                        errors.insert(format!(
                            "heavyweight dependency in minimal {name}: {target}"
                        ));
                    }
                    (_, "tessera-cast") if !dependency.optional => {
                        errors.insert(format!(
                            "optional-only Miracast module must remain optional in {name}: {target}"
                        ));
                    }
                    _ => (),
                }
            }
        }
        for (kind, targets) in stale {
            if !matches!(kind.as_str(), "normal" | "build" | "dev") {
                errors.insert(format!("unknown dependency kind: {name}.{kind}"));
            }
            for target in targets {
                errors.insert(format!("unused {kind} permission: {name} -> {target}"));
            }
        }
    }
    for name in unused.keys() {
        errors.insert(format!("non-member in dependency policy: {name}"));
    }
    errors
}

pub fn run() -> Result<()> {
    colors::check()?;
    let policy_path = workspace::xtask_path("dependency-policy.toml");
    let policy: Policy = toml::from_str(
        &std::fs::read_to_string(&policy_path)
            .with_context(|| format!("reading {}", policy_path.display()))?,
    )?;
    let packages = workspace::packages()?;
    let errors = violations(&packages, &policy);
    if !errors.is_empty() {
        bail!("{}", errors.into_iter().collect::<Vec<_>>().join("\n"));
    }
    println!(
        "Crate dependency boundaries: OK ({} packages, normal/build/dev/target edges)",
        packages.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Dependency;

    #[test]
    fn compositor_must_never_depend_on_dbus() {
        let policy = toml::from_str("[tessera]\nnormal = ['tessera-dbus']").unwrap();
        let packages = [package("tessera", &[("tessera-dbus", None)])];
        assert_eq!(
            violations(&packages, &policy),
            ["tessera must never depend on tessera-dbus (ADR-0207, ADR-0339)"]
                .map(String::from)
                .into()
        );
    }

    fn package(name: &str, edges: &[(&str, Option<&str>)]) -> Package {
        Package {
            name: name.to_owned(),
            manifest_path: "Cargo.toml".into(),
            targets: Vec::new(),
            dependencies: edges
                .iter()
                .map(|(dep, kind)| Dependency {
                    name: (*dep).to_owned(),
                    kind: kind.map(str::to_owned),
                    optional: false,
                })
                .collect(),
        }
    }

    #[test]
    fn exact_permissions_allow_repeated_targets_and_reject_all_drift() {
        let mut policy: Policy =
            toml::from_str("[shell]\nnormal = ['types']\nbuild = []\ndev = ['test-support']")
                .unwrap();
        let valid = package(
            "shell",
            &[
                ("types", None),
                ("types", None),
                ("test-support", Some("dev")),
            ],
        );
        assert!(violations(&[valid], &policy).is_empty());
        policy.insert("removed".into(), BTreeMap::new());
        policy
            .get_mut("shell")
            .unwrap()
            .insert("typo".into(), BTreeSet::new());
        let drift = package("shell", &[("types", Some("build")), ("test-support", None)]);
        assert_eq!(
            violations(&[drift, package("unknown", &[])], &policy),
            [
                "forbidden build dependency: shell -> types",
                "forbidden normal dependency: shell -> test-support",
                "unused normal permission: shell -> types",
                "unused dev permission: shell -> test-support",
                "unknown dependency kind: shell.typo",
                "non-member in dependency policy: removed",
                "unclassified package: unknown",
            ]
            .map(String::from)
            .into()
        );
    }

    #[test]
    fn minimal_consumers_cannot_silently_acquire_rendering() {
        let policy = toml::from_str("[tessera-avatar]\nnormal = ['log']").unwrap();
        let mut packages = [package("tessera-avatar", &[("log", None)])];
        assert_eq!(violations(&packages, &policy).len(), 1);
        packages[0].dependencies[0].optional = true;
        assert!(violations(&packages, &policy).is_empty());
    }

    #[test]
    fn miracast_dependency_must_remain_optional() {
        let policy = toml::from_str("[tessera]\nnormal = ['tessera-cast']").unwrap();
        let mut packages = [package("tessera", &[("tessera-cast", None)])];
        assert_eq!(
            violations(&packages, &policy),
            ["optional-only Miracast module must remain optional in tessera: tessera-cast"]
                .map(String::from)
                .into()
        );
        packages[0].dependencies[0].optional = true;
        assert!(violations(&packages, &policy).is_empty());
    }

    #[test]
    fn only_the_external_suite_may_depend_on_the_application() {
        let policy =
            toml::from_str("[shell]\nnormal = ['tessera']\n[tessera-tests]\nnormal = ['tessera']")
                .unwrap();
        let packages =
            ["shell", APPLICATION_CONSUMER].map(|name| package(name, &[(APPLICATION, None)]));
        assert_eq!(
            violations(&packages, &policy),
            ["forbidden normal dependency: shell -> tessera".into()].into()
        );
    }
}
