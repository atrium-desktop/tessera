[Verification Index](index.md) > [Manual Verification Playbook](manual-verification.md) > Previews

---

# Previews: Authoring & Usage Guide

A **preview** is a Layer 2, development-only Cargo example that renders a
production Tessera UI surface inside an ordinary Wayland window, decoupled from
compositor ownership, PAM, or physical hardware.

This document is the single reference for both **using** the existing previews
(`lock-preview`, `settings-preview`) and **authoring** a new one to repository
standards. [ADR-0278](../../adr/0278-development-previews-are-cargo-examples.md)
records why previews are examples rather than feature-gated binaries.

---

## 1. When to Build a Preview

Follow the four-layer testing ladder in [Verification Standards](../standards/verification.md#2-the-verification-ladder):

| Surface kind | Layer 2 mechanism | Reason |
| :--- | :--- | :--- |
| **Standalone first-party app** (`tessera-lock`, `tessera-settings`, future apps) | **`<name>-preview` Cargo example** | Keeps mock/fault-injection code out of every shipping artifact and lets the surface run directly on the host Wayland desktop. |
| **Shell chrome & compositor overlays** (Control Center, Echo, Dock, Skylight, Pivot in supervised `tessera-shell`; Vista, Reel, Aperture, Ink in `tessera`) | **Presentation toggle** (`TESSERA_PREVIEW=...`) inside nested `tessera` | Ordinary chrome runs in the supervised `tessera-shell` companion process ([ADR-0297](../../adr/0297-shell-client-panel-role-and-supervision.md)), while interactive overlays remain compositor-owned; both honor `TESSERA_PREVIEW`. |
| **Pure logic / state / codecs** | **Layer 1 unit tests** (`cargo nextest`) | Sub-second, zero GPU or Wayland dependency. |
| **Hardware / PAM / KMS scanout** | **Layer 3 Nested / Layer 4 VT-DRM** | A preview validates presentation and client-side state, never physical scanout or real PAM policy. |

**Rule of thumb:** build a preview whenever a standalone surface has states that
are expensive, dangerous, or impossible to trigger in nested mode
(authentication rejection, multi-display layouts, libinput capabilities, battery
ceilings, read-only scope refusal, responsive narrow widths).

---

## 2. Using Existing Previews

Previews are Cargo examples, so nothing has to be switched on: `cargo build`,
`cargo build --release`, and `cargo install` never produce them, and they never
appear in `target/release/`. Run one with `--example`; Cargo builds it on
demand into `target/<profile>/examples/`.

### 2.1 Settings Preview (`settings-preview`)

Runs the **unmodified production Settings window and IPC `Link`** against an
in-process wire-level `tessera_ipc::Server` ([ADR-0257](../../adr/0257-explicit-ipc-socket-override-and-settings-preview-harness.md)):

```bash
# Default desktop preset
cargo run --locked -p tessera-settings --example settings-preview

# Multi-display preset on the Display page (exercises arrangement, mirror, 15s preview)
cargo run --locked -p tessera-settings --example settings-preview -- \
  --preset multi-display display

# Compact (<640px) icon-rail layout + laptop touchpad & OnBattery material ceiling + read-only scope
cargo run --locked -p tessera-settings --example settings-preview -- \
  --preset laptop --mode read-only --size 540x720 input

# Mock IPC server only — connect an unmodified production `tessera-settings` or `tessera` CLI
cargo run --locked -p tessera-settings --example settings-preview -- \
  --mock-server-only --socket /tmp/mock-settings.sock
```

Key options:
- `--preset`: `desktop` (default), `multi-display`, `laptop`, `minimal`
- `--mode`: `live` (default), `read-only`, `reject-stale`, `reject-locked`, `disconnected`
- `--size WIDTHxHEIGHT`: fixed initial logical size (e.g. `540x720`, `960x680`, `1440x900`)
- `--ready-fd FD`: writes one byte (`1`) after the first presented frame
- `[PAGE]`: optional deep-link target (`display`, `input`, `power`, `appearance`, `wallpaper`, `sound`, `dock`, `hot-zones`, `accessibility`, `privacy`, `users`, `about`; plus `cast` when built with `--features miracast`)

### 2.2 Lock Screen Preview (`lock-preview`)

Runs the **production lock-screen renderer and `LockState`** inside an ordinary
`xdg_toplevel` without creating an `ext_session_lock_v1` lock or calling PAM:

```bash
# Interactive default preview (any nonempty text + Enter accepts; Escape closes)
cargo run --locked -p tessera-lock --example lock-preview

# Hold a specific visual state and composition at a fixed logical size
cargo run --locked -p tessera-lock --example lock-preview -- \
  --composition cinematic --state rejected --size 1280x800

# Interactive accept/reject loop with a fake password (never pass a real password)
cargo run --locked -p tessera-lock --example lock-preview -- --password test
```

Key options:
- `--composition`: `cinematic`, `centered`, `bsod`
- `--state`: `ready`, `typing`, `checking`, `rejected`, `unavailable`, `ambient`
- `--result` / `--password`: deterministic submission outcome or fake password match
- `--background PATH`: process-local wallpaper override
- `--size WIDTHxHEIGHT` and `--ready-fd FD`

### 2.3 Agent & Automated Pixel Capture

Every preview exposes a stable `dev.tessera.<Name>Preview` Wayland `app_id`,
`--size`, and `--ready-fd` so automation and AI agents can capture
pixel-exact screenshots without log scraping:

```bash
# Capture the running preview window from the outer Tessera session
APP_ID="dev.tessera.SettingsPreview"   # or "dev.tessera.LockPreview"
windows=$(cargo run --locked -p tessera -- window -j)
id=$(printf '%s' "$windows" | jq -r \
  --arg app "$APP_ID" 'map(select(.app_id == $app)) | last | .id')
region=$(printf '%s' "$windows" | jq -r \
  --arg app "$APP_ID" 'map(select(.app_id == $app)) | last | "\(.position.x),\(.position.y),\(.size.w),\(.size.h)"')

cargo run --locked -p tessera -- window focus "$id"
cargo run --locked -p tessera -- display capture --region "$region" /tmp/preview.png
```

---

## 3. Architecture & Authoring Contract (How to Write One)

A preview is a Cargo example of the app's own package. An example links only
the package's **library**, so the library must expose everything the preview
drives, and the production binary must be a thin entry point over that same
library. Every preview in Tessera satisfies the following contract.

### 3.1 Package Layout

```
crates/tessera-<name>/
├── Cargo.toml
├── src/
│   ├── lib.rs        # model, rendering, window runtime: everything both entry points share
│   └── main.rs       # production entry point: argument parsing + privileged pieces only
└── examples/
    └── <name>-preview/
        ├── main.rs   # preview entry point
        └── mock_*.rs # preview-only mocks and fault injection
```

A single-file preview may be `examples/<name>-preview.rs` instead.

```toml
[[bin]]
name = "tessera-<name>"
path = "src/main.rs"

[[example]]
name = "<name>-preview"
path = "examples/<name>-preview/main.rs"
test = true
```

Name the example `<name>-preview`, not `tessera-<name>-preview`: Cargo already
scopes it by `-p tessera-<name>`, and the `<name>` prefix keeps executables
distinct in the workspace-shared `target/<profile>/examples/` directory.

`test = true` is required. Without it, Cargo builds an example's unit tests
only under `--examples`, and `cargo nextest run --workspace` would silently skip
them.

### 3.2 Zero Preview Code in Production

- There is no preview feature. `src/` must contain **zero** mock or simulated
  code paths and no `cfg` switch for previews; everything preview-specific
  lives under `examples/`.
- Shared UI, model, rendering, and window runtime code lives in `src/lib.rs` so
  both entry points use the same code. In `tessera-settings` that is
  `tessera_settings::app`; in `tessera-lock` it is `tessera_lock::render`.
- Code a preview must **never** reach stays in the production binary. PAM
  authentication lives in `tessera-lock`'s `src/main.rs` (`mod auth`), so
  `lock-preview`, which links only the library, cannot call it.
- Prefer **wire-level mocking** (like `settings-preview` running a real
  in-process `tessera_ipc::Server`) whenever the production binary is an IPC
  client: it tests the real transport, reconnection, and scope negotiation for
  free. Only replace the window shell itself (like `lock-preview`) when the
  production shell uses a privileged/session-locking Wayland protocol
  (`ext_session_lock_v1`).

### 3.3 Standard CLI & Window Contract

Every preview must implement:

| Contract item | Requirement |
| :--- | :--- |
| **App ID** | `dev.tessera.<Name>Preview` (never reuse the production reverse-DNS app ID). |
| **Session isolation** | Never bind the production single-instance socket, never write to `~/.config/tessera`, never touch real PAM or host `tessera.sock`. Use ephemeral temp directories with RAII `Drop` cleanup. |
| **`--size WIDTHxHEIGHT`** | Set a deterministic initial logical size for compact, desktop, and ultrawide layout checks. |
| **`--ready-fd FD`** | Write one byte (`1`) and close `FD` immediately after the first presented frame. |
| **Preset / fault flags** | Expose explicit, parse-validated flags (`--preset`, `--mode`, `--state`, etc.) with `-h`/`--help` and `-V`/`--version`. |

### 3.4 Workspace Gates

Examples are not `bin` targets, so there is nothing to register:
`xtask check-install-manifest` only sees `bin` targets, and `DEV_ONLY` lists
`xtask` alone. `xtask check-panics` (`INV-ARCH-51`) and
`xtask check-bootstrap-admission` (ADR-0147) measure production code under
`src/` and production entry points, so a preview is outside both by
construction. Clippy still covers it through `--all-targets`, and its tests run
through `test = true`.

```bash
# 1. Unit tests (library, binary, and preview) and clippy
cargo nextest run --locked -p tessera-<name>
cargo clippy --locked -p tessera-<name> --all-targets -- -D warnings

# 2. Repository architecture gates
cargo run --locked -p xtask -- check-install-manifest
cargo run --locked -p xtask -- check-boundaries
cargo run --locked -p xtask -- check-docs

# 3. Mechanical production-exclusion check
prod_target=$(mktemp -d)
cargo build --locked --release --target-dir "$prod_target" -p tessera-<name>
test -x "$prod_target/release/tessera-<name>"
test ! -e "$prod_target/release/examples/<name>-preview"
rm -rf "$prod_target"
```

---

## 4. What a Preview Does *Not* Replace

A passing preview check proves that the **surface itself** renders and handles
its state machine and client protocol cleanly. Before shipping a change that
affects compositor behavior or hardware, still escalate up the ladder:

- **Compositor visual/behavioral effect** (dock animations, backdrop materials,
  wallpaper, theme propagation, Control Center ↔ Settings sync) →
  [Layer 3: Nested Integration](manual-verification.md#4-scenario-2-nested-compositor-inside-an-existing-desktop)
  via `./scripts/run-nested-session.sh`.
- **Cursor theme/size, physical outputs, libinput devices, KMS scanout, PAM** →
  [Layer 4: Direct VT/DRM](vt-drm-verification.md) via `./scripts/run-drm-session.sh`.
