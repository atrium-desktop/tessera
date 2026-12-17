# Cursors

Status: **Adopted**.

Tessera uses one vector language with two roles and two fill polarities.
The user manipulates content; the AI feedback layer explains operations to
an observer. Shared proportions and restrained monochrome colors unite the
family, while silhouettes communicate the different roles without color.

## Visual language

| Group | Display name | Role and silhouette |
|-------|--------------|---------------------|
| `tessera-user-light` | Tessera User Light | Light fill; upright pointer with a compact shoulder and solid stem |
| `tessera-user-dark` | Tessera User Dark | Dark fill; identical user geometry and hotspots |
| `tessera-ai-light` | Tessera AI Light | Light fill; oblique fork pointer with an inset counterform and distinct AI shape language |
| `tessera-ai-dark` | Tessera AI Dark | Dark fill; identical AI geometry and anchors |

Light means `#F5F7FA` fill with `#202630` outline. Dark reverses those
colors; it does not mean “for dark backgrounds.” No gradients, shadows,
decorative glow, or per-agent hues belong in these assets. Opposing outlines
preserve visibility over arbitrary client content. User hands use continuous
rounded contours; AI shapes use distinct planar notches and open counterforms.

The user family serves the physical human seat with classical XDG semantics.
The AI family provides complete XDG shape expressiveness for Agent Interaction Domains;
a distinct silhouette unambiguously identifies the AI actor. Click operations
use minimal geometric ripple pulses, and the window mask and operation label
remain authoritative.

![Four groups at 40 and 24 pixels on light and dark backgrounds](cursors-preview.svg)

## Resource and runtime ownership

The SVG themes under `crates/tessera-assets/assets/cursors/` are the source of truth for all four
groups, with original art covered by the repository MIT license. Lowercase
kebab-case identifiers are stable; capitalization belongs only in display
names. The SVGs are checked in and embedded without a network fetch or raster
asset dependency.

The two user groups are complete SVG themes: `index.theme` plus
`cursors/<name>.svg`. Standard protocol names and legacy X11 aliases remain
byte-identical within a group. The compositor embeds both and recognizes
their identifiers without a filesystem installation. Legacy `Tessera`
selects `tessera-user-light`. External SVG themes retain their search path;
unresolved shapes end at `tessera-user-light`. The `default` preference
continues to resolve the external default before this fallback.

The AI groups are complete XDG cursor themes with standard shapes and aliases,
inheriting from the corresponding user theme. The shell embeds them directly
for Agent Interaction Domain feedback; the active shape requested on the
Agent's seat is dynamically projected on the human observer's mirror.
Dark shell appearance uses AI light, and light appearance uses AI dark,
matching foreground polarity. Both variants are uploaded once and appearance
changes select between them. The existing transient click/scroll timing,
mask, labels, and capture exclusion remain in the feedback component.

User and AI pointers use a 256-unit viewBox and hotspot `(64, 28)`.
Other shapes retain their semantic hotspots across both families.
Changing polarity never changes geometry, alignment, or timing.

## Agent actions

![Agent cursor and action badges at double size on light and dark surfaces](agent-actions-preview.svg)

The compositor pairs the 24 px Agent cursor with a 16 px action badge.
The application chooses the cursor shape independently of the action.
The badge sits beside the sprite and flips to the left near the right edge.
It has no input surface or hotspot. Directed captures omit the feedback layer.

The ten SVGs under `crates/tessera-assets/assets/cursors/agent-actions/`
are embedded once for both polarities. They are private shell artwork.
External cursor theme lookup remains available for the human pointer.
The sparkle marks motion, the dot marks a click, and R and M distinguish
right and middle clicks. Double chevrons follow the dominant scroll axis.
Click and scroll badges last up to 450 ms. Motion with a button held
shows the drag glyph. Key events show the keyboard glyph for up to 1.6 s
when a pointer position is known in the same window.

## Authoring and review

Edit the SVG assets under `crates/tessera-assets/assets/cursors/tessera-{user,ai}-{light,dark}/cursors/`
directly and keep `docs/dev/design/foundations/cursors-preview.svg` updated
alongside visual changes. Stamp each SVG root with `data-hotspot-x` and
`data-hotspot-y` in its `viewBox` coordinate space.

Review at 24, 32, and 48 logical pixels on light, dark, and mixed content.
Check arrow-tip alignment, text insertion alignment, all resize directions,
button identification, and appearance changes while AI feedback is visible.
Verify that the two roles remain distinguishable in monochrome and that
polarity changes do not move the applied position. Automated checks cover
alias coverage, rasterization, and equal geometry/hotspots across polarities.

## Record lifecycle

This page is the living design and resource-ownership specification. Update
it and its contact sheet alongside implementation changes; Git preserves
previous revisions. Routine visual revisions do not require an ADR or an
archive copy. A future change to cursor resolution, ownership, or capture
boundaries must be evaluated against the architecture significance test.
The original SVG/fallback and MIT-art decisions remain recorded in
[ADR-0070](../../../adr/0070-svg-cursors-with-bundled-bibata-fallback.md) and
[ADR-0122](../../../adr/0122-original-mit-cursor-theme-replaces-bibata.md).

Return to [Assets](assets.md) or [Foundations](index.md).
