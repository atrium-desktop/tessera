/// Intersect a logical capture request with a virtual output without relying
/// on overflowing `i32` endpoint arithmetic.
pub fn clamp_logical_region(
    rect: tessera_primitives::Rect,
    width: u32,
    height: u32,
) -> Option<tessera_primitives::Rect> {
    if rect.size.w <= 0 || rect.size.h <= 0 {
        return None;
    }
    let right = i64::from(rect.origin.x) + i64::from(rect.size.w);
    let bottom = i64::from(rect.origin.y) + i64::from(rect.size.h);
    let x0 = i64::from(rect.origin.x).clamp(0, i64::from(width));
    let y0 = i64::from(rect.origin.y).clamp(0, i64::from(height));
    let x1 = right.clamp(x0, i64::from(width));
    let y1 = bottom.clamp(y0, i64::from(height));
    (x1 > x0 && y1 > y0).then(|| {
        tessera_primitives::Rect::new(x0 as i32, y0 as i32, (x1 - x0) as i32, (y1 - y0) as i32)
    })
}

/// Convert a compositor-logical crop rectangle to physical output pixels.
///
/// Scaling both endpoints avoids accumulating a rounding error in the width
/// or height at fractional scales. The result is clamped to the readback
/// surface so regions partially outside the focused output remain safe.
pub fn logical_rect_to_physical(
    rect: tessera_primitives::Rect,
    scale: f32,
    width: u32,
    height: u32,
) -> tessera_primitives::Rect {
    let scale = if scale.is_finite() && scale > 0.0 {
        f64::from(scale)
    } else {
        1.0
    };
    let right = i64::from(rect.origin.x) + i64::from(rect.size.w.max(0));
    let bottom = i64::from(rect.origin.y) + i64::from(rect.size.h.max(0));
    let scaled = |value: i64| (value as f64 * scale).round() as i64;
    let x0 = scaled(i64::from(rect.origin.x)).clamp(0, i64::from(width));
    let y0 = scaled(i64::from(rect.origin.y)).clamp(0, i64::from(height));
    let x1 = scaled(right).clamp(x0, i64::from(width));
    let y1 = scaled(bottom).clamp(y0, i64::from(height));
    tessera_primitives::Rect::new(x0 as i32, y0 as i32, (x1 - x0) as i32, (y1 - y0) as i32)
}

/// Return whether `rect` has strictly positive width and height.
pub(crate) fn rect_is_positive(rect: tessera_primitives::Rect) -> bool {
    rect.size.w > 0 && rect.size.h > 0
}

/// Return whether a positive `rect` lies completely inside `output`.
pub(crate) fn rect_within(
    rect: tessera_primitives::Rect,
    output: tessera_primitives::Rect,
) -> bool {
    rect_is_positive(rect)
        && i64::from(rect.origin.x) >= i64::from(output.origin.x)
        && i64::from(rect.origin.y) >= i64::from(output.origin.y)
        && i64::from(rect.origin.x) + i64::from(rect.size.w)
            <= i64::from(output.origin.x) + i64::from(output.size.w)
        && i64::from(rect.origin.y) + i64::from(rect.size.h)
            <= i64::from(output.origin.y) + i64::from(output.size.h)
}

/// Extract a sub-rectangle from a full RGBA8 buffer, validating bounds and
/// source byte length so malformed crops return an explicit error instead of
/// panicking or wrapping.
pub(crate) fn try_crop_rgba(
    src: &[u8],
    src_width: u32,
    src_height: u32,
    rect: tessera_primitives::Rect,
) -> Result<Vec<u8>, String> {
    if rect.size.w <= 0 || rect.size.h <= 0 {
        return Err(format!(
            "crop dimensions {}x{} must be positive",
            rect.size.w, rect.size.h
        ));
    }
    if rect.origin.x < 0 || rect.origin.y < 0 {
        return Err(format!(
            "crop origin ({}, {}) must be non-negative",
            rect.origin.x, rect.origin.y
        ));
    }
    let src_width_usize = usize::try_from(src_width)
        .map_err(|_| format!("source width {src_width} overflows address space"))?;
    let src_height_usize = usize::try_from(src_height)
        .map_err(|_| format!("source height {src_height} overflows address space"))?;
    let expected_src = src_width_usize
        .checked_mul(src_height_usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| {
            format!("source dimensions {src_width}x{src_height} overflow address space")
        })?;
    if src.len() < expected_src {
        return Err(format!(
            "source buffer truncated: got {} bytes, expected at least {expected_src}",
            src.len()
        ));
    }
    let x =
        usize::try_from(rect.origin.x).map_err(|_| "crop x overflows address space".to_string())?;
    let y =
        usize::try_from(rect.origin.y).map_err(|_| "crop y overflows address space".to_string())?;
    let width = usize::try_from(rect.size.w)
        .map_err(|_| "crop width overflows address space".to_string())?;
    let height = usize::try_from(rect.size.h)
        .map_err(|_| "crop height overflows address space".to_string())?;
    if x.checked_add(width).is_none_or(|end| end > src_width_usize) {
        return Err(format!(
            "crop x range {x}..+{width} exceeds source width {src_width}"
        ));
    }
    let y_end = y
        .checked_add(height)
        .filter(|&end| end <= src_height_usize)
        .ok_or_else(|| format!("crop y range {y}..+{height} exceeds source height {src_height}"))?;
    let row_bytes = width
        .checked_mul(4)
        .ok_or_else(|| "crop row byte count overflows address space".to_string())?;
    let total_bytes = row_bytes
        .checked_mul(height)
        .ok_or_else(|| "crop byte count overflows address space".to_string())?;
    let mut out = Vec::with_capacity(total_bytes);
    for row in y..y_end {
        let start = (row * src_width_usize + x) * 4;
        let end = start + row_bytes;
        let slice = src
            .get(start..end)
            .ok_or_else(|| format!("crop slice {start}..{end} out of bounds"))?;
        out.extend_from_slice(slice);
    }
    Ok(out)
}

/// Extract a sub-rectangle from a full RGBA8 buffer. Returns an empty buffer
/// if the crop is negative, empty, or out of bounds for `src`.
pub fn crop_rgba(
    src: &[u8],
    src_width: u32,
    src_height: u32,
    rect: tessera_primitives::Rect,
) -> Vec<u8> {
    try_crop_rgba(src, src_width, src_height, rect).unwrap_or_default()
}
