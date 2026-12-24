---
id: ADR-0342
title: "Shared motion profiles and scoped surface opacity"
status: accepted
date: 2026-12-24
scope: design/motion, shell/chrome
superseded_by: null
negative_knowledge: true
---

# 0342. Shared motion profiles and scoped surface opacity

- Status: Accepted
- Date: 2026-12-24
- Amends [0174](0174-universal-model-motion-view-chrome-architecture.md) and [0179](0179-zero-redundancy-presentation-pipeline-substepped-motion-and-render-target-bucketing.md)
- Retains [0327](0327-component-owned-motion-and-skylight-privacy-fusion.md)

## Context and Problem Statement

Pivot could fade its foreground while the panel stayed opaque. The material
helper accepted a separate alpha for shadow and backdrop, while Optics
stamped the fill with the frame opacity. Both inputs looked plausible.
The same division of responsibility also let a spring consume 33 ms of a
100 ms frame in Pivot and 100 ms in a sheet. A second scene build during
navigation could charge elapsed time twice.

## Decision Outcome

Optics owns scalar integration, node feedback and drawing. Its existing Rust
bindings support substeps, retargeting and opacity. No new ABI or local
Optics fork is required. Tessera Design owns stateless response profiles,
their units, stop rules, spatial timing and material composition. The shell
owns live state, input, target geometry, clipping, damage and presentation.
Only a host knows how long a frame took. Rebuilding the same scene consumes
zero additional seconds. A page created during rendering can take its first
step from the current input delta.

| Decision | Reason |
| --- | --- |
| Pair each spring with its position and velocity tolerances | A pixel threshold would prematurely stop a normalized fade. Exact landing prevents idle drift. |
| Use bounded Optics substeps for interactive springs and followers | Recover up to 100 ms of a late frame. Longer gaps cannot cause unbounded catch-up. |
| Keep separate enter and dismiss responses for Pivot | A quick exit remains readable and a reversal retains velocity. |
| Share edge slide across sheets and banners | Echo samples from absolute notification age. A delayed frame cannot extend the notification lifetime. |
| Keep magnification and segment feedback elastic | Their controlled overshoot conveys manipulation. Alpha and panel dimensions use damped responses. |
| Share follower rates by intent | Card tracking and capsule morphing continuously retarget. Independent content thresholds remain geometry-dependent. |
| Keep page crossfades and placement in the component | The owning view knows which outgoing content remains valid, how to clip it and where the anchor is. |
| Keep direct manipulation and window timelines distinct | Vista resumes from a finger position. Window ghosts, minimization and overview geometry require absolute presentation time and have separate lifetimes. |
| Scope opacity by exclusive frame borrow | All child nodes inherit the product of parent and child alpha. Drop restores the parent across early returns. The backdrop ledger reads the same value. |
| Generate a comparison page from Rust samples | A static file exposes reversal, timing and reduced motion without a second implementation of the curves or a runtime dependency. |

## Rejected Alternatives & Negative Knowledge

A global timeline would duplicate the shell frame clock and move damage,
mount and input decisions away from components. Retained widget transitions
work well for local feedback but nodes may disappear before a shell exit
finishes. Their state also arrives too late for pre-render damage decisions.

A universal duration table would conflate time to perceptual arrival with
time to numerical rest. The proposed duration ranges are review targets.
Keep existing responses unless a measured interaction warrants a change.
Tokenizing every offset, dwell or content threshold would couple unrelated
geometry. A second explicit surface alpha would reintroduce the Pivot failure.

## Consequences

Changing a shared profile changes every listed consumer. Exercise both
directions and interruptions in the [motion guide](../dev/design/foundations/motion.md).
Raw display lists in a viewport still need explicit color adjustment because
Optics replays them outside node opacity. Callouts read that adjustment from
the same frame. Damage-only retirement may outlive visible motion.

The profile tests compare fixed elapsed time at 30, 60, 120 and 144 Hz.
Material tests cover nested fades and backdrop records. Shell tests sample
the actual CPU panel fill after Enter and verify idle and replay behavior.
These tests cannot measure physical display pacing or GPU presentation cost.
