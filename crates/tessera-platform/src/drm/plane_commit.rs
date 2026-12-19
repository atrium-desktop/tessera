use super::*;

/// Place one cursor sprite on an output when their rectangles intersect. The
/// input position is the global physical-pixel hotspot and destination
/// coordinates are CRTC-local. Cursor planes conventionally require the full
/// source rectangle (Smithay/Niri follow the same rule); negative or
/// edge-crossing destination coordinates let KMS clip it. Returning a
/// placement for every intersected CRTC lets a cursor straddle outputs.
pub(super) fn cursor_plane_rect(
    position: (i32, i32),
    hotspot: (u32, u32),
    image_size: (u32, u32),
    output_origin: (u32, u32),
    output_size: (u32, u32),
) -> Option<CursorPlaneRect> {
    let left = i64::from(position.0) - i64::from(hotspot.0);
    let top = i64::from(position.1) - i64::from(hotspot.1);
    let right = left + i64::from(image_size.0);
    let bottom = top + i64::from(image_size.1);
    let output_left = i64::from(output_origin.0);
    let output_top = i64::from(output_origin.1);
    let output_right = output_left + i64::from(output_size.0);
    let output_bottom = output_top + i64::from(output_size.1);
    if right <= output_left || bottom <= output_top || left >= output_right || top >= output_bottom
    {
        return None;
    }
    Some(CursorPlaneRect {
        src: (0, 0, image_size.0, image_size.1),
        dst: (
            (left - output_left) as i32,
            (top - output_top) as i32,
            image_size.0,
            image_size.1,
        ),
    })
}

/// Pure KMS action for one output's cursor plane, separated from
/// `AtomicModeReq` so mirror/disabled-cursor cleanup is testable without a
/// DRM card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CursorPlaneCommit {
    Skip,
    Disable(plane::Handle),
    Program {
        plane: plane::Handle,
        framebuffer: control::framebuffer::Handle,
        crtc: crtc::Handle,
        rect: CursorPlaneRect,
    },
}

/// Map one upright cursor pixel `(x, y)` inside `size` into the framebuffer
/// orientation of `transform`, agreeing with
/// [`tessera_primitives::Transform::map_surface_point_to_buffer`] (ADR-0273).
pub(crate) fn transform_cursor_pixel(
    (x, y): (u32, u32),
    (w, h): (u32, u32),
    transform: tessera_primitives::Transform,
) -> (u32, u32) {
    use tessera_primitives::Transform;
    match transform {
        Transform::Normal => (x, y),
        Transform::Rotate90 => (y, w - 1 - x),
        Transform::Rotate180 => (w - 1 - x, h - 1 - y),
        Transform::Rotate270 => (h - 1 - y, x),
        Transform::FlipHorizontal => (w - 1 - x, y),
        Transform::FlipRotate90 => (y, x),
        Transform::FlipRotate180 => (x, h - 1 - y),
        Transform::FlipRotate270 => (h - 1 - y, w - 1 - x),
    }
}

/// Oriented BGRA8 cursor sprite ready for KMS upload (ADR-0273).
pub(crate) struct RotatedCursorSprite<'a> {
    pub(crate) pixels: std::borrow::Cow<'a, [u8]>,
    pub(crate) size: (u32, u32),
    pub(crate) hotspot: (u32, u32),
}

/// Rotate/flip a tightly packed BGRA8 cursor sprite and its hotspot into an
/// output's framebuffer orientation (ADR-0273). Zero-copy for `Normal`.
pub(crate) fn rotate_cursor_sprite<'a>(
    pixels: &'a [u8],
    size: (u32, u32),
    hotspot: (u32, u32),
    transform: tessera_primitives::Transform,
) -> RotatedCursorSprite<'a> {
    if transform == tessera_primitives::Transform::Normal {
        return RotatedCursorSprite {
            pixels: std::borrow::Cow::Borrowed(pixels),
            size,
            hotspot,
        };
    }
    let (w, h) = size;
    let (rw, rh) = if transform.swap_axes() {
        (h, w)
    } else {
        (w, h)
    };
    let mut rotated = vec![0u8; pixels.len()];
    for sy in 0..h {
        for sx in 0..w {
            let (bx, by) = transform_cursor_pixel((sx, sy), size, transform);
            let src = ((sy * w + sx) as usize) * 4;
            let dst = ((by * rw + bx) as usize) * 4;
            for offset in 0..4 {
                if let (Some(value), Some(slot)) =
                    (pixels.get(src + offset), rotated.get_mut(dst + offset))
                {
                    *slot = *value;
                }
            }
        }
    }
    let rotated_hotspot = transform_cursor_pixel(hotspot, size, transform);
    RotatedCursorSprite {
        pixels: std::borrow::Cow::Owned(rotated),
        size: (rw, rh),
        hotspot: rotated_hotspot,
    }
}

pub(super) fn plan_cursor_plane_commit(
    output_name: &str,
    cursor: Option<CursorPlane>,
    disabled_cursor: Option<CursorPlane>,
    crtc: crtc::Handle,
    output_origin: (u32, u32),
    output_size: (u32, u32),
    state: Option<&CursorState>,
    buffers: &[CursorBuffer],
) -> CursorPlaneCommit {
    if let Some(cursor) = cursor {
        let placement = state.and_then(|state| {
            if !state.per_output.is_empty() {
                let entry = state
                    .per_output
                    .iter()
                    .find(|entry| entry.connector == output_name)?;
                let buffer = buffers.get(entry.buffer)?;
                let rect = cursor_plane_rect(
                    entry.position,
                    entry.hotspot,
                    buffer.dumb.size(),
                    (0, 0),
                    output_size,
                )?;
                return Some((buffer.framebuffer, rect));
            }
            let buffer = buffers.get(state.buffer)?;
            let rect = cursor_plane_rect(
                state.position,
                state.hotspot,
                buffer.dumb.size(),
                output_origin,
                output_size,
            )?;
            Some((buffer.framebuffer, rect))
        });
        match placement {
            Some((framebuffer, rect)) => CursorPlaneCommit::Program {
                plane: cursor.handle,
                framebuffer,
                crtc,
                rect,
            },
            None => CursorPlaneCommit::Disable(cursor.handle),
        }
    } else if let Some(cursor) = disabled_cursor {
        CursorPlaneCommit::Disable(cursor.handle)
    } else {
        CursorPlaneCommit::Skip
    }
}

pub(super) fn add_cursor_plane_to_commit(
    request: &mut atomic::AtomicModeReq,
    output: &Output,
    state: Option<&CursorState>,
    buffers: &[CursorBuffer],
) {
    let (width, height) = output.mode.size();
    let action = plan_cursor_plane_commit(
        &output.name,
        output.planes.cursor,
        output.planes.disabled_cursor,
        output.crtc,
        (output.x, output.y),
        (u32::from(width), u32::from(height)),
        state,
        buffers,
    );
    match action {
        CursorPlaneCommit::Skip => {}
        CursorPlaneCommit::Disable(handle) => {
            let Some(cursor) = output
                .planes
                .cursor
                .or(output.planes.disabled_cursor)
                .filter(|plane| plane.handle == handle)
            else {
                return;
            };
            request.add_property(
                cursor.handle,
                cursor.props.plane_fb_id,
                property::Value::Framebuffer(None),
            );
            request.add_property(
                cursor.handle,
                cursor.props.plane_crtc_id,
                property::Value::CRTC(None),
            );
        }
        CursorPlaneCommit::Program {
            plane: handle,
            framebuffer,
            crtc,
            rect,
        } => {
            let Some(cursor) = output.planes.cursor.filter(|plane| plane.handle == handle) else {
                return;
            };
            request.add_property(
                cursor.handle,
                cursor.props.plane_fb_id,
                property::Value::Framebuffer(Some(framebuffer)),
            );
            request.add_property(
                cursor.handle,
                cursor.props.plane_crtc_id,
                property::Value::CRTC(Some(crtc)),
            );
            request.add_property(
                cursor.handle,
                cursor.props.plane_src_x,
                property::Value::UnsignedRange(u64::from(rect.src.0) << 16),
            );
            request.add_property(
                cursor.handle,
                cursor.props.plane_src_y,
                property::Value::UnsignedRange(u64::from(rect.src.1) << 16),
            );
            request.add_property(
                cursor.handle,
                cursor.props.plane_src_w,
                property::Value::UnsignedRange(u64::from(rect.src.2) << 16),
            );
            request.add_property(
                cursor.handle,
                cursor.props.plane_src_h,
                property::Value::UnsignedRange(u64::from(rect.src.3) << 16),
            );
            request.add_property(
                cursor.handle,
                cursor.props.plane_crtc_x,
                property::Value::SignedRange(i64::from(rect.dst.0)),
            );
            request.add_property(
                cursor.handle,
                cursor.props.plane_crtc_y,
                property::Value::SignedRange(i64::from(rect.dst.1)),
            );
            request.add_property(
                cursor.handle,
                cursor.props.plane_crtc_w,
                property::Value::UnsignedRange(u64::from(rect.dst.2)),
            );
            request.add_property(
                cursor.handle,
                cursor.props.plane_crtc_h,
                property::Value::UnsignedRange(u64::from(rect.dst.3)),
            );
        }
    }
}

/// Pure KMS values for one overlay plane, before they are written into an
/// `AtomicModeReq`. Keeping this value separately testable catches property
/// mistakes without a DRM card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct AuxPlaneRequest {
    pub(super) framebuffer: control::framebuffer::Handle,
    pub(super) crtc: crtc::Handle,
    /// `SRC_X/Y/W/H` in 16.16 fixed point: the raw buffer rectangle sampled.
    pub(super) src: (u64, u64, u64, u64),
    /// `CRTC_X/Y/W/H` in output pixels. It may differ in size from `src`; the
    /// plane scales and `TEST_ONLY` proves it can (ADR-0270).
    pub(super) dst: (i64, i64, u64, u64),
    pub(super) alpha: Option<u64>,
    pub(super) zpos: Option<u64>,
    pub(super) in_fence_fd: Option<i32>,
    /// Optional raw `(COLOR_ENCODING, COLOR_RANGE)` enum values for YUV buffers.
    pub(super) yuv_color: Option<(u64, u64)>,
}

pub(super) fn overlay_plane_request_supported(
    plane: &AuxPlaneCapabilities,
    source: tessera_primitives::ScanoutSource,
    target: tessera_primitives::Rect,
    zpos: Option<u32>,
    acquire_fence: Option<&OwnedFd>,
) -> bool {
    let props = &plane.props;
    !(zpos.is_some() && props.zpos.is_none())
        && !(acquire_fence.is_some() && props.in_fence_fd.is_none())
        && source.w > 0
        && source.h > 0
        && target.size.w > 0
        && target.size.h > 0
}

pub(super) fn overlay_plane_request(
    plane: &AuxPlaneCapabilities,
    framebuffer: control::framebuffer::Handle,
    crtc: crtc::Handle,
    source: tessera_primitives::ScanoutSource,
    target: tessera_primitives::Rect,
    zpos: Option<u32>,
    acquire_fence: Option<&OwnedFd>,
    yuv_color: Option<(u64, u64)>,
) -> AuxPlaneRequest {
    let props = &plane.props;
    debug_assert!(
        overlay_plane_request_supported(plane, source, target, zpos, acquire_fence),
        "overlay plane request must be validated before commit construction"
    );
    AuxPlaneRequest {
        framebuffer,
        crtc,
        src: (source.x, source.y, source.w, source.h),
        dst: (
            i64::from(target.origin.x),
            i64::from(target.origin.y),
            target.size.w as u64,
            target.size.h as u64,
        ),
        // The candidate is proven fully opaque; 0xffff is the KMS opaque
        // endpoint and does not depend on the plane's pixel-blend default.
        alpha: props.alpha.map(|_| 0xffff),
        zpos: props.zpos.and(zpos).map(u64::from),
        in_fence_fd: props.in_fence_fd.and(acquire_fence.map(AsRawFd::as_raw_fd)),
        yuv_color,
    }
}

/// Program one overlay plane in a complete-set request.
///
/// The caller has already selected a plane that supports the candidate's
/// format/modifier, zpos, and (for YUV) color encoding/range. This helper only
/// expresses the KMS properties; it does not allocate, import, or present anything.
pub(super) fn add_overlay_plane_to_commit(
    request: &mut atomic::AtomicModeReq,
    output: &Output,
    plane: &AuxPlaneCapabilities,
    framebuffer: control::framebuffer::Handle,
    acquire_fence: Option<&OwnedFd>,
    source: tessera_primitives::ScanoutSource,
    target: tessera_primitives::Rect,
    zpos: Option<u32>,
    yuv_color: Option<(u64, u64)>,
) {
    let values = overlay_plane_request(
        plane,
        framebuffer,
        output.crtc,
        source,
        target,
        zpos,
        acquire_fence,
        yuv_color,
    );
    let props = &plane.props;
    request.add_property(
        plane.handle,
        props.fb_id,
        property::Value::Framebuffer(Some(values.framebuffer)),
    );
    request.add_property(
        plane.handle,
        props.crtc_id,
        property::Value::CRTC(Some(values.crtc)),
    );
    request.add_property(
        plane.handle,
        props.src_x,
        property::Value::UnsignedRange(values.src.0),
    );
    request.add_property(
        plane.handle,
        props.src_y,
        property::Value::UnsignedRange(values.src.1),
    );
    request.add_property(
        plane.handle,
        props.src_w,
        property::Value::UnsignedRange(values.src.2),
    );
    request.add_property(
        plane.handle,
        props.src_h,
        property::Value::UnsignedRange(values.src.3),
    );
    request.add_property(
        plane.handle,
        props.crtc_x,
        property::Value::SignedRange(values.dst.0),
    );
    request.add_property(
        plane.handle,
        props.crtc_y,
        property::Value::SignedRange(values.dst.1),
    );
    request.add_property(
        plane.handle,
        props.crtc_w,
        property::Value::UnsignedRange(values.dst.2),
    );
    request.add_property(
        plane.handle,
        props.crtc_h,
        property::Value::UnsignedRange(values.dst.3),
    );
    if let (Some(alpha), Some(alpha_prop)) = (values.alpha, props.alpha) {
        request.add_property(
            plane.handle,
            alpha_prop,
            property::Value::UnsignedRange(alpha),
        );
    }
    if let (Some(zpos), Some(zpos_prop)) = (values.zpos, props.zpos) {
        request.add_property(
            plane.handle,
            zpos_prop,
            property::Value::UnsignedRange(zpos),
        );
    }
    if let (Some(fd), Some(in_fence)) = (values.in_fence_fd, props.in_fence_fd) {
        request.add_property(
            plane.handle,
            in_fence,
            property::Value::SignedRange(i64::from(fd)),
        );
    }
    if let (Some(yuv_color), Some(yuv)) = (values.yuv_color, plane.yuv_color.as_ref()) {
        yuv.add_to_commit(request, plane.handle, yuv_color);
    }
    if let Some(damage_clips) = props.fb_damage_clips {
        // The probe gives no damage information; the kernel treats a NULL
        // blob as full damage, which is the safe conservatism for validation.
        request.add_property(plane.handle, damage_clips, property::Value::Blob(0));
    }
}
