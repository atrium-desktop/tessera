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

Run the Python tool tests with `python3 -B -m unittest discover -s scripts`
(Python 3.11+). Use `./scripts/with-optics.sh cargo nextest run --locked --workspace`
when working without a system Optics install. The session launcher suite uses temporary worktrees and
simulated build tools to test source selection, tag verification, caching
and launch failures without a display or network.

The workspace standardizes on [`cargo-nextest`](https://nexte.st/) in local
development and CI:

```bash
cargo install cargo-nextest --locked
cargo nextest run --locked --workspace
```

### Test plans

Use `cargo run --locked -p xtask -- test` from a fresh checkout. With the
alias from `.cargo/config.example.toml` or `.cargo/optics-local.toml`, the
same entry point is `cargo xtask test`. The plan selects builds, isolates
the session and launches the Python standard-library tests and nextest.
Nextest owns Rust test discovery, filtering, timeouts and reporting.

| Command | Coverage | Environment |
| :--- | :--- | :--- |
| `cargo xtask test` | Core crates, root integration, private Wayland reference client and diagnostics | Linux build host, no display or Optics installation |
| `cargo xtask test --suite computer-use` | MCP tools, stdio bridge, simulated takeover and Qt save on a private display and bus | Qt6 Widgets, Qt Wayland, D-Bus, C++, GNU timeout. Add `--chrome` for Flatpak Chrome with its portal and gdbus |
| `cargo xtask test --suite physical-pacing` | Numbered buffers correlated with DRM flips | Idle VT, logind, explicit connector and refresh rate |
| `cargo xtask test --suite window-pacing` | Numbered Optics buffers on a private Wayland server | Meson, Ninja, Clang or C23 CC, Mesa lavapipe |
| `cargo xtask test --suite composition` | Reference client with native damage checks and compositor tests | Native graphics build and Vulkan |
| `cargo xtask test --suite performance` | Offscreen covered-video benchmark | Native graphics build and Vulkan |
| `cargo xtask test --backend nested` | Six live SHM phases in a nested compositor | Native desktop build, Vulkan, Wayland host |
| `cargo xtask test --backend drm` | Same scene on a physical output | Active local getty, seat access |
| `cargo xtask test --vt 2` | Temporarily activate a dedicated, logged-in VT and restore the original session | DRM plus logind and a systemd user manager |
| `cargo xtask test --suite compatibility` | Browser playback and terminal controls, nested by default | Flatpak Chrome, Foot, FFmpeg with libx264 or a supplied `--clip` |

Run `cargo xtask test --list` for the suite catalog. Add `--check` to a
selected plan for a dry run. Add `--output DIR` to any plan to archive
`report.json` in a new directory under an existing parent. Once preflight
and toolchain setup succeed, the report records suite and step status,
durations, revision and working tree state where available. Failed commands
return nonzero. Live plans keep their existing capture files. CI archives
pacing, MCP and offscreen reports plus the raw CSV.

The MCP plan uses disposable applications and a deterministic color picker.
It clears the external picker override. The optional Chrome probe uses a
local page. For a quiet worker, add `--timing --output target/pace-01` to
window-pacing to measure 240 deadlines at 120 Hz. See the
[window probe](../../../tests/README.md#optics-application-integration)
for tracing and positive controls. CI runs the deterministic probe only.

The native private plans prepare the same Optics environment as
the launchers before isolating the session. A patched worktree builds the
sibling libraries. A canonical checkout uses the locked release cache.

For a machine-readable offscreen run, choose a new directory under an
existing parent, for example `cargo xtask test --suite performance --output
target/covered-benchmark`. The runner writes `offscreen.csv` with four
samples in full, covered, covered, full order. Each sample follows 12 warm-up
frames and measures 80 frames. The test checks that the covered case repaints
at least the exposed area and less than the full output. Timing is diagnostic. The full workspace CI job
runs this check and records the CSV in its job summary. Software Vulkan
timings from shared runners are unsuitable as a hardware baseline.

### Offscreen comparisons

Run on an otherwise idle machine with a fixed driver and power profile.
Choose fresh directories for each run. Use the same build settings.

```bash
cargo xtask test --backend offscreen --repeat 5 --output target/base-01
cargo xtask test --backend offscreen --baseline target/base-01 --output target/run-02
```

Each process writes its own CSV. The median of the two observations per
scope is one trial in milliseconds per frame. Comparisons require 5 to 20
trials per group and default to five new trials. The runner checks the
workload version, repaint areas and a fingerprint of the host, kernel,
render devices, Optics source mode and selected environment variables.
Verify driver selection, thermal state and background load separately.

The report includes median changes and exact one-sided rank-sum p-values
with midranks for ties. By default a slowdown is diagnostic. To fail when
a median increases by more than 10% and its p-value is at most 0.025,
add `--max-regression-pct 10`. This divides a 5% error budget between the
two scopes. Treat repeated searches across many revisions as exploratory.
Keep shared CI workers on the repaint correctness gate.

### Local performance history

Keep raw archives and SQLite history outside build directories. The database
holds summary data. Preserve CSV, JSON and trace files for independent replay.
Use one new directory for each run. In a linked worktree, for example,

```bash
state="${XDG_STATE_HOME:-$HOME/.local/state}/tessera/performance"
mkdir -p "$state"
db="$state/history.sqlite"
cargo xtask test --backend offscreen --repeat 7 --history "$db" --output "$state/base"
# Run again after changing the code.
cargo xtask test --backend offscreen --repeat 7 --history "$db" --output "$state/candidate"
cargo xtask test history --db "$db" --baseline "$state/base" --max-regression-pct 10 \
    --html "$state/comparison.html"
```

Use `cargo xtask test history --db "$db" --html "$state/overview.html"` for
a descriptive view. Append one or more existing archive directories to the
command to import them, including timing batches. Reports are keyed by their
SHA-256 digest. Import checks adjacent CSVs when present. Conflicting records
abort the transaction. Choose a fresh HTML path. The page works offline.

The historical check compares later eligible runs against one specified
baseline. It applies a Bonferroni correction across both scopes and all
eligible runs in that invocation. A significant slowdown above the requested
threshold returns nonzero even if a subsequent run recovers. Each finding
identifies the previous observation and first alert. Absence of an alert
does not establish equivalence. Preselect a comparison window and baseline
before collecting results. Repeated queries remain exploratory.

For clean locked checkouts with a verified Git ancestry path, findings
include the candidate count and a revision to test next. The history reader
never checks out or runs historical code. Dirty builds include a content digest
of Git changes and untracked sources. Local Optics gets its own revision
and change digest. Ignored files and build caches are outside these digests.
A dirty or jointly developed build supports run-level attribution only.

### Measuring a regression interval

Use `test bisect` only on trusted local commits. This command builds and
executes historical code. Use a quiet worker and a fixed power profile.
The tagged Optics release, Cargo dependencies and toolchain should already
be cached. For example, to compare the two commits introducing and releasing
the original benchmark, use a new output directory and the database above.

```bash
cargo xtask test bisect 7d53d58e 6ca582ad --scope full --max-regression-pct 10 \
    --repeat 9 --output "$state/interval" --history "$db"
```

Use `--check` for a first-parent range and endpoint module check without
execution. The runner extracts Git archives into temporary directories.
It uses the current test module and launcher to measure each historical
renderer, with a locked offline build and a separate Cargo target cache.
The fixture digest is recorded alongside each result. The working checkout,
index and branches remain untouched. Missing or incompatible code stops
the search. Keep per-revision logs and `bisect.json` for review.

Choose one scope (`full` or `covered`) and a positive slowdown threshold.
The first revision supplies the baseline. The runner compares later
samples to the baseline scaled by the slowdown threshold, testing both
tails with a correction for the maximum planned search depth. It first
tests the end revision and proceeds to midpoints only when the endpoint
is significantly slower than the limit. Exit 0 means the endpoint fell
below the limit. Exit 1 with `status=boundary` identifies adjacent commits
bracketing a change under a monotonic first-parent assumption. Exit 2 with
`status=inconclusive` preserves uncertainty. Setup or build failures also
exit nonzero. Check the status before attributing a change.

### Hardware comparison

For a dedicated idle VT, follow the [VT procedure](../triage/video-gpu-handoff.md#repeatable-chrome-comparison)
first. Use a new directory for each run. These commands assume the
previous capture is already available.

```bash
cargo xtask test --vt 2 --baseline "$state/drm-base" --max-budget-misses 0 \
    --history "$db" --output "$state/drm-next" --check
cargo xtask test --vt 2 --baseline "$state/drm-base" --max-budget-misses 0 \
    --history "$db" --output "$state/drm-next"
```

Omit `--baseline` to establish the initial capture. For nested runs use
`--backend nested` instead of `--vt 2`. The reader recomputes all six
phases from raw IPC samples, validates window stability, compositor identity,
sample counts and durations, and checks the recorded summaries. Comparisons
require matching geometry, connector, kernel, trace mode, scene binary,
configuration and window layout. New archives include a machine fingerprint.
Legacy baselines with no fingerprint set `machine_verified=false`.
Per-phase differences are descriptive. Area and engine deltas are percentage
points. The explicit miss budget covers all six phases and fails the run
when exceeded. Keep the 60 Hz SHM workload distinct from a physical
every-refresh presentation test.

### Physical refresh deadlines

Use a dedicated idle VT and specify the actual connector and refresh in
millihertz. Append `--check` to inspect prerequisites without switching.

```bash
cargo xtask test --suite physical-pacing --vt 2 --connector eDP-1 \
    --refresh-mhz 120000 --trace --output "$state/flips" --history "$db" --wait-idle 90
```

The systemd service checks the idle session before activation and returns
to the original session on exit unless the foreground changed. The probe
matches two windows of 241 numbered buffers each to DRM flips. A separate
stall control must expose the injected delay. The runner replays the raw
events before accepting a pass. History import repeats this verification.
This measures presentation at the DRM boundary, excluding panel response.

### Repeated virtual deadlines

```bash
TESSERA_PACE_REQUIRE_EVERY_SLOT=1 cargo xtask test --suite window-pacing \
    --timing --trace --repeat 5 --wait-idle 120 --output "$state/pace" --history "$db"
```

The optional `--wait-idle SECONDS` uses Linux CPU pressure totals to
wait for two consecutive seconds with less than 1% runnable contention
before starting each measurement. Timeout fails the plan. This check
does not reserve CPUs or suppress a missed frame once sampling begins.
When available, `cpu_pressure_some_pct` covers the entire capture or
measurement command, including process startup and teardown. It measures
host contention and cannot attribute an individual gap to a specific thread.

Each process records 240 slots. A batch retains every measured failure
and returns nonzero if any run fails. Setup failures abort the batch and mark it incomplete.
Each run has its own directory and the parent contains `batch.json`.
The dashboard separates injected delays, strict checks, tracing and
software rasterizer worker counts. Older captures without machine
fingerprints are diagnostic only. A positive present-return offset means
the call returned after the deadline. It cannot establish physical scanout
time or distinguish scheduling delay from rendering time.

### Prerequisites

The core plan needs the pinned Rust toolchain, cargo-nextest, Python 3.11+,
a C toolchain, pkg-config, libclang and xkbcommon development files. CI
exercises Debian 13 and Ubuntu 24.04. The runner uses a system Wayland
client, server and scanner at 1.25.0 or newer with wayland-protocols 1.49
or newer. Older systems need Meson, Ninja, libffi and Expat development
files, tar, xz and curl. The [builder](../../../scripts/wayland_toolchain.py)
verifies upstream archives against pinned SHA-256 digests before extracting
them. Its private prefix stays under the Cargo target directory. It does
not install system packages. For offline builds point
`TESSERA_WAYLAND_ARCHIVES` at a directory containing
`wayland-1.25.0.tar.xz` and `wayland-protocols-1.49.tar.xz` and populate
the Cargo cache first. `CARGO_NET_OFFLINE=true` prevents downloads.

A temporary runtime directory keeps the default suite independent of
the login session. The reference scene uses a private socket pair.
No installed terminal, media player, codec, systemd user manager or
hardware GPU is needed for core.

Use `--check` to check tools, pkg-config metadata, inputs and applicable
session prerequisites before building the workload. It cannot confirm
graphics support, permissions to acquire a device or the resulting output
mode. `--ci` selects the nextest CI profile and rejects live backends.
Keep timing observations separate from correctness gates. For live trials
use Python 3.11+, D-Bus utilities and GNU timeout. Read the
[VT and comparison procedure](../triage/video-gpu-handoff.md#repeatable-chrome-comparison)
before switching a physical display.

**Build ownership.** Cargo builds test fixtures with their test targets.
The nextest setup scripts in `.config/nextest.toml` build the MCP binary
for stdio tests and workspace binaries for native entry tests. A test
that ran Cargo itself could deadlock on the target-directory lock. The
suite finds siblings beside the active profile's `deps` directory.
Set `TESSERA_TARGET_DIR` for direct nextest runs against a separate set of
binaries. The private plan always uses its own build.

### Local test commands

| Lane | Command |
| :--- | :--- |
| One package | `cargo nextest run --locked -p tessera-settings` |
| Library targets only | `cargo nextest run --locked -p tessera-shell --lib` |
| One test, by name | `cargo nextest run --locked -p tessera-config -E 'test(reload)'` |
| Show test output | `cargo nextest run --locked -p tessera-shell -E 'test(dock)' --no-capture` |

Use [Live Tests](#5-live-tests) for hardware, live-session, and network cases.
The core plan covers protocol, schema, config and IPC changes. With
wl-clipboard supporting ext-data-control, run its interoperability checks
explicitly using `cargo nextest run --locked -p tessera-wayland --run-ignored only -E 'test(clipboard_e2e::)'`. A missing tool or failed probe build fails that run.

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

Some checks are automated but need a live host service (NetworkManager, iwd,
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

CI runs unit, property, Cargo integration, protocol-probe, CLI/IPC, and nested
logic tests. It does **not** run:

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
