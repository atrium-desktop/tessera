//! Shared geometry for live previews, navigation and input (ADR-0321, ADR-0322).
//! Project real window centers and reserve both preview and caption space.

mod session;
mod spatial;
pub use session::VistaLayout;

use tessera_desktop::window::{Window, WindowId};
use tessera_primitives::{Point, Rect, Size};

pub use tessera_desktop::layout::grid::fit;

pub const SLOT_GAP: i32 = 36;
pub const GRID_MARGIN: i32 = 48;
pub const LABEL_GAP: i32 = 10;
pub const LABEL_HEIGHT: i32 = 20;

pub const RAIL_TILE_W: i32 = 120;
pub const RAIL_MAX_TILE_H: i32 = 80;
pub const RAIL_GAP: i32 = 18;
pub const RAIL_PAD_Y: i32 = 12;

/// Vertical height reserved for the top workspace rail on `display`.
///
/// Sized to the output's aspect-fitted tile height plus top/bottom breathing
/// room so wide displays never waste vertical space above the window grid and
/// taller displays never shrink rail thumbnails unnecessarily.
pub fn rail_height(display: Rect) -> i32 {
    if display.is_empty() {
        return 0;
    }
    let tile_h = fit(Rect::new(0, 0, RAIL_TILE_W, RAIL_MAX_TILE_H), display.size)
        .size
        .h;
    tile_h + 2 * RAIL_PAD_Y
}

/// Width reserved for the Interaction Domain authority shelf along the right edge.
pub const INTERACTION_DOMAIN_SHELF_WIDTH: i32 = 188;
/// Height of one Interaction Domain transfer target.
pub const INTERACTION_DOMAIN_TILE_H: i32 = 74;
/// Gap between Interaction Domain targets.
pub const INTERACTION_DOMAIN_GAP: i32 = 12;

/// The area the thumbnail grid occupies within `display` (the full logical
/// output rect): the display minus the top rail when `rail` is set. Shared by
/// the compositor's thumbnail pass and the chrome's hit-testing so both
/// agree on every cell.
pub fn grid_area(display: Rect, rail: bool) -> Rect {
    grid_area_with_interaction_domain_shelf(display, rail, false)
}

/// Thumbnail area with independent workspace and Interaction Domain shelves. Keeping this
/// geometry in core lets the compositor's client-texture pass and the shell's
/// hit testing use exactly the same cells.
pub fn grid_area_with_interaction_domain_shelf(
    display: Rect,
    rail: bool,
    interaction_domain_shelf: bool,
) -> Rect {
    let top = if rail { rail_height(display) } else { 0 };
    let right = if interaction_domain_shelf {
        INTERACTION_DOMAIN_SHELF_WIDTH
    } else {
        0
    };
    Rect {
        origin: Point {
            x: display.origin.x,
            y: display.origin.y + top,
        },
        size: Size {
            w: (display.size.w - right).max(1),
            h: (display.size.h - top).max(1),
        },
    }
}

/// Workspace rail tile rects along the top edge, horizontally centered as a
/// block, in workspace order. Shared by the thumbnail pass and hit-testing.
pub fn rail(display: Rect, count: usize) -> Vec<Rect> {
    if count < 2 || display.is_empty() {
        return Vec::new();
    }
    let n = count as i32;
    let gap = RAIL_GAP.min(display.size.w / n / 4);
    let w = RAIL_TILE_W.min((display.size.w - (n + 1) * gap) / n).max(1);
    let band_h = rail_height(display);
    let size = fit(Rect::new(0, 0, w, RAIL_MAX_TILE_H), display.size).size;
    let w = size.w;
    let h = size.h;
    let y = display.origin.y + (band_h - h) / 2;
    let x = display.origin.x + (display.size.w - n * w - (n - 1) * gap) / 2;
    (0..n)
        .map(|i| Rect::new(x + i * (w + gap), y, w, h))
        .collect()
}

/// Content area of a workspace rail tile (identical to `tile` since workspace
/// indices are overlaid directly onto unfocused thumbnails).
pub fn tile_content(tile: Rect) -> Rect {
    tile
}

pub fn interaction_domain_shelf(display: Rect, count: usize) -> Vec<Rect> {
    if count == 0 {
        return Vec::new();
    }
    let x =
        display.origin.x + display.size.w - INTERACTION_DOMAIN_SHELF_WIDTH + INTERACTION_DOMAIN_GAP;
    let w = INTERACTION_DOMAIN_SHELF_WIDTH - 2 * INTERACTION_DOMAIN_GAP;
    let total =
        count as i32 * INTERACTION_DOMAIN_TILE_H + (count as i32 - 1) * INTERACTION_DOMAIN_GAP;
    let mut y = display.origin.y + (display.size.h - total).max(INTERACTION_DOMAIN_GAP) / 2;
    (0..count)
        .map(|_| {
            let tile = Rect::new(x, y, w, INTERACTION_DOMAIN_TILE_H);
            y += INTERACTION_DOMAIN_TILE_H + INTERACTION_DOMAIN_GAP;
            tile
        })
        .collect()
}

/// Project both edges through the same source transform. Adjacent surfaces
/// share a rounded edge. Keep offscreen coordinates until raster clipping
/// so a partially visible client retains its original texture coordinates.
pub fn project_to_viewport(source: Rect, viewport: Rect, rect: Rect) -> Rect {
    if source.is_empty() || viewport.is_empty() || rect.is_empty() {
        return Rect::default();
    }
    let axis = |start: i32, length: i32, base: i32, extent: i32, at: i32, pixels: i32| {
        let scale = f64::from(pixels) / f64::from(extent);
        let offset = f64::from(start) - f64::from(base);
        let a = (offset * scale).round();
        let b = ((offset + f64::from(length)) * scale).round();
        ((f64::from(at) + a) as i32, (b - a) as i32)
    };
    let (x, w) = axis(
        rect.origin.x,
        rect.size.w,
        source.origin.x,
        source.size.w,
        viewport.origin.x,
        viewport.size.w,
    );
    let (y, h) = axis(
        rect.origin.y,
        rect.size.h,
        source.origin.y,
        source.size.h,
        viewport.origin.y,
        viewport.size.h,
    );
    Rect::new(x, y, w, h)
}

fn center(rect: Rect) -> (i32, i32) {
    (
        rect.origin.x + rect.size.w / 2,
        rect.origin.y + rect.size.h / 2,
    )
}

/// Cardinal direction for 2D keyboard navigation across tiled vista cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavDirection {
    Left,
    Right,
    Up,
    Down,
}

/// Keep keyboard destinations stable while pointer hits track the painted frame.
pub struct PreviewCell {
    pub target: Rect,
    pub visible: Rect,
}

impl PreviewCell {
    /// Include the caption only while the chrome paints it.
    pub fn hit_rect(&self, caption_visible: bool) -> Rect {
        let mut rect = self.visible;
        if caption_visible {
            rect.size.h += LABEL_GAP + LABEL_HEIGHT;
        }
        rect
    }
}

/// The display is the source coordinate system. Shelves and margins only
/// reduce the destination, never the screen against which offsets are measured.
fn mission_control_layout(
    display: Rect,
    area: Rect,
    windows: &[(WindowId, Rect)],
) -> Vec<(WindowId, Rect)> {
    let n = windows.len();
    if n == 0 || area.size.w <= 0 || area.size.h <= 0 {
        return Vec::new();
    }
    let mx = (area.size.w / 18).min(112);
    let my = (area.size.h / 16).min(GRID_MARGIN);
    let width = area.size.w - 2 * mx;
    let height = area.size.h - 2 * my;
    let frame = Rect::new(area.origin.x + mx, area.origin.y + my, width, height);
    let cells = if let Some(cells) = spatial::solve(display, frame, windows) {
        // Bound the readability cost of long collinear chains. Most layouts
        // can skip packing. Cauchy-Schwarz bounds the score by frame area,
        // and rows cannot enlarge a client beyond its native size.
        const MIN_RELATIVE_EXTENT: f64 = 0.80;
        let limit = cells.iter().map(|r| visual_extent(*r)).sum::<f64>() / MIN_RELATIVE_EXTENT;
        let upper = (n as f64 * f64::from(width) * f64::from(height)).sqrt();
        if limit < upper
            && limit < windows.iter().map(|(_, r)| visual_extent(*r)).sum::<f64>()
            && let (packed, score) = packed_rows(display, frame, windows)
            && score > limit
        {
            packed
        } else {
            cells
        }
    } else {
        packed_rows(display, frame, windows).0
    };
    windows
        .iter()
        .zip(cells)
        .map(|((id, _), r)| (*id, r))
        .collect()
}

fn visual_extent(rect: Rect) -> f64 {
    (f64::from(rect.size.w) * f64::from(rect.size.h)).sqrt()
}

/// A bounded fallback for coincident anchors, dense sets and poor fits.
fn packed_rows(display: Rect, area: Rect, windows: &[(WindowId, Rect)]) -> (Vec<Rect>, f64) {
    let n = windows.len();
    let width = area.size.w;
    let height = area.size.h;
    let ratios: Vec<_> = windows
        .iter()
        .map(|(_, r)| r.size.w.max(1) as f32 / r.size.h.max(1) as f32)
        .collect();
    let mut order: Vec<_> = (0..n).collect();
    order.sort_by_key(|&i| {
        let (x, y) = center(windows[i].1);
        (y, x, windows[i].0.0)
    });
    let coincident = windows
        .iter()
        .all(|(_, r)| center(*r) == center(windows[0].1));
    let mut best = Vec::new();
    let mut best_score = 0.0;
    let caption = LABEL_HEIGHT + LABEL_GAP;
    for count in 1..=n.min(12) {
        let k = count as i32;
        let gap_y = SLOT_GAP.min(height / k / 5);
        let available = height - k * caption - (k - 1) * gap_y;
        if available < k && count > 1 {
            break;
        }
        let mut rows = partition_rows(&order, &ratios, count);
        // Aspect balancing must leave at least one pixel per client.
        if rows.iter().any(|row| row.len() > width as usize) {
            rows = (0..count)
                .map(|i| order[i * n / count..(i + 1) * n / count].to_vec())
                .collect();
        }
        let mut metrics = Vec::with_capacity(count);
        for row in &mut rows {
            row.sort_by_key(|&i| (center(windows[i].1).0, windows[i].0.0));
            let len = row.len() as i32;
            let gap = SLOT_GAP.min(width / len / 5);
            let sum: f32 = row.iter().map(|&i| ratios[i]).sum();
            let native = row
                .iter()
                .map(|&i| windows[i].1.size.h)
                .max()
                .unwrap_or(1)
                .max(1);
            let room = (width - gap * (len - 1)) as f32;
            let mut h = (room / sum).min(native as f32);
            // Redistribute unused width once when short utility windows cap out.
            let mut flexible = 0.0;
            let mut fixed = 0.0;
            for &i in row.iter() {
                if windows[i].1.size.h as f32 <= h {
                    fixed += windows[i].1.size.w.max(1) as f32;
                } else {
                    flexible += ratios[i];
                }
            }
            if flexible > 0.0 {
                h = h.max((room - fixed) / flexible).min(native as f32);
            }
            metrics.push((gap, h));
        }
        // Bound the dominance of sparse rows. Scale all rows together when
        // the output height is the limiting dimension.
        let cap = 1.25 * available.max(k) as f32 / k as f32;
        let ideal: f32 = metrics.iter().map(|(_, h)| h.min(cap)).sum();
        let scale = (available.max(k) as f32 / ideal).min(1.0);
        let mut placed = vec![Rect::new(0, 0, 1, 1); n];
        let mut used = 0;
        let mut score = 0.0;
        for (row, (gap, h)) in rows.iter().zip(metrics) {
            // Quantize each dimension independently. Reconstructing width
            // from a rounded height can make a panorama wider than the frame.
            let row_height = h.min(cap) * scale;
            let rh = row_height.floor().max(1.0) as i32;
            let mut span = 0;
            for (index, &i) in row.iter().enumerate() {
                let size = windows[i].1.size;
                let h = rh.min(size.h.max(1));
                // Leave a pixel plus the gap for each remaining client.
                let remaining = (row.len() - index - 1) as i32;
                let budget = width - span - remaining * (gap + 1);
                let w =
                    ((ratios[i] * row_height).floor() as i32).clamp(1, size.w.min(budget).max(1));
                placed[i] = Rect::new(span, used + rh - h, w, h);
                span += w + gap;
                // Linear visual extent avoids rewarding a single huge preview.
                score += visual_extent(placed[i]);
            }
            // Distribute unused horizontal space monotonically in source
            // order. Identical anchors carry no direction, so center them.
            let free = (width - span + gap).max(0);
            for &i in row {
                let (cx, _) = center(windows[i].1);
                let offset = if coincident {
                    free / 2
                } else {
                    ((cx - display.origin.x) as f64 / display.size.w.max(1) as f64 * free as f64)
                        .round()
                        .clamp(0.0, free as f64) as i32
                };
                placed[i].origin.x += area.origin.x + offset;
            }
            used += rh + caption + gap_y;
        }
        if n.div_ceil(count) > width as usize {
            // Keep the least crowded candidate until a feasible one exists.
            score = -(n.div_ceil(count) as f64);
        }
        if best.is_empty() || score > best_score {
            best_score = score;
            let top = area.origin.y + (area.size.h - used + gap_y).max(0) / 2;
            // Keep the source elevation within each band. Spend at most
            // half the inter-band gap, leaving captions clear on both sides.
            for row in &rows {
                let elevation = |&i: &usize| center(windows[i].1).1;
                let (Some(min), Some(max)) = (
                    row.iter().map(elevation).min(),
                    row.iter().map(elevation).max(),
                ) else {
                    continue;
                };
                let (min, max) = (min as f64, max as f64);
                let mean = (min + max) * 0.5;
                let projection = (height as f64 / display.size.h.max(1) as f64)
                    .min((gap_y / 2) as f64 / (max - min).max(1.0));
                for &i in row {
                    let dy = (elevation(&i) as f64 - mean) * projection;
                    let r = &mut placed[i];
                    let y = top + r.origin.y + dy.round() as i32;
                    r.origin.y = y.clamp(
                        area.origin.y,
                        area.origin.y + (height - caption - r.size.h).max(0),
                    );
                }
            }
            best = placed;
        }
    }
    (best, best_score)
}

/// Divide the source order by remaining aspect weight. Recompute the
/// average after every cut so rounding never accumulates in the final band.
fn partition_rows(order: &[usize], ratios: &[f32], row_count: usize) -> Vec<Vec<usize>> {
    let mut weight: f64 = ratios.iter().copied().map(f64::from).sum();
    let mut rest = order;
    let mut rows = Vec::with_capacity(row_count);
    for remaining in (2..=row_count).rev() {
        let target = weight / remaining as f64;
        let mut used = f64::from(ratios[rest[0]]);
        let mut cut = 1;
        while rest.len() - cut >= remaining {
            let next = f64::from(ratios[rest[cut]]);
            if used + next * 0.5 > target {
                break;
            }
            used += next;
            cut += 1;
        }
        rows.push(rest[..cut].to_vec());
        rest = &rest[cut..];
        weight -= used;
    }
    rows.push(rest.to_vec());
    rows
}

/// The thumbnail rect during the reveal fly-in when the target rect is already
/// aspect-fitted (e.g. from `mission_control_layout`): the window's real
/// geometry at `t = 0`, `target` at `t = 1`, linearly interpolated between.
pub fn animated_target(target: Rect, window: Rect, t: f32) -> Rect {
    if t >= 1.0 {
        return target;
    }
    lerp_rect(window, target, t)
}

/// Visual reading order (top-to-bottom rows, left-to-right within each row)
/// for `Tab` / `Shift+Tab` cycling across tiled cells.
pub fn reading_order(
    cells: &[(tessera_desktop::window::WindowId, Rect)],
) -> Vec<tessera_desktop::window::WindowId> {
    if cells.is_empty() {
        return Vec::new();
    }
    // Sort by top/center y first, then group items whose vertical spans
    // overlap significantly into visual rows and sort each row by center x.
    let mut indexed: Vec<(usize, Rect)> = cells
        .iter()
        .enumerate()
        .map(|(i, (_, r))| (i, *r))
        .collect();
    indexed.sort_by_key(|&(_, r)| (center(r).1, center(r).0));

    let mut rows: Vec<Vec<(usize, Rect)>> = Vec::new();
    for item in indexed {
        let (_, r) = item;
        let cy = center(r).1;
        let placed_in_row = rows.last_mut().and_then(|row| {
            let row_top = row.iter().map(|(_, rr)| rr.origin.y).min().unwrap_or(0);
            let row_bot = row
                .iter()
                .map(|(_, rr)| rr.origin.y + rr.size.h)
                .max()
                .unwrap_or(0);
            if cy >= row_top && cy <= row_bot {
                Some(row)
            } else {
                None
            }
        });
        if let Some(row) = placed_in_row {
            row.push(item);
        } else {
            rows.push(vec![item]);
        }
    }

    let mut out = Vec::with_capacity(cells.len());
    for mut row in rows {
        row.sort_by_key(|&(i, r)| (center(r).0, cells[i].0.0));
        for (i, _) in row {
            out.push(cells[i].0);
        }
    }
    out
}

/// Find the closest cell in `dir` from `current` using weighted 2D center
/// distance (preferring candidates aligned along the primary axis).
pub fn navigate_spatial(
    cells: &[(tessera_desktop::window::WindowId, Rect)],
    current: tessera_desktop::window::WindowId,
    dir: NavDirection,
) -> Option<tessera_desktop::window::WindowId> {
    let (_, cur_rect) = cells.iter().find(|(id, _)| *id == current)?;
    let (cx, cy) = center(*cur_rect);

    let mut best: Option<(tessera_desktop::window::WindowId, f32)> = None;
    for &(id, rect) in cells {
        if id == current {
            continue;
        }
        let (tx, ty) = center(rect);
        let (primary, perp) = match dir {
            NavDirection::Left => (cx - tx, (ty - cy).abs()),
            NavDirection::Right => (tx - cx, (ty - cy).abs()),
            NavDirection::Up => (cy - ty, (tx - cx).abs()),
            NavDirection::Down => (ty - cy, (tx - cx).abs()),
        };
        if primary <= 1 {
            continue;
        }
        let score = primary as f32 + 2.5 * perp as f32;
        if best.is_none_or(|(other, best_score)| {
            score < best_score || (score == best_score && id.0 < other.0)
        }) {
            best = Some((id, score));
        }
    }
    best.map(|(id, _)| id)
}

/// Linear interpolation between two rects, used by the vista fly-in to
/// move each thumbnail from the window's real geometry to its target cell.
fn lerp_rect(from: Rect, to: Rect, t: f32) -> Rect {
    let l = |a: i32, b: i32| (a as f32 + (b - a) as f32 * t).round() as i32;
    Rect::new(
        l(from.origin.x, to.origin.x),
        l(from.origin.y, to.origin.y),
        l(from.size.w, to.size.w).max(1),
        l(from.size.h, to.size.h).max(1),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_uses_the_whole_fitted_cell_and_shares_child_edges() {
        let window = Rect::new(40, -20, 320, 240);
        let cell = Rect::new(10, 20, 185, 138);
        assert_eq!(project_to_viewport(window, cell, window), cell);
        let left = project_to_viewport(window, cell, Rect::new(40, -20, 160, 240));
        let right = project_to_viewport(window, cell, Rect::new(200, -20, 160, 240));
        assert_eq!(left, Rect::new(10, 20, 93, 138));
        assert_eq!(right, Rect::new(103, 20, 92, 138));
    }

    #[test]
    fn rail_preserves_output_aspect_and_projects_global_edges() {
        for (w, h) in [(1200, 800), (1920, 1080), (800, 1200), (3440, 1440)] {
            let output = Rect::new(-500, 70, w, h);
            let tile = tile_content(rail(output, 2)[0]);
            assert_eq!(project_to_viewport(output, tile, output), tile);
            assert!((tile.size.w * h - tile.size.h * w).abs() <= w.max(h) / 2);
            let a = project_to_viewport(output, tile, Rect::new(-600, 70, 433, h));
            let b = project_to_viewport(output, tile, Rect::new(-167, 70, w - 333, h));
            assert!(a.origin.x < tile.origin.x);
            assert_eq!(a.origin.x + a.size.w, b.origin.x);
            assert_eq!(b.origin.x + b.size.w, tile.origin.x + tile.size.w);
        }
    }

    #[test]
    fn empty_and_degenerate_inputs() {
        assert!(
            mission_control_layout(Rect::new(0, 0, 800, 600), Rect::new(0, 0, 800, 600), &[])
                .is_empty()
        );
        assert!(
            mission_control_layout(
                Rect::new(0, 0, 800, 600),
                Rect::new(0, 0, 0, 600),
                &[(WindowId(1), Rect::new(0, 0, 320, 240))]
            )
            .is_empty()
        );
    }

    #[test]
    fn fit_preserves_aspect_and_centers() {
        let slot = Rect::new(100, 100, 400, 300);
        let wide = fit(slot, Size { w: 1600, h: 900 });
        assert_eq!(wide.size.w, 400);
        assert_eq!(wide.size.h, 225);
        assert_eq!(wide.origin.x, 100);
        assert_eq!(wide.origin.y, 100 + (300 - 225) / 2);

        let tall = fit(slot, Size { w: 900, h: 1600 });
        assert_eq!(tall.size.h, 300);
        assert_eq!(tall.size.w, 169);
        assert_eq!(tall.origin.x, 100 + (400 - 169) / 2);
        assert_eq!(tall.origin.y, 100);
    }

    #[test]
    fn fit_degenerate_content_gets_the_slot() {
        let slot = Rect::new(5, 6, 400, 300);
        assert_eq!(fit(slot, Size { w: 0, h: 0 }), slot);
    }

    #[test]
    fn grid_area_shaves_the_rail() {
        let display = Rect::new(0, 0, 1000, 700);
        let rh = rail_height(display);
        assert_eq!(grid_area(display, false), display);
        let with_rail = grid_area(display, true);
        assert_eq!(with_rail.origin.y, rh);
        assert_eq!(with_rail.size.w, 1000);
        assert_eq!(with_rail.size.h, 700 - rh);
        let with_both = grid_area_with_interaction_domain_shelf(display, true, true);
        assert_eq!(with_both.origin.y, rh);
        assert_eq!(with_both.size.w, 1000 - INTERACTION_DOMAIN_SHELF_WIDTH);
        assert_eq!(with_both.size.h, 700 - rh);
    }

    #[test]
    fn rail_height_adapts_to_display_aspect_without_wasting_space() {
        // 16:9 -> 120x68 tile + 24 padding = 92
        assert_eq!(rail_height(Rect::new(0, 0, 1920, 1080)), 92);
        // 21:9 ultrawide -> 120x50 tile + 24 padding = 74
        assert_eq!(rail_height(Rect::new(0, 0, 3440, 1440)), 74);
        // 16:10 -> 120x75 tile + 24 padding = 99
        assert_eq!(rail_height(Rect::new(0, 0, 1440, 900)), 99);
        // 3:2 -> 120x80 tile + 24 padding = 104
        assert_eq!(rail_height(Rect::new(0, 0, 1200, 800)), 104);
        // Portrait caps at RAIL_MAX_TILE_H + 2 * RAIL_PAD_Y = 104
        assert_eq!(rail_height(Rect::new(0, 0, 800, 1200)), 104);
    }

    #[test]
    fn rail_tiles_line_up_along_the_top() {
        for (w, h) in [(1920, 1080), (1440, 900), (1200, 800), (3440, 1440)] {
            let display = Rect::new(0, 0, w, h);
            let band_h = rail_height(display);
            assert!(rail(display, 0).is_empty());
            let tiles = rail(display, 3);
            assert_eq!(tiles.len(), 3);
            assert!(tiles[0].origin.y >= display.origin.y + RAIL_PAD_Y);
            assert!(tiles[0].origin.y + tiles[0].size.h <= display.origin.y + band_h - RAIL_PAD_Y);
            assert!(tiles[2].origin.x + tiles[2].size.w <= display.size.w);
            // Horizontally centered as a block with full tile width.
            assert_eq!(tiles[0].size.w, RAIL_TILE_W);
            let block = 3 * RAIL_TILE_W + 2 * RAIL_GAP;
            assert_eq!(tiles[0].origin.x, (display.size.w - block) / 2);
            // Even spacing.
            assert_eq!(
                tiles[1].origin.x - tiles[0].origin.x,
                RAIL_TILE_W + RAIL_GAP
            );
            // Every tile's content fills the entire tile rect.
            for tile in &tiles {
                assert_eq!(tile_content(*tile), *tile);
            }
        }
    }

    #[test]
    fn interaction_domain_shelf_stays_on_the_right_edge() {
        let display = Rect::new(20, 10, 1000, 700);
        let tiles = interaction_domain_shelf(display, 3);
        assert_eq!(tiles.len(), 3);
        assert!(tiles.iter().all(|tile| {
            tile.origin.x >= display.origin.x + display.size.w - INTERACTION_DOMAIN_SHELF_WIDTH
                && tile.origin.x + tile.size.w <= display.origin.x + display.size.w
        }));
        assert_eq!(
            tiles[1].origin.y - tiles[0].origin.y,
            INTERACTION_DOMAIN_TILE_H + INTERACTION_DOMAIN_GAP
        );
    }

    #[test]
    fn mission_control_layout_stays_inside_and_non_overlapping() {
        let area = Rect::new(0, 132, 1920, 948);
        let id = tessera_desktop::window::WindowId;
        // Five mixed-size windows mimicking the macOS Mission Control reference.
        let windows = vec![
            (id(1), Rect::new(60, 180, 1100, 760)),
            (id(2), Rect::new(560, 120, 820, 560)),
            (id(3), Rect::new(580, 480, 960, 680)),
            (id(4), Rect::new(1020, 140, 1040, 720)),
            (id(5), Rect::new(1080, 520, 980, 640)),
        ];
        let laid_out = mission_control_layout(area, area, &windows);
        assert_eq!(laid_out.len(), windows.len());
        // Input order preserved.
        for (idx, (wid, _)) in laid_out.iter().enumerate() {
            assert_eq!(*wid, windows[idx].0);
        }
        // Every cell is strictly inside `area` and has positive size.
        for (_, r) in &laid_out {
            assert!(r.origin.x >= area.origin.x);
            assert!(r.origin.y >= area.origin.y);
            assert!(r.origin.x + r.size.w <= area.origin.x + area.size.w);
            assert!(r.origin.y + r.size.h <= area.origin.y + area.size.h);
            assert!(r.size.w > 0 && r.size.h > 0);
        }
        // No two cells overlap.
        for i in 0..laid_out.len() {
            for j in (i + 1)..laid_out.len() {
                let a = laid_out[i].1;
                let b = laid_out[j].1;
                let separated = a.origin.x + a.size.w <= b.origin.x
                    || b.origin.x + b.size.w <= a.origin.x
                    || a.origin.y + a.size.h <= b.origin.y
                    || b.origin.y + b.size.h <= a.origin.y;
                assert!(separated, "cells {i} ({a:?}) and {j} ({b:?}) overlap");
            }
        }
    }

    #[test]
    fn mission_control_layout_preserves_relative_proportions_and_never_upscales() {
        let area = Rect::new(0, 0, 1920, 1080);
        let id = tessera_desktop::window::WindowId;
        // One large window and one small window.
        let windows = vec![
            (id(1), Rect::new(100, 100, 1200, 800)),
            (id(2), Rect::new(1350, 200, 400, 300)),
        ];
        let laid_out = mission_control_layout(area, area, &windows);
        let big = laid_out[0].1;
        let small = laid_out[1].1;
        // Never upscaled beyond natural size.
        assert!(big.size.w <= 1200 && big.size.h <= 800);
        assert!(small.size.w <= 400 && small.size.h <= 300);
        // Large window remains proportionally much larger than small window.
        assert!(big.size.w > small.size.w * 2);
        assert!(big.size.h > small.size.h * 2);
        // Aspect ratios preserved within 1-pixel flooring tolerance.
        let big_aspect = big.size.w as f32 / big.size.h as f32;
        assert!((big_aspect - 1.5).abs() < 0.05);
        let small_aspect = small.size.w as f32 / small.size.h as f32;
        assert!((small_aspect - (4.0 / 3.0)).abs() < 0.05);
    }

    #[test]
    fn spatial_offsets_survive_packing_and_stacking_changes() {
        let display = Rect::new(0, 0, 1536, 960);
        let area = grid_area(display, true);
        let mut windows: Vec<_> = [
            (250, 350),
            (800, 180),
            (1290, 280),
            (200, 740),
            (770, 600),
            (1250, 800),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (x, y))| (WindowId(i as u64), Rect::new(x - 450, y - 300, 900, 600)))
        .collect();
        let cells = mission_control_layout(display, area, &windows);
        assert!(
            cells[1].1.origin.y < cells[2].1.origin.y && cells[2].1.origin.y < cells[0].1.origin.y,
            "{cells:?}"
        );
        assert!(cells[4].1.origin.y < cells[5].1.origin.y);
        assert!(
            cells[0].1.origin.x < cells[1].1.origin.x && cells[1].1.origin.x < cells[2].1.origin.x
        );
        windows.reverse();
        let mut reversed = mission_control_layout(display, area, &windows);
        reversed.reverse();
        assert_eq!(cells, reversed);
    }

    #[test]
    fn free_anchors_follow_screen_offsets_and_ignore_unrelated_removal() {
        let display = Rect::new(80, 120, 1400, 900);
        let area = grid_area_with_interaction_domain_shelf(display, true, true);
        let mut windows = vec![
            (WindowId(1), Rect::new(250, 270, 180, 100)),
            (WindowId(2), Rect::new(960, 560, 180, 100)),
            (WindowId(3), Rect::new(400, 760, 180, 100)),
        ];
        let cells = mission_control_layout(display, area, &windows);
        windows.pop();
        assert_eq!(&cells[..2], mission_control_layout(display, area, &windows));
        windows[0].1.origin.y += 120;
        let moved = mission_control_layout(display, area, &windows);
        assert!(moved[0].1.origin.y > cells[0].1.origin.y + 60);
        assert_eq!(moved[1], cells[1]);
    }

    #[test]
    fn collisions_share_displacement_under_reflection() {
        let display = Rect::new(0, 0, 1600, 1000);
        let area = grid_area(display, true);
        let mut windows = [
            (WindowId(1), Rect::new(400, 235, 480, 320)),
            (WindowId(2), Rect::new(650, 250, 480, 320)),
        ];
        let cells = mission_control_layout(display, area, &windows);
        for (_, r) in &mut windows {
            r.origin.x = display.size.w - r.origin.x - r.size.w;
        }
        let reflected = mission_control_layout(display, area, &windows);
        for ((_, a), (_, b)) in cells.iter().zip(reflected) {
            assert_eq!(a.size, b.size);
            assert!((a.origin.x + b.origin.x + a.size.w - display.size.w).abs() <= 1);
            assert_eq!(a.origin.y, b.origin.y);
        }
    }

    #[test]
    fn tiled_centers_remain_aligned() {
        let display = Rect::new(0, 0, 1600, 1000);
        let windows: Vec<_> = (0..4)
            .map(|i| {
                (
                    WindowId(i as u64),
                    Rect::new(i % 2 * 800, i / 2 * 500, 800, 500),
                )
            })
            .collect();
        let cells = mission_control_layout(display, grid_area(display, true), &windows);
        assert_eq!(cells[0].1.origin.y, cells[1].1.origin.y);
        assert_eq!(cells[0].1.origin.x, cells[2].1.origin.x);
        assert!(
            cells[3].1.origin.x > cells[2].1.origin.x && cells[3].1.origin.y > cells[1].1.origin.y
        );
    }

    #[test]
    fn coincident_centers_have_balanced_stable_rows() {
        let display = Rect::new(0, 0, 1200, 800);
        let area = grid_area(display, true);
        let windows: Vec<_> = (0..6)
            .map(|i| (WindowId(i), Rect::new(440, 280, 320, 240)))
            .collect();
        let cells = mission_control_layout(display, area, &windows);
        for row in cells.chunks(3) {
            assert!(row.iter().all(|(_, r)| r.origin.y == row[0].1.origin.y));
            assert!(
                row.windows(2)
                    .all(|p| p[1].1.origin.x - p[0].1.origin.x - p[0].1.size.w == SLOT_GAP)
            );
        }
    }

    #[test]
    fn panoramic_clients_fit_even_below_one_logical_pixel_of_scaled_height() {
        let frame = Rect::new(40, 100, 320, 400);
        let windows = [(WindowId(1), Rect::new(0, 0, 8192, 12))];
        let (cells, _) = packed_rows(frame, frame, &windows);
        assert!(
            cells[0].origin.x >= 40 && cells[0].size.w <= 320,
            "{cells:?}"
        );
        assert_eq!(cells[0].size.h, 1);
    }

    #[test]
    fn crossing_thirty_two_does_not_flatten_free_anchors() {
        let display = Rect::new(0, 0, 2560, 1600);
        let mut clients: Vec<_> = (0..64)
            .map(|i| {
                let x = 100 + i % 8 * 310;
                let y = 40 + i / 8 * 190 + (i % 2) * 24;
                (WindowId(i as u64), Rect::new(x, y, 90, 60))
            })
            .collect();
        let all = mission_control_layout(display, display, &clients);
        assert!(all[0].1.origin.y < all[1].1.origin.y);
        for count in [33, 32, 31] {
            clients.truncate(count);
            assert_eq!(
                mission_control_layout(display, display, &clients),
                all[..count]
            );
        }
    }

    #[test]
    fn compact_bands_keep_elevation_and_do_not_depend_on_stacking() {
        let display = Rect::new(0, 0, 800, 600);
        let mut clients: Vec<_> = (0..96)
            .map(|i| {
                (
                    WindowId(i as u64),
                    Rect::new(i % 12 * 45 - 150, i * 4 - 70, 600, 400),
                )
            })
            .collect();
        let cells = mission_control_layout(display, display, &clients);
        // Several adjacent centers can share a logical pixel at this density.
        let delta = cells[7].1.origin.y - cells[0].1.origin.y;
        assert!((1..=SLOT_GAP / 2).contains(&delta), "{delta}");
        clients.reverse();
        let mut reversed = mission_control_layout(display, display, &clients);
        reversed.reverse();
        assert_eq!(cells, reversed);
    }

    #[test]
    fn dense_and_portrait_outputs_reserve_title_space() {
        for (w, h) in [
            (360, 640),
            (800, 600),
            (960, 1536),
            (1536, 960),
            (2560, 720),
        ] {
            for n in [1, 2, 3, 6, 9, 12, 20, 33, 64] {
                let area = grid_area(Rect::new(35, 27, w, h), true);
                let windows: Vec<_> = (0..n)
                    .map(|i| {
                        let (a, b) = [(2000, 560), (360, 1250), (800, 600), (144, 120)][i % 4];
                        (WindowId(i as u64), Rect::new(i as i32 * 7, 0, a, b))
                    })
                    .collect();
                let cells = mission_control_layout(area, area, &windows);
                assert_eq!(cells.len(), n);
                for (i, (_, r)) in cells.iter().enumerate() {
                    let bottom = r.origin.y + r.size.h + LABEL_HEIGHT + LABEL_GAP;
                    assert!(
                        r.origin.x >= area.origin.x && r.origin.x + r.size.w <= area.origin.x + w
                    );
                    assert!(r.origin.y >= area.origin.y && bottom <= area.origin.y + area.size.h);
                    for (_, other) in &cells[..i] {
                        assert!(
                            r.origin.x + r.size.w <= other.origin.x
                                || other.origin.x + other.size.w <= r.origin.x
                                || bottom <= other.origin.y
                                || other.origin.y + other.size.h + LABEL_HEIGHT + LABEL_GAP
                                    <= r.origin.y
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn hit_area_tracks_caption_visibility_during_reveal() {
        let target = Rect::new(30, 40, 200, 100);
        let mut cell = PreviewCell {
            visible: Rect::new(0, 0, 400, 200),
            target,
        };
        assert_eq!(cell.hit_rect(false), cell.visible);
        assert_eq!(cell.hit_rect(true).size.h, 200 + LABEL_GAP + LABEL_HEIGHT);
        cell.visible = target;
        assert_eq!(
            cell.hit_rect(true),
            Rect::new(30, 40, 200, 100 + LABEL_HEIGHT + LABEL_GAP)
        );
    }

    #[test]
    fn single_workspace_has_no_invisible_hit_target_and_many_fit() {
        let display = Rect::new(30, 10, 640, 480);
        assert!(rail(display, 1).is_empty());
        let tiles = rail(display, 12);
        assert_eq!(tiles.len(), 12);
        assert!(
            tiles
                .iter()
                .all(|t| t.origin.x >= 30 && t.origin.x + t.size.w <= 670)
        );
    }

    #[test]
    fn spatial_navigation_and_reading_order() {
        let id = tessera_desktop::window::WindowId;
        let cells = vec![
            (id(1), Rect::new(100, 100, 300, 200)),
            (id(2), Rect::new(450, 100, 300, 200)),
            (id(3), Rect::new(100, 360, 300, 200)),
            (id(4), Rect::new(450, 360, 300, 200)),
        ];
        assert_eq!(reading_order(&cells), vec![id(1), id(2), id(3), id(4)]);
        assert_eq!(
            navigate_spatial(&cells, id(1), NavDirection::Right),
            Some(id(2))
        );
        assert_eq!(
            navigate_spatial(&cells, id(1), NavDirection::Down),
            Some(id(3))
        );
        assert_eq!(
            navigate_spatial(&cells, id(4), NavDirection::Left),
            Some(id(3))
        );
        assert_eq!(
            navigate_spatial(&cells, id(4), NavDirection::Up),
            Some(id(2))
        );
        assert_eq!(navigate_spatial(&cells, id(1), NavDirection::Left), None);
        assert_eq!(navigate_spatial(&cells, id(1), NavDirection::Up), None);
    }
}
