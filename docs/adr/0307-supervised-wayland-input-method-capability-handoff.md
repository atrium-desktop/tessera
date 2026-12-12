---
id: ADR-0307
title: "Supervised Wayland Input Method via Pre-Authenticated WAYLAND_SOCKET"
status: accepted
date: 2026-12-12
scope: wayland, config, runtime, authority, docs
superseded_by: null
negative_knowledge: true
---

# 0307. Supervised Wayland Input Method via Pre-Authenticated `WAYLAND_SOCKET`

- Status: Accepted
- Date: 2026-12-12
- Deciders: Tessera Maintainers
- Amends: [ADR-0062](0062-wayland-input-method-v2-host-integration.md)

---

## Context and Problem Statement

[ADR-0062](0062-wayland-input-method-v2-host-integration.md) added `zwp_input_method_manager_v2` and `zwp_virtual_keyboard_manager_v1` to `tessera-wayland`. Later, the unified Policy Decision Point (PDP) made privileged Wayland globals fail-closed in `interaction_domain_global_filter`: ordinary clients connecting to the public `WAYLAND_DISPLAY` socket resolve to `Principal::Anonymous` and cannot see or bind `zwp_input_method_manager_v2` or `zwp_virtual_keyboard_manager_v1`.

Because no Wayland client held a principal permitted `Action::InputInject`, external input-method daemons such as `typio` launched via `systemd --user` failed at startup with `cannot bind zwp_input_method_manager_v2: NotPresent`. Meanwhile, `input_method_grab_key`, `virtual_keyboard_authorized`, and `input_popup_resources` did not explicitly enforce session-lock isolation while `session_lock_phase.is_active()` was true.

## Decision Drivers

- Keep the public `WAYLAND_DISPLAY` socket strictly fail-closed for privileged Wayland globals (`zwp_input_method_manager_v2`, `zwp_virtual_keyboard_manager_v1`).
- Keep input-method daemons (`typio`, `fcitx5`, `ibus`, `squeekboard`) completely compositor-agnostic with zero custom protocol or source changes.
- Prevent unforgeable capability leakage, PID-race identity checks, or concurrent generation lockfile/UDS races.
- Guarantee complete session-lock isolation so an input method can never intercept lock-screen keystrokes, inject virtual keys into a locked session, or render popups over the lock screen.

## Considered Options

1. **Compositor-supervised launch with a pre-authenticated `WAYLAND_SOCKET` capability** (mirroring `tessera-shell` in [ADR-0297](0297-shell-client-panel-role-and-supervision.md)).
2. **Allowlist external `systemd --user` IME daemons by `/proc/<pid>/exe`** on the public `WAYLAND_DISPLAY` socket.
3. **Expose `zwp_input_method_manager_v2` and `zwp_virtual_keyboard_manager_v1` to all unsandboxed host clients** on `WAYLAND_DISPLAY` (hiding them only from Interaction Domains and `wp_security_context_v1` sandboxes).
4. **Modify `typio` to perform a Tessera-specific IPC authentication handshake.**

## Decision Outcome

Chosen option: **Option 1 — Compositor-supervised launch with a pre-authenticated `WAYLAND_SOCKET` capability**, because possession of a compositor-created socketpair fd is an unforgeable capability, requires zero changes to any Wayland IME daemon, eliminates startup ordering races with the Wayland display, and integrates natively with Tessera's fail-closed PDP.

### Architectural Decisions

1. **Configuration (`[input_method]`)**:
   - Add an optional `[input_method]` section in `tessera-config` with `enabled: bool` (default `true`) and `command: Vec<String>` (default empty = disabled).
   - `command[0]` must be either an absolute path or a bare executable name resolved on `PATH` (no relative paths, no shell interpolation, no NUL bytes).
2. **Pre-Authenticated Wayland Endpoint (`tessera-wayland`)**:
   - Register `Principal::component("tessera-input-method")` in `default_wayland_policy_engine()` with strictly `(Action::InputInject, Resource::Window(WindowSelector::Any), GrantLifecycle::Session)` and zero other privileges.
   - Add `Server::connect_input_method_client()` / `disconnect_input_method_client()` mirroring `connect_shell_client()`: at most one supervised generation exists at a time; replacing or disconnecting a generation destroys all of its protocol resources (input method, keyboard grab, popups, virtual keyboards) and clears its `client_principals` binding.
3. **Session-Lock Isolation (`tessera-wayland`)**:
   - While `session_lock_phase.is_active()` is true, `input_method_grab_key` returns `false`, `virtual_keyboard_authorized` returns `None`, `input_popup_resources` / `input_popup_surface_visible` hide IME popups, and `route_text_input_state` suppresses activations (`enabled = true`) while still delivering deactivations (`enabled = false`).
4. **Runtime Supervision (`InputMethodProcess`)**:
   - Launches the configured command off the frame loop via `ChildSpawner`, passing the authenticated socketpair peer in `WAYLAND_SOCKET` with `WAYLAND_DISPLAY` removed.
   - Detaches from the compositor's frame core (`[INV-ARCH-96]`) with `SUPERVISED_UI_NICE` scheduling priority.
   - Defers spawning new generations while `session_locked()` is true (since `Action::InputInject` requires an unlocked session in the PDP).
   - Supports live configuration reload: unchanged config is a no-op; changing or disabling `command` disconnects the Wayland endpoint, sends `SIGTERM` (allowing engines such as Rime to flush user dictionaries), escalates to `SIGKILL` after `STOP_GRACE` (1 s), and waits until the retiring process exits before spawning any replacement so consecutive generations never race on shared UDS paths or database locks.

### Invariants & Behavioral Boundaries

- `[INV-ARCH-180] Capability-Bound Input Method`: `zwp_input_method_manager_v2` and `zwp_virtual_keyboard_manager_v1` are never advertised to anonymous `WAYLAND_DISPLAY` clients; only the compositor-created `WAYLAND_SOCKET` bound to `Principal::component("tessera-input-method")` receives `Action::InputInject`, and it receives no other privileged Wayland globals.
- `[INV-ARCH-181] Session-Lock Input-Method Isolation`: While the session lock is active, hardware keystrokes bypass `zwp_input_method_keyboard_grab_v2`, virtual keyboards cannot inject events, IME popups are never rendered, and new IME generations are deferred until unlock.

## Rejected Alternatives & Negative Knowledge

### Option 2: `/proc/<pid>/exe` allowlist on `WAYLAND_DISPLAY`
- **Why considered**: Allows keeping standalone `systemd --user` units such as `typio.service`.
- **Why rejected**: Weaker than an unforgeable socketpair capability, introduces `/proc/<pid>/exe` inspection and startup-ordering races (e.g. IME starting before the compositor or tray watcher), and splits lifecycle management across two supervisors.

### Option 3: Ambient exposure to unsandboxed host clients
- **Why considered**: Matches the original ADR-0062 registry model.
- **Why rejected**: Any unsandboxed host process on `wayland-0` could bind `zwp_input_method_manager_v2` or `zwp_virtual_keyboard_manager_v1` to sniff keystrokes or inject input, breaking Tessera's fail-closed Wayland PDP boundary.

### Option 4: Tessera-specific auth handshake in `typio`
- **Why considered**: Could authenticate external daemons explicitly.
- **Why rejected**: Violates Wayland ecosystem interoperability and ADR-0062's goal that any standard `input-method-v2` daemon works unmodified.

## Consequences

### Positive
- Standard Wayland IME daemons (`typio`, `fcitx5`, `ibus`, `squeekboard`) work out of the box with zero upstream patches.
- Public `WAYLAND_DISPLAY` remains strictly fail-closed; the IME holds least privilege (`Action::InputInject` only).
- Live config reload, crash backoff, clean `SIGTERM` dictionary flush, and strict session-lock isolation are handled in one place.

### Negative / Trade-offs
- Users migrating from a standalone `systemd --user` IME unit (such as `typio.service`) must disable that unit (`systemctl --user disable --now typio.service`) and configure `[input_method]` in `config.toml` so two daemon instances do not compete for the same runtime socket or engine lockfiles.
