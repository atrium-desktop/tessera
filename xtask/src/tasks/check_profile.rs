//! Build-profile contract gate (ADR-0279).
//!
//! A Cargo custom profile inherits *every* key of its parent, and the merge is
//! silent: a child that requests debuginfo but inherits `strip = "symbols"`
//! still builds, still runs, and ships without a symbol table. Nothing warns.
//! The defect stays invisible until the moment the evidence is needed — a
//! panic backtrace, a `perf` sample, a flame graph — and then it looks like a
//! broken profiler instead of a broken profile.
//!
//! Cargo exposes no stable interface for effective profile settings, so the
//! gate reads the root manifest and mirrors the documented merge rules rather
//! than asking the build system. Profile tables are workspace-root data:
//! member manifests cannot declare them, so one parse covers the workspace.
//!
//! This gate makes the contract executable and fails closed on:
//!
//! 1. **Debuginfo contradiction** — a profile, a per-package override, or the
//!    build-script override enables debuginfo while its effective `strip`
//!    removes it.
//! 2. **Shipping shape** — `release` produces the artifact that ships, so it
//!    requests no debuginfo and strips its symbol table.
//! 3. **Diagnostic shape** — every profile in `DIAGNOSTIC` is the daily
//!    "judge it by eye, read its backtrace" profile: it inherits `release`,
//!    keeps optimized codegen, disables LTO, keeps more than one codegen unit,
//!    retains symbolication, and declares `debug` and `strip` locally so an
//!    inherited default cannot quietly reverse the intent.
//! 4. **Inheritance integrity** — custom profiles declare `inherits`, built-in
//!    profiles do not, every parent resolves, and the chain is acyclic.

use crate::error::{Context, Result, bail};
use crate::workspace;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use toml::{Table, Value};

/// The profile whose artifacts are installed.
const SHIPPING: &str = "release";

/// Profiles used to judge runtime behaviour and to read backtraces or profiles.
const DIAGNOSTIC: [&str; 1] = ["release-fast"];

/// How much debuginfo a profile requests.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DebugInfo {
    None,
    LineTables,
    Limited,
    Full,
}

impl DebugInfo {
    fn enabled(self) -> bool {
        self != Self::None
    }

    fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::LineTables => "line-tables-only",
            Self::Limited => "limited",
            Self::Full => "full",
        }
    }
}

/// What the linker removes after code generation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Strip {
    None,
    DebugInfo,
    Symbols,
}

impl Strip {
    fn removes_debuginfo(self) -> bool {
        self != Self::None
    }

    fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::DebugInfo => "debuginfo",
            Self::Symbols => "symbols",
        }
    }
}

/// Whether ThinLTO or fat LTO runs at link time.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Lto {
    Off,
    Thin,
    Fat,
}

/// The effective shape of one profile after its inheritance chain applies.
#[derive(Clone, Copy, Debug)]
struct Shape {
    debug: DebugInfo,
    strip: Strip,
    lto: Lto,
    codegen_units: u32,
    opt_level: u8,
}

/// Cargo's defaults for the built-in profiles, before any manifest override.
fn builtin(name: &str) -> Option<Shape> {
    Some(match name {
        "dev" | "test" => Shape {
            debug: DebugInfo::Full,
            strip: Strip::None,
            lto: Lto::Off,
            codegen_units: 256,
            opt_level: 0,
        },
        "release" | "bench" => Shape {
            debug: DebugInfo::None,
            strip: Strip::None,
            lto: Lto::Off,
            codegen_units: 16,
            opt_level: 3,
        },
        _ => return None,
    })
}

fn debug_info(value: &Value, at: &str) -> Result<DebugInfo> {
    match value {
        Value::Boolean(true) => Ok(DebugInfo::Full),
        Value::Boolean(false) => Ok(DebugInfo::None),
        Value::Integer(0) => Ok(DebugInfo::None),
        Value::Integer(1) => Ok(DebugInfo::Limited),
        Value::Integer(2) => Ok(DebugInfo::Full),
        Value::String(text) => match text.as_str() {
            "none" => Ok(DebugInfo::None),
            // Cargo documents both; the gate reads either as line information.
            "line-tables-only" | "line-directives-only" => Ok(DebugInfo::LineTables),
            "limited" => Ok(DebugInfo::Limited),
            "full" => Ok(DebugInfo::Full),
            other => bail!("{at}: unrecognized `debug` value `{other}`"),
        },
        other => bail!("{at}: `debug` must be a boolean, 0/1/2, or a string (got {other})"),
    }
}

fn strip(value: &Value, at: &str) -> Result<Strip> {
    match value {
        Value::Boolean(true) => Ok(Strip::Symbols),
        Value::Boolean(false) => Ok(Strip::None),
        Value::String(text) => match text.as_str() {
            "none" => Ok(Strip::None),
            "debuginfo" => Ok(Strip::DebugInfo),
            "symbols" => Ok(Strip::Symbols),
            other => bail!("{at}: unrecognized `strip` value `{other}`"),
        },
        other => bail!("{at}: `strip` must be a boolean or a string (got {other})"),
    }
}

fn lto(value: &Value, at: &str) -> Result<Lto> {
    match value {
        Value::Boolean(true) => Ok(Lto::Fat),
        Value::Boolean(false) => Ok(Lto::Off),
        Value::String(text) => match text.as_str() {
            "off" => Ok(Lto::Off),
            "thin" => Ok(Lto::Thin),
            "fat" => Ok(Lto::Fat),
            other => bail!("{at}: unrecognized `lto` value `{other}`"),
        },
        other => bail!("{at}: `lto` must be a boolean or a string (got {other})"),
    }
}

fn codegen_units(value: &Value, at: &str) -> Result<u32> {
    let Some(count) = value.as_integer() else {
        bail!("{at}: `codegen-units` must be an integer (got {value})");
    };
    u32::try_from(count)
        .ok()
        .filter(|count| *count >= 1)
        .with_context(|| format!("{at}: `codegen-units` must be at least 1 (got {count})"))
}

fn opt_level(value: &Value, at: &str) -> Result<u8> {
    match value {
        Value::Integer(level) => u8::try_from(*level)
            .ok()
            .filter(|level| *level <= 3)
            .with_context(|| format!("{at}: `opt-level` must be 0, 1, 2, or 3 (got {level})")),
        Value::String(text) => match text.as_str() {
            "0" => Ok(0),
            "1" => Ok(1),
            "2" => Ok(2),
            "3" => Ok(3),
            // Size-optimized codegen is not a frame-budget configuration.
            "s" | "z" => Ok(1),
            other => bail!("{at}: unrecognized `opt-level` value `{other}`"),
        },
        other => bail!("{at}: `opt-level` must be an integer or a string (got {other})"),
    }
}

/// Overlay one table's recognised profile keys onto `shape`.
fn apply(shape: &mut Shape, table: &Table, at: &str) -> Result<()> {
    if let Some(value) = table.get("debug") {
        shape.debug = debug_info(value, at)?;
    }
    if let Some(value) = table.get("strip") {
        shape.strip = strip(value, at)?;
    }
    if let Some(value) = table.get("lto") {
        shape.lto = lto(value, at)?;
    }
    if let Some(value) = table.get("codegen-units") {
        shape.codegen_units = codegen_units(value, at)?;
    }
    if let Some(value) = table.get("opt-level") {
        shape.opt_level = opt_level(value, at)?;
    }
    Ok(())
}

/// Resolve a profile's effective shape through its `inherits` chain.
fn resolve(
    name: &str,
    profiles: &Table,
    cache: &mut BTreeMap<String, Shape>,
    stack: &mut Vec<String>,
) -> Result<Shape> {
    if let Some(shape) = cache.get(name) {
        return Ok(*shape);
    }
    if stack.iter().any(|seen| seen == name) {
        let mut chain = stack.join(" -> ");
        chain.push_str(" -> ");
        chain.push_str(name);
        bail!("profile inheritance cycle: {chain}");
    }

    let Some(entry) = profiles.get(name) else {
        return builtin(name).with_context(|| {
            format!("profile `{name}` is not built in and is not declared in Cargo.toml")
        });
    };
    let table = entry
        .as_table()
        .with_context(|| format!("profile `{name}` must be a table"))?;
    if builtin(name).is_some() && table.contains_key("inherits") {
        bail!("built-in profile `{name}` cannot declare `inherits`");
    }
    let mut shape = match table.get("inherits") {
        Some(Value::String(parent)) => {
            stack.push(name.to_owned());
            let resolved = resolve(parent, profiles, cache, stack)?;
            stack.pop();
            resolved
        }
        Some(other) => bail!("profile `{name}`: `inherits` must be a string (got {other})"),
        None => builtin(name)
            .with_context(|| format!("custom profile `{name}` must declare `inherits`"))?,
    };
    apply(&mut shape, table, &format!("[profile.{name}]"))?;
    cache.insert(name.to_owned(), shape);
    Ok(shape)
}

/// One violation when a profile requests debuginfo and then removes it.
fn contradiction(profile: &str, scope: &str, shape: Shape) -> Option<String> {
    (shape.debug.enabled() && shape.strip.removes_debuginfo()).then(|| {
        format!(
            "profile `{profile}`{scope} enables debuginfo (debug = `{}`) but its effective \
             strip = `{}` removes it; declare `strip = \"none\"` here instead of inheriting \
             a stripping setting",
            shape.debug.name(),
            shape.strip.name()
        )
    })
}

/// Validate every profile in a root manifest.
fn check(text: &str) -> Result<Vec<String>> {
    let manifest: Value = toml::from_str(text).context("parsing Cargo.toml")?;
    let profiles = manifest
        .get("profile")
        .and_then(Value::as_table)
        .cloned()
        .unwrap_or_default();

    let mut cache = BTreeMap::new();
    let mut stack = Vec::new();
    let mut violations = Vec::new();

    let names: BTreeSet<&str> = profiles.keys().map(String::as_str).collect();
    for name in &names {
        resolve(name, &profiles, &mut cache, &mut stack)?;
    }
    resolve(SHIPPING, &profiles, &mut cache, &mut stack)?;
    for name in DIAGNOSTIC {
        if profiles.contains_key(name) {
            resolve(name, &profiles, &mut cache, &mut stack)?;
        }
    }

    // Rule 1: no profile or package override may disable its own evidence.
    for name in &names {
        let shape = cache[*name];
        violations.extend(contradiction(name, "", shape));
        if let Some(overrides) = profiles[*name].as_table().and_then(package_overrides) {
            for (package, entry) in overrides {
                let at = format!("[profile.{name}.package.{package}]");
                let table = entry
                    .as_table()
                    .with_context(|| format!("profile override `{at}` must be a table"))?;
                let mut overlay = shape;
                apply(&mut overlay, table, &at)?;
                let scope = format!(" package override `{package}`");
                violations.extend(contradiction(name, &scope, overlay));
                if *name == SHIPPING && overlay.debug.enabled() {
                    violations.push(format!(
                        "profile `{name}` package override `{package}` enables debuginfo in the \
                         artifact users install; shipping packages stay stripped"
                    ));
                }
            }
        }
        if let Some(overrides) = profiles[*name].as_table().and_then(build_override) {
            let at = format!("[profile.{name}.build-override]");
            let mut overlay = shape;
            apply(&mut overlay, overrides, &at)?;
            violations.extend(contradiction(name, " build override", overlay));
        }
    }

    // Rule 2: the shipping profile is the one artifact users install.
    let shipping = cache[SHIPPING];
    if shipping.debug.enabled() {
        violations.push(format!(
            "profile `{SHIPPING}` enables debuginfo (debug = `{}`); the installed artifact \
             must not carry it",
            shipping.debug.name()
        ));
    }
    if !shipping.strip.removes_debuginfo() {
        violations.push(format!(
            "profile `{SHIPPING}` does not strip its symbol table (strip = `{}`); production \
             binaries ship stripped",
            shipping.strip.name()
        ));
    }

    // Rule 3: the diagnostic profile is the one agent and developer read.
    for name in DIAGNOSTIC {
        let Some(entry) = profiles.get(name) else {
            violations.push(format!(
                "diagnostic profile `{name}` is missing; the run scripts and documentation \
                 default to it"
            ));
            continue;
        };
        let table = entry
            .as_table()
            .with_context(|| format!("profile `{name}` must be a table"))?;
        let shape = cache[name];
        if table.get("inherits").and_then(Value::as_str) != Some(SHIPPING) {
            violations.push(format!(
                "diagnostic profile `{name}` must inherit `{SHIPPING}` so its codegen matches \
                 the shipping profile"
            ));
        }
        for key in ["debug", "strip"] {
            if !table.contains_key(key) {
                violations.push(format!(
                    "profile `{name}` must declare `{key}` locally: an inherited default would \
                     silently reverse it"
                ));
            }
        }
        if !shape.debug.enabled() {
            violations.push(format!(
                "profile `{name}` disables debuginfo; backtraces and profiles from it cannot \
                 resolve"
            ));
        }
        if shape.strip.removes_debuginfo() {
            violations.push(format!(
                "profile `{name}` strips its symbol table (strip = `{}`); it is the profile \
                 used to read evidence",
                shape.strip.name()
            ));
        }
        if shape.lto != Lto::Off {
            violations.push(format!(
                "profile `{name}` enables LTO; relinks must stay short for day-to-day iteration"
            ));
        }
        if shape.codegen_units <= 1 {
            violations.push(format!(
                "profile `{name}` uses {} codegen unit(s); parallel codegen keeps relinks short",
                shape.codegen_units
            ));
        }
        if shape.opt_level < 2 {
            violations.push(format!(
                "profile `{name}` builds at opt-level {}; it cannot hold a frame budget below 2",
                shape.opt_level
            ));
        }
    }

    Ok(violations)
}

fn package_overrides(table: &Table) -> Option<&Table> {
    table.get("package").and_then(Value::as_table)
}

fn build_override(table: &Table) -> Option<&Table> {
    table.get("build-override").and_then(Value::as_table)
}

pub fn run() -> Result<()> {
    let path = workspace::root().join("Cargo.toml");
    let text = fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let violations = check(&text)?;
    if !violations.is_empty() {
        for violation in &violations {
            eprintln!("Build profile violation: {violation}");
        }
        bail!("{} build-profile violation(s)", violations.len());
    }
    println!(
        "Build profiles: OK (debuginfo survives the effective strip, `{SHIPPING}` ships \
         stripped, diagnostic profiles keep symbolication)"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A manifest that satisfies every rule; tests mutate one aspect of it.
    fn minimal() -> &'static str {
        "[profile.release]\n\
         strip = \"symbols\"\n\
         \n\
         [profile.release-fast]\n\
         inherits = \"release\"\n\
         debug = \"line-tables-only\"\n\
         strip = \"none\"\n\
         lto = false\n\
         codegen-units = 16\n"
    }

    #[test]
    fn workspace_manifest_honours_the_contract() {
        let text = fs::read_to_string(workspace::root().join("Cargo.toml")).unwrap();
        let violations = check(&text).unwrap();
        assert!(violations.is_empty(), "{violations:#?}");
    }

    #[test]
    fn minimal_manifest_passes() {
        assert_eq!(check(minimal()).unwrap(), Vec::<String>::new());
    }

    #[test]
    fn inherited_strip_cannot_discard_debuginfo() {
        let manifest = format!(
            "{}\n[profile.staging]\ninherits = \"release\"\ndebug = \"line-tables-only\"\n",
            minimal()
        );
        let violations = check(&manifest).unwrap();
        assert!(
            violations
                .iter()
                .any(|line| line.contains("staging") && line.contains("strip = `symbols`")),
            "{violations:#?}"
        );
    }

    #[test]
    fn explicit_strip_none_keeps_debuginfo() {
        let manifest = format!(
            "{}\n[profile.staging]\ninherits = \"release\"\n\
             debug = \"line-tables-only\"\nstrip = \"none\"\n",
            minimal()
        );
        let violations = check(&manifest).unwrap();
        assert!(violations.is_empty(), "{violations:#?}");
    }

    #[test]
    fn package_override_cannot_ship_debuginfo() {
        let violations = check(
            "[profile.release]\n\
             strip = \"symbols\"\n\
             \n\
             [profile.release.package.tessera]\n\
             debug = \"full\"\n\
             strip = \"none\"\n\
             \n\
             [profile.release-fast]\n\
             inherits = \"release\"\n\
             debug = \"line-tables-only\"\n\
             strip = \"none\"\n\
             lto = false\n\
             codegen-units = 16\n",
        )
        .unwrap();
        assert!(
            violations
                .iter()
                .any(|line| line.contains("package override `tessera`")),
            "{violations:#?}"
        );
    }

    #[test]
    fn build_override_cannot_discard_debuginfo() {
        let manifest = format!(
            "{}\n[profile.release-fast.build-override]\n\
             debug = \"full\"\nstrip = \"debuginfo\"\n",
            minimal()
        );
        let violations = check(&manifest).unwrap();
        assert!(
            violations
                .iter()
                .any(|line| line.contains("build override")),
            "{violations:#?}"
        );
    }

    #[test]
    fn shipping_profile_must_strip() {
        let violations = check(
            "[profile.release]\n\
             strip = \"none\"\n\
             \n\
             [profile.release-fast]\n\
             inherits = \"release\"\n\
             debug = \"line-tables-only\"\n\
             strip = \"none\"\n\
             lto = false\n\
             codegen-units = 16\n",
        )
        .unwrap();
        assert!(
            violations
                .iter()
                .any(|line| line.contains("release") && line.contains("ship stripped")),
            "{violations:#?}"
        );
    }

    #[test]
    fn diagnostic_profile_must_declare_its_strip_locally() {
        let violations = check(
            "[profile.release]\n\
             strip = \"symbols\"\n\
             \n\
             [profile.release-fast]\n\
             inherits = \"release\"\n\
             debug = \"line-tables-only\"\n",
        )
        .unwrap();
        assert!(
            violations
                .iter()
                .any(|line| line.contains("must declare `strip` locally")),
            "{violations:#?}"
        );
    }

    #[test]
    fn diagnostic_profile_must_stay_fast_and_symbolicated() {
        let violations = check(
            "[profile.release]\n\
             strip = \"symbols\"\n\
             \n\
             [profile.release-fast]\n\
             inherits = \"release\"\n\
             debug = \"line-tables-only\"\n\
             strip = \"none\"\n\
             lto = \"thin\"\n\
             codegen-units = 1\n\
             opt-level = 1\n",
        )
        .unwrap();
        let text = violations.join("\n");
        for needle in ["enables LTO", "codegen unit(s)", "opt-level 1"] {
            assert!(text.contains(needle), "missing `{needle}` in:\n{text}");
        }
    }

    #[test]
    fn diagnostic_profile_must_inherit_release() {
        let violations = check(
            "[profile.release]\n\
             strip = \"symbols\"\n\
             \n\
             [profile.dev]\n\
             opt-level = 1\n\
             \n\
             [profile.release-fast]\n\
             inherits = \"dev\"\n\
             debug = \"line-tables-only\"\n\
             strip = \"none\"\n\
             lto = false\n\
             codegen-units = 16\n",
        )
        .unwrap();
        assert!(
            violations
                .iter()
                .any(|line| line.contains("must inherit `release`")),
            "{violations:#?}"
        );
    }

    #[test]
    fn inheritance_must_be_acyclic_and_resolvable() {
        assert!(check("[profile.a]\ninherits = \"b\"\n[profile.b]\ninherits = \"a\"\n").is_err());
        assert!(check("[profile.a]\ninherits = \"nowhere\"\n").is_err());
        assert!(check("[profile.a]\ndebug = \"full\"\n").is_err());
        assert!(check("[profile.dev]\ninherits = \"release\"\n").is_err());
    }

    #[test]
    fn unknown_values_fail_closed() {
        for (from, to) in [
            ("strip = \"none\"", "strip = \"everything\""),
            ("lto = false", "lto = \"max\""),
            ("codegen-units = 16", "codegen-units = 0"),
        ] {
            let manifest = minimal().replace(from, to);
            assert!(check(&manifest).is_err(), "`{to}` was accepted");
        }
    }
}
