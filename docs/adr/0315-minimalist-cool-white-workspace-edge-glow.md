---
id: ADR-0315
title: "Minimalist Cool-White Workspace Perimeter Glow on Primary Composition"
status: accepted
date: 2026-12-16
scope: material/shaders, composite/presentation, runtime/presentation
superseded_by: null
negative_knowledge: true
---

# 0315. Minimalist Cool-White Workspace Perimeter Glow on Primary Composition

- Status: Accepted
- Date: 2026-12-16
- Deciders: Tessera Maintainers
- Related: [ADR-0262](0262-tessera-owns-backdrop-materials-scene-runtime-and-chrome-glyphs.md), [ADR-0291](0291-unified-per-output-plane-assignment-and-default-bypass.md), [ADR-0313](0313-privacy-indicator-outranks-every-presentation.md), [ADR-0314](0314-aux-plane-roles-and-explicit-chrome-layering.md)

---

## Context and Problem Statement

When an Agent Interaction Domain (such as an MCP computer-use session) is
actively operating on the desktop, the human observer needs an unmistakable,
compositor-trusted peripheral cue that the workspace is under active automated
control — without cluttering client windows, stealing input, or leaking visual
artifacts into the Agent's own directed observation frames.

Running a full-screen animated shader overlay naively would waste VRAM, touch
100% of screen pixels every frame, and collide with hardware auxiliary-plane
bypasses (`AbovePrimary` / `DirectScanout`), where a topmost client window
could occlude the trusted perimeter cue.

## Decision Drivers

- **Minimalist cool-white visual identity**: crisp ice-white architectural
  hairline rim + smooth glacier-white exponential inner bloom, free of 8-bit
  banding (IGN dithering) and respectful of `reduced_motion`.
- **Primary-first trust & z-order**: while active, hardware plane bypasses
  (`DirectScanout`, `AbovePrimary`, `BelowPrimary`) return cleanly to Primary
  composition (`OutputSceneBlockers::workspace_glow_active`), placing the glow
  above all client windows and shell-panel chrome, yet strictly below
  compositor-trusted chrome (`PrivacyIndicator`, security prompts, screenshot
  freeze).
- **Zero interior GPU/VRAM waste**: evaluate only four disjoint border strips
  packed into two compact slabs (`horiz` top/bottom and `vert` left/right),
  reporting only those four rectangles as frame damage.
- **Observation isolation**: directed Agent captures render client surfaces
  directly and never include the perimeter glow.

## Considered Options

- Full-screen RGBA8/RGBA16F overlay image dispatched over 100% of pixels.
- Dedicated hardware `AuxPlane` above Primary for the glow.
- **Four-strip Slang compute shader (`workspace_glow.comp.slang`) composited on Primary with `OutputSceneBlockers::workspace_glow_active`**, chosen.

## Decision Outcome

Chosen option: **Four-strip Slang compute shader composited on Primary**.

1. **Shader & Filter (`tessera-material`)**:
   - `shaders/workspace_glow.comp.slang` evaluates an analytic rounded-rectangle
     inward SDF in full physical output coordinates across four disjoint border
     strips (top, bottom, left-between, right-between), eliminating corner
     seams and double-blending.
   - `WorkspaceGlowFilter` packs the four strips into two compact slabs
     (`horiz`: `W x 2*band`, `vert`: `2*band x (H - 2*band)`), reducing VRAM by
     ~18x at 4K compared to a full-output image and leaving >90% of interior
     pixels untouched by compute and fragment stages.
2. **Plane Policy (`tessera-composite`)**:
   - `OutputSceneBlockers::workspace_glow_active` (with dedicated rejection
     reason `WorkspaceGlow` across scanout, overlay, and underlay planners)
     returns presentation to Primary whenever the glow is visible, preventing
     any `AbovePrimary` client window from occluding the trusted perimeter cue.
3. **Runtime Integration (`tessera`)**:
   - `WorkspaceGlowState` tracks smooth fade-in (220 ms), fade-out (300 ms),
     transient action pulse (450 ms decay on Agent activity), `reduced_motion`
     quiescence (zero periodic wakeups once settled), and exact four-strip
     damage rects.
   - Drawn on Primary immediately after `draw_shell_panel` and before
     `self.shell.submit`, so it sits above all windows and shell-panel chrome
     while `PrivacyIndicator` and compositor consent prompts remain above it.

### Invariants & Behavioral Boundaries

- `[INV-ARCH-177] Four-Strip Perimeter Locality`: `WorkspaceGlowFilter` and
  `WorkspaceGlowState::damage_rects` cover only the four disjoint border
  strips; interior pixels are never allocated, dispatched, blended, or damaged.
- `[INV-ARCH-178] Primary-Only Trust Boundary While Glowing`: While
  `WorkspaceGlowState::is_visible()` holds, `OutputSceneBlockers::workspace_glow_active`
  disqualifies hardware plane bypasses so no client plane can occlude the
  perimeter indicator; once faded out, bypasses resume with zero residual cost.

## Rejected Alternatives & Negative Knowledge

### Dedicated hardware `AuxPlane` above Primary
- **Why considered**: Avoids breaking `DirectScanout` while glowing.
- **Why rejected**: Competes for scarce CRTC overlay planes (often 1 per
  output), forces the display engine to scan out a full-screen transparent
  buffer (wasting memory bandwidth on 90%+ transparent interior pixels), and
  risks occluding `PrivacyIndicator` rendered on Primary.

### Full-screen single-pass compute image
- **Why considered**: Simpler single-quad draw.
- **Why rejected**: Allocates ~33 MiB per slot at 4K and forces full-screen
  compute dispatch and full-screen alpha blending over every interior pixel.

## Consequences

### Positive
- Crisp, zero-banding minimalist cool-white visual cue with ~1.8 MiB VRAM at 4K
  and four-strip partial damage.
- Zero idle cost (lazy filter creation, zero wakeups when inactive or settled
  under `reduced_motion`).
- Natural observation isolation: AI captures never see the glow.

### Negative / Trade-offs
- Hardware plane bypasses (`DirectScanout` / `AbovePrimary` / `BelowPrimary`)
  pause while an Agent Interaction Domain is actively driving the desktop,
  resuming automatically once the Agent pauses or completes.
