# tessera-design

`tessera-design` defines the product-specific visual language shared by tessera
chrome components on top of optics-ui.

## Responsibilities

- Define [motion profiles](src/motion.rs) and scoped opacity for chrome.
  See the [motion guide](../../docs/dev/design/foundations/motion.md) for
  the offline gallery and integration examples.

- Map opaque roles from `tessera-theme` to Optics in `colors` and expose
  `ProductColors`, `ControlCenterColors`, `SceneColors`, and `DockColors` roles.
- Define radii, stroke widths, the chrome type scale, and role-based
  presentation policies in `tokens`.
- Own the scheme palettes for chrome surfaces, the compositor scene (clear
  colors, scrims, glass tint), and the dock palette.
- Build optics-ui themes for shared product surfaces, including theme-wide alpha
  fades for entry/exit motion.
- Build data-only material options (`surface`, `panel`, `popover`,
  `canvas_panel`, `card`) plus the shared transparent and fixed-size container
  helpers.
- Resolve the complete appearance triad `(ColorScheme, Material, Contrast)`
  into `SurfaceStyles`: body fill/alpha, edge policy (borderless for solid
  `Opaque` and `LiquidGlass` in normal contrast, subtle hairline rim for
  `Translucent`/`Frosted`, explicit high-contrast hairline for
  `Contrast::High`), corner radii, and scheme-tuned analytic elevation shadows.
- Keep the default appearance consistent across independently packaged chrome
  components.

## Boundaries

The crate uses tessera-theme, tessera-desktop and optics-ui. Its material helpers place Optics nodes and record backdrop geometry.
It owns no input handling, retained UI state or application intents. Generic widget and
layout capabilities belong in optics-ui. Component-specific geometry, state, and
behavior stay in the owning chrome crate.

## Use

Construct a design snapshot and pass it to a theme or material factory:

```rust
let design = tessera_design::Design::dark();
let theme = tessera_design::themes::menu(frame.theme(), &design);
let dock = tessera_design::materials::surface(&design, tessera_design::SurfaceRole::Dock);
let popover = tessera_design::materials::popover(&design);
let panel_colors = design.control_center_colors();
let preview_style = design
    .surfaces
    .for_role(tessera_design::SurfaceRole::FloatingPanel);
```

## Related Documentation

- [Architecture](../../docs/explanation/architecture.md)
- [Design system decision](../../docs/adr/0046-design-system-crate.md)
- [Product-semantic vocabulary](../../docs/adr/0144-product-semantic-design-vocabulary.md)
- [Color system](../../docs/dev/design/foundations/color.md)
- [Design language](../../docs/dev/design/index.md)
