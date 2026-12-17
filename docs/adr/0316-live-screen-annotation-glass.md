---
id: ADR-0316
title: "Live Screen Annotation Glass (Destroyed / Editing / Pinned) on Primary Composition"
status: accepted
date: 2026-12-16
scope: desktop/keybind, shell/chrome, composite/presentation, runtime/rendering
superseded_by: null
negative_knowledge: true
---

# 0316. Live Screen Annotation Glass (Destroyed / Editing / Pinned) on Primary Composition

- Status: Accepted
- Date: 2026-12-16
- Deciders: Tessera Maintainers
- Related: [ADR-0291](0291-unified-per-output-plane-assignment-and-default-bypass.md), [ADR-0313](0313-privacy-indicator-outranks-every-presentation.md), [ADR-0314](0314-aux-plane-roles-and-explicit-chrome-layering.md), [ADR-0315](0315-minimalist-cool-white-workspace-edge-glow.md)

---

## Context and Problem Statement

Presenters, reviewers, and educators frequently need to draw freehand strokes,
arrows, rectangles, highlights, and text callouts directly over a **live**
desktop without freezing the underlying windows (unlike `ScreenshotSelector`),
and then exit editing while keeping their annotations visible on top so they
can continue clicking, scrolling, and interacting with underlying applications
until they explicitly destroy the annotation canvas.

Additionally, clearing the canvas must only erase drawn content without
destroying the annotation session itself.

## Decision Drivers

- **Non-freezing live overlay**: underlying windows, videos, and animations
  continue rendering uninterrupted.
- **Explicit three-state lifecycle**: `Destroyed` (zero cost, bypasses
  enabled), `Editing` (captures pointer/keyboard, shows minimalist floating
  toolbar), and `Pinned` (annotations persist on screen, toolbar hides, input
  passes 100% through to underlying windows).
- **Clear != Destroy**: clearing erases strokes/text (and is undoable) while
  keeping the canvas alive in its current active state; only explicit
  `Destroy` tears down the canvas and restores hardware plane bypasses.
- **Primary-first compositing & z-order**: active annotations stay on Primary
  (`OutputSceneBlockers::annotation_active`) so screen recordings/casts capture
  them, no `AbovePrimary` client window can occlude them, and `PrivacyIndicator`
  / security consent prompts remain strictly above them.

## Considered Options

- Reuse `ScreenshotSelector`'s frozen snapshot model.
- Implement annotation as a separate Wayland layer-shell client.
- **Compositor-owned `ScreenAnnotation` (`ChromeLayer::Annotation`) with native `optics-gfx` vector stroke rendering on Primary**, chosen.

## Decision Outcome

Chosen option: **Compositor-owned `ScreenAnnotation` (`ChromeLayer::Annotation`) on Primary**.

1. **Keybind actions (`tessera-desktop`)**:
   - `Action::ToggleAnnotation` (`Super+Shift+A` default): `Destroyed -> Editing`,
     `Editing <-> Pinned`.
   - `Action::ClearAnnotation` (`Super+Shift+BackSpace` default; `Ctrl+L` in
     `Editing`): clears strokes and text without destroying the canvas.
   - `Action::DestroyAnnotation` (`Super+Ctrl+Shift+A` default): tears down the
     canvas and returns to `Destroyed`.
   - All three actions remain reachable during keyboard capture so users can
     always exit editing, clear, or destroy the canvas.
2. **State machine & UI (`tessera-shell::ScreenAnnotation`)**:
   - Occupies `ChromeLayer::Annotation` (above desktop `Decoration`, below
     `Modal`, `Exclusive`, and `Privacy`).
   - Supports Pen, Highlighter, Arrow, Rectangle, and inline Text tools, a
     5-color high-contrast palette, full Undo/Redo (including undoable Clear),
     and `Escape` in `Editing` to commit active text or transition to `Pinned`
     passthrough mode.
   - In `Pinned`, `captures_pointer` and `captures_keyboard` both return
     `false` while `requires_composition` and `annotation_active` remain `true`.
3. **Native GPU vector rendering & plane policy (`tessera-composite` & `tessera`)**:
   - `OutputSceneBlockers::annotation_active` (with reject reason `Annotation`
     across scanout, overlay, and underlay planners) returns presentation to
     Primary whenever the canvas is `Editing` or `Pinned`, and automatically
     re-enables hardware bypasses on `Destroy`.
   - `draw_annotation_strokes` renders committed and live vector paths natively
     on the Primary `optics-gfx` canvas with quadratic Bézier midpoint
     smoothing, round caps/joins, arrowheads, and HiDPI scaling, positioned
     after `draw_shell_panel` and before `self.shell.submit`.

### Invariants & Behavioral Boundaries

- `[INV-ARCH-179] Annotation Three-State Isolation`: `Destroyed` imposes zero
  composition cost and zero plane blockers; `Pinned` keeps marks visible on
  Primary while passing 100% of pointer and keyboard input through to
  underlying clients; `Clear` never transitions an active canvas to `Destroyed`.

## Rejected Alternatives & Negative Knowledge

### Frozen screenshot-style canvas
- **Why considered**: Reuses `screenshot_freeze`.
- **Why rejected**: Freezes underlying windows and prevents live interaction
  while annotations remain visible.

### External Wayland client
- **Why considered**: Keeps UI out of the compositor process.
- **Why rejected**: Cannot guarantee compositor-level `ChromeLayer` ordering
  below `PrivacyIndicator` and consent modals, nor atomic coordination with
  `OutputSceneBlockers` and `Super+Shift+A` keybind routing.

## Consequences

### Positive
- Smooth, zero-freeze live presentation annotations with instant click-through
  pinning, undoable clear, and clean Primary recording visibility.
- Zero runtime cost when `Destroyed`.

### Negative / Trade-offs
- Hardware plane bypasses (`DirectScanout` / `AbovePrimary` / `BelowPrimary`)
  pause while the annotation canvas exists (`Editing` or `Pinned`), resuming
  automatically upon `Destroy`.
