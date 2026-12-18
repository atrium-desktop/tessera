---
id: ADR-0327
title: "Component-Owned Position-Aware Motion, Skylight Privacy Fusion, and Icon-Only Battery Reading"
status: accepted
date: 2026-12-18
scope: shell/skylight, shell/privacy, shell/hot-zone, design/motion
superseded_by: null
negative_knowledge: true
---

# 0327. Component-Owned Position-Aware Motion, Skylight Privacy Fusion, and Icon-Only Battery Reading

- Status: Accepted
- Date: 2026-12-18
- Deciders: Tessera Maintainers
- Amends: [ADR-0312](0312-glance-hud-moments-and-a-clicked-card.md) (Skylight morphs out of the centered privacy capsule when privacy activity is live, and the card drops redundant battery text captions), [ADR-0313](0313-privacy-indicator-outranks-every-presentation.md) (the privacy indicator sits centered on Skylight's Hot Zone mount as its non-collapsed resting state rather than offset beside Skylight's largest card)
- Related: [ADR-0254](0254-dual-channel-reachability-and-component-mounted-hot-zones.md), [ADR-0326](0326-flexible-hot-zone-placement-and-overview-preview.md)

---

## Context and Problem Statement

Three issues surfaced in daily use of the perimeter chrome:

1. **Unwritten motion ownership**: While `HotZones` already only animated its
   own edge affordance and individual chrome components managed their own open
   and close animations, the boundary was implicit across several records rather
   than stated as an explicit architectural rule.
2. **Off-center, disconnected privacy indicator**: ADR-0313 placed the privacy
   capsule beside Skylight's largest expanded card so the HUD could never cover
   it. When Skylight was folded (almost all the time), the capsule floated
   off-center near the top-right of center with no visual anchor, and opening
   Skylight showed two unrelated surfaces side by side.
3. **Redundant and unreliable battery prose**: Skylight's card already renders a
   battery gauge (with green fill and charging bolt) and percentage on row one.
   Row two duplicated state with prose (`Charged`, `Charging`, `Plugged in`,
   `Battery`, `Calculating…`) or time estimates that are frequently unreliable
   under changing workloads.

## Decision

### 1. Explicit Motion Ownership and Placement Awareness

- **Hot Zones do not design or run component open/close animations.**
  `HotZones` owns only proximity affordance reveal and trigger dispatch.
- **Components own their own motion and sense their own placement.** Every
  chrome component receives `ChromeUpdate::HotZones(&policy)`, determines its
  mount edge/corner, and adapts its open, morph, and close animation strategy
  accordingly (e.g. fading/sliding toward the right when mounted on the right,
  or morphing out of a resting capsule at its mount).

### 2. Centered Privacy Capsule Fused with Skylight

- **Shared mount-centered geometry**: `PrivacyIndicator` sits directly at
  `Anchor::resolve(mount, display).place(capsule_size, display)` — top center by
  default, or aligned to Skylight's configured Hot Zone edge/corner — acting as
  Skylight's non-collapsed resting state while any screen capture, cast,
  microphone capture, or desktop control is live.
- **Unified morph without breaking compositor privacy isolation**:
  `PrivacyIndicator` remains compositor-owned chrome in `ChromeLayer::Privacy`
  (preserving ADR-0313's fullscreen, modal, and direct-scanout guarantees). When
  privacy activity is live, `Skylight` uses the exact same capsule rectangle as
  its fold/expand origin and reserves a dedicated slot along the mounted side of
  the expanded Moment or Card so the capsule sits cleanly inside the expanded
  body without occluding text or icons. Opening smoothly morphs the body out
  of the resting capsule at full opacity; closing morphs back into it.

### 3. Icon-Only Battery Reading in Skylight Card

- Remove the second-row battery caption (`Charged`, `Charging`, `Plugged in`,
  `Battery`, `Calculating…`, and time-left/time-to-full strings) from the
  Skylight card. Row one's battery gauge (with charging indicator) and
  percentage carry the complete reading; row two carries only the date across
  the full inner width.

## Invariants & Behavioral Boundaries

- `[INV-MOTION-01] Component-owned motion`: `HotZones` never drives target
  component open/close transitions; each component reads its mount from
  `HotZonePolicy` and owns its position-aware animation state.
- `[INV-PRIVACY-01]`..`[INV-PRIVACY-05]` from ADR-0313 remain intact: the
  privacy indicator stays compositor-owned, topmost, non-interactive, and static
  at rest while live.
- `[INV-SKYLIGHT-02]` remains intact: zero idle cost when neither Skylight nor
  privacy activity is active.

## Rejected Alternatives & Negative Knowledge

### Moving `PrivacyIndicator` into the shell client for shared-process animation
- **Why rejected**: Violates ADR-0313's security boundary. A compositor-owned
  indicator must survive shell restarts, fullscreen direct scanout, modal
  prompts, and screenshot freezes. Sharing the resting capsule geometry and
  reserving a mount-aligned slot in Skylight achieves seamless visual fusion
  with zero cross-process frame-sync jitter.

### Keeping battery time estimates while dropping `Charged` / `Plugged in`
- **Why rejected**: Firmware discharge/charge rate estimates fluctuate heavily
  and are frequently misleading; the gauge plus percentage is honest and
  sufficient.
