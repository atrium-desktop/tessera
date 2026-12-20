# tessera-theme

This crate turns opaque sRGB inputs into semantic colors. It has no runtime
filesystem, window system, rendering or application dependencies.

## Adding a theme

Copy [forest.toml](themes/forest.toml) under a new identifier in `themes/`.
The build script validates every definition in sorted order and emits the
built-in catalog and Settings presets. [default.toml](themes/default.toml)
also provides the fallback status colors. External themes use the same
decoder through `parse`. See the [file format](../../docs/reference/config.md#color-themes).

## Boundaries and decisions

- `tessera-config` owns paths, watching and recovery. A failed custom file
  can be repaired independently of the main configuration.
- `tessera-desktop` carries the writable identifier and the read-only palette
  snapshot separately. Clients preview a scheme without reloading files.
- `ThemePalette::resolve` computes only the roles with consumers. A fixed
  numbered scale would leave every consumer responsible for choosing a
  readable pair. OKLCH drives lightness changes, linear light drives mixes
  and contrast is measured after quantization.
- `tessera-design` maps these roles to product surfaces, adds material opacity
  and keeps fixed identity and scene paints separate. UI code consumes the
  resulting snapshots. Translucent backdrops need their own visual review.
- A theme is a portable data file. A separate import service would duplicate
  validation and storage. Automatic wallpaper sampling would require explicit
  policies for moving sources, frequency and user overrides. The current
  resolver has no dependency on media or session state.

## Verification

```sh
cargo test -p tessera-theme
cargo run -p xtask -- check-boundaries
cargo bench -p tessera-theme --bench resolve
cargo run -p tessera-settings --example theme-gallery -- target/theme-gallery zh-CN
```

The gallery renders the Appearance page on a CPU canvas for each bundled
scheme and contrast mode. The benchmark measures resolution only. The
[design guide](../../docs/dev/design/foundations/color.md) explains the
contrast targets and role boundaries.
