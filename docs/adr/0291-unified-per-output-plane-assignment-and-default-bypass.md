---
id: ADR-0291
title: "Unified per-output KMS plane assignment with all hardware bypasses enabled by default"
status: accepted
date: 2026-12-06
scope: tessera-composite, tessera-platform, tessera, docs/reference
superseded_by: null
negative_knowledge: true
---

# 0291. Unified Per-Output KMS Plane Assignment With Default Hardware Bypass

- Status: Accepted
- Date: 2026-12-06
- Amended by: [ADR-0346](0346-video-plane-visibility-and-commit.md) for video visibility and mixed commits.
- Deciders: Tessera Maintainers
- Supersedes policy gates in: [ADR-0235](0235-overlay-offload-is-a-topmost-opaque-single-surface-candidate.md), [ADR-0268](0268-per-output-overlay-offload-and-overlay-only-commits.md), [ADR-0286](0286-video-underlay-is-its-own-policy.md)
- Amends: [ADR-0277](0277-subsurface-video-underlay-with-primary-hole-punching.md), [ADR-0289](0289-frame-loop-lock-freedom-quiescent-chrome-and-underlay-fallthrough.md)
- Amended by: [ADR-0314](0314-aux-plane-roles-and-explicit-chrome-layering.md) — `OutputPlaneAssignment` separates `AbovePrimary` and `BelowPrimary` roles over hardware auxiliary planes (`AuxPlane*`)
- Related: [ADR-0101](0101-dual-presentation-paths-and-conservative-kms-plane-allocation.md), [ADR-0270](0270-scaled-and-cropped-overlay-candidates-and-kernel-rejection-memo.md), [ADR-0290](0290-multi-plane-and-yuv-dmabuf-pipeline.md)

---

## Context and Problem Statement

KMS hardware presentation bypass evolved across multiple ADRs into three separate, partially duplicated subsystems:

1. **Direct Primary Scanout** (`scanout.rs`), always enabled.
2. **Overlay Offload above Primary** (`overlay.rs`), gated off by default behind `TESSERA_OVERLAY_OFFLOAD=1` (ADR-0235 / ADR-0268).
3. **Subsurface Video Underlay below Primary** (`underlay.rs`), enabled by default with `TESSERA_UNDERLAY_OFFLOAD=0` escape hatch (ADR-0277 / ADR-0286), plus a single-surface fallthrough workaround (ADR-0289) solely because Overlay was disabled by default.

This split created structural debt across three crates:
- `tessera-composite::presentation` duplicated the same scene-blocking booleans across `ScanoutSceneFacts`, `OverlaySceneFacts`, and `UnderlaySceneFacts`, and shoehorned underlay placement into `OverlayPlacement { underlay: bool, primary_zpos }`.
- `tessera-platform::drm` carried two separate policy booleans (`overlay_offload_enabled`, `underlay_offload_enabled`) and separate plane-policy wiring.
- `tessera::runtime` tracked a single global `overlay_state: OverlayState` instead of per-output plane assignments, and gated Overlay off even when hardware cannot support `zpos < primary` for Underlay (leaving windowed single-surface clients stuck in `RGBA16F` GPU composition).

## Decision Drivers

- **KISS & Occam's Razor**: Direct Scanout, Overlay, Underlay, and Composite are not four architectures — they are four outcomes of one per-output KMS plane assignment problem.
- **Zero-GPU by default**: Every hardware-proven bypass (`DirectScanout` → `Overlay` → `Underlay`) should be active by default, protected by strict scene-occlusion / chrome-overlap / glass-veto rules and per-commit atomic `TEST_ONLY` proof + rejection memoization.
- **Break clean**: Replace the two legacy environment-variable policy gates (`TESSERA_OVERLAY_OFFLOAD`, `TESSERA_UNDERLAY_OFFLOAD`) with one clean `PresentationPolicy` controlled by a single diagnostic override (`TESSERA_PRESENTATION_MODE=auto|composite`).
- **Clear separation of concerns**:
  - `tessera-composite::presentation`: pure per-output plane planning (`OutputSceneBlockers`, `PresentationPolicy`, `OutputPlanePlan`, `PerOutputPlaneState`).
  - `tessera-platform::drm`: unified plane discovery, policy enforcement, and atomic `TEST_ONLY` + commit execution.
  - `tessera::runtime`: thin orchestration — observe once, plan per output, invoke GPU renderer only when Primary needs repaint, and commit.

## Decision Outcome

1. **Unified `PresentationPolicy` (all bypasses enabled by default)**:
   - `PresentationPolicy::Auto` (default): enables `DirectScanout`, `Overlay` (above Primary), and `Underlay` (below Primary with hole-punching) in strict priority order.
   - `PresentationPolicy::CompositeOnly`: disables all hardware plane bypasses for debugging/bisection.
   - Configured solely via `TESSERA_PRESENTATION_MODE` (`auto` default, `composite` for composite-only). The legacy `TESSERA_OVERLAY_OFFLOAD` and `TESSERA_UNDERLAY_OFFLOAD` gates are removed cleanly.

2. **Unified `OutputSceneBlockers` & `OutputPlanePlan` in `tessera-composite::presentation`**:
   - Common scene blockers (`session_locked`, `capture_pending`, `screenshot_freeze`, `transition_pending`, `overview_active`, `window_switcher_active`, `mirror_present`) are evaluated once in `OutputSceneBlockers` instead of duplicated across three structs.
   - A single `PerOutputPlaneState` (`BTreeMap<String, OverlayPlacement>` keyed by output connector) replaces the single global `OverlayState` in `CompositorRuntime`, so multi-output sessions maintain independent plane assignments per CRTC.
   - Priority order per output:
     1. `DirectScanout` (full-output opaque single dmabuf, zero GPU).
     2. `Overlay` (topmost opaque single-surface dmabuf above Primary, no chrome/software-cursor overlap, zero GPU on steady-state buffer swaps).
     3. `Underlay` (opaque video/active dmabuf below alpha Primary with hole-punching and backdrop-blur veto, zero GPU on steady-state buffer swaps).
     4. `Composite` (fail-closed GPU composition via Optics).

3. **Unified plane policy in `tessera-platform`**:
   - `Host::set_presentation_policy(PresentationPolicy)` replaces `Host::set_overlay_offload_enabled` and `Host::set_underlay_offload_enabled`.
   - `OverlayPlaneAllocation` stores a single `PresentationPolicy`; `allows_overlay()` and `allows_underlay()` derive directly from it.

### Invariants & Behavioral Boundaries

- `[INV-ARCH-174] Single Presentation Policy and Per-Output Plane Ownership.`
  Every physical output owns its own active plane assignment (`PerOutputPlaneState`), planned from one shared `OutputSceneBlockers` snapshot and one `PresentationPolicy` (default `Auto`). No bypass plane may be committed without passing atomic `TEST_ONLY`, and any rejection memoizes once and fails closed to the next lower tier (`DirectScanout` → `Overlay` → `Underlay` → `Composite`).

## Rejected Alternatives & Negative Knowledge

### Keep `TESSERA_OVERLAY_OFFLOAD=1` off by default and rely on ADR-0289 Underlay fallthrough
- **Why considered**: Avoided exposing Overlay before manual runbook sign-off.
- **Why rejected**: Hardware whose Primary plane has a fixed `zpos = 0` cannot place an underlay below Primary at all, leaving windowed video/browsers permanently in `RGBA16F` composition. Keeping two separate policy gates also forced ad-hoc fallthrough special cases between `overlay.rs` and `underlay.rs`.

## Consequences

### Positive
- Windowed topmost opaque single-surface clients (browsers, video players, games) can hit zero-GPU Overlay offload by default even on hardware without underlay `zpos` support.
- One policy enum, one environment variable (`TESSERA_PRESENTATION_MODE`), one shared blocker struct, and per-output plane tracking eliminate structural duplication across `tessera-composite`, `tessera-platform`, and `tessera`.
- Multi-output sessions no longer fight over one global `overlay_state`.

### Negative / Trade-offs
- `TESSERA_OVERLAY_OFFLOAD` and `TESSERA_UNDERLAY_OFFLOAD` are removed (clean break). Operators who previously disabled underlay or enabled overlay now use `TESSERA_PRESENTATION_MODE=composite` (or default `auto`).
- Overlay offload is exercised by default on real KMS drivers; driver refusals remain bounded by per-commit `TEST_ONLY` + `OverlayRejectionMemo` and fail closed to Underlay / Composite.
