---
id: ADR-0303
title: "Wayland global version parity and child resource version inheritance"
status: accepted
date: 2026-12-09
scope: wayland/ffi, wayland/protocol, wayland/server
superseded_by: null
negative_knowledge: true
---

# 0303. Wayland global version parity and child resource version inheritance

- Status: Accepted
- Date: 2026-12-09
- Deciders: Tessera Maintainers
- Amends: [ADR-0193](0193-metadata-derived-vtable-admission.md)

---

## Context and Problem Statement

[ADR-0193](0193-metadata-derived-vtable-admission.md) made request-vtable
sizing safe by checking `impl_slots_for(interface) >= required_request_slots(interface, version)`
inside `ffi::checked_resource_create`. That prevented the server from ever
indexing past the end of a vtable, but it only defended one direction of the
Wayland versioning contract.

A production failure exposed the opposite direction: `v0.0.110` bumped
`zwp_text_input_manager_v3` to v2 (`V_ZWP_TEXT_INPUT_MANAGER_V3 = 2`) and added
the v2 request handlers (`set_available_actions`, `show_input_panel`,
`hide_input_panel`), but `text_input_bind` and `text_input_manager_get` still
carried stale `.min(1)` clamps. When a Qt/Telegram client saw the v2 global,
bound it at v2, and sent `zwp_text_input_v3.set_available_actions`, libwayland
compared the request's `since=2` against the server resource's clamped version
`1` and killed the client with:

```text
wl_display#1: error 1: invalid version for zwp_text_input_v3#19.set_available_actions (1, need at least 2)
```

A full audit of `crates/tessera-wayland/src` found five more instances of the
same defect class:

- `zwp_tablet_manager_v2` advertised v2 but clamped bind to `version.min(1)`.
- `zwp_pointer_gestures_v1` advertised v3 but created gesture children
  (including `zwp_pointer_gesture_hold_v1`, whose `destroy` request is
  `since="3"`) with hardcoded version `1`.
- `wp_presentation` advertised v2 but created `wp_presentation_feedback` with
  hardcoded version `1`.
- `wl_seat` advertised v10 but clamped `wl_pointer` / `wl_keyboard` /
  `wl_touch` to `.min(9)` / `.min(7)` / `.min(8)`.
- `wl_data_device_manager` advertised v4 but clamped `wl_data_offer` to
  `.min(3)`.

All six shared one structural cause: `wl_global_create` took unchecked integer
literals, `*_bind` callbacks defensively re-clamped `version` even though
libwayland already enforces `1 <= version <= global_version`, and child
factories hand-typed versions instead of inheriting their parent resource's
version.

## Decision Drivers

- **Wayland wire specification**: a bound global's server resource version must
  equal the negotiated `version` passed to `bind`, and every factory-created
  child resource must inherit `wl_resource_get_version(parent)` (only
  `wl_callback` and `wl_buffer` are fixed at v1 by specification).
- **Single source of truth**: global advertisement must be admitted through the
  same metadata and vtable audit as resource creation.
- **Fail-closed prevention**: both static gating (`xtask check-vtables`) and
  wire-level E2E tests must catch any reintroduction of silent version clamping.

## Decision Outcome

Extend [ADR-0193](0193-metadata-derived-vtable-admission.md)'s FFI admission
seam in `crates/tessera-wayland/src/ffi.rs` and `xtask/src/tasks/check_vtables.rs`
by replacing arbitrary-version resource creation with four role-typed
constructors (making `checked_resource_create` private to `ffi.rs` in
production builds):

1. **`ffi::checked_global_create`** replaces every raw `ffi::wl_global_create`
   outside `ffi.rs`. It asserts `1 <= version <= advertised_version(interface)`
   and `impl_slots_for(interface) >= required_request_slots(interface, version)`
   at global registration time.
2. **`ffi::checked_bound_resource_create`** is used exclusively by `*_bind`
   callbacks and takes the negotiated `version: u32` verbatim from libwayland.
   Clamping `version` inside a bind callback is forbidden because libwayland
   already validates `1 <= version <= global_version` before invoking `bind`.
3. **`ffi::checked_child_resource_create`** is used by every factory handler
   that spawns a child resource: it reads `wl_resource_get_version(parent)` and
   validates protocol range + vtable slots, eliminating hand-typed child
   versions and `.min(...)` caps by construction.
4. **`ffi::checked_fixed_v1_resource_create`** is used exclusively for Wayland
   specification-fixed v1 objects (`wl_callback`, `wl_buffer`) and panics on
   any other interface.
5. **Structural + wire-level gates**:
   - `cargo run -p xtask -- check-vtables` fails on raw `wl_global_create(` or
     `wl_resource_create(` outside `ffi.rs`, on direct `checked_resource_create(`
     in production code, and on server-side version clamping (`version.min(`,
     `wl_resource_get_version(...).min(`, or `.min(` inside
     `checked_bound_resource_create`).
   - `crates/tessera-wayland/src/tests/version_parity.rs` connects a wire client
     over `Server::new_without_listener`, binds every advertised global
     (including `wl_output`) at its full advertised version, inspects every
     server-side resource via `wl_client_get_object` to assert
     `wl_resource_get_version(res) == advertised_version`, and exercises
     v2/v3/v4/v10 child factories and version-gated requests
     (`zwp_text_input_v3.set_available_actions`,
     `zwp_pointer_gesture_hold_v1.destroy`, `wl_data_device_manager.release`,
     `wp_presentation.feedback`, and `wl_seat`/`zwp_tablet_manager_v2`
     inheritance).

### Invariants & Behavioral Boundaries

- `[INV-ARCH-50]` (extended from ADR-0193): every global is registered via
  `ffi::checked_global_create`; every production client resource is created via
  one of the three role-typed constructors (`checked_bound_resource_create`,
  `checked_child_resource_create`, `checked_fixed_v1_resource_create`); no
  server bind or child factory may silently clamp a negotiated version below
  what was advertised to the client; and every advertised global must bind on
  the server at its exact advertised version without protocol error.

## Rejected Alternatives & Negative Knowledge

### Point-fixing only `text_input.rs`
- **Why considered**: changing two `.min(1)` lines in `text_input.rs` would
  have unblocked Telegram immediately.
- **Why rejected**: it would have left five other live version-parity bugs in
  tree (including `zwp_pointer_gesture_hold_v1.destroy` failing at v3) and
  would have left nothing to stop the next protocol bump from repeating the
  exact same drift.

### Checking only `wayland-info` global advertisements
- **Why considered**: `dmabuf_server.rs` already checked that `wayland-info`
  listed `zwp_text_input_manager_v3` and `zwp_tablet_manager_v2` at version 2.
- **Why rejected**: `wayland-info` only observes `wl_registry.global`
  advertisements and never binds extensions or sends version-gated requests, so
  it passed while real clients crashed on startup.

## Consequences

### Positive
- Eliminates client/server Wayland version desync across all globals and child
  objects, fixing Qt/Telegram startup and preventing future regressions.
- Enforces Wayland's versioning contract at three layers: compile/static gate
  (`xtask check-vtables`), runtime admission (`checked_global_create` /
  `checked_child_resource_create`), and wire-level E2E tests.

### Negative / Trade-offs
- Deliberately advertising a global below libwayland's protocol maximum must be
  done at `checked_global_create` (and pinned in `ffi::advertised_version`),
  never by clamping inside a `*_bind` or child factory handler.
