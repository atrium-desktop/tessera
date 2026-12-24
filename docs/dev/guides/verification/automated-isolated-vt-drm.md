[Verification Index](index.md) > [VT/DRM Verification](vt-drm-verification.md) > Automated Isolated-VT DRM Verification

---

# Automated Isolated-VT DRM Verification

How an AI agent or automated harness runs bare-metal DRM/KMS verification on a
live workstation **without disturbing or locking out the user's active desktop
session**.

Use this alongside the manual [VT/DRM Verification](vt-drm-verification.md)
guide when you need repeatable, machine-readable telemetry (page-flip intervals,
`SCHED_FIFO` runqueue wait, `ext-session-lock` confirmation, Shell fault
isolation, and SHM capture concurrency) on real display hardware.

---

## 1. Why This Works (Linux KMS & `logind` Mental Model)

On Linux, only one process at a time may hold DRM master on a KMS card. Running
a second compositor directly inside an active graphical session fails because
the host compositor already owns DRM master and the input devices.

However, `systemd-logind` and `libseat` coordinate device ownership **per
active VT session**:

1. When a second TTY session owned by the same user (for example `tty2`) is
   activated via `loginctl activate <session>`, `logind` revokes DRM master and
   input file descriptors from the original desktop session (`tty1`).
2. The original compositor suspends cleanly without exiting or losing any
   windows.
3. A test compositor started with `XDG_SESSION_ID=<test_session>` and
   `LIBSEAT_BACKEND=logind` receives legitimate DRM master and `libinput`
   access on the test VT — **no root privileges and no permission bypasses**.
4. When the test finishes (or fails), the harness shuts down the test
   compositor and calls `loginctl activate <original_session>`, seamlessly
   returning DRM master and the screen to the user's desktop.

---

## 2. Prerequisites and Safety Invariants

Before switching VTs, the harness must enforce these invariants:

- **Pre-existing same-user TTY session**: A logged-in text session
  (`Type=tty`, `User=<current_uid>`, e.g. on `tty2`) distinct from the active
  graphical session. Verify with:
  ```bash
  loginctl show-seat seat0 -p ActiveSession --value
  loginctl show-session <test_session> -p User -p TTY -p Type
  ```
- **Pre-built staged binaries**: Compile in the graphical session first
  (`cargo build --locked --profile release-fast -p tessera -p tessera-shell-client -p tessera-idle -p tessera-settings`),
  then copy the binaries into a temporary scratch `bin/` directory. Never
  compile on the test VT and never overwrite the running desktop's binaries.
- **Idle GPU & VRAM baseline (required for benchmarks and pacing)**: Switching
  VTs only revokes DRM master (KMS display ownership) and input devices from
  the original session; it does **not** freeze processes on the original VT,
  does **not** release their VRAM/GTT allocations, and does **not** block
  `/dev/dri/renderD*` GPU queues. Before collecting frame-pacing, latency, or
  benchmark telemetry, close or pause heavy GPU workloads on the original VT
  — including games (especially `Mailbox`/`Immediate` present modes),
  audio-paced hardware video decoding, offline 3D rendering, and local compute
  or AI inference — and confirm an idle GPU/VRAM baseline (e.g. via
  `intel_gpu_top`, `amdgpu_top`, or `nvidia-smi`). Residual VRAM pressure,
  memory-bandwidth contention, or shared-TDP thermal throttling will distort
  `PageFlipEvent` intervals and `commit_to_flip` percentiles.
- **Unconditional session recovery**: Wrap the entire run in `try ... finally`,
  install a `SIGTERM` handler that raises an exception to trigger `finally`,
  and run the outer command under `timeout --kill-after=10s <budget>`. The
  `finally` block must terminate process groups (`SIGTERM` → `SIGKILL`) and
  always call `loginctl activate <original_session>`.

---

## 3. Complete Environment & Scheduler Isolation

Running a second compositor under the same Unix user requires strict isolation
across four boundaries so the test session never collides with the host
desktop:

| Boundary | Isolation Mechanism | Why It Matters |
| :--- | :--- | :--- |
| **Runtime & state dirs** | Dedicated temp root for `XDG_RUNTIME_DIR`, `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_STATE_HOME`, and `TESSERA_IPC_SOCKET`. | Prevents socket collisions (`wayland-0`, `tessera.sock`) and protects user config/dock state. |
| **Display & D-Bus** | Unset `WAYLAND_DISPLAY`, `WAYLAND_SOCKET`, `DISPLAY`, `DBUS_SESSION_BUS_ADDRESS`; wrap compositor in `dbus-run-session`. | Stops portals, notifications, and single-instance apps from routing back to the host desktop. |
| **Seat binding** | Set `XDG_SESSION_ID=<test_session>`, `XDG_SEAT=seat0`, `XDG_VTNR=<vt>`, `TESSERA_BACKEND=drm`, `LIBSEAT_BACKEND=logind`. | Binds `libseat` strictly to the test VT session rather than the host terminal's session. |
| **CPU scheduling** | Launch the harness, Wayland test client, and CPU stress jobs under `chrt -o 0` (`SCHED_OTHER`). | Prevents ambient realtime policies from turning synthetic load into `SCHED_FIFO` peers that starve the compositor frame thread. |

### Minimal Config for Automated Scoped IPC

Write a minimal temporary `config.toml` inside the scratch `XDG_CONFIG_HOME`
that grants explicit executable-bound IPC scopes for telemetry queries and
capture streams:

```toml
schema_version = 2
[ipc.scope_executables]
tessera-owner-admin = ["/tmp/.../bin/tessera"]
atrium-portal = ["/usr/bin/python3"]
```

---

## 4. End-to-End Execution Flow

```text
Host VT (tty1, active)
  │
  ├─ 1. Record original session (e.g. c7) & verify test session (e.g. c59 on tty2)
  ├─ 2. Stage binaries + temp XDG dirs + temp config.toml
  ├─ 3. loginctl activate c59  ──► Host compositor suspends, releases DRM master
  │
  │  Test VT (tty2, active)
  │    ├─ 4. Start `dbus-run-session -- <scratch>/bin/tessera` (new process group)
  │    ├─ 5. Wait for `listening on WAYLAND_DISPLAY=<sock>` and IPC socket ready
  │    ├─ 6. Launch continuous-damage Wayland client (`chrt -o 0 foot ...`)
  │    ├─ 7. Poll `tessera --json system frame-stats` until `output_flips` appear
  │    ├─ 8. Run telemetry phases (recording JSONL every 250 ms):
  │    │      • baseline
  │    │      • cpu_all_cores (`chrt -o 0` N-core burn) + cpu_recovery
  │    │      • gpu_frame_loop (Vulkan render benchmark)
  │    │      • capture_shm_30fps (IPC `StreamOutputStart` + `SCM_RIGHTS` fd drain)
  │    │      • shell_stopped (assert `tessera-shell` policy == SCHED_OTHER, `SIGSTOP` → measure → `SIGCONT`)
  │    ├─ 9. Run `ext-session-lock` probe client to verify CRTC page-flip lock receipts
  │    └─ 10. Request graceful shutdown (`tessera quit`) and wait for exit 0
  │
  └─ 11. finally: reap process groups & `loginctl activate c7` ──► Host desktop restored
```

---

## 5. Interpreting the Telemetry

Each 250 ms sample from `tessera --json system frame-stats` records both
compositor-side KMS timings and external `/proc` host metrics (see
[Observability](../../internals/observability.md)):

- **`frame.output_flips[].intervals.max_us` / `p99_us`**: Real kernel page-flip
  intervals measured from DRM `PageFlipEvent` timestamps. On a 120 Hz panel,
  zero dropped frames corresponds to `~8333–8337 us`.
- **`frame.output_flips[].commit_to_flip.p99_us`**: Latency from atomic commit
  ioctl to kernel page-flip completion.
- **`host.frame_thread`**: Confirms the live scheduling policy (`policy: 1` =
  `SCHED_FIFO`, `realtime_priority: 10`) and tracks `/proc/<pid>/schedstat`
  `runqueue_wait_us`. Under full-core `SCHED_OTHER` CPU saturation, a properly
  isolated realtime frame thread exhibits sub-millisecond runqueue wait growth;
  multi-second growth indicates realtime contention or priority inheritance
  leaks (such as missing `SCHED_RESET_ON_FORK`).
- **`tessera-shell` scheduling check**: Reading field 41 of `/proc/<pid>/stat`
  (`sched_policy == 0`) verifies that child processes spawned by the compositor
  revert to `SCHED_OTHER` and cannot compete at FIFO parity.

---

## 6. Scope Boundary

Automated isolated-VT runs prove **kernel-level presentation mechanics** on the
attached display hardware: atomic modesetting, page-flip pacing under CPU/GPU
load, `SCHED_RESET_ON_FORK` isolation, physical `ext-session-lock` receipts,
SHM capture concurrency, and Shell hang resilience.

Do **not** use VT2/DRM as the primary harness for non-KMS functional flows
(such as MCP scope workflows, `AgentFeedback` chrome, or consent-dialog
automation). Those belong on `headless` (CI E2E) and `nested` (Layer 3
visual and interactive verification); see [MCP Verification](mcp-verification.md)
and [Verification Standards](../../standards/verification.md#2-the-verification-ladder).

They do **not** replace human visual inspection (flicker, color management,
cursor feel) or hardware-specific multi-monitor hotplug and dual-GPU passes,
which remain covered by [VT/DRM Verification](vt-drm-verification.md) and
[Multi-Output Acceptance](multi-output-acceptance.md).
