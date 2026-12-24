---
id: ADR-0236
title: "Overlay Placement Is a Pure State Machine, Not Runtime Ad-Hoc Branching"
status: accepted
date: 2026-11-13
scope: composite/presentation, runtime/presentation
superseded_by: null
negative_knowledge: true
---

# 0236. Overlay Placement Is a Pure State Machine, Not Runtime Ad-Hoc Branching

- Status: Accepted
- Date: 2026-11-13
- Deciders: Tessera Architecture Working Group
- Consulted: `crates/tessera-composite` (overlay/presentation values), `crates/tessera` (frame orchestration)
- Amends: [ADR-0235](0235-overlay-offload-is-a-topmost-opaque-single-surface-candidate.md)
- Amended by: [ADR-0314](0314-aux-plane-roles-and-explicit-chrome-layering.md) — `OverlayPlacement` / `OverlayState` / `OverlayChange` become `AuxPlanePlacement` / `AuxPlaneState` / `AuxPlaneChange` with `AuxPlaneRole`

---

- Amended by [ADR-0343](0343-video-plane-assignment.md) for topmost video children, exact surface identity and per-output ownership.

## Context and Problem Statement

The first overlay presentation path grew inside `render_and_present` as ad-hoc
comparisons:

- `active_overlay: Option<ActiveOverlay>`;
- `same_placement()` implemented on the runtime type;
- inline `match` arms deciding activate/update/replace/deactivate;
- inline `damage = Full` and logging in the same branch.

That made the most failure-prone part of the feature — the transition from a
stable plan to a new buffer, a different window, or no overlay — impossible to
test without a full compositor, GPU, and DRM session. It also let presentation
orchestration own policy that belongs to the overlay layer.

## Decision Drivers

- Buffer-only updates and placement changes have different Primary-damage
  contracts and must be distinguishable by tests.
- Rejected plans must never become active state.
- The transition policy must be testable without KMS or a renderer.
- The runtime should react to a transition, not compute it.

## Decision Outcome

### 1. Pure placement value

`AuxPlanePlacement` identifies the window, surface, output connector,
physical target, plane role and both z positions. Surface identity persists
across commits. Buffer ID and generation are independent of placement.

### 2. Pure state machine

`PerOutputPlaneState` owns committed placements. Its auxiliary reconciliation
calls `AuxPlaneChange::between` to distinguish absence, activation, update,
replacement and deactivation. Activation, replacement and deactivation
require Primary repaint.

### 3. Runtime reactions

The runtime submits the accepted placement, applies transition damage and
records the result. Both primary and auxiliary ownership live in the same
per-output map.

## Invariants & Behavioral Boundaries

- `[INV-ARCH-130] Placement Identity Excludes Buffer Generation.` A new buffer
  on the same surface is `Updated`. Changing surface identity is `Replaced`
  even at the same coordinates. **Enforcement:**
  `test_inv_arch_130_placement_identity_excludes_buffer_generation`.
- `[INV-ARCH-131] Buffer-Only Overlay Updates Do Not Damage Primary.` Only the
  overlay plane's pixels change; `requires_primary_repaint()` must be false.
  **Enforcement:**
  `test_inv_arch_131_buffer_only_updates_do_not_damage_primary`.
- `[INV-ARCH-132] Placement Transitions Damage Primary.` Activated, Replaced,
  and Deactivated transitions require a full Primary repaint in the first
  presentation path. **Enforcement:**
  `test_inv_arch_132_placement_transitions_damage_primary`.
- `[INV-ARCH-133] A Rejected Plan Never Enters Overlay State.`
  `AuxPlanePlacement::from_plan` returns `None` for any rejected plan.
  **Enforcement:** `test_inv_arch_133_rejected_plan_never_enters_overlay_state`.

## Rejected Alternatives & Negative Knowledge

### Keep `active_overlay` and inline comparison in the runtime

- **Why considered**: It was already written and worked for the happy path.
- **Why rejected**: It is untestable without a full compositor and duplicates
  the placement identity in two places. The first bug (treating a new buffer as
  a full transition) would force a Primary repaint on every video frame.

### Put the state machine in the backend

- **Why considered**: The backend owns plane state.
- **Why rejected**: The backend must not own candidate policy or scene damage.
  It receives a placement only after policy acceptance.

### Equating surface identity with buffer generation

The original decision conflated these values. Reusing a rectangle for a
different sibling changes the excluded draw. Repainting on every buffer
swap would defeat steady-state offload. ADR-0343 separates both cases.

## Consequences

### Positive

- Overlay transitions are unit-testable and property-testable in
  `tessera-composite`.
- The runtime has one transition call instead of four inline branches.
- Buffer-only updates and layout changes have one explicit contract.
- A rejected plan cannot contaminate active state.

### Negative / Trade-offs

- The first presentation path still repaints Primary on placement transitions
  even when a narrower old/new rectangle would suffice; `overlay_transition_damage`
  remains the follow-up optimization.
- The runtime still owns the decision to enable overlay and the full-redraw
  response; the state machine owns only placement transitions.

## Implementation Notes

- `crates/tessera-composite/src/presentation/overlay.rs` owns
  `AuxPlanePlacement` and `AuxPlaneChange`. The per-output state lives in
  `crates/tessera-composite/src/presentation/plan.rs`.
- `crates/tessera/src/runtime/presentation/bypass.rs` reconciles the accepted plan and
  reacts to `requires_primary_repaint()`.
- Unit tests cover activation, buffer-only update, replacement, deactivation,
  rejected-plan filtering, and the repaint contract.
- A `proptest` property asserts that any accepted `OverlayPlan` satisfies every
  candidate invariant.
- `tests/integration/composite_overlay.rs` repeats the critical
  transitions through the public presentation boundary, so a breaking API
  change fails as an integration test rather than only a module-private unit
  test.
