# Motion

Status: **Partial**.

Motion explains spatial or state change without delaying input feedback.
Tessera owns the policy: what moves, when it starts, and how strong it is.
Optics owns any mechanism that touches pixels or GPU work.

## Shared vocabulary

`optics_ui::motion` provides frame-rate-independent interpolation, cubic
easing, smoothstep, stagger, exponential approach and decay, and an analytic
damped spring. Components retain their own clocks and animation state.

| Motion form | Use |
|------------|-----|
| Immediate | Hover, press, drag attachment, and direct manipulation |
| Ease out | Elements entering or settling toward a destination |
| Ease in | Elements leaving or collapsing toward a destination |
| Smoothstep | Geometry morphs that need quiet velocity at both ends |
| Spring | Material or control motion where slight physical response adds meaning |
| Stagger | Revealing a small ordered group whose sequence communicates hierarchy |

Window transitions have adopted durations: 180 ms for ordinary geometry,
200 ms for open, 180 ms for close, and 200/240/360 ms for scale, suck, and
genie minimize styles. These are window-policy values, not a universal
duration scale for every component.

## Component-owned, position-aware motion

Animation is a **component responsibility**, never a Hot Zone responsibility:

- **Hot Zones trigger only**: `HotZones` animates its own proximity affordance
  and dispatches triggers. It must not own, choreograph, or prescribe open/close
  animations for target components.
- **Components sense their own placement**: Each chrome component receives the
  live `HotZonePolicy` via `ChromeUpdate::HotZones` and resolves its own mount
  edge, offset, or corner.
- **Placement drives motion strategy**: A component chooses entry, morph, and
  exit trajectories that match its mounted side or corner (for example, sliding
  or fading toward the right edge when mounted on the right, folding into the
  mounted edge, or expanding out of a resting capsule at that mount).

## Choreography rules

- A response to input begins in the same frame. Animation may explain the
  result but never gates activation.
- Animate semantic properties such as bounds, opacity, or focus strength;
  avoid unrelated simultaneous changes that obscure causality.
- Keep one dominant movement per transition and stagger only when order adds
  information.
- Interruptions retarget from the current presented state instead of jumping
  back to the previous endpoint.
- Pixel deformations and image effects belong in Optics; their strength and
  trigger policy remain in Tessera.

## Reduced motion

`reduced_motion` is one desktop-wide accessibility switch. Every chrome and
window transition resolves to its end state in at most one frame, without a
fade, scale, parallax, or elastic after-motion. Functional state feedback,
color, and content changes remain visible.

## Adoption work

The vocabulary is shared, but duration roles and component choreography are
still distributed. Promote repeated timing only when it represents the same
semantic transition across components. Add interruption and reduced-motion
cases whenever a motion pattern becomes shared.

See [ADR-0029](../../../adr/0029-animation-and-effect-policy.md),
[ADR-0139](../../../adr/0139-animation-effect-placement.md),
[ADR-0179](../../../adr/0179-zero-redundancy-presentation-pipeline-substepped-motion-and-render-target-bucketing.md),
[ADR-0180](../../../adr/0180-single-pass-chrome-fades-backdrop-allocation-decoupling-and-dock-prepass-coherence.md),
[ADR-0327](../../../adr/0327-component-owned-motion-and-skylight-privacy-fusion.md),
and [Chrome Animation and Frame-Clock Triage](../../triage/chrome-animation-and-backdrop-coherence.md).
