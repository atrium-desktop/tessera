# Computer-use roadmap

The target is a shared desktop where the human can keep typing in one
application while an Agent operates an explicitly delegated interaction
group, observes the result and returns control. This is the delivery plan
for [M10](roadmap.md#m10-the-agent-phase). The stages below describe
the evidence required to qualify that workflow.

## Starting point

Since native IPC 40 (current workspace protocol is 47), the [MCP bridge](../reference/tessera-mcp.md) implements
paired sessions, reviewed group handoff, a separate agent seat and virtual
output, a read-only human mirror, sandboxed launch, capture-pixel and
window-local input, committed text, recoverable receipts and bounded waits.
The [Wayland test](../../tests/e2e/real_wayland_mcp.rs) drives the bridge
with a scripted client and a test compositor. It checks client events and
file contents independently of dispatch. The remaining platform gates
below require separate evidence from the shipping compositor.

## Delivery sequence

| Stage | Responsible components | Dependencies and completion gate |
|---|---|---|
| 1. Exercise delegation and reclaim | Authority model, Wayland server and runtime trusted chrome | From the current build, record a nested baseline with two real Wayland clients. Show the full group before handoff, reject a changed preview, isolate physical typing and reclaim during a Shell stall. Cover sandbox launch separately from transferring a running process. |
| 2. Bind input to a captured scene | Capture runtime, Wayland scene and input routing, authority lease, native IPC | After stage 1, land strict image-space projection first. Exercise fractional scale, crops, transforms, popups and target-local positions end to end. Then admit unrelated repaint only where the receiving-surface proof holds. Measure retries and wrong-target deliveries separately. |
| 3. Recover dispatch and observe outcomes | Authority and runtime lifecycle, scoped IPC projection, MCP adapter | After the ownership baseline, develop alongside stage 2. Drop replies, query the reserved ID, saturate queues and race wait registration with an immediate client commit. A failed application operation must remain distinguishable from input delivery. |
| 4. Exercise real text, gestures and client cutover | Domain seat and text input, native client, MCP bridge and test clients | Integrate stages 1–3. Exercise shortcuts and press/move/release drags. For committed Unicode text, require a live text-input session on the intended domain seat and a purpose-appropriate target. Keep composition and surrounding-text access separate. Return unsupported if unavailable. Test Chinese input with an active human IME and preserve the human selection. Switch first-party clients and the native Actor contract in one release. |
| 5. Qualify the shared desktop | Runtime, presentation and platform maintainers | After stage 4, run the acceptance scenario below in nested and physical DRM sessions. Record build, backend, GPU, mode, scale, refresh, workload, sample counts, results and failures separately. |

The [decision registry](../adr/index.md) records accepted ADRs 0299
(delegation), 0300 (observed scene), 0301 (receipts and waits), 0309
(reviewed handoff and recovery), 0315 (workspace perimeter glow), and 0317
(computer-use scopes and temporary desktop handoff). Hardware qualification
remains open.

## Reproduce the automated checks

Build the bridge before running the fixture so the child process exercises
the current executable. Follow the [native build instructions](../how-to/build-and-run.md)
for Optics. Use a private runtime directory for the test compositor.

```bash
cargo build --locked -p tessera-mcp
cargo test --locked -p tessera-mcp
cargo test --locked -p tessera-tests --test integration
XDG_RUNTIME_DIR="$(mktemp -d)" cargo test --locked -p tessera-tests --test e2e real_wayland_mcp
```

| Evidence | Limit |
|---|---|
| [Scripted visual loop](../../crates/tessera-mcp/tests/e2e_computer_use_react.rs) covers group preconditions, occlusion, retained dialog facts and mismatched lifetimes. | The test supplies its own scene and visual detector. |
| [Wayland clients](../../tests/e2e/real_wayland_mcp.rs) record events, check a saved file and a failed overwrite, lose a reply and reconnect. | The fixture uses shared-memory pixels and simulated physical input. |
| [Runtime geometry](../../crates/tessera/src/runtime/tests.rs) and [authority tests](../../crates/tessera-authority/src/authority/observation.rs) check actual crop rounding and inverse transforms. | The managed output currently renders with the normal transform. Test GPU readback on each backend. |
| [IPC delivery tests](../../crates/tessera-ipc/src/server/tests.rs) and [integration tests](../../tests/integration/ipc/authority.rs) cover narrower grants and interrupted views. | Lock, VT and physical takeover under load require a dedicated session. |

## Acceptance scenario

1. Use an editor fixture with two toplevels on one connection, a transient
   save dialog, a repainted sibling surface and an observable save result.
   Send a known sequence of physical-seat text to an independent terminal
   fixture throughout the run. Count received events at each client.
2. Delegate the editor group. Capture a cropped image at fractional scale,
   drag-select text, enter Chinese text and activate Save. Repaint the
   sibling during inference. Insert a modal over the intended point before
   a second click. Require one correctly located first click and zero
   deliveries from the stale attempt. Assert that the terminal receives
   its exact sequence and retains its focus, selection and IME composition.
3. Lose a dispatch reply and recover through a new authenticated connection.
   Count deliveries. Observe the dialog even when it appears before the
   wait request. Run both a successful and a refused save. The fixture
   independently checks the resulting file or error and reports which
   evidence the caller could actually obtain.
4. Reclaim while an input batch is queued and while a drag is held. Repeat
   during ordinary Shell suspension and restart. Lock the session and switch
   VT with capture and wait work in flight. Assert zero new unauthorized
   events, pixels or observations, and zero stranded pressed inputs after
   takeover. Reconnect with another principal and attempt the same queries.
5. Repeat the workflow in a real toolkit editor and a browser, recording
   toolkit, version, surface layout, accepted/stale counts and visible result.
   The fixture supplies deterministic event counts. Real applications expose
   unsupported IME and single-surface rendering cases.
6. On DRM run paired trials with the same animated physical workload, fixed
   refresh and power profile, first without an Agent and then under sustained
   capture with a slow reader. Collect at least 10,000 physical flip intervals
   per condition in each of three pairs. Record P99 interval, missed refreshes
   (interval longer than 1.5 refresh periods), capture drops, queue high-water
   marks and action latency. Proposed release gate per pair: P99 increase at
   most 0.1 refresh period, at most one additional missed refresh per 10,000
   intervals, and bounded queues. Test idle physical outputs separately for
   unwanted wakeups. These are target budgets pending measurement.

## Repeatable qualification

### Self-contained Wayland and MCP probes

All automated Computer-Use tests are 100% self-contained in Rust (using in-repo
Wayland clients and `tessera-mcp`) with zero external Qt6, C++, Flatpak, or
browser dependencies:

```bash
cargo nextest run --locked -p tessera-mcp
cargo nextest run --locked -p tessera-tests --no-default-features --test integration -E 'test(mcp_bridge::)'
cargo nextest run --locked -p tessera-tests --test e2e -E 'test(real_wayland_mcp::)'
```

The real-Wayland E2E test launches a private Wayland compositor, two real
`wayland-client` windows (an editor and an independent human terminal), and
real `tessera-mcp serve` processes over MCP stdio. It exercises transfer,
PNG capture and chunk/CRC32 integrity, slow-reader backpressure across
independent bridge lifetimes, capture-pixel clicking, `zwp_text_input_v3`
text commit, concurrent human typing isolation, reclaim ahead of admitted
input, held-key/button release, and clean reset back to the human seat.

### Physical pacing

Use a dedicated logged-in DRM test session with fixed refresh and VRR off.
Keep the mode, power policy, scale, background and visible test window
unchanged. The runner never switches VTs, delegates a window or sends
input. Use only disposable content. The bridge still writes its usual
latest PNG in the private instance directory.

1. Build matching binaries and start the test compositor from the selected
   profile with a private log. Use the [normal DRM setup](../how-to/build-and-run.md)
   on the spare seat. Run these commands there, outside a live desktop.

   ```bash
   export TESSERA_DEV_PROFILE=release-fast
   ./scripts/run-drm-session.sh --build-only
   cargo build --locked --profile "$TESSERA_DEV_PROFILE" -p tessera-tests \
     --no-default-features --features window-pacing --bin tessera-window-pace
   umask 077
   export TESSERA_LOG_FORMAT=json
   export RUST_LOG=info,tessera::app_frame=trace,tessera::scanout=trace,tessera::computer_use=trace
   ./scripts/run-drm-session.sh --no-build >compositor.log 2>&1
   ```

2. Pair a dedicated test instance, grant session capture and delegate one
   static test toplevel using the [reviewed handoff](../reference/tessera-mcp.md).
   Drive the `tessera-window-pace` client for baseline and loaded runs under
   the same fixed mode, scale, and power policy, then correlate the client
   JSONL, MCP bridge trace (`TESSERA_MCP_TRACE=1`), and compositor JSON log
   (`tessera::app_frame`, `tessera::scanout`, `tessera::computer_use`) offline.

Target release gates per pair: P99 increase at most 0.1 refresh period, at most
one additional missed refresh per 10,000 intervals, zero extra flips during
loaded idle, bounded queues, and sustained slow-reader backpressure.

This measures serialized slow-reader pressure. Measure action latency in
a separate application trial with the same build. Check physical focus,
selection and IME composition, Shell suspension and restart, lock and VT
loss with held input, pending waits and capture on the spare seat. Keep
those results separate from fixture results and the pacing verdict.

## Optional integrations

The native workflow stands on its own. Add the following integrations
independently when a consumer can exercise their contracts.

- **Application semantics.** Use an external AT-SPI consumer or a cooperating
  application for an explicitly authorized window. Demonstrate rejection of
  same-process sibling windows and revocation at delivery before exposing
  application content. Toolkit providers own control semantics.
  [AT-SPI architecture](https://gnome.pages.gitlab.gnome.org/at-spi2-core/devel-docs/architecture.html)
- **Continuous vision.** First profile the existing single-image path.
  If a measured workload benefits, extend stream targeting to the directed
  domain with bounded buffers, explicit release and independent pacing.
  Stop production on authority loss and drop obsolete frames on pressure.
  Only an observation carrying the evidence in ADR-0300 can authorize
  image-space input. [Existing frame sources](screen-capture.md)
- **Remote desktop.** The external Portal backend can serve authorized
  sessions over ScreenCast/PipeWire and RemoteDesktop/EIS. It must revoke
  both media and input on session closure. Remote input has the semantics
  advertised by its Portal session. Keep observation-bound Actor dispatch
  on the native interface. [Portal coverage](../reference/portal.md),
  [ScreenCast](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.ScreenCast.html)
  and [RemoteDesktop](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.RemoteDesktop.html).
