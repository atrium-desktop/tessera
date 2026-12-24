# tessera-composite

`tessera-composite` converts committed client buffers into gfx textures and
composites the surface tree into the current output frame.

## Responsibilities

- Upload `wl_shm` pixels and import supported dma-buf buffers.
- Apply buffer scale, transform, viewport, and subsurface geometry.
- Evaluate direct-scanout eligibility from physical identity: buffer extent,
  transform, and origin, plus an identity `wp_viewport` and a
  destination-space `opaque_region` where one applies.
- Evaluate per-output primary and auxiliary plane assignments from scene
  facts. Keep surface identity separate from buffer generation. See
  [ADR-0343](../../docs/adr/0343-video-plane-assignment.md).
- Draw mapped surfaces in compositor z-order. Preserve siblings and shadow
  anchors when a single DMA-BUF is assigned to an overlay.
- Cache textures by surface generation and release unused GPU resources.
- Create the gfx device configuration required by the compositor.
- Stage GPU pixel readbacks, encode PNG/RGBA frames, composite cursor footprints,
  and calculate capture geometry (`capture` module).
- Re-export Optics' composition-DAG planner at the renderer boundary for
  explicit offscreen dependencies, ROI/damage propagation, and target
  lifetime planning.

## Boundaries

This crate does not speak Wayland, own the presentation target, choose window
placement, draw shell chrome, or decode wallpaper media. Those concerns belong
to `tessera-wayland`, `tessera-platform`, `tessera-desktop`, `tessera-shell`, and `tessera-wallpaper`.

## Runtime Effect

For each frame, the renderer turns the server's surface snapshots into draw
calls on a caller-owned gfx canvas. It retains only the texture cache needed
to avoid re-uploading unchanged buffers.

## Use

Construct one `Renderer` for the compositor lifetime. During each frame, pass
the complete mapped shm and dma-buf frame sets plus the compositor's
authoritative surface order to `draw_surfaces_ordered`, then call `gc` with
the live surface identifiers. Do not draw backing types or subsurface classes
in separate global passes: each toplevel's complete surface tree is one
stacking unit. The executable owns this sequencing because it also draws
wallpaper and chrome around the client scene.

## Related Documentation

- [Per-frame data flow](../../docs/explanation/architecture.md#platform-and-presentation)
- [Rendering and KMS plane reference](../../docs/reference/rendering.md)
- [Direct-scanout and frame-pacing decision](../../docs/adr/0182-fullscreen-frame-pacing-and-direct-scanout-fidelity.md)
- [Client-buffer import decision](../../docs/adr/0004-client-buffers-via-flux-dmabuf-import.md)
- [Client surface compositing decision](../../docs/adr/0061-window-tree-atomic-client-surface-compositing.md)
- [Workspace layout](../../docs/dev/project-layout.md)
