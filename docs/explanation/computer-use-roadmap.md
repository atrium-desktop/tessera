# Computer-use roadmap

The target is a shared desktop where the human can keep typing in one
application while an Agent operates an explicitly delegated interaction
group, observes the result and returns control. This is the delivery plan
for [M10](roadmap.md#m10-the-agent-phase). The stages below are proposed
work, ordered by dependency. A stage closes on recorded evidence.

## Starting point

The v0.0.112 tree implements paired Actors, scoped sessions, group transfer,
a read-only human mirror, an independent seat and virtual output, sandboxed
launch, and a journal. Native IPC protocol 37 and MCP expose window
observations, directed PNG captures and bounded window-local input with
single-use tokens. They return receipts for compositor dispatch. The shipped
smoke probe transfers a selected window and exercises one pointer move.
Image-space targeting, recoverable receipts and waits described below are
proposals. The repository's [MCP reference](../reference/tessera-mcp.md)
describes the shipped tools.

## Delivery sequence

| Stage | Responsible components | Dependencies and completion gate |
|---|---|---|
| 1. Exercise delegation and reclaim | Authority model, Wayland server and runtime trusted chrome | From the current build, record a nested baseline with two real Wayland clients. Show the full group before handoff, reject a changed preview, isolate physical typing and reclaim during a Shell stall. Cover sandbox launch separately from transferring a running process. |
| 2. Bind input to a captured scene | Capture runtime, Wayland scene and input routing, authority lease, native IPC | After stage 1, land strict image-space projection first. Exercise fractional scale, crops, transforms, popups and target-local positions end to end. Then admit unrelated repaint only where the receiving-surface proof holds. Measure retries and wrong-target deliveries separately. |
| 3. Recover dispatch and observe outcomes | Authority and runtime lifecycle, scoped IPC projection, MCP adapter | After the ownership baseline, develop alongside stage 2. Drop replies, query the reserved ID, saturate queues and race wait registration with an immediate client commit. A failed application operation must remain distinguishable from input delivery. |
| 4. Exercise real text, gestures and client cutover | Domain seat and text input, native client, MCP bridge and test clients | Integrate stages 1–3. Exercise shortcuts and press/move/release drags. For committed Unicode text, require a live text-input session on the intended domain seat and a purpose-appropriate target. Keep composition and surrounding-text access separate. Return unsupported if unavailable. Test Chinese input with an active human IME and preserve the human selection. Switch first-party clients and the native Actor contract in one release. |
| 5. Qualify the shared desktop | Runtime, presentation and platform maintainers | After stage 4, run the acceptance scenario below in nested and physical DRM sessions. Record build, backend, GPU, mode, scale, refresh, workload, sample counts, results and failures separately. |

Stages 1–4 have implementation and test owners inside the existing crates.
The three draft decisions are ADR-0299 (delegation), ADR-0300 (observed
scene), and ADR-0301 (receipts and waits) in the
[decision registry](../adr/index.md). Their approval and implementation
status are tracked separately from hardware qualification.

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
