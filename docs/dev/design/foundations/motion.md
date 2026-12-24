# Motion

Design decision [ADR-0342](../../../adr/0342-shared-motion-profiles.md).

Motion explains spatial or state change without delaying input feedback.
Tessera owns the policy: what moves, when it starts, and how strong it is.
Optics owns any mechanism that touches pixels or GPU work.

## Shared vocabulary

Select a profile in [tessera-design](../../../../crates/tessera-design/src/motion.rs).
Keep the current position and velocity in the owning component.

| Interaction | Profile | Examples |
| --- | --- | --- |
| Floating surface | REVEAL / DISMISS | Pivot entrance and exit |
| Edge travel | SLIDE / AUTOHIDE | Control Center, Echo / persistent Dock |
| Height, list motion and selection | EXPAND / SCROLL / GLIDE | Dynamic panels and result rows |
| Manipulation | MAGNIFY / SEGMENT | Dock tiles and tiered indicators |
| Binary state | SWITCH | Wi-Fi and Bluetooth switches |
| Following a target | MORPH / TRACK | Skylight capsule and Reel carousel |
| Attention | FADE / EMPHASIS / HINT / FEEDBACK | Reel, Vista, Hot Zones, tooltips |
| Spatial navigation | spatial / REFLOW_SECONDS | Vista reveal and layout reflow |

Window presentation and the Settings minimize preview share
[WindowTransition](../../../../crates/tessera-desktop/src/transition.rs).
The window manager owns its durations and the renderer owns ghost lifetimes.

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

## Applying and reviewing motion

Advance the response once per elapsed frame. Use the same profile to check
settlement. A normalized follower uses `unit` to land exactly. A pixel
follower uses `advance` with a geometric stop condition. Use `blend` for a
single interpolation fraction shared by the edges of a rectangle.

```rust
SLIDE.advance(&mut self.reveal, target, input.dt(), self.reduced_motion);
let moving = !SLIDE.settled(&self.reveal, target);
```

Wrap both body and content in the same scope. A nested scope can dim a
single item. The material helper derives frost from the effective frame
opacity and Optics applies that opacity to fill and shadow once.

```rust
let frame = &mut *materials::fade(frame, progress);
materials::place_floating(frame, id, role, design, bounds, body, |_| {});
draw_contents(frame);
```

Generate the offline gallery and open the resulting file locally.

```sh
cargo run -p tessera-design --example motion_gallery > target/motion.html
cargo test -p tessera-design -p tessera-shell -p tessera-shell-client --all-targets
```

Scrub the first 100 ms, reverse the target, then check reduced motion.
Curves show normalized responses sampled at 120 Hz. Compare real surfaces
on the target display for legibility, backdrop matching and final-frame damage.

See [ADR-0029](../../../adr/0029-animation-and-effect-policy.md),
[ADR-0139](../../../adr/0139-animation-effect-placement.md),
[ADR-0179](../../../adr/0179-zero-redundancy-presentation-pipeline-substepped-motion-and-render-target-bucketing.md),
[ADR-0180](../../../adr/0180-single-pass-chrome-fades-backdrop-allocation-decoupling-and-dock-prepass-coherence.md),
[ADR-0327](../../../adr/0327-component-owned-motion-and-skylight-privacy-fusion.md),
and [Chrome Animation and Frame-Clock Triage](../../internals/investigations/chrome-animation-and-backdrop-coherence.md).
