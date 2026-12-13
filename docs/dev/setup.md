# Setup

How to build and run tessera for development.

## Prerequisites

| Requirement | Notes |
|-------------|-------|
| Rust toolchain | `rustc` and `cargo`, edition 2024 (1.89+) |
| Optics `v0.0.107` | Session launchers install the locked native release in a private cache. Cross-repository development uses a sibling checkout. |
| Git, Python 3.11+ and `readelf` | Session launchers verify the resolved source and the resulting ELF dependencies |
| Meson, Ninja, pkg-config and a C23 compiler | To build the Optics libraries |
| Slang compiler | `slangc` 2026.17+ (CI pins 2026.21; recent Vulkan SDKs bundle it) compiles Optics and Tessera's native shaders |
| SPIR-V validator | `spirv-val` from SPIRV-Tools; the shader toolchain validates every artifact at build time |
| Vulkan 1.3 runtime and loader | gfx is Vulkan-first |
| Wayland client and protocols | `wayland-client`, `wayland-protocols`, and `wayland-scanner` for the nested backend |
| libxkbcommon | Server compiles the default keymap at startup for `wl_keyboard` |
| A running Wayland session | `$WAYLAND_DISPLAY` must be set to run the nested backend |
| bubblewrap + systemd user manager | Required for real Interaction Domain application sandbox tests |

## Choose your workflow

Tessera development splits into two roles. Pick the row that describes you;
everything below this table follows from it.

| You are… | Workflow | Why |
|----------|----------|-----|
| **Contributing to Tessera only** | [Canonical workflow](#canonical-workflow-contributor) | Session launchers prepare the pinned release automatically. Direct Cargo builds use installed native libraries. |
| **Maintaining Tessera and Optics together** | [Local workflow](#local-workflow-dual-maintainer) | You isolate the live sibling Optics patch, lockfile, and target directory in a linked Tessera worktree. |

### How the two roles differ

Tessera deliberately keeps Rust source selection separate from native library
discovery. That separation is what makes both roles coexist on the same
checkout without one forcing its setup on the other:

| Concern | Canonical workflow | Local workflow |
|---------|--------------------|----------------|
| Rust bindings | Locked Optics `v0.0.107` Git source (`features = ["static"]`) | `[patch]` entries for `../optics/crates` |
| Native linkage | Static `liboptics_*.a` archives by default (override with `OPTICS_DYNAMIC=1`) | Shared `liboptics_*.so` from `../optics/build` via `[env] OPTICS_DYNAMIC = "1"` + `-rpath` |
| `.cargo/config.toml` | Absent | A copy of `.cargo/optics-local.toml` |
| `Cargo.lock` | Canonical and committed | Worktree-local and excluded from commits |
| `target/` | Primary worktree cache | Linked-worktree cache |
| Sibling `../optics` required | No | Yes |
| Default launcher profile | `release` | `release-fast` |

The root `Cargo.toml` always records the canonical Git dependencies.
`.cargo/optics-local.toml` is an explicit, opt-in development override, so an
independent Tessera checkout never requires a sibling repository. Distribution
packaging and CI always use the canonical workflow; see the
[Install Manifest](../how-to/build-and-run.md#install-manifest).

### Session builds

`run-drm-session.sh`, `run-nested-session.sh` and `use-systemd-session.sh` share
[scripts/lib/build.py](../../scripts/lib/build.py). The worktree's
Cargo patch selects the source. The helper checks the resolved bindings
with `cargo metadata` and rejects a mixed graph. Branch names have no effect.

- **Canonical** — Cargo resolves with `--locked`. A cold build downloads
  the release, verifies its Git commit, builds it with Meson and installs
  it under `${XDG_CACHE_HOME:-$HOME/.cache}/tessera/optics`, keyed by tag,
  commit and architecture. The wrapper uses the installed pkg-config files
  and static archives even when a sibling checkout exists. Before reuse it
  checks the installed files against a SHA-256 manifest. A missing or damaged
  cache requires an online rebuild. A failed download or a moved tag stops
  the build. Set `CARGO_NET_OFFLINE=true` to require a
  warm native cache and existing Cargo dependencies.
- **Local** — The helper checks all patch paths before letting Cargo metadata
  refresh the worktree lockfile. The session build then uses `--locked`.
  It runs Meson in the patched checkout, configuring `build/` on first use, and
  links the shared libraries. Use direct Cargo commands for manual Optics
  overrides. Launchers select linkage independently of the profile.

[with-optics.sh](../../scripts/with-optics.sh) prepares the same environment
for one command and its children. It prepends the selected native library
directories to `LD_LIBRARY_PATH` for standalone clients such as the window
pacing probe. It leaves the current shell unchanged.
Use it from the repository root for Cargo commands without a system install.

```bash
./scripts/with-optics.sh cargo check --locked --workspace
./scripts/with-optics.sh cargo nextest run --locked --workspace
```

The hook reads the same TOML patch settings without building or downloading.
CI uses the same [release preparation](../../scripts/lib/optics.py) and
installs into its system prefix to exercise downstream packaging separately.
The instructions below also cover plain Cargo commands.

### Local workflow (dual maintainer)

For maintainers who edit Tessera and Optics together. Keep the primary Tessera
worktree in canonical mode and create one long-lived linked development
worktree:

```bash
git worktree add -b local ../tessera-local main
cd ../tessera-local
cp .cargo/optics-local.toml .cargo/config.toml
git config core.hooksPath .githooks
```

Run these commands only in the linked worktree. They install the local
`[patch]` and `[env]` configuration and enable the repository commit hook.
The hook is strictly read-only: keep the locally patched `Cargo.lock` unstaged
when committing on `local`, and the hook refuses any commit that stages
`Cargo.lock` or `.cargo/config.toml`. Keep the worktree on its long-lived
local `local` branch and promote completed work via squash merges on `main`.

The Rust bindings build against the unified optics Meson build tree, so build
`liboptics_gfx`, `liboptics_text`, and `liboptics_ui` first:

```bash
meson compile -C ../optics/build
```

If a build tree does not exist yet, configure it once before compiling:

```bash
meson setup ../optics/build ../optics -Dtests=false -Dbuildtype=debugoptimized
```

`debugoptimized` keeps assertions but compiles the C libraries with `-O2`;
a plain `debug` (`-O0`) build is visibly slow on HiDPI outputs. An existing
tree can be switched in place with `meson configure ../optics/build
-Dbuildtype=debugoptimized && meson compile -C ../optics/build`.

The `-sys` build scripts locate the tree through
`meson-uninstalled/optics-gfx-uninstalled.pc`,
`meson-uninstalled/optics-ui-uninstalled.pc`, and
`meson-uninstalled/optics-text-uninstalled.pc`.

Resolve the patched graph once without `--locked`, then use locked commands
until an Optics manifest changes:

```bash
cargo check -p tessera
cargo check --locked --workspace
cargo nextest run --locked --workspace
```

The local lockfile and target directory remain inside the linked worktree.
Follow
[Local Worktree](local-worktree.md)
for daily commits, rebases, release promotion, and merging `local` into
`main`.

### Canonical workflow (contributor)

For everyone contributing to Tessera only. You do **not** need a sibling
`optics` checkout. Build the matching Optics `v0.0.107` once so its native
libraries, headers, and `.pc` files land in the system paths, then drive Tessera
with ordinary `cargo` commands against the locked bindings.

**One-time Optics install** (or upgrade it whenever a project bump moves to a
new Optics tag):

```bash
meson setup ../optics/build-release ../optics \
  -Dtests=false --buildtype=release
meson compile -C ../optics/build-release
sudo meson install -C ../optics/build-release
sudo ldconfig
pkg-config --modversion optics-gfx optics-ui optics-text optics-gfx-shaders   # sanity check
```

> If your distribution already ships an Optics `v0.0.107` package, install that
> instead and skip the manual build. What matters is that the four module
> versions reported above are exactly `0.0.107` (for `v0.0.107`):
> pre-1.0 the bindings and the full-version SONAME reject any other release.

**Daily development** needs no further Optics work — just Cargo:

```bash
cargo run --locked -p tessera          # build & run (see Build and run below)
cargo nextest run --locked --workspace # full parallel test suite
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
```

See the [Manual Verification Playbook](verification/manual-verification.md) for scenario-based
recipes (including zero-C-dependency native-free test execution) and
[Surface Verification](verification/surface-verification.md) for the lock and Settings previews.

This is the exact boundary the full CI job exercises: it installs the tagged
Optics C libraries, verifies their `pkg-config` metadata, and builds the
locked remote Rust bindings without any local Cargo override.

Building distribution packages is a separate concern with its own rules
(install manifest, system units, static release builds). Do not
apply them to contributor development; see the
[Install Manifest](../how-to/build-and-run.md#install-manifest) instead.

## Run and test

Run the compositor from a terminal in an existing Wayland session:

```bash
cargo run --locked -p tessera
```

The default `TESSERA_BACKEND=auto` selects nested presentation when
`$WAYLAND_DISPLAY` is present and direct DRM/KMS otherwise. Set
`TESSERA_BACKEND=nested` or `TESSERA_BACKEND=drm` only when a test must force one
backend. The `dev` profile is for stepping through code, so pass
`--profile release-fast` for anything judged by eye or profiled: it keeps
symbol names and line tables for backtraces and `perf`.

The [Local Verification](local-verification.md) guide covers:
companion-binary builds, the `run-nested-session.sh` / `run-drm-session.sh` wrappers,
instance isolation, debugger and log recipes, hot reload, and manual checks.

Persistent settings are edited in the Settings application:
`cargo run -p tessera-settings -- display` against a running session. A debug
compositor recognizes the sibling development binary; see
[Nested Backend](nested-backend.md) when the two builds live in different
directories. Distribution installation,
which owns systemd units, D-Bus services, and portal metadata, is documented
separately in [Build and Run](../how-to/build-and-run.md#install-manifest).

The compositor creates a `VkSurfaceKHR` on gfx's Vulkan instance and presents
the shell. Local-workflow binaries and test harnesses re-emit the uninstalled
build-tree rpaths published by the binding crates. Canonical builds use the
system dynamic-loader configuration.

## Screenshot PNG benchmark

Run the privacy-safe generated-scene comparison in an optimized build:

```bash
cargo run --locked -p tessera-composite --example png_profiles --profile release-fast
```

The example prints CSV for RGB and RGBA with Fast+Up, Fast+Adaptive,
Default+Adaptive, and Fast+Paeth at 1920×1080 and 3840×2160. Scenes contain
pseudo-text/UI panels, smooth gradients, and deterministic textured
photo-like colors; these are synthetic workloads, not real desktop captures
or photographs. No screen access, input files, or new dependencies are needed.
Every combination is decoded and checked against its original RGBA pixels.

Each case has one warm-up and five measured encodes (median/min/max in
milliseconds). Timing includes opacity scanning and in-place RGB compaction
for RGB cases, plus PNG encoding and output allocation; it excludes scene
generation, input cloning, decode validation, GPU readback, unpremultiplication,
publication, and disk I/O. The RGB preparation mirrors the encoder's owned
buffer path. Run on an otherwise idle machine and retain the CSV with CPU,
Rust/image versions, and build profile when comparing changes.

A sample run on an Intel Core Ultra 9 285H, Rust 1.97.1, image 0.25.8,
png 0.18.1, `release-fast` produced these 3840×2160 results. Cells contain
encoded bytes / median milliseconds; RGB timings include compaction.

| Scene / channels | Fast+Up | Fast+Adaptive | Default+Adaptive | Fast+Paeth |
|---|---:|---:|---:|---:|
| UI / RGBA | 6,121,533 / 6.60 | 945,857 / 18.33 | 89,466 / 50.21 | 1,245,039 / 7.76 |
| UI / RGB | 5,798,097 / 13.17 | 879,030 / 21.66 | 73,537 / 45.91 | 1,179,408 / 13.44 |
| Gradient / RGBA | 1,563,109 / 6.52 | 511,808 / 36.47 | 203,180 / 79.20 | 511,808 / 8.51 |
| Gradient / RGB | 1,317,502 / 12.83 | 511,424 / 35.22 | 186,893 / 80.42 | 511,424 / 13.10 |
| Photo-like / RGBA | 23,380,914 / 41.57 | 22,680,728 / 73.26 | 10,828,634 / 1,656.39 | 23,571,535 / 47.75 |
| Photo-like / RGB | 21,311,118 / 46.64 | 20,608,186 / 66.26 | 10,563,750 / 1,104.61 | 21,502,061 / 45.09 |

Fast+Paeth is the fixed screenshot default: it substantially reduces
UI/gradient size compared with Fast+Up without Adaptive's filter-search
cost or Default's texture compression latency. It is not universally
smallest or fastest. RGB further reduces bytes but its scan/compaction can
increase CPU time; it reuses the owned RGBA allocation rather than allocating
another full frame. Against the former RGBA Fast+Up baseline, RGB Fast+Paeth
reduced these 4K samples by about 81%, 67%, and 8%, respectively, with
median times increasing by about 7, 7, and 4 ms. At 1080p the same comparison
was 1,512,389→292,676, 744,217→244,719, and 5,846,577→5,374,365 bytes.
These measurements justify a size/interactive-latency tradeoff on this
corpus, not a performance guarantee for real desktops or other CPUs.

## Tests

```bash
cargo nextest run --locked --workspace
```

See [local test commands](standards/testing.md#local-test-commands) and the
[kernel-level sandbox tests](standards/testing.md#kernel-level-sandbox-tests).
`tessera-desktop` and `tessera-wayland` unit tests run without the gfx
dependency; the rest need either the sibling Optics Meson tree in the local
workflow or the installed libraries in the canonical workflow.

## Troubleshooting

| Symptom | First check |
|---------|-----|
| `cannot connect to host Wayland display` | `$WAYLAND_DISPLAY` is unset or points at no compositor |
| `$XDG_RUNTIME_DIR is unset` | Log in through PAM/logind; do not create a shared runtime directory under `/tmp` |
| DRM runner rejects root | Log in as the normal seat user; do not bypass logind or seatd with `sudo` |
| Missing an `optics-gfx`, `optics-ui`, or `optics-text` pkg-config file | In the local workflow, build the sibling tree; in the canonical workflow, install the matching Optics release |
| Building Optics fails because `slangc` is not found | Install Slang 2026.17+ (a recent Vulkan SDK bundles it) and put `slangc` on `PATH`; the shader stack no longer uses `glslangValidator` |
| Building Optics fails because `spirv-val` is not found | Install SPIRV-Tools (`spirv-tools` on Debian/Ubuntu, `spirv-tools` on Arch); Optics v0.0.107 validates every shader artifact |
| `vkCreateSwapchainKHR: function pointer was NULL` | `VK_KHR_swapchain` not enabled; the backend requests it, so check the gfx device extensions |
| `error while loading shared libraries: liboptics_gfx*.so` / `liboptics_ui*.so` / `liboptics_text*.so` | In the local workflow, rebuild after moving the Meson tree; in the canonical workflow, refresh the loader cache or configure the installed prefix |
| `Interaction Domain cgroup isolation is unavailable` | Run Tessera in the packaged systemd user service; a shared terminal scope cannot satisfy controller delegation |

## See Also

- [Local Verification](local-verification.md)
- [Local Worktree](local-worktree.md)
- [Project Layout](project-layout.md)
- [First-Party Application Development](first-party-applications.md)
- [VT/DRM Verification](verification/vt-drm-verification.md)
- [Architecture](../explanation/architecture.md)
- [README quick start](../../README.md)
