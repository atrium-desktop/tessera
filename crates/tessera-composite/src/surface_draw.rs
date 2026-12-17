//! One placement and sampling path for SHM uploads and imported DMA-BUFs.
//! Both texture caches store raw buffer pixels. The draw maps them into the
//! upright coordinates used for placement, opacity and damage.
use super::*;
use optics_gfx::{CanvasCommands, ImageDrawOpts};
use tessera_primitives::{Rect, SurfaceGeometry};

type BoxF = (f32, f32, f32, f32);

pub(super) struct Texture<'a> {
    pub image: &'a optics_gfx::Image,
    pub geometry: &'a SurfaceGeometry,
    pub buffer: (i32, i32),
    pub format_opaque: bool,
    pub opaque_region: Option<&'a [Rect]>,
    pub window: Option<tessera_desktop::window::WindowId>,
}

fn rect_f(r: Rect) -> BoxF {
    (
        r.origin.x as f32,
        r.origin.y as f32,
        r.size.w as f32,
        r.size.h as f32,
    )
}

impl Texture<'_> {
    pub fn draw(
        &self,
        canvas: &CanvasCommands<'_>,
        map: Option<&WindowMap<'_>>,
        style: Option<MappedSurfaceStyle>,
    ) {
        let g = self.geometry;
        let (w, h) = self.buffer;
        let placement = presentation::SurfacePlacement::resolve(g, w, h);
        let src = g
            .viewport_src
            .map(|crop| viewport_uv(crop, transformed_dims(w, h, g.transform), g.buffer_scale));
        let mut opts = ImageDrawOpts {
            src,
            ..Default::default()
        };
        if let Some(map) = map {
            let (w, h) = placement.surface_extent;
            let dst = map(
                self.window,
                Rect::new(placement.origin.x, placement.origin.y, w, h),
            );
            if let Some(style) = style {
                let (brightness, alpha) = mapped_surface_modulation(style);
                let clip = style.rounded_clip;
                let Some(visible) = dst.intersect(clip) else {
                    return;
                };
                opts.tint = optics_gfx::rgba(brightness, brightness, brightness, alpha);
                // An Optics image clip is also the path filled by the image.
                // Interior surfaces need only their quad. At a rounded edge,
                // scissor the path to this surface to prevent edge extension.
                let inset = style.corner_radius.ceil() as i32;
                let inside = |p: i32, size: i32, start: i32, length: i32| {
                    p >= start + inset && p + size <= start + length - inset
                };
                if visible != dst
                    || !(inside(dst.origin.x, dst.size.w, clip.origin.x, clip.size.w)
                        || inside(dst.origin.y, dst.size.h, clip.origin.y, clip.size.h))
                {
                    opts.clip = Some(rect_f(clip));
                    opts.clip_radii = optics_gfx::CornerRadii::uniform(style.corner_radius);
                    if visible != clip {
                        let (x, y, w, h) = rect_f(visible);
                        canvas.save();
                        canvas.clip_rect(x, y, w, h);
                        self.blit(canvas, rect_f(dst), opts);
                        canvas.restore();
                        return;
                    }
                    // For opaque unmodulated previews, split the rounded cell
                    // into an unblended `BLEND_SRC` interior band (no RGBA16F
                    // background read, no per-pixel SDF) plus thin top/bottom
                    // strips covering only the rounded corners.
                    if self.format_opaque
                        && alpha == 255
                        && brightness == 255
                        && dst == clip
                        && inset > 0
                        && clip.size.h > 2 * inset + 32
                        && self.geometry.transform == Transform::Normal
                    {
                        let (u, v, du, dv) = src.unwrap_or((0.0, 0.0, 1.0, 1.0));
                        let total_h = clip.size.h as f32;
                        let mid_h = clip.size.h - 2 * inset;
                        let mid_opts = ImageDrawOpts {
                            src: Some((
                                u,
                                v + dv * (inset as f32 / total_h),
                                du,
                                dv * (mid_h as f32 / total_h),
                            )),
                            opaque_only: true,
                            ..Default::default()
                        };
                        canvas.draw_image_with(
                            self.image,
                            (
                                clip.origin.x as f32,
                                (clip.origin.y + inset) as f32,
                                clip.size.w as f32,
                                mid_h as f32,
                            ),
                            &mid_opts,
                        );
                        let full_dst = rect_f(dst);
                        canvas.save();
                        canvas.clip_rect(
                            clip.origin.x as f32,
                            clip.origin.y as f32,
                            clip.size.w as f32,
                            inset as f32,
                        );
                        canvas.draw_image_with(self.image, full_dst, &opts);
                        canvas.restore();
                        canvas.save();
                        canvas.clip_rect(
                            clip.origin.x as f32,
                            (clip.origin.y + clip.size.h - inset) as f32,
                            clip.size.w as f32,
                            inset as f32,
                        );
                        canvas.draw_image_with(self.image, full_dst, &opts);
                        canvas.restore();
                        return;
                    }
                }
            } else {
                opts.opaque_only = self.format_opaque;
            }
            self.blit(canvas, rect_f(dst), opts);
            return;
        }
        let dst = rect_f(placement.rect());
        if g.transition_opacity.is_some() || g.output_clip.is_some() {
            opts.opacity = g.transition_opacity.unwrap_or(1.0).clamp(0.0, 1.0);
            opts.clip = g.output_clip.map(rect_f);
            self.blit(canvas, dst, opts);
            return;
        }
        // Only opaque, unmodulated content can replace the destination.
        if g.minimize_warp.is_none()
            && (self.format_opaque || self.opaque_region.unwrap_or_default().is_empty())
        {
            opts.opaque_only = self.format_opaque;
            self.blit(canvas, dst, opts);
            return;
        }

        let (u, v, du, dv) = src.unwrap_or((0.0, 0.0, 1.0, 1.0));
        let draw_piece = |b: BlitRect, opaque_only| {
            self.blit(
                canvas,
                (b.dst_x, b.dst_y, b.dst_w, b.dst_h),
                ImageDrawOpts {
                    src: Some((
                        u + du * b.src_u,
                        v + dv * b.src_v,
                        du * b.src_du,
                        dv * b.src_dv,
                    )),
                    opaque_only,
                    ..Default::default()
                },
            );
        };
        if let Some(warp) = g.minimize_warp {
            for strip in genie_strips(dst.0, dst.1, dst.2, dst.3, warp.target, warp.progress) {
                draw_piece(strip, false);
            }
            return;
        }
        let (opaque, blended) =
            split_opaque_blit(dst, placement.surface_extent, self.opaque_region);
        if let Some(b) = opaque {
            draw_piece(b, true);
        }
        for b in blended {
            draw_piece(b, false);
        }
    }

    fn blit(&self, canvas: &CanvasCommands<'_>, dst: BoxF, mut opts: ImageDrawOpts<'_>) {
        let t = self.geometry.transform;
        if t == Transform::Normal {
            canvas.draw_image_with(self.image, dst, &opts);
            return;
        }
        let (x, y, w, h) = dst;
        let (raw_w, raw_h) = if t.swap_axes() { (h, w) } else { (w, h) };
        // Unit-square orientation has an orthogonal linear part. Its inverse
        // is its transpose. Keep translation in the destination's own units.
        let [a, b, c, d, _, _] = t.surface_to_buffer_matrix((1, 1)).map(|n| n as f32);
        let (ox, oy) = t.map_buffer_point_to_surface((0., 0.), (1, 1));
        let tx = x + ox as f32 * w;
        let ty = y + oy as f32 * h;
        // Viewport UVs and the independent preview/output clip must follow
        // the same inverse mapping as the texture, including reflections.
        if let Some((u, v, du, dv)) = opts.src {
            let (u0, v0) = t.map_surface_point_to_buffer((u as f64, v as f64), (1, 1));
            let (u1, v1) =
                t.map_surface_point_to_buffer(((u + du) as f64, (v + dv) as f64), (1, 1));
            opts.src = Some((
                u0.min(u1) as f32,
                v0.min(v1) as f32,
                (u1 - u0).abs() as f32,
                (v1 - v0).abs() as f32,
            ));
        }
        if let Some((cx, cy, cw, ch)) = opts.clip {
            let x0 = a * (cx - tx) + c * (cy - ty);
            let y0 = b * (cx - tx) + d * (cy - ty);
            let dx = a * cw + c * ch;
            let dy = b * cw + d * ch;
            opts.clip = Some((x0 + dx.min(0.), y0 + dy.min(0.), dx.abs(), dy.abs()));
        }
        canvas.save();
        // SAFETY: the active canvas owns the transform stack. This draw
        // borrows it until the matching restore below.
        unsafe {
            optics_gfx::sys::optics_gfx_canvas_transform(
                canvas.as_raw(),
                optics_gfx::sys::optics_gfx_mat3x2 {
                    m: [a, c, b, d, tx, ty],
                },
            );
        }
        canvas.draw_image_with(self.image, (0., 0., raw_w, raw_h), &opts);
        canvas.restore();
    }
}
