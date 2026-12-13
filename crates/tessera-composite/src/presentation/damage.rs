mod occlusion;
pub use occlusion::DesktopOcclusion;

use tessera_primitives::Rect;
use tessera_primitives::SurfaceDmabuf;
use tessera_primitives::SurfaceGeometry;
use tessera_primitives::SurfacePixels;

/// Hard bound for one frame's damage set. Wayland surface commits are
/// independently capped upstream, but combining many surfaces could otherwise
/// grow this Vec without bound. Above the cap we conservatively fall back to
/// one bounding box; the engine turns an over-capacity delta into its explicit
/// full verdict.
const MAX_FRAME_DAMAGE_RECTS: usize = 64;

/// Output-level damage for one presentation frame.
///
/// The pipeline is conservative by design: any uncertainty resolves to
/// [`FrameDamage::Full`] (or to not skipping), because a missed region leaves
/// stale pixels on screen while an over-large region only costs a hint.
///
/// `Area` carries a *list* of disjoint physical-pixel rectangles rather than a
/// single bounding box, so two unrelated dirty regions (e.g. a video window
/// plus a status-clock tick) reach the KMS `FB_DAMAGE_CLIPS` hint as two clips
/// instead of being unioned into one rect that spans the whole output — which
/// would defeat PSR2 / panel self-refresh. The canvas also uses the disjoint
/// rectangles for clears, draw scissors and output encoding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameDamage {
    /// Nothing visible changed: rendering and presentation may be skipped.
    None,
    /// Conservative full-output damage.
    Full,
    /// One or more dirty rectangles in physical desktop (framebuffer) pixels.
    /// Always non-empty; empty damage is represented as [`FrameDamage::None`].
    Area(Vec<Rect>),
}

impl FrameDamage {
    pub fn from_rects(rects: Vec<Rect>) -> Self {
        let rects = normalize_damage_rects(rects);
        if rects.is_empty() {
            FrameDamage::None
        } else {
            FrameDamage::Area(rects)
        }
    }
    /// The single-rect union of the damage, in physical pixels, or `None` when
    /// there is no area damage (None) or the whole output is dirty (Full).
    /// Used wherever a single rectangle is required (Vulkan `renderArea`).
    pub fn area_union(&self) -> Option<Rect> {
        match self {
            FrameDamage::Area(rects) => {
                let mut union: Option<Rect> = None;
                for r in rects {
                    union_bbox(&mut union, *r);
                }
                union
            }
            _ => None,
        }
    }

    /// The list of physical damage rectangles, or `None` for None/Full. The
    /// KMS `FB_DAMAGE_CLIPS` hint consumes this directly. Borrows the rects so
    /// the caller can still inspect the original `FrameDamage` afterwards.
    pub fn area_rects(&self) -> Option<&[Rect]> {
        match self {
            FrameDamage::Area(rects) => Some(rects),
            _ => None,
        }
    }

    /// Add a set of physical rectangles to this damage verdict.
    pub fn with_rects(self, rects: impl IntoIterator<Item = Rect>) -> Self {
        union_frame_damage(self, FrameDamage::from_rects(rects.into_iter().collect()))
    }
}

fn normalize_damage_rects(rects: Vec<Rect>) -> Vec<Rect> {
    // Both fallbacks below cover the *whole input*, not the processed prefix.
    // The decomposition can stop early, and the rectangles it has not visited
    // yet must still be covered, or a modular overflow would silently strand
    // changed pixels. `original` is what the fallbacks read; `disjoint` only
    // ever holds a partial decomposition.
    let original: Vec<Rect> = rects
        .iter()
        .copied()
        .filter(|rect| !rect.is_empty())
        .collect();
    let all_bbox = original.iter().copied().fold(None, |bbox, rect| {
        let mut bbox = bbox;
        union_bbox(&mut bbox, rect);
        bbox
    });
    let mut disjoint: Vec<Rect> = Vec::with_capacity(rects.len());
    let mut pending: Vec<Rect> = Vec::new();
    let mut next: Vec<Rect> = Vec::new();
    let mut overflow = false;

    for rect in rects {
        if rect.is_empty() {
            continue;
        }
        pending.clear();
        pending.push(rect);

        for existing in &disjoint {
            if pending.is_empty() {
                break;
            }
            let ex0 = existing.origin.x;
            let ey0 = existing.origin.y;
            let ex1 = ex0.saturating_add(existing.size.w);
            let ey1 = ey0.saturating_add(existing.size.h);

            next.clear();
            for cand in pending.drain(..) {
                let cx0 = cand.origin.x;
                let cy0 = cand.origin.y;
                let cx1 = cx0.saturating_add(cand.size.w);
                let cy1 = cy0.saturating_add(cand.size.h);

                let ix0 = cx0.max(ex0);
                let iy0 = cy0.max(ey0);
                let ix1 = cx1.min(ex1);
                let iy1 = cy1.min(ey1);

                if !(ix0 < ix1 && iy0 < iy1) {
                    next.push(cand);
                    continue;
                }
                if cy0 < iy0 {
                    next.push(Rect::new(cx0, cy0, cx1 - cx0, iy0 - cy0));
                }
                if iy1 < cy1 {
                    next.push(Rect::new(cx0, iy1, cx1 - cx0, cy1 - iy1));
                }
                if cx0 < ix0 {
                    next.push(Rect::new(cx0, iy0, ix0 - cx0, iy1 - iy0));
                }
                if ix1 < cx1 {
                    next.push(Rect::new(ix1, iy0, cx1 - ix1, iy1 - iy0));
                }
            }
            std::mem::swap(&mut pending, &mut next);
            if disjoint.len() + pending.len() > MAX_FRAME_DAMAGE_RECTS * 4 {
                overflow = true;
                break;
            }
        }

        if overflow {
            return coalesce_rows(&original, all_bbox);
        }
        disjoint.append(&mut pending);
    }

    if disjoint.len() > MAX_FRAME_DAMAGE_RECTS {
        // Over the engine's capacity. Reporting the bounding box of everything
        // would be correct but loses every bit of localization: two chrome
        // bands at the top and bottom of the output plus a handful of client
        // rects is the realistic shape, and its bounding box is the entire
        // output. Coalesce into row bands instead — every input pixel stays
        // covered, the set fits the capacity, and a scattered set costs a few
        // strips rather than a full repaint.
        coalesce_rows(&original, all_bbox)
    } else {
        disjoint
            .sort_unstable_by_key(|rect| (rect.origin.y, rect.origin.x, rect.size.h, rect.size.w));
        disjoint
    }
}

/// Reduce an over-capacity damage set to row bands that still cover it.
///
/// The set must respect the engine's capacity, and it must never lose a pixel —
/// so the only freedom is *how* the covered area is grouped. A single bounding
/// box is the degenerate grouping: correct, and worthless, because the union of
/// a top chrome band and a bottom dock is the whole output. Grouping by row
/// band keeps the vertical separation that makes two unrelated regions
/// unrelated, and bounds the result by the number of distinct rows touched.
///
/// Rows are bucketed only when the natural count exceeds the capacity: two
/// damage rects on the same row join one band, and a band is exactly the union
/// of the rects assigned to it, so coverage is exact by construction.
fn coalesce_rows(input: &[Rect], all_bbox: Option<Rect>) -> Vec<Rect> {
    let mut rects: Vec<Rect> = input
        .iter()
        .copied()
        .filter(|rect| !rect.is_empty())
        .collect();
    if rects.is_empty() {
        return all_bbox.into_iter().collect();
    }
    // One band per distinct row span. Bucketing merges rows that merely
    // overlap, which is what confines the result to the capacity without
    // collapsing distinct *areas* together.
    rects.sort_unstable_by_key(|rect| (rect.origin.y, rect.origin.x));

    // The natural count is the number of rows already merged pairwise; if that
    // fits, it is the exact answer and no bucketing is needed.
    let mut bands: Vec<Rect> = Vec::new();
    for rect in rects {
        // A rect joins *every* band it overlaps vertically, and the merged band
        // spans both. Testing only the most recent band drops a rect that
        // reaches one opened earlier (rows 0..4 is still open when rows 2..6
        // arrives), which silently loses coverage.
        let mut merged = rect;
        let mut index = 0;
        while index < bands.len() {
            let band = bands[index];
            let current = merged;
            let overlaps = band.origin.y < current.origin.y.saturating_add(current.size.h)
                && current.origin.y < band.origin.y.saturating_add(band.size.h);
            if overlaps {
                let x0 = band.origin.x.min(current.origin.x);
                let y0 = band.origin.y.min(current.origin.y);
                let x1 = band
                    .origin
                    .x
                    .saturating_add(band.size.w)
                    .max(current.origin.x.saturating_add(current.size.w));
                let y1 = band
                    .origin
                    .y
                    .saturating_add(band.size.h)
                    .max(current.origin.y.saturating_add(current.size.h));
                merged = Rect::new(x0, y0, x1 - x0, y1 - y0);
                bands.remove(index);
            } else {
                index += 1;
            }
        }
        bands.push(merged);
    }
    bands.sort_unstable_by_key(|rect| (rect.origin.y, rect.origin.x));
    if bands.len() <= MAX_FRAME_DAMAGE_RECTS {
        return bands;
    }

    // Still over capacity: bucket the rows into equal-count groups. Each group
    // is the union of its members, so coverage remains exact.
    let per_band = bands.len().div_ceil(MAX_FRAME_DAMAGE_RECTS);
    let mut out: Vec<Rect> = Vec::with_capacity(MAX_FRAME_DAMAGE_RECTS);
    for chunk in bands.chunks(per_band) {
        let Some(first) = chunk.first() else { continue };
        let mut union = *first;
        for rect in &chunk[1..] {
            let x0 = union.origin.x.min(rect.origin.x);
            let y0 = union.origin.y.min(rect.origin.y);
            let x1 = union
                .origin
                .x
                .saturating_add(union.size.w)
                .max(rect.origin.x.saturating_add(rect.size.w));
            let y1 = union
                .origin
                .y
                .saturating_add(union.size.h)
                .max(rect.origin.y.saturating_add(rect.size.h));
            union = Rect::new(x0, y0, x1 - x0, y1 - y0);
        }
        out.push(union);
    }
    out
}

/// What one frame's damage assessment concluded.
///
/// There is deliberately one repaint verdict rather than one per consumer.
/// The split that used to live here (`output` vs `backdrop_source`) existed so
/// a Dock hover or a clock tick could not force a re-capture and re-blur of
/// unchanged client pixels. Chrome draws no material at all any more
/// ([ADR-0213](../../../docs/adr/0213-flat-chrome-and-removal-of-the-status-hud.md)),
/// so there is no capture to invalidate: `backdrop_source` was written every
/// frame and read by nobody. Keeping a second damage axis that nothing consumes
/// is a standing invitation for the next reader to believe a backdrop cache
/// still exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssessedFrameDamage {
    /// The current frame's delta, in physical output pixels. This is the input
    /// to gfx's epoch ledger; it is not the repaint scope and not the KMS
    /// scanout hint (both are derived by the engine).
    pub output: FrameDamage,
    /// The current frame's delta for the Primary plane alone, excluding
    /// in-place buffer updates of an active KMS overlay surface (ADR-0268).
    /// When this is `FrameDamage::None` and `overlay_buffer_changed` is `true`,
    /// the compositor can take the zero-GPU overlay-only commit fast path.
    pub primary_output: FrameDamage,
    /// True when any currently active KMS overlay/underlay surface committed a
    /// new buffer generation without moving or resizing (ADR-0268, ADR-0291).
    pub overlay_buffer_changed: bool,
    /// Exact resource ids of the offloaded overlay/underlay surfaces whose
    /// buffer generation advanced in place this frame (ADR-0291). Allows
    /// multi-output steady-state commits to swap only the outputs whose
    /// offloaded surface actually changed.
    pub changed_overlay_surfaces: Vec<usize>,
    /// Resource ids of the client surfaces this assessment sampled. The
    /// presented frame consumes exactly these surfaces' damage baselines, so
    /// they — and only they — may be marked presented after a successful
    /// submission (`[INV-ARCH-70]`). A surface the frame never sampled
    /// (hidden workspace, fully occluded, minimized) must keep its latched
    /// `wl_buffer` releasable immediately rather than deferring it to vblank.
    pub sampled_surface_ids: Vec<usize>,
}

/// Client-damage split separating an active offloaded overlay surface's
/// in-place buffer commits from Primary-plane damage (ADR-0268).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitClientDamage {
    pub total: ClientDamage,
    pub primary_only: ClientDamage,
    pub overlay_buffer_changed: bool,
    pub changed_overlay_surfaces: Vec<usize>,
}

#[derive(Debug, Clone, Copy)]
pub struct DamageAssessment {
    pub had_input: bool,
    /// `had_input` came from pointer motion alone (no buttons, keys, or
    /// touch). Pointer motion is the one input class whose visual effect is
    /// exactly the cursor sprite plus the chrome band it hovers, so the
    /// assessment can degrade its repaint to those regions instead of a
    /// full-output composite.
    pub input_pointer_only: bool,
    pub session_locked: bool,
    pub cursor_hidden: bool,
    pub cursor_shape: u32,
    pub software_cursor: bool,
    /// Current cursor position in output-logical coordinates.
    pub cursor_position: (f32, f32),
    /// Largest cursor sprite edge in logical pixels for the active theme and
    /// scale (hotspot included).
    pub cursor_extent: f32,
    pub scale: f32,
    pub physical_size: (u32, u32),
}

pub fn union_frame_damage(left: FrameDamage, right: FrameDamage) -> FrameDamage {
    match (left, right) {
        (FrameDamage::Full, _) | (_, FrameDamage::Full) => FrameDamage::Full,
        (FrameDamage::None, FrameDamage::Area(rects))
        | (FrameDamage::Area(rects), FrameDamage::None) => FrameDamage::from_rects(rects),
        (FrameDamage::None, FrameDamage::None) => FrameDamage::None,
        (FrameDamage::Area(mut left), FrameDamage::Area(right)) => {
            left.extend(right);
            FrameDamage::from_rects(left)
        }
    }
}

impl FrameDamage {
    /// Convert to the engine's native damage verdict.
    ///
    /// gfx owns the per-image epoch ledger; the composition root supplies the
    /// current frame's change set and receives the exact repaint scope back.
    /// There is deliberately no second per-image vocabulary here.
    pub fn to_gfx_damage(&self) -> optics_gfx::Damage {
        match self {
            FrameDamage::None => optics_gfx::Damage::None,
            FrameDamage::Full => optics_gfx::Damage::Full,
            FrameDamage::Area(rects) => optics_gfx::Damage::Area(
                rects
                    .iter()
                    .map(|r| optics_gfx::CanvasRenderArea {
                        x: r.origin.x as f32,
                        y: r.origin.y as f32,
                        width: r.size.w.max(0) as f32,
                        height: r.size.h.max(0) as f32,
                    })
                    .collect(),
            ),
        }
    }

    /// Resolve the scope of a pass that will actually be recorded. An empty
    /// canvas scope clears and draws the full destination. A skipped frame
    /// never takes this path and contributes no pixels to telemetry.
    pub fn for_canvas_repaint(scope: optics_gfx::Damage) -> Self {
        match Self::from_gfx_damage(scope) {
            Self::None => Self::Full,
            other => other,
        }
    }

    /// Convert an engine verdict into the compositor's value type.
    ///
    /// gfx rectangles are physical-pixel floats; the compositor's damage is
    /// integer pixel authority, so map outward to avoid stranding a partially
    /// covered edge pixel.
    pub fn from_gfx_damage(damage: optics_gfx::Damage) -> Self {
        match damage {
            optics_gfx::Damage::None => FrameDamage::None,
            optics_gfx::Damage::Full => FrameDamage::Full,
            optics_gfx::Damage::Area(areas) => {
                let rects: Vec<Rect> = areas
                    .into_iter()
                    .filter_map(|a| {
                        let x0 = a.x.floor() as i32;
                        let y0 = a.y.floor() as i32;
                        let x1 = (a.x + a.width).ceil() as i32;
                        let y1 = (a.y + a.height).ceil() as i32;
                        (x1 > x0 && y1 > y0).then(|| Rect::new(x0, y0, x1 - x0, y1 - y0))
                    })
                    .collect();
                FrameDamage::from_rects(rects)
            }
        }
    }
}

/// Damage contributed by client surface commits, in compositor logical
/// coordinates. `Area` preserves the *list* of disjoint dirty rectangles so
/// unrelated regions (a video window and a clock tick) are not unioned into
/// one spanning rect before reaching the KMS hint.
///
/// There is no `Full` tier. A surface commit is always expressible as
/// rectangles because [ADR-0203] maps it through `SurfacePlacement`; the only
/// way a commit damages everything is a surface that occupies everything, and
/// that arrives as a full-output `Area` rect. Keeping an unreachable `Full`
/// variant would let a future caller reintroduce the blanket repaint without
/// noticing.
///
/// [ADR-0203]: ../../../../docs/adr/0203-damage-is-a-placement-mapped-rectangle.md
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClientDamage {
    None,
    Area(Vec<Rect>),
}

impl ClientDamage {
    /// Map logical damage rectangles onto the physical framebuffer. Each
    /// logical rect is mapped independently, preserving disjoint regions for
    /// the KMS hint. Rectangles outside the visible framebuffer contribute no
    /// pixels and are discarded without degrading the whole frame to Full.
    /// Only invalid coordinate systems (non-finite or non-positive scale, or
    /// zero-sized physical target) degrade to `FrameDamage::Full`.
    pub fn into_frame_damage(self, scale: f32, physical_size: (u32, u32)) -> FrameDamage {
        if !scale.is_finite() || scale <= 0.0 || physical_size.0 == 0 || physical_size.1 == 0 {
            return FrameDamage::Full;
        }
        match self {
            ClientDamage::None => FrameDamage::None,
            ClientDamage::Area(logical) => {
                let mut physical = Vec::with_capacity(logical.len());
                for rect in logical {
                    if let Some(p) = logical_to_physical(rect, scale, physical_size) {
                        physical.push(p);
                    }
                }
                if physical.is_empty() {
                    FrameDamage::None
                } else {
                    FrameDamage::from_rects(physical)
                }
            }
        }
    }
}

/// One presentation-visible client surface, narrowed to the fields the
/// damage baseline diff consumes. The composition root feeds
/// `SurfacePixels`/`SurfaceDmabuf` frame lists (SHM, dma-buf, overlay, and
/// lock surfaces) through this seam; the tracker never sees engine handles
/// or pixel buffers.
pub trait SurfaceDamageFrame {
    fn id(&self) -> usize;
    fn generation(&self) -> u64;
    /// Surface-local logical damage rectangles since the last commit. An
    /// empty list with `damage_full == false` means no visible change.
    fn damage(&self) -> &[Rect];
    /// The explicit whole-surface verdict. This is never inferred from an
    /// empty rectangle list.
    fn damage_full(&self) -> bool;
    /// Where this surface's buffer lands on the output this frame.
    fn placement(&self) -> SurfacePlacement;
}

impl SurfaceDamageFrame for SurfacePixels<'_> {
    fn id(&self) -> usize {
        self.id
    }
    fn generation(&self) -> u64 {
        self.generation
    }
    fn damage(&self) -> &[Rect] {
        self.damage
    }
    fn damage_full(&self) -> bool {
        self.damage_full
    }
    fn placement(&self) -> SurfacePlacement {
        let mut placement = SurfacePlacement::resolve(&self.geometry, self.width, self.height);
        if self.window.is_none() {
            placement.paint_clip = self.geometry.output_clip;
        }
        placement
    }
}

impl SurfaceDamageFrame for SurfaceDmabuf {
    fn id(&self) -> usize {
        self.id
    }
    fn generation(&self) -> u64 {
        self.generation
    }
    fn damage(&self) -> &[Rect] {
        &self.damage
    }
    fn damage_full(&self) -> bool {
        self.damage_full
    }
    fn placement(&self) -> SurfacePlacement {
        let mut placement = SurfacePlacement::resolve(&self.geometry, self.width, self.height);
        if self.window.is_none() {
            placement.paint_clip = self.geometry.output_clip;
        }
        placement
    }
}

/// Per-surface state as of the previous damage assessment. The placement
/// belongs in the baseline alongside content generation: moving, resizing, or
/// re-viewporting a surface exposes its old pixels even when the buffer itself
/// did not change.
#[derive(Clone, Copy)]
struct SurfaceDamageBaseline {
    layer: Option<occlusion::Layer>,
    generation: u64,
    placement: SurfacePlacement,
}

/// Where one surface's stable surface-local logical coordinate space lands on
/// the output.
///
/// Every damage rectangle the compositor receives — `wl_surface.damage`, or
/// `wl_surface.damage_buffer` after its commit-time conversion — lives in this
/// space. `wp_viewport` has already determined the surface's size: the source
/// crop selects buffer pixels, and the destination (or source size) *is* the
/// surface extent. Damage therefore maps to output pixels one-for-one, except
/// for an in-flight transition that temporarily draws the same content at a
/// different size.
///
/// The source rectangle is retained as placement identity: a viewport crop
/// change alters which buffer pixels are visible even when the destination
/// extent is unchanged, so it must invalidate the damage baseline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SurfacePlacement {
    /// Output-logical origin the visible content is drawn at.
    pub origin: tessera_primitives::Point,
    /// Source rectangle sampled by the renderer, in surface-local logical
    /// coordinates (after buffer transform/scale, before viewport crop).
    pub source: Rect,
    /// Stable surface-local logical extent: the coordinate space damage
    /// rectangles are expressed in.
    pub surface_extent: (i32, i32),
    /// Extent the visible content is drawn at on the output: an in-flight
    /// transition's interpolated size, else the surface extent.
    pub dest_extent: (i32, i32),
    /// The output-logical clip applied when sampling a non-window surface.
    pub paint_clip: Option<Rect>,
}

impl SurfacePlacement {
    /// Resolve the placement the renderer will draw this frame with.
    ///
    /// Both texture paths use this placement directly. The desktop ownership
    /// query shares its logical extent and ignores transient size overrides.
    pub fn resolve(geometry: &SurfaceGeometry, width: i32, height: i32) -> Self {
        let source = geometry.surface_source(width, height);
        let surface_extent = geometry.surface_extent(width, height);
        let mut dest_extent = surface_extent;
        // An in-flight transition (ADR-0029) draws the texture at the
        // interpolated rect and overrides the viewport-derived size.
        if let Some(size) = geometry.transition_size {
            dest_extent = (size.w.max(1), size.h.max(1));
        }
        Self {
            origin: geometry.position,
            source,
            surface_extent,
            dest_extent,
            paint_clip: None,
        }
    }

    /// The output-logical rectangle this placement draws into.
    pub fn rect(&self) -> Rect {
        Rect::new(
            self.origin.x,
            self.origin.y,
            self.dest_extent.0,
            self.dest_extent.1,
        )
    }

    /// Map one surface-local damage rectangle onto the output. Outward
    /// rounding keeps every touched output pixel inside the damage. `None`
    /// means the rectangle reaches no visible surface pixel.
    ///
    /// Viewport scaling is deliberately absent here: the damage coordinate
    /// space is already the post-viewport surface extent. Only an in-flight
    /// transition changes the output scale.
    pub fn place(&self, surface_rect: Rect) -> Option<Rect> {
        if self.surface_extent.0 <= 0 || self.surface_extent.1 <= 0 {
            return None;
        }
        let clipped = surface_rect.intersect(Rect::new(
            0,
            0,
            self.surface_extent.0,
            self.surface_extent.1,
        ))?;
        let sx = self.dest_extent.0 as f64 / self.surface_extent.0 as f64;
        let sy = self.dest_extent.1 as f64 / self.surface_extent.1 as f64;
        let ox = self.origin.x as f64;
        let oy = self.origin.y as f64;
        let x0 = (ox + clipped.origin.x as f64 * sx).floor();
        let y0 = (oy + clipped.origin.y as f64 * sy).floor();
        let x1 = (ox + (clipped.origin.x as i64 + clipped.size.w as i64) as f64 * sx).ceil();
        let y1 = (oy + (clipped.origin.y as i64 + clipped.size.h as i64) as f64 * sy).ceil();
        let clamp_i32 = |value: f64| value.clamp(i32::MIN as f64, i32::MAX as f64) as i32;
        let (x0, y0, x1, y1) = (clamp_i32(x0), clamp_i32(y0), clamp_i32(x1), clamp_i32(y1));
        (x1 > x0 && y1 > y0).then(|| Rect::new(x0, y0, x1 - x0, y1 - y0))
    }

    /// Changed region(s) in compositor logical coordinates. The caller must
    /// supply the explicit `full` verdict rather than inferring it from an
    /// empty list: empty + not full means no visible change.
    pub fn place_damage(&self, damage: &[Rect], full: bool) -> Vec<Rect> {
        if full {
            return self.clipped(self.rect()).into_iter().collect();
        }
        damage
            .iter()
            .filter_map(|rect| self.clipped(self.place(*rect)?))
            .collect()
    }

    fn clipped(&self, rect: Rect) -> Option<Rect> {
        match self.paint_clip {
            Some(clip) => rect.intersect(clip),
            None => Some(rect),
        }
    }

    /// Visual bounds of this placement, inflated by the soft-shadow skirt the
    /// compositor draws around a window. Used whenever a surface's placement
    /// moves or disappears: the pixels it vacated must repaint too.
    pub fn bounds(&self) -> Rect {
        self.clipped(Rect::new(
            self.origin.x.saturating_sub(SURFACE_SHADOW_MARGIN),
            self.origin.y.saturating_sub(SURFACE_SHADOW_MARGIN),
            self.dest_extent.0.saturating_add(SURFACE_SHADOW_MARGIN * 2),
            self.dest_extent.1.saturating_add(SURFACE_SHADOW_MARGIN * 2),
        ))
        .unwrap_or_default()
    }
}

struct SurfaceDamageSample<'a> {
    assessment: u64,
    stack: &'a DesktopOcclusion,
    id: usize,
    generation: u64,
    damage: &'a [Rect],
    damage_full: bool,
    placement: SurfacePlacement,
}

fn union_bbox(bbox: &mut Option<Rect>, rect: Rect) {
    *bbox = Some(match *bbox {
        Some(b) => {
            let x0 = b.origin.x.min(rect.origin.x);
            let y0 = b.origin.y.min(rect.origin.y);
            let x1 = b
                .origin
                .x
                .saturating_add(b.size.w)
                .max(rect.origin.x.saturating_add(rect.size.w));
            let y1 = b
                .origin
                .y
                .saturating_add(b.size.h)
                .max(rect.origin.y.saturating_add(rect.size.h));
            Rect::new(x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0))
        }
        None => rect,
    });
}

/// Map a logical bounding box onto the physical framebuffer, rounding
/// outward and clamping to the physical extent. `None` means the mapping is
/// not trustworthy (bad scale/extent) and the caller must fall back to full
/// damage.
pub fn logical_to_physical(rect: Rect, scale: f32, physical: (u32, u32)) -> Option<Rect> {
    if !scale.is_finite() || scale <= 0.0 || physical.0 == 0 || physical.1 == 0 {
        return None;
    }
    let (pw, ph) = (physical.0 as f32, physical.1 as f32);
    let x0 = (rect.origin.x as f32 * scale).floor().clamp(0.0, pw);
    let y0 = (rect.origin.y as f32 * scale).floor().clamp(0.0, ph);
    let x1 = (rect.origin.x.saturating_add(rect.size.w) as f32 * scale)
        .ceil()
        .clamp(0.0, pw);
    let y1 = (rect.origin.y.saturating_add(rect.size.h) as f32 * scale)
        .ceil()
        .clamp(0.0, ph);
    (x1 > x0 && y1 > y0).then_some(Rect::new(
        x0 as i32,
        y0 as i32,
        (x1 - x0) as i32,
        (y1 - y0) as i32,
    ))
}

/// Map logical damage rectangles into a [`FrameDamage`]. Rectangles outside
/// the physical framebuffer contribute no pixels and are discarded without
/// degrading the whole frame to Full. Only an untrustworthy coordinate system
/// (non-finite or non-positive scale, or zero-sized physical target) degrades to
/// `FrameDamage::Full`.
pub fn logical_rects_to_frame(
    logical: Vec<Rect>,
    scale: f32,
    physical_size: (u32, u32),
) -> FrameDamage {
    if !scale.is_finite() || scale <= 0.0 || physical_size.0 == 0 || physical_size.1 == 0 {
        return FrameDamage::Full;
    }
    let mut physical = Vec::with_capacity(logical.len());
    for rect in logical {
        if let Some(mapped) = logical_to_physical(rect, scale, physical_size) {
            physical.push(mapped);
        }
    }
    if physical.is_empty() {
        FrameDamage::None
    } else {
        FrameDamage::from_rects(physical)
    }
}

/// Map one offscreen stream's own-tree logical damage onto its physical
/// target (ADR-0187). Each logical rect is shifted by `-origin` (the stream's
/// logical origin in the desktop layout) and then mapped to target pixels by
/// [`logical_rects_to_frame`]. This is the offscreen analogue of
/// [`ClientDamage::into_frame_damage`], which assumes logical `(0, 0)` maps to
/// the target origin — false for a window or virtual output that sits at a
/// non-zero desktop position.
pub fn offscreen_damage_to_target(
    damage: ClientDamage,
    origin: tessera_primitives::Point,
    scale: f32,
    physical_size: (u32, u32),
) -> FrameDamage {
    match damage {
        ClientDamage::None => FrameDamage::None,
        ClientDamage::Area(logical) => {
            let shifted: Vec<Rect> = logical
                .into_iter()
                .map(|rect| {
                    Rect::new(
                        rect.origin.x.saturating_sub(origin.x),
                        rect.origin.y.saturating_sub(origin.y),
                        rect.size.w,
                        rect.size.h,
                    )
                })
                .collect();
            logical_rects_to_frame(shifted, scale, physical_size)
        }
    }
}

/// The damage scope of one output pass, clamped to the framebuffer it will be
/// drawn into.
///
/// This is the whole-set counterpart of the old single-rectangle helper, and it
/// preserves the list for the same reason the producer emits one: the bounding
/// box of a top HUD band and a bottom dock is the entire output, so collapsing a
/// set to a box before the pass sees it destroys the localisation the damage
/// pipeline exists to carry [ADR-0203], [ADR-0149].
///
/// Vulkan's dynamic `renderArea` must be fully inside the attachment: both gfx
/// backends reject a scope naming no pixel of the target, and canvas.c degrades a
/// set above `optics_gfx::OPTICS_GFX_DAMAGE_CAPACITY` to a full-extent pass. A damage rect
/// reaching the output pass is usually clamped already, but three sources can
/// still hand out a rect that is not:
///
/// * a fully off-screen surface maps to a rect outside the framebuffer,
/// * an `i32`-domain damage rect widened by [`SurfacePlacement`] saturation can
///   exceed the framebuffer extent,
/// * a window straddling the right/bottom edge while its ring-slot history
///   still holds the pre-clamp rect.
///
/// Handing the backend a rejected scope is not a harmless no-op: the pass fails
/// to begin and the frame loses its chrome (the `shell chrome render failed:
/// Render(OPTICS_GFX_ERROR_INVALID_ARGUMENT)` symptom). Clamping each rectangle here,
/// and answering *empty* — which gfx reads as a full-destination pass — when
/// nothing usable survives, keeps the failure in the damage domain where it
/// belongs.
pub fn frame_damage_scope(
    repaint: &FrameDamage,
    physical_size: (u32, u32),
) -> Vec<optics_gfx::CanvasRenderArea> {
    let Some(rects) = repaint.area_rects() else {
        /* `Full` (and `None`) both mean "the whole destination": an empty scope
         * is exactly that, and gfx already interprets it that way. */
        return Vec::new();
    };
    let mut scope: Vec<optics_gfx::CanvasRenderArea> = Vec::with_capacity(rects.len());
    for rect in rects {
        if let Some(area) = clamp_render_area(*rect, physical_size.0, physical_size.1) {
            scope.push(area);
        }
    }
    /* Every named region fell outside the framebuffer. The pass still has to
     * cover something, so fall back to the full destination rather than an empty
     * scope that would be indistinguishable from `Full` arriving by accident. */
    if scope.is_empty() && !rects.is_empty() {
        scope.push(optics_gfx::CanvasRenderArea {
            x: 0.0,
            y: 0.0,
            width: physical_size.0 as f32,
            height: physical_size.1 as f32,
        });
    }
    scope
}

/// Intersect one physical rect with the framebuffer and express it as a
/// `CanvasRenderArea`. `None` means "no usable area" — either the rect reaches
/// no framebuffer pixel, or it degenerates in one dimension (which Vulkan would
/// reject, and which visually means "nothing to draw").
fn clamp_render_area(rect: Rect, max_w: u32, max_h: u32) -> Option<optics_gfx::CanvasRenderArea> {
    if rect.is_empty() {
        return None;
    }
    let x0 = rect.origin.x.max(0).min(max_w as i32) as i64;
    let y0 = rect.origin.y.max(0).min(max_h as i32) as i64;
    let x1 = (rect.origin.x as i64 + rect.size.w as i64).min(max_w as i64);
    let y1 = (rect.origin.y as i64 + rect.size.h as i64).min(max_h as i64);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some(optics_gfx::CanvasRenderArea {
        x: x0 as f32,
        y: y0 as f32,
        width: (x1 - x0) as f32,
        height: (y1 - y0) as f32,
    })
}

const SURFACE_SHADOW_MARGIN: i32 = 48;

/// Record one visible surface into the placement+generation diff, pushing the
/// output-logical rectangles it dirties into `rects`.
///
/// There is deliberately no "this surface forces a full repaint" return value.
/// Every surface-local rectangle is expressible on the output through
/// [`SurfacePlacement`], and a surface whose placement collapses contributes no
/// damage instead. A `bool` here would be a standing invitation to reintroduce
/// the full-repaint verdict [ADR-0203] deleted.
///
/// [ADR-0203]: ../../../../docs/adr/0203-damage-is-a-placement-mapped-rectangle.md
fn accumulate_surface(
    old: &std::collections::HashMap<usize, SurfaceDamageBaseline>,
    new: &mut std::collections::HashMap<usize, SurfaceDamageBaseline>,
    sample: SurfaceDamageSample<'_>,
    total_rects: &mut Vec<Rect>,
    primary_rects: &mut Vec<Rect>,
    offloaded_surface_ids: &[usize],
    changed_overlay_surfaces: &mut Vec<usize>,
) {
    let SurfaceDamageSample {
        assessment,
        stack,
        id,
        generation,
        damage,
        damage_full,
        placement,
    } = sample;
    let previous = old.get(&id).copied();
    let layer = stack.layer(id);
    new.insert(
        id,
        SurfaceDamageBaseline {
            layer,
            generation,
            placement,
        },
    );
    let Some(previous) = previous else {
        // A newly appeared surface: dirty its own visual bounds on both planes.
        let bounds = placement.bounds();
        total_rects.push(bounds);
        primary_rects.push(bounds);
        return;
    };

    // A restack or loss of opacity can expose previously suppressed updates
    // even when no buffer or geometry changed. Never cull structural damage.
    if previous.placement != placement || previous.layer != layer {
        // The surface moved, resized, re-viewport'd, or changed transition
        // extent. Repaint both the rect it vacated and the one it now covers.
        // Each is the surface's *visual footprint*, not its buffer rectangle:
        // `bounds()` includes the compositor-drawn shadow skirt. Using
        // `placement.rect()` for the new position left the leading edge of a
        // moving floating window's shadow outside the damage scope.
        let prev_bounds = previous.placement.bounds();
        let next_bounds = placement.bounds();
        total_rects.push(prev_bounds);
        total_rects.push(next_bounds);
        primary_rects.push(prev_bounds);
        primary_rects.push(next_bounds);
        return;
    }

    if previous.generation != generation {
        let placed = placement.place_damage(damage, damage_full);
        if offloaded_surface_ids.contains(&id) {
            if !changed_overlay_surfaces.contains(&id) {
                changed_overlay_surfaces.push(id);
            }
            total_rects.extend(placed);
        } else {
            let trace = log::log_enabled!(target: "tessera.damage.assess", log::Level::Trace);
            let area = |rects: &[Rect]| {
                rects
                    .iter()
                    .map(|r| i64::from(r.size.w) * i64::from(r.size.h))
                    .fold(0i64, i64::saturating_add)
            };
            let submitted = trace.then(|| area(&placed));
            let placed = stack.visible(layer, placed);
            if let Some(submitted) = submitted {
                log::trace!(target: "tessera.damage.assess",
                    "metric=damage.visibility assessment={assessment} id={id} generation={generation} submitted_area={submitted} visible_area={}", area(&placed));
            }
            total_rects.extend(placed.iter().copied());
            primary_rects.extend(placed);
        }
    }
}

/// Double-buffered per-surface generation baseline for the client-damage
/// pass. Owns the baseline maps so the per-frame diff never freshly
/// heap-allocates: the maps swap in place and the now-old one is cleared and
/// refilled.
///
/// The composition root feeds every presentation-visible surface frame per
/// frame — SHM and dma-buf toplevels, overlays (including the client cursor
/// surface), and lock surfaces — through [`Self::assess`] or
/// [`Self::assess_with_overlay_split`].
#[derive(Default)]
pub struct ClientDamageTracker {
    sequence: u64,
    last: std::collections::HashMap<usize, SurfaceDamageBaseline>,
    scratch: std::collections::HashMap<usize, SurfaceDamageBaseline>,
}

impl ClientDamageTracker {
    /// Process-local correlation key for this desktop's latest assessment.
    /// One assessment can feed multiple outputs or produce no submission.
    pub fn assessment_sequence(&self) -> u64 {
        self.sequence
    }

    /// Complete painted bounds of the most recently assessed visible surfaces,
    /// including unchanged ones. A prepainted background contains none of them.
    pub fn visible_bounds(&self) -> impl Iterator<Item = Rect> + '_ {
        self.last.values().map(|entry| entry.placement.bounds())
    }

    /// Damage from client surface commits since the previous assessment,
    /// tracked by the per-surface content generations the renderer already
    /// uses for texture-upload gating.
    pub fn assess<'f>(
        &mut self,
        frames: impl IntoIterator<Item = &'f dyn SurfaceDamageFrame>,
    ) -> ClientDamage {
        self.assess_with_overlay_split(frames, &[]).total
    }

    /// Assess client damage while separating in-place buffer updates of any
    /// active KMS overlay/underlay surfaces from Primary-plane damage
    /// (ADR-0268, ADR-0291).
    ///
    /// Every surface's baseline advances in lockstep — including offloaded
    /// surfaces — so falling back to composition never starts from a stale
    /// generation.
    pub fn assess_with_overlay_split<'f>(
        &mut self,
        frames: impl IntoIterator<Item = &'f dyn SurfaceDamageFrame>,
        offloaded_surface_ids: &[usize],
    ) -> SplitClientDamage {
        self.assess_scene(frames, offloaded_surface_ids, &DesktopOcclusion::default())
    }

    /// Only stable desktop content deltas are eligible for occlusion. Other
    /// surfaces (shell, cursor, lock) have no rank in the desktop stack.
    pub fn assess_scene<'f>(
        &mut self,
        frames: impl IntoIterator<Item = &'f dyn SurfaceDamageFrame>,
        offloaded_surface_ids: &[usize],
        stack: &DesktopOcclusion,
    ) -> SplitClientDamage {
        self.sequence = self.sequence.wrapping_add(1);
        let assessment = self.sequence;
        // An underlay punches a transparent hole in Primary. Its visible
        // ordering cannot be used as a proof for an ordinary canvas.
        let empty = DesktopOcclusion::default();
        let stack = if offloaded_surface_ids.is_empty() {
            stack
        } else {
            &empty
        };
        // Swap in place instead of allocating a fresh HashMap every frame.
        std::mem::swap(&mut self.last, &mut self.scratch);
        let old = &self.scratch;
        let new = &mut self.last;
        new.clear();
        new.reserve(old.len());
        let mut total_rects: Vec<Rect> = Vec::new();
        let mut primary_rects: Vec<Rect> = Vec::new();
        let mut changed_overlay_surfaces: Vec<usize> = Vec::new();
        let mut surfaces = 0u64;

        for frame in frames {
            surfaces += 1;
            let sample = SurfaceDamageSample {
                assessment,
                stack,
                id: frame.id(),
                generation: frame.generation(),
                damage: frame.damage(),
                damage_full: frame.damage_full(),
                placement: frame.placement(),
            };
            if log::log_enabled!(target: "tessera.damage.assess", log::Level::Trace) {
                log::trace!(
                    target: "tessera.damage.assess",
                    "surface damage sample metric=damage.surface assessment={assessment} count=1 id={} generation={} damage_full={} damage_rects={} placement={:?}",
                    sample.id,
                    sample.generation,
                    sample.damage_full,
                    sample.damage.len(),
                    sample.placement,
                );
            }
            accumulate_surface(
                old,
                new,
                sample,
                &mut total_rects,
                &mut primary_rects,
                offloaded_surface_ids,
                &mut changed_overlay_surfaces,
            );
        }
        for (id, prev) in old {
            if !new.contains_key(id) {
                let bounds = prev.placement.bounds();
                total_rects.push(bounds);
                primary_rects.push(bounds);
            }
        }
        self.scratch.clear();

        let total = if total_rects.is_empty() {
            ClientDamage::None
        } else {
            ClientDamage::Area(total_rects)
        };
        let primary_only = if primary_rects.is_empty() {
            ClientDamage::None
        } else {
            ClientDamage::Area(primary_rects)
        };
        let overlay_buffer_changed = !changed_overlay_surfaces.is_empty();
        if log::log_enabled!(target: "tessera.damage.assess", log::Level::Trace) {
            let (rect_count, area) = match &total {
                ClientDamage::None => (0usize, 0i64),
                ClientDamage::Area(rects) => (
                    rects.len(),
                    rects
                        .iter()
                        .map(|r| (r.size.w.max(0) as i64) * (r.size.h.max(0) as i64))
                        .sum(),
                ),
            };
            log::trace!(
                target: "tessera.damage.assess",
                "client damage assessment metric=damage.assess assessment={assessment} count=1 surfaces={} rects={} area={} overlay_changed={}",
                surfaces,
                rect_count,
                area,
                overlay_buffer_changed,
            );
        }
        SplitClientDamage {
            total,
            primary_only,
            overlay_buffer_changed,
            changed_overlay_surfaces,
        }
    }
}

#[cfg(test)]
mod normalize_tests;
#[cfg(test)]
mod tests;
