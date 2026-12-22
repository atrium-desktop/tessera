# tessera-wallpaper

`tessera-wallpaper` composes image, short-video, glTF, and multi-plane parallax
wallpaper sources as the bottom-most compositor layers.

The default `renderer` feature provides the rendering API. Consumers that
need only `DEFAULT_WALLPAPER_BYTES` disable default features and pull in no
runtime dependencies. Workspace renderers enable `renderer` explicitly.

## Responsibilities

- Decode supported still and animated image formats through `tessera-image`.
- Decode video sources through a managed `ffmpeg` child process.
- Pace multi-frame media and upload a new texture only when content changes.
- Cover-scale image planes with displacement-safe overscan.
- Interpolate exposed-wallpaper pointer targets across missing observations.
- Load binary glTF scenes through `tessera-scene` and auto-frame their
  world-space bounds.
- Animate an orbiting camera, directional light, and Phong highlights.
- Keep one depth target per frame-in-flight slot and recreate it on resize.
- Render models either directly to the output or into a sampleable offscreen
  color image for unified backdrop effects.

## Boundaries

This crate owns wallpaper decode, GPU scene resources, and animation state. It
does not choose a wallpaper, watch configuration, own the gfx device or
surface, composite client surfaces, or draw shell chrome.

## Runtime Effect

The session worker uses `PreparedWallpaper` to read and decode sources,
wait for the first video frame, and parse model geometry. The render owner
calls `PreparedWallpaper::activate` with its device and surface. Activation
creates the initial textures and model resources before the wallpaper becomes
visible. `Wallpaper::retire` releases GPU resources on the render owner and
returns media to the worker for decoder and CPU cleanup.

`Wallpaper::draw` paints image, video, or parallax content.
`Wallpaper::draw_model` records a depth-tested pass directly to the output.
`Wallpaper::draw_model_to` records it into an offscreen image so the complete
desktop can feed backdrop effects. Video support requires `ffmpeg`.

## Use

Parallax planes are supplied back-to-front. The caller withholds a pointer
sample whenever a client or shell surface covers the desktop point:

```rust
use std::time::Duration;

let layers = [
    tessera_wallpaper::ParallaxLayerSpec::new("far.png", 0.0),
    tessera_wallpaper::ParallaxLayerSpec::new("mid.png", 0.45),
    tessera_wallpaper::ParallaxLayerSpec::new("near.png", 1.0),
];
let prepared = tessera_wallpaper::PreparedWallpaper::from_parallax_layers(
    &layers,
    tessera_wallpaper::ParallaxOptions {
        max_shift: 36.0,
        transition: Duration::from_millis(260),
    },
)?;
let mut wallpaper = prepared
    .activate(&device, &surface)
    .map_err(|failure| failure.0)?;
wallpaper.set_pointer_position(Some((640.0, 360.0)), (1280.0, 720.0));
```

Prepare the source on a worker and activate it on the GPU owner. Retain the
active wallpaper across frames to reuse its scene, textures, and depth targets.

## Related Documentation

- [Wallpaper worker and activation decision](../../docs/adr/0293-wallpaper-preparation-outside-the-frame-loop.md)
- [Wallpaper decision](../../docs/adr/0018-wallpaper-crate.md)
- [Wallpaper modes and parallax](../../docs/adr/0092-explicit-wallpaper-modes-and-continuous-parallax.md)
- [Wallpaper configuration](../../docs/reference/config.md#wallpaper)
- [Per-frame data flow](../../docs/explanation/architecture.md#platform-and-presentation)
- [Workspace layout](../../docs/dev/project-layout.md)
