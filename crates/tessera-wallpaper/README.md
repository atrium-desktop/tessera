# tessera-wallpaper

`tessera-wallpaper` composes image (still or animated GIF/WebP) and short-video
wallpaper sources as the bottom-most compositor layer.

The default `renderer` feature provides the rendering API. Consumers that
need only `DEFAULT_WALLPAPER_BYTES` disable default features and pull in no
runtime dependencies. Workspace renderers enable `renderer` explicitly.

## Responsibilities

- Decode supported still and animated image formats through `tessera-image`.
- Decode video sources through a managed `ffmpeg` child process.
- Pace multi-frame media and upload a new texture only when content changes.
- Cover-scale the active wallpaper frame into desktop and preview viewports.

## Boundaries

This crate owns wallpaper decode, GPU textures, and pacing state. It does not
choose a wallpaper, watch configuration, own the gfx device or surface,
composite client surfaces, or draw shell chrome.

## Runtime Effect

The session worker uses `PreparedWallpaper` to read and decode sources and
wait for the first video frame. The render owner calls
`PreparedWallpaper::activate` with its device to ensure the initial texture
exists before the wallpaper becomes visible. `Wallpaper::retire` releases GPU
resources on the render owner and returns media to the worker for decoder and
CPU cleanup.

`Wallpaper::draw` and `Wallpaper::draw_cover` paint the active image or video
content. Video support requires `ffmpeg`.

## Use

```rust
let prepared = tessera_wallpaper::PreparedWallpaper::from_image_path("wallpaper.webp")?;
let mut wallpaper = prepared
    .activate(&device)
    .map_err(|failure| failure.0)?;
```

Prepare the source on a worker and activate it on the GPU owner. Retain the
active wallpaper across frames to reuse its texture and decoder state.

## Related Documentation

- [Wallpaper worker and activation decision](../../docs/adr/0293-wallpaper-preparation-outside-the-frame-loop.md)
- [Wallpaper decision](../../docs/adr/0018-wallpaper-crate.md)
- [Image-and-video-only wallpaper scope](../../docs/adr/0348-image-and-video-only-wallpaper.md)
- [Wallpaper configuration](../../docs/reference/config.md#wallpaper)
- [Per-frame data flow](../../docs/explanation/architecture.md#platform-and-presentation)
- [Workspace layout](../../docs/dev/project-layout.md)
