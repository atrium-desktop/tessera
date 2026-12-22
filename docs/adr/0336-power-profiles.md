---
id: ADR-0336
title: "Named power profiles and a lock-relative display deadline"
status: accepted
date: 2026-12-20
scope: [desktop/power, session/idle]
superseded_by: null
negative_knowledge: true
---

# 0336. Named power profiles and a lock-relative display deadline

- Status: Accepted
- Date: 2026-12-20
- Supersedes [ADR-0140](0140-session-power-modes.md)

## Context

A developer leaving a long build needs a locked session, a dark screen and
a running machine. The previous three masks could only remove timers, and
a display deadline relative to the last input left manual locks lit for
minutes. Battery and external power shared one set of deadlines.

## Decision

The desktop model owns defaults and validation. Every named profile carries
two complete policies. Settings edits the collection and default selection
in one revisioned transaction. Control Center and CLI select an existing
name for this login. A changed collection replaces that selection. Unrelated
reloads preserve it. No behavior depends on a special name.

The compositor picks the power source from the host probe, masks operations
owned by an outer session, and sends only a resolved policy to the supervised
coordinator. New settings replace live timers. Connections holding application
inhibitors survive normal changes. The display notification starts when the
locker confirms a secure frame. A confirmed lock is also required for idle
suspend. Input wakes a locked display. A change while blanked retains the
wake notification. Explicit lock and lock before sleep bypass the timers.

A profile controls inactivity. The host retains lid, thermal and critical
battery handling. Session settings cannot disable these safeguards.
Application inhibition follows the existing Wayland and portal contracts.
An idle block can delay automatic lock. A sleep block alone cannot keep the
display lit. No CPU load or process-name heuristic can reliably infer intent.

## Alternatives and trade-offs

More fixed modes or an independent keep-awake switch would create conflicting
sources of truth. Editing a copy gives each use case explicit values. Separate
timed overrides would also need expiry and precedence rules. Defer them until
there is a concrete need beyond the session picker.

Keeping jobs running on battery costs energy. The supplied energy-saver
profile opts into automatic suspend. The recommended profile leaves it off.
An imported explicit legacy policy keeps its previous sleep setting. The
old absolute blanking deadline translates into a delay after automatic lock.

Protocol 50 changes the settings shape and removes fixed-mode actions.
Upgrade first-party components together. The existing authorization split
between selecting a profile and writing settings remains in force.

## Verification

Desktop tests pin both power sources, name resolution and validation.
Config and IPC tests exercise import and round trips. Settings tests cover
draft isolation, restore and invalid edits. Session tests check source
changes, unknown selections and reloads. Coordinator tests check the
absence of unlocked display timers and the secure output gate.

On a direct session, run a background counter across manual lock, blank,
wake and unlock. Repeat with video playback and a power-source change.
Check that the counter continues, the lock remains visible on wake and
video release starts a fresh idle interval. Use a disposable session for
suspend, hotplug and locker-failure tests.
