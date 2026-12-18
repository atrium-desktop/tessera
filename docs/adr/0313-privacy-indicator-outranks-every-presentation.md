---
id: ADR-0313
title: "The Privacy Indicator Outranks Every Presentation"
status: accepted
date: 2026-12-15
scope: compositor/chrome, shell/privacy, presentation/scanout, audio, capture
superseded_by: null
negative_knowledge: true
---

# 0313. The Privacy Indicator Outranks Every Presentation

- Status: Accepted
- Date: 2026-12-15
- Deciders: Tessera Maintainers
- Amends: [ADR-0128](0128-peer-identity-bound-built-in-scopes-and-capture-indicator.md) (§4's recording pill becomes a dot in the privacy indicator, without a count), [ADR-0216](0216-audio-subsystem-owns-both-directions-and-capture-is-a-privacy-reading.md) (`microphone_active` gains an always-on indicator beside the Control Center banner), [ADR-0312](0312-glance-hud-moments-and-a-clicked-card.md) (recording and the microphone leave the Glance HUD's moments and card)
- Amended by: [ADR-0327](0327-component-owned-motion-and-skylight-privacy-fusion.md) — the privacy capsule sits centered on Skylight's Hot Zone mount as its non-collapsed resting state and fuses with expanded Skylight forms
- Related: [ADR-0235](0235-overlay-offload-is-a-topmost-opaque-single-surface-candidate.md), [ADR-0237](0237-a-direct-scanned-primary-excludes-overlay-offload.md), [ADR-0227](0227-a-timed-chrome-strip-owns-a-retirement-window.md)

---

## Context and Problem Statement

ADR-0128 §4 requires a persistent, non-interactive recording indicator that
does not step aside for a fullscreen window, and ADR-0216 makes
`microphone_active` an observed privacy reading. Neither had a surface: the
recording pill was lost in the chrome consolidations (ADR-0213, ADR-0255), so
`capture_streams` had no consumer, and the microphone was visible only in the
Control Center banner. ADR-0312 briefly announced both as two-second Glance
HUD moments, which is weaker than every current desktop and phone: macOS, iOS,
Android, Windows and GNOME show a mark for as long as the capture lasts.

Tessera also runs agent workspaces that may capture, which makes an always-on
answer to "is anything recording or listening" a security property, not
decoration.

## Decision Drivers

- Visible for exactly as long as a capture is live, whatever else is on
  screen.
- One surface for privacy state; nothing else duplicates it.
- Zero cost while nothing is captured.
- Simplest mechanism that meets the above on every backend.

## Considered Options

- Moments only (ADR-0312 as first written).
- **A compositor chrome component that participates in every pass**, chosen.
- A dedicated hardware overlay plane for the indicator.

## Decision Outcome

### The indicator

`PrivacyIndicator` is compositor chrome, registered last so it stacks above
all other compositor chrome. While a capture is live it draws a small capsule
holding one dot per capture: red (the critical tone) while the screen is
recorded or cast (`capture_streams > 0 || cast_streams > 0`), orange (the
warning tone) while `microphone_active`. Screen first. With nothing captured
it is absent and claims nothing.

It sits beside the Glance HUD's largest form (the card) at the HUD's Hot Zone
mount: toward the output's interior along a horizontal edge or corner, under
the HUD on a vertical edge, on the other side when there is no room, and top
centre when the HUD is unmounted. The place a user looks for status also
answers "is anything listening", and the HUD never covers it.

It takes no pointer or keyboard input and cannot be dismissed (ADR-0216's
rejection of a dismissible banner applies unchanged). It shows no count and no
application name: the Control Center banner and the stream registry are where
detail lives.

Recording and the microphone are removed from the Glance HUD's moments and
card icons: privacy state has one surface.

### It participates in every pass

`Chrome::privacy_indicator` marks a component that takes part in every shell
pass: through modal prompts, exclusive presentations, the window switcher and
the screenshot freeze (`participates_in_shell_pass` returns early for it). It
is reserved for chrome that reports a live capture.

### It outranks direct scanout

While visible, the indicator reports `requires_composition`, so a fullscreen
client that would otherwise scan out directly is composited
(`composition_requirements` names `PrivacyIndicator` as the blocker). The
trade is explicit: privacy wins over the zero-GPU path. At rest the indicator
is static: no animation frames, no wake, and damage only on the frame its
dots or its place change, followed by the bounded retirement drain of
ADR-0227. On an ordinary composited desktop its steady-state cost is nil.

### It is part of captured frames

Captures read back the presented frame, so the indicator appears in
screenshots and recordings, as ADR-0128 §4 already stated. Excluding it would
need a second render per captured frame; a recording that shows it was being
recorded is honest.

### Invariants & Behavioral Boundaries

- `[INV-PRIVACY-01] Always while live`: visible exactly while a capture is
  live, in every presentation state, fullscreen included.
- `[INV-PRIVACY-02] Not interactive`: never takes the pointer or the
  keyboard; cannot be dismissed.
- `[INV-PRIVACY-03] Static`: no animation frames or wake; damage only when its
  dots or its place change.
- `[INV-PRIVACY-04] One surface`: no other chrome reports recording or
  microphone state as an indicator; the Control Center banner is a control,
  not an indicator.
- `[INV-PRIVACY-05] Reserved participation`: only a privacy indicator
  overrides `Chrome::privacy_indicator`.

## Rejected Alternatives & Negative Knowledge

### Moments only
- **Why considered**: No persistent pixels.
- **Why rejected**: A two-second notice is missed and says nothing an hour
  later. Every peer platform keeps the mark for the capture's duration.

### A hardware overlay plane
- **Why considered**: Avoid compositing a fullscreen client just for a dot.
- **Why rejected for now**: Overlay offload is opt-in, one overlay per output,
  and never chrome (ADR-0235); a direct-scanned primary excludes overlays
  (ADR-0237), which is exactly the case it would serve. Plane counts, alpha
  blending support and `TEST_ONLY` acceptance vary by driver, the nested
  backend has no planes, and the dot would compete with a video overlay. A
  plane can only ever be an optimization over this composited path, which
  must exist as the fallback.
- **Follow-up**: if measurement shows the fullscreen-plus-capture case costs
  meaningful power, extend ADR-0235/ADR-0237 with a direct-scanned primary
  plus a compositor-owned indicator plane, proven by `TEST_ONLY` on each
  change and falling back to composition on rejection. The indicator must
  never be hidden to keep scanout.

### Excluding it from captures
- **Why considered**: macOS keeps its indicator out of recordings.
- **Why rejected**: Captures are frame readbacks; exclusion would add a render
  per captured frame for a cosmetic difference.

### Following the Glance HUD's visibility rules
- **Why rejected**: The HUD folds away and hides under nothing it needs to
  survive; a privacy mark must outlive every presentation.

## Consequences

### Positive
- ADR-0128 §4 has a surface again, and the microphone gets the indicator
  peers provide.
- Zero cost when nothing is captured; nil on an ordinary desktop.

### Negative / Trade-offs
- Like all chrome, the indicator is drawn on the first output only (ADR-0297);
  a capture is not marked on other monitors until chrome spans every output.
- A fullscreen game or video loses direct scanout while the microphone or a
  capture is live (voice chat while gaming).
- Microphone latency is ADR-0216's full-probe cadence: a capture opened
  between probes appears on the next one.
- The capsule covers a few pixels beside the HUD's mount while a capture is
  live.
