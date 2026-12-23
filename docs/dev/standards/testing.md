# Automated Testing Standards

This document defines how automated tests are written, organized, and run in
Tessera. Automated tests are Stage 1 of the
[crystallization pipeline](taxonomy.md#5-experience-crystallization-pipeline):
any behavior a test can hold belongs in a test, not in a manual procedure.

Manual checks against a running system follow
[Verification Standards](verification.md). The two standards share one
cost-ordered ladder; this document owns its first layer.

---

## 1. Scope & Intent

A **test** is a deterministic check that the runner executes without a human:
unit, property, integration, protocol-probe, CLI/IPC, and end-to-end tests.
A test either passes or fails on its own; it never asks a person to look at a
screen, press a key, or judge a result.

| Question | Answer | Standard |
| :--- | :--- | :--- |
| Can a machine decide pass or fail? | Yes | This document |
| Does it need a person, real hardware, or a live host service? | Yes | [Verification Standards](verification.md) |

---

## 2. Test Runner

Run the Python tool tests with `python3 -B -m unittest discover -s scripts/tests -t scripts`
(Python 3.11+). Use `./scripts/with-optics.sh cargo nextest run --locked`
when working without a system Optics install. The session launcher suite uses temporary worktrees and
simulated build tools to test source selection, tag verification, caching
and launch failures without a display or network.

The workspace standardizes on [`cargo-nextest`](https://nexte.st/) in local
development and CI:

```bash
cargo install cargo-nextest --locked
cargo nextest run --locked
```

### Test plans

Tessera follows standard Rust testing conventions: **`cargo-nextest`** (and
`cargo test`) directly owns test discovery, filtering, setup scripts, timeouts,
and reporting. `xtask` is reserved strictly for repository engineering tasks
outside Cargo's scope (`check-boundaries`, `check-vtables`, `check-adrs`,
`check-docs`, `i18n`, `package-conformity`). All automated suites are **100% self-contained** and
exercise only first-party binaries (`tessera`, `tessera-shell`,
`tessera-settings`, `tessera-mcp`) and in-repo Rust Wayland test clients —
never external desktop applications such as Qt6 or Chrome.

| Command | Coverage | Environment |
| :--- | :--- | :--- |
| `cargo nextest run --locked` | Default workspace unit, integration, MCP takeover/recovery, and headless desktop automation E2E (excludes opt-in Miracast per ADR-0338) | Native graphics build and Vulkan (`.config/nextest.toml` builds default workspace binaries automatically) |
| `cargo nextest run --locked -p tessera-tests --test e2e -E 'test(desktop_automation::)'` | Full-stack real `tessera` compositor E2E (event-driven IPC subscriptions, interactive Rust Wayland app, multi-output virtual hotplug/resize/input routing, first-party `tessera-settings` single-instance route hand-off + pixel-verified UI transition, and real `tessera` CLI) | Defaults to `headless`; set `TESSERA_AUTOMATION_BACKEND=nested` and optional `TESSERA_AUTOMATION_PACE_MS=300` to watch visually |
| `cargo nextest run --locked -p tessera-tests --no-default-features --test integration` | Native-free integration suites (IPC, MCP bridge, config, launch services) | Linux build host, no display or Optics installation |
| `cargo nextest run --locked -p tessera-tests --no-default-features --features window-pacing --test e2e -E 'test(reference_window_pace::)'` | Private Wayland reference client pixel/callback/feedback protocol check | Linux build host, no display or Optics installation |
| `cargo nextest run --locked -p tessera-tests --no-default-features --features optics-window-pacing --test e2e -E 'test(/^window_pace::/)'` | Numbered Optics application buffers on a private Wayland server | Meson, Ninja, Clang or C23 CC, Mesa lavapipe |
| `cargo nextest run --locked -p tessera-composite --run-ignored only --no-capture -E 'test(perf_suite::measure_standard_composition_matrix)'` | Standard 6-scenario offscreen composition benchmark matrix + CPU scaling microbenchmark | Native graphics build and Vulkan (see [Performance Standards](performance.md)) |

When working without a system Optics install, prefix native Cargo commands with
`./scripts/with-optics.sh`. See the
[window probe](../../../tests/README.md#optics-application-integration) for
details on the Optics pacing suite.

For a machine-readable performance run, set `TESSERA_PERF_REPORT_JSON` (and
optionally `TESSERA_OFFSCREEN_CSV` / `TESSERA_PERF_BASELINE`) directly on the
`cargo nextest run` invocation as documented in
[Performance Standards](performance.md). Software Vulkan timings from shared CI
runners are diagnostic only; deterministic Layer 1 repaint-area gates fail CI.

### Prerequisites

Native-free tests need the pinned Rust toolchain, `cargo-nextest`, Python 3.11+
(for session launcher script tests), a C toolchain, `pkg-config`, `libclang`,
and `xkbcommon` development files. CI exercises Debian 13 and Ubuntu 24.04.
The Wayland protocol crates require Wayland client, server, and scanner
`>= 1.25.0` and `wayland-protocols >= 1.49`. Older systems need Meson, Ninja,
libffi, Expat, tar, xz, and curl; the
[builder](../../../scripts/lib/wayland_toolchain.py) verifies upstream archives
against pinned SHA-256 digests and installs into a private prefix under the
Cargo target directory. For offline builds point `TESSERA_WAYLAND_ARCHIVES` at
a directory containing `wayland-1.25.0.tar.xz` and
`wayland-protocols-1.49.tar.xz` and set `CARGO_NET_OFFLINE=true`.

**Build ownership.** Cargo builds test fixtures with their test targets.
The nextest setup scripts in `.config/nextest.toml` build the MCP binary
for stdio tests and workspace binaries (`tessera`, `tessera-settings`,
`tessera-shell`, etc.) for native end-to-end tests. A test that ran Cargo
itself could deadlock on the target-directory lock. The suite finds siblings
beside the active profile's `deps` directory. Set `TESSERA_TARGET_DIR` for
direct nextest runs against a separate set of binaries.

### Local test commands

| Lane | Command |
| :--- | :--- |
| One package | `cargo nextest run --locked -p tessera-settings` |
| Library targets only | `cargo nextest run --locked -p tessera-shell --lib` |
| One test, by name | `cargo nextest run --locked -p tessera-config -E 'test(reload)'` |
| Show test output | `cargo nextest run --locked -p tessera-shell -E 'test(dock)' --no-capture` |

Use [Live Tests](#5-live-tests) for hardware, live-session, and network cases.
The core plan covers protocol, schema, config and IPC changes. Manual
external-toolkit interoperability probes in `crates/tessera-wayland/src/tests/`
(such as `clipboard_e2e::` for `wl-clipboard`, or ignored third-party
browser/toolkit popup reproducers) stay `#[ignore]` and never run in CI or
default workspace runs; invoke them explicitly when verifying interoperability
with a host toolkit.

### Kernel-level sandbox tests

The Interaction Domain sandbox tests in `tessera-launch-services` verify
mount-scoped multi-connection Wayland portals, mandatory resource limits,
cgroup freeze/resume, and `cgroup.kill` against a worker that escapes its
process group:

```bash
cargo nextest run --locked -p tessera-launch-services
```

When the test process is not alone in a controller-delegated cgroup, they
re-execute themselves inside a transient `systemd-run --user` unit with
`Delegate=cpu memory pids`. On hosts or containers without user cgroup
delegation, they skip cleanly.

---

## 3. Test Layout

Tests follow the crate boundary. The workspace keeps its multi-crate
architecture rather than collecting tests into one package.

| Scope | Location | Rule |
| :--- | :--- | :--- |
| Small and medium modules | `src/<module>.rs` | Inline `#[cfg(test)] mod tests` next to the code. |
| Large modules whose test block is bloated | `src/<module>/tests.rs` | Extract the block to a sibling `tests` submodule; the parent keeps `#[cfg(test)] mod tests;`. |
| Shared test infrastructure | `crates/tessera-test-support` | Dev-dependency only: environment guards, scratch dirs, socket names, polling, workspace/binary lookup. |
| External integration tests | `tests/integration/main.rs` + `tests/integration/` | One entry compiles all integration modules once. |
| External end-to-end tests | `tests/e2e/main.rs` + `tests/e2e/` | One entry compiles all e2e modules once; native modules are feature-gated. |
| Cross-suite helpers | `tests/common/mod.rs` | Re-exports `tessera-test-support`; no tests of its own. |
| Test fixtures | `crates/<crate>/tests/fixtures/` | Data and probe sources live in the package whose tests consume them, resolved through `env!("CARGO_MANIFEST_DIR")`. A missing fixture fails the test; it never skips. |

1. **The root `tests/` package is the single external-test entry point.** It
   depends on the workspace libraries, no production crate depends on it, and
   it never links the compositor application crate: production binaries are
   driven as separate processes through `tessera-test-support`'s artifact
   lookup.
2. **Private protocol state stays crate-local.** End-to-end tests that must
   drive private protocol state (for example
   `crates/tessera-wayland/src/tests/`) live under the crate's `src/tests/`.
   The root suite owns external process, binary, and public-API coverage.
3. **Extract only when bloated.** A test block moves to a sibling `tests` file
   only when it is genuinely bloated; business complexity stays in focused
   crate-local modules.

---

## 4. Writing Unit Tests

1. **Pure logic.** Presentation and policy logic is written as pure data
   transformations and tested in in-crate `#[cfg(test)]` modules with
   `cargo nextest run --locked -p <crate> --lib`.
2. **Source-free constructors.** A type that reads live sources provides a
   constructor that removes them, for example
   `ControlCenter::without_sources()`, so its tests need no GPU, bus, or tray.
3. **No windows, no devices.** Unit tests never open windows, devices, sockets
   outside a scratch directory, or the host session's runtime directory.
4. **Fail, never skip.** A missing fixture, binary, or precondition the test
   owns is a failure. Only the live tests in [Section 5](#5-live-tests) may be
   excluded from the default run.

---

## 5. Live Tests

Some checks are automated but need a live host service (Kestrel, NetworkManager,
a Wi-Fi P2P device). They follow one convention:

1. **Ignored by default.** Mark the test `#[ignore]` so CI and the default
   local run never depend on host state.
2. **Named `live_*`.** The prefix makes the whole class selectable:

   ```bash
   cargo nextest run -p <crate> --run-ignored only -E 'test(live_)' --no-capture
   ```

3. **Read-only unless stated.** A live test never connects, disconnects,
   forms a group, or mutates host configuration unless its name and doc
   comment say so, and it cleans up anything it creates.
4. **Owned by an acceptance gate.** Every live test is listed in the
   [verification](verification.md) document that requires it, so a release
   that depends on it runs it.

---

## 6. Automation Boundary

CI runs unit, property, Cargo integration, protocol-probe, CLI/IPC, and headless
desktop automation tests. It does **not** run:

- a real KMS/DRM session: physical atomic commits, VT ownership, overlay
  planes, hotplug;
- installed PAM policy or physical lock, suspend, and resume;
- live host services: the `live_*` tests above;
- visual judgement of rendered surfaces.

These layers are covered by [verification procedures](verification.md). A
passing unit or nested result is never evidence of KMS scanout, PAM behavior,
or radio behavior.

When a manual check becomes automatable, automate it and delete the manual
step in the same change ([Verification Standards](verification.md#6-lifecycle--maintenance)).
