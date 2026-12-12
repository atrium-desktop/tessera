use super::*;

/// The size an output's scene is drawn at: its target mode, or the upright
/// extent for a transformed output (ADR-0273).
pub(super) fn drawing_size(
    output: &tessera_desktop::output::OutputInfo,
    mode: (u32, u32),
) -> (u32, u32) {
    if output.geometry.transform == tessera_primitives::Transform::Normal {
        mode
    } else {
        let (w, h) = output.geometry.upright_size();
        (w.max(1) as u32, h.max(1) as u32)
    }
}

/// A prepared baseline exists only for one unrotated output at the origin.
/// Keep the normal path borrowed and transform the physical delta once.
pub(super) fn scanout_damage<'a>(
    drawing: &'a FrameDamage,
    transform: tessera_primitives::Transform,
    mode: (u32, u32),
    scale: f32,
    startup: Option<&[tessera_primitives::Rect]>,
) -> std::borrow::Cow<'a, FrameDamage> {
    use std::borrow::Cow;
    if transform != tessera_primitives::Transform::Normal {
        Cow::Owned(rotate_frame_damage(drawing, transform, mode))
    } else if let Some(rects) = startup {
        Cow::Owned(tessera_composite::presentation::logical_rects_to_frame(
            rects.to_vec(),
            scale,
            mode,
        ))
    } else {
        Cow::Borrowed(drawing)
    }
}

/// Map upright drawing-space damage into the scanout target (ADR-0273).
pub(super) fn rotate_frame_damage(
    damage: &FrameDamage,
    transform: tessera_primitives::Transform,
    mode: (u32, u32),
) -> FrameDamage {
    match damage {
        FrameDamage::Area(rects) => FrameDamage::Area(
            rects
                .iter()
                .map(|rect| {
                    transform.map_surface_rect_to_buffer(*rect, (mode.0 as i32, mode.1 as i32))
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

/// Make subsequent drawing map upright coordinates into the framebuffer of a
/// `mode`-sized target under `transform` (ADR-0273).
pub(super) fn apply_output_transform(
    canvas: &optics_gfx::CanvasCommands<'_>,
    transform: tessera_primitives::Transform,
    mode: (u32, u32),
) {
    let m = transform.surface_to_buffer_matrix((mode.0 as i32, mode.1 as i32));
    // SAFETY: `canvas` is an active pass; the matrix is finite by construction.
    unsafe {
        optics_gfx::sys::optics_gfx_canvas_transform(
            canvas.as_raw(),
            optics_gfx::sys::optics_gfx_mat3x2 {
                m: m.map(|value| value as f32),
            },
        );
    }
}

/// Clip union-physical damage to one target and translate it into target-local
/// `FrameDamage`. `None` means this target has no changed pixels.
pub(super) fn target_damage_frame(
    damage: &FrameDamage,
    source: tessera_primitives::Rect,
    mode: (u32, u32),
) -> Option<FrameDamage> {
    if matches!(damage, FrameDamage::Full) {
        return Some(FrameDamage::Full);
    }
    let damage_rects = damage.area_rects()?;
    let mut local_rects = Vec::new();
    for rect in damage_rects {
        let Some(clipped) = rect.intersect(source) else {
            continue;
        };
        let x = clipped.origin.x - source.origin.x;
        let y = clipped.origin.y - source.origin.y;
        let width = clipped.size.w.min(mode.0 as i32 - x);
        let height = clipped.size.h.min(mode.1 as i32 - y);
        if x >= 0 && y >= 0 && width > 0 && height > 0 {
            local_rects.push(tessera_primitives::Rect::new(x, y, width, height));
        }
    }
    (!local_rects.is_empty()).then_some(FrameDamage::Area(local_rects))
}

/// Project source-target pixel damage into mirror-target physical pixels using
/// the mirror's fitted content rectangle, expanded by `MIRROR_DAMAGE_MARGIN_PX`
/// to cover bilinear filter taps (ADR-0250, `[INV-ARCH-160]`).
pub(super) fn project_source_damage_to_mirror(
    source_damage: &FrameDamage,
    source_mode: (u32, u32),
    dst: (f32, f32, f32, f32),
    mirror_mode: (u32, u32),
) -> FrameDamage {
    match source_damage {
        FrameDamage::Full => FrameDamage::Full,
        FrameDamage::None => FrameDamage::None,
        FrameDamage::Area(rects) => {
            let (dst_x, dst_y, dst_w, dst_h) = dst;
            let sx = dst_w / source_mode.0.max(1) as f32;
            let sy = dst_h / source_mode.1.max(1) as f32;
            let max_w = mirror_mode.0 as i32;
            let max_h = mirror_mode.1 as i32;
            let mut projected = Vec::with_capacity(rects.len());
            for rect in rects {
                let x0 = ((dst_x + rect.origin.x as f32 * sx).floor() as i32
                    - MIRROR_DAMAGE_MARGIN_PX)
                    .clamp(0, max_w);
                let y0 = ((dst_y + rect.origin.y as f32 * sy).floor() as i32
                    - MIRROR_DAMAGE_MARGIN_PX)
                    .clamp(0, max_h);
                let x1 = ((dst_x + (rect.origin.x + rect.size.w) as f32 * sx).ceil() as i32
                    + MIRROR_DAMAGE_MARGIN_PX)
                    .clamp(0, max_w);
                let y1 = ((dst_y + (rect.origin.y + rect.size.h) as f32 * sy).ceil() as i32
                    + MIRROR_DAMAGE_MARGIN_PX)
                    .clamp(0, max_h);
                if x1 > x0 && y1 > y0 {
                    projected.push(tessera_primitives::Rect::new(x0, y0, x1 - x0, y1 - y0));
                }
            }
            if projected.is_empty() {
                FrameDamage::None
            } else {
                FrameDamage::from_rects(projected)
            }
        }
    }
}

/// Integer bounding box for a cursor sprite drawn on a mirror target, padded
/// by `MIRROR_DAMAGE_MARGIN_PX` and clamped to `mirror_mode`.
pub(super) fn mirror_cursor_bounds(
    draw_x: f32,
    draw_y: f32,
    draw_w: f32,
    draw_h: f32,
    mirror_mode: (u32, u32),
) -> Option<tessera_primitives::Rect> {
    if draw_w <= 0.0 || draw_h <= 0.0 {
        return None;
    }
    let max_w = mirror_mode.0 as i32;
    let max_h = mirror_mode.1 as i32;
    let x0 = (draw_x.floor() as i32 - MIRROR_DAMAGE_MARGIN_PX).clamp(0, max_w);
    let y0 = (draw_y.floor() as i32 - MIRROR_DAMAGE_MARGIN_PX).clamp(0, max_h);
    let x1 = ((draw_x + draw_w).ceil() as i32 + MIRROR_DAMAGE_MARGIN_PX).clamp(0, max_w);
    let y1 = ((draw_y + draw_h).ceil() as i32 + MIRROR_DAMAGE_MARGIN_PX).clamp(0, max_h);
    (x1 > x0 && y1 > y0).then(|| tessera_primitives::Rect::new(x0, y0, x1 - x0, y1 - y0))
}

/// Compute the mirror-local `FrameDamage` for one mirror target frame.
#[allow(clippy::too_many_arguments)]
pub(super) fn compute_mirror_damage(
    needs_present: bool,
    source_damage: Option<&FrameDamage>,
    source_mode: (u32, u32),
    dst: (f32, f32, f32, f32),
    mirror_mode: (u32, u32),
    draws_mirror_cursor: bool,
    mirror_cursor_dirty: bool,
    previous_cursor_rect: Option<tessera_primitives::Rect>,
    new_cursor_rect: Option<tessera_primitives::Rect>,
) -> FrameDamage {
    if needs_present {
        return FrameDamage::Full;
    }
    let mut damage = source_damage.map_or(FrameDamage::None, |src| {
        project_source_damage_to_mirror(src, source_mode, dst, mirror_mode)
    });
    if draws_mirror_cursor && (mirror_cursor_dirty || previous_cursor_rect != new_cursor_rect) {
        let mut cursor_rects = Vec::with_capacity(2);
        if let Some(prev) = previous_cursor_rect {
            cursor_rects.push(prev);
        }
        if let Some(next) = new_cursor_rect {
            cursor_rects.push(next);
        }
        if !cursor_rects.is_empty() {
            damage = union_frame_damage(damage, FrameDamage::from_rects(cursor_rects));
        }
    }
    damage
}

pub(super) fn target_namespace(connector: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in connector.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

pub(super) fn last_hotspot(
    cache: &mut cursor::CursorCache,
    device: &optics_gfx::Device,
    shape: u32,
    scale: f32,
) -> (u32, u32) {
    cache
        .get(device, shape, scale)
        .map_or((0, 0), |cursor| (cursor.xhot as u32, cursor.yhot as u32))
}

pub(super) fn last_sprite(
    cache: &mut cursor::CursorCache,
    device: &optics_gfx::Device,
    shape: u32,
    scale: f32,
) -> (u32, u32) {
    cache
        .get(device, shape, scale)
        .map_or((0, 0), |cursor| (cursor.width as u32, cursor.height as u32))
}
