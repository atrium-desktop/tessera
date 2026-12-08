//! Overview grid geometry (M9): the pure layout math behind the unified
//! window/workspace picker, shared by the compositor's thumbnail pass and
//! the chrome's label and hit-test pass so both agree on every cell.
//!
//! The grid is a near-square arrangement of equal *slots*; each window's
//! thumbnail is then aspect-fitted inside its slot. Windows claim the slot
//! nearest their on-screen center (`assign_slots`), so the picker keeps a
//! spatial echo of the real desktop. No gfx, optics-ui, or Wayland dependency,
//! so the layout is unit-tested in isolation.

use tessera_primitives::{Point, Rect, Size};

pub use tessera_desktop::layout::grid::{fit, grid_with_spacing};

/// Gap between slots horizontally, in logical pixels.
pub const SLOT_GAP: i32 = 28;
/// Vertical gap between rows in the Mission Control layout, leaving room for
/// each thumbnail's floating title pill underneath without crowding the next row.
pub const ROW_GAP: i32 = 46;
/// Margin around the whole grid area, in logical pixels.
pub const GRID_MARGIN: i32 = 48;
/// Extra bottom space reserved beneath the lowest row for its floating title pill.
pub const BOTTOM_LABEL_RESERVE: i32 = 36;
/// Shared rounded-corner radius for tiled overview thumbnails, used by both the
/// compositor's rounded clip pass and the chrome's focus ring.
pub const CELL_CORNER_RADIUS: f32 = 12.0;
/// Subtle scale lift applied to the hovered or keyboard-selected thumbnail (2%).
pub const HOVER_LIFT_SCALE: f32 = 0.02;
/// Soft minimum effective natural dimension (before global scaling) so tiny
/// utility windows remain recognizable and clickable alongside large windows.
const MIN_EFFECTIVE_DIM: f32 = 200.0;
/// Height of the workspace rail along the top edge, in logical pixels.
pub const RAIL_HEIGHT: i32 = 132;
/// Width of one workspace rail tile, in logical pixels.
pub const RAIL_TILE_W: i32 = 160;
/// Gap between rail tiles, in logical pixels.
pub const RAIL_GAP: i32 = 12;
/// Caption strip reserved at the bottom of a rail tile, in logical pixels.
pub const RAIL_LABEL_H: i32 = 22;
/// Padding between a rail tile's border and its live content, in logical
/// pixels.
pub const RAIL_TILE_PAD: i32 = 6;
/// Margin inside a rail tile's content area for the miniature grid.
pub const TILE_GRID_MARGIN: i32 = 4;
/// Gap between miniature slots inside a rail tile.
pub const TILE_GRID_GAP: i32 = 4;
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
    let top = if rail { RAIL_HEIGHT } else { 0 };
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
    if count == 0 {
        return Vec::new();
    }
    let y = display.origin.y + RAIL_GAP;
    let h = RAIL_HEIGHT - 2 * RAIL_GAP;
    let total = count as i32 * RAIL_TILE_W + (count as i32 - 1) * RAIL_GAP;
    let mut x = display.origin.x + (display.size.w - total).max(RAIL_GAP) / 2;
    (0..count)
        .map(|_| {
            let tile = Rect::new(x, y, RAIL_TILE_W, h);
            x += RAIL_TILE_W + RAIL_GAP;
            tile
        })
        .collect()
}

/// The live-content area of a rail tile: the tile minus its padding and the
/// caption strip at the bottom. The compositor draws the workspace's
/// miniature thumbnails here while the chrome draws the caption underneath.
pub fn tile_content(tile: Rect) -> Rect {
    Rect {
        origin: Point {
            x: tile.origin.x + RAIL_TILE_PAD,
            y: tile.origin.y + RAIL_TILE_PAD,
        },
        size: Size {
            w: (tile.size.w - 2 * RAIL_TILE_PAD).max(1),
            h: (tile.size.h - RAIL_LABEL_H - 2 * RAIL_TILE_PAD).max(1),
        },
    }
}

/// Interaction Domain authority transfer targets along the right edge. The human desktop
/// and every live agent Interaction Domain use the same geometry so a controlled window can
/// be dragged in either direction.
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

/// Compute the slot rectangles for `count` thumbnails laid out in `area`.
/// Slots are ordered row-major and simply sequential — the caller pairs them
/// with its own z-ordered window list. Empty input yields no slots.
pub fn grid(area: Rect, count: usize) -> Vec<Rect> {
    grid_with_spacing(area, count, GRID_MARGIN, SLOT_GAP)
}

fn center(rect: Rect) -> (i32, i32) {
    (
        rect.origin.x + rect.size.w / 2,
        rect.origin.y + rect.size.h / 2,
    )
}

/// Apply the subtle hover/selection micro-lift (`1.0 + HOVER_LIFT_SCALE * emphasis`)
/// symmetrically around `cell`'s center. Shared by the compositor's thumbnail/shadow
/// pass and the chrome's focus ring so both move in lockstep.
pub fn lifted_cell(cell: Rect, emphasis: f32) -> Rect {
    let e = emphasis.clamp(0.0, 1.0);
    if e <= 0.001 {
        return cell;
    }
    let scale = 1.0 + HOVER_LIFT_SCALE * e;
    let w = (cell.size.w as f32 * scale).round().max(1.0) as i32;
    let h = (cell.size.h as f32 * scale).round().max(1.0) as i32;
    Rect::new(
        cell.origin.x - (w - cell.size.w) / 2,
        cell.origin.y - (h - cell.size.h) / 2,
        w,
        h,
    )
}

/// Cardinal direction for 2D keyboard navigation across tiled overview cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavDirection {
    Left,
    Right,
    Up,
    Down,
}

/// Natural-aspect, proportional Mission Control layout: arranges `windows`
/// into balanced, centered rows inside `area` while preserving each window's
/// true aspect ratio, relative size, and approximate desktop position.
///
/// Unlike a rigid equal-cell grid, wider or larger windows receive
/// proportionally more space and rows are tightly packed around the center of
/// `area` with uniform gaps (`SLOT_GAP` horizontally, `ROW_GAP` vertically).
/// Never upscales a window beyond its natural size (`scale <= 1.0`).
///
/// The returned pairs are in the **same order** as the input `windows` slice,
/// and deterministic for a given input so the compositor's thumbnail pass and
/// the chrome's frames, labels, and hit-testing agree on every pixel.
pub fn mission_control_layout(
    area: Rect,
    windows: &[(tessera_desktop::window::WindowId, Rect)],
) -> Vec<(tessera_desktop::window::WindowId, Rect)> {
    let n = windows.len();
    if n == 0 || area.size.w <= 0 || area.size.h <= 0 {
        return Vec::new();
    }

    let margin_x = GRID_MARGIN.min(area.size.w / 8);
    let margin_top = GRID_MARGIN.min(area.size.h / 8);
    let margin_bottom =
        (GRID_MARGIN.min(area.size.h / 8)).max(BOTTOM_LABEL_RESERVE.min(area.size.h / 4));
    let inner = Rect::new(
        area.origin.x + margin_x,
        area.origin.y + margin_top,
        (area.size.w - 2 * margin_x).max(1),
        (area.size.h - margin_top - margin_bottom).max(1),
    );

    // Effective natural dimensions and original centers for each window.
    // Very small utility windows receive an aspect-preserving floor before
    // global scaling so they stay readable and clickable next to large windows,
    // while `natural_max_scale` still prevents upscaling above 1:1.
    let natural_raw: Vec<(f32, f32)> = windows
        .iter()
        .map(|(_, r)| {
            if r.size.w > 0 && r.size.h > 0 {
                (r.size.w as f32, r.size.h as f32)
            } else {
                (640.0, 480.0)
            }
        })
        .collect();
    let natural: Vec<(f32, f32)> = natural_raw
        .iter()
        .map(|&(w, h)| {
            let max_dim = w.max(h);
            if max_dim < MIN_EFFECTIVE_DIM {
                let boost = MIN_EFFECTIVE_DIM / max_dim.max(1.0);
                (w * boost, h * boost)
            } else {
                (w, h)
            }
        })
        .collect();
    let centers: Vec<(i32, i32)> = windows.iter().map(|(_, r)| center(*r)).collect();

    // Sort top-to-bottom (ties broken left-to-right, then by WindowId) so
    // row partitioning preserves the desktop's vertical geography.
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by_key(|&i| (centers[i].1, centers[i].0, windows[i].0.0));

    let max_rows = n.min(12);
    let mut best_rects: Option<Vec<Rect>> = None;
    let mut best_score: Option<(f32, i128)> = None;

    for row_count in 1..=max_rows {
        let mut rows = partition_rows(&order, &natural, row_count);
        // Within each row, sort left-to-right by original desktop center so
        // horizontal geography is preserved.
        for row in &mut rows {
            row.sort_by_key(|&i| (centers[i].0, windows[i].0.0));
        }

        let gap_y = if row_count > 1 {
            let max_gap = ((inner.size.h - row_count as i32) / (row_count as i32 - 1)).max(0);
            ROW_GAP.min(max_gap)
        } else {
            0
        };
        let avail_h = (inner.size.h - (row_count as i32 - 1) * gap_y).max(1) as f32;

        let mut row_gaps_x = Vec::with_capacity(rows.len());
        let mut s_w = f32::INFINITY;
        let mut sum_h = 0.0_f32;
        for row in &rows {
            let k = row.len() as i32;
            let gx = if k > 1 {
                let max_gap = ((inner.size.w - k) / (k - 1)).max(0);
                SLOT_GAP.min(max_gap)
            } else {
                0
            };
            row_gaps_x.push(gx);
            let avail_w = (inner.size.w - (k - 1) * gx).max(1) as f32;
            let row_nat_w: f32 = row.iter().map(|&i| natural[i].0).sum();
            let row_nat_h: f32 = row.iter().map(|&i| natural[i].1).fold(1.0_f32, f32::max);
            s_w = s_w.min(avail_w / row_nat_w.max(1.0));
            sum_h += row_nat_h;
        }
        let s_h = avail_h / sum_h.max(1.0);
        let scale = s_w.min(s_h).min(1.0);

        // Place each row using floored pixel dimensions so rounding never
        // overflows `inner`.
        let mut placed = vec![Rect::new(0, 0, 1, 1); n];
        let mut row_heights = Vec::with_capacity(rows.len());
        let mut row_widths = Vec::with_capacity(rows.len());
        for (r_idx, row) in rows.iter().enumerate() {
            let gx = row_gaps_x[r_idx];
            let mut rh = 1_i32;
            let mut rw = 0_i32;
            for (pos, &i) in row.iter().enumerate() {
                let w = (natural[i].0 * scale)
                    .min(natural_raw[i].0)
                    .floor()
                    .max(1.0) as i32;
                let h = (natural[i].1 * scale)
                    .min(natural_raw[i].1)
                    .floor()
                    .max(1.0) as i32;
                placed[i].size = Size { w, h };
                rh = rh.max(h);
                rw += w;
                if pos > 0 {
                    rw += gx;
                }
            }
            row_heights.push(rh);
            row_widths.push(rw);
        }

        let used_h: i32 = row_heights.iter().sum::<i32>() + (rows.len() as i32 - 1) * gap_y;
        let mut y = inner.origin.y + (inner.size.h - used_h).max(0) / 2;
        for (r_idx, row) in rows.iter().enumerate() {
            let gx = row_gaps_x[r_idx];
            let rh = row_heights[r_idx];
            let rw = row_widths[r_idx];
            let mut x = inner.origin.x + (inner.size.w - rw).max(0) / 2;
            for &i in row {
                let w = placed[i].size.w;
                let h = placed[i].size.h;
                let wy = y + (rh - h) / 2;
                placed[i].origin = Point { x, y: wy };
                x += w + gx;
            }
            y += rh + gap_y;
        }

        // Spatial displacement cost: prefers arrangements that keep windows
        // closest to their real desktop positions when scales tie.
        let dist2: i128 = placed
            .iter()
            .enumerate()
            .map(|(i, rect)| {
                let (px, py) = center(*rect);
                let dx = i128::from(px - centers[i].0);
                let dy = i128::from(py - centers[i].1);
                dx * dx + dy * dy
            })
            .sum();

        let better = match best_score {
            None => true,
            Some((best_s, best_d)) => {
                if (scale - best_s).abs() > 0.01 {
                    scale > best_s
                } else {
                    dist2 < best_d
                }
            }
        };
        if better {
            best_score = Some((scale, dist2));
            best_rects = Some(placed);
        }
    }

    let rects = best_rects.unwrap_or_default();
    windows
        .iter()
        .zip(rects)
        .map(|((id, _), rect)| (*id, rect))
        .collect()
}

/// Partition `order` into `row_count` non-empty contiguous rows minimizing the
/// maximum row natural width (painter's partition DP for `n <= 32`, greedy
/// fallback above).
fn partition_rows(order: &[usize], natural: &[(f32, f32)], row_count: usize) -> Vec<Vec<usize>> {
    let n = order.len();
    if row_count <= 1 || n <= 1 {
        return vec![order.to_vec()];
    }
    if row_count >= n {
        return order.iter().map(|&i| vec![i]).collect();
    }

    if n <= 32 {
        let mut prefix = vec![0.0_f32; n + 1];
        for (idx, &wi) in order.iter().enumerate() {
            prefix[idx + 1] = prefix[idx] + natural[wi].0;
        }
        let mut dp = vec![vec![f32::INFINITY; n + 1]; row_count + 1];
        let mut split = vec![vec![0usize; n + 1]; row_count + 1];
        for j in 1..=n {
            dp[1][j] = prefix[j];
            split[1][j] = 0;
        }
        for r in 2..=row_count {
            for j in r..=n {
                let mut best = f32::INFINITY;
                let mut best_i = r - 1;
                for i in (r - 1)..j {
                    let row_w = prefix[j] - prefix[i];
                    let cost = dp[r - 1][i].max(row_w);
                    if cost < best {
                        best = cost;
                        best_i = i;
                    }
                }
                dp[r][j] = best;
                split[r][j] = best_i;
            }
        }
        let mut rows = Vec::with_capacity(row_count);
        let mut end = n;
        for r in (1..=row_count).rev() {
            let start = split[r][end];
            rows.push(order[start..end].to_vec());
            end = start;
        }
        rows.reverse();
        return rows;
    }

    // Greedy fallback for very large window counts.
    let total_w: f32 = order.iter().map(|&i| natural[i].0).sum();
    let target = total_w / row_count as f32;
    let mut rows = Vec::with_capacity(row_count);
    let mut idx = 0;
    for r in 0..row_count {
        let remaining_rows = row_count - r;
        if remaining_rows == 1 {
            rows.push(order[idx..].to_vec());
            break;
        }
        let mut row = vec![order[idx]];
        let mut acc = natural[order[idx]].0;
        idx += 1;
        while n - idx > remaining_rows - 1 && acc + natural[order[idx]].0 * 0.5 <= target {
            acc += natural[order[idx]].0;
            row.push(order[idx]);
            idx += 1;
        }
        rows.push(row);
    }
    rows
}

/// The thumbnail rect during the reveal fly-in when the target rect is already
/// aspect-fitted (e.g. from [`mission_control_layout`]): the window's real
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
        if best.is_none_or(|(_, best_score)| score < best_score) {
            best = Some((id, score));
        }
    }
    best.map(|(id, _)| id)
}

/// Linear interpolation between two rects, used by the overview fly-in to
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
    fn empty_and_degenerate_inputs() {
        assert!(grid(Rect::new(0, 0, 800, 600), 0).is_empty());
        assert!(grid(Rect::new(0, 0, 0, 600), 3).is_empty());
    }

    #[test]
    fn slots_cover_and_stay_inside() {
        let area = Rect::new(0, 0, 1280, 800);
        for count in 1..=9 {
            let slots = grid(area, count);
            assert_eq!(slots.len(), count);
            for slot in &slots {
                assert!(slot.origin.x >= area.origin.x);
                assert!(slot.origin.y >= area.origin.y);
                assert!(slot.origin.x + slot.size.w <= area.origin.x + area.size.w);
                assert!(slot.origin.y + slot.size.h <= area.origin.y + area.size.h);
                assert!(slot.size.w > 0 && slot.size.h > 0);
            }
        }
    }

    #[test]
    fn grid_shape_is_near_square() {
        // 4 windows → 2x2; 5 → 3 cols x 2 rows.
        let four = grid(Rect::new(0, 0, 1000, 1000), 4);
        let xs: std::collections::BTreeSet<i32> = four.iter().map(|r| r.origin.x).collect();
        let ys: std::collections::BTreeSet<i32> = four.iter().map(|r| r.origin.y).collect();
        assert_eq!(xs.len(), 2);
        assert_eq!(ys.len(), 2);
        let five = grid(Rect::new(0, 0, 1000, 1000), 5);
        let xs: std::collections::BTreeSet<i32> = five.iter().map(|r| r.origin.x).collect();
        assert_eq!(xs.len(), 3);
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
        assert_eq!(grid_area(display, false), display);
        let with_rail = grid_area(display, true);
        assert_eq!(with_rail.origin.y, RAIL_HEIGHT);
        assert_eq!(with_rail.size.w, 1000);
        assert_eq!(with_rail.size.h, 700 - RAIL_HEIGHT);
        let with_both = grid_area_with_interaction_domain_shelf(display, true, true);
        assert_eq!(with_both.origin.y, RAIL_HEIGHT);
        assert_eq!(with_both.size.w, 1000 - INTERACTION_DOMAIN_SHELF_WIDTH);
        assert_eq!(with_both.size.h, 700 - RAIL_HEIGHT);
    }

    #[test]
    fn rail_tiles_line_up_along_the_top() {
        let display = Rect::new(0, 0, 1000, 700);
        assert!(rail(display, 0).is_empty());
        let tiles = rail(display, 3);
        assert_eq!(tiles.len(), 3);
        assert!(tiles[0].origin.y >= display.origin.y);
        assert!(tiles[2].origin.x + tiles[2].size.w <= display.size.w);
        // Horizontally centered as a block.
        let block = 3 * RAIL_TILE_W + 2 * RAIL_GAP;
        assert_eq!(tiles[0].origin.x, (1000 - block) / 2);
        // Even spacing.
        assert_eq!(
            tiles[1].origin.x - tiles[0].origin.x,
            RAIL_TILE_W + RAIL_GAP
        );
        // Every tile leaves room for its caption strip.
        for tile in &tiles {
            let content = tile_content(*tile);
            assert!(content.origin.x >= tile.origin.x);
            assert!(content.origin.y >= tile.origin.y);
            assert_eq!(
                content.size.h,
                tile.size.h - RAIL_LABEL_H - 2 * RAIL_TILE_PAD
            );
        }
    }

    #[test]
    fn mini_grid_uses_custom_spacing() {
        let area = Rect::new(0, 0, 148, 80);
        let slots = grid_with_spacing(area, 4, 4, 2);
        assert_eq!(slots.len(), 4);
        for slot in &slots {
            assert!(slot.origin.x >= area.origin.x);
            assert!(slot.origin.y >= area.origin.y);
            assert!(slot.origin.x + slot.size.w <= area.origin.x + area.size.w);
            assert!(slot.origin.y + slot.size.h <= area.origin.y + area.size.h);
            assert!(slot.size.w > 0 && slot.size.h > 0);
        }
        // grid() is grid_with_spacing with the default constants.
        let big = Rect::new(0, 0, 1280, 800);
        assert_eq!(
            grid(big, 5),
            grid_with_spacing(big, 5, GRID_MARGIN, SLOT_GAP)
        );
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
        let laid_out = mission_control_layout(area, &windows);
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
        let laid_out = mission_control_layout(area, &windows);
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
