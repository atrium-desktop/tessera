//! G2 curvature-continuous callout surfaces (rounded squircle body + smooth
//! concave-filleted pointer beak) for macOS-style Dock hover labels and
//! right-click context menus.
//!
//! Renders one unified vector silhouette (fill + continuous hairline border +
//! G2 elevation shadow) through an embedded `optics_gfx::DisplayList` viewport
//! while reporting the exact matching `BackdropBody` (`curvature = 1.0`, beak)
//! to `tessera-design::materials` so Frosted and LiquidGlass backdrops align to
//! the subpixel with zero alpha seam.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use optics_gfx::{Arena, Brush, CornerRadii, DisplayList, Encoder};
use optics_ui::{Color, Frame, Insets, LayoutOpts, Rect, Shadow};
use tessera_design::materials::{
    self, CalloutBeak, CalloutBeakSide, chrome_place, elevation_shadow, report_backdrop_callout,
    surface_layout,
};
use tessera_design::{Design, SurfaceRole};

use crate::component::PopupSide;

/// Continuous curvature blend for G2 superellipse corners (`p = 4` squircle).
pub(crate) const G2_CURVATURE: f32 = 1.0;

/// L4 superellipse diagonal coordinate `2^(-1/4)` (matches `optics_gfx_path_add_rrect`).
const L4_MID: f32 = 0.840_896_4;
/// Edge tangent handle length for Optics's L4 squircle fit (`curvature = 1.0`,
/// `SQUIRCLE_FIT` in `optics/libs/gfx/src/canvas/path.c`, 0.33% max radial error).
const L4_D_EDGE: f32 = 0.193_591_4;
/// Diagonal tangent handle length projected onto `(w - u)` (`0.273_892_5 / sqrt(2)`).
const L4_D_MID_PROJ: f32 = 0.193_671_25;

/// Half-width of the beak's concave-fillet shoulder in units of beak height.
const BEAK_SHOULDER_SCALE: f32 = 1.65;

/// Effective beak protrusion height clamped to the available flat edge span
/// between the two G2 corners so vector path, outer bounds, and GPU backdrop
/// shaders always evaluate the exact same beak height.
#[must_use]
pub(crate) fn effective_beak_height(edge_span: f32, corner_radius: f32, beak_height: f32) -> f32 {
    if beak_height <= 0.0 || edge_span <= 0.0 {
        return 0.0;
    }
    let r = corner_radius.min(edge_span * 0.5).max(0.0);
    let flat_span = (edge_span - 2.0 * r).max(0.0);
    let max_h = flat_span / (2.0 * BEAK_SHOULDER_SCALE);
    beak_height.min(max_h)
}

/// Complete layout geometry of a callout surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct CalloutLayout {
    /// The main content body rectangle (excluding the protruding beak).
    pub(crate) body: Rect,
    /// Visual bounding box containing both `body` and the protruding beak.
    pub(crate) outer: Rect,
    /// Optional beak anchored to the edge facing the owning tile.
    pub(crate) beak: Option<CalloutBeak>,
}

/// Map a popup opening side to the edge of the popup that carries the beak.
#[must_use]
pub(crate) const fn beak_side_for_popup(side: PopupSide) -> CalloutBeakSide {
    match side {
        PopupSide::Above => CalloutBeakSide::Bottom,
        PopupSide::Below => CalloutBeakSide::Top,
        PopupSide::Left => CalloutBeakSide::Right,
        PopupSide::Right => CalloutBeakSide::Left,
    }
}

/// Resolve a callout's `body`, `outer` bounds (body + beak), and corner-clamped
/// beak offset aligned to `owner`'s centre along the facing edge.
#[must_use]
pub(crate) fn layout_callout(
    body: Rect,
    owner: Rect,
    side: PopupSide,
    corner_radius: f32,
    beak_width: f32,
    beak_height: f32,
) -> CalloutLayout {
    let beak_side = beak_side_for_popup(side);
    if beak_height <= 0.0 || body.w <= 0.0 || body.h <= 0.0 {
        return CalloutLayout {
            body,
            outer: body,
            beak: None,
        };
    }

    let r = corner_radius.min(body.w * 0.5).min(body.h * 0.5).max(0.0);
    let (span, desired_offset) = match beak_side {
        CalloutBeakSide::Bottom | CalloutBeakSide::Top => {
            let owner_cx = owner.x + owner.w * 0.5;
            let body_cx = body.x + body.w * 0.5;
            (body.w, owner_cx - body_cx)
        }
        CalloutBeakSide::Left | CalloutBeakSide::Right => {
            let owner_cy = owner.y + owner.h * 0.5;
            let body_cy = body.y + body.h * 0.5;
            (body.h, owner_cy - body_cy)
        }
        CalloutBeakSide::None => (0.0, 0.0),
    };

    let height = effective_beak_height(span, r, beak_height);
    if height <= 0.001 {
        return CalloutLayout {
            body,
            outer: body,
            beak: None,
        };
    }

    let shoulder = height * BEAK_SHOULDER_SCALE;
    let max_offset = (span * 0.5 - r - shoulder).max(0.0);
    let offset = desired_offset.clamp(-max_offset, max_offset);
    let width = if beak_height > 0.001 {
        beak_width * (height / beak_height)
    } else {
        beak_width
    };
    let beak = CalloutBeak {
        side: beak_side,
        offset,
        width,
        height,
    };

    let outer = match beak_side {
        CalloutBeakSide::Bottom => Rect {
            h: body.h + height,
            ..body
        },
        CalloutBeakSide::Top => Rect {
            y: body.y - height,
            h: body.h + height,
            ..body
        },
        CalloutBeakSide::Left => Rect {
            x: body.x - height,
            w: body.w + height,
            ..body
        },
        CalloutBeakSide::Right => Rect {
            w: body.w + height,
            ..body
        },
        CalloutBeakSide::None => body,
    };

    CalloutLayout {
        body,
        outer,
        beak: Some(beak),
    }
}

/// Union of a callout's outer silhouette and its analytic elevation shadow halo.
#[must_use]
pub(crate) fn callout_damage_bounds(
    design: &Design,
    role: SurfaceRole,
    layout: CalloutLayout,
    opacity: f32,
) -> Rect {
    let shadow_bounds = materials::elevation_bounds(design, role, layout.body, opacity);
    let x0 = shadow_bounds.x.min(layout.outer.x);
    let y0 = shadow_bounds.y.min(layout.outer.y);
    let x1 = (shadow_bounds.x + shadow_bounds.w).max(layout.outer.x + layout.outer.w);
    let y1 = (shadow_bounds.y + shadow_bounds.h).max(layout.outer.y + layout.outer.h);
    Rect {
        x: x0,
        y: y0,
        w: (x1 - x0).max(0.0),
        h: (y1 - y0).max(0.0),
    }
}

/// Place a G2 curvature-continuous callout surface (body + optional pointer
/// beak) with unified fill, continuous border, analytic shadow, and matching
/// Frosted / LiquidGlass backdrop registration, then build `content` inside
/// `layout.body`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn place_callout(
    frame: &mut Frame,
    id: &str,
    role: SurfaceRole,
    design: &Design,
    layout: CalloutLayout,
    radius: f32,
    opacity: f32,
    content: impl FnOnce(&mut Frame),
) {
    let style = design.surfaces.for_role(role);
    let opacity = opacity.clamp(0.0, 1.0);
    if opacity <= 0.001 {
        return;
    }
    let scale_alpha = |color: Color| -> Color {
        let a = ((color.a() as f32) * opacity).round().clamp(0.0, 255.0) as u8;
        color.with_alpha(a)
    };
    // `optics_ui_viewport` replays embedded `DisplayList`s without multiplying
    // by `Frame::opacity()`, so scale fill, border, and shadow directly by
    // `opacity` for linear fade-in/out matching the backdrop and label text.
    let fill = scale_alpha(style.body);
    let border = scale_alpha(style.border);
    let shadow = elevation_shadow(design, role, layout.body, opacity);

    // Report exact G2 + beak silhouette to Frosted / LiquidGlass backdrop pass.
    report_backdrop_callout(
        design,
        layout.body,
        radius,
        G2_CURVATURE,
        opacity,
        layout.beak,
    );

    // Compute viewport canvas rectangle covering body + beak + shadow + border stroke.
    let stroke_pad = style.border_width.max(0.0) + 2.0;
    let shadow_reach = if shadow.blur > 0.0 && shadow.color.a() > 0 {
        shadow.blur * 2.0 + shadow.spread.max(0.0) + 2.0
    } else {
        0.0
    };
    let pad_l = (shadow_reach - shadow.offset_x).max(stroke_pad);
    let pad_r = (shadow_reach + shadow.offset_x).max(stroke_pad);
    let pad_t = (shadow_reach - shadow.offset_y).max(stroke_pad);
    let pad_b = (shadow_reach + shadow.offset_y).max(stroke_pad);

    let canvas_x0 = (layout.outer.x - pad_l).floor();
    let canvas_y0 = (layout.outer.y - pad_t).floor();
    let canvas_x1 = (layout.outer.x + layout.outer.w + pad_r).ceil();
    let canvas_y1 = (layout.outer.y + layout.outer.h + pad_b).ceil();
    let canvas_rect = Rect {
        x: canvas_x0,
        y: canvas_y0,
        w: (canvas_x1 - canvas_x0).max(1.0),
        h: (canvas_y1 - canvas_y0).max(1.0),
    };

    let local_body = Rect {
        x: layout.body.x - canvas_rect.x,
        y: layout.body.y - canvas_rect.y,
        w: layout.body.w,
        h: layout.body.h,
    };

    if let Some((list, revision)) = build_callout_display_list(
        local_body,
        radius,
        layout.beak,
        fill,
        border,
        style.border_width,
        shadow,
    ) {
        let surface_id = format!("{id}-callout-surface");
        let viewport_id = format!("{id}-callout-vp");
        frame.place(
            &surface_id,
            &chrome_place(
                canvas_rect,
                LayoutOpts {
                    bg: Color::TRANSPARENT,
                    border: Color::TRANSPARENT,
                    border_width: 0.0,
                    padding: Insets::ZERO,
                    ..surface_layout()
                },
            ),
            |frame| {
                frame
                    .viewport(&viewport_id, Some(&list), revision)
                    .size(canvas_rect.w, canvas_rect.h)
                    .show();
            },
        );
    }

    // Content sits cleanly inside `layout.body` above the painted callout surface.
    frame.place(
        id,
        &chrome_place(
            layout.body,
            LayoutOpts {
                bg: Color::TRANSPARENT,
                border: Color::TRANSPARENT,
                border_width: 0.0,
                padding: Insets::ZERO,
                ..surface_layout()
            },
        ),
        content,
    );
}

struct RawPath<'arena> {
    raw: *mut optics_gfx::sys::optics_gfx_path,
    _arena: std::marker::PhantomData<&'arena Arena>,
}

impl<'arena> RawPath<'arena> {
    fn new(arena: &'arena Arena) -> Option<Self> {
        let mut raw = std::ptr::null_mut();
        // SAFETY: `arena` outlives `Self`, and `raw` is a valid out-pointer.
        let rc = unsafe { optics_gfx::sys::optics_gfx_path_create(&mut raw, arena.as_raw()) };
        if rc != optics_gfx::sys::optics_gfx_result::OPTICS_GFX_OK || raw.is_null() {
            return None;
        }
        Some(Self {
            raw,
            _arena: std::marker::PhantomData,
        })
    }

    fn move_to(&self, x: f32, y: f32) {
        // SAFETY: `self.raw` is live for `'arena`.
        unsafe { optics_gfx::sys::optics_gfx_path_move_to(self.raw, x, y) };
    }

    fn line_to(&self, x: f32, y: f32) {
        // SAFETY: `self.raw` is live for `'arena`.
        unsafe { optics_gfx::sys::optics_gfx_path_line_to(self.raw, x, y) };
    }

    fn cubic_to(&self, c1x: f32, c1y: f32, c2x: f32, c2y: f32, x: f32, y: f32) {
        // SAFETY: `self.raw` is live for `'arena`.
        unsafe {
            optics_gfx::sys::optics_gfx_path_cubic_to(self.raw, c1x, c1y, c2x, c2y, x, y);
        }
    }

    fn close(&self) {
        // SAFETY: `self.raw` is live for `'arena`.
        unsafe { optics_gfx::sys::optics_gfx_path_close(self.raw) };
    }
}

fn build_callout_display_list(
    body: Rect,
    radius: f32,
    beak: Option<CalloutBeak>,
    fill: Color,
    border: Color,
    border_width: f32,
    shadow: Shadow,
) -> Option<(DisplayList, u64)> {
    let arena = Arena::with_capacity(4096).ok()?;
    let path = RawPath::new(&arena)?;
    trace_g2_callout_path(&path, body, radius, beak);

    let mut encoder = Encoder::new().ok()?;
    if shadow.blur > 0.0 && shadow.color.a() > 0 {
        encoder.draw_rrect_shadow(
            body.x,
            body.y,
            body.w,
            body.h,
            CornerRadii::uniform(radius),
            G2_CURVATURE,
            shadow.offset_x,
            shadow.offset_y,
            shadow.blur,
            shadow.spread,
            shadow.color.raw(),
        );
    }
    if fill.a() > 0 {
        encode_path_geometry(&mut encoder, &path, fill.raw(), 0.0);
    }
    if border_width > 0.0 && border.a() > 0 {
        encode_path_geometry(&mut encoder, &path, border.raw(), border_width);
    }

    let list = encoder.finish().ok()?;
    let revision = hash_callout_key(body, radius, beak, fill, border, border_width, shadow);
    Some((list, revision))
}

fn encode_path_geometry(encoder: &mut Encoder, path: &RawPath<'_>, color: u32, stroke_width: f32) {
    let geom = optics_gfx::sys::optics_gfx_geometry {
        kind: optics_gfx::sys::optics_gfx_geom_kind::OPTICS_GFX_GEOM_PATH,
        _pad: [0; 3],
        stroke: optics_gfx::sys::optics_gfx_stroke_style {
            width: stroke_width,
            ..Default::default()
        },
        __bindgen_anon_1: optics_gfx::sys::optics_gfx_geometry__bindgen_ty_1 {
            path: optics_gfx::sys::optics_gfx_geom_path_data {
                path: path.raw,
                fill_rule: optics_gfx::sys::optics_gfx_fill_rule::OPTICS_GFX_FILL_NON_ZERO,
            },
        },
    };
    let brush = Brush::solid(color);
    let opts = optics_gfx::sys::optics_gfx_encoder_draw_geometry_opts {
        geom: &geom,
        brush: brush.as_raw(),
        slot: 0,
        use_slot: false,
    };
    // SAFETY: `encoder`, `geom` (and its `path`), and `brush` are live for this call.
    // `optics_gfx_encoder_draw_geometry` deep-copies the path vertices into the display list.
    unsafe { optics_gfx::sys::optics_gfx_encoder_draw_geometry(encoder.as_raw(), &opts) };
}

/// Trace a closed clockwise G2-continuous callout path: L4 superellipse corners
/// + smooth concave-filleted rounded beak on `beak.side`.
fn trace_g2_callout_path(
    path: &RawPath<'_>,
    body: Rect,
    requested_radius: f32,
    beak: Option<CalloutBeak>,
) {
    let x0 = body.x;
    let y0 = body.y;
    let x1 = body.x + body.w;
    let y1 = body.y + body.h;
    let cx = body.x + body.w * 0.5;
    let cy = body.y + body.h * 0.5;
    let r = requested_radius
        .min(body.w * 0.5)
        .min(body.h * 0.5)
        .max(0.0);

    let active_beak = beak.filter(|b| b.side != CalloutBeakSide::None && b.height > 0.001);

    // Start at top edge after the top-left corner.
    path.move_to(x0 + r, y0);

    // ---- Top edge (left → right) ----
    if let Some(b) = active_beak.filter(|b| b.side == CalloutBeakSide::Top) {
        trace_beak(
            path,
            (cx + b.offset, y0),
            (1.0, 0.0),
            (0.0, -1.0),
            b.height,
            body.w - 2.0 * r,
        );
    }
    path.line_to(x1 - r, y0);
    // Top-Right G2 corner
    trace_g2_corner(path, (x1 - r, y0), (x1, y0 + r), (x1, y0));

    // ---- Right edge (top → bottom) ----
    if let Some(b) = active_beak.filter(|b| b.side == CalloutBeakSide::Right) {
        trace_beak(
            path,
            (x1, cy + b.offset),
            (0.0, 1.0),
            (1.0, 0.0),
            b.height,
            body.h - 2.0 * r,
        );
    }
    path.line_to(x1, y1 - r);
    // Bottom-Right G2 corner
    trace_g2_corner(path, (x1, y1 - r), (x1 - r, y1), (x1, y1));

    // ---- Bottom edge (right → left) ----
    if let Some(b) = active_beak.filter(|b| b.side == CalloutBeakSide::Bottom) {
        trace_beak(
            path,
            (cx + b.offset, y1),
            (-1.0, 0.0),
            (0.0, 1.0),
            b.height,
            body.w - 2.0 * r,
        );
    }
    path.line_to(x0 + r, y1);
    // Bottom-Left G2 corner
    trace_g2_corner(path, (x0 + r, y1), (x0, y1 - r), (x0, y1));

    // ---- Left edge (bottom → top) ----
    if let Some(b) = active_beak.filter(|b| b.side == CalloutBeakSide::Left) {
        trace_beak(
            path,
            (x0, cy + b.offset),
            (0.0, -1.0),
            (-1.0, 0.0),
            b.height,
            body.h - 2.0 * r,
        );
    }
    path.line_to(x0, y0 + r);
    // Top-Left G2 corner
    trace_g2_corner(path, (x0, y0 + r), (x0 + r, y0), (x0, y0));

    path.close();
}

/// Emit two symmetric cubic Béziers approximating the L4 G2 superellipse corner
/// from `start` to `end` around corner `vertex`, with exact `κ = 0` curvature at
/// both straight-edge joins.
fn trace_g2_corner(path: &RawPath<'_>, start: (f32, f32), end: (f32, f32), vertex: (f32, f32)) {
    let ox = start.0 + end.0 - vertex.0;
    let oy = start.1 + end.1 - vertex.1;
    let ux = start.0 - ox;
    let uy = start.1 - oy;
    let wx = end.0 - ox;
    let wy = end.1 - oy;
    if ux * ux + uy * uy <= 1e-6 || wx * wx + wy * wy <= 1e-6 {
        return;
    }

    let p1 = (ox + ux + L4_D_EDGE * wx, oy + uy + L4_D_EDGE * wy);
    let mid = (ox + L4_MID * (ux + wx), oy + L4_MID * (uy + wy));
    let p2 = (
        mid.0 - L4_D_MID_PROJ * (wx - ux),
        mid.1 - L4_D_MID_PROJ * (wy - uy),
    );
    let q1 = (
        mid.0 + L4_D_MID_PROJ * (wx - ux),
        mid.1 + L4_D_MID_PROJ * (wy - uy),
    );
    let q2 = (ox + L4_D_EDGE * ux + wx, oy + L4_D_EDGE * uy + wy);

    path.cubic_to(p1.0, p1.1, p2.0, p2.1, mid.0, mid.1);
    path.cubic_to(q1.0, q1.1, q2.0, q2.1, end.0, end.1);
}

/// Trace a G2 concave-filleted, rounded-tip pointer beak along an edge.
/// Matches the rotated-diamond + cubic smooth-union SDF in `frosted.comp.slang`
/// and `liquid_glass.comp.slang` to within ~0.12 px.
fn trace_beak(
    path: &RawPath<'_>,
    center: (f32, f32),
    along: (f32, f32),
    outward: (f32, f32),
    height: f32,
    flat_span: f32,
) {
    let max_h = (flat_span / (2.0 * BEAK_SHOULDER_SCALE)).max(0.0);
    let h = height.min(max_h);
    if h <= 0.001 {
        return;
    }
    let pt = |u: f32, v: f32| {
        (
            center.0 + along.0 * u + outward.0 * v,
            center.1 + along.1 * u + outward.1 * v,
        )
    };

    let a0 = pt(-BEAK_SHOULDER_SCALE * h, 0.0);
    let c1 = pt(-1.10 * h, 0.0);
    let c2 = pt(-0.75 * h, 0.353_55 * h);
    let b0 = pt(-0.35 * h, 0.753_55 * h);
    let t1 = pt(-0.021_4 * h, 1.082_15 * h);
    let t2 = pt(0.021_4 * h, 1.082_15 * h);
    let b1 = pt(0.35 * h, 0.753_55 * h);
    let c3 = pt(0.75 * h, 0.353_55 * h);
    let c4 = pt(1.10 * h, 0.0);
    let a1 = pt(BEAK_SHOULDER_SCALE * h, 0.0);

    path.line_to(a0.0, a0.1);
    path.cubic_to(c1.0, c1.1, c2.0, c2.1, b0.0, b0.1);
    path.cubic_to(t1.0, t1.1, t2.0, t2.1, b1.0, b1.1);
    path.cubic_to(c3.0, c3.1, c4.0, c4.1, a1.0, a1.1);
}

fn hash_callout_key(
    body: Rect,
    radius: f32,
    beak: Option<CalloutBeak>,
    fill: Color,
    border: Color,
    border_width: f32,
    shadow: Shadow,
) -> u64 {
    let mut h = DefaultHasher::new();
    for v in [body.x, body.y, body.w, body.h, radius, border_width] {
        v.to_bits().hash(&mut h);
    }
    fill.raw().hash(&mut h);
    border.raw().hash(&mut h);
    shadow.color.raw().hash(&mut h);
    for v in [shadow.offset_x, shadow.offset_y, shadow.blur, shadow.spread] {
        v.to_bits().hash(&mut h);
    }
    if let Some(b) = beak {
        (b.side as u8).hash(&mut h);
        for v in [b.offset, b.width, b.height] {
            v.to_bits().hash(&mut h);
        }
    } else {
        0u8.hash(&mut h);
    }
    // Never return 0 so optics-ui treats a newly constructed viewport as dirty.
    h.finish().max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beak_tracks_owner_centre_when_body_clamps_to_screen_edge() {
        let body = Rect {
            x: 8.0,
            y: 400.0,
            w: 228.0,
            h: 200.0,
        };
        let owner = Rect {
            x: 24.0,
            y: 612.0,
            w: 56.0,
            h: 56.0,
        };
        let layout = layout_callout(body, owner, PopupSide::Above, 11.0, 22.0, 8.0);
        let beak = layout.beak.expect("callout should carry a bottom beak");
        assert_eq!(beak.side, CalloutBeakSide::Bottom);
        // Owner centre is at x=52; body centre is at x=122 -> desired offset = -70.
        assert!((beak.offset - (-70.0)).abs() < 0.01);
        assert_eq!(layout.outer.h, body.h + 8.0);
        assert_eq!(layout.outer.y, body.y);
    }

    #[test]
    fn beak_offset_clamps_clear_of_g2_corners_on_all_four_edges() {
        let body = Rect {
            x: 100.0,
            y: 100.0,
            w: 80.0,
            h: 28.0,
        };
        let far_owner = Rect {
            x: 0.0,
            y: 0.0,
            w: 10.0,
            h: 10.0,
        };
        for side in [
            PopupSide::Above,
            PopupSide::Below,
            PopupSide::Left,
            PopupSide::Right,
        ] {
            let layout = layout_callout(body, far_owner, side, 8.0, 18.0, 6.5);
            let beak = layout.beak.expect("beak present");
            let span = match beak.side {
                CalloutBeakSide::Bottom | CalloutBeakSide::Top => body.w,
                CalloutBeakSide::Left | CalloutBeakSide::Right => body.h,
                CalloutBeakSide::None => 0.0,
            };
            let eff_h = effective_beak_height(span, 8.0, 6.5);
            assert!(
                (beak.height - eff_h).abs() < 1e-4,
                "{side:?}: beak.height {} must match effective_beak_height {eff_h}",
                beak.height
            );
            let max_off = (span * 0.5 - 8.0 - eff_h * BEAK_SHOULDER_SCALE).max(0.0);
            assert!(
                beak.offset.abs() <= max_off + 1e-4,
                "{side:?}: offset {} exceeded max {max_off}",
                beak.offset
            );
            // Outer extent must equal body + effective beak height (never unclamped height).
            match beak.side {
                CalloutBeakSide::Bottom | CalloutBeakSide::Top => {
                    assert!((layout.outer.h - (body.h + eff_h)).abs() < 1e-4);
                }
                CalloutBeakSide::Left | CalloutBeakSide::Right => {
                    assert!((layout.outer.w - (body.w + eff_h)).abs() < 1e-4);
                }
                CalloutBeakSide::None => {}
            }
        }
    }

    #[test]
    fn callout_display_list_builds_for_all_beak_sides() {
        let body = Rect {
            x: 20.0,
            y: 20.0,
            w: 120.0,
            h: 28.0,
        };
        for side in [
            CalloutBeakSide::Bottom,
            CalloutBeakSide::Top,
            CalloutBeakSide::Left,
            CalloutBeakSide::Right,
        ] {
            let beak = CalloutBeak {
                side,
                offset: 0.0,
                width: 18.0,
                height: 6.5,
            };
            let (dl, rev) = build_callout_display_list(
                body,
                8.0,
                Some(beak),
                Color::rgba(30, 34, 42, 240),
                Color::rgba(255, 255, 255, 40),
                1.0,
                Shadow::new(0.0, 4.0, 12.0, 0.0, Color::rgba(0, 0, 0, 100)),
            )
            .expect("callout display list should compile");
            assert!(dl.command_count() >= 3);
            assert!(rev != 0);
        }
    }
}
