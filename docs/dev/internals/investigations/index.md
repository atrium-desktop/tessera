# Issue Triage

Case-based debugging knowledge for attributing bug reports between
tessera and everything around it — clients, toolkits, drivers, the
session stack. This directory collects triage know-how so a familiar
symptom resolves in minutes instead of reopening a finished
investigation.

Each page covers one symptom class and captures:

- the invariants that define correct compositor behavior for that
  class,
- a fast diagnostic recipe (protocol traces, logs, reproduction),
- the attribution conclusion and where a fix belongs,
- confirmed third-party behaviors that tessera must not work around.

The shared policy: land a compositor change only when evidence shows
tessera violating the protocol or its own invariants; report confirmed
client bugs upstream and record them here. See
[ADR-0001](../../../adr/0001-scope-and-responsibility-boundary.md) for the
responsibility boundary this follows.

## Cases

| Page | Symptom class |
|------|---------------|
| [Session failure diagnostics handoff](session-failure-handoff.md) | Investigate a stalled compositor followed by SIGKILL, distinguish OOM from realtime limits, and recover previous-session evidence |
| [Cursor Issue Triage](cursor.md) | Cursor appearance and behavior: client vs compositor attribution |
| [Popup Positioning Issue Triage](popup-positioning.md) | Popup, card, and transient window placement: client vs compositor attribution |
| [Chrome Animation, Frame-Clock, and Dock State-Machine Triage](chrome-animation-and-backdrop-coherence.md) | Frame drops during fades, double-edge ghosting, swapchain ring flickering, a frame clock that never idles, and Dock autohide/dwell deadlocks |
| [Fullscreen and Uncapped Client Frame-Pacing Triage](fullscreen-frame-pacing.md) | Low frame rate in a fullscreen or V-Sync-off client: buffer-release starvation, scanout rejection, and redundant GPU work under an opaque surface |
| [Video GPU performance handoff](video-gpu-handoff.md) | High Render usage during covered video, image history and independent Chrome engine controls |
| [Window Update Pacing Triage](window-update-pacing.md) | Distinguishing a delayed application buffer, compositor submission, disjoint-damage GPU work, and physical DRM flip on a fixed-refresh output |
| [SHM Damage and Viewport Coordinate Triage](shm-damage-and-viewport-coordinates.md) | SHM text/caret rollback, partial fractional-scale refreshes, viewport-crop stale bands, and frame-damage overflow |
| [Overview Pacing Triage](overview-pacing.md) | Reading overview pacing traces, distinguishing GPU time from frame cadence, and spotting snapshot upload regressions |

## Adding a case

Write one page per symptom class. State the invariant first, then the
recipe, then the outcome; keep traces short and greppable. Register the
page in the table above.
