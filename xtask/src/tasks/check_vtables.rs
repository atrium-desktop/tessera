//! Enforce `[INV-ARCH-50] Metadata-Derived Vtable Admission` (ADR-0193).
//!
//! libwayland indexes a request vtable by opcode, so the number of slots an
//! `*_interface_impl` struct carries must cover every request the interface can
//! dispatch at the version this server advertises. ADR-0006 enforced that with
//! a hand-typed count per struct; those counts are the very defect class the
//! ADR documents, since a count transcribed from the struct cannot detect that
//! the struct is wrong for the bound version.
//!
//! The admission mechanism now lives in `crates/tessera-wayland/src/ffi.rs`:
//! `declare_vtables!` binds every impl struct to its interface and
//! `checked_resource_create` derives the required slots from libwayland's own
//! metadata at bind time. This gate keeps that mechanism airtight by failing
//! closed when either half is bypassed:
//!
//! 1. Every `*_interface_impl` struct must be declared in `declare_vtables!`
//!    (and every declaration must name a real struct) — no vtable may escape
//!    the admission audit.
//! 2. No file but `ffi.rs` may call the raw `wl_resource_create`; every resource
//!    must be created through `checked_resource_create`, or the admission
//!    check is skipped for that object.

use crate::error::{Context, Result, bail};
use crate::workspace;
use std::collections::BTreeSet;
use std::fs;

/// Struct names of the form `pub struct x_interface_impl`.
fn impl_structs(source: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for line in source.lines() {
        let line = line.trim_start();
        let Some(rest) = line.strip_prefix("pub struct ") else {
            continue;
        };
        let name: String = rest
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        if name.ends_with("_interface_impl") {
            found.insert(name);
        }
    }
    found
}

/// `interface => impl` pairs declared inside `declare_vtables! { … }`.
fn declared_vtables(source: &str) -> Result<BTreeSet<String>> {
    let start = source
        .find("declare_vtables! {")
        .context("declare_vtables! block not found in ffi.rs")?;
    let body = &source[start..];
    let end = body
        .find("\n}")
        .context("unterminated declare_vtables! block")?;
    let mut impls = BTreeSet::new();
    for line in body[..end].lines() {
        let Some((_, impl_name)) = line.split_once("=>") else {
            continue;
        };
        let impl_name = impl_name.trim().trim_end_matches(',').trim();
        if !impl_name.is_empty() {
            impls.insert(impl_name.to_owned());
        }
    }
    Ok(impls)
}

#[derive(Default, Debug, PartialEq, Eq)]
struct SourceViolations {
    raw_resource: Vec<usize>,
    raw_global: Vec<usize>,
    direct_checked_resource: Vec<usize>,
    version_clamp: Vec<usize>,
}

fn scan_server_source(source: &str, is_test_file: bool) -> SourceViolations {
    let mut violations = SourceViolations::default();
    let mut in_bound_create = false;
    for (index, line) in source.lines().enumerate() {
        let line_no = index + 1;
        let trimmed = line.trim_start();
        if trimmed.starts_with("//") {
            continue;
        }
        if line.contains("wl_resource_create(") {
            violations.raw_resource.push(line_no);
        }
        if line.contains("wl_global_create(") {
            violations.raw_global.push(line_no);
        }
        if !is_test_file {
            if line.contains("checked_resource_create(") {
                violations.direct_checked_resource.push(line_no);
            }
            if line.contains("checked_bound_resource_create(") {
                in_bound_create = true;
            }
            if line.contains("version.min(")
                || (line.contains("wl_resource_get_version(") && line.contains(").min("))
                || (in_bound_create && line.contains(".min("))
            {
                violations.version_clamp.push(line_no);
            }
            if in_bound_create && line.contains(';') {
                in_bound_create = false;
            }
        }
    }
    violations
}

pub fn run() -> Result<()> {
    let src = workspace::root().join("crates/tessera-wayland/src");
    let ffi_path = src.join("ffi.rs");
    let ffi = fs::read_to_string(&ffi_path)?;

    let declared = declared_vtables(&ffi)?;
    let structs = impl_structs(&ffi);

    let undeclared: Vec<_> = structs.difference(&declared).cloned().collect();
    let phantom: Vec<_> = declared.difference(&structs).cloned().collect();
    if !undeclared.is_empty() || !phantom.is_empty() {
        for name in &undeclared {
            eprintln!("INV-ARCH-50 violation: `{name}` is not declared in declare_vtables!");
        }
        for name in &phantom {
            eprintln!(
                "INV-ARCH-50 violation: declare_vtables! names `{name}`, which is not a struct"
            );
        }
        bail!(
            "{} undeclared, {} phantom vtable(s); every impl struct must be admitted",
            undeclared.len(),
            phantom.len()
        );
    }

    let mut resource_bypasses = Vec::new();
    let mut global_bypasses = Vec::new();
    let mut direct_checked = Vec::new();
    let mut version_clamps = Vec::new();
    for file in workspace::rust_files(&src)? {
        if file == ffi_path {
            continue;
        }
        let is_test_file = file
            .components()
            .any(|c| c.as_os_str() == "tests" || c.as_os_str() == "tests.rs");
        let display = workspace::display(&file);
        let found = scan_server_source(&fs::read_to_string(&file)?, is_test_file);
        for line in found.raw_resource {
            resource_bypasses.push(format!("{display}:{line}"));
        }
        for line in found.raw_global {
            global_bypasses.push(format!("{display}:{line}"));
        }
        for line in found.direct_checked_resource {
            direct_checked.push(format!("{display}:{line}"));
        }
        for line in found.version_clamp {
            version_clamps.push(format!("{display}:{line}"));
        }
    }
    if !resource_bypasses.is_empty()
        || !global_bypasses.is_empty()
        || !direct_checked.is_empty()
        || !version_clamps.is_empty()
    {
        for bypass in &resource_bypasses {
            eprintln!(
                "INV-ARCH-50 violation: raw resource creation bypasses vtable admission: {bypass}"
            );
        }
        for bypass in &global_bypasses {
            eprintln!(
                "INV-ARCH-50 violation: raw global creation bypasses version/vtable admission: {bypass}"
            );
        }
        for bypass in &direct_checked {
            eprintln!(
                "INV-ARCH-50 violation: use role-specific checked_{{bound,child,fixed_v1}}_resource_create: {bypass}"
            );
        }
        for clamp in &version_clamps {
            eprintln!(
                "INV-ARCH-50 violation: server-side version clamping breaks Wayland version parity: {clamp}"
            );
        }
        bail!(
            "{} raw wl_resource_create, {} raw wl_global_create, {} direct checked_resource_create, {} version clamp(s)",
            resource_bypasses.len(),
            global_bypasses.len(),
            direct_checked.len(),
            version_clamps.len()
        );
    }

    println!(
        "Vtable admission: OK ({} impl structs declared, role-typed global/resource creation, no version clamps)",
        declared.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_impl_structs_and_declarations() {
        let source = "\
pub struct wl_compositor_interface_impl {
    pub create_surface: fn(),
}
declare_vtables! {
    wl_compositor_interface => wl_compositor_interface_impl,
}
";
        assert!(impl_structs(source).contains("wl_compositor_interface_impl"));
        let declared = declared_vtables(source).unwrap();
        assert!(declared.contains("wl_compositor_interface_impl"));
    }

    #[test]
    fn flags_raw_creation_direct_checked_and_version_clamps() {
        let bad = "\
let g = ffi::wl_global_create(d, &i, 2, data, bind);
let r = ffi::wl_resource_create(c, &i, 1, id);
let k = ffi::checked_resource_create(c, &i, 1, id);
let b = ffi::checked_bound_resource_create(
    c,
    &i,
    ver.min(1),
    id,
);
let v = ffi::wl_resource_get_version(mgr).min(1);
";
        let found = scan_server_source(bad, false);
        assert_eq!(found.raw_global, vec![1]);
        assert_eq!(found.raw_resource, vec![2]);
        assert_eq!(found.direct_checked_resource, vec![3]);
        assert_eq!(found.version_clamp, vec![7, 10]);

        let test_found =
            scan_server_source("let k = ffi::checked_resource_create(c, &i, 1, id);", true);
        assert_eq!(test_found, SourceViolations::default());
    }

    #[test]
    fn accepts_role_typed_creation_without_clamps() {
        let good = "\
let g = ffi::checked_global_create(d, &i, 2, data, bind);
let b = ffi::checked_bound_resource_create(c, &i, version, id);
let ch = ffi::checked_child_resource_create(c, parent, &i, id);
let cb = ffi::checked_fixed_v1_resource_create(c, &ffi::wl_callback_interface, id);
";
        assert_eq!(scan_server_source(good, false), SourceViolations::default());
    }
}
