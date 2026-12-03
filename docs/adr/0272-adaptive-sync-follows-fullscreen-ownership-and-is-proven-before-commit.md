---
id: ADR-0272
title: "Adaptive sync follows fullscreen ownership and is proven before it is committed"
status: accepted
date: 2026-11-28
scope: config, desktop/output, composite/presentation, platform/drm, runtime
superseded_by: null
negative_knowledge: true
---

# 0272. Adaptive Sync Follows Fullscreen Ownership and Is Proven Before It Is Committed

- Status: Accepted
- Date: 2026-11-28
- Deciders: Tessera Maintainers
- Related: [ADR-0271](0271-content-type-hints-connector-content-type-and-screensaver-inhibit-bridge.md)
  (shares its fullscreen-ownership signal),
  [ADR-0077](0077-presentation-domain-redraw-state-machine.md) (redraw state
  machine), [ADR-0219](0219-asynchronous-direct-scanout-and-wp-tearing-control.md)

---

## Context and Problem Statement

Tessera ran every output at a fixed refresh rate. Games and video players
whose frame rate does not divide the mode's rate stutter, or tear when they
opt into async flips. KMS exposes adaptive sync through the immutable
connector `vrr_capable` and the CRTC `VRR_ENABLED`, but enabling it everywhere
has costs on a desktop. A mostly static scene lets the refresh rate drop to
the panel's floor, where some panels (OLED especially) flicker or shift
gamma, and pointer motion becomes uneven.

## Decision Drivers

- VRR must help when one client paces an output and must not degrade the
  ordinary desktop.
- The signal that toggles it must be stable. Flipping VRR on every
  cursor-over-scanout change is worse than never enabling it.
- A driver that refuses `VRR_ENABLED` must never turn presentation into a
  commit-failure loop.

## Considered Options

- **Option 1**: Per-output `vrr = "off" | "on" | "auto"`. `auto` engages
  while a fullscreen window owns the output. Every change is proven with
  `TEST_ONLY` first.
- **Option 2**: Engage VRR while the output is in direct scanout.
- **Option 3**: Always on when capable.

## Decision Outcome

Chosen option: Option 1.

1. **Policy.** `[[output]] vrr` selects `VrrMode::{Off, On, Automatic}`, and
   the default is `off`. `tessera_composite::presentation::vrr_wanted` is the
   pure decision. It is never on for an incapable connector. `On` means
   always, and `Off` means never. `Automatic` engages while
   `output_fullscreen_owner` finds a fullscreen window covering the output,
   whether or not that window declares a content type, except a declared
   *photo*: a still image would only sink to the panel's low-refresh floor.
2. **Discovery.** The DRM backend programs `VRR_ENABLED` only for a
   connector whose `vrr_capable` reads 1, and reports that as
   `OutputInfo::vrr.capable`. Whether VRR is engaged is runtime state
   (`output_vrr`), not part of the output snapshot, because it changes
   whenever a fullscreen window comes and goes.
3. **Proven, then restated.** Each output tracks the wanted and the accepted
   value. A change goes to the kernel as a CRTC-only `TEST_ONLY`, and only an
   accepted value is ever committed. Every primary commit restates the
   accepted value. Sessions start with it off, which clears whatever a
   previous DRM master left enabled. A VT return or modeset restates it like
   any other commit.
4. **Evaluation cadence.** The runtime re-evaluates on window-signature
   changes, output changes, and config reloads, never per frame. A refused
   request is retried only when one of those inputs changes.
5. **Scheduling and feedback.** The redraw state machine already renders as
   soon as damage arrives and the previous flip has retired, so it follows
   the client's rate without change. The 1 s presentation watchdog and flip
   timeouts are orders of magnitude above the longest VRR interval (the
   panel's minimum rate, plus low-framerate compensation). `wp_presentation`
   keeps reporting the mode period as `refresh`, which the protocol permits
   for a variable-rate output (the fastest rate). Its flags continue to make
   no VSYNC claim.

### Invariants & Behavioral Boundaries

- `[INV-ARCH-168] Adaptive Sync Is Policy-Gated, Proven, and Watchdog-Safe.`
  VRR is requested only as `vrr_wanted` decides. Commits carry only a
  `TEST_ONLY`-accepted `VRR_ENABLED`. Variable flip intervals between the
  panel floor and the mode rate never trip the presentation watchdog or lose
  a queued redraw.
  **Enforcement:** `test_inv_arch_168_vrr_policy_across_modes_and_content`,
  `test_inv_arch_168_commits_carry_only_the_accepted_vrr_value`, and
  `test_inv_arch_168_variable_flip_latencies_never_trip_the_watchdog`
  (48–144 Hz swing plus 30 Hz LFC).

## Rejected Alternatives & Negative Knowledge

### Option 2: Engage VRR during direct scanout
- **Why considered**: Direct scanout is the clearest "one client owns the
  output" moment.
- **Why rejected**: The decision flips whenever the pointer, a
  notification, or chrome appears over the client. Each flip would change
  the refresh behavior mid-game. Fullscreen ownership is the same intent
  without the churn.

### Option 3: Always on when capable
- **Why rejected**: It causes static-desktop flicker on susceptible panels
  and uneven pointer motion. `on` remains available for users whose panel
  handles it.

### Do not report `refresh = 0` under VRR
- `0` means "unknown" to clients. Frame pacers then lose their only cadence
  hint. The protocol explicitly allows the fastest rate for variable-rate
  outputs.

## Consequences

### Positive
- Fullscreen games and video run at their own rate on capable displays,
  without tearing.
- The ordinary desktop is unchanged by default.

### Negative / Trade-offs
- Off by default: users opt in per output (via config or System Settings'
  Display page, persisted through `ConfigEdit::SetOutput`) until hardware
  validation across panels justifies `auto` as the default.
- Cursor-only commits on VRR-engaged outputs are throttled to the client's
  recent cadence (`VrrCursorThrottle`, bounded to 16–42 ms) and deferred while
  a content flip is in flight, avoiding refresh-rate spikes from high-rate
  pointer motion.
- Protocol version 36 exposes `OutputInfo::vrr` (`capable` and live `engaged`)
  over IPC alongside `DisplaySettings::vrr` and `DisplayStatus::vrr_modes`.
