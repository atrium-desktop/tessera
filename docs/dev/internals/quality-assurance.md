# Vertical Quality Assurance Architecture

This guide is the single end-to-end map of Tessera's vertical quality assurance
model — from in-process unit tests up to bare-metal KMS/DRM hardware
acceptance. It clarifies how **QA stages**, **compositor backends**, and
**execution carriers** fit together so contributors and agents always pick the
lowest-cost layer that can actually catch a regression.

Each stage's detailed rules remain owned by its authoritative standard:
[Testing Standards](../standards/testing.md),
[Verification Standards](../standards/verification.md), and
[Performance Standards](../standards/performance.md).

---

## 1. Three Orthogonal Dimensions

Much confusion in compositor testing comes from mixing three independent
concepts:

1. **QA Stage (what is proven)**: Unit -> Integration -> End-to-End (E2E) ->
   Surface Preview -> Interactive Verification -> Physical Hardware Acceptance
   & Benchmarking.
2. **Compositor Backend (`TESSERA_BACKEND`)**:
   - **None** (in-process library/protocol test; no compositor binary)
   - **`headless`** (offscreen virtual outputs, full Vulkan rendering, no host display)
   - **`nested`** (compositor running as a Wayland client window inside a host desktop or headless parent)
   - **`drm`** (direct Linux kernel DRM/KMS display pipelines + `libinput`)
3. **Execution Carrier (how the session is isolated)**:
   - In-process Rust test / private Unix socket pair
   - Isolated host Wayland window (`./scripts/run-nested-session.sh`)
   - Isolated Virtual Terminal (e.g., `tty2` / VT2 managed by `systemd-logind`)

```text
Upper stack (shared): WM / Workspaces / Wayland Server / Shell / IPC / MCP
                                  │
       ┌──────────────────────────┼──────────────────────────┐  ◀─ Backend slot (choose 1)
       ▼                          ▼                          ▼
   headless                    nested                       drm
(offscreen Vulkan)      (Wayland client window)     (kernel DRM/KMS + libinput)
       │                          │                          │
       ▼                          ▼                          ▼  ◀─ Execution carrier
 CI / local nextest       Host desktop window          Isolated VT (e.g. VT2)
                        or headless parent+child     via systemd-logind seat0
```

Key boundaries:
- **`headless` is the primary E2E backend, not an integration-test backend.**
  Integration tests in `tests/integration/` run without launching `tessera` at
  all; full-stack E2E tests in `tests/e2e/desktop_automation.rs` launch the
  production `tessera` binary with `TESSERA_BACKEND=headless` by default.
- **`nested` is not DRM.** Although `nested` uses the GPU via Vulkan/render
  nodes, its display output and input come from a parent Wayland compositor,
  not kernel DRM/KMS.
- **VT2 is a carrier, not a backend.** A spare VT exists solely so `logind`
  can transfer DRM master and input ownership to a `drm` session without
  killing the host desktop on VT1.

---

## 2. The 6-Stage Vertical QA Ladder

Escalate strictly in order: run the cheapest stage that can fail for your
change, and never treat a lower stage as proof of a hardware boundary above it.

| Stage | Governing Standard | Backend | Execution Carrier | What It Proves | Cannot Prove | CI Gate |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **1. Unit** | [Testing](../standards/testing.md) | None | In-process (`cargo nextest`) | Pure state machines, layout math, damage invariants (Perf Layer 1), config parsing, schema codecs | IPC transport, Wayland wire behavior, GPU rendering | Yes |
| **2. Integration** | [Testing](../standards/testing.md) | None | In-process / private Unix sockets (`--no-default-features`) | Multi-crate contracts: IPC server/client, capability ceilings, authority policies, `tessera-mcp` stdio bridge, launch services | Real compositor frame loop, Vulkan presentation, Shell chrome | Yes |
| **3. Headless E2E** | [Testing](../standards/testing.md) | `headless` | Isolated `tessera` binary + real Rust Wayland clients + Vulkan | Full-stack window lifecycle, multi-output virtual hotplug/scale, pixel-verified GPU captures, MCP end-to-end flows, offscreen composition matrix (Perf Layer 2) | Host visual feel, real KMS scanout/planes, physical `libinput` | Yes |
| **4. Surface Preview** | [Verification](../standards/verification.md) (Layer 2) | None (standalone app window) | `<name>-preview` Cargo example on host Wayland | Rapid visual & interaction checks of one isolated surface (Settings, Lock screen, Avatar) | Compositor chrome layering, exclusive grabs, PAM, KMS | No |
| **5. Nested E2E & Interactive Verification** | [Testing](../standards/testing.md) / [Verification](../standards/verification.md) (Layer 3) | `nested` | Host Wayland window or headless-parent + nested-child | Visual playback (`TESSERA_AUTOMATION_BACKEND=nested`), Shell chrome, `WorkspaceGlow`, `AgentFeedback`, `AI • Esc`, protected consent/handoff clicks without bypassing security boundaries, hot corners | Atomic KMS commits, hardware planes (`DirectScanout`/`Overlay`), real vblank cadence, `libinput`, VT switch | Headless-parent nested E2E: Yes; visual playback: Local |
| **6. Isolated-VT DRM Acceptance & Pacing** | [Verification](../standards/verification.md) (Layer 4) / [Performance](../standards/performance.md) | `drm` | Bare-metal spare VT (e.g., `tty2`) via `logind` | Real kernel `PageFlipEvent` intervals, `commit_to_flip`, `DirectScanout` / overlay plane allocation & fallback, `SCHED_FIFO` frame-thread isolation, `libinput`, physical hotplug, VT switch & suspend recovery | Unattended CI execution (requires physical hardware + TTY) | No (Local hardware gate) |

---

## 3. Decision Matrix: Pick the Right Stage

| Change / Target | Primary Stage | Escalate to VT2/DRM Only When |
| :--- | :--- | :--- |
| Protocol codecs, IPC schemas, authority policy, config | Stage 1–2 (Unit / Integration) | Never |
| Window management, workspaces, HiDPI geometry, virtual multi-output | Stage 3 (Headless E2E) | Physical output hotplug or multi-GPU CRTC changes |
| Settings, Lock screen, Avatar UI layout | Stage 4 (Surface Preview) -> Stage 3 (Headless E2E) | Real PAM lock or physical scanout lock receipts |
| **MCP three-scope computer-use (`window`, `workspace`, `desktop`), `WorkspaceGlow`, `AgentFeedback`, `AI • Esc`, consent/handoff** | **Stage 3 (Headless E2E)** + **Stage 5 (Nested)** (see [MCP Verification](../guides/verification/mcp-verification.md)) | Verifying `WorkspaceGlow` / `AI • Esc` vetoing KMS `DirectScanout`, physical `libinput` pause, or VT-switch handoff termination |
| Compositor damage & repaint-area efficiency | Stage 1 (Perf Layer 1 hard gate) + Stage 3 (Perf Layer 2 offscreen matrix) | Confirming kernel flip cadence under real display refresh |
| KMS planes, `DirectScanout`, hardware cursor, vblank pacing, `SCHED_FIFO`, multi-GPU, network hardware *(plus Miracast when `--features miracast` is built)* | Stage 6 (Isolated-VT DRM / Hardware Acceptance) | Always required before release (Miracast only when enabled per ADR-0338) |

---

## 4. Isolated-VT DRM Mechanics & GPU Baseline Discipline

### How Automated VT2 Runs Control a Session Remotely

When an automated harness or agent runs Stage 6 on VT2 from a terminal on VT1
(see [Automated Isolated-VT DRM Verification](../guides/verification/automated-isolated-vt-drm.md)):

1. `loginctl activate <vt2_session>` transfers **DRM master and input devices**
   from VT1 to VT2 for the same user without root privileges. VT1's compositor
   suspends cleanly without losing windows.
2. **Processes on VT1 do not stop running.** The orchestrator script stays
   alive in the background, spawns the test `tessera` binary bound explicitly
   to VT2 (`XDG_SESSION_ID`, `XDG_VTNR`, `LIBSEAT_BACKEND=logind`,
   `TESSERA_BACKEND=drm`) inside isolated temporary `XDG_*` directories and a
   private D-Bus session.
3. The orchestrator drives and observes VT2 remotely through that test
   compositor's private `WAYLAND_DISPLAY` and `TESSERA_IPC_SOCKET` (launching
   test Wayland clients, polling `tessera --json system frame-stats`, reading
   `/proc/<pid>/schedstat`, and capturing output frames), then unconditionally
   shuts down the test compositor and runs `loginctl activate <vt1_session>` in
   a `finally` block.

### Critical Caveat: VT Switching Does Not Free VT1 GPU Resources

Switching from VT1 to VT2 revokes **DRM master (KMS)** only. It does **not**:
- suspend processes on VT1;
- free VRAM / GTT memory allocated by VT1 applications or the VT1 compositor;
- block `/dev/dri/renderD*` GPU compute, 3D, or hardware video-decode queues.

While ordinary `wl_surface.frame`-paced desktop apps on VT1 typically go idle
once VT1 stops sending frame callbacks, **heavy GPU workloads on VT1 can keep
consuming GPU engines, memory bandwidth, VRAM, and shared TDP**:
- Games using non-blocking present modes (`Mailbox` / `Immediate`) or
  background render threads;
- Audio-paced video players running hardware decode (VA-API / NVDEC / Vulkan
  Video);
- Offline 3D rendering, video transcoding, and local compute / AI inference.

**Rule**: Before running Stage 6 pacing/telemetry or Layer 2/3 GPU benchmarks,
close or pause heavy GPU workloads on VT1 and verify an idle GPU/VRAM baseline
(`intel_gpu_top`, `amdgpu_top`, or `nvidia-smi`). Functional KMS checks (such
as plane fallback or hotplug) can tolerate an idle desktop on VT1, but
performance numbers collected over an active GPU workload are invalid.

---

## 5. Authoritative References (SSOT)

- [Automated Testing Standards](../standards/testing.md) — `cargo-nextest` lanes,
  test layout, and CI automation boundary.
- [Verification Standards](../standards/verification.md) — four-layer ladder,
  procedure/acceptance-gate structure, and support-matrix rules.
- [Performance Standards](../standards/performance.md) — three-layer benchmark
  model, canonical `S1..S6` composition matrix, and hardware reference tiers.
- [Verification Index](../guides/verification/index.md) — directory of all manual and
  automated verification procedures and acceptance gates.
- [MCP Verification](../guides/verification/mcp-verification.md) — three-scope MCP
  verification across Headless, Nested, and VT/DRM.
- [Automated Isolated-VT DRM Verification](../guides/verification/automated-isolated-vt-drm.md)
  — safe `logind` VT2 harness, isolation invariants, and telemetry metrics.
- [Overview Verification & Pacing](../guides/verification/overview-pacing.md) — controlled
  headless, nested, and DRM overview frame-pacing profiles.
