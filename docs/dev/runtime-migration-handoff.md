# Tessera Runtime Architecture Migration Handoff

The production runtime migration defined by
[ADR-0294](../adr/0294-compositor-authority-and-restartable-desktop-shell.md),
[ADR-0296](../adr/0296-config-commits-and-stream-control-off-the-frame-path.md)
and [ADR-0297](../adr/0297-shell-client-panel-role-and-supervision.md) has
moved every ordinary chrome component into one supervised shell process. The
compositor keeps processing input, clients and presentation when that process
stalls or exits. The acceptance list is the
[verification contract](verification/runtime-architecture.md).

## What is in production

| Area | State and entry points |
| --- | --- |
| Shell protocol | `crates/tessera-wayland-protocols/protocols/tessera-shell-v1.xml`. Server side in `crates/tessera-wayland/src/extensions/shell.rs`: admission, the panel role, presentation commands, bounded requests, double-buffered role facts, preview filtering, heartbeat and backdrop bodies. |
| Admission | `Server::connect_shell_client` attaches one generation and disconnects the previous one. The display's global filter advertises `tessera_shell_v1` to that connection only; `get_panel` re-checks it. |
| Panel in the scene | One output-sized surface at the primary output origin, drawn by `draw_shell_panel` after client windows and before compositor chrome and protocol overlays. Hidden while locked and while compositor chrome owns the output (`sync_shell_suppression`). Counted as a client overlay by the scanout planner; its commits feed the client damage tracker. Backdrop sampling runs in the compositor before the panel is drawn. Live previews it requests are drawn by `draw_live_preview_scenes`. |
| Input and work area | Pointer hit testing tops out at the panel's committed input region. Exclusive keyboard interactivity moves human-seat focus onto the panel and returns it. `work_area_reserved` adds the panel reservation to compositor chrome's. Hot zones follow the shell's dock edge, expanded and immersive state (`sync_shell_dock`). |
| Supervision | `crates/tessera/src/runtime/shell_client.rs`: endpoint passed as `WAYLAND_SOCKET` with `WAYLAND_DISPLAY` removed, launch on the session child spawner, reaping and capped exponential restart, serial-matched heartbeats, removal of hung generations, orphan kill after one second and termination with the runtime. The loop wakes at supervision deadlines. The sibling check reads the running executable inode so an atomic update can replace its path during the session. Shell requests are executed by `execute_shell_requests`. |
| IPC | Protocol 37: the `tessera-shell` built-in scope (executable-bound; window, workspace, launch, notification, system and settings operations; session commands refused) and `Event::NotificationsChanged`. Subscription lanes withhold events newer than their negotiated version. |
| Shell process | `crates/tessera-shell-client` builds `tessera-shell`: its own Vulkan device, the shared `tessera_shell::Shell` host drawn into the panel, a null buffer when nothing draws, seat input with client-side key repeat, the scoped IPC link, the shared catalog scanner, and the Dock's persistent state. |
| Components | The Dock, Pivot, the Control Center with its SNI tray host, Toast, SystemOsd, GlanceHud and BatteryAlert run in the shell. Overview, WindowSwitcher, AgentFeedback, ControlledWindowGuard, the screenshot selector and pickers, the consent prompts and HotZones stay in the compositor. |
| Shared catalog | `tessera_shell::catalog`: application discovery, icon decoding, the GPU icon cache and the change-detecting `Scanner`, used by both processes on their own devices. |
| Packaging | `tessera-shell` is in the [install manifest](../how-to/build-and-run.md#install-manifest) and the release static-link check. Chrome features moved from `tessera` to `tessera-shell-client`. |

## Frame-path audit

| Area | Result |
| --- | --- |
| Runtime ingress | IPC request classes, Actor observation cleanup, capture completions, and Shell requests have per-iteration budgets. A partial Actor cleanup batch defers Actor actions and rearms dispatch. Idle and prompt mutations retain expiry and receipt handling, including during VT inactivity. Wayland protocol dispatch still uses libwayland's dispatch boundary. |
| Host observations | The status worker keeps the newest snapshot and coalesces refresh requests. On contention the frame thread retains its previous service readings. The rfkill fallback and keyboard backlight stepping use the host sample. |
| Configuration and host mutations | Configuration persistence, child launch, and host audio, brightness, and system power commands use workers. Host mutations return to the compositor for state publication and IPC receipts. Output power, modesetting, and input configuration remain on the backend owner. |
| GPU completion | Client-buffer retirement retains shared completion references across outputs. Single-fence transfer preserves pipelining when the client path accepts it. When transfer fails or multiple fences remain live, a pollable wakeup resumes retirement on a static desktop. Windowed hosts use `optics-gfx`'s safe `Frame::request_completion_fd` / `SubmittedFrame::take_completion_fd` API (Optics v0.0.103+) for the same mechanism. |
| Physical fallback | Missing KMS out-fences are covered by receipts for the same atomic commit. Physical lock confirmation consumes the matching receipts for each active CRTC. Multi-GPU linear CPU staging runs on a bounded background worker (`SCHED_OTHER`) with `eventfd` poll wakeups and a 4-slot ring; a source fence timeout refuses the copy without blocking the frame thread. |
| Scheduling isolation | Realtime `SCHED_FIFO`/`SCHED_RR` elevation sets `SCHED_RESET_ON_FORK` so applications, terminals, and `tessera-shell` revert to `SCHED_OTHER` instead of contending at parity with the frame thread. |
| Shutdown | The runtime waits for Vulkan idle at teardown and the supervisors kill and reap their children. These waits are after the presentation loop. |

## Verification status

- Optics [v0.0.103](https://github.com/ming2k/optics/releases/tag/v0.0.103)
  ships incremental present and pollable windowed completion `sync_file` exports.
  Tessera's workspace dependencies and release lockfile pin that tag.
- The shell e2e test passed with Mesa software Vulkan and incremental present
  enabled. A separate nested run confirmed that IPC remained responsive while
  the shell was stopped and that the compositor started a replacement after
  the heartbeat timed out.
- The single-display physical smoke test verified kernel page flips and a
  lock/unlock round trip on eDP-1 (120 Hz). Under full-core `SCHED_OTHER` CPU
  saturation, an Intel GPU benchmark, and a `SIGSTOP`-frozen Shell, the frame
  thread (`SCHED_FIFO 10` with `SCHED_RESET_ON_FORK`) held 8.34 ms max flip
  intervals (71 us runqueue wait growth during CPU load), and `tessera-shell`
  was verified running under `SCHED_OTHER`. SHM 30 fps capture completed with
  16.7 ms p99 / 25.0 ms max flip intervals. Mixed outputs, hotplug, and the
  foreign-GPU linear staging path on dual physical GPUs still require a
  multi-GPU hardware pass (the async staging worker is covered by unit tests).

## Checks

```bash
cargo test --locked -p tessera-wayland --lib shell
cargo test --locked -p tessera --lib shell_client
cargo test --locked -p tessera-ipc --lib
cargo test --locked -p tessera-shell --lib input_region
cargo build --locked -p tessera-shell-client
cargo test --locked -p tessera-tests --test e2e shell_client
cargo check --locked -p tessera-shell-client --no-default-features
cargo run --locked -p xtask -- check-boundaries
cargo run --locked -p xtask -- check-install-manifest
cargo run --locked -p xtask -- check-adrs
cargo run --locked -p xtask -- check-docs
```

The e2e test needs Mesa's software Vulkan driver and skips without it. Set
`TESSERA_TEST_INCREMENTAL_PRESENT=1` with Optics v0.0.103 to assert that
a transient OSD reaches the Wayland server as regional damage. For
physical validation use the [VT and DRM procedure](verification/vt-drm-verification.md):
compare a healthy shell with a stopped one (`kill -STOP` on `tessera-shell`) until its heartbeat times out
while dragging windows, rendering continuous client damage, switching
outputs and locking; confirm that a fullscreen client regains direct scanout
once the Dock withdraws, that killing the shell withdraws its reservation and
a replacement starts, and that Pivot and the Control Center take and return
keyboard focus. Report nested, software Vulkan and physical results
separately.
