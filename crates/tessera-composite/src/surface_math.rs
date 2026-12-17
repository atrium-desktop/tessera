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

/// Independent CPU reference for pixel comparisons with GPU buffer transforms.
#[cfg(test)]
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
            if let (Some(dst_px), Some(src_px)) = (
                dst.get_mut(dst_off..dst_off + BPP),
                src.get(src_off..src_off + BPP),
            ) {
                for (d, &s) in dst_px.iter_mut().zip(src_px) {
                    *d = s;
                }
            }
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

/// Independent extent calculation for placement agreement tests.
#[cfg(test)]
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

/// Use the same bounded proof for opaque draws and damage subtraction.
/// A region may extend past i32::MAX. Clip locally before translation and
/// never combine separate islands into a rectangle spanning a transparent gap.
pub(crate) fn largest_opaque_rect(
    extent: (i32, i32),
    declared: Option<&[tessera_primitives::Rect]>,
) -> Option<tessera_primitives::Rect> {
    const MAX_REGION_RECTS: usize = 64;
    declared?
        .iter()
        .take(MAX_REGION_RECTS)
        .filter_map(|r| {
            let x = r.origin.x.max(0);
            let y = r.origin.y.max(0);
            let right = r.origin.x.saturating_add(r.size.w).min(extent.0);
            let bottom = r.origin.y.saturating_add(r.size.h).min(extent.1);
            (right > x && bottom > y)
                .then(|| tessera_primitives::Rect::new(x, y, right - x, bottom - y))
        })
        .max_by_key(|r| i64::from(r.size.w) * i64::from(r.size.h))
}

/// Replace the proven opaque piece and blend the rest exactly once. Even a
/// fragmented region needs at most five draws. UVs here are upright and
/// relative to the cropped surface, before the final texture transform.
pub(crate) fn split_opaque_blit(
    dst: (f32, f32, f32, f32),
    extent: (i32, i32),
    opaque_region: Option<&[tessera_primitives::Rect]>,
) -> (Option<BlitRect>, Vec<BlitRect>) {
    let (dx, dy, dw, dh) = dst;
    let (sw, sh) = (extent.0.max(1) as f32, extent.1.max(1) as f32);
    let whole = tessera_primitives::Rect::new(0, 0, extent.0, extent.1);
    let opaque = largest_opaque_rect(extent, opaque_region);
    let remainder = match opaque {
        Some(r) if r == whole => Vec::new(),
        Some(r) => whole.subtract(r),
        None => vec![whole],
    };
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
    let opaque = opaque.map(map_piece);
    let blended = remainder.into_iter().map(map_piece).collect();
    (opaque, blended)
}
