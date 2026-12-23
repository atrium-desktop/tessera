# Development Environment Variables

Contributor-only reference and how-to guide for environment variable overrides
used in local development, nested compositor testing, asset validation, and UI debugging.

User-facing configuration belongs in `config.toml`; environment variables documented
here provide development-time escape hatches, backend overrides, and testing hooks.

## Quick Recipe: Nested Testing Inside a Live Tessera Session

The [session launchers](local-verification.md#with-the-development-wrappers)
isolate configuration, data, state and IPC automatically. To run an additional
nested instance, use the same name for startup and socket discovery.

```bash
./scripts/run-nested-session.sh --instance review
# In a second terminal:
./scripts/run-nested-session.sh --instance review --print-ipc
```

| Variable | Launcher behavior |
| :--- | :--- |
| `TESSERA_DEV_PROFILE` | Override the Cargo profile for sessions and measurement tools. Explicit launcher options win. |
| `TESSERA_DEV_INSTANCE` | Select a named instance. Defaults to `default` for nested and the current VT for DRM. |
| `TESSERA_DEV_CONFIG_HOME`, `TESSERA_DEV_DATA_HOME`, `TESSERA_DEV_STATE_HOME` | Override the corresponding session directories with absolute paths. |
| `TESSERA_DEV_IPC_SOCKET` | Override the launcher socket path. The session receives the result as `TESSERA_IPC_SOCKET`. |
| `TESSERA_DEV_BUILD_ONLY=1`, `TESSERA_DEV_NO_BUILD=1` | Select one of the mutually exclusive launcher actions. |
| `TESSERA_DEV_DBUS_RUN_SESSION=0` | Keep the host D-Bus session on DRM. |
| `TESSERA_DEV_LOGIND_SESSION` | Override logind session selection when running the DRM launcher. |

---

## Variable Reference

### 1. Compositor & Presentation Backend

| Variable | Values | Default | Purpose |
|----------|--------|---------|---------|
| `TESSERA_BACKEND` | `auto`, `nested`, `headless`, `drm` | `auto` | Selects presentation host. In a graphical Wayland terminal, `auto` picks `nested`; on a bare TTY it selects `drm`. Use `headless` for offscreen CI/E2E automation or `nested` for visual local testing without falling back to DRM. |
| `TESSERA_HEADLESS_OUTPUT` | `WxH[@Hz[@scale]]` (e.g. `1920x1080@120@2.0`) | `1280x720@60@1.0` | Virtual output geometry, refresh rate, and scale factor when `TESSERA_BACKEND=headless`. |
| `TESSERA_DRM_DEVICE` | Path (e.g. `/dev/dri/card0`) | Auto-selected primary GPU | Explicitly selects the DRM primary and render device on multi-GPU systems. |
| `TESSERA_RENDER_DEVICE` | Path (e.g. `/dev/dri/renderD128`) | Auto-selected render node | Explicitly selects the Vulkan render device when separating render and scanout GPUs. |
| `TESSERA_PRESENTATION_MODE` | `auto`, `composite` | `auto` | Controls KMS direct scanout and overlay/underlay plane bypass (`composite` forces GPU composition). |

---

### 2. Chrome & Overlay UI Debugging

| Variable | Values | Purpose |
|----------|--------|---------|
| `TESSERA_PREVIEW` | `control-center` (`control_center`), `skylight`, `vista`, `pivot`, `reel` (`switcher`), `echo` | **Opens the named surface at startup** and isolates dock state in a temporary directory. Bypasses `Super+S` and other keystrokes the host compositor captures in nested sessions. Presentation only. |
| `TESSERA_SETTINGS_TRACE_FRAMES` | `1` | Emits per-frame redraw and timing diagnostics from `tessera-settings`. |

> [!NOTE]
> No build seeds demo notifications or tray items. To populate Echo (`Super+N`),
> post real notifications over IPC:
> `tessera notification send "Summary" "Body"`.

---

### 3. Persona, VRM & 3D Avatar Tooling

| Variable | Values | Purpose |
|----------|--------|---------|
| `TESSERA_AVATAR_DEBUG_DUMP` | File path (e.g. `/tmp/tessera-avatar.png`) | When running `tessera-shell` examples, writes a headless GPU-rendered snapshot of the active VRM avatar and camera framing to disk. |
| `TESSERA_AVATAR_DEBUG_ASSETS` | `1` | Forces fallback to the in-tree debug assets directory instead of XDG directories. |
| `TESSERA_AVATAR_DEBUG_DIR` | Directory path | Overrides the directory used for VRM/persona debug assets. |
| `TESSERA_AVATAR_DEBUG_MOTION` | Motion name | Selects a specific debug motion clip during avatar inspection. |
| `TESSERA_AVATAR_DEBUG_TIME` | Seconds (float, e.g. `1.5`) | Simulates animation playback elapsed time when generating offscreen avatar snapshots. |

Example standalone VRM preview:

```bash
TESSERA_AVATAR_DEBUG_DUMP=/tmp/tessera-avatar.png \
TESSERA_AVATAR_DEBUG_TIME=1.0 \
cargo run -p tessera-shell --features persona --example debug_avatar
```

---

### 4. Wallpaper, Assets & Icon Theming

| Variable | Values | Purpose |
|----------|--------|---------|
| `TESSERA_WALLPAPER` | File path | Overrides the configured wallpaper image or video at process startup (not written back to `config.toml`). |
| `TESSERA_WALLPAPER_MODEL` | `builtin`, path to `.glb` | Overrides the 3D scene wallpaper model. |
| `TESSERA_COLOR_SCHEME`, `TESSERA_THEME` | `system`, `dark`, `light` | Startup color-scheme override (not written back to `config.toml`). |
| `TESSERA_ICON_THEME` | Theme name (e.g. `Papirus-Dark`) | Highest-precedence override for application icon theme resolution. |

---

### 5. XDG Isolation & File Lock Protection

When running multiple compositor instances concurrently (e.g. a nested development
instance inside a live desktop session), these variables isolate volatile state:

| Variable | Recommended Dev Value | Purpose |
|----------|-----------------------|---------|
| `XDG_DATA_HOME` | `/tmp/tessera-dev` | Relocates the persistent principal and grant stores (`principals.json`, `grants.json`) so development runs do not mutate production agent credentials. |
| `XDG_DATA_DIRS` | `$HOME/.local/share:...` | Preserves user asset discovery (`~/.local/share/tessera/avatars/avatar.vrm`, icons, and applications) when `XDG_DATA_HOME` is redirected. |
| `XDG_CONFIG_HOME` | `/tmp/tessera-dev/config` | Isolates configuration changes from the host session's `config.toml`. |
| `TESSERA_IPC_SOCKET` | `/tmp/tessera-dev/tessera.sock` | Overrides the session IPC socket path for the compositor and first-party IPC clients (`tessera` CLI, `tessera-settings`, `tessera-idle`, `tessera-mcp`, `tessera-nora`; [ADR-0257](../adr/0257-explicit-ipc-socket-override-and-settings-preview-harness.md)). Must be an absolute path; empty or relative values fail closed. Explicit `--socket` flags take precedence. Never alters scope allowlists or lock-screen refusal. |

---

### 6. Logging & Observability

| Variable | Values | Default | Purpose |
|----------|--------|---------|---------|
| `RUST_LOG` | `error`, `warn`, `info`, `debug`, `trace` | `info` | Directs logging verbosity per module (e.g. `RUST_LOG="info,tessera_platform=debug"`). |
| `TESSERA_LOG_FORMAT` | `text`, `json` | `text` | Switches logger output between human-readable text and structured JSON. |
| `TESSERA_CAST_DUMP_AUDIO` | File path | Unset | Dumps raw captured audio from optional `tessera-castd` (`--features miracast`) to disk for Miracast audio debugging. |
| `TESSERA_CAST_DUMP_TS` | File path | Unset | Dumps the muxed MPEG-TS stream from optional `tessera-castd` (`--features miracast`) to disk for Miracast transport debugging. |
| `TESSERA_CAST_TEST_DUMP` | File path | Unset | Writes a test frame dump from the desktop capture source in optional `tessera-cast`. |

---

### 7. Automated E2E & Performance Benchmarking

| Variable | Values | Default | Purpose |
|----------|--------|---------|---------|
| `TESSERA_AUTOMATION_BACKEND` | `headless`, `nested` | `headless` | The [explicit overview profile](verification/overview-pacing.md) also accepts `nested-private` and `drm`. Ordinary automation never selects DRM. |
| `TESSERA_AUTOMATION_TRACE_DIR` | Directory | Unset | Retain one log per compositor and the post-warmup overview sample. |
| `TESSERA_PROFILE_CLIENTS` | 6, 33, 64 | 6 | Number of mapped overview windows. |
| `TESSERA_PROFILE_ACTIVE` | 0 through client count | All | Number of full-frame producers. Zero selects the static control. |
| `TESSERA_PROFILE_SECONDS` | 0–3600 | 0 | Minimum sampling time after warm-up, subject to the bounded toggle loop. |
| `TESSERA_PROFILE_CONNECTOR` | Connector name | Unset | Required for the explicit single-output DRM profile. |
| `TESSERA_PROFILE_DETAIL` | Set | Unset | Collect detailed GPU, fence and iteration timings during a traced DRM profile. |
| `TESSERA_AUTOMATION_PACE_MS` | Milliseconds (e.g. `300`) | `0` | Optional delay after each `DesktopDriver` action for visual inspection during `nested` playback. |
| `TESSERA_PERF_REPORT_JSON` | File path | Unset | Output path for the schema-v1 JSON report from `perf_suite::measure_standard_composition_matrix` (see [Performance Standards](standards/performance.md)). |
| `TESSERA_PERF_BASELINE` | File path | Unset | Saved schema-v1 `perf-report.json` to compare against during `measure_standard_composition_matrix`; fails on any Layer 1 `repaint_px` regression. |
| `TESSERA_OFFSCREEN_CSV` | File path | Unset | Optional ABBA CSV dump for `covered_video_4k` written alongside the JSON report. |

Tool-specific variables documented with their owning subsystem:

- `TESSERA_NORA_ENDPOINT`, `TESSERA_NORA_MODEL`, `TESSERA_NORA_API_KEY` — optional OpenAI-compatible HTTP/1.1 tool-calling backend for `tessera-nora` ([ADR-0341](../adr/0341-nora-first-party-desktop-steward.md)); when unset, Nora uses its deterministic zero-network `LocalIntentProvider`.
- `TESSERA_MCP_TRACE` — see the [tessera-mcp Bridge Reference](../reference/tessera-mcp.md).
- `TESSERA_TARGET_DIR` — see [Overview Pacing](verification/overview-pacing.md).
- `TESSERA_WAYLAND_ARCHIVES` — see [Testing Standards](standards/testing.md).
