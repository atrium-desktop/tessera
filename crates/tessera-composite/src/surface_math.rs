use super::*;

pub(crate) fn drm_format_to_gfx(drm: u32) -> Option<optics_gfx::Format> {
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
pub(crate) fn gfx_color_space(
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

pub(crate) fn prefer_native_modifiers(modifiers: &mut [u64]) {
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
pub(crate) const ADVERTISED_FOURCCS: [u32; 8] = drm_fmt::ADVERTISED_FOURCCS;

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
pub(crate) fn transform_pixels<'a>(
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
pub(crate) fn transformed_dims(width: i32, height: i32, transform: Transform) -> (i32, i32) {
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
pub(crate) fn destination_size(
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
pub(crate) enum ShmUploadPlan {
    None,
    Full,
    Region(tessera_primitives::Rect),
}

pub(crate) fn plan_shm_upload(frame: &SurfacePixels<'_>) -> ShmUploadPlan {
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

pub(crate) fn viewport_uv(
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
pub(crate) const GENIE_STRIPS: usize = 24;

/// A sub-rectangle of the destination blit in framebuffer pixels, paired with
/// the matching normalised source-UV box so a single texture can be sampled
/// into an arbitrary destination rectangle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BlitRect {
    pub(crate) dst_x: f32,
    pub(crate) dst_y: f32,
    pub(crate) dst_w: f32,
    pub(crate) dst_h: f32,
    pub(crate) src_u: f32,
    pub(crate) src_v: f32,
    pub(crate) src_du: f32,
    pub(crate) src_dv: f32,
}

/// Horizontal-slice blits for the genie minimize warp (ADR-0029
/// `TransitionEffect::Minimize`, genie style). The destination rect is cut
/// into horizontal strips and each strip is pinched horizontally toward the
/// dock icon's centre by `progress * strip_v`, so the lower edge funnels
/// into the icon first while the top edge follows. The window's overall rect
/// still interpolates toward the icon; `progress` only shapes the funnel.
/// Source UVs span the full texture; callers with a `wp_viewport` crop remap
/// them into the cropped region.
pub(crate) fn genie_strips(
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
pub(crate) fn split_opaque_blit(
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
