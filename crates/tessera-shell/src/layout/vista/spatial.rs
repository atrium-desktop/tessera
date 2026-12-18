//! Bounded separation of screen-relative anchors (ADR-0321).
//! Each pair needs clearance on just one axis. Orienting constraints by
//! anchor order makes both graphs acyclic, so no relaxation loop is needed.

use super::{LABEL_GAP, LABEL_HEIGHT, SLOT_GAP, WindowId};
use tessera_primitives::Rect;

const CAPTION: i32 = LABEL_GAP + LABEL_HEIGHT;

struct Axis {
    /// Desired preview centers relative to the inside of the layout frame.
    anchors: Vec<i32>,
    order: Vec<usize>,
    /// predecessors[i] holds indices that must finish before i starts.
    predecessors: Vec<Vec<usize>>,
    extent: i32,
    gap: i32,
}

impl Axis {
    fn new(anchors: Vec<i32>, windows: &[(WindowId, Rect)], extent: i32, gap: i32) -> Self {
        let mut order: Vec<_> = (0..windows.len()).collect();
        order.sort_by_key(|&i| (anchors[i], windows[i].0.0));
        Self {
            anchors,
            order,
            predecessors: vec![Vec::new(); windows.len()],
            extent,
            gap,
        }
    }

    fn separate(&mut self, i: usize, j: usize, windows: &[(WindowId, Rect)]) {
        let key = |k: usize| (self.anchors[k], windows[k].0.0);
        let (first, last) = if key(i) < key(j) { (i, j) } else { (j, i) };
        self.predecessors[last].push(first);
    }

    /// Longest paths in reverse order give the last legal start for each
    /// item. A negative bound proves this scale cannot fit.
    fn limits(&self, sizes: &[i32], latest: &mut [i32]) -> Option<()> {
        latest.fill(self.extent);
        for &i in self.order.iter().rev() {
            latest[i] -= sizes[i];
            if latest[i] < 0 {
                return None;
            }
            for &j in &self.predecessors[i] {
                latest[j] = latest[j].min(latest[i] - self.gap);
            }
        }
        Some(())
    }

    fn place(&self, sizes: &[i32], latest: &mut [i32]) -> Vec<i32> {
        let mut earliest = vec![0; sizes.len()];
        let mut forward = vec![0; sizes.len()];
        let desired = |i: usize| self.anchors[i] - sizes[i] / 2;
        for &i in &self.order {
            let mut lower = 0;
            for &j in &self.predecessors[i] {
                let clearance = sizes[j] + self.gap;
                earliest[i] = earliest[i].max(earliest[j] + clearance);
                lower = lower.max(forward[j] + clearance);
            }
            forward[i] = desired(i).clamp(lower, latest[i]);
        }
        // Both directional projections are feasible. Their midpoint shares
        // displacement without bias toward the top left. Integer floor
        // preserves every difference constraint with integral clearance.
        for &i in self.order.iter().rev() {
            let reverse = desired(i).clamp(earliest[i], latest[i]);
            for &j in &self.predecessors[i] {
                latest[j] = latest[j].min(reverse - self.gap - sizes[j]);
            }
            forward[i] = forward[i].midpoint(reverse);
        }
        forward
    }
}

/// Project the original screen position, including off-screen clients, into
/// the usable frame. Bounds are applied to the complete preview later.
fn anchor(start: i32, size: i32, origin: i32, extent: i32, available: i32) -> i32 {
    let offset = (f64::from(start) - f64::from(origin) + 0.5 * f64::from(size)) / f64::from(extent);
    (offset.clamp(0.0, 1.0) * f64::from(available)).round() as i32
}

pub(super) fn solve(display: Rect, frame: Rect, windows: &[(WindowId, Rect)]) -> Option<Vec<Rect>> {
    let n = windows.len();
    if n < 2 || display.is_empty() || frame.size.h <= CAPTION {
        return None;
    }
    let width = frame.size.w;
    let height = frame.size.h - CAPTION;
    // When even caption-height squares cannot fit with full gaps,
    // use the compact bands directly. Bound pair work by usable space.
    let columns = (width + SLOT_GAP) / (LABEL_HEIGHT + SLOT_GAP);
    let rows = (height + SLOT_GAP + CAPTION) / (LABEL_HEIGHT + SLOT_GAP + CAPTION);
    if n > columns as usize * rows as usize {
        return None;
    }
    let mut x = Axis::new(
        windows
            .iter()
            .map(|(_, r)| {
                anchor(
                    r.origin.x,
                    r.size.w,
                    display.origin.x,
                    display.size.w,
                    width,
                )
            })
            .collect(),
        windows,
        width,
        SLOT_GAP,
    );
    let mut y = Axis::new(
        windows
            .iter()
            .map(|(_, r)| {
                anchor(
                    r.origin.y,
                    r.size.h,
                    display.origin.y,
                    display.size.h,
                    height,
                )
            })
            .collect(),
        windows,
        height,
        SLOT_GAP + CAPTION,
    );
    if x.anchors.iter().all(|v| *v == x.anchors[0]) && y.anchors.iter().all(|v| *v == y.anchors[0])
    {
        return None;
    }
    // Compress differences in native area by a square root, without
    // enlarging utilities. Limit the cost of extreme panoramas.
    let share = width as f64 * height as f64 / n as f64;
    let sizes: Vec<_> = windows
        .iter()
        .map(|(_, r)| {
            let w = f64::from(r.size.w.max(1));
            let h = f64::from(r.size.h.max(1));
            let k = (share / (w * h))
                .sqrt()
                .sqrt()
                .min(1.0)
                .min(width as f64 / w)
                .min(height as f64 / h);
            (w * k, h * k)
        })
        .collect();
    for i in 0..n {
        for j in 0..i {
            let dx = f64::from((x.anchors[i] - x.anchors[j]).abs());
            let dy = f64::from((y.anchors[i] - y.anchors[j]).abs());
            let span_x = sizes[i].0 + sizes[j].0 + 2.0 * f64::from(x.gap);
            let span_y = sizes[i].1 + sizes[j].1 + 2.0 * f64::from(y.gap);
            if dx * span_y >= dy * span_x {
                x.separate(i, j, windows);
            } else {
                y.separate(i, j, windows);
            }
        }
    }

    // For fixed edges feasibility is monotone in scale. Twelve bisections
    // resolve the shared scale to within 1/4096 of the native ceiling.
    let mut widths = vec![0; sizes.len()];
    let mut heights = vec![0; sizes.len()];
    let mut right = vec![0; n];
    let mut bottom = vec![0; n];
    let mut limits = |scale: f64| {
        for (i, (w, h)) in sizes.iter().enumerate() {
            widths[i] = (w * scale).round().max(1.0) as i32;
            heights[i] = (h * scale).round().max(1.0) as i32;
        }
        x.limits(&widths, &mut right)?;
        y.limits(&heights, &mut bottom)
    };
    if limits(1.0).is_none() {
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..12 {
            let mid = (lo + hi) * 0.5;
            if limits(mid).is_some() {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        if lo == 0.0 {
            return None;
        }
        // Grow the positioning reserve with the required shrinkage. A
        // constant six percent at the first overflowing pixel causes a jump.
        let reserve = (1.0 - lo).min(0.06 * lo);
        limits(lo - reserve)?;
    }
    let left = x.place(&widths, &mut right);
    let top = y.place(&heights, &mut bottom);
    Some(
        (0..n)
            .map(|i| {
                Rect::new(
                    frame.origin.x + left[i],
                    frame.origin.y + top[i],
                    widths[i],
                    heights[i],
                )
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_pixel_resize_does_not_drop_the_entire_positioning_reserve() {
        let display = Rect::new(0, 0, 1200, 800);
        let windows = [
            (WindowId(1), Rect::new(0, 0, 400, 240)),
            (WindowId(2), Rect::new(800, 0, 400, 240)),
        ];
        let width = |w| {
            solve(display, Rect::new(0, 0, w, 600), &windows).unwrap()[0]
                .size
                .w
        };
        let exact = 800 + SLOT_GAP;
        assert!((width(exact) - width(exact - 1)).abs() <= 2);
    }

    #[test]
    fn mixed_aspects_keep_clearance_independent_of_stack_order() {
        for (w, h) in [(720, 1280), (1536, 960), (2560, 720)] {
            let display = Rect::new(-w, 70, w, h);
            let frame = Rect::new(-w + 40, 180, w - 80, h - 140);
            for n in [2, 5, 9, 16, 32] {
                let mut windows: Vec<_> = (0..n)
                    .map(|i| {
                        let (a, b) = [(320, 800), (900, 360), (210, 190)][i as usize % 3];
                        (
                            WindowId(i as u64),
                            Rect::new(-w + (i * 487) % w - a / 2, 70 + (i * 331) % h - b / 2, a, b),
                        )
                    })
                    .collect();
                let Some(cells) = solve(display, frame, &windows) else {
                    assert!(n > 9, "unexpected fallback for {n} windows on {w}x{h}");
                    continue;
                };
                for (i, r) in cells.iter().enumerate() {
                    let source = windows[i].1.size;
                    assert!(r.size.w <= source.w && r.size.h <= source.h);
                    assert!(
                        r.origin.x >= frame.origin.x
                            && r.origin.x + r.size.w <= frame.origin.x + frame.size.w
                    );
                    assert!(
                        r.origin.y >= frame.origin.y
                            && r.origin.y + r.size.h + CAPTION <= frame.origin.y + frame.size.h
                    );
                    for other in &cells[..i] {
                        assert!(
                            r.origin.x + r.size.w + SLOT_GAP <= other.origin.x
                                || other.origin.x + other.size.w + SLOT_GAP <= r.origin.x
                                || r.origin.y + r.size.h + CAPTION + SLOT_GAP <= other.origin.y
                                || other.origin.y + other.size.h + CAPTION + SLOT_GAP <= r.origin.y
                        );
                    }
                }
                windows.reverse();
                assert!(
                    solve(display, frame, &windows)
                        .unwrap()
                        .into_iter()
                        .rev()
                        .eq(cells)
                );
            }
        }
    }
}
