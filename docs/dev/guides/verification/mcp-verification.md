[Verification Index](index.md) > [Manual Verification Playbook](manual-verification.md) > MCP Verification

---

# MCP Verification

Verification procedure for the three `tessera-mcp` computer-use scopes
(`window:<id>`, `workspace`, and `desktop`) defined in
[ADR-0317](../../../adr/0317-computer-use-scopes-and-desktop-handoff.md),
the workspace perimeter glow in
[ADR-0315](../../../adr/0315-minimalist-cool-white-workspace-edge-glow.md),
and the privacy indicator in
[ADR-0313](../../../adr/0313-privacy-indicator-outranks-every-presentation.md).

---

## 1. Scope & Ladder Placement

Choose the lowest layer that can prove the behavior under test (see
[Verification Standards](../../standards/verification.md#2-the-verification-ladder)):

| Layer | Backend | What it covers | When to use |
| :--- | :--- | :--- | :--- |
| **Layer 1 / CI E2E** | Process-local / `headless` | Protocol codecs, capability ceilings, observation leases, Wayland input routing, recovery after `tessera-mcp` restart, full-stack three-scope pixel/input assertions (`tests/e2e/real_wayland_mcp.rs`, `tests/e2e/mcp_scopes.rs`, `tests/e2e/desktop_automation.rs`). | Default regression gate on every change. |
| **Layer 3 (Primary)** | **`nested`** | Live visual chrome (`WorkspaceGlow`, `AgentFeedback` mask/label/AI cursor/action badges/click ripple/Keycast HUD/background pill, `AI • Esc` indicator), pairing & runtime-grant prompts, **Allow** press/release handoff, human-input pause, `Esc` termination, and multi-scope isolation. | **Default choice** for inspecting MCP UI effects and interactive flows without disturbing the host desktop. |
| **Layer 4 (Hardware only)** | **`drm` (VT2)** | KMS plane fallback (`WorkspaceGlow` / `AI • Esc` vetoing `DirectScanout` and `AbovePrimary`, then resuming bypass after deactivation), physical `libinput` pause behavior, and VT-switch handoff termination. | Only when a change touches KMS plane policy, physical input preemption, or VT/DRM lifecycle. |

Do **not** run routine MCP scope walkthroughs on VT2/DRM: `nested` already
exercises the real compositor, Vulkan rendering, Shell chrome, and Wayland
clients with zero host-session disruption.

---

## 2. Prerequisites

1. Build the compositor, shell, and MCP bridge together from the repository
   root:

   ```bash
   cargo build --locked --profile release-fast \
     -p tessera -p tessera-shell-client -p tessera-mcp
   ```

2. Run Layer 1 / CI checks first:

   ```bash
   cargo nextest run --locked -p tessera-tests --test e2e -E 'test(real_wayland_mcp::) | test(mcp_scopes::)'
   ```

   To watch the automated three-scope mock AI suite execute visually in a nested
   window on your desktop (clicking the `[+1]` counter, dragging the slider,
   typing keys, clicking **Allow**, pausing on human input, and ending with
   `Esc`):

   ```bash
   TESSERA_AUTOMATION_BACKEND=nested TESSERA_AUTOMATION_PACE_MS=300 \
     cargo nextest run --locked -p tessera-tests --test e2e -E 'test(mcp_scopes::)' --no-capture
   ```

3. For **Layer 3 (Nested)**, use `./scripts/run-nested-session.sh` (or an
   isolated `XDG_DATA_HOME` / `TESSERA_IPC_SOCKET`) so test pairings and
   grants never touch the host session's `grants.json`.
4. For **Layer 4 (VT/DRM)** only: follow the prerequisites in
   [Automated Isolated-VT DRM Verification](automated-isolated-vt-drm.md),
   including stopping heavy GPU workloads on VT1 (games, hardware video decode,
   offline rendering, local compute) before checking KMS plane behavior or
   frame pacing.

---

## 3. Recovery

- **Layer 3 (Nested)**: Close the nested Tessera window (or press `Ctrl+C` in
  its terminal). Host desktop input and pairings remain untouched.
- **Active `desktop` handoff**: Press `Esc` once to terminate control
  immediately; the `AI • Esc` indicator consumes the key so it does not leak
  to the foreground window.
- **Layer 4 (VT/DRM)**: Keep a spare VT or SSH session available, stop the
  test compositor cleanly (`tessera quit`), and return to the original desktop
  VT via `loginctl activate <original_session>`.

---

## 4. Procedure

### Phase A: Layer 3 Nested — Three-Scope Visual & Interactive Check

Start an isolated nested compositor and note its `WAYLAND_DISPLAY` and
`TESSERA_IPC_SOCKET`:

```bash
./scripts/run-nested-session.sh
```

Inside the nested session, open two ordinary Wayland client windows (e.g., an
editor/target window and a separate human-control window), then inspect each
MCP profile in order using a fresh `TESSERA_MCP_INSTANCE_ID` and isolated
`TESSERA_MCP_DATA_DIR` per profile:

1. **Window scope (`TESSERA_MCP_MODE=window:<id>`)**:
   - Start `tessera-mcp serve` targeting window A (`window:<id>`), approve the
     pairing prompt, and run observe -> capture -> click -> text commit.
   - Type on the physical keyboard while window B is focused.
2. **Workspace scope (`TESSERA_MCP_MODE=workspace`)**:
   - Start `tessera-mcp serve` in `workspace` mode, call
     `interaction_domain_ensure`, launch a sandboxed app via
     `interaction_domain_launch_app`, and wait for `window_opened`.
   - First observe the primary human workspace while the agent acts in the
     background workspace, then switch to the agent mirror workspace to watch
     live operations.
3. **Desktop scope (`TESSERA_MCP_MODE=desktop`)**:
   - Start `tessera-mcp serve` in `desktop` mode and call
     `desktop_control` (`{"action":"start"}`).
   - Confirm the compositor-owned handoff dialog with a fresh pointer press
     and release on **Allow**.
   - Execute a desktop observation, capture, workspace switch or window focus,
     and a `desktop_global` click/type batch.
   - Move the physical pointer or press a normal key to pause control, then
     re-approve or press `Esc` to end control.

### Phase B: Layer 4 VT/DRM — Hardware Boundary Check (Optional)

Run only when verifying KMS plane fallback or physical seat preemption:

1. Start an isolated DRM session on a spare VT per
   [VT/DRM Verification](vt-drm-verification.md) with an opaque fullscreen
   dma-buf client eligible for `DirectScanout`.
2. Activate an agent session (`workspace` glow or `desktop` handoff) and
   inspect compositor logs / `tessera --json system frame-stats`.
3. End the agent session (or switch away from and back to the VT during an
   active `desktop` handoff).

---

## 5. Expected Results

| Scope / Phase | Observable pass criteria |
| :--- | :--- |
| **`window:<id>` (Nested)** | Only the anchored client group is transferred; window placement is preserved. On the visible mirror, `AgentFeedback` shows a semi-transparent mask, operation label, `tessera-ai` cursor sprite with action badge, click ripple (450 ms), and bottom-right Keycast HUD. Physical XDG cursor does not move; human typing reaches window B only. Directed `interaction_domain_capture` PNG contains neither `AgentFeedback` nor `WorkspaceGlow`. |
| **`workspace` (Nested)** | Sandboxed app opens in a background mirror workspace. While on the human workspace, only the compact top-edge background-operation pill (and overview shelf/status bar) indicates activity. Switching to the mirror workspace shows the cool-white four-strip `WorkspaceGlow` perimeter (220 ms fade-in, 450 ms action pulse) plus `AgentFeedback`, with full seat isolation from human input. |
| **`desktop` (Nested)** | Pairing alone does not activate control; a fresh press+release on **Allow** is required. While active, `PrivacyIndicator` keeps the **`AI • Esc`** capsule visible even with no capture or recent input, and desktop Keycast omits typed key text. Any physical human input or protected prompt pauses control immediately; `Esc` ends control and is consumed by the indicator without dismissing foreground app dialogs. |
| **Layer 4 VT/DRM** | While `WorkspaceGlow` or `AI • Esc` is visible, hardware bypasses (`DirectScanout` / `AbovePrimary`) fall back to Primary composition (rejection reason `WorkspaceGlow` / privacy indicator) so no client plane occludes trusted chrome. Once faded out and inactive, bypass resumes cleanly. Switching VTs ends any active `desktop` handoff immediately. |
