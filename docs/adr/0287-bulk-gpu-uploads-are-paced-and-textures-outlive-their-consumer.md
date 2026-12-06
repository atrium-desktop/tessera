---
id: ADR-0287
title: "Bulk GPU uploads are paced across frames so no single frame carries the whole set"
status: accepted
date: 2026-12-06
scope: tessera, tessera-launch-services, tessera-shell
superseded_by: null
negative_knowledge: true
---

# 0287. Bulk GPU Uploads Are Paced, and a Published Texture Outlives Its Consumer

- Status: Accepted
- Date: 2026-12-06
- Deciders: Tessera Maintainers
- Related: [ADR-0207](0207-compositor-dbus-isolation-and-prebaked-cursor-strategy.md), [ADR-0210](0210-performance-core-affinity-allocation-zero-copy-strided-uploads-and-quiescent-lens-lifecycle.md)

---

## Context and Problem Statement

The desktop stuttered periodically — a visible hitch on roughly a
thirty-second cadence, reproducible by leaving the session idle.

The application rescan already decoded every `.desktop` icon on a worker thread
(ADR-0207), which removed the file I/O and the rasterization from the frame
loop. The **GPU upload** stayed: one iteration built every icon texture the
desktop owns, in a single `for` loop over the decoded set. A catalog of a few
hundred entries meant a few hundred `vkCreateImage` + staged-copy operations on
one frame, on the frame thread, every rescan interval.

That is the defect this record fixes, and it is the only one. An earlier draft
of this ADR claimed the *publish order* was also broken — that dropping the old
cache after `set_app_catalog` freed textures components still pointed at. That
claim was wrong and has been removed: `IconSet` is documented as "components
only dereference handles from the most recently pushed set", and
`Shell::set_app_catalog` pushes to every component synchronously before the
caller drops the previous cache. The old order was correct, and no part of the
decision below depends on it being otherwise.

## Decision

**A bulk upload is a plan with a per-frame budget, and a cache becomes visible
only in the step that also publishes the catalog naming it.**

1. `IconUpload` owns a decoded set, a private `IconCache` under construction, and
   a cursor. `next_batch(budget)` is pure: it returns the next contiguous,
   non-overlapping range and nothing else, so the stepping policy is unit-tested
   without a GPU.
2. `ICONS_PER_FRAME` bounds a frame's icon cost to a low single-digit
   millisecond budget even on a slow driver, while a worst-case catalog settles
   within a second or two of frames.
3. The in-flight plan's cache is **private**. `CompositorRuntime::icon_upload`
   is the only thing that may replace `CompositorRuntime::icon_cache`, and it
   does so in `advance_icon_upload`, in the same step that pushes the catalog:
   the new textures become visible exactly when the catalog that names them does.
4. A rescan that resolves an identical catalog drops its decoded set without
   uploading anything. Rebuilding identical textures was the other half of the
   same waste.

`IconCache::upload_range` is the single place a texture is created and keyed, so
the map's precedence rule (HUD symbols overwrite, application icons keep the
first key to claim a texture) exists once.

## Consequences

### Positive
- The periodic stutter is gone: no frame carries more than `ICONS_PER_FRAME`
  uploads.
- The invariant "a published texture is only ever freed after the catalog that
  named it has been replaced everywhere" is now structural rather than a
  comment: the plan owns the cache, and the publish moves both.
- The upload total is unchanged; only its distribution is. A rescan that changes
  nothing costs nothing.

### Negative / Trade-offs
- The dock shows the previous icon set for as long as the upload takes. That is
  deliberate: the old catalog is still a correct description of the same
  applications, so stale-by-one-second icons are strictly better than a stutter.
- One more piece of state (`icon_upload` + a pending catalog) to keep coherent
  across a rescan that arrives mid-upload. A `pending_catalog` without its plan
  is dropped with a warning rather than published, because publishing textures
  no catalog names would be the one way to regress the lifetime rule.
- A multi-step upload keeps the decoded bitmap set resident for the duration of
  the upload, rather than for one frame.
- The upload only advances on a frame iteration. On a fully idle session the
  loop already wakes once a second for maintenance, so the set lands within a
  few seconds; it is not driven by a dedicated timer.
