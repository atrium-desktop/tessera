//! Compositing for tessera, built on gfx.
//!
//! Turns the surface tree into draw calls: each client buffer becomes a gfx
//! texture (shm via CPU upload, dmabuf via zero-copy import), composited in
//! z-order into the output's frame.

/// Deferred effect outputs: one materialization boundary for every consumer
/// (Optics ADR-0147).
pub mod effects;
mod image_draw;

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::os::fd::BorrowedFd;

use image_draw::ImageDrawExt as _;

use tessera_primitives::SurfaceDmabuf;
use tessera_primitives::SurfacePixels;
use tessera_primitives::Transform;
use tessera_primitives::dmabuf as drm_fmt;

/// Convenience aliases for the shared DRM fourccs in [`tessera_primitives::dmabuf`].
const DRM_FORMAT_ARGB8888: u32 = drm_fmt::DRM_FORMAT_ARGB8888;
const DRM_FORMAT_XRGB8888: u32 = drm_fmt::DRM_FORMAT_XRGB8888;
const DRM_FORMAT_ABGR8888: u32 = drm_fmt::DRM_FORMAT_ABGR8888;
const DRM_FORMAT_XBGR8888: u32 = drm_fmt::DRM_FORMAT_XBGR8888;
const DRM_FORMAT_ABGR2101010: u32 = drm_fmt::DRM_FORMAT_ABGR2101010;
const DRM_FORMAT_XBGR2101010: u32 = drm_fmt::DRM_FORMAT_XBGR2101010;
const DRM_FORMAT_NV12: u32 = drm_fmt::DRM_FORMAT_NV12;
const DRM_FORMAT_P010: u32 = drm_fmt::DRM_FORMAT_P010;

fn drm_format_to_gfx(drm: u32) -> Option<optics_gfx::Format> {
    match drm {
        DRM_FORMAT_ARGB8888 | DRM_FORMAT_XRGB8888 => Some(optics_gfx::Format::Bgra8Unorm),
        DRM_FORMAT_ABGR8888 | DRM_FORMAT_XBGR8888 => Some(optics_gfx::Format::Rgba8Unorm),
        DRM_FORMAT_ABGR2101010 | DRM_FORMAT_XBGR2101010 => Some(optics_gfx::Format::Rgb10a2Unorm),
        DRM_FORMAT_NV12 => Some(optics_gfx::Format::Nv12),
        DRM_FORMAT_P010 => Some(optics_gfx::Format::P010),
        _ => None,
    }
}

/// Map a `wp_color_management_v1` parametric image description onto an
/// `optics-gfx` color space. `None` when the pair is not representable (gfx validates:
/// sane primaries, gamma > 0 for power curves).
fn gfx_color_space(
    color: &tessera_primitives::color::ParametricColor,
) -> Option<optics_gfx::ColorSpace> {
    use tessera_primitives::color::ContentPrimaries;
    use tessera_primitives::color::ContentTransfer;
    use tessera_primitives::color::NamedPrimaries;
    use tessera_primitives::color::NamedTransfer;
    let (transfer, gamma) = match color.transfer {
        ContentTransfer::Named(NamedTransfer::Linear) => {
            (optics_gfx::TransferFunction::Linear, 0.0)
        }
        ContentTransfer::Named(NamedTransfer::Gamma22) => {
            (optics_gfx::TransferFunction::Gamma, 2.2)
        }
        ContentTransfer::Named(NamedTransfer::Srgb) => (optics_gfx::TransferFunction::Srgb, 0.0),
        ContentTransfer::Named(NamedTransfer::Pq) => (optics_gfx::TransferFunction::Pq, 0.0),
        ContentTransfer::Named(NamedTransfer::Hlg) => (optics_gfx::TransferFunction::Hlg, 0.0),
        ContentTransfer::Gamma(g) => (optics_gfx::TransferFunction::Gamma, g),
    };
    let space = match color.primaries {
        ContentPrimaries::Named(named) => {
            let primaries = match named {
                NamedPrimaries::Srgb => optics_gfx::ColorPrimaries::Bt709,
                NamedPrimaries::Bt2020 => optics_gfx::ColorPrimaries::Bt2020,
                NamedPrimaries::DisplayP3 => optics_gfx::ColorPrimaries::DisplayP3,
                NamedPrimaries::AdobeRgb => optics_gfx::ColorPrimaries::AdobeRgb,
            };
            optics_gfx::ColorSpace::new(primaries, transfer).with_gamma(gamma)
        }
        ContentPrimaries::Custom(xy) => optics_gfx::ColorSpace::custom(
            optics_gfx::PrimariesXy {
                rx: xy.rx,
                ry: xy.ry,
                gx: xy.gx,
                gy: xy.gy,
                bx: xy.bx,
                by: xy.by,
                wx: xy.wx,
                wy: xy.wy,
            },
            transfer,
        )
        .with_gamma(gamma),
    };
    space.is_valid().then_some(space)
}

fn prefer_native_modifiers(modifiers: &mut [u64]) {
    // `sort_by_key` is stable: preserve the driver's preference order inside
    // each class while moving the bandwidth-heavy linear fallback behind all
    // native tiled/compressed layouts.
    modifiers.sort_by_key(|modifier| u8::from(*modifier == drm_fmt::DRM_FORMAT_MOD_LINEAR));
}

/// Build the `(fourcc, modifiers)` set the compositor should advertise over
/// `zwp_linux_dmabuf_v1`, by querying the render device for the modifiers it
/// can both sample and import per fourcc.
///
/// Each advertised fourcc is paired only with modifiers gfx proves both
/// sampleable and externally importable on the selected device. Unsupported
/// formats are omitted; in particular, LINEAR is never synthesized when the
/// driver does not report it.
///
/// Call this once at startup, after the gfx device is created, and pass the
/// result to `tessera_wayland::Server::new_with_render_caps`.
pub fn formats_with_modifiers(device: &optics_gfx::Device) -> Vec<drm_fmt::DmabufFormat> {
    use drm_fmt::DmabufFormat;
    if !optics_gfx::dmabuf_supported(device) {
        return Vec::new();
    }
    ADVERTISED_FOURCCS
        .iter()
        .filter_map(|&fourcc| {
            let format = drm_format_to_gfx(fourcc)?;
            let mut modifiers = optics_gfx::dmabuf_format_modifiers(device, format);
            if modifiers.is_empty() {
                return None;
            }
            // Vulkan does not promise a preference order for format
            // modifiers. Wayland clients generally choose from the leading
            // preference tranche, so keep native tiled/compressed layouts
            // ahead of a driver-confirmed LINEAR option.
            prefer_native_modifiers(&mut modifiers);
            Some(DmabufFormat { fourcc, modifiers })
        })
        .collect()
}

/// The advertised fourccs in order, re-exported for callers that iterate the
/// format table (e.g. to wire it into the compositor's modifier feedback).
const ADVERTISED_FOURCCS: [u32; 8] = drm_fmt::ADVERTISED_FOURCCS;

/// Apply a `wl_surface.set_buffer_transform` to tightly packed BGRA8/RGBA8
/// pixels (4 bytes per pixel, no padding). Returns the transformed buffer
/// and its new dimensions (swapped for the 90°/270° rotations).
///
/// This is the CPU-staging fallback. A GPU-side transform (per-vertex UVs
/// in gfx's image fragment shader) is the long-term path; until that lands,
/// the cost is one pixel copy per commit on transformed surfaces, which is
/// negligible for the static-image case and acceptable for video.
///
/// `Normal` returns the input as a borrowed `Cow`, so the common case of
/// "no transform" pays nothing.
fn transform_pixels<'a>(
    src: &'a [u8],
    width: usize,
    height: usize,
    transform: Transform,
) -> Cow<'a, [u8]> {
    const BPP: usize = 4;
    if transform == Transform::Normal || width == 0 || height == 0 {
        return Cow::Borrowed(src);
    }
    let n = width * height * BPP;
    if src.len() < n {
        return Cow::Borrowed(src);
    }
    let mut dst = vec![0u8; n];
    let swap_axes = transform.swap_axes();
    // Destination dimensions for axis-swapping transforms; identity for the
    // 180°/flip-180° cases that keep dimensions.
    let (new_w, new_h) = if swap_axes {
        (height, width)
    } else {
        (width, height)
    };
    // For each destination pixel (dy, dx) compute the source pixel (sy, sx)
    // and copy 4 bytes. The per-pixel math comes from inverting each
    // transform's "buffer was rotated X from upright" definition back to
    // "what source pixel lands at this destination pixel".
    for dy in 0..new_h {
        for dx in 0..new_w {
            let (sx, sy): (usize, usize);
            match transform {
                Transform::Normal => unreachable!(),
                Transform::Rotate90 => {
                    // Buffer was rotated 90° CCW from upright; display applies
                    // the inverse (90° CW). dest (dx, dy) maps to source
                    // (sx=dy, sy=(H-1)-dx).
                    sx = dy;
                    sy = (height - 1).saturating_sub(dx);
                }
                Transform::Rotate180 => {
                    sx = width - 1 - dx;
                    sy = height - 1 - dy;
                }
                Transform::Rotate270 => {
                    // 270° CCW = 90° CW from upright; display applies 90° CCW.
                    sx = (width - 1).saturating_sub(dy);
                    sy = dx;
                }
                Transform::FlipHorizontal => {
                    sx = width - 1 - dx;
                    sy = dy;
                }
                Transform::FlipRotate90 => {
                    // "90 CCW + flip horizontal": mirror then rotate; display
                    // undoes in reverse, equivalently dest = (sy, sx).
                    sx = dy;
                    sy = dx;
                }
                Transform::FlipRotate180 => {
                    // 180 + flip = flip vertical.
                    sx = dx;
                    sy = height - 1 - dy;
                }
                Transform::FlipRotate270 => {
                    sx = (width - 1).saturating_sub(dy);
                    sy = (height - 1).saturating_sub(dx);
                }
            }
            let src_off = (sy * width + sx) * BPP;
            let dst_off = (dy * new_w + dx) * BPP;
            dst[dst_off..dst_off + BPP].copy_from_slice(&src[src_off..src_off + BPP]);
        }
    }
    Cow::Owned(dst)
}

/// Per-surface transformed dimensions after applying a transform. Returns
/// `(width, height)` post-transform; axes are swapped for 90°/270°.
fn transformed_dims(width: i32, height: i32, transform: Transform) -> (i32, i32) {
    if transform.swap_axes() {
        (height, width)
    } else {
        (width, height)
    }
}

/// Compute the destination size (in logical pixels) at which a surface's
/// buffer is drawn, given its post-transform buffer dimensions, buffer
/// scale, and the optional `wp_viewport` source/destination pair.
///
/// Mirrors `weston_surface_update_size`:
/// - `viewport_dst` set: used as-is (already in logical pixels).
/// - `viewport_dst` unset, `viewport_src` set: source size (already in
///   post-buffer-scale surface coordinates).
/// - both unset: post-transform buffer dims / scale.
///
/// `scale <= 0` is treated as 1; the server validates `value >= 1` and
/// `SurfaceGeometry::default` sets 1, so this is defence in depth.
fn destination_size(
    post_transform_dims: (i32, i32),
    viewport_src: Option<tessera_primitives::Rect>,
    viewport_dst: Option<tessera_primitives::Size>,
    buffer_scale: i32,
) -> (f32, f32) {
    let (width, height) = tessera_primitives::logical_surface_extent(
        post_transform_dims,
        buffer_scale,
        viewport_src,
        viewport_dst,
    );
    (width as f32, height as f32)
}

/// What an SHM surface's generation change asks the texture cache to do.
///
/// `None` is a real no-op: damage was reported, but no rectangle survives the
/// visible-surface clip. The caller still consumes the generation so the same
/// no-op is not retried forever. `Full` is the explicit whole-surface verdict,
/// never inferred from an empty rectangle list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShmUploadPlan {
    None,
    Full,
    Region(tessera_primitives::Rect),
}

fn plan_shm_upload(frame: &SurfacePixels<'_>) -> ShmUploadPlan {
    if frame.damage_full {
        return ShmUploadPlan::Full;
    }
    if frame.damage.is_empty() {
        return ShmUploadPlan::None;
    }
    let mut union: Option<(i32, i32, i32, i32)> = None;
    for damage in frame.damage {
        let Some(rect) = frame
            .geometry
            .surface_rect_to_buffer(*damage, frame.width, frame.height)
        else {
            continue;
        };
        let x1 = rect.origin.x.saturating_add(rect.size.w);
        let y1 = rect.origin.y.saturating_add(rect.size.h);
        union = Some(match union {
            Some((x0, y0, x1_old, y1_old)) => (
                x0.min(rect.origin.x),
                y0.min(rect.origin.y),
                x1_old.max(x1),
                y1_old.max(y1),
            ),
            None => (rect.origin.x, rect.origin.y, x1, y1),
        });
    }
    match union {
        Some((x0, y0, x1, y1)) => ShmUploadPlan::Region(tessera_primitives::Rect::new(
            x0,
            y0,
            x1.saturating_sub(x0),
            y1.saturating_sub(y0),
        )),
        None => ShmUploadPlan::None,
    }
}

fn viewport_uv(
    source: tessera_primitives::Rect,
    post_transform_dims: (i32, i32),
    buffer_scale: i32,
) -> (f32, f32, f32, f32) {
    let scale = buffer_scale.max(1) as f32;
    let (width, height) = post_transform_dims;
    (
        source.origin.x as f32 * scale / width.max(1) as f32,
        source.origin.y as f32 * scale / height.max(1) as f32,
        source.size.w as f32 * scale / width.max(1) as f32,
        source.size.h as f32 * scale / height.max(1) as f32,
    )
}

/// Number of horizontal slices the genie minimize warp draws per frame:
/// enough that the pinch curve reads as smooth, few enough to stay
/// negligible next to the texture upload the flight already pays for.
const GENIE_STRIPS: usize = 24;

/// A sub-rectangle of the destination blit in framebuffer pixels, paired with
/// the matching normalised source-UV box so a single texture can be sampled
/// into an arbitrary destination rectangle.
#[derive(Clone, Copy, Debug, PartialEq)]
struct BlitRect {
    dst_x: f32,
    dst_y: f32,
    dst_w: f32,
    dst_h: f32,
    src_u: f32,
    src_v: f32,
    src_du: f32,
    src_dv: f32,
}

/// Horizontal-slice blits for the genie minimize warp (ADR-0029
/// `TransitionEffect::Minimize`, genie style). The destination rect is cut
/// into horizontal strips and each strip is pinched horizontally toward the
/// dock icon's centre by `progress * strip_v`, so the lower edge funnels
/// into the icon first while the top edge follows. The window's overall rect
/// still interpolates toward the icon; `progress` only shapes the funnel.
/// Source UVs span the full texture; callers with a `wp_viewport` crop remap
/// them into the cropped region.
fn genie_strips(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    target: tessera_primitives::Point,
    progress: f32,
) -> Vec<BlitRect> {
    let n = GENIE_STRIPS as f32;
    let cx = x + w * 0.5;
    let tx = target.x as f32;
    (0..GENIE_STRIPS)
        .map(|i| {
            let v0 = i as f32 / n;
            let v1 = (i + 1) as f32 / n;
            let strip_v = (i as f32 + 0.5) / n;
            let pinch = (progress * strip_v).clamp(0.0, 1.0);
            let half = w * 0.5 * (1.0 - pinch);
            let centre = cx + (tx - cx) * pinch;
            BlitRect {
                dst_x: centre - half,
                dst_y: y + h * v0,
                dst_w: (half * 2.0).max(0.0),
                dst_h: h * (v1 - v0),
                src_u: 0.0,
                src_v: v0,
                src_du: 1.0,
                src_dv: v1 - v0,
            }
        })
        .collect()
}

/// Split a full-surface blit into opaque and blended destination pieces using
/// the client's `opaque_region` (surface-local logical coordinates).
///
/// When the region is usable — the surface has no buffer transform and no
/// `wp_viewport` source-crop, the two cases where surface-local logical
/// coordinates do not map 1:1 onto destination pixels — every pixel under an
/// opaque rect is drawn with SRC-replace (no framebuffer readback) and only
/// the genuinely translucent remainder is composited source-over. Each
/// destination pixel is blitted exactly once: the non-opaque remainder is the
/// set difference of the whole destination rect and the opaque rectangles.
///
/// `surface_logical` is the unscaled surface size used to turn surface-local
/// coordinates into normalised UVs; it equals `dst` when scale/viewport are
/// identity. An opaque rect that falls outside the surface is clipped to it;
/// degenerate rects are dropped.
fn split_opaque_blit(
    dst: (f32, f32, f32, f32),
    surface_logical: (f32, f32),
    opaque_region: Option<&[tessera_primitives::Rect]>,
    can_split: bool,
) -> (Vec<BlitRect>, Vec<BlitRect>) {
    let (dx, dy, dw, dh) = dst;
    let (sw, sh) = surface_logical;
    if !can_split || sw < 1.0 || sh < 1.0 || dw < 1.0 || dh < 1.0 {
        return (
            Vec::new(),
            vec![BlitRect {
                dst_x: dx,
                dst_y: dy,
                dst_w: dw,
                dst_h: dh,
                src_u: 0.0,
                src_v: 0.0,
                src_du: 1.0,
                src_dv: 1.0,
            }],
        );
    }
    let region = match opaque_region {
        Some(r) if !r.is_empty() => r,
        _ => {
            return (
                Vec::new(),
                vec![BlitRect {
                    dst_x: dx,
                    dst_y: dy,
                    dst_w: dw,
                    dst_h: dh,
                    src_u: 0.0,
                    src_v: 0.0,
                    src_du: 1.0,
                    src_dv: 1.0,
                }],
            );
        }
    };
    // Opaque regions use integer surface-local logical coordinates. Avoid
    // guessing when the computed surface extent is fractional: drawing the
    // complete surface source-over is always correct, whereas rounding the
    // region domain can duplicate or omit source texels.
    let logical_w = sw.round() as i32;
    let logical_h = sh.round() as i32;
    if (sw - logical_w as f32).abs() > f32::EPSILON
        || (sh - logical_h as f32).abs() > f32::EPSILON
        || logical_w < 1
        || logical_h < 1
    {
        return (
            Vec::new(),
            vec![BlitRect {
                dst_x: dx,
                dst_y: dy,
                dst_w: dw,
                dst_h: dh,
                src_u: 0.0,
                src_v: 0.0,
                src_du: 1.0,
                src_dv: 1.0,
            }],
        );
    }

    let whole_logical = tessera_primitives::Rect::new(0, 0, logical_w, logical_h);

    // Build a non-overlapping union of the opaque region in *surface logical*
    // coordinates. This is the coordinate space used by wl_surface's
    // opaque_region. Keeping both the union and the remainder in this domain
    // is essential at buffer_scale > 1: buffer pixels and surface pixels are
    // not interchangeable.
    let mut opaque_logical: Vec<tessera_primitives::Rect> = Vec::with_capacity(region.len());
    for r in region {
        let cx0 = r.origin.x.max(0).min(logical_w);
        let cy0 = r.origin.y.max(0).min(logical_h);
        // Regions are client supplied. Saturate the far edge before clipping
        // so an extreme origin/extent cannot wrap (or panic in debug builds)
        // before it reaches the surface bounds.
        let cx1 = r.origin.x.saturating_add(r.size.w).max(0).min(logical_w);
        let cy1 = r.origin.y.saturating_add(r.size.h).max(0).min(logical_h);
        if cx1 <= cx0 || cy1 <= cy0 {
            continue;
        }
        let clipped = tessera_primitives::Rect::new(cx0, cy0, cx1 - cx0, cy1 - cy0);
        let mut additions = vec![clipped];
        for existing in &opaque_logical {
            let mut next = Vec::new();
            for piece in additions.drain(..) {
                next.extend(piece.subtract(*existing));
            }
            additions = next;
        }
        opaque_logical.extend(additions);
    }
    if opaque_logical.is_empty() {
        return (
            Vec::new(),
            vec![BlitRect {
                dst_x: dx,
                dst_y: dy,
                dst_w: dw,
                dst_h: dh,
                src_u: 0.0,
                src_v: 0.0,
                src_du: 1.0,
                src_dv: 1.0,
            }],
        );
    }
    // Remainder = whole logical surface minus the opaque union. Mapping both
    // sets through the same normalised transform makes them cover the
    // destination exactly once, including transitions that rescale `dst`.
    let mut remainder = vec![whole_logical];
    for o in &opaque_logical {
        let mut next = Vec::new();
        for piece in remainder.drain(..) {
            next.extend(piece.subtract(*o));
        }
        remainder = next;
    }

    let map_piece = |p: tessera_primitives::Rect| {
        let u = p.origin.x as f32 / sw;
        let v = p.origin.y as f32 / sh;
        let du = p.size.w as f32 / sw;
        let dv = p.size.h as f32 / sh;
        BlitRect {
            dst_x: dx + u * dw,
            dst_y: dy + v * dh,
            dst_w: du * dw,
            dst_h: dv * dh,
            src_u: u,
            src_v: v,
            src_du: du,
            src_dv: dv,
        }
    };
    let opaque = opaque_logical.into_iter().map(map_piece).collect();
    let blended = remainder.into_iter().map(map_piece).collect();
    (opaque, blended)
}

/// they change. Whole-texture uploads happen on first sight, size changes, and
/// frames without usable damage; same-size frames with damage refresh only the
/// damage bounding box (mirroring the server's incremental snapshot copy).
/// Also tracks which (surface, format, modifier) tuples have already logged an
/// import failure so the diagnostic is emitted once per surface rather than
/// every frame.
pub struct Renderer {
    /// CPU-uploaded SHM textures have one current backing per surface.
    cache: HashMap<usize, CachedImage>,
    /// A Wayland dma-buf client normally cycles through a 2–4 buffer
    /// swapchain. Cache each backing buffer independently so A→B→C→A does
    /// not rebuild a VkImage on every commit.
    dmabuf_cache: HashMap<(usize, u64), CachedImage>,
    failed_imports: HashMap<usize, ()>,
    /// Images removed from the live cache stay alive beyond gfx's maximum
    /// three in-flight frame slots. Vulkan resources must not be destroyed
    /// while an older command buffer may still sample them.
    retired: Vec<(optics_gfx::Image, u64)>,
    frame_epoch: u64,
    /// Scratch buffers reused across [`Renderer::gc`] calls so the live-id
    /// set and dead-id lists are never freshly heap-allocated each frame.
    gc_live: std::collections::HashSet<usize>,
    gc_dead_shm: Vec<usize>,
    gc_dead_dmabuf: Vec<(usize, u64)>,
    /// Parsed ICC profiles (gfx) keyed by a hash of the profile bytes, so a
    /// color-tagged surface does not re-parse per texture creation. The
    /// value's second field is the frame epoch of the last lookup (LRU).
    ///
    /// Bounded: profile blobs are client-supplied (up to the protocol's
    /// 16 MiB cap each), so an unbounded map is a remote memory-exhaustion
    /// vector. Eviction only costs a re-parse on the next texture
    /// recreation; an already-imported texture keeps its baked color tag.
    icc_profiles: HashMap<u64, (optics_gfx::IccProfile, u64)>,
    /// ICC byte-hashes that failed to parse; suppresses per-frame retries
    /// and log floods (the content falls back to sRGB interpretation).
    /// Cleared wholesale when it exceeds [`MAX_ICC_FAILED`] — the worst case
    /// is one repeat warn log per distinct blob.
    icc_failed: std::collections::HashSet<u64>,
}

/// A cached texture. SHM entries are keyed by surface; dma-buf entries by
/// `(surface, stable buffer identity)`, so every member of a client swapchain
/// can retain its own imported VkImage.
///
/// The identity used for the skip is the backing `wl_buffer` (`buffer_id`),
/// not `generation` — the latter is bumped on every commit, even when the
/// client reuses the same wl_buffer, so it is useless for buffer-reuse
/// detection. The `modifier`, `width`, and `height` pin the layout too, so a
/// reallocation that changes the tile/compression mode forces a fresh import.
/// `color` pins the color-space tag the texture was created with: a tag
/// change on the same buffer forces a fresh upload/import.
struct CachedImage {
    image: optics_gfx::Image,
    generation: u64,
    modifier: u64,
    width: u32,
    height: u32,
    color: Option<tessera_primitives::color::ContentColor>,
    last_used_epoch: u64,
}

const MAX_DMABUF_BUFFERS_PER_SURFACE: usize = 8;

/// Parsed-ICC-profile cache ceiling. Profiles are client-supplied blobs (up
/// to 16 MiB each through `wp_color_management_v1`), so the cache must be
/// bounded even though hits are far more common than distinct profiles: a
/// desktop realistically presents a handful (per-monitor EDID-derived tags).
/// Eviction only costs a re-parse at the next texture recreation.
const MAX_ICC_PROFILES: usize = 32;

/// Ceiling for remembered ICC parse failures. Each entry is a u64 hash, so
/// the set is small in absolute terms; the cap exists so a hostile client
/// cannot grow it without bound by streaming garbage blobs. On overflow the
/// set clears wholesale — the worst case is one repeated warn log.
const MAX_ICC_FAILED: usize = 256;

/// A sync_file belongs to one producer commit, not to every draw of the same
/// imported image. Backdrop capture and final output may reference one buffer
/// several times; only a new surface generation needs another acquire wait.
fn reusable_acquire_wait_required(
    cached_generation: u64,
    incoming_generation: u64,
    acquire_fence: i32,
) -> bool {
    acquire_fence >= 0 && cached_generation != incoming_generation
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OrderedSurfaceSource {
    Shm(usize),
    Dmabuf(usize),
}

type WindowMap<'a> = dyn Fn(
        Option<tessera_desktop::window::WindowId>,
        tessera_primitives::Rect,
    ) -> tessera_primitives::Rect
    + 'a;

/// Appearance applied to every image in one mapped surface subtree.
///
/// `rounded_clip` is independent of each surface destination. Reusing it for
/// the toplevel, subsurfaces, and popups produces one preview silhouette.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MappedSurfaceStyle {
    pub opacity: f32,
    pub brightness: f32,
    pub rounded_clip: tessera_primitives::Rect,
    pub corner_radius: f32,
}

#[derive(Default)]
struct OrderedSurfaceOptions<'a> {
    map: Option<&'a WindowMap<'a>>,
    windows: Option<&'a [tessera_desktop::window::Window]>,
    window_filter: Option<&'a HashSet<tessera_desktop::window::WindowId>>,
    /// Windows whose client surface trees are painted by another output
    /// layer (today: a validated overlay candidate). Their surfaces and
    /// window feedback contribute no pixels to this pass, but their
    /// compositor-owned outer shadow is still painted at the window's
    /// z-order (ADR-0269): the shadow lies outside or beneath the opaque
    /// window rect, so the overlay plane covers exactly what the client
    /// blit would have covered.
    window_exclude: Option<&'a HashSet<tessera_desktop::window::WindowId>>,
    /// One dma-buf subsurface id whose exact composited rectangle is cleared
    /// to transparent `(0, 0, 0, 0)` at its z-order instead of drawing its
    /// buffer, so a proven KMS underlay plane below Primary shows through
    /// while controls, subtitles, and overlapping windows above it composite
    /// normally (ADR-0277, `[INV-ARCH-172]`).
    underlay_hole_surface: Option<usize>,
    mapped_style: Option<MappedSurfaceStyle>,
    /// Per-window blurred shadow images, pre-rendered by the composition
    /// root through the Optics shadow operator (ADR-0139). Keyed by window
    /// id; each entry carries the physical-pixel rect the image covers so
    /// this layer can place it under the window tree without owning any
    /// effect state.
    soft_shadows: Option<&'a SoftShadowLayer<'a>>,
    /// Policy selecting which shadow style to draw (ADR-0139 data).
    shadow_style: tessera_desktop::window::WindowShadowStyle,
}

/// Pre-rendered per-window shadow images plus their placement rects,
/// produced at a pass boundary by the composition root and consumed here.
pub struct SoftShadowLayer<'a> {
    /// (window id, image, physical-space placement) triples in draw order.
    pub entries: &'a [SoftShadowEntry<'a>],
}

/// One pre-rendered blurred shadow and where it lands, in physical output
/// pixels. The image is a borrowed Optics effect output (premultiplied);
/// drawing it straight composites correctly.
pub struct SoftShadowEntry<'a> {
    pub window: tessera_desktop::window::WindowId,
    /// Raw `optics_gfx_image` borrowed from the composition root's shadow filter
    /// for this frame slot (ADR-0074 frame-slot lifetime). The renderer only
    /// reads it inside this frame's canvas passes.
    pub raw: *mut optics_gfx::sys::optics_gfx_image,
    /// Marker tying the borrow to the layer's lifetime without taking a
    /// reference the filter owns (the filter is re-applied only on the next
    /// frame rotation, after this frame submits).
    pub _borrow: std::marker::PhantomData<&'a optics_gfx::Image>,
    /// Placement in physical pixels, already accounting for the blur margin.
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

fn mapped_surface_modulation(style: MappedSurfaceStyle) -> (u8, u8) {
    let opacity = if style.opacity.is_finite() {
        style.opacity.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let brightness = if style.brightness.is_finite() {
        style.brightness.clamp(0.0, 1.0)
    } else {
        1.0
    };
    (
        (brightness * 255.0).round() as u8,
        (opacity * 255.0).round() as u8,
    )
}

/// Window metadata and membership for one independently composited workspace
/// page. Keeping them together prevents callers from accidentally filtering
/// surfaces while sourcing shadows from a different scene.
pub struct WorkspaceSurfaceLayer<'a> {
    windows: &'a [tessera_desktop::window::Window],
    window_filter: &'a HashSet<tessera_desktop::window::WindowId>,
}

impl<'a> WorkspaceSurfaceLayer<'a> {
    pub fn new(
        windows: &'a [tessera_desktop::window::Window],
        window_filter: &'a HashSet<tessera_desktop::window::WindowId>,
    ) -> Self {
        Self {
            windows,
            window_filter,
        }
    }
}

fn ordered_surface_sources(
    order: &[usize],
    shm_ids: &[usize],
    dmabuf_ids: &[usize],
) -> Vec<OrderedSurfaceSource> {
    let mut by_id = HashMap::with_capacity(shm_ids.len() + dmabuf_ids.len());
    for (index, id) in shm_ids.iter().copied().enumerate() {
        by_id.insert(id, OrderedSurfaceSource::Shm(index));
    }
    for (index, id) in dmabuf_ids.iter().copied().enumerate() {
        by_id.insert(id, OrderedSurfaceSource::Dmabuf(index));
    }

    let mut sources = Vec::with_capacity(by_id.len());
    for id in order {
        if let Some(source) = by_id.remove(id) {
            sources.push(source);
        }
    }

    // Frames absent from the authoritative order stay hidden. Appending them
    // in backing-type batches would silently invent a z-order and can expose
    // a lower window above a foreground window.
    sources
}

/// One ordered surface of the Primary pass with its window decorations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OrderedWindowSurface {
    source: OrderedSurfaceSource,
    window: Option<tessera_desktop::window::WindowId>,
    /// Last painted surface of its owning window: carries window feedback.
    feedback: bool,
    /// Whether the client pixels are blitted in this pass. False for a window
    /// another output layer scans out; the entry still anchors that window's
    /// shadow at its z-order (ADR-0269).
    paint: bool,
}

// Attach feedback only to the last visible surface of its owning window.
// Resolve ownership after filtering so hidden trees never emit decorations.
// Excluded windows keep their entries (unpainted, without feedback) so their
// compositor shadow stays in the Primary pass.
fn ordered_window_surfaces(
    sources: Vec<OrderedSurfaceSource>,
    owner: impl Fn(OrderedSurfaceSource) -> Option<tessera_desktop::window::WindowId>,
    filter: Option<&HashSet<tessera_desktop::window::WindowId>>,
    exclude: Option<&HashSet<tessera_desktop::window::WindowId>>,
) -> Vec<OrderedWindowSurface> {
    let mut surfaces = sources
        .into_iter()
        .filter_map(|source| {
            let window = owner(source);
            surface_passes_window_filter(window, filter).then_some(OrderedWindowSurface {
                source,
                window,
                feedback: false,
                paint: !surface_is_excluded(window, exclude),
            })
        })
        .collect::<Vec<_>>();
    let mut seen = HashSet::new();
    for surface in surfaces.iter_mut().rev().filter(|surface| surface.paint) {
        surface.feedback = surface.window.is_some_and(|window| seen.insert(window));
    }
    surfaces
}

fn draw_window_feedback(
    canvas: &optics_gfx::CanvasCommands<'_>,
    window: &tessera_desktop::window::Window,
) {
    if window.minimized {
        return;
    }
    let x = window.position.x as f32;
    let y = window.position.y as f32;
    let width = window.size.w as f32;
    let height = window.size.h as f32;
    if window.suspended_by_modal {
        canvas.fill_rect(x, y, width, height, optics_gfx::rgba(10, 12, 22, 130));
    }
    if window.attention_pulse {
        let color = optics_gfx::rgba(120, 175, 255, 245);
        let t = 2.5;
        canvas.fill_rect(x, y, width, t, color);
        canvas.fill_rect(x, y + height - t, width, t, color);
        canvas.fill_rect(x, y + t, t, (height - 2.0 * t).max(0.0), color);
        canvas.fill_rect(x + width - t, y + t, t, (height - 2.0 * t).max(0.0), color);
    }
}

fn surface_passes_window_filter(
    window: Option<tessera_desktop::window::WindowId>,
    filter: Option<&HashSet<tessera_desktop::window::WindowId>>,
) -> bool {
    filter.is_none_or(|filter| window.is_some_and(|window| filter.contains(&window)))
}

fn surface_is_excluded(
    window: Option<tessera_desktop::window::WindowId>,
    exclude: Option<&HashSet<tessera_desktop::window::WindowId>>,
) -> bool {
    exclude.is_some_and(|exclude| window.is_some_and(|window| exclude.contains(&window)))
}

/// Whether this window gets a compositor-owned shadow: floating, mapped,
/// interactive, not maximized/fullscreen, with a non-empty extent. Shared
/// by the inline stroke path and the Optics blurred-shadow path (ADR-0139).
pub fn window_casts_shadow(window: &tessera_desktop::window::Window) -> bool {
    window_casts_resize_shadow(window)
}

/// Whether compositor feedback modulates the window's *own* pixels this
/// frame: the modal-suspension dim, the attention-pulse border, or an
/// in-flight open/close/move transition. A window like that cannot be
/// scanned out unmodified on an overlay plane.
///
/// The compositor's outer shadow is deliberately not part of this: it is
/// painted outside (or beneath) the opaque window rect and stays in Primary
/// when the window is offloaded (ADR-0269, `[INV-ARCH-161]`).
pub fn window_modulates_own_pixels(window: &tessera_desktop::window::Window) -> bool {
    window.attention_pulse || window.suspended_by_modal || window.transition.is_some()
}

fn window_casts_resize_shadow(window: &tessera_desktop::window::Window) -> bool {
    !window.read_only
        && !window.minimized
        && !window.state.maximized
        && !window.state.fullscreen
        && window.layout_role == tessera_desktop::layout::LayoutRole::Floating
        && window.size.w > 0
        && window.size.h > 0
}

/// Paint a subtle four-logical-pixel compositor shadow immediately below a
/// floating window. Its visual extent is intentionally independent from the
/// larger direct-resize hit target.
fn draw_window_resize_shadow(
    canvas: &optics_gfx::CanvasCommands<'_>,
    window: &tessera_desktop::window::Window,
) {
    const SHADOW_MARGIN: u32 = 4;

    let x = window.position.x as f32;
    let y = window.position.y as f32;
    let w = window.size.w as f32;
    let h = window.size.h as f32;
    let margin = SHADOW_MARGIN;
    for extent in (1..=margin).rev() {
        let inset = extent as f32 - 0.5;
        let distance_from_outer = margin - extent;
        let alpha = if window.state.activated {
            20 + distance_from_outer * 15
        } else {
            13 + distance_from_outer * 11
        };
        canvas.stroke_rrect(
            x - inset,
            y - inset,
            w + inset * 2.0,
            h + inset * 2.0,
            extent as f32 + 2.0,
            0.0,
            optics_gfx::rgba(0, 0, 0, alpha as u8),
            1.0,
        );
    }
}

impl Renderer {
    pub fn new() -> Renderer {
        Renderer {
            cache: HashMap::new(),
            dmabuf_cache: HashMap::new(),
            failed_imports: HashMap::new(),
            retired: Vec::new(),
            frame_epoch: 0,
            gc_live: std::collections::HashSet::new(),
            gc_dead_shm: Vec::new(),
            gc_dead_dmabuf: Vec::new(),
            icc_profiles: HashMap::new(),
            icc_failed: std::collections::HashSet::new(),
        }
    }

    /// Advance GPU-resource retirement after `Surface::begin_frame` has
    /// waited the slot fence. Call exactly once for each rendered frame.
    pub fn begin_frame(&mut self) {
        self.frame_epoch = self.frame_epoch.wrapping_add(1);
        let epoch = self.frame_epoch;
        self.retired
            .retain(|(_, retired_at)| epoch.wrapping_sub(*retired_at) <= 4);
    }

    /// Build the gfx image color tag for a surface's content description
    /// (`wp_color_management_v1`), parsing and caching ICC profiles on
    /// demand. An empty/default tag selects the format-derived color space
    /// (sRGB for 8-bit content).
    fn image_color_tag(
        &mut self,
        color: Option<&tessera_primitives::color::ContentColor>,
    ) -> optics_gfx::ImageColorSpace<'_> {
        match color {
            Some(tessera_primitives::color::ContentColor::Parametric(parametric)) => {
                optics_gfx::ImageColorSpace {
                    space: gfx_color_space(parametric),
                    icc: None,
                }
            }
            Some(tessera_primitives::color::ContentColor::Icc(bytes)) => {
                optics_gfx::ImageColorSpace {
                    space: None,
                    icc: self.icc_profile_for(bytes),
                }
            }
            None => optics_gfx::ImageColorSpace::default(),
        }
    }

    fn icc_profile_for(&mut self, bytes: &[u8]) -> Option<&optics_gfx::IccProfile> {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        bytes.hash(&mut hasher);
        let key = hasher.finish();
        if self.icc_profiles.contains_key(&key) {
            if let Some(entry) = self.icc_profiles.get_mut(&key) {
                entry.1 = self.frame_epoch;
            }
            return self.icc_profiles.get(&key).map(|(profile, _)| profile);
        }
        if self.icc_failed.contains(&key) {
            return None;
        }
        let profile = match optics_gfx::IccProfile::new(bytes) {
            Ok(profile) => profile,
            Err(error) => {
                log::warn!("[render] ICC profile parse failed ({error}); content renders as sRGB");
                self.icc_failed.insert(key);
                if self.icc_failed.len() > MAX_ICC_FAILED {
                    self.icc_failed.clear();
                }
                return None;
            }
        };
        if self.icc_profiles.len() >= MAX_ICC_PROFILES {
            // Evict the least-recently-used profile. Profiles are only
            // consulted at texture (re)creation, so a live texture is never
            // affected; a re-tagged surface simply re-parses its blob.
            if let Some(oldest) = self
                .icc_profiles
                .iter()
                .min_by_key(|(_, (_, last_used))| *last_used)
                .map(|(hash, _)| *hash)
            {
                self.icc_profiles.remove(&oldest);
            }
        }
        self.icc_profiles.insert(key, (profile, self.frame_epoch));
        self.icc_profiles.get(&key).map(|(profile, _)| profile)
    }

    fn cache_image(&mut self, id: usize, entry: CachedImage) {
        if let Some(old) = self.cache.insert(id, entry) {
            self.retired.push((old.image, self.frame_epoch));
        }
    }

    fn retire_cached(&mut self, id: usize) {
        if let Some(entry) = self.cache.remove(&id) {
            self.retired.push((entry.image, self.frame_epoch));
        }
    }

    fn cache_dmabuf_image(&mut self, key: (usize, u64), entry: CachedImage) {
        if let Some(old) = self.dmabuf_cache.insert(key, entry) {
            self.retired.push((old.image, self.frame_epoch));
        }

        let surface_id = key.0;
        let mut keys = self
            .dmabuf_cache
            .iter()
            .filter_map(|(candidate, entry)| {
                (candidate.0 == surface_id && *candidate != key)
                    .then_some((*candidate, entry.last_used_epoch))
            })
            .collect::<Vec<_>>();
        let keep_others = MAX_DMABUF_BUFFERS_PER_SURFACE.saturating_sub(1);
        if keys.len() <= keep_others {
            return;
        }
        keys.sort_unstable_by_key(|(_, last_used)| *last_used);
        let evict = keys.len() - keep_others;
        for (old_key, _) in keys.into_iter().take(evict) {
            self.retire_dmabuf(old_key);
        }
    }

    fn retire_dmabuf(&mut self, key: (usize, u64)) {
        if let Some(entry) = self.dmabuf_cache.remove(&key) {
            self.retired.push((entry.image, self.frame_epoch));
        }
    }

    fn retire_dmabuf_surface(&mut self, id: usize) {
        let keys = self
            .dmabuf_cache
            .keys()
            .copied()
            .filter(|key| key.0 == id)
            .collect::<Vec<_>>();
        for key in keys {
            self.retire_dmabuf(key);
        }
    }

    /// Immediately evict all cached textures (SHM and DMA-BUF) for a surface
    /// that has been destroyed, releasing GPU resources without waiting for GC.
    pub fn evict_surface(&mut self, surface_id: usize) {
        self.retire_cached(surface_id);
        self.retire_dmabuf_surface(surface_id);
        self.failed_imports.remove(&surface_id);
    }

    /// Drop cached textures for surfaces no longer present. Call once per frame
    /// with every live surface id (shm and dma-buf). Reuses internal scratch
    /// buffers so no set or list is heap-allocated on the steady-state path.
    pub fn gc(&mut self, live_ids: impl Iterator<Item = usize>) {
        self.gc_live.clear();
        self.gc_live.extend(live_ids);
        // Collect dead ids into the scratch Vec, then move it out so the loop
        // body can mutate the cache/dmabuf_cache without holding a borrow on
        // the scratch field.
        self.gc_dead_shm.clear();
        self.gc_dead_shm.extend(
            self.cache
                .keys()
                .copied()
                .filter(|id| !self.gc_live.contains(id)),
        );
        let dead_shm = std::mem::take(&mut self.gc_dead_shm);
        for id in &dead_shm {
            if let Some(entry) = self.cache.remove(id) {
                self.retired.push((entry.image, self.frame_epoch));
            }
        }
        self.gc_dead_shm = dead_shm;

        self.gc_dead_dmabuf.clear();
        self.gc_dead_dmabuf.extend(
            self.dmabuf_cache
                .keys()
                .copied()
                .filter(|(id, _)| !self.gc_live.contains(id)),
        );
        let dead_dmabuf = std::mem::take(&mut self.gc_dead_dmabuf);
        for key in &dead_dmabuf {
            self.retire_dmabuf(*key);
        }
        self.gc_dead_dmabuf = dead_dmabuf;

        self.failed_imports.retain(|k, _| self.gc_live.contains(k));
    }

    /// Composite toplevel surfaces into `canvas`. Each is uploaded to a cached
    /// gfx texture (re-uploaded only when its generation changes) and drawn
    /// at the position declared in its `geometry`. `origin` is kept for API
    /// stability but no longer offsets the draw — surface positions are
    /// authoritative.
    pub fn draw_toplevels(
        &mut self,
        device: &optics_gfx::Device,
        canvas: &optics_gfx::CanvasCommands<'_>,
        frames: &[SurfacePixels<'_>],
        _origin: (f32, f32),
    ) {
        self.draw_toplevels_impl(device, canvas, frames, None, None);
    }

    /// As [`draw_toplevels`](Self::draw_toplevels), but each frame's natural
    /// destination rect is passed through `map` before drawing — the
    /// overview's grid placement (M9). Window transitions do not apply in
    /// mapped mode; `map` fully owns placement.
    pub fn draw_toplevels_mapped(
        &mut self,
        device: &optics_gfx::Device,
        canvas: &optics_gfx::CanvasCommands<'_>,
        frames: &[SurfacePixels<'_>],
        map: &dyn Fn(
            Option<tessera_desktop::window::WindowId>,
            tessera_primitives::Rect,
        ) -> tessera_primitives::Rect,
    ) {
        self.draw_toplevels_impl(device, canvas, frames, Some(map), None);
    }

    /// Composite shm and dma-buf surfaces in one compositor-provided stacking
    /// order. The order may interleave toplevels, popups, and subsurfaces;
    /// painting any surface class or backing type in a separate global batch
    /// can violate window-tree occlusion.
    pub fn draw_surfaces_ordered(
        &mut self,
        device: &optics_gfx::Device,
        canvas: &optics_gfx::CanvasCommands<'_>,
        order: &[usize],
        shm: &[SurfacePixels<'_>],
        dmabuf: &[SurfaceDmabuf],
    ) {
        self.draw_surfaces_ordered_impl(
            device,
            canvas,
            order,
            shm,
            dmabuf,
            OrderedSurfaceOptions::default(),
        );
    }

    /// Ordered mixed-backing drawing with one compositor-owned shadow
    /// inserted beneath each floating window tree. The first ordered surface
    /// for a window may be a below-parent subsurface, so inserting here (not
    /// in a separate global pass) preserves both subtree and window z-order.
    /// Modal dimming and attention feedback follow the last surface of each
    /// window tree, before any higher window is painted.
    /// The style selects between the inline stroke shadow, the pre-rendered
    /// Optics blurred shadow (`soft_shadows`), and none (ADR-0139).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_surfaces_ordered_with_window_shadows(
        &mut self,
        device: &optics_gfx::Device,
        canvas: &optics_gfx::CanvasCommands<'_>,
        order: &[usize],
        shm: &[SurfacePixels<'_>],
        dmabuf: &[SurfaceDmabuf],
        windows: &[tessera_desktop::window::Window],
        soft_shadows: Option<&SoftShadowLayer<'_>>,
        shadow_style: tessera_desktop::window::WindowShadowStyle,
    ) {
        self.draw_surfaces_ordered_impl(
            device,
            canvas,
            order,
            shm,
            dmabuf,
            OrderedSurfaceOptions {
                windows: Some(windows),
                soft_shadows,
                shadow_style,
                ..Default::default()
            },
        );
    }

    /// Ordered mixed-backing drawing with shadows, excluding the client
    /// surface trees that another output layer will scan out.
    ///
    /// The caller must have proven the excluded window opaque and topmost, and
    /// must own the old/new Primary damage when the excluded set changes. The
    /// excluded tree's surfaces and modal/attention feedback contribute no
    /// pixels to this pass; its compositor-owned outer shadow is still drawn
    /// at the window's z-order so it shows around the overlay plane
    /// (ADR-0269).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_surfaces_ordered_with_window_shadows_excluding(
        &mut self,
        device: &optics_gfx::Device,
        canvas: &optics_gfx::CanvasCommands<'_>,
        order: &[usize],
        shm: &[SurfacePixels<'_>],
        dmabuf: &[SurfaceDmabuf],
        windows: &[tessera_desktop::window::Window],
        soft_shadows: Option<&SoftShadowLayer<'_>>,
        shadow_style: tessera_desktop::window::WindowShadowStyle,
        excluded: &HashSet<tessera_desktop::window::WindowId>,
    ) {
        self.draw_surfaces_ordered_with_window_shadows_and_underlay(
            device,
            canvas,
            order,
            shm,
            dmabuf,
            windows,
            soft_shadows,
            shadow_style,
            excluded,
            None,
        );
    }

    /// Ordered mixed-backing drawing with shadows, excluding overlay windows
    /// (ADR-0269) and optionally punching a transparent `(0, 0, 0, 0)` hole at
    /// `underlay_hole_surface`'s exact z-order (ADR-0277, `[INV-ARCH-172]`).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_surfaces_ordered_with_window_shadows_and_underlay(
        &mut self,
        device: &optics_gfx::Device,
        canvas: &optics_gfx::CanvasCommands<'_>,
        order: &[usize],
        shm: &[SurfacePixels<'_>],
        dmabuf: &[SurfaceDmabuf],
        windows: &[tessera_desktop::window::Window],
        soft_shadows: Option<&SoftShadowLayer<'_>>,
        shadow_style: tessera_desktop::window::WindowShadowStyle,
        excluded: &HashSet<tessera_desktop::window::WindowId>,
        underlay_hole_surface: Option<usize>,
    ) {
        self.draw_surfaces_ordered_impl(
            device,
            canvas,
            order,
            shm,
            dmabuf,
            OrderedSurfaceOptions {
                windows: Some(windows),
                soft_shadows,
                shadow_style,
                window_exclude: Some(excluded),
                underlay_hole_surface,
                ..Default::default()
            },
        );
    }

    /// Draw one workspace as an independent scene layer. The compositor may
    /// collect surfaces from several workspaces for an animated transition,
    /// but each call retains only this page's complete window trees and their
    /// internal mixed-backing Z-order.
    pub fn draw_workspace_surface_layer(
        &mut self,
        device: &optics_gfx::Device,
        canvas: &optics_gfx::CanvasCommands<'_>,
        order: &[usize],
        shm: &[SurfacePixels<'_>],
        dmabuf: &[SurfaceDmabuf],
        layer: WorkspaceSurfaceLayer<'_>,
    ) {
        self.draw_surfaces_ordered_impl(
            device,
            canvas,
            order,
            shm,
            dmabuf,
            OrderedSurfaceOptions {
                windows: Some(layer.windows),
                window_filter: Some(layer.window_filter),
                ..Default::default()
            },
        );
    }

    /// Ordered mixed-backing surface drawing with overview placement applied.
    pub fn draw_surfaces_ordered_mapped(
        &mut self,
        device: &optics_gfx::Device,
        canvas: &optics_gfx::CanvasCommands<'_>,
        order: &[usize],
        shm: &[SurfacePixels<'_>],
        dmabuf: &[SurfaceDmabuf],
        map: &dyn Fn(
            Option<tessera_desktop::window::WindowId>,
            tessera_primitives::Rect,
        ) -> tessera_primitives::Rect,
    ) {
        self.draw_surfaces_ordered_impl(
            device,
            canvas,
            order,
            shm,
            dmabuf,
            OrderedSurfaceOptions {
                map: Some(map),
                ..Default::default()
            },
        );
    }

    /// Ordered mapped drawing with one shared appearance for every remapped
    /// surface. This is used by transient scene previews whose complete
    /// surface tree needs one rounded silhouette and color-preserving focus.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_surfaces_ordered_mapped_with_style(
        &mut self,
        device: &optics_gfx::Device,
        canvas: &optics_gfx::CanvasCommands<'_>,
        order: &[usize],
        shm: &[SurfacePixels<'_>],
        dmabuf: &[SurfaceDmabuf],
        map: &dyn Fn(
            Option<tessera_desktop::window::WindowId>,
            tessera_primitives::Rect,
        ) -> tessera_primitives::Rect,
        style: MappedSurfaceStyle,
    ) {
        self.draw_surfaces_ordered_impl(
            device,
            canvas,
            order,
            shm,
            dmabuf,
            OrderedSurfaceOptions {
                map: Some(map),
                mapped_style: Some(style),
                ..Default::default()
            },
        );
    }

    /// Compatibility entry point for callers that only supply xdg-role
    /// surfaces. New scene composition should use
    /// [`draw_surfaces_ordered`](Self::draw_surfaces_ordered).
    pub fn draw_toplevels_ordered(
        &mut self,
        device: &optics_gfx::Device,
        canvas: &optics_gfx::CanvasCommands<'_>,
        order: &[usize],
        shm: &[SurfacePixels<'_>],
        dmabuf: &[SurfaceDmabuf],
    ) {
        self.draw_surfaces_ordered(device, canvas, order, shm, dmabuf);
    }

    /// Compatibility entry point for mapped xdg-role-only drawing.
    pub fn draw_toplevels_ordered_mapped(
        &mut self,
        device: &optics_gfx::Device,
        canvas: &optics_gfx::CanvasCommands<'_>,
        order: &[usize],
        shm: &[SurfacePixels<'_>],
        dmabuf: &[SurfaceDmabuf],
        map: &dyn Fn(
            Option<tessera_desktop::window::WindowId>,
            tessera_primitives::Rect,
        ) -> tessera_primitives::Rect,
    ) {
        self.draw_surfaces_ordered_mapped(device, canvas, order, shm, dmabuf, map);
    }

    fn draw_surfaces_ordered_impl(
        &mut self,
        device: &optics_gfx::Device,
        canvas: &optics_gfx::CanvasCommands<'_>,
        order: &[usize],
        shm: &[SurfacePixels<'_>],
        dmabuf: &[SurfaceDmabuf],
        options: OrderedSurfaceOptions<'_>,
    ) {
        let map = options.map;
        let mapped_style = options.mapped_style;
        // One upload batch per composite: every SHM texture refresh and
        // recreation recorded in this pass reaches the queue through a
        // single vkQueueSubmit instead of one submit (plus command-pool
        // recycle) per surface. See `Device::uploads_begin`.
        let _uploads = device.uploads_begin();
        let shm_ids = shm.iter().map(|frame| frame.id).collect::<Vec<_>>();
        let dmabuf_ids = dmabuf.iter().map(|frame| frame.id).collect::<Vec<_>>();
        let windows = options.windows.map(|windows| {
            windows
                .iter()
                .map(|window| (window.id, window))
                .collect::<HashMap<_, _>>()
        });
        let mut shadowed = HashSet::new();
        let surfaces = ordered_window_surfaces(
            ordered_surface_sources(order, &shm_ids, &dmabuf_ids),
            |source| match source {
                OrderedSurfaceSource::Shm(index) => shm[index].window,
                OrderedSurfaceSource::Dmabuf(index) => dmabuf[index].window,
            },
            options.window_filter,
            options.window_exclude,
        );
        for OrderedWindowSurface {
            source,
            window: window_id,
            feedback,
            paint,
        } in surfaces
        {
            if let Some(window_id) = window_id
                && shadowed.insert(window_id)
                && let Some(window) = windows.as_ref().and_then(|windows| windows.get(&window_id))
            {
                match options.shadow_style {
                    tessera_desktop::window::WindowShadowStyle::None => {}
                    tessera_desktop::window::WindowShadowStyle::Resize => {
                        if window_casts_resize_shadow(window) {
                            draw_window_resize_shadow(canvas, window);
                        }
                    }
                    tessera_desktop::window::WindowShadowStyle::Soft => {
                        if window_casts_resize_shadow(window)
                            && let Some(entry) = options.soft_shadows.and_then(|layer| {
                                layer.entries.iter().find(|entry| entry.window == window_id)
                            })
                        {
                            // SAFETY: the entry's raw pointer is the shadow
                            // filter's slot output for this frame; the
                            // composition root guarantees it stays valid
                            // through this frame's passes (ADR-0074
                            // frame-slot lifetime). One draw call, read-only,
                            // inside this canvas pass.
                            let destination = optics_gfx::sys::optics_gfx_rect {
                                x: entry.x,
                                y: entry.y,
                                w: entry.w,
                                h: entry.h,
                            };
                            let geom = optics_gfx::sys::optics_gfx_geometry {
                                kind: optics_gfx::sys::optics_gfx_geom_kind::OPTICS_GFX_GEOM_RECT,
                                _pad: [0; 3],
                                stroke: optics_gfx::sys::optics_gfx_stroke_style {
                                    width: 0.0,
                                    ..Default::default()
                                },
                                __bindgen_anon_1:
                                    optics_gfx::sys::optics_gfx_geometry__bindgen_ty_1 {
                                        rect: optics_gfx::sys::optics_gfx_geom_rect_data {
                                            rect: destination,
                                        },
                                    },
                            };
                            let brush = optics_gfx::sys::optics_gfx_brush {
                                kind: optics_gfx::sys::optics_gfx_brush_kind::OPTICS_GFX_BRUSH_IMAGE_PATTERN,
                                blend: optics_gfx::sys::optics_gfx_blend_mode::OPTICS_GFX_BLEND_SRC_OVER,
                                opacity: 1.0,
                                __bindgen_anon_1: optics_gfx::sys::optics_gfx_brush__bindgen_ty_1 {
                                    image: optics_gfx::sys::optics_gfx_brush_image_data {
                                        image: entry.raw,
                                        sampler: std::ptr::null_mut(),
                                        src_rect: optics_gfx::sys::optics_gfx_rect {
                                            x: 0.0,
                                            y: 0.0,
                                            w: 0.0,
                                            h: 0.0,
                                        },
                                        opaque_only: false,
                                        tint: 0xFFFFFFFF,
                                        clip_rect: optics_gfx::sys::optics_gfx_rect {
                                            x: 0.0,
                                            y: 0.0,
                                            w: 0.0,
                                            h: 0.0,
                                        },
                                        clip_radii: optics_gfx::CornerRadii::ZERO.to_raw(),
                                        clip_curvature: 0.0,
                                    },
                                },
                            };
                            unsafe {
                                optics_gfx::sys::optics_gfx_canvas_draw_geometry(
                                    canvas.as_raw(),
                                    &optics_gfx::sys::optics_gfx_canvas_draw_geometry_opts {
                                        geom: &geom,
                                        brush: &brush,
                                    },
                                )
                            };
                        }
                    }
                }
            }
            if !paint {
                continue;
            }
            match source {
                OrderedSurfaceSource::Shm(index) => self.draw_toplevels_impl(
                    device,
                    canvas,
                    std::slice::from_ref(&shm[index]),
                    map,
                    mapped_style,
                ),
                OrderedSurfaceSource::Dmabuf(index) => {
                    let frame = &dmabuf[index];
                    if options.underlay_hole_surface == Some(frame.id) {
                        let rect = presentation::SurfacePlacement::resolve(
                            &frame.geometry,
                            frame.width,
                            frame.height,
                        )
                        .rect();
                        punch_underlay_hole_rect(canvas, rect);
                    } else {
                        self.draw_dmabuf_toplevels_impl(
                            device,
                            canvas,
                            std::slice::from_ref(frame),
                            map,
                            mapped_style,
                        );
                    }
                }
            }
            if feedback && let Some(window) = window_id.and_then(|id| windows.as_ref()?.get(&id)) {
                draw_window_feedback(canvas, window);
            }
        }
    }

    /// Draw one frame of every closing-window ghost (ADR-0029 close
    /// transition). Ghosts have no protocol identity left — the model window
    /// is gone — so each view carries its own never-reused id, its
    /// interpolated rect, and its fading opacity. The texture is cached under
    /// that id and dies with the ghost's cache retirement below.
    pub fn draw_closing_frames(
        &mut self,
        device: &optics_gfx::Device,
        canvas: &optics_gfx::CanvasCommands<'_>,
        ghosts: &[tessera_primitives::ClosingGhostView],
    ) {
        // One upload batch for all ghost uploads; see
        // `draw_surfaces_ordered_impl`.
        let _uploads = device.uploads_begin();
        for ghost in ghosts {
            let alpha = (ghost.opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
            if alpha == 0 {
                continue;
            }
            let style = optics_gfx::ImageStyle {
                tint: optics_gfx::rgba(255, 255, 255, alpha),
                blend: optics_gfx::BlendMode::SrcOver,
            };
            if ghost.dmabuf_fd >= 0
                && let Some(fmt) = drm_format_to_gfx(ghost.drm_format)
            {
                let key = (ghost.id, ghost.dmabuf_fd as u64);
                if !self.dmabuf_cache.contains_key(&key) {
                    // gfx owns and closes the plane fd on a successful
                    // import (see <optics/gfx/dmabuf.h>). The ghost's fd is owned by
                    // its `DmabufBuffer`, which still closes it when the
                    // closing frame settles — handing gfx that same
                    // descriptor would double-close it and could take an
                    // unrelated fd down with it. Hand gfx a fresh duplicate,
                    // exactly as the live path does. The duplicate is an
                    // `OwnedFd` from the start: a failed import closes it via
                    // its own drop, and success hands it to gfx.
                    let mut dup_planes = Vec::with_capacity(4);
                    let mut dup_ok = true;
                    let plane0 = tessera_primitives::dmabuf::DmabufPlane {
                        fd: ghost.dmabuf_fd,
                        offset: ghost.offset,
                        stride: ghost.stride,
                    };
                    for plane in std::iter::once(plane0).chain(
                        ghost
                            .extra_planes
                            .iter()
                            .take_while(|p| p.is_some())
                            .filter_map(|p| *p),
                    ) {
                        match unsafe { BorrowedFd::borrow_raw(plane.fd) }.try_clone_to_owned() {
                            Ok(fd) => dup_planes.push(optics_gfx::DmabufPlane {
                                fd,
                                offset: plane.offset,
                                stride: plane.stride,
                            }),
                            Err(_) => {
                                dup_ok = false;
                                break;
                            }
                        }
                    }
                    if !dup_ok {
                        continue;
                    }
                    let imported = unsafe {
                        let tag = self.image_color_tag(ghost.color.as_ref());
                        optics_gfx::Image::import_dmabuf(
                            device,
                            optics_gfx::DmabufImage {
                                width: ghost.buffer_width as u32,
                                height: ghost.buffer_height as u32,
                                format: fmt,
                                modifier: ghost.modifier,
                                planes: dup_planes,
                                acquire_sync_fd: None,
                                ownership: optics_gfx::DmabufOwnership::Borrowed,
                                color_space: tag,
                            },
                        )
                    };
                    match imported {
                        Ok(img) => {
                            self.cache_dmabuf_image(
                                key,
                                CachedImage {
                                    image: img,
                                    generation: 0,
                                    modifier: ghost.modifier,
                                    width: ghost.buffer_width as u32,
                                    height: ghost.buffer_height as u32,
                                    color: ghost.color.clone(),
                                    last_used_epoch: self.frame_epoch,
                                },
                            );
                        }
                        Err(_) => continue,
                    }
                }
                if let Some(entry) = self.dmabuf_cache.get(&key) {
                    let img = &entry.image;
                    // Scale the whole buffer into the interpolated ghost
                    // rect: the logical draw origin plus the scale factor
                    // from logical size to rect keeps CSD insets intact.
                    canvas.draw_image_with_style(
                        img,
                        ghost.rect.origin.x as f32,
                        ghost.rect.origin.y as f32,
                        ghost.rect.size.w as f32,
                        ghost.rect.size.h as f32,
                        &style,
                    );
                }
            } else if !ghost.pixels.is_empty() && !self.cache.contains_key(&ghost.id) {
                let uploaded = {
                    let tag = self.image_color_tag(ghost.color.as_ref());
                    optics_gfx::Image::from_bytes_with_color_space(
                        device,
                        ghost.buffer_width as u32,
                        ghost.buffer_height as u32,
                        optics_gfx::Format::Bgra8Unorm,
                        ghost.pixels,
                        tag,
                    )
                };
                if let Ok(img) = uploaded {
                    self.cache_image(
                        ghost.id,
                        CachedImage {
                            image: img,
                            generation: 0,
                            modifier: 0,
                            width: ghost.buffer_width as u32,
                            height: ghost.buffer_height as u32,
                            color: ghost.color.clone(),
                            last_used_epoch: self.frame_epoch,
                        },
                    );
                }
            }
            if let Some(entry) = self.cache.get(&ghost.id) {
                let img = &entry.image;
                canvas.draw_image_with_style(
                    img,
                    ghost.rect.origin.x as f32,
                    ghost.rect.origin.y as f32,
                    ghost.rect.size.w as f32,
                    ghost.rect.size.h as f32,
                    &style,
                );
            }
        }
    }

    fn draw_toplevels_impl(
        &mut self,
        device: &optics_gfx::Device,
        canvas: &optics_gfx::CanvasCommands<'_>,
        frames: &[SurfacePixels<'_>],
        map: Option<
            &dyn Fn(
                Option<tessera_desktop::window::WindowId>,
                tessera_primitives::Rect,
            ) -> tessera_primitives::Rect,
        >,
        mapped_style: Option<MappedSurfaceStyle>,
    ) {
        // One upload batch per composite; see `draw_surfaces_ordered_impl`.
        let _uploads = device.uploads_begin();
        for f in frames.iter() {
            self.retire_dmabuf_surface(f.id);
            // Upload gating has two layers:
            //
            // * WHEN to upload: only when the surface committed new
            //   contents — the server bumps the generation on every
            //   buffer attach — or when the cached texture's dimensions
            //   no longer match the frame's. Damage rects persist until
            //   the next commit, so they must never trigger an upload on
            //   their own (a static surface would otherwise re-upload
            //   every rendered frame).
            //
            // * HOW to upload (mirrors the server's incremental shm
            //   copy): a same-size commit with usable damage refreshes
            //   only the damage bounding box; an explicit `damage_full`,
            //   a first frame, a resize, or a transform replaces the whole
            //   texture. Empty damage with `damage_full == false` is a
            //   visible no-op, not a full upload.
            let (tex_w, tex_h) = transformed_dims(f.width, f.height, f.geometry.transform);
            let dims_match = self
                .cache
                .get(&f.id)
                .is_some_and(|c| c.image.size() == (tex_w as u32, tex_h as u32));
            // A color-tag change leaves the pixels identical but requires a
            // fresh, tagged texture — never the incremental path.
            let tag_changed = self.cache.get(&f.id).is_some_and(|c| c.color != f.color);
            let new_contents = tag_changed
                || self
                    .cache
                    .get(&f.id)
                    .is_none_or(|c| c.generation != f.generation);
            if !dims_match || new_contents {
                // Refresh strategy, cheapest first:
                //
                // 1. An upright, same-tag texture whose cached size still
                //    matches can be refreshed **in place** with a full
                //    `update_region`. The pixel copy is the same staging
                //    upload `optics_gfx_image_create` performs, but it skips
                //    re-allocating the VkImage, re-registering it in the
                //    bindless heap, retiring the old texture through the
                //    deferred-release queue, and the per-upload queue
                //    submit churn that dominated CPU profiles for
                //    continuously-updating SHM clients (terminals, browser
                //    tabs) on HiDPI outputs. An explicit `damage_full`
                //    rewrites the whole texture through this path.
                // 2. Same conditions *plus* usable surface-local damage:
                //    upload only the damage bounding box.
                // 3. Anything else (first frame, resize, color-tag change,
                //    rotated buffer): recreate through `optics_gfx_image_create`.
                let upright = f.geometry.transform == Transform::Normal;
                let in_place =
                    dims_match && !tag_changed && upright && self.cache.contains_key(&f.id);
                // Incremental refresh additionally requires the server to
                // have supplied usable surface-local damage. The mapping is
                // the exact inverse of the renderer's sampling pipeline —
                // buffer transform, buffer scale, viewport source crop and
                // destination stretch — not a bare scale factor. A crop has an
                // origin; dropping it refreshes the wrong buffer pixels.
                if in_place {
                    let plan = plan_shm_upload(f);
                    // A bounding superset of the commit damage is uploaded
                    // from the *current snapshot*, so over-covering is safe;
                    // under-covering strands stale texture pixels. A `None`
                    // plan with damage_full=false means the commit changed no
                    // visible pixel: consume the generation without touching
                    // the texture. Do not skip the draw below — another
                    // surface's damage, a transition, or a full repaint can
                    // still put this surface inside the frame's render area.
                    let damage_box = match plan {
                        ShmUploadPlan::None => {
                            if log::log_enabled!(
                                target: "tessera.damage.upload",
                                log::Level::Trace
                            ) {
                                log::trace!(
                                    target: "tessera.damage.upload",
                                    "shm texture upload metric=shm.upload count=1 id={} window={:?} generation={} full={} damage_rects={} mode=none",
                                    f.id,
                                    f.window,
                                    f.generation,
                                    f.damage_full,
                                    f.damage.len(),
                                );
                            }
                            if let Some(cached) = self.cache.get_mut(&f.id) {
                                cached.generation = f.generation;
                                cached.last_used_epoch = self.frame_epoch;
                            }
                            None
                        }
                        ShmUploadPlan::Full => Some((0, 0, f.width, f.height)),
                        ShmUploadPlan::Region(rect) => Some((
                            rect.origin.x,
                            rect.origin.y,
                            rect.origin.x.saturating_add(rect.size.w),
                            rect.origin.y.saturating_add(rect.size.h),
                        )),
                    };
                    if let Some((x0, y0, x1, y1)) = damage_box
                        && x0 < x1
                        && y0 < y1
                        && let Some(entry) = self.cache.get(&f.id)
                    {
                        if log::log_enabled!(target: "tessera.damage.upload", log::Level::Trace) {
                            let mode = if x0 == 0 && y0 == 0 && x1 == f.width && y1 == f.height {
                                "full"
                            } else {
                                "partial"
                            };
                            log::trace!(
                                target: "tessera.damage.upload",
                                "shm texture upload metric=shm.upload count=1 id={} window={:?} generation={} full={} damage_rects={} mode={} box_x={} box_y={} box_width={} box_height={}",
                                f.id,
                                f.window,
                                f.generation,
                                f.damage_full,
                                f.damage.len(),
                                mode,
                                x0,
                                y0,
                                x1 - x0,
                                y1 - y0,
                            );
                        }
                        let img = &entry.image;
                        let (bw, bh) = ((x1 - x0) as u32, (y1 - y0) as u32);
                        let updated = if x0 == 0
                            && y0 == 0
                            && bw == f.width as u32
                            && bh == f.height as u32
                        {
                            // Full-surface box: upload straight from the
                            // snapshot, no extraction copy.
                            img.update_region(0, 0, bw, bh, f.pixels)
                        } else {
                            // Tightly packed BGRA8: stride = width * 4.
                            // Leverage Optics' `update_region_strided` to upload directly
                            // from the strided SHM buffer to the GPU sub-region without
                            // intermediate row-by-row CPU staging copies (ADR-0210, INV-ARCH-100).
                            let bpp = 4usize;
                            let stride = f.width as usize * bpp;
                            let start = y0 as usize * stride + x0 as usize * bpp;
                            if start < f.pixels.len() {
                                img.update_region_strided(
                                    x0 as u32,
                                    y0 as u32,
                                    bw,
                                    bh,
                                    stride,
                                    &f.pixels[start..],
                                )
                            } else {
                                img.update_region(0, 0, f.width as u32, f.height as u32, f.pixels)
                            }
                        };
                        match updated {
                            Ok(()) => {
                                if let Some(cached) = self.cache.get_mut(&f.id) {
                                    cached.generation = f.generation;
                                    cached.last_used_epoch = self.frame_epoch;
                                }
                            }
                            Err(_) => {
                                // A partial refresh that failed leaves
                                // the texture a frame behind the
                                // snapshot with no guaranteed full
                                // upload coming. Retire the entry so
                                // the next frame re-uploads the whole
                                // (always accurate) snapshot instead
                                // of tearing indefinitely.
                                self.retire_cached(f.id);
                            }
                        }
                    }
                } else {
                    // Apply the buffer transform on the CPU at upload time.
                    // For the common case (Normal) this is a borrowed Cow
                    // with no allocation; axis-swapping rotations return an
                    // owned staging buffer. GPU-side transforms in gfx's
                    // image shader are the long-term path.
                    let transformed = transform_pixels(
                        f.pixels,
                        f.width as usize,
                        f.height as usize,
                        f.geometry.transform,
                    );
                    let uploaded = {
                        let tag = self.image_color_tag(f.color.as_ref());
                        optics_gfx::Image::from_bytes_with_color_space(
                            device,
                            tex_w as u32,
                            tex_h as u32,
                            optics_gfx::Format::Bgra8Unorm,
                            &transformed,
                            tag,
                        )
                    };
                    if let Ok(img) = uploaded {
                        self.cache_image(
                            f.id,
                            CachedImage {
                                image: img,
                                generation: f.generation,
                                modifier: 0,
                                width: f.width as u32,
                                height: f.height as u32,
                                color: f.color.clone(),
                                last_used_epoch: self.frame_epoch,
                            },
                        );
                    }
                }
            }
            if let Some(entry) = self.cache.get(&f.id) {
                let img = &entry.image;
                let x = f.geometry.position.x as f32;
                let y = f.geometry.position.y as f32;
                // Apply wp_viewport and buffer_scale to compute the
                // destination rectangle. Viewport source coordinates are
                // after buffer transform *and scale*, so convert them back to
                // buffer-pixel UVs using buffer_scale.
                let (tw, th) = transformed_dims(f.width, f.height, f.geometry.transform);
                let (mut dst_w, mut dst_h) = destination_size(
                    (tw, th),
                    f.geometry.viewport_src,
                    f.geometry.viewport_dst,
                    f.geometry.buffer_scale,
                );
                // wl_surface opaque regions are expressed in the surface's
                // untransformed logical coordinate space. Preserve that
                // extent before a window transition temporarily rescales the
                // destination rectangle.
                let surface_logical = (dst_w, dst_h);
                // ADR-0029: an in-flight window transition draws the texture
                // scaled to the interpolated size instead of the
                // buffer-implied size. Mapped mode (overview) ignores it;
                // the map owns placement.
                if map.is_none()
                    && let Some(size) = f.geometry.transition_size
                {
                    dst_w = size.w as f32;
                    dst_h = size.h as f32;
                }
                // ADR-0029 open/close fade: modulate the whole blit through a
                // translucent solid paint. The opaque-region split is skipped
                // while fading — SRC-replace ignores paint alpha and would
                // punch opaque holes in the fade.
                let fade_style = if map.is_none() {
                    f.geometry.transition_opacity.map(|opacity| {
                        let alpha = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
                        optics_gfx::ImageStyle {
                            tint: optics_gfx::rgba(255, 255, 255, alpha),
                            blend: optics_gfx::BlendMode::SrcOver,
                        }
                    })
                } else {
                    None
                };
                if let Some(map) = map {
                    let natural = tessera_primitives::Rect::new(
                        x as i32,
                        y as i32,
                        dst_w.max(1.0) as i32,
                        dst_h.max(1.0) as i32,
                    );
                    let mapped = map(f.window, natural);
                    if let Some(style) = mapped_style {
                        let (brightness, alpha) = mapped_surface_modulation(style);
                        let image_style = optics_gfx::ImageStyle {
                            tint: optics_gfx::rgba(brightness, brightness, brightness, alpha),
                            blend: optics_gfx::BlendMode::SrcOver,
                        };
                        let clip = style.rounded_clip;
                        canvas.draw_image_clipped_rrect_with_style(
                            img,
                            mapped.origin.x as f32,
                            mapped.origin.y as f32,
                            mapped.size.w as f32,
                            mapped.size.h as f32,
                            clip.origin.x as f32,
                            clip.origin.y as f32,
                            clip.size.w as f32,
                            clip.size.h as f32,
                            style.corner_radius,
                            &image_style,
                        );
                    } else {
                        canvas.draw_image(
                            img,
                            mapped.origin.x as f32,
                            mapped.origin.y as f32,
                            mapped.size.w as f32,
                            mapped.size.h as f32,
                        );
                    }
                    continue;
                }
                if let Some(style) = &fade_style {
                    // Fading (open/close): one translucent blit of the whole
                    // surface. draw_image_with_style source-overs the tinted
                    // texture, so a white tint with the fade alpha both fades
                    // the window and keeps per-pixel alpha intact.
                    canvas.draw_image_with_style(img, x, y, dst_w, dst_h, style);
                    continue;
                }
                match f.geometry.viewport_src {
                    _ if map.is_none() && f.geometry.minimize_warp.is_some() => {
                        // Genie minimize flight: slice the window into
                        // horizontal strips pinched toward the dock icon. The
                        // opaque-region split is skipped for the few hundred
                        // milliseconds the warp lasts.
                        let warp = f.geometry.minimize_warp.expect("checked above");
                        let (su, sv, sw, sh) = match f.geometry.viewport_src {
                            Some(src) => viewport_uv(src, (tw, th), f.geometry.buffer_scale),
                            None => (0.0, 0.0, 1.0, 1.0),
                        };
                        for strip in genie_strips(x, y, dst_w, dst_h, warp.target, warp.progress) {
                            canvas.draw_image_sub(
                                img,
                                strip.dst_x,
                                strip.dst_y,
                                strip.dst_w,
                                strip.dst_h,
                                su + sw * strip.src_u,
                                sv + sh * strip.src_v,
                                sw * strip.src_du,
                                sh * strip.src_dv,
                            );
                        }
                    }
                    Some(src) => {
                        let (su, sv, sw, sh) = viewport_uv(src, (tw, th), f.geometry.buffer_scale);
                        let can_split =
                            f.geometry.transform == tessera_primitives::Transform::Normal;
                        let (opaque, blended) = split_opaque_blit(
                            (x, y, dst_w, dst_h),
                            surface_logical,
                            f.opaque_region,
                            can_split,
                        );
                        for b in &opaque {
                            canvas.draw_image_opaque_sub(
                                img,
                                b.dst_x,
                                b.dst_y,
                                b.dst_w,
                                b.dst_h,
                                su + sw * b.src_u,
                                sv + sh * b.src_v,
                                sw * b.src_du,
                                sh * b.src_dv,
                            );
                        }
                        for b in &blended {
                            canvas.draw_image_sub(
                                img,
                                b.dst_x,
                                b.dst_y,
                                b.dst_w,
                                b.dst_h,
                                su + sw * b.src_u,
                                sv + sh * b.src_v,
                                sw * b.src_du,
                                sh * b.src_dv,
                            );
                        }
                    }
                    None => {
                        // Split on the client's opaque_region so the pixels it
                        // declares opaque use SRC-replace (no destination
                        // readback) and only the translucent remainder pays the
                        // source-over merge. SHM XRGB alpha is already forced
                        // opaque at ingest, so SRC-replace is pixel-correct here
                        // too. Opaque-region mapping is only well-defined without
                        // a buffer transform.
                        let can_split =
                            f.geometry.transform == tessera_primitives::Transform::Normal;
                        let (opaque, blended) = split_opaque_blit(
                            (x, y, dst_w, dst_h),
                            surface_logical,
                            f.opaque_region,
                            can_split,
                        );
                        for b in &opaque {
                            canvas.draw_image_opaque_sub(
                                img, b.dst_x, b.dst_y, b.dst_w, b.dst_h, b.src_u, b.src_v,
                                b.src_du, b.src_dv,
                            );
                        }
                        for b in &blended {
                            canvas.draw_image_sub(
                                img, b.dst_x, b.dst_y, b.dst_w, b.dst_h, b.src_u, b.src_v,
                                b.src_du, b.src_dv,
                            );
                        }
                    }
                }
            }
        }
    }

    /// Composite dma-buf-backed toplevels by zero-copy import. Each surface's
    /// fd is imported into a cached gfx texture (re-imported only when the
    /// generation changes) and drawn at the position declared in its geometry.
    pub fn draw_dmabuf_toplevels(
        &mut self,
        device: &optics_gfx::Device,
        canvas: &optics_gfx::CanvasCommands<'_>,
        frames: &[SurfaceDmabuf],
        _origin: (f32, f32),
    ) {
        self.draw_dmabuf_toplevels_impl(device, canvas, frames, None, None);
    }

    /// As [`draw_dmabuf_toplevels`](Self::draw_dmabuf_toplevels), but each
    /// frame's natural destination rect is passed through `map` first (the
    /// overview's grid placement, M9).
    pub fn draw_dmabuf_toplevels_mapped(
        &mut self,
        device: &optics_gfx::Device,
        canvas: &optics_gfx::CanvasCommands<'_>,
        frames: &[SurfaceDmabuf],
        map: &dyn Fn(
            Option<tessera_desktop::window::WindowId>,
            tessera_primitives::Rect,
        ) -> tessera_primitives::Rect,
    ) {
        self.draw_dmabuf_toplevels_impl(device, canvas, frames, Some(map), None);
    }

    fn draw_dmabuf_toplevels_impl(
        &mut self,
        device: &optics_gfx::Device,
        canvas: &optics_gfx::CanvasCommands<'_>,
        frames: &[SurfaceDmabuf],
        map: Option<
            &dyn Fn(
                Option<tessera_desktop::window::WindowId>,
                tessera_primitives::Rect,
            ) -> tessera_primitives::Rect,
        >,
        mapped_style: Option<MappedSurfaceStyle>,
    ) {
        // One upload batch per composite; see `draw_surfaces_ordered_impl`.
        let _uploads = device.uploads_begin();
        for f in frames.iter() {
            self.retire_cached(f.id);
            let key = (f.id, f.buffer_id);
            let reusable = f.buffer_id != 0
                && self.dmabuf_cache.get(&key).is_some_and(|cached| {
                    cached.modifier == f.modifier
                        && cached.width == f.width as u32
                        && cached.height == f.height as u32
                        && cached.color == f.color
                });

            if reusable {
                // Explicit-sync fences describe each new producer commit, not
                // the lifetime of the backing buffer. Attach the new fence to
                // this frame's use of the existing VkImage; gfx waits it on
                // the GPU before the FOREIGN -> graphics ownership acquire.
                let needs_acquire_wait = self.dmabuf_cache.get(&key).is_some_and(|cached| {
                    reusable_acquire_wait_required(cached.generation, f.generation, f.acquire_fence)
                });
                if needs_acquire_wait {
                    let fence = match unsafe { BorrowedFd::borrow_raw(f.acquire_fence) }
                        .try_clone_to_owned()
                    {
                        Ok(fd) => fd,
                        Err(_) => {
                            if self.failed_imports.insert(f.id, ()).is_none() {
                                log::warn!(
                                    "[render] failed to duplicate reusable dma-buf acquire fence fd {}",
                                    f.acquire_fence
                                );
                            }
                            continue;
                        }
                    };
                    let wait = {
                        let cached = self.dmabuf_cache.get(&key).expect("reusable cache entry");
                        canvas.wait_dmabuf_acquire(&cached.image, fence)
                    };
                    if let Err(e) = wait {
                        if self.failed_imports.insert(f.id, ()).is_none() {
                            log::warn!(
                                "[render] reusable dma-buf acquire wait failed ({e}): buffer={} fourcc={:#x} mod={:#x}",
                                f.buffer_id,
                                f.drm_format,
                                f.modifier,
                            );
                        }
                        continue;
                    }
                }
                if let Some(cached) = self.dmabuf_cache.get_mut(&key) {
                    cached.generation = f.generation;
                    cached.last_used_epoch = self.frame_epoch;
                }
                self.failed_imports.remove(&f.id);
            } else {
                self.retire_dmabuf(key);
                if let Some(fmt) = drm_format_to_gfx(f.drm_format) {
                    // gfx consumes the descriptor fd on success. The frame's
                    // fd is borrowed from the server and must remain valid for
                    // later commits, so hand gfx a fresh duplicate. Wrapping
                    // the duplicate in `OwnedFd` right away means every early
                    // `continue` below drops (and closes) it.
                    let mut dup_planes = Vec::with_capacity(f.plane_count());
                    let mut plane_dup_failed = false;
                    for plane in f.all_planes() {
                        match unsafe { BorrowedFd::borrow_raw(plane.fd) }.try_clone_to_owned() {
                            Ok(dup) => dup_planes.push(optics_gfx::DmabufPlane {
                                fd: dup,
                                offset: plane.offset,
                                stride: plane.stride,
                            }),
                            Err(error) => {
                                if self.failed_imports.insert(f.id, ()).is_none() {
                                    log::warn!(
                                        "[render] failed to duplicate dma-buf fd {} for {}x{}: {error}",
                                        plane.fd,
                                        f.width,
                                        f.height,
                                    );
                                }
                                plane_dup_failed = true;
                                break;
                            }
                        }
                    }
                    if plane_dup_failed {
                        continue;
                    }
                    let acquire_fence = if f.acquire_fence >= 0 {
                        match unsafe { BorrowedFd::borrow_raw(f.acquire_fence) }
                            .try_clone_to_owned()
                        {
                            Ok(dup) => Some(dup),
                            Err(error) => {
                                if self.failed_imports.insert(f.id, ()).is_none() {
                                    log::warn!(
                                        "[render] failed to duplicate acquire fence fd {}: {error}",
                                        f.acquire_fence
                                    );
                                }
                                continue;
                            }
                        }
                    } else {
                        None
                    };
                    let img = unsafe {
                        let tag = self.image_color_tag(f.color.as_ref());
                        optics_gfx::Image::import_dmabuf(
                            device,
                            optics_gfx::DmabufImage {
                                width: f.width as u32,
                                height: f.height as u32,
                                format: fmt,
                                modifier: f.modifier,
                                planes: dup_planes,
                                acquire_sync_fd: acquire_fence,
                                ownership: optics_gfx::DmabufOwnership::Borrowed,
                                color_space: tag,
                            },
                        )
                    };
                    match img {
                        Ok(img) => {
                            if !self
                                .dmabuf_cache
                                .keys()
                                .any(|candidate| candidate.0 == f.id)
                            {
                                log::trace!(
                                    "[render] dma-buf imported: {}x{} fourcc={:#x} mod={:#x}",
                                    f.width,
                                    f.height,
                                    f.drm_format,
                                    f.modifier
                                );
                            }
                            // A successful import after a prior failure: clear
                            // the suppression so a transient error is logged
                            // again if it recurs.
                            self.failed_imports.remove(&f.id);
                            self.cache_dmabuf_image(
                                key,
                                CachedImage {
                                    image: img,
                                    generation: f.generation,
                                    modifier: f.modifier,
                                    width: f.width as u32,
                                    height: f.height as u32,
                                    color: f.color.clone(),
                                    last_used_epoch: self.frame_epoch,
                                },
                            );
                        }
                        Err(e) => {
                            // The `OwnedFd` drops close the duplicates; gfx
                            // only consumes them on a successful import.
                            // Suppress repeated identical failures; otherwise a
                            // persistent import problem floods the log every
                            // frame, since `stale` keeps re-triggering the path.
                            // `HashMap::insert` returns None when the key is new.
                            if self.failed_imports.insert(f.id, ()).is_none() {
                                log::warn!(
                                    "[render] dma-buf import failed ({e}): {}x{} fourcc={:#x} mod={:#x} stride={} offset={} fd={}",
                                    f.width,
                                    f.height,
                                    f.drm_format,
                                    f.modifier,
                                    f.stride,
                                    f.offset,
                                    f.fd,
                                );
                            }
                        }
                    }
                } else {
                    self.retire_dmabuf(key);
                }
            }
            if let Some(entry) = self.dmabuf_cache.get(&key) {
                let img = &entry.image;
                let x = f.geometry.position.x as f32;
                let y = f.geometry.position.y as f32;
                // Destination size from viewport + buffer_scale, mirroring
                // the shm path. The dmabuf path does not CPU-stage the
                // buffer transform, so post-transform dims equal the raw
                // buffer dims here.
                let (mut dst_w, mut dst_h) = destination_size(
                    (f.width, f.height),
                    f.geometry.viewport_src,
                    f.geometry.viewport_dst,
                    f.geometry.buffer_scale,
                );
                let surface_logical = (dst_w, dst_h);
                // ADR-0029: an in-flight window transition draws the texture
                // scaled to the interpolated size instead of the
                // buffer-implied size. Mapped mode (overview) ignores it;
                // the map owns placement.
                if map.is_none()
                    && let Some(size) = f.geometry.transition_size
                {
                    dst_w = size.w as f32;
                    dst_h = size.h as f32;
                }
                // ADR-0029 open/close fade (see the shm path).
                let fade_style = if map.is_none() {
                    f.geometry.transition_opacity.map(|opacity| {
                        let alpha = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
                        optics_gfx::ImageStyle {
                            tint: optics_gfx::rgba(255, 255, 255, alpha),
                            blend: optics_gfx::BlendMode::SrcOver,
                        }
                    })
                } else {
                    None
                };
                if let Some(map) = map {
                    let natural = tessera_primitives::Rect::new(
                        x as i32,
                        y as i32,
                        dst_w.max(1.0) as i32,
                        dst_h.max(1.0) as i32,
                    );
                    let mapped = map(f.window, natural);
                    if let Some(style) = mapped_style {
                        let (brightness, alpha) = mapped_surface_modulation(style);
                        let image_style = optics_gfx::ImageStyle {
                            tint: optics_gfx::rgba(brightness, brightness, brightness, alpha),
                            blend: optics_gfx::BlendMode::SrcOver,
                        };
                        let clip = style.rounded_clip;
                        canvas.draw_image_clipped_rrect_with_style(
                            img,
                            mapped.origin.x as f32,
                            mapped.origin.y as f32,
                            mapped.size.w as f32,
                            mapped.size.h as f32,
                            clip.origin.x as f32,
                            clip.origin.y as f32,
                            clip.size.w as f32,
                            clip.size.h as f32,
                            style.corner_radius,
                            &image_style,
                        );
                    } else if drm_fmt::is_format_opaque(f.drm_format)
                        && f.geometry.viewport_src.is_none()
                    {
                        canvas.draw_image_opaque(
                            img,
                            mapped.origin.x as f32,
                            mapped.origin.y as f32,
                            mapped.size.w as f32,
                            mapped.size.h as f32,
                        );
                    } else {
                        canvas.draw_image(
                            img,
                            mapped.origin.x as f32,
                            mapped.origin.y as f32,
                            mapped.size.w as f32,
                            mapped.size.h as f32,
                        );
                    }
                    continue;
                }
                if let Some(style) = &fade_style {
                    // Fading (open/close), mirroring the shm path.
                    canvas.draw_image_with_style(img, x, y, dst_w, dst_h, style);
                    continue;
                }
                match f.geometry.viewport_src {
                    _ if map.is_none() && f.geometry.minimize_warp.is_some() => {
                        // Genie minimize flight, mirroring the shm path.
                        let warp = f.geometry.minimize_warp.expect("checked above");
                        let (su, sv, sw, sh) = match f.geometry.viewport_src {
                            Some(src) => {
                                viewport_uv(src, (f.width, f.height), f.geometry.buffer_scale)
                            }
                            None => (0.0, 0.0, 1.0, 1.0),
                        };
                        for strip in genie_strips(x, y, dst_w, dst_h, warp.target, warp.progress) {
                            canvas.draw_image_sub(
                                img,
                                strip.dst_x,
                                strip.dst_y,
                                strip.dst_w,
                                strip.dst_h,
                                su + sw * strip.src_u,
                                sv + sh * strip.src_v,
                                sw * strip.src_du,
                                sh * strip.src_dv,
                            );
                        }
                    }
                    Some(src) => {
                        let (su, sv, sw, sh) =
                            viewport_uv(src, (f.width, f.height), f.geometry.buffer_scale);
                        if drm_fmt::is_format_opaque(f.drm_format) {
                            // Alpha-free buffer with source-crop: still SRC-replace
                            // and alpha-forced-opaque, so the undefined X bits are
                            // never read as alpha and no framebuffer readback occurs.
                            canvas.draw_image_opaque_sub(img, x, y, dst_w, dst_h, su, sv, sw, sh);
                        } else {
                            let can_split =
                                f.geometry.transform == tessera_primitives::Transform::Normal;
                            let (opaque, blended) = split_opaque_blit(
                                (x, y, dst_w, dst_h),
                                surface_logical,
                                f.opaque_region.as_deref(),
                                can_split,
                            );
                            for b in &opaque {
                                canvas.draw_image_opaque_sub(
                                    img,
                                    b.dst_x,
                                    b.dst_y,
                                    b.dst_w,
                                    b.dst_h,
                                    su + sw * b.src_u,
                                    sv + sh * b.src_v,
                                    sw * b.src_du,
                                    sh * b.src_dv,
                                );
                            }
                            for b in &blended {
                                canvas.draw_image_sub(
                                    img,
                                    b.dst_x,
                                    b.dst_y,
                                    b.dst_w,
                                    b.dst_h,
                                    su + sw * b.src_u,
                                    sv + sh * b.src_v,
                                    sw * b.src_du,
                                    sh * b.src_dv,
                                );
                            }
                        }
                    }
                    None => {
                        if drm_fmt::is_format_opaque(f.drm_format) {
                            // Alpha-free buffer: the whole surface is SRC-replace and
                            // alpha-forced-opaque, so the undefined X bits are never
                            // read as alpha and no framebuffer readback occurs.
                            canvas.draw_image_opaque(img, x, y, dst_w, dst_h);
                        } else {
                            // ARGB buffer: split on the client's opaque_region so the
                            // pixels it declares opaque use SRC-replace (no
                            // destination readback) and only the translucent remainder
                            // pays the source-over merge. Opaque-region mapping is only
                            // well-defined without a buffer transform.
                            let can_split =
                                f.geometry.transform == tessera_primitives::Transform::Normal;
                            let (opaque, blended) = split_opaque_blit(
                                (x, y, dst_w, dst_h),
                                surface_logical,
                                f.opaque_region.as_deref(),
                                can_split,
                            );
                            for b in &opaque {
                                canvas.draw_image_opaque_sub(
                                    img, b.dst_x, b.dst_y, b.dst_w, b.dst_h, b.src_u, b.src_v,
                                    b.src_du, b.src_dv,
                                );
                            }
                            for b in &blended {
                                canvas.draw_image_sub(
                                    img, b.dst_x, b.dst_y, b.dst_w, b.dst_h, b.src_u, b.src_v,
                                    b.src_du, b.src_dv,
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}

impl Default for Renderer {
    fn default() -> Renderer {
        Renderer::new()
    }
}

impl Renderer {
    /// Composite subsurfaces. Subsurfaces are drawn in z-order (caller passes
    /// them already sorted: below-parent first, then above-parent). Their
    /// `geometry.position` is absolute (parent position + subsurface offset),
    /// so the renderer uses it directly. The per-id texture cache is shared
    /// with the toplevel draw path.
    pub fn draw_subsurfaces(
        &mut self,
        device: &optics_gfx::Device,
        canvas: &optics_gfx::CanvasCommands<'_>,
        frames: &[SurfacePixels<'_>],
    ) {
        self.draw_toplevels(device, canvas, frames, (0.0, 0.0));
    }

    /// As [`draw_subsurfaces`](Self::draw_subsurfaces), with the overview's
    /// grid mapping applied to every frame's natural rect (M9).
    pub fn draw_subsurfaces_mapped(
        &mut self,
        device: &optics_gfx::Device,
        canvas: &optics_gfx::CanvasCommands<'_>,
        frames: &[SurfacePixels<'_>],
        map: &dyn Fn(
            Option<tessera_desktop::window::WindowId>,
            tessera_primitives::Rect,
        ) -> tessera_primitives::Rect,
    ) {
        self.draw_toplevels_mapped(device, canvas, frames, map);
    }

    /// Composite dma-buf-backed subsurfaces. Mirrors `draw_subsurfaces` for
    /// the zero-copy import path.
    pub fn draw_dmabuf_subsurfaces(
        &mut self,
        device: &optics_gfx::Device,
        canvas: &optics_gfx::CanvasCommands<'_>,
        frames: &[SurfaceDmabuf],
    ) {
        self.draw_dmabuf_toplevels(device, canvas, frames, (0.0, 0.0));
    }

    /// As [`draw_dmabuf_subsurfaces`](Self::draw_dmabuf_subsurfaces), with
    /// the overview's grid mapping applied (M9).
    pub fn draw_dmabuf_subsurfaces_mapped(
        &mut self,
        device: &optics_gfx::Device,
        canvas: &optics_gfx::CanvasCommands<'_>,
        frames: &[SurfaceDmabuf],
        map: &dyn Fn(
            Option<tessera_desktop::window::WindowId>,
            tessera_primitives::Rect,
        ) -> tessera_primitives::Rect,
    ) {
        self.draw_dmabuf_toplevels_mapped(device, canvas, frames, map);
    }
}

/// Create a gfx device suitable for compositing.
///
/// `headless` skips swapchain/presentation requirements — used for smoke tests
/// and any logic that never presents. A windowed backend passes `false` plus
/// the surface extensions it needs. Frame slots stay at the gfx default (0);
/// hosts that present choose their own count (see `Host::create_device`).
pub fn create_device(
    headless: bool,
    instance_extensions: &[&std::ffi::CStr],
    device_extensions: &[&std::ffi::CStr],
) -> Result<optics_gfx::Device, optics_gfx::Error> {
    optics_gfx::Device::new(headless, instance_extensions, device_extensions, 0)
}

#[cfg(test)]
mod tests;

pub mod presentation;

#[cfg(test)]
mod placement_agreement {
    //! `[INV-ARCH-92]` Placement is the single mapping authority.
    //!
    //! Three sites resolve where a surface lands on the output: the renderer's
    //! blit (`destination_size`, this module), the damage pass
    //! (`SurfacePlacement::resolve`, `presentation::damage`), and the
    //! ownership/occlusion query (`SurfacePresentation::logical_extent`,
    //! `tessera-desktop`). A damage rectangle that disagrees with the drawn
    //! rectangle is a stale pixel or a wasted repaint, and neither shows up in
    //! a test that only inspects one site.
    //!
    //! This test walks a matrix of viewport, scale, transform, and transition
    //! states and asserts the renderer and the damage pass agree exactly.

    use super::*;
    use presentation::SurfacePlacement;
    use tessera_primitives::{Rect, Size, SurfaceGeometry, Transform};

    /// The renderer's destination extent, modelled exactly as the draw path
    /// computes it: `destination_size` for the base extent, then the
    /// transition override applied afterwards (see the `transition_size` arm in
    /// `draw_client_scene`, which rewrites `dst_w`/`dst_h` when a transition is
    /// in flight and no placement map owns the rect).
    fn renderer_extent(geometry: &SurfaceGeometry, width: i32, height: i32) -> (i32, i32) {
        let (tw, th) = transformed_dims(width, height, geometry.transform);
        let (w, h) = destination_size(
            (tw, th),
            geometry.viewport_src,
            geometry.viewport_dst,
            geometry.buffer_scale,
        );
        if let Some(size) = geometry.transition_size {
            return (size.w.max(1), size.h.max(1));
        }
        (w.round() as i32, h.round() as i32)
    }

    fn cases() -> Vec<(&'static str, SurfaceGeometry, i32, i32)> {
        let base = SurfaceGeometry::default();
        vec![
            ("plain", base, 800, 600),
            (
                "buffer scale 2",
                SurfaceGeometry {
                    buffer_scale: 2,
                    ..base
                },
                1600,
                1200,
            ),
            (
                "viewport destination",
                SurfaceGeometry {
                    viewport_dst: Some(Size { w: 512, h: 384 }),
                    ..base
                },
                1024,
                768,
            ),
            (
                "viewport source crop",
                SurfaceGeometry {
                    viewport_src: Some(Rect::new(100, 100, 400, 300)),
                    ..base
                },
                800,
                600,
            ),
            (
                "scale 2 plus destination",
                SurfaceGeometry {
                    buffer_scale: 2,
                    viewport_dst: Some(Size { w: 300, h: 200 }),
                    ..base
                },
                1600,
                1200,
            ),
            (
                "rotate 90",
                SurfaceGeometry {
                    transform: Transform::Rotate90,
                    ..base
                },
                800,
                600,
            ),
            (
                "transition overrides destination",
                SurfaceGeometry {
                    viewport_dst: Some(Size { w: 400, h: 300 }),
                    transition_size: Some(Size { w: 200, h: 150 }),
                    ..base
                },
                400,
                300,
            ),
            (
                "fullscreen HiDPI viewport",
                SurfaceGeometry {
                    buffer_scale: 2,
                    viewport_src: Some(Rect::new(0, 0, 3072, 1920)),
                    viewport_dst: Some(Size { w: 1536, h: 960 }),
                    ..base
                },
                3072,
                1920,
            ),
            (
                // A crop whose origin is non-zero *moves* where the visible
                // content begins. This is the case that a scale-only map gets
                // silently wrong.
                "offset source crop",
                SurfaceGeometry {
                    viewport_src: Some(Rect::new(100, 100, 400, 300)),
                    ..base
                },
                800,
                600,
            ),
            (
                "offset source crop with scaled destination",
                SurfaceGeometry {
                    viewport_src: Some(Rect::new(200, 100, 400, 300)),
                    viewport_dst: Some(Size { w: 200, h: 150 }),
                    ..base
                },
                800,
                600,
            ),
            (
                "offset crop, buffer scale, transition",
                SurfaceGeometry {
                    buffer_scale: 2,
                    viewport_src: Some(Rect::new(50, 50, 300, 200)),
                    transition_size: Some(Size { w: 120, h: 80 }),
                    ..base
                },
                1600,
                1200,
            ),
        ]
    }

    #[test]
    fn test_inv_arch_92_renderer_and_damage_resolve_the_same_extent() {
        for (name, geometry, width, height) in cases() {
            let drawn = renderer_extent(&geometry, width, height);
            let placement = SurfacePlacement::resolve(&geometry, width, height);
            assert_eq!(
                placement.dest_extent, drawn,
                "{name}: damage placement destination {:?} disagrees with the drawn extent {drawn:?}",
                placement.dest_extent
            );
        }
    }

    #[test]
    fn test_inv_arch_92_placement_rect_matches_the_drawn_rect() {
        for (name, geometry, width, height) in cases() {
            let mut geometry = geometry;
            geometry.position = tessera_primitives::Point { x: 37, y: 41 };
            let (w, h) = renderer_extent(&geometry, width, height);
            let placement = SurfacePlacement::resolve(&geometry, width, height);
            assert_eq!(
                placement.rect(),
                Rect::new(37, 41, w, h),
                "{name}: placement rect disagrees with the drawn rect"
            );
        }
    }

    /// The renderer draws the visible content at `geometry.position`, whatever
    /// the viewport crop is. Damage is in surface coordinates, so the surface's
    /// own origin must land at `geometry.position`; a viewport crop belongs to
    /// the surface→buffer conversion and must not shift the output damage.
    #[test]
    fn test_inv_arch_92_damage_at_the_surface_origin_lands_at_the_drawn_origin() {
        for (name, geometry, width, height) in cases() {
            let mut geometry = geometry;
            geometry.position = tessera_primitives::Point { x: 37, y: 41 };
            let placement = SurfacePlacement::resolve(&geometry, width, height);
            let landed = placement
                .place(Rect::new(0, 0, 1, 1))
                .unwrap_or_else(|| panic!("{name}: the surface origin must map onto the output"));
            assert_eq!(
                (landed.origin.x, landed.origin.y),
                (37, 41),
                "{name}: damage at the surface origin landed at {landed:?}, but the renderer \
                 draws the visible content at (37, 41)"
            );
            // The far edge of a full-surface damage is exactly the drawn rect.
            assert_eq!(
                placement.place_damage(&[], true),
                vec![placement.rect()],
                "{name}: whole-surface damage disagrees with the drawn rect"
            );
        }
    }

    #[test]
    fn test_inv_arch_93_full_surface_damage_covers_exactly_the_drawn_rect() {
        // The explicit full verdict must produce exactly the rectangle the
        // renderer draws, never a larger one. An empty non-full list is a
        // no-op and must not reach this path.
        for (name, geometry, width, height) in cases() {
            let placement = SurfacePlacement::resolve(&geometry, width, height);
            let rects = placement.place_damage(&[], true);
            assert_eq!(rects.len(), 1, "{name}: expected one whole-surface rect");
            assert_eq!(
                rects[0],
                placement.rect(),
                "{name}: whole-surface damage does not match the drawn rect"
            );
        }
    }

    #[test]
    fn test_inv_arch_172_hole_punch_clears_underlay_rect_and_composites_above() {
        let Ok(device) = optics_gfx::Device::new(true, &[], &[], 0) else {
            return;
        };
        let surface = optics_gfx::Surface::offscreen(&device, 16, 16).expect("offscreen surface");
        let mut canvas = optics_gfx::Canvas::new(&surface).expect("canvas");
        let mut frame = surface
            .begin_frame_timeout_with_damage(1_000_000_000, &optics_gfx::Damage::Full)
            .expect("begin frame");
        let session = canvas
            .begin_session(
                &mut frame,
                optics_gfx::CanvasPassOptions {
                    clear: Some(optics_gfx::rgba(40, 80, 120, 255)),
                    damage: Vec::new(),
                },
            )
            .expect("begin session");
        // Punch a transparent (0, 0, 0, 0) hole at [4..12, 4..12].
        crate::punch_underlay_hole_rect(&session, Rect::new(4, 4, 8, 8));
        // Composite an opaque red subtitle/control strip across [8..12, 4..12] above the hole.
        session.fill_rect(8.0, 4.0, 4.0, 8.0, optics_gfx::rgba(220, 30, 40, 255));
        session.end().expect("end session");
        frame.submit().expect("submit").present().expect("present");

        let mut rgba = vec![0u8; 16 * 16 * 4];
        surface.read_pixels(&mut rgba).expect("read pixels");
        let px = |x: usize, y: usize| {
            let i = (y * 16 + x) * 4;
            [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
        };
        // Outside hole: original opaque background preserved.
        assert_eq!(px(1, 1)[3], 255, "background outside hole must stay opaque");
        assert!(
            px(1, 1)[2] > px(1, 1)[0],
            "background blue dominates red: {:?}",
            px(1, 1)
        );
        // Inside uncovered hole: completely transparent (0, 0, 0, 0) for KMS underlay show-through.
        assert_eq!(
            px(5, 6),
            [0, 0, 0, 0],
            "uncovered underlay hole must be fully transparent"
        );
        // Above-hole control/subtitle: opaque red composited normally over the hole.
        let ctrl = px(10, 6);
        assert_eq!(ctrl[3], 255, "above-hole control must be opaque: {ctrl:?}");
        assert!(
            ctrl[0] > 200 && ctrl[1] < 50,
            "above-hole control must be red: {ctrl:?}"
        );
    }
}

/// Clear the exact composited rectangle of an underlay subsurface to
/// transparent `(0, 0, 0, 0)` with `BlendMode::Src` so a proven KMS underlay
/// plane shows through while controls, subtitles, and overlapping windows
/// above it composite normally (ADR-0277, `[INV-ARCH-172]`).
pub fn punch_underlay_hole_rect(
    canvas: &optics_gfx::CanvasCommands<'_>,
    rect: tessera_primitives::Rect,
) {
    if rect.size.w <= 0 || rect.size.h <= 0 {
        return;
    }
    let geom = optics_gfx::sys::optics_gfx_geometry {
        kind: optics_gfx::sys::optics_gfx_geom_kind::OPTICS_GFX_GEOM_RECT,
        _pad: [0; 3],
        stroke: optics_gfx::sys::optics_gfx_stroke_style {
            width: 0.0,
            ..Default::default()
        },
        __bindgen_anon_1: optics_gfx::sys::optics_gfx_geometry__bindgen_ty_1 {
            rect: optics_gfx::sys::optics_gfx_geom_rect_data {
                rect: optics_gfx::sys::optics_gfx_rect {
                    x: rect.origin.x as f32,
                    y: rect.origin.y as f32,
                    w: rect.size.w as f32,
                    h: rect.size.h as f32,
                },
            },
        },
    };
    let brush = optics_gfx::sys::optics_gfx_brush {
        kind: optics_gfx::sys::optics_gfx_brush_kind::OPTICS_GFX_BRUSH_SOLID,
        blend: optics_gfx::sys::optics_gfx_blend_mode::OPTICS_GFX_BLEND_SRC,
        opacity: 1.0,
        __bindgen_anon_1: optics_gfx::sys::optics_gfx_brush__bindgen_ty_1 {
            solid: optics_gfx::sys::optics_gfx_brush_solid_data {
                color: optics_gfx::rgba(0, 0, 0, 0),
            },
        },
    };
    let opts = optics_gfx::sys::optics_gfx_canvas_draw_geometry_opts {
        geom: &geom,
        brush: &brush,
    };
    // SAFETY: `canvas.as_raw()` is an active canvas session and `geom`/`brush`
    // are fully initialized stack structs consumed synchronously.
    unsafe { optics_gfx::sys::optics_gfx_canvas_draw_geometry(canvas.as_raw(), &opts) };
}

pub mod capture;
