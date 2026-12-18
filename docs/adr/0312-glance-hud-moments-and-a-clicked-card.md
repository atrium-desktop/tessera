---
id: ADR-0312
title: "The Glance HUD Shows Moments and a Clicked Card at Its Mount"
status: accepted
date: 2026-12-15
scope: shell/glance-hud, shell/osd, protocol/shell, hot-zones, system/battery
superseded_by: null
negative_knowledge: true
---

# 0312. The Glance HUD Shows Moments and a Clicked Card at Its Mount

- Status: Accepted
- Date: 2026-12-15
- Deciders: Tessera Maintainers
- Amends: [ADR-0255](0255-pure-dock-and-transient-glance-hud.md) (the Glance HUD's trigger, content, placement and input contract; the pure Dock stands), [ADR-0214](0214-tiered-system-readings-and-a-barrier-only-at-the-end.md) (the transient reading becomes a Glance HUD moment at the HUD's mount; the tiers and the barrier stand), [ADR-0213](0213-flat-chrome-and-removal-of-the-status-hud.md) (still no persistent status)
- Amended by: [ADR-0313](0313-privacy-indicator-outranks-every-presentation.md) — recording and the microphone leave the moments and the card for the always-on privacy indicator; [ADR-0327](0327-component-owned-motion-and-skylight-privacy-fusion.md) — Skylight morphs out of the centered privacy capsule and drops redundant battery prose captions
- Related: [ADR-0254](0254-dual-channel-reachability-and-component-mounted-hot-zones.md), [ADR-0297](0297-shell-client-panel-role-and-supervision.md), [ADR-0308](0308-adaptive-hot-zones-and-notification-placement.md), [ADR-0128](0128-peer-identity-bound-built-in-scopes-and-capture-indicator.md), [ADR-0216](0216-audio-subsystem-owns-both-directions-and-capture-is-a-privacy-reading.md), [ADR-0166](0166-decoupled-native-accessibility-architecture-across-compositor-and-optics.md)

---

## Context and Problem Statement

Two floating status surfaces had grown side by side:

- the **system OSD** (ADR-0214): one reading raised by a change, centred above
  the Dock;
- the **Glance HUD** (ADR-0255): a read-only line raised by `Double Super`, a
  workspace switch, or a top-edge Hot Zone with a **hover** trigger.

They drew the same readings in two places with two looks. The HUD also failed
on its own:

1. **Hover raised it by accident.** The top edge is where the pointer goes for
   title bars, tabs and menus; a dwell there cannot tell reaching from asking.
2. **It read as a debug line**: one label —
   `14:32 | Workspace 2/4 | Home-WiFi · Bluetooth · 80% · Volume 40% · DND` —
   with no hierarchy and every reading shown whether or not it said anything.
3. **A level could not be interpreted.** `80%` does not answer how long. The
   status model carried only a level and a charging flag, read from the first
   `BAT*` directory alone, so a machine with two packs reported half its
   battery.
4. **It read the wrong output.** The workspace position came from the
   workspace model's first output, whose order is not the server's: on a
   multi-output machine the HUD could report another monitor's workspace.
   The compositor also raised it for a switch on any output.

## Decision Drivers

- A pass along an edge must never raise chrome; opening is a decision.
- One floating status surface, one place, one look.
- One battery policy: `[battery] warn_at`.
- Show what is not normal; say nothing about what is.
- A level is read as time, and the time is steady.
- The surface lives where its Hot Zone is mounted, on any edge or corner.
- Observed, not inferred (ADR-0216): the HUD reports what the snapshots say.
- Zero idle cost.

## Considered Options

- Keep the OSD and the HUD separate and restyle the HUD.
- A persistent marker at the mount plus the card.
- **One HUD body at the mount, in two forms: moments and the card**, chosen.

## Decision Outcome

### One body, two forms

`GlanceHud` (shell process) owns one floating body placed against the
component's primary Hot Zone binding (`glance-hud`), `10 px` inside the
mounted edge or corner and centred on the slot's position along the edge;
with no binding it sits top centre. The body grows out of the mounted edge,
reshapes between forms, and folds back into the edge.

- **A moment** — one reading, about two seconds, never taking input. A newer
  moment replaces the current one. Sources:
  - every former OSD reading (`show_osd`: volume, brightness, a wireless or
    Bluetooth link, an audio output, a battery threshold above the lowest
    `warn_at`), drawn as a glyph, the headline, an optional detail line and,
    for level kinds, a bar;
  - the HUD's own output switching workspace: "Workspace 2/4" with dots. The
    HUD observes this in the workspace snapshot, so a switch from a key, a
    gesture, the Overview, IPC or an agent reads the same. The first snapshot
    is a state, and a hotplug that moves the HUD to another output is not a
    switch.
- **The card** — a summary opened by a click on the HUD's Hot Zone,
  `Double Super` or the `glance_hud` key binding, all of which toggle it
  (`present(glance, toggle)`). It shows the time and date, one dot per
  workspace (a count past nine), icons only for readings that differ from
  normal (Wi-Fi dimmed when off or unlinked, a connected Bluetooth device as
  headphones when it is audio, mute, Do Not Disturb), and a battery gauge
  whose fill is the level, green with a bolt while charging, captioned with
  what the level means: *2 h 15 min left*, *Full in 40 min*, *Calculating…*,
  *Charged*, *Plugged in*.

  The card is a popup. It stays until dismissed: while it is open its input
  region is the whole output, a press on it opens the Control Center, and a
  press anywhere else closes it (the press is consumed, as a dismissed popup's
  is). The keyboard is never taken, so typing still reaches the focused
  window. While open it wakes once per wall-clock minute for its clock.

  A reading that arrives while the card is open does not replace it: the card
  extends below its content and shows the reading for the moment's lifetime.
  The workspace moment is not shown there; the card's dots already move.

  When immersive chrome takes the output (Pivot, a sheet, the Overview, the
  window switcher, a modal prompt), the card closes and does not open beneath
  it: two surfaces would share one press.

  Lifetimes read the monotonic clock. The shell clamps the frame delta for
  motion, so a timer that summed it would outlive its deadline by every idle
  gap it slept through, the defect the OSD and the old HUD carried.

  A moment's headline already carries its number ("Volume · 40%"), so the
  level is drawn only as the bar. A radio's glyph follows the radio's live
  state (Wi-Fi dimmed, Bluetooth crossed out when off).

The `glance-hud` Hot Zone's default trigger becomes **click**. `SystemOsd` is
removed; `OsdParams` and the `show_osd` event remain the moment's feed. The
`show_glance` event is retired: version 5 never sends it, and it keeps its
opcode so later events keep theirs.

### Which output

All chrome, compositor and shell, lives on the first output the server
reports (ADR-0297); the HUD is drawn there. It reads that output in the
workspace model by connector (`SystemStatus.display.outputs[0]`), never by
the model's order. Chrome on every output is a shell-wide decision (the Dock,
the Control Center and the notifications would move with it) and is out of
this record's scope.

### One battery policy

Whether a level is low is `[battery] warn_at`, evaluated by the compositor:
thresholds above the lowest raise a moment, the lowest raises the barrier
(ADR-0214 unchanged). The card keeps no threshold of its own: its gauge is
green while charging and neutral otherwise.

### The battery reading

- **Every system battery.** A system battery is a `power_supply` of `type`
  `Battery` whose `scope` is not `Device`: the classification the power
  source (ADR-0252) already used, now shared, instead of a `BAT*` name match
  that missed `CMB0`-style names. All system batteries fold into one reading:
  the level is energy-weighted when every pack reports energy (otherwise the
  mean of firmware levels); any pack charging makes the whole charge, else any
  discharging makes it discharge; the rate sums the packs moving that way.
  Charge firmware (`charge_*`, `current_now`) is converted to energy through
  `voltage_min_design` (or `voltage_now`); a signed rate is read as its
  magnitude.
- **A steady estimate.** `BatteryStatus.time` is `Unknown`, `Estimating` or
  `Minutes`. The host keeps a `BatteryEstimator`: the rate is smoothed
  exponentially (time constant 60 s), a direction change (a plug, an unplug)
  restarts it and reads `Estimating` for 30 s, and the result is quantized
  (1 min under 15 min, 5 min under 2 h, 15 min beyond). No estimate is shown
  for a held battery, a missing draw, or one past 48 hours. The material
  power ceiling (ADR-0252) ignores a moving estimate. The Control Center's
  battery label and `tessera system status` show the same time.

### Invariants & Behavioral Boundaries

- `[INV-GLANCE-01] Bounded input`: a moment never takes input; the open card
  takes the pointer over the output so an outside press dismisses it; the
  keyboard is never captured.
- `[INV-GLANCE-02] Zero idle cost`: once the body has folded, the HUD submits
  no damage, requests no frames or wake, and has no input region.
- `[INV-GLANCE-03] One body`: one form at a time; a moment replaces a moment,
  the card replaces a moment, and a reading joins an open card.
- `[INV-GLANCE-04] Mount-following`: both forms are placed from the
  component's primary Hot Zone binding.
- `[INV-GLANCE-05] One battery policy`: no Glance code compares a battery
  level against a threshold; `[battery] warn_at` is the only low policy.
- `[INV-GLANCE-06] Exceptions only`: a reading in its normal state (connected
  Wi-Fi, wired network, no Bluetooth link, audible sound) never appears in the
  card's icons.
- `[INV-GLANCE-07] Own output, observed`: the HUD reads and announces the
  output it is drawn on, matched by connector, from the workspace snapshot.
- `[INV-BATTERY-01] Whole machine`: the battery reading folds every system
  battery; peripherals never count.

## Rejected Alternatives & Negative Knowledge

### Keeping hover and restyling
- **Why rejected**: The defect was the trigger.

### A persistent marker at the mount
- **Why considered**: The workspace number and privacy alerts always visible.
- **Why rejected**: Its battery alert duplicated `[battery] warn_at` with a
  second, disagreeing threshold; reporting a change is a moment's job; and it
  had to be drawn by the compositor, with a request to hide it under the card,
  because in the shell panel's single buffer a badge on the edge opposite the
  Dock made the idle buffer the size of the output.

### Keeping the OSD separate
- **Why rejected**: Two surfaces drawing the same readings in two looks and
  two places. Hardware keys are pressed without looking at the Dock; one
  learned place is worth more.

### Closing the card on timers
- **Why considered**: The shell sees no press outside its input region.
- **Why rejected**: A card that leaves on a timer is gone while it is still
  being read. A popup's whole-output input region is the standard answer and
  needs no protocol: the panel's input region may exceed its painted pixels
  (ADR-0297).

### A moment replacing the open card
- **Why rejected**: A volume key would close a card the user just opened.

### Closing the card with Escape
- **Why considered**: Keyboard dismissal is conventional for popups.
- **Why rejected**: The card never takes the keyboard, so Escape belongs to
  the focused window (an editor, a dialog); intercepting it while the card is
  open would steal it. `Double Super` and the key binding toggle the card from
  the keyboard.

### Announcing moments to screen readers here
- **Why considered**: Peer desktops announce OSD changes.
- **Why deferred**: The shell's accessibility bridge (ADR-0166) is not wired
  into either process yet. Announcements are one event of that bridge, and
  belong in its wiring, not in a component-local channel.

### Showing moments on the lock screen
- **Why considered**: A volume key works while locked and its moment is not
  seen.
- **Why rejected**: The lock client owns the locked output and is a
  deliberately small security boundary; feeding it status widens that
  boundary for low value. Battery safety while locked is the barrier and the
  suspend policy's.

### Moving the HUD to the focused output
- **Why deferred**: The shell, and all compositor chrome, lives on one output
  (ADR-0297). Moving the HUD alone would split the desktop's chrome across
  monitors; the decision is the shell's.

### Showing every reading in the card
- **Why rejected**: It is what made the old line unreadable. The Control
  Center is the complete view; the card is the exceptions.

## Consequences

### Positive
- One floating status surface at one learnable place, following the mount.
- No accidental raises from the edge; no persistent pixels over windows.
- Battery state reads as steady time for the whole machine.
- Workspace feedback is true for the output it is shown on, whatever caused
  the switch.

### Negative / Trade-offs
- No persistent workspace number: a switch is announced once, and the card
  shows the position on request.
- A switch on another output raises nothing; that output has no chrome.
- While the card is open, the press that dismisses it does not reach the
  window beneath, and pointer motion over windows is not delivered.
- Readings no longer sit above the Dock; with the default mount they appear at
  the top centre. While a moment or the card is up on the edge opposite the
  Dock, the shell panel's buffer spans both, as the old HUD's did.
- `tessera_shell_v1` moves to version 5 (`present` gains `glance`;
  `show_glance` retired); the shell binds version 5 only.
