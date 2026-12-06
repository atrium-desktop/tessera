---
id: ADR-0288
title: "An over-capacity damage set degrades to covering row bands, not to the bounding box of everything"
status: accepted
date: 2026-12-06
scope: tessera-composite, tessera
superseded_by: null
negative_knowledge: true
---

# 0288. An Over-Capacity Damage Set Degrades to Covering Row Bands

- Status: Accepted
- Date: 2026-12-06
- Deciders: Tessera Maintainers
- Amends: [ADR-0203](0203-damage-is-a-placement-mapped-rectangle.md)
- Related: [ADR-0224](0224-a-pass-scope-is-the-damage-set.md)

---

## Context and Problem Statement

`normalize_damage_rects` bounds a frame's damage set at 64 rectangles, because
that is what the engine can carry (`OPTICS_GFX_DAMAGE_CAPACITY`). Above the cap
it returned the single bounding box of the whole input.

Correctness was never in question: the bounding box covers every input pixel.
The cost was, and it was invisible. The realistic shape of a frame's damage is a
top chrome band, a bottom dock band, and a scattering of small client rects. The
bounding box of a top band and a bottom band is **the entire output**. So at
precisely the moment the frame was busiest — many small regions changing at
once — localization collapsed and the frame became a full-output repaint: the
16F working-space round trip, the encode, and every full-target pass that
ADR-0149 and ADR-0224 were built to avoid. Nothing logged it, because "over
capacity" is a normal-looking degradation rather than an error.

The second defect was structural and nearly shipped in this very change: the
overflow fallback was being fed the *partial* `disjoint` decomposition instead
of the original input, so a frame that overflowed mid-request would have lost
every rect it had not processed yet — the exact stale-pixel failure the comment
above the function warns about. A test caught it.

## Decision

**An over-capacity set degrades in shape, never in coverage.**

1. Both fallbacks read `original`, the whole filtered input, never the partial
   decomposition. Coverage is bounded by construction.
2. The fallback groups rects into **row bands**: a rect joins every band it
   overlaps vertically, and each band is the exact union of its members. Two
   vertically separated areas therefore stay separated — the top chrome band and
   the bottom dock remain two strips instead of one output-sized box.
3. If even the row bands exceed the capacity, bands are bucketed into
   equal-count groups, each group's union still covering its members exactly.
   The result is always `<= MAX_FRAME_DAMAGE_RECTS`.
4. The non-overflow path is untouched: already-disjoint input is returned
   unchanged, in canonical order, and pays nothing for the fallback.

## Consequences

### Positive
- A busy frame stays localized. The worst case is a handful of strips whose
  union is the output, not one rect that *is* the output.
- Coverage is exact in every path, and the invariant is now pinned by tests that
  assert both coverage and capacity rather than a specific rect count.

### Negative / Trade-offs
- The fallback costs one sort over the input (only on the over-capacity path,
  which is already the expensive case) and the result is a *superset* of the
  damage inside each band. That is the deliberate direction: over-covering costs
  one larger blit, under-covering leaves stale pixels forever.
- The old test asserted `len() == 1` for overflow. Its intent — cover the whole
  input, do not degrade to a prefix — was kept; the assertion it made about the
  *strategy* was replaced, because the strategy was the defect.
