# Elevation and Materials

Status: **Adopted**.

Materials describe how a surface participates in the product hierarchy.
Elevation is a semantic role, not a freely chosen shadow. A surface selects one
surface role based on its function.

Every chrome body uses the active theme, accent override, scheme, effective
material and contrast in the `tessera-design` snapshot (ADR-0252,
ADR-0253). `Opaque` (solid) is the default material: one rounded-rect fill plus
an analytic GPU elevation shadow (`optics_ui::Shadow`) with no backdrop capture
and no wireframe border. Backdrop-sampling materials (`Frosted`, `LiquidGlass`)
opt into the compositor's backdrop pipeline when selected and permitted by
power and contrast ceilings.

## Surface roles

A role resolves to a fill, a material- and contrast-driven edge policy, a
corner radius, and a scheme-tuned analytic shadow in logical pixels. Roles name
where a surface sits in the hierarchy, never how expensive a material it wears.

| Role | Use |
|------|-----|
| `Chip` | Compact floating status pills |
| `Tooltip` | A one-line name bubble anchored to an owner |
| `Menu` | Text-bearing transient surfaces (context menus) |
| `FloatingPanel` | Panels that carry content: the switcher, live previews |
| `ProminentPanel` | The panel that owns attention: prompts, pickers, the pivot |
| `Dock` | The dock bar and its collapsed capsule |
| `Tile` | A chrome cell on a panel canvas; carries no shadow |

`SurfaceRole::floats` answers whether a role sits above arbitrary desktop content
and therefore needs a separating shadow. Ask it instead of testing for a role by
name.

## Separation is analytic shadow + tonal lift

Floating chrome separates from arbitrary desktop content via analytic GPU
shadows (`materials::elevation_shadow` attached by `materials::place_floating`)
and surface tone — not by drawing a `1 px` box around solid surfaces. Shadow
alpha is tuned per color scheme (deeper in dark appearance so dark surfaces
lift cleanly off dark windows; softer in light appearance). Explicit borders
are reserved for materials without an optical shader rim (`Translucent`,
`Frosted`) and for `Contrast::High`.

## Elevation rules

- Choose a surface role by function and place it through
  `materials::surface` + `materials::place_floating`. Do not hard-code
  `border_width: 1.0` or local shadow tuples in components.
- Keep content cards and Control Center tiles borderless in normal contrast;
  differentiate nested levels through tonal steps (`surface` vs
  `surface_recessed` vs `selection_surface`).
- Text-bearing surfaces (`SurfaceRole::Menu`) take the palette's highest-opacity
  body in every material so text stays legible over arbitrary content.
- Use the modal veil for modal scope, not to compensate for insufficient text
  contrast inside a panel.

## Ownership boundary

`tessera-design` owns semantic surface parameters and pure `optics-ui` option
factories. The compositor connects those parameters to rendering. This boundary
follows [ADR-0139](../../../adr/0139-animation-effect-placement.md).

## Verification

Surface changes require tests for semantic role mapping and visual review on
bright, dark, detailed, and saturated backdrops. Text-bearing surfaces also
require contrast evidence in both appearances. A screenshot on one wallpaper is
not sufficient validation, because a flat body has to separate from *every*
content it may float over.
