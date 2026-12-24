---
id: ADR-0314
title: "Auxiliary Plane Roles (AbovePrimary / BelowPrimary) and Explicit Shell ChromeLayer Z-Order"
status: accepted
date: 2026-12-16
scope: platform/drm, composite/presentation, shell/chrome
superseded_by: null
negative_knowledge: true
---

# 0314. Auxiliary Plane Roles (AbovePrimary / BelowPrimary) and Explicit Shell ChromeLayer Z-Order

- Status: Accepted
- Date: 2026-12-16
- Deciders: Tessera Maintainers
- Amends: [ADR-0021](0021-chrome-component-trait.md) (`Chrome` gains an explicit `ChromeLayer` z-order contract enforced by `Shell::add`), [ADR-0236](0236-overlay-placement-is-a-pure-state-machine.md) (`OverlayPlacement` / `OverlayState` / `OverlayChange` become position-neutral `AuxPlanePlacement` / `AuxPlaneState` / `AuxPlaneChange` with `AuxPlaneRole`), [ADR-0291](0291-unified-per-output-plane-assignment-and-default-bypass.md) (`OutputPlaneAssignment` separates `AbovePrimary` and `BelowPrimary` roles over hardware auxiliary planes)
- Related: [ADR-0234](0234-output-layers-are-plane-allocation-contracts-not-scene-layers.md), [ADR-0235](0235-overlay-offload-is-a-topmost-opaque-single-surface-candidate.md), [ADR-0277](0277-subsurface-video-underlay-with-primary-hole-punching.md), [ADR-0313](0313-privacy-indicator-outranks-every-presentation.md)

---

- Amended by [ADR-0343](0343-video-plane-assignment.md) for topmost video children, exact surface identity and per-output ownership.

## Context and Problem Statement

Two distinct naming and ordering ambiguities had accumulated across the
presentation and shell layers:

1. **Three-way overload of the word "overlay"**:
   - In Linux DRM/KMS (`tessera-platform`), `DRM_PLANE_TYPE_OVERLAY` is the
     hardware resource pool for any non-Primary, non-Cursor plane — regardless
     of whether its `zpos` places it above or below Primary.
   - In `tessera-composite`, `OverlayPlacement` carried `underlay: bool`,
     meaning an "overlay" placement could paradoxically represent a below-Primary
     underlay.
   - In `tessera-shell`, UI floating surfaces were also informally called
     overlays.

2. **Implicit `Shell::add` registration order for Chrome `z-order`**:
   - `tessera-shell` previously stacked components solely by the order in which
     `Shell::add` was called in `crates/tessera/src/runtime.rs` and
     `crates/tessera-shell-client/src/app.rs`, relying on comments and modal
     exclusion booleans to keep `PrivacyIndicator` above `WindowSwitcher`,
     `AgentFeedback` above `ControlledWindowGuard`, etc.
   - As coexisting full-output chrome layers are added (such as live screen
     annotation glass and workspace-level ambient Agent feedback), implicit
     registration order is fragile and cannot express stacking intent at the
     type level.

## Decision Drivers

- Separate **hardware plane resources** from **compositor placement roles** and
  **shell UI stacking layers** so each layer has an unambiguous vocabulary.
- Eliminate contradictory representations such as `OverlayPlacement { underlay: true }`.
- Make Chrome stacking order a first-class, compiler-checked contract on
  `Chrome` rather than an implicit side effect of `Shell::add` call order.
- Preserve wire compatibility on `tessera-protocol` telemetry (`overlay` and
  `underlay` frame-path counters remain unchanged).

## Considered Options

- Keep `OverlayPlane*` and `OverlayPlacement { underlay: bool }` and rely on
  documentation comments.
- Introduce arbitrary numeric `z_index: i32` on `Chrome`.
- **Separate three layer vocabularies (`AuxPlane`, `AuxPlaneRole::{AbovePrimary, BelowPrimary}`, and semantic `ChromeLayer` enum)**, chosen.

## Decision Outcome

Chosen option: **Three distinct, non-overlapping vocabularies across the stack**:

1. **Hardware KMS resource layer (`tessera-platform`)**:
   - Position-neutral hardware planes (`DRM_PLANE_TYPE_OVERLAY`) are named
     **Auxiliary Planes**: `AuxPlaneInfo`, `AuxPlaneFormatInfo`,
     `AuxPlaneCapabilities`, `AuxPlaneProperties`, `AuxPlaneAllocation`,
     `AuxPlaneRequest`, exposed via `Host::aux_planes()` /
     `DrmHost::aux_planes()`.
2. **Compositor plane placement layer (`tessera-composite`)**:
   - `AuxPlaneRole::{AbovePrimary, BelowPrimary}` explicitly encodes whether
     the compositor positions an auxiliary plane above an opaque Primary
     (Overlay) or below an alpha hole-punched Primary (Underlay).
   - `AuxPlanePlacement`, `AuxPlaneFacts`, `AuxPlaneState`, `AuxPlaneChange`,
     and `aux_plane_transition_damage` replace `OverlayPlacement { underlay: bool }`
     and its companion state types.
   - `OutputPlaneAssignment` resolves per output in strict priority order:
     `DirectScanout` -> `AbovePrimary(AuxPlanePlacement)` ->
     `BelowPrimary(AuxPlanePlacement)` -> `Composite`.
3. **Shell UI stacking layer (`tessera-shell`)**:
   - `ChromeLayer` defines seven ordered semantic bands from bottom to top:
     `WindowGuard < AmbientFeedback < Decoration < Annotation < Modal < Exclusive < Privacy`.
   - `Chrome::layer(&self) -> ChromeLayer` defaults to `ChromeLayer::Decoration`.
   - `Shell::add` stably inserts components by ascending `ChromeLayer`, so
     rendering (bottom-to-top) and topmost input ownership (`rposition`,
     top-to-bottom) follow `ChromeLayer` regardless of registration order.

### Invariants & Behavioral Boundaries

- `[INV-ARCH-175] Auxiliary-Plane Vocabulary Separation`: Hardware plane
  inventory types in `tessera-platform` use `AuxPlane*` without encoding
  above/below direction; `tessera-composite` encodes direction exclusively via
  `AuxPlaneRole::{AbovePrimary, BelowPrimary}` and `OutputPlaneAssignment`.
- `[INV-ARCH-176] Explicit ChromeLayer Stacking`: `Shell::add` stably sorts
  registered `Chrome` components by ascending `Chrome::layer()`. Within the
  same `ChromeLayer`, registration order is preserved. `PrivacyIndicator`
  occupies `ChromeLayer::Privacy` and cannot be occluded by lower layers.

## Rejected Alternatives & Negative Knowledge

### Arbitrary `z_index: i32` on `Chrome`
- **Why considered**: Common in web/UI toolkits and superficially flexible.
- **Why rejected**: Unbounded integers invite magic numbers (`999`, `9999`),
  cannot be exhaustively matched, and obscure semantic trust boundaries (such
  as why `Privacy` must always outrank `Exclusive` and `Modal`).

### Renaming `tessera-protocol` telemetry counters
- **Why considered**: Total uniformity down to wire JSON.
- **Why rejected**: `tessera-protocol` is the versioned external compatibility
  boundary; `overlay` and `underlay` remain clear, standard wire names for
  `AbovePrimary` and `BelowPrimary` frame-path counts.

## Consequences

### Positive
- Eliminates the `OverlayPlacement { underlay: true }` contradiction.
- Makes adding future coexisting layers (`ChromeLayer::Annotation`,
  workspace-level `ChromeLayer::AmbientFeedback`) safe and order-independent.
- Keeps hardware plane terminology aligned with mutable `zpos` capabilities.

### Negative / Trade-offs
- Existing ADRs written before ADR-0314 still refer to historical names
  (`OverlayPlacement`, `OverlayPlaneInfo`), which is expected for immutable
  historical records and bridged by this ADR's `Amends` header.
