# Runtime architecture verification

[ADR-0294](../../adr/0294-compositor-authority-and-restartable-desktop-shell.md)
defines the target process and authority boundaries. This page defines when a
change can advance from infrastructure to a default desktop component.

## Baseline checks

| Invariant | Executable coverage |
| --- | --- |
| Bounded request admission, FIFO within a request class, explicit queue pressure, wakeup after a partial drain, and cancellation before mutation admission | `cargo test --locked -p tessera --lib frame_mailbox` |
| A separate non-reading or disconnected Wayland peer cannot stop another connected client, and disconnect removes client state | `cargo test --locked -p tessera-wayland --lib listener_free_clients` |
| A blocked child launch stays off the frame owner, and spawn completion wakes the loop | `cargo test --locked -p tessera --lib child_spawner` |
| An idle process that ignores its stop request is terminated once its grace period expires | `cargo test --locked -p tessera --lib a_coordinator_that_ignores_stop` |
| Admission failure reaches the IPC client as a refusal | `cargo test --locked -p tessera-tests --test integration rejected_command_admission` |
| Transaction preconditions and authoritative receipts | `cargo test --locked -p tessera --lib transact_batch` |
| Configuration storage can be held without blocking the frame owner. A committed snapshot and preview conflicts are delivered as worker results | `cargo test --locked -p tessera --lib config_worker` |
| Wallpaper preparation wakeup, coalescing and expiry | `cargo test --locked -p tessera --lib wallpaper_loader` |
| Shell role admission, configure, reservation, pointer region, keyboard focus, lock and suppression, and retirement of a generation (ADR-0297) | `cargo test --locked -p tessera-wayland --lib shell` |
| Shell supervision: endpoint inheritance, heartbeat timeout, retirement and capped restart, orphan kill, termination with the session | `cargo test --locked -p tessera --lib shell_client` |
| The production `tessera-shell` docks and reserves its edge, commits frosted backdrop bodies, answers a heartbeat, survives `SIGSTOP` without holding the server, and withdraws everything and exits with its connection | `cargo test --locked -p tessera-tests --test e2e shell_client` (needs Mesa's software Vulkan driver; skipped without it) |
| The `tessera-shell` IPC scope permits its operations, refuses session commands, binds to the shell executable; events newer than a subscription's version are withheld | `cargo test --locked -p tessera-ipc --lib` |
| Every shell component's input region covers its pointer capture | `cargo test --locked -p tessera-shell --lib input_region` |
| Package edges and ADR lineage | `cargo run --locked -p xtask -- check-boundaries` and `cargo run --locked -p xtask -- check-adrs` |

The workspace test job runs these Rust tests. Listener-free tests use anonymous
socket pairs, the real Wayland dispatch and ordinary peer authority. They need
neither a running compositor nor the host's login-session socket.

## Gates for an external shell surface

Every component that moves into the shell process
([ADR-0297](../../adr/0297-shell-client-panel-role-and-supervision.md)) must
hold these assertions before it becomes the default. The rightmost column names
the coverage that already exists for the panel itself; a component adds its own
cases where it changes the panel's input, keyboard or reservation behavior.

| Case | Required assertion | Panel coverage |
| --- | --- | --- |
| Role admission | A public client, including a same-UID client with the shell app ID, cannot obtain a shell role. A new authorized connection can initialize from the current snapshot. | `test_inv_shell_role_is_refused_to_public_clients`, `a_new_generation_disconnects_the_previous_one` |
| Process interruption | While the shell subprocess is stopped, a normal client still receives input and makes round trips, and unrelated damage can present. The test stops the shell deterministically and waits on client events with finite deadlines. | `an_unresponsive_shell_does_not_stall_an_ordinary_client`; the e2e test stops the real process |
| Termination and restart | Killing the shell removes its surface and any grab or reservation, preserves window and workspace state, and allows exactly one replacement to bind. Requests from the retired generation have no effect. | `test_inv_shell_disconnect_retires_reservation_and_focus`, `shell_client_exit_retires_the_generation_and_restarts_with_backoff` |
| Buffer readiness | A shell buffer with an unsignaled readiness fence cannot delay unrelated input, clients or outputs. The eligible previous frame remains available until replacement, disconnect or policy removal. | Shared with every client surface (ADR-0265); nested GPU run |
| Lock and output change | Lock immediately hides ordinary shell pixels and prevents ordinary input and actions. A shell crash cannot unlock the session. Output removal retires the associated surfaces and reservations. | `a_session_lock_hides_the_panel_and_its_input`; output changes reconfigure and clamp |
| Backpressure | A slow or flooded shell has bounded queued state and intents. The compositor still services unrelated work. The shell recovers with the current snapshot and receives explicit action rejection when appropriate. | libwayland's bounded client buffers; IPC admission for actions |

Use discrete input, protocol and presentation events as test assertions. Use
nested GPU runs to validate buffer handling and rendering. Report physical
DRM verification separately using the
[VT DRM workflow](vt-drm-verification.md).

## Gates for removing synchronous service work

For every new compositor-facing service adapter, hold its reply across
multiple event-loop iterations and assert that input and a second client
continue to progress. Test saturation, expiry, stale worker results, and
shutdown separately. A receipt for a persisted setting must follow the
durable write. Capacity refusal and expiration before execution must leave
authoritative state untouched. Test both a blocked persistence operation and a
write that fails after preparation.

## Current migration work

Every ordinary chrome component runs in the shell process. The frame-path
audit, Optics release dependency and physical validation are tracked in the
[runtime migration handoff](../runtime-migration-handoff.md). Configuration,
streaming and capture ingress follow
[ADR-0296](../../adr/0296-config-commits-and-stream-control-off-the-frame-path.md).
