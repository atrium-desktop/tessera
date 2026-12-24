---
id: ADR-0295
title: "Settings Design Kit and Host-Owned Apply Bar"
status: accepted
date: 2026-12-07
scope: apps/settings
superseded_by: null
negative_knowledge: true
---

# 0295. Settings Design Kit and Host-Owned Apply Bar

- Status: Accepted
- Date: 2026-12-07

## Context

Every Settings page laid itself out by hand. Pages picked their own sizes,
paddings and headings. Some drew a title and some did not. Accessibility
shipped hard-coded English. Each explicit-apply page (Display, Power,
Appearance) placed its own Apply and Reset buttons at the bottom of a long
scroll, so the user could not see whether an edit was pending. Validation ran
only after Apply was pressed.

The Optics showcase design system (`examples/showcase/common/design.h`)
already defines the visual language Settings should speak: an 8 px spacing
scale, one type ramp, a tonal plane hierarchy, hairline-bordered cards, and a
page column capped at a reading measure.

## Decision

1. **Tokens in `tessera-design`.** Visual styling is a design specification
   (`docs/dev/standards/invariants.md`). The Settings color planes (`SettingsColors`,
   with literals in `colors.rs` like every product color), page tints
   (`PageTint`), metrics (`SettingsMetrics`), and theme builder live in
   `tessera-design`. Type sizes come from the product `TypeScale`.
2. **One kit.** `tessera-settings/src/kit` turns those tokens into the only
   page vocabulary. Pages describe groups of rows (switch, menu, segmented,
   slider, field, value, note), callouts, and empty states. Each group and
   each row is its own id scope. Callouts, sliders, and menus take spec
   structs.
3. **Planes, not overlays.** One ramp, mirrored between schemes: canvas <
   rail < card < control < elevated. Washes, borders, and dividers are opaque
   colors precomputed against their surface, because Optics blends in linear
   light, where a small alpha reads much stronger than the same alpha in
   sRGB. High contrast (either `Contrast::High` or the accessibility
   high-contrast switch, as the compositor treats them) strengthens every
   edge and secondary text tone.
4. **Toolkit patterns, not hand-rolled controls.** Menus are optics-ui's
   `ComboBox`: disclosure semantics with expanded state, arrow keys,
   Return/Space, Escape and click-outside dismissal, menu and menu-item roles
   with the selection exposed, and exact placement below the trigger. The kit
   only themes it. Switches, sliders, and fields keep a real disabled state
   and are named after their row (title as name, subtitle as description,
   slider reading as value) through `optics_ui_a11y`.
5. **Text scale.** optics-ui scales fonts but deliberately not explicit
   geometry. Every text-holding height, width, and gutter goes through
   `Kit::scaled`. A row whose control would crowd its title stacks the
   control beneath it. A segmented control that cannot show its labels whole
   becomes a menu.
6. **The host draws the page frame.** `ModuleMetadata` gains `summary` and
   `tint`. The host draws the header (identity tile, title, summary) and the
   link-state callouts. Below 640 px the sidebar becomes a top bar with a page
   menu, and the page takes the full width.
7. **The host owns apply.** Explicit modules report `draft_state()` (`Clean`,
   `Dirty`, `Invalid(reason)`) and implement `apply()` and `revert()`. The host
   pins one floating bar under the page while the draft is not clean: "Unsaved
   changes" or the reason the draft is invalid, Revert, and Apply. Apply is
   disabled while invalid. Validation runs live.
   - Whether anything is pending is a **diff** against the authoritative
     settings, not a flag: editing a value and editing it back leaves nothing
     to apply. A separate "touched" flag only decides whether a newer
     snapshot may replace the draft. The decision uses the settings the draft
     was edited from.
   - Display edits one output at a time (the outbox keeps only the newest
     `SetDisplay`), so while one output has unapplied edits the picker locks
     the others instead of discarding the draft.
8. **Escape order.** An open menu is the innermost transient and takes Escape
   before the search field does.
9. **Glyph budget.** optics-ui bakes each icon at each device-pixel size into
   its own mask image. One canvas pass orders at most 16 sampled images
   (`OPTICS_GFX_RENDER_PLAN_MAX_ACCESSES`). In practice a frame fails
   ("Canvas sampled an image the RenderPlan cannot order") above about nine
   distinct icon masks. Settings spends glyphs on the search field, the page
   tile, and the menu chevrons and checks only. The sidebar is text-only, as
   in the Optics showcase. Tone and selection are marked with shapes, and the
   display picker draws each screen at its aspect ratio.

## Consequences

- Pages are shorter and uniform, and a new page cannot drift from the visual
  system without going through the kit and the tokens.
- A pending edit is always visible, can always be reverted, and disappears
  when edited back.
- Host tests drive the presented accessibility tree headlessly. They cover
  unique widget ids and named controls on every page, in both schemes and at
  both widths. They also cover menu placement and keyboard use, text-scale
  growth, high contrast, Escape order, the display picker lock, and
  apply/revert through the bar.

## Negative Knowledge

- **Icon tiles in the rail.** A tinted glyph per page, as a wide rail and
  later as the compact icon rail. With the page tile and a `ComboBox` open,
  the frame needed 10–11 icon masks and failed to render. The baseline had
  nine.
- **Translucent hairlines and selection washes** (5–12 % alpha) rendered as
  heavy grey rules under linear-light blending.
- **A hand-rolled dropdown** (pressable trigger and an `ANCHORED` place) had
  no keyboard support or disclosure and menu semantics. Optics documents that
  `ANCHORED` against a zero-height anchor can put the list on top of its
  trigger.
- **Naming a `ComboBox` after its row** with `optics_ui_a11y` does not work.
  The pattern's last node is internal, and while the menu is open it is the
  last menu item, which the override would misname. The disclosure keeps the
  pattern's name (the current value), read after the row's title label.
- **Fixed control geometry** (30 px controls, fixed menu widths) clipped text
  at larger text scales. `measure_text` also ignores the text scale.
- **Flag-based dirty state.** Pressing Return in an untouched field, or
  toggling a switch twice, showed "Unsaved changes" with nothing to apply.
- **The stock segmented skin** fills the chosen segment with the accent. In a
  form full of them this reads louder than the content.
- **The stock switch skin** paints the knob in the foreground color: a dark
  knob in the light scheme.
- **A white slider knob** has no outline or shadow in the skin and vanished on
  a white card. The light scheme uses an accent knob.
- **Colors defined inside `tessera-settings`** violated the design-token rule.
  `tessera-design` also forbids color literals outside `colors.rs`, and its
  tests enforce that.

## Follow-ups (Optics)

- Pack icon masks into a shared atlas, or raise the per-node access limit, to
  lift the glyph budget for every optics-ui application.
- Let `ComboBox` and `SegmentedControl` take an accessible name, so a menu or
  segment group can be named after the setting it controls.
- Give the slider and switch skins a knob outline or shadow token.
