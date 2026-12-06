---
id: ADR-0290
title: "End-to-end multi-plane and YUV (NV12/P010) dma-buf pipeline across Wayland, KMS, and Optics"
status: accepted
date: 2026-12-06
scope: tessera-primitives, tessera-wayland, tessera-composite, tessera-platform, optics
superseded_by: null
negative_knowledge: true
---

# 0290. End-to-End Multi-Plane and YUV (NV12/P010) dma-buf Pipeline

- Status: Accepted
- Date: 2026-12-06
- Deciders: Tessera Maintainers
- Related: [ADR-0277](0277-subsurface-video-underlay-with-primary-hole-punching.md), [ADR-0286](0286-video-underlay-is-its-own-policy.md), [ADR-0289](0289-frame-loop-lock-freedom-quiescent-chrome-and-underlay-fallthrough.md)

---

## Context and Problem Statement

Previously, `zwp_linux_dmabuf_v1` advertised only 6 single-plane RGB formats, `params_add` dropped every plane with `plane_idx != 0`, `optics` rejected every modifier with `drmFormatModifierPlaneCount != 1`, and `tessera-platform` imported only a single GEM handle into `add_planar_framebuffer`.

This forced every hardware video decoder (Chrome, Firefox, mpv/VA-API) to execute a client-side GPU YUV→RGB shader pass on every video frame before handing an RGB buffer to the compositor, excluded multi-plane compressed RGB modifiers (Intel CCS / AMD DCC), and left `UnderlayActivityTracker`'s `is_yuv_fourcc` immediate fast-path unreachable dead code.

## Decision

Support up to 4 dma-buf planes (`MAX_DMABUF_PLANES = 4`) and 2-plane 4:2:0 YCbCr formats (`DRM_FORMAT_NV12`, `DRM_FORMAT_P010`) end-to-end across every layer with clean ownership boundaries:

1. **`tessera-primitives` & `tessera-wayland`**:
   - Advertise `DRM_FORMAT_NV12` and `DRM_FORMAT_P010` alongside the 6 RGB formats (`ADVERTISED_FOURCCS`), and classify both as opaque in `is_format_opaque()`.
   - Carry up to 3 auxiliary planes (`extra_planes: [Option<DmabufPlane>; 3]`) in `DmabufBuffer` and `SurfaceDmabuf`; reject non-contiguous plane indices in `params_finalize`.
2. **`tessera-platform` (KMS/DRM)**:
   - Import all active plane fds into `ImportedBuffer` (`PlanarBuffer` pitches/handles/offsets) for `add_planar_framebuffer`, deduplicating GEM handle closure when multiple planes share one BO (standard Linux NV12/P010 allocation).
   - Include auxiliary plane `(stride, offset)` in `ClientFbKey` so the client scanout framebuffer cache stays exact.
3. **`optics` (Vulkan GPU fallback)**:
   - Enumerate and import 1..=4 plane modifiers (both non-disjoint single-BO and `VK_IMAGE_CREATE_DISJOINT_BIT` multi-BO).
   - Import `OPTICS_GFX_FORMAT_NV12` and `OPTICS_GFX_FORMAT_P010` with `VK_IMAGE_CREATE_MUTABLE_FORMAT_BIT | VK_IMAGE_CREATE_EXTENDED_USAGE_BIT`, binding Plane 0 (`R8_UNORM` / `R16_UNORM`) and Plane 1 (`R8G8_UNORM` / `R16G16_UNORM`) into the existing bindless texture heap and performing BT.709 / BT.2020 YCbCr→R'G'B' conversion directly in `canvas_image.frag.slang` before ADR-0069 linear color-space decoding.

## Consequences

- Hardware-decoded `NV12`/`P010` video frames can flow zero-copy from VA-API → `zwp_linux_dmabuf_v1` → KMS underlay/overlay/primary planes with zero GPU shader conversion in either client or compositor, and immediately trigger `UnderlayActivityTracker::is_yuv_fourcc`.
- When GPU compositing fallback is required (e.g., backdrop blur overlap or overview), `optics` samples the 2-plane YUV image directly in its existing bindless pipeline without extra descriptor sets or immutable sampler permutations.
