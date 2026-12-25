---
id: ADR-0278
title: "Development previews are Cargo examples"
status: accepted
date: 2026-11-30
scope: apps/lock, apps/settings, dev/testing, dev/packaging
superseded_by: null
negative_knowledge: true
---

# 0278. Development Previews Are Cargo Examples

- Status: Accepted
- Date: 2026-11-30
- Deciders: Tessera Maintainers
- Amends: [ADR-0257](0257-explicit-ipc-socket-override-and-settings-preview-harness.md)
  (the Settings preview, and the lock preview it was modeled on, become Cargo
  examples instead of `dev-preview`-gated `[[bin]]` targets)
- Related: [ADR-0147](0147-process-bootstrap-seam-and-runtime-environment-facts.md) (bootstrap admission), [ADR-0195](0195-panic-discipline-and-poison-recovery.md) (panic discipline)
- Amended by: [ADR-0349](0349-modular-shell-chrome-crates-and-component-previews.md) — extends `<name>-preview` Cargo examples to every shell chrome component crate via the dev-only `tessera-shell-preview` harness

---

## Context and Problem Statement

`tessera-lock` and `tessera-settings` each shipped a development-only preview
as a second `[[bin]]` target (`tessera-lock-preview`, `tessera-settings-preview`)
behind an empty, non-default `dev-preview` feature used only as
`required-features`. That arrangement had four costs:

1. **The name misled.** `dev-preview` reads as a behavior flag ("preview
   features in development"). Three documents had to explain that it gated a
   target and no code.
2. **CI never compiled the previews.** CI ran `cargo clippy --workspace
   --all-targets` without `--all-features`, so the preview binaries and their
   unit tests were neither linted nor tested there.
3. **Exclusion was hand-maintained.** `xtask check-install-manifest` listed both
   binaries in `DEV_ONLY`, and `tessera-test-support` mapped their names to
   packages, so every new preview needed edits in tooling unrelated to it.
4. **Modules were compiled twice.** Each preview `[[bin]]` declared the same
   `mod render; mod style; mod profile;` or `mod app;` as the production binary,
   which hid dead code behind `#[allow(dead_code)]` and kept the real API of
   each app out of its library.

## Decision Drivers

- Production artifacts must carry no preview code, by construction rather than
  by a list someone has to update.
- Preview code must be linted and tested by the default workspace commands.
- PAM must remain unreachable from the lock preview.
- `tessera-lock`'s product logic must stay free of unsafe code.

## Considered Options

- Keep the feature-gated `[[bin]]` targets and rename the feature (`preview`).
- Move each preview into its own workspace package.
- Make each preview a Cargo example of its app's package.

## Decision Outcome

Chosen option: **Cargo examples**. Cargo never builds examples for
`cargo build`, `cargo build --release`, or `cargo install`, never places them in
`target/<profile>/`, and compiles them under `--all-targets`. That covers every
driver without a feature, a flag, or a registry. A rename keeps all four costs.
A separate package would also work, but it adds two workspace members, and
their manifests would duplicate the app's dependencies.

### Invariants & Behavioral Boundaries

- A preview is the `<name>-preview` example of its app's package
  (`lock-preview`, `settings-preview`), declared with `test = true` so its unit
  tests run under the default `cargo test` / `cargo nextest run` selection.
- There is no preview feature. No `src/` file contains preview, mock, or
  simulated code.
- Everything a preview drives lives in the app's library. `tessera_settings::app`
  is the Settings window runtime; `tessera_lock::render` and
  `tessera_lock::profile` are the lock renderer. Each production `main.rs` is a
  thin entry point over the same library.
- PAM authentication stays in the `tessera-lock` binary (`src/main.rs`,
  `mod auth`). `lock-preview` links only the library and cannot reach it.
- `tessera-lock`'s library denies unsafe code crate-wide and forbids it in the
  product logic (`secret`, `state`, `ui`) and the style compositions. Only the
  FFI boundaries `render` (Vulkan, Wayland surfaces) and `profile` (libc
  time formatting) opt back in.
- `xtask check-install-manifest` lists only `xtask` in `DEV_ONLY`. Examples are
  not `bin` targets and are outside the check by construction.
- `xtask check-panics` and `xtask check-bootstrap-admission` measure production
  code under `src/` and `bin` entry points, so previews are outside both.

### Consequences

- Positive: the production-exclusion guarantee is structural. A new preview
  needs no tooling edits.
- Positive: previews are linted and tested in CI.
- Positive: `tessera-settings`'s window runtime and `tessera-lock`'s renderer
  are explicit library APIs instead of modules compiled into two binaries.
- Negative: preview executables move to `target/<profile>/examples/` and take
  the example name. Scripts that used `target/debug/tessera-lock-preview` must
  use `target/debug/examples/lock-preview`.
- Negative: the `tessera-lock` library is no longer `#![forbid(unsafe_code)]` as
  a whole; the guarantee is now per module, with the two FFI exceptions named.

### Negative Knowledge

- Do not reintroduce a feature to gate a contributor-only executable. An empty
  feature used only as `required-features` is a target gate that reads as a
  behavior flag, and default CI never builds it.
- Do not declare a preview example without `test = true`; its tests would
  silently drop out of `cargo nextest run --workspace`.
- Do not move PAM, or anything else a preview must not reach, into the lock
  library to make a preview easier to write.
