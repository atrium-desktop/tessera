---
id: ADR-0284
title: "Window state is observed once per frame and diffed into facts, and each consumer asks its own question"
status: accepted
date: 2026-12-05
scope: tessera-wayland, tessera-desktop, tessera-shell, tessera, presentation
superseded_by: null
negative_knowledge: true
---

# 0284. Window State Is Observed Once Per Frame and Diffed Into Facts

- Status: Accepted
- Date: 2026-12-05
- Deciders: Tessera Maintainers
- Related: [ADR-0029](0029-animation-and-effect-policy.md), [ADR-0183](0183-geometric-output-ownership.md), [ADR-0203](0203-damage-is-a-placement-mapped-rectangle.md), [ADR-0217](0217-idle-chrome-does-not-keep-the-frame-clock-and-hover-damage-is-bounded-by-the-component-that-owns-it.md)

---

## Context and Problem Statement

Dragging a window dropped frames. The obvious suspects were checked and
cleared: texture uploads are generation-gated, the shadow filter caches across
pure translations, the cursor takes the composited path during a grab, and
damage is localized rather than full-output. The cost was somewhere none of
those look.

Every consumer of window state derived it independently, and every one of them
reacted to *any* change:

- `Server::windows()` walks the surface table, clones a `Window` per toplevel
  (title and app id `String`s included), and asks the authority layer per
  window. The frame loop called it from the snapshot fan-out, from damage
  assessment, from the presentation-group plan, and again from each render path.
- `windows_filtered` answered "is this parent live?" and "does this root have a
  modal child?" by rescanning the whole surface table per window —
  O(windows × surfaces), which on a browser's subsurface tree is the dominant
  per-frame cost.
- The change signal was a `u64` content hash memoized per millisecond. It hashed
  `position`, so a drag produced a new hash every frame.
- `Shell::set_windows` therefore set `dirty = true` every frame, and
  `build_scene` re-ran layout and display-list capture for the entire chrome
  tree — for a desktop whose chrome had not changed at all.
- The same hash gated the dock's full-width damage band and the IPC
  `WindowsChanged` broadcast, so a drag repainted a screen-wide strip and woke
  every IPC subscriber on every frame.

Two mistakes compounded. The first is **derivation**: one observation was paid
for four to eight times per frame. The second is **granularity**: a single
"something changed" bit cannot express that a window moving is a repaint and a
recompose but not a chrome rebuild and not an IPC event. Consumers that needed a
narrower question had no way to ask it, so they all asked the widest one.

The measurements that made the second mistake visible were already in the tree
as comments — the damage pass, the shadow renderer, and the presentation
planner each explained that a window move must not be treated as a full-output
or a full-rebuild event. The rule existed in prose and was re-derived at every
call site. It needs to be one value.

## Decision Drivers

1. **One observation per frame.** A frame describes one instant; deriving the
   window set twice can produce two different answers inside one frame.
2. **Facts, not consumers.** A change establishes facts ("a rectangle moved",
   "the set changed", "identity changed"). Consumers ask the question they need;
   adding a consumer must not add a field.
3. **The expensive path must be expressible as the cheap one.** "A window moved"
   has to be distinguishable from "the window set changed" at the type level, or
   the next consumer will again ask the widest question.
4. **Testable without a GPU.** The rules are pure functions of values: a table of
   two snapshots and the expected facts, not a running desktop.

## Decision

### 1. `tessera-desktop::window::diff` owns the vocabulary

Pure data and pure functions, no clock and no protocol types:

- `Geometry` — the presented shape of a window (position, extent, hints, layout
  role, visibility, stacking role, the protocol size bits). Deliberately
  excludes title, app id, and `activated`: those change what chrome paints
  without moving a desktop pixel.
- `Change` — the named geometry fields that differ, plus `visual` (identity and
  focus) and `content` (the declared `wp_content_type_v1`). Buffer generations
  are *not* here; they arrive through `SurfaceDamageFrame`.
- `Diff` — every entry between two ordered observations, including presence.
- `Scope` — the three facts a diff can establish: `membership`, `placement`,
  `metadata`. Its questions are the contract:
  - `chrome()` — `membership || metadata`. Chrome draws window identity and
    focus, never a window at its own desktop coordinates, so a drag needs no
    scene rebuild.
  - `ipc_snapshot()` — any change. The mirror must never be stale.
  - `ipc_event()` — `membership || metadata`. A drag changes a number every
    frame; broadcasting at frame rate would make every subscriber poll the
    compositor to learn a value none of them act on.
  - `scene_topology()` — `membership || placement`. Occlusion and presentation
    groups depend on where windows are.
  - `placement_only()` — the drag case, named.

### 2. `tessera-wayland::Derived` is the one observation

`Server::derive_visible_windows` and `derive_all_windows` build the snapshot,
its `Signature` (`membership` / `metadata` / `placement` hashes, deliberately
separate), and the `Diff` against the previous derivation. The composition root
holds one of each per frame and every consumer reads it:

| consumer | asks |
|---|---|
| damage assessment | `scope.metadata` for focus rects, `windows` for placement |
| chrome scene | `scope.chrome()` |
| IPC mirror / event | `scope.ipc_snapshot()` / `scope.ipc_event()` |
| presentation groups | `signature` (placement, membership) |
| renderer, overlays, switcher, previews, lock | the `windows` slice |
| offscreen streams | `signature` (membership, placement) |

The per-millisecond signature memo is deleted. It existed to make repeated
derivations cheap; the derivation is now paid once, so a cache of its answer is
a second source of truth with no remaining caller.

### 3. The derivation indexes the surface table once

`windows_filtered` — the single walk behind both sets — builds two indices per
call instead of scanning per window: a live-surface set for parent resolution,
and the set of roots that own a live mapped non-minimized transient descendant
for `suspended_by_modal`. The latter marks each qualifying toplevel's ancestor
chain, which is the same relation the old per-window search computed, evaluated
once per descendant instead of once per (root, candidate) pair.

### 4. `Shell::set_windows` is gated by identity, not by change

`set_windows(windows, identity_changed, membership_changed)` and the matching
`ChromeUpdate::Windows { .. }` / `AllWindows { .. }` variants carry the facts a
component needs. The shell marks the scene dirty only for identity changes; the
dock rebuilds its running strip only for membership or identity. A snapshot that
only moved is still stored — hit-testing, occlusion, and damage need it — but it
does not invalidate a layout that never depended on it.

### 5. Interactive resize coalesces configures per dispatch pass

The same mistake in protocol form: `apply_interactive_motion` posted an
`xdg_toplevel.configure` for every pointer motion event, so the client rebuilt
its buffer several times per displayed frame. The model size follows every
event (it is what the scene renders and what hit-testing uses); the wire message
is coalesced into `SurfaceRec::pending_configure_size` and flushed once per
`Server::dispatch`, with `finish_interactive` posting the authoritative final
size and clearing anything still queued.

## Consequences

**Positive**

- A window drag no longer rebuilds the chrome scene, re-clones every window
  snapshot several times per frame, re-plans presentation groups, repaints a
  full-width dock band, or broadcasts an IPC event. It repaints the window's own
  swapped rectangle and nothing else.
- The per-frame cost of window state is one surface walk, one clone per window,
  and one diff. Previously it was several walks and several clones, and the
  quadratic part ran per window.
- The rules are testable as tables (`window/diff.rs`, `server/window_set.rs`),
  and the drag case is an assertion (`placement_only`), not a comment.
- Adding a consumer adds an ask, not a field.

**Negative / accepted**

- `Derived` holds an owned `Vec<Window>` per set per frame. That is one clone of
  the window list that the chrome push previously did anyway; the net clone
  count drops because the consumers that used to re-clone now borrow.
- Two consumers still take a slice rather than a pre-filtered list (the shadow
  pass needs the unoccluded set), so the renderer derives occlusion from the
  snapshot rather than from a second window walk.
- `Signature` hashes are compared, not structured: two different sets with equal
  placements produce equal `placement` hashes and are treated as unchanged. That
  is correct for every consumer above (each also gates on `membership` or reads
  the snapshot directly) and the cost of the alternative — a structural diff
  between frames — is worse than the collision risk.

## Alternatives Considered

- **Keep the hash and add a second, identity-only hash.** Two hashes answer two
  of the three questions; the third (membership) still needs the surface walk,
  and every consumer would still re-derive the snapshot. This supersedes the
  approach instead of extending it.
- **Compute the diff lazily on first consumer access.** Nothing is gained: every
  consumer asks in the same frame, and a lazy cache would need interior
  mutability on a `&self` server API.
- **Publish coordinates to chrome alongside identity.** Tempting, but no chrome
  surface lays a window out at its own desktop coordinates — that is precisely
  why a drag needs no rebuild. Publishing the coordinates would invite a
  component to depend on them and reintroduce the coupling.

## Negative Knowledge

- **A single content hash cannot express "moved but otherwise unchanged".** The
  memoized per-millisecond `windows_signature` was an efficient answer to the
  wrong question: it made every consumer share one trigger, and one trigger can
  only be as wide as the widest consumer's need.
- **Do not re-derive window state inside a draw path.** The renderer used to call
  `windows()` per output pass. A second derivation can disagree with the one the
  damage pass assessed, and it pays the walk again.
- **Do not gate a chrome rebuild on position.** Chrome layouts from its own
  geometry. A position in the trigger is a permanent rebuild loop during a drag,
  which is what the user sees as dropped frames.
- **Do not send one configure per input event.** Several events per refresh
  interval produced buffer rebuilds for frames that were never composited.
