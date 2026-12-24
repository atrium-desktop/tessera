/// An integer point in compositor (logical) coordinate space.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

/// An integer size in logical pixels.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Size {
    pub w: i32,
    pub h: i32,
}

/// An axis-aligned rectangle in logical coordinate space.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rect {
    pub origin: Point,
    pub size: Size,
}

impl Rect {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect {
            origin: Point { x, y },
            size: Size { w, h },
        }
    }

    // A client can request maximal damage starting at a nonzero offset.
    // Preserve the exclusive edge until clipping, even beyond i32::MAX.
    fn right_edge(&self) -> i64 {
        i64::from(self.origin.x) + i64::from(self.size.w)
    }

    fn bottom_edge(&self) -> i64 {
        i64::from(self.origin.y) + i64::from(self.size.h)
    }

    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.origin.x
            && p.y >= self.origin.y
            && i64::from(p.x) < self.right_edge()
            && i64::from(p.y) < self.bottom_edge()
    }

    /// A degenerate (zero-area) rectangle covers no pixels.
    pub fn is_empty(&self) -> bool {
        self.size.w <= 0 || self.size.h <= 0
    }

    /// The largest rectangle shared with `other`, or `None` if they do not
    /// overlap. Used by occlusion culling to intersect coverage regions.
    pub fn intersect(&self, other: Rect) -> Option<Rect> {
        let x0 = self.origin.x.max(other.origin.x);
        let y0 = self.origin.y.max(other.origin.y);
        let w = self.right_edge().min(other.right_edge()) - i64::from(x0);
        let h = self.bottom_edge().min(other.bottom_edge()) - i64::from(y0);
        // A nonempty intersection is no wider or taller than either input.
        (w > 0 && h > 0).then(|| Rect::new(x0, y0, w as i32, h as i32))
    }

    /// The smallest rectangle covering both this rectangle and `other`. An
    /// empty operand contributes nothing; two empty rectangles union to an
    /// empty rectangle. Damage accumulation uses this to combine per-source
    /// dirty regions into a partial-repaint footprint.
    pub fn union(&self, other: Rect) -> Rect {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return *self;
        }
        let x0 = self.origin.x.min(other.origin.x);
        let y0 = self.origin.y.min(other.origin.y);
        let x1 = (self.origin.x + self.size.w).max(other.origin.x + other.size.w);
        let y1 = (self.origin.y + self.size.h).max(other.origin.y + other.size.h);
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    }

    /// Remove `hole` from this rectangle, returning the (up to four) disjoint
    /// rectangles that remain. An empty result means `hole` fully covered this
    /// rectangle. This is the geometric core of occlusion culling: subtracting
    /// every occluder's coverage from a target window leaves a non-empty set
    /// exactly when some part of the target is still visible.
    pub fn subtract(&self, hole: Rect) -> Vec<Rect> {
        let mut out = Vec::new();
        self.subtract_into(hole, &mut out);
        out
    }

    /// Append the disjoint remainder to reusable scratch storage.
    pub fn subtract_into(&self, hole: Rect, out: &mut Vec<Rect>) {
        if self.is_empty() || hole.is_empty() {
            out.push(*self);
            return;
        }
        let Some(clip) = self.intersect(hole) else {
            out.push(*self);
            return;
        };
        let Self {
            origin: Point { x: sx, y: sy },
            size: Size { w: sw, h: sh },
        } = *self;
        let left = clip.origin.x - sx;
        let top = clip.origin.y - sy;
        let right = (clip.origin.x + clip.size.w) - (sx + sw);
        let bottom = (clip.origin.y + clip.size.h) - (sy + sh);
        if left > 0 {
            out.push(Rect::new(sx, sy, left, sh));
        }
        if right < 0 {
            let x = clip.origin.x + clip.size.w;
            out.push(Rect::new(x, sy, -right, sh));
        }
        if top > 0 {
            out.push(Rect::new(clip.origin.x, sy, clip.size.w, top));
        }
        if bottom < 0 {
            let y = clip.origin.y + clip.size.h;
            out.push(Rect::new(clip.origin.x, y, clip.size.w, -bottom));
        }
    }

    /// Whether `self` is entirely covered by the union of `occluders`. A
    /// conservative, exact test built on [`Rect::subtract`]: subtracting every
    /// occluder and exhausting all fragments means no pixel of `self` remains
    /// uncovered. Occluders may overlap; the subtraction handles that.
    pub fn fully_covered_by(self, occluders: &[Rect]) -> bool {
        if self.is_empty() {
            return true;
        }
        // Most windows have an exposed top-left pixel. A single uncovered
        // point disproves coverage without constructing a region.
        if !occluders
            .iter()
            .any(|r| !r.is_empty() && r.contains(self.origin))
        {
            return false;
        }
        let mut fragments = vec![self];
        let mut next = Vec::new();
        for &occluder in occluders {
            if occluder.is_empty() || self.intersect(occluder).is_none() {
                continue;
            }
            for fragment in fragments.drain(..) {
                fragment.subtract_into(occluder, &mut next);
            }
            if next.is_empty() {
                return true;
            }
            std::mem::swap(&mut fragments, &mut next);
        }
        false
    }
}

/// Buffer transform, mirroring `wl_surface.set_buffer_transform`. The eight
/// 90-degree rotations + reflections cover everything the Wayland core
/// protocol defines. Compositing must apply this to the buffer's UVs (or
/// pre-transform into a staging texture) before drawing.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u32)]
pub enum Transform {
    /// Identity. The buffer's first row is its top row, first column its left.
    #[default]
    Normal,
    /// Rotated 90 degrees counter-clockwise.
    Rotate90,
    /// Rotated 180 degrees.
    Rotate180,
    /// Rotated 270 degrees counter-clockwise.
    Rotate270,
    /// Mirrored along the vertical axis, no rotation.
    FlipHorizontal,
    /// Mirrored then rotated 90 degrees counter-clockwise.
    FlipRotate90,
    /// Mirrored then rotated 180 degrees.
    FlipRotate180,
    /// Mirrored then rotated 270 degrees counter-clockwise.
    FlipRotate270,
}

impl Transform {
    /// Apply this transform to a (width, height) pair, swapping axes for the
    /// odd rotations. Used by the renderer to compute destination dimensions
    /// that match a transformed source buffer.
    pub fn swap_axes(self) -> bool {
        matches!(
            self,
            Transform::Rotate90
                | Transform::Rotate270
                | Transform::FlipRotate90
                | Transform::FlipRotate270
        )
    }

    /// Map a damage rectangle from **buffer pixel coordinates** to
    /// **surface-local buffer pixel coordinates** (i.e. the coordinate space the
    /// surface occupies *after* this transform but *before* division by
    /// `buffer_scale`). All eight Wayland transforms are pure 90°-multiple
    /// rotations and/or axis flips, so an axis-aligned buffer rectangle maps to
    /// another axis-aligned rectangle; the result is the tight bounding box of
    /// the four transformed corners, rounded outward so no edge pixel is lost.
    ///
    /// `buffer_dims` is the buffer's own `(width, height)` in pixels. Callers
    /// then divide by `buffer_scale` (with outward rounding) to reach
    /// surface-local logical pixels; [`SurfaceGeometry::buffer_rect_to_logical`]
    /// composes that with the viewport for the full conversion.
    ///
    /// This closes the historical "transform ⇒ unmappable ⇒ full damage"
    /// fallback: a rotated/flipped client's `wl_surface.damage_buffer` no longer
    /// forces a whole-output repaint.
    pub fn map_buffer_rect_to_surface(self, rect: Rect, buffer_dims: (i32, i32)) -> Rect {
        let (bw, bh) = buffer_dims;
        // Buffer rectangle corners (inclusive-exclusive spans).
        let (bx0, by0, bx1, by1) = (
            i64::from(rect.origin.x),
            i64::from(rect.origin.y),
            i64::from(rect.origin.x + rect.size.w),
            i64::from(rect.origin.y + rect.size.h),
        );
        let bwi = i64::from(bw.max(1));
        let bhi = i64::from(bh.max(1));
        // Point transform for each of the 8 cases, accumulated as the min/max
        // of the four corner images.
        let mut sx0 = i64::MAX;
        let mut sy0 = i64::MAX;
        let mut sx1 = i64::MIN;
        let mut sy1 = i64::MIN;
        for (px, py) in [(bx0, by0), (bx1, by0), (bx0, by1), (bx1, by1)] {
            let (ux, uy) = match self {
                Transform::Normal => (px, py),
                Transform::Rotate90 => (bhi - py, px),
                Transform::Rotate180 => (bwi - px, bhi - py),
                Transform::Rotate270 => (py, bwi - px),
                Transform::FlipHorizontal => (bwi - px, py),
                Transform::FlipRotate90 => (py, px),
                Transform::FlipRotate180 => (px, bhi - py),
                Transform::FlipRotate270 => (bhi - py, bwi - px),
            };
            sx0 = sx0.min(ux);
            sy0 = sy0.min(uy);
            sx1 = sx1.max(ux);
            sy1 = sy1.max(uy);
        }
        let clamp = |v: i64| v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
        Rect::new(
            clamp(sx0),
            clamp(sy0),
            clamp(sx1.saturating_sub(sx0)),
            clamp(sy1.saturating_sub(sy0)),
        )
    }

    /// Point form of [`Self::map_buffer_rect_to_surface`]. Raw buffer pixels
    /// become post-transform buffer pixels (before `buffer_scale`).
    pub fn map_buffer_point_to_surface(
        self,
        point: (f64, f64),
        buffer_dims: (i32, i32),
    ) -> (f64, f64) {
        let (px, py) = point;
        let bwi = buffer_dims.0.max(1) as f64;
        let bhi = buffer_dims.1.max(1) as f64;
        match self {
            Transform::Normal => (px, py),
            Transform::Rotate90 => (bhi - py, px),
            Transform::Rotate180 => (bwi - px, bhi - py),
            Transform::Rotate270 => (py, bwi - px),
            Transform::FlipHorizontal => (bwi - px, py),
            Transform::FlipRotate90 => (py, px),
            Transform::FlipRotate180 => (px, bhi - py),
            Transform::FlipRotate270 => (bhi - py, bwi - px),
        }
    }

    /// Inverse of [`Self::map_buffer_point_to_surface`]: post-transform buffer
    /// pixels back to raw buffer pixels. `buffer_dims` is the *raw* buffer's
    /// `(width, height)`.
    pub fn map_surface_point_to_buffer(
        self,
        point: (f64, f64),
        buffer_dims: (i32, i32),
    ) -> (f64, f64) {
        let (ux, uy) = point;
        let bwi = buffer_dims.0.max(1) as f64;
        let bhi = buffer_dims.1.max(1) as f64;
        match self {
            Transform::Normal => (ux, uy),
            Transform::Rotate90 => (uy, bhi - ux),
            Transform::Rotate180 => (bwi - ux, bhi - uy),
            Transform::Rotate270 => (bwi - uy, ux),
            Transform::FlipHorizontal => (bwi - ux, uy),
            Transform::FlipRotate90 => (uy, ux),
            Transform::FlipRotate180 => (ux, bhi - uy),
            Transform::FlipRotate270 => (bwi - uy, bhi - ux),
        }
    }

    /// Inverse of [`Self::map_buffer_rect_to_surface`]: a post-transform
    /// rectangle back to raw buffer pixels, as the tight bounding box of its
    /// transformed corners. `buffer_dims` is the *raw* buffer's
    /// `(width, height)`.
    pub fn map_surface_rect_to_buffer(self, rect: Rect, buffer_dims: (i32, i32)) -> Rect {
        let corners = [
            (rect.origin.x, rect.origin.y),
            (rect.origin.x + rect.size.w, rect.origin.y),
            (rect.origin.x, rect.origin.y + rect.size.h),
            (rect.origin.x + rect.size.w, rect.origin.y + rect.size.h),
        ];
        let mut x0 = f64::MAX;
        let mut y0 = f64::MAX;
        let mut x1 = f64::MIN;
        let mut y1 = f64::MIN;
        for (x, y) in corners {
            let (bx, by) =
                self.map_surface_point_to_buffer((f64::from(x), f64::from(y)), buffer_dims);
            x0 = x0.min(bx);
            y0 = y0.min(by);
            x1 = x1.max(bx);
            y1 = y1.max(by);
        }
        Rect::new(
            x0.round() as i32,
            y0.round() as i32,
            (x1 - x0).round() as i32,
            (y1 - y0).round() as i32,
        )
    }

    /// The affine map of [`Self::map_surface_point_to_buffer`] as a 2D matrix
    /// `[m0, m1, m2, m3, m4, m5]` with `x' = m0·x + m2·y + m4` and
    /// `y' = m1·x + m3·y + m5` (the optics `mat3x2` layout). Drawing an
    /// upright image under this matrix writes framebuffer orientation
    /// (ADR-0273). `buffer_dims` is the *raw* buffer's `(width, height)`.
    pub fn surface_to_buffer_matrix(self, buffer_dims: (i32, i32)) -> [f64; 6] {
        let w = f64::from(buffer_dims.0.max(1));
        let h = f64::from(buffer_dims.1.max(1));
        match self {
            Transform::Normal => [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            Transform::Rotate90 => [0.0, -1.0, 1.0, 0.0, 0.0, h],
            Transform::Rotate180 => [-1.0, 0.0, 0.0, -1.0, w, h],
            Transform::Rotate270 => [0.0, 1.0, -1.0, 0.0, w, 0.0],
            Transform::FlipHorizontal => [-1.0, 0.0, 0.0, 1.0, w, 0.0],
            Transform::FlipRotate90 => [0.0, 1.0, 1.0, 0.0, 0.0, 0.0],
            Transform::FlipRotate180 => [1.0, 0.0, 0.0, -1.0, 0.0, h],
            Transform::FlipRotate270 => [0.0, -1.0, -1.0, 0.0, w, h],
        }
    }

    /// The canonical lowercase name (hyphenated) used in configuration and
    /// documentation. [`Transform::from_name`] accepts these names plus
    /// underscore aliases.
    pub fn name(self) -> &'static str {
        match self {
            Transform::Normal => "normal",
            Transform::Rotate90 => "90",
            Transform::Rotate180 => "180",
            Transform::Rotate270 => "270",
            Transform::FlipHorizontal => "flipped",
            Transform::FlipRotate90 => "flipped-90",
            Transform::FlipRotate180 => "flipped-180",
            Transform::FlipRotate270 => "flipped-270",
        }
    }

    /// Resolve a transform by its config name: the canonical
    /// [`Transform::name`] forms plus underscore aliases (`flipped_90` and
    /// friends). Matching is exact and lowercase; unknown names return
    /// `None` so the caller can diagnose them.
    pub fn from_name(s: &str) -> Option<Transform> {
        Some(match s {
            "normal" => Transform::Normal,
            "90" => Transform::Rotate90,
            "180" => Transform::Rotate180,
            "270" => Transform::Rotate270,
            "flipped" => Transform::FlipHorizontal,
            "flipped-90" | "flipped_90" => Transform::FlipRotate90,
            "flipped-180" | "flipped_180" => Transform::FlipRotate180,
            "flipped-270" | "flipped_270" => Transform::FlipRotate270,
            _ => return None,
        })
    }
}

// --- Surface Geometry & Mapping ---

/// Common geometry/metadata carried alongside every surface's pixels, whether
/// the backing store is shm CPU memory or a dma-buf fd. Fields default to
/// "no transform, scale 1, no offset, no clipping" so existing call sites
/// that only populate the buffer itself still produce a visible result.
#[derive(Debug, Clone, Copy)]
pub struct SurfaceGeometry {
    /// Logical position of the surface's top-left corner in the output.
    pub position: Point,
    /// Logical extent the client declared via `xdg_surface.set_window_geometry`.
    /// None means the buffer's own w/h is the geometry.
    pub window_geometry: Option<Rect>,
    /// Buffer transform (rotation/reflection) to apply at composite time.
    pub transform: Transform,
    /// Buffer scale factor (1 = unscaled). HiDPI clients commit at scale N and
    /// expect the compositor to divide destination dimensions by N.
    pub buffer_scale: i32,
    /// `wp_viewport.set_source` rectangle in surface-local pixel coords, or
    /// None for "whole buffer".
    pub viewport_src: Option<Rect>,
    /// `wp_viewport.set_destination` size in logical pixels, or None for
    /// "buffer or source size".
    pub viewport_dst: Option<Size>,
    /// Interpolated size while a window transition (ADR-0029) is in flight.
    /// The renderer draws the root texture scaled to this instead of the
    /// buffer-implied size. `None` outside transitions and for subsurfaces.
    pub transition_size: Option<Size>,
    /// Opacity multiplier while an open/close transition (ADR-0029) fades
    /// the window in or out. `None` means fully opaque — the common case,
    /// including geometry flights. The renderer applies it as a solid-paint
    /// alpha over the whole root texture; subsurface trees inherit it by
    /// drawing through the same modulated path.
    pub transition_opacity: Option<f32>,
    /// Genie minimize/restore warp (ADR-0029 `TransitionEffect::Minimize`).
    /// The renderer draws the root texture as horizontal strips pinched
    /// toward `target` by `progress`. `None` for every other draw.
    pub minimize_warp: Option<MinimizeWarp>,
    /// Optional logical clip rectangle in output space (e.g. the window's
    /// owning output during Show Desktop corner flight so displaced windows
    /// never bleed into adjacent physical monitors).
    pub output_clip: Option<Rect>,
}

/// A genie-style minimize deformation: horizontal slices of the window are
/// pinched horizontally toward the dock icon's centre as `progress` (eased,
/// `0.0..=1.0`) advances. Applies to the root toplevel surface only.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MinimizeWarp {
    /// Eased deformation amount: 0.0 is the undeformed window, 1.0 fully
    /// funnels into `target`.
    pub progress: f32,
    /// The dock icon's centre in output coordinates.
    pub target: Point,
}

impl Default for SurfaceGeometry {
    /// `buffer_scale` defaults to 1 (unscaled), not the i32 default of 0,
    /// so a partially populated `SurfaceGeometry` produces a visible surface
    /// rather than a divide-by-zero in the renderer's destination-size
    /// calculation.
    fn default() -> Self {
        SurfaceGeometry {
            position: Point::default(),
            window_geometry: None,
            transform: Transform::Normal,
            buffer_scale: 1,
            viewport_src: None,
            viewport_dst: None,
            transition_size: None,
            transition_opacity: None,
            minimize_warp: None,
            output_clip: None,
        }
    }
}

/// The stable surface-local logical extent for a post-transform buffer size.
///
/// This is the one precedence rule: `wp_viewport.set_destination` wins, then
/// the source crop size, then the buffer extent divided by `buffer_scale`.
/// Damage, the renderer's destination arithmetic, and ownership all consume it.
pub fn logical_surface_extent(
    post_transform_dims: (i32, i32),
    buffer_scale: i32,
    viewport_src: Option<Rect>,
    viewport_dst: Option<Size>,
) -> (i32, i32) {
    if let Some(dst) = viewport_dst {
        return (dst.w.max(1), dst.h.max(1));
    }
    if let Some(src) = viewport_src {
        return (src.size.w.max(1), src.size.h.max(1));
    }
    let scale = buffer_scale.max(1) as f32;
    (
        (post_transform_dims.0 as f32 / scale).round().max(1.0) as i32,
        (post_transform_dims.1 as f32 / scale).round().max(1.0) as i32,
    )
}

/// Raw buffer-pixel rectangle a KMS plane samples, in the 16.16 fixed-point
/// units of the `SRC_X/SRC_Y/SRC_W/SRC_H` plane properties.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ScanoutSource {
    pub x: u64,
    pub y: u64,
    pub w: u64,
    pub h: u64,
}

impl ScanoutSource {
    /// The whole `width × height` buffer.
    pub fn full(width: u32, height: u32) -> Self {
        Self {
            x: 0,
            y: 0,
            w: u64::from(width) << 16,
            h: u64::from(height) << 16,
        }
    }

    /// Whether the plane samples the whole buffer unscaled into a
    /// `width × height` destination.
    pub fn is_identity(&self, buffer: (u32, u32), destination: (u32, u32)) -> bool {
        *self == Self::full(buffer.0, buffer.1) && buffer == destination
    }
}

impl SurfaceGeometry {
    /// Post-transform buffer extent before `buffer_scale` is applied. A 90° or
    /// 270° buffer transform swaps the raw buffer's axes.
    fn post_transform_extent(&self, buffer_width: i32, buffer_height: i32) -> (i32, i32) {
        if self.transform.swap_axes() {
            (buffer_height.max(1), buffer_width.max(1))
        } else {
            (buffer_width.max(1), buffer_height.max(1))
        }
    }

    /// Full surface-local logical extent of the committed buffer, before any
    /// `wp_viewport` crop or destination.
    pub fn local_extent(&self, buffer_width: i32, buffer_height: i32) -> (i32, i32) {
        let post_transform = self.post_transform_extent(buffer_width, buffer_height);
        logical_surface_extent(post_transform, self.buffer_scale, None, None)
    }

    /// The raw buffer rectangle a KMS plane must sample to reproduce what the
    /// renderer samples, or `None` when plane `SRC_*` cannot express it.
    ///
    /// Only the normal buffer transform is expressible today (plane rotation
    /// and reflection are not programmed). A `wp_viewport` source is in
    /// surface-local logical units, so it maps to buffer pixels by
    /// `buffer_scale`. A source that leaves the buffer, an empty source, and
    /// any in-flight transition deformation are rejected. Destination scaling
    /// is not decided here: the caller pairs this source with the
    /// composited destination rect, and `TEST_ONLY` proves the plane can
    /// scale between them.
    pub fn scanout_source(&self, buffer_width: i32, buffer_height: i32) -> Option<ScanoutSource> {
        if self.transform != Transform::Normal
            || self.transition_size.is_some()
            || self.transition_opacity.is_some()
            || self.minimize_warp.is_some()
            || self.output_clip.is_some()
            || buffer_width <= 0
            || buffer_height <= 0
        {
            return None;
        }
        let Some(source) = self.viewport_src else {
            return Some(ScanoutSource::full(
                buffer_width as u32,
                buffer_height as u32,
            ));
        };
        let scale = i64::from(self.buffer_scale.max(1));
        let x = i64::from(source.origin.x) * scale;
        let y = i64::from(source.origin.y) * scale;
        let w = i64::from(source.size.w) * scale;
        let h = i64::from(source.size.h) * scale;
        if x < 0
            || y < 0
            || w <= 0
            || h <= 0
            || x + w > i64::from(buffer_width)
            || y + h > i64::from(buffer_height)
        {
            return None;
        }
        Some(ScanoutSource {
            x: (x as u64) << 16,
            y: (y as u64) << 16,
            w: (w as u64) << 16,
            h: (h as u64) << 16,
        })
    }

    /// The source rectangle the renderer samples, in surface-local logical
    /// coordinates (after buffer transform/scale, before viewport crop).
    pub fn surface_source(&self, buffer_width: i32, buffer_height: i32) -> Rect {
        self.viewport_src.unwrap_or_else(|| {
            let (width, height) = self.local_extent(buffer_width, buffer_height);
            Rect::new(0, 0, width, height)
        })
    }

    /// Stable surface-local logical extent: the coordinate space damage
    /// rectangles are expressed in. `wp_viewport.set_destination` wins;
    /// otherwise the source size is the surface size.
    pub fn surface_extent(&self, buffer_width: i32, buffer_height: i32) -> (i32, i32) {
        let post_transform = self.post_transform_extent(buffer_width, buffer_height);
        logical_surface_extent(
            post_transform,
            self.buffer_scale,
            self.viewport_src,
            self.viewport_dst,
        )
    }

    /// Map one surface-local logical point to raw buffer pixels. This is the
    /// inverse of the renderer's sampling pipeline:
    ///
    /// `surface -> source-local (viewport crop/scale) -> post-transform buffer
    /// px (buffer_scale) -> raw buffer px (buffer transform)`.
    fn surface_point_to_buffer(
        &self,
        point: (f64, f64),
        buffer_width: i32,
        buffer_height: i32,
    ) -> (f64, f64) {
        let source = self.surface_source(buffer_width, buffer_height);
        let (surface_w, surface_h) = self.surface_extent(buffer_width, buffer_height);
        let scale = self.buffer_scale.max(1) as f64;
        let local_x = source.origin.x as f64 + point.0 * source.size.w as f64 / surface_w as f64;
        let local_y = source.origin.y as f64 + point.1 * source.size.h as f64 / surface_h as f64;
        self.transform.map_surface_point_to_buffer(
            (local_x * scale, local_y * scale),
            (buffer_width, buffer_height),
        )
    }

    /// Map one raw buffer point to surface-local logical coordinates.
    fn buffer_point_to_surface(
        &self,
        point: (f64, f64),
        buffer_width: i32,
        buffer_height: i32,
    ) -> (f64, f64) {
        let source = self.surface_source(buffer_width, buffer_height);
        let (surface_w, surface_h) = self.surface_extent(buffer_width, buffer_height);
        let scale = self.buffer_scale.max(1) as f64;
        let (tx, ty) = self
            .transform
            .map_buffer_point_to_surface(point, (buffer_width, buffer_height));
        let local_x = tx / scale;
        let local_y = ty / scale;
        (
            (local_x - source.origin.x as f64) * surface_w as f64 / source.size.w.max(1) as f64,
            (local_y - source.origin.y as f64) * surface_h as f64 / source.size.h.max(1) as f64,
        )
    }

    /// Map a damage rectangle from **surface-local logical coordinates** to
    /// **raw buffer pixel coordinates**.
    ///
    /// This is the exact inverse of [`Self::buffer_rect_to_logical`]. It is
    /// deliberately rect-aware rather than a scale factor: `wp_viewport` has an
    /// origin, and dropping it copies the wrong buffer region — including
    /// pixels outside the commit's damage, which may still be stale in an
    /// alternating buffer.
    pub fn surface_rect_to_buffer(
        &self,
        rect: Rect,
        buffer_width: i32,
        buffer_height: i32,
    ) -> Option<Rect> {
        let (surface_w, surface_h) = self.surface_extent(buffer_width, buffer_height);
        if surface_w <= 0 || surface_h <= 0 {
            return None;
        }
        let clipped = rect.intersect(Rect::new(0, 0, surface_w, surface_h))?;
        let x0 = clipped.origin.x as f64;
        let y0 = clipped.origin.y as f64;
        let x1 = (clipped.origin.x as i64 + clipped.size.w as i64) as f64;
        let y1 = (clipped.origin.y as i64 + clipped.size.h as i64) as f64;
        let mut bx0 = f64::MAX;
        let mut by0 = f64::MAX;
        let mut bx1 = f64::MIN;
        let mut by1 = f64::MIN;
        for corner in [(x0, y0), (x1, y0), (x0, y1), (x1, y1)] {
            let (bx, by) = self.surface_point_to_buffer(corner, buffer_width, buffer_height);
            bx0 = bx0.min(bx);
            by0 = by0.min(by);
            bx1 = bx1.max(bx);
            by1 = by1.max(by);
        }
        let clamp = |value: f64, max: i32| value.clamp(0.0, max as f64);
        let bx0 = clamp(bx0.floor(), buffer_width);
        let by0 = clamp(by0.floor(), buffer_height);
        let bx1 = clamp(bx1.ceil(), buffer_width);
        let by1 = clamp(by1.ceil(), buffer_height);
        (bx1 > bx0 && by1 > by0).then(|| {
            Rect::new(
                bx0 as i32,
                by0 as i32,
                (bx1 - bx0) as i32,
                (by1 - by0) as i32,
            )
        })
    }

    /// Map a damage rectangle from **raw buffer pixel coordinates** to
    /// **surface-local logical coordinates**, honouring buffer transform,
    /// buffer scale, and `wp_viewport`.
    ///
    /// Pipeline: raw buffer px -> transform -> buffer scale -> viewport source
    /// crop + destination stretch. The result is clipped to the surface's
    /// logical extent; an empty rectangle means the damage reaches no visible
    /// surface pixel.
    pub fn buffer_rect_to_logical(
        &self,
        rect: Rect,
        buffer_width: i32,
        buffer_height: i32,
    ) -> Rect {
        let (surface_w, surface_h) = self.surface_extent(buffer_width, buffer_height);
        if surface_w <= 0 || surface_h <= 0 {
            return Rect::new(0, 0, 0, 0);
        }
        let x0 = rect.origin.x as f64;
        let y0 = rect.origin.y as f64;
        let x1 = (rect.origin.x as i64 + rect.size.w as i64) as f64;
        let y1 = (rect.origin.y as i64 + rect.size.h as i64) as f64;
        let mut sx0 = f64::MAX;
        let mut sy0 = f64::MAX;
        let mut sx1 = f64::MIN;
        let mut sy1 = f64::MIN;
        for corner in [(x0, y0), (x1, y0), (x0, y1), (x1, y1)] {
            let (sx, sy) = self.buffer_point_to_surface(corner, buffer_width, buffer_height);
            sx0 = sx0.min(sx);
            sy0 = sy0.min(sy);
            sx1 = sx1.max(sx);
            sy1 = sy1.max(sy);
        }
        let mapped = Rect::new(
            sx0.floor() as i32,
            sy0.floor() as i32,
            (sx1.ceil() - sx0.floor()) as i32,
            (sy1.ceil() - sy0.floor()) as i32,
        );
        mapped
            .intersect(Rect::new(0, 0, surface_w, surface_h))
            .unwrap_or(Rect::new(0, 0, 0, 0))
    }
}
/// Storage allocated by the renderer for a retained, tightly packed snapshot.
/// A pending device read must make writes fail without blocking the server.
pub trait UploadStorage: std::any::Any {
    fn bytes(&self) -> &[u8];
    fn try_write(&mut self) -> Option<&mut [u8]>;
}

/// The renderer may decline a request without affecting the client commit.
pub type SnapshotAllocator = Box<dyn Fn(usize) -> Option<Box<dyn UploadStorage>>>;

/// A surface always exposes its CPU-readable bytes. Only an upload-backed
/// snapshot can also be submitted directly by its allocating renderer.
#[derive(Clone, Copy)]
pub enum SurfaceBytes<'a> {
    Cpu(&'a [u8]),
    Upload(&'a dyn UploadStorage),
}

impl std::ops::Deref for SurfaceBytes<'_> {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match self {
            Self::Cpu(bytes) => bytes,
            Self::Upload(storage) => storage.bytes(),
        }
    }
}

/// A borrowed view of a surface's current contents, handed from the server to
/// the renderer. Pixels are tightly packed BGRA8 (`stride == width * 4`).
/// `generation` increments on every new commit so the renderer can cache the
/// uploaded texture and re-upload only when the contents change.
pub struct SurfacePixels<'a> {
    /// Stable identifier for the surface (its record address).
    pub id: usize,
    /// Toplevel the surface belongs to (its root's window id), or `None`
    /// for compositor-owned overlays. Lets the renderer's mapped drawing
    /// (vista) group frames per window.
    pub window: Option<crate::WindowId>,
    pub width: i32,
    pub height: i32,
    pub generation: u64,
    pub pixels: SurfaceBytes<'a>,
    /// True when the committed snapshot guarantees opaque alpha (XRGB or
    /// opaque single-pixel content). Presentation opacity still applies.
    pub format_opaque: bool,
    pub geometry: SurfaceGeometry,
    /// Damage rectangles accumulated since the last commit, in surface-local
    /// logical coordinates — the stable post-viewport extent. `damage_full`
    /// carries the explicit whole-surface verdict; an empty list with
    /// `damage_full == false` means no visible damage, not "unknown".
    pub damage: &'a [Rect],
    /// Whether the surface changed as a whole and cannot be expressed by
    /// [`Self::damage`]. This is the explicit replacement for the historical
    /// "empty list means Full" sentinel.
    pub damage_full: bool,
    /// Opaque region declared via `wl_surface.set_opaque_region`, in surface-
    /// local logical coordinates, or `None` when the client declared no opaque
    /// region (the surface is treated as fully translucent). Lets the renderer
    /// split the blit so pixels under an opaque sub-rect use SRC-replace (no
    /// framebuffer readback) even for ARGB buffers, matching the occlusion
    /// pass's notion of opaqueness. Empty slice == no opaque region.
    pub opaque_region: Option<&'a [Rect]>,
    /// The buffer's color-space tag (`wp_color_management_v1`); `None` is
    /// the protocol default sRGB. Read when the texture is (re)created.
    pub color: Option<crate::color::ContentColor>,
}

/// A rendered view of one closing-window ghost frame (ADR-0029 close
/// transition), borrowed from the scene for the renderer. `rect` and
/// `opacity` are the interpolated values at the frame's presentation time.
/// Lives in the model — like [`SurfacePixels`] — so the renderer can consume
/// it without depending on the compositor crate.
pub struct ClosingGhostView<'a> {
    /// Presentation identity; never reused, so renderer texture caches can
    /// never collide with a previous ghost.
    pub id: usize,
    /// Interpolated rect the ghost paints at this frame.
    pub rect: Rect,
    /// The buffer's pixel dimensions at close time (pre-scale).
    pub buffer_width: i32,
    pub buffer_height: i32,
    /// Snapshotted BGRA8 pixels (shm clients); empty when `dmabuf_fd >= 0`.
    pub pixels: &'a [u8],
    /// Snapshotted compositor-owned dma-buf: raw fd and layout. `-1` for shm
    /// clients. The fd is borrowed for this frame only; the compositor's
    /// ghost record keeps ownership until the transition settles.
    pub dmabuf_fd: i32,
    pub drm_format: u32,
    pub modifier: u64,
    pub stride: u32,
    pub offset: u32,
    pub extra_planes: [Option<crate::dmabuf::DmabufPlane>; 3],
    /// Fade-out opacity at this frame (`1.0 → 0.0`).
    pub opacity: f32,
    /// The surface's committed image description at close time
    /// (`wp_color_management_v1` tag); `None` = sRGB.
    pub color: Option<crate::color::ContentColor>,
    /// Preserve video matrix and quantization through the close animation.
    pub yuv_color: Option<(crate::color::YuvCoefficients, crate::color::ColorRange)>,
}

/// A single-plane dma-buf-backed surface, handed from the server to the
/// renderer for zero-copy import. The `fd` is borrowed: the renderer (gfx)
/// duplicates it before import; the server keeps ownership and closes it when
/// the surface backing is replaced or destroyed. `drm_format` is a DRM fourcc.
#[derive(Debug, Clone)]
pub struct SurfaceDmabuf {
    pub id: usize,
    /// Toplevel the surface belongs to (its root's window id), or `None`
    /// for compositor-owned overlays. Lets the renderer's mapped drawing
    /// (vista) group frames per window.
    pub window: Option<crate::WindowId>,
    pub width: i32,
    pub height: i32,
    pub generation: u64,
    /// Damage accumulated since the previous presented frame, in surface-local
    /// logical coordinates — the stable post-viewport extent. `damage_full`
    /// carries the explicit whole-surface verdict; an empty list with
    /// `damage_full == false` means no visible damage, not "unknown".
    pub damage: Vec<Rect>,
    /// Whether the surface changed as a whole and cannot be expressed by
    /// [`Self::damage`]. This is the explicit replacement for the historical
    /// "empty list means Full" sentinel.
    pub damage_full: bool,
    /// Stable monotonic identity of the backing `wl_buffer`, or 0 when
    /// unknown. Unlike `generation` — which is bumped on every commit — this
    /// stays constant across frames that reuse the same buffer and is not
    /// vulnerable to allocator reuse of a destroyed `wl_resource` address.
    /// `fd` cannot serve that role: it is re-`dup`ed per commit.
    pub buffer_id: u64,
    pub fd: i32,
    pub drm_format: u32,
    pub modifier: u64,
    pub offset: u32,
    pub stride: u32,
    /// Auxiliary dma-buf planes (plane indices 1..=3) for multi-plane formats
    /// such as NV12 / P010 YCbCr or compressed RGB modifiers (e.g. Intel CCS).
    /// `None` slots indicate unused planes; single-plane buffers leave all 3
    /// entries `None`.
    pub extra_planes: [Option<crate::dmabuf::DmabufPlane>; 3],
    /// Borrowed Linux sync_file fd for this generation, or -1 when implicit
    /// synchronization applies. The renderer duplicates it before import.
    pub acquire_fence: i32,
    pub geometry: SurfaceGeometry,
    /// Opaque region declared via `wl_surface.set_opaque_region`, in surface-
    /// local logical coordinates, or `None` when the client declared no opaque
    /// region. Owned (like `damage`) because the dma-buf frame may outlive the
    /// server borrow. Lets the renderer split the blit into SRC-replace opaque
    /// sub-rects and source-over remainder, matching the occlusion pass.
    pub opaque_region: Option<Vec<Rect>>,
    /// The buffer's color-space tag (`wp_color_management_v1`); `None` is
    /// the protocol default sRGB. Read when the texture is (re)created.
    pub color: Option<crate::color::ContentColor>,
    /// Committed YCbCr matrix coefficients and quantization range
    /// (`wp_color_representation_v1`) used to program KMS `COLOR_ENCODING` and
    /// `COLOR_RANGE` on direct-scanout, overlay, and underlay planes. `None`
    /// means untagged; YUV scanout fails closed to composition.
    pub yuv_color: Option<(crate::color::YuvCoefficients, crate::color::ColorRange)>,
    /// Presentation hint requested by the client (`wp_tearing_control_v1`).
    /// `Async` permits asynchronous page flips (tearing) if and only if
    /// the frame qualifies for direct scanout and hardware supports it.
    pub presentation_hint: PresentationHint,
}

impl SurfaceDmabuf {
    /// Total number of active planes in this dma-buf (`1..=4`).
    pub fn plane_count(&self) -> usize {
        1 + self.extra_planes.iter().take_while(|p| p.is_some()).count()
    }

    /// Iterate over all active planes (plane 0 followed by contiguous extra planes).
    pub fn all_planes(&self) -> impl Iterator<Item = crate::dmabuf::DmabufPlane> + '_ {
        std::iter::once(crate::dmabuf::DmabufPlane {
            fd: self.fd,
            offset: self.offset,
            stride: self.stride,
        })
        .chain(
            self.extra_planes
                .iter()
                .take_while(|p| p.is_some())
                .filter_map(|p| *p),
        )
    }
}

/// Kind of content a client declares for a surface (`wp_content_type_v1`).
/// A hint: the compositor may tune presentation (for example the HDMI/DP
/// connector `content type` property) but never changes correctness for it.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ContentType {
    /// No content type applies, or the client did not say.
    #[default]
    None,
    /// Digital still pictures; present with minimal processing.
    Photo,
    /// Video or animation; present with accurate timing.
    Video,
    /// A running game; present with low latency.
    Game,
}

impl ContentType {
    /// Map a `wp_content_type_v1.type` wire value. `None` for a value the
    /// protocol does not define.
    pub const fn from_protocol(value: u32) -> Option<Self> {
        Some(match value {
            0 => Self::None,
            1 => Self::Photo,
            2 => Self::Video,
            3 => Self::Game,
            _ => return None,
        })
    }

    /// Precedence when one window's surface tree mixes types: the most
    /// timing-sensitive content wins (game > video > photo > none).
    pub const fn precedence(self) -> u8 {
        match self {
            Self::None => 0,
            Self::Photo => 1,
            Self::Video => 2,
            Self::Game => 3,
        }
    }

    /// The more timing-sensitive of two types.
    pub const fn max(self, other: Self) -> Self {
        if other.precedence() > self.precedence() {
            other
        } else {
            self
        }
    }
}

/// Presentation hint requested by a client surface (`wp_tearing_control_v1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PresentationHint {
    /// Synchronized to the vertical blanking period (tear-free).
    #[default]
    Vsync,
    /// Asynchronous presentation with minimal latency where tearing is acceptable.
    Async,
}

impl PresentationHint {
    #[inline]
    pub const fn is_async(self) -> bool {
        matches!(self, Self::Async)
    }
}

/// Compositor-wide hardware presentation bypass policy (ADR-0291).
///
/// Replaces the legacy split between `TESSERA_OVERLAY_OFFLOAD` and
/// `TESSERA_UNDERLAY_OFFLOAD`. In [`Self::Auto`] (the default), every
/// hardware-proven bypass tier (`DirectScanout` -> `Overlay` -> `Underlay`)
/// is eligible and fails closed to GPU composition per output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PresentationPolicy {
    /// Enable all hardware plane bypasses (direct scanout, overlay, underlay).
    #[default]
    Auto,
    /// Force GPU composition on Primary for every frame (diagnostic override).
    CompositeOnly,
}

impl PresentationPolicy {
    /// Parse `TESSERA_PRESENTATION_MODE` (`"auto"` or `"composite"`).
    /// Unknown or empty values default to [`Self::Auto`].
    #[inline]
    pub fn parse_env_value(value: Option<&str>) -> Self {
        match value.map(str::trim) {
            Some(v) if v.eq_ignore_ascii_case("composite") => Self::CompositeOnly,
            _ => Self::Auto,
        }
    }

    #[inline]
    pub const fn allows_direct_scanout(self) -> bool {
        matches!(self, Self::Auto)
    }

    #[inline]
    pub const fn allows_overlay(self) -> bool {
        matches!(self, Self::Auto)
    }

    #[inline]
    pub const fn allows_underlay(self) -> bool {
        matches!(self, Self::Auto)
    }
}

#[cfg(test)]
mod surface_tests;
