---
id: ADR-0348
title: "Image-and-video-only desktop wallpaper and retirement of tessera-scene and parallax"
status: accepted
date: 2026-12-25
scope: wallpaper, rendering, config, settings, dependencies
superseded_by: null
negative_knowledge: true
---

# 0348. Image-and-video-only desktop wallpaper and retirement of tessera-scene and parallax

- Status: Accepted
- Date: 2026-12-25
- Deciders: Tessera Maintainers
- Supersedes: [ADR-0092](0092-explicit-wallpaper-modes-and-continuous-parallax.md)
- Amends: [ADR-0018](0018-wallpaper-crate.md), [ADR-0262](0262-tessera-owns-backdrop-materials-scene-runtime-and-chrome-glyphs.md) (Decision 2 is retired; `tessera-material` and `tessera-design::icons` remain), [ADR-0282](0282-optics-shader-modules-own-pipelines-and-push-blocks.md) (only `tessera-material` compiles Slang shaders), [ADR-0311](0311-functional-data-tree-crate-owned-assets-and-declarative-destdir-install.md) (`docs/examples/parallax-wallpaper/` is removed)

---

## Context and Problem Statement

Desktop wallpaper previously supported four heterogeneous modes (`image`,
`video`, `3d`, and `parallax`), backed by a vendored C23/Slang glTF scene
runtime (`crates/tessera-scene`, ~5.6k LOC) originally kept alive for both
3D wallpapers and VRM/VRMA user portraits.

Once `tessera-avatar` moved to static portraits (`v0.0.135`), the entire
`tessera-scene` crate—including its skinning shaders and animation parser—had
only one remaining caller in the workspace: the optional `3d` wallpaper mode.
Meanwhile:

- **3D model wallpapers** split the compositor's single-pass 2D rendering into
  multi-pass depth-tested passes, required per-slot multi-extent depth
  attachments, forced continuous full-output damage and bypassed startup
  foreground optimization, and were already unsupported on rotated outputs.
- **Multi-plane pointer parallax** required users to supply 2–8 manually
  separated transparent image planes, accounted for most of the Settings
  wallpaper form complexity, did not fit the single-file XDG Wallpaper Portal
  contract, and forced compositor input hit-testing to disable the KMS
  hardware-cursor-only fast path whenever the pointer moved over exposed
  wallpaper.
- **Image (still and animated GIF/WebP) and video** already cover the vast
  majority of real desktop wallpaper scenarios cleanly within a single 2D
  texture pass.

## Decision Drivers

- **Single-pass 2D compositor hot path**: Keep desktop composition, backdrop
  capture, screenshot freeze, and KMS hardware-cursor offload free of 3D pass
  splits and pointer-driven full-frame wallpaper repaints.
- **Minimal native/C maintenance surface**: Do not carry an entire 3D scene
  runtime, shader pipeline, and FFI boundary for a low-value secondary mode.
- **Clean-break schema**: Pre-1.0 configuration and IPC schemas should reject
  retired modes and fields fail-closed rather than accumulating compatibility
  shims.

## Considered Options

- **Option 1: Restrict wallpaper to `image` and `video`, delete `tessera-scene`
  and parallax, and break clean on the schema.** Chosen.
- **Option 2: Keep `3d` and `parallax` behind deprecation warnings and silent
  fallback.** Rejected: preserves legacy schema fields, parser branches, and
  documentation debt with no external compatibility commitment yet.
- **Option 3: Retain `tessera-scene` as an unused crate for potential future 3D
  features.** Rejected: dead native C/Slang code rots against Optics RHI
  changes, slows builds, and any future 3D feature belongs in a dedicated
  modern renderer or out-of-process client rather than the compositor's frame
  loop.

## Decision Outcome

Chosen option: **Option 1**.

1. **`WallpaperMode` is restricted to `image` and `video`.** `WallpaperConfig`
   and `WallpaperSettings` keep only `mode`, `source`, and `pause_on_battery`,
   both with `deny_unknown_fields`. Legacy `3d`, `parallax`, `background`,
   `max_shift`, `transition_ms`, and `[[wallpaper.layer]]` keys are rejected.
2. **Remove `crates/tessera-scene` and `TESSERA_WALLPAPER_MODEL`.**
   `tessera-wallpaper` drops `model.rs`, `parallax.rs`, `tessera-scene`,
   `optics-ui`, and its `tessera-composite` dev-dependency.
   `PreparedWallpaper::activate` takes only `&optics_gfx::Device`.
3. **Single-pass compositor and direct cursor path.** `begin_desktop_output`
   and screenshot freeze capture record one canvas session without 3D depth
   passes, and cursor motion over exposed wallpaper no longer triggers
   parallax hit-testing or blocks the KMS hardware-cursor fast path.
4. **Settings UI and docs match the two-mode model.** Settings → Wallpaper
   presents `Image` / `Video`, source selection (with `Default` in image mode),
   live 16:9 preview, and `pause_on_battery`. `docs/examples/parallax-wallpaper/`
   is removed.

### Invariants & Behavioral Boundaries

- `[INV-WALLPAPER-01] Single-layer 2D wallpaper`: The compositor wallpaper
  layer draws at most one 2D image or video texture within the active canvas
  pass and never opens a depth pass or intercepts pointer motion for redraws.
- `[INV-WALLPAPER-02] Fail-closed wallpaper schema`: Both `config.toml` and
  IPC `WallpaperSettings` reject unknown wallpaper modes and removed 3D or
  parallax fields.

## Rejected Alternatives & Negative Knowledge

### Retaining legacy TOML/IPC compatibility fallbacks
- **Why considered**: Users with existing `mode = "3d"` or `mode = "parallax"`
  configs would fall back to the built-in image automatically.
- **Why rejected**: Tessera is pre-1.0 and prefers explicit diagnostics over
  silent behavior changes; fail-closed rejection immediately surfaces stale
  configuration keys without carrying legacy fields in the schema.

### Keeping `tessera-scene` for hypothetical future 3D desktop effects
- **Why considered**: Avoiding re-work if 3D avatars or spatial effects return.
- **Why rejected**: `tessera-scene` was a minimal Unlit/Blinn-Phong C runtime
  inherited from Optics v0.0.87. Maintaining ~5.6k lines of vendored C and 7
  Slang shaders with zero callers imposes ongoing build and RHI-migration cost
  for an engine unsuitable for future PBR/3D work.

## Consequences

### Positive
- Removes ~7,000+ lines of code across `crates/tessera-scene`,
  `tessera-wallpaper`, `tessera`, `tessera-config`, `tessera-desktop`,
  `tessera-settings`, and `tessera-i18n`.
- Simplifies compositor rendering, damage assessment, event-loop idle pacing,
  hardware-cursor fast path, and Settings wallpaper UI.
- Removes `tessera-scene`'s C23 compilation, `bindgen` step, and 7 Slang
  shader compilations from every workspace build.

### Negative / Trade-offs
- Existing `config.toml` files using `mode = "3d"`, `mode = "parallax"`,
  `background`, `max_shift`, `transition_ms`, or `[[wallpaper.layer]]` must be
  updated to `mode = "image"` or `mode = "video"`.
- `TESSERA_WALLPAPER_MODEL` is no longer recognized.
