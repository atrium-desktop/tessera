//! Interactive perimeter Hot Zone editor and live Overview trigger preview.
//!
//! Geometry is shared with the compositor via [`resolve_hot_zones`] and
//! [`edge_center_for_offset`], so dragged placements and sheet/HUD landing
//! silhouettes match the live desktop one-to-one.

use super::*;
use crate::kit::ZoneEvent;
use optics_ui::MouseButton;
use tessera_desktop::dock::DockPosition;
use tessera_desktop::hot_zone::{
    Corner, EdgeOffset, HotZoneBinding, HotZonePlace, HotZonePolicy, HotZoneTarget, HotZoneTrigger,
    MIN_EDGE_OFFSET_GAP, ResolvedZoneGeometry, edge_center_for_offset, edge_offset_for_coord,
    resolve_hot_zones,
};

const PAD: f32 = 22.0;
const CORNER_SNAP_RADIUS: f32 = 18.0;
const EDGE_BAND_RADIUS: f32 = 22.0;
const SNAP_STOPS: [u16; 5] = [0, 250, 500, 750, 1000];
const SNAP_THRESHOLD: u16 = 22;
const CLICK_PULSE_MS: f32 = 150.0;
const HOVER_DWELL_MS: f32 = 280.0;
const REVEAL_MS: f32 = 420.0;

#[derive(Clone, Copy, Debug)]
struct HitZone {
    index: usize,
    rect: Rect,
}

#[derive(Clone, Debug)]
struct DragState {
    index: usize,
    allow_corners: bool,
    policy: HotZonePolicy,
    last_place: HotZonePlace,
    moved: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PreviewKey {
    place: HotZonePlace,
    target: HotZoneTarget,
    trigger: HotZoneTrigger,
    secondary: bool,
}

#[derive(Default)]
pub(super) struct Editor {
    canvas_origin: (f32, f32),
    screen_rect: Option<Rect>,
    display: (f32, f32),
    hits: Vec<HitZone>,
    drag: Option<DragState>,
    hovered_binding: Option<usize>,
    hovered_place: Option<HotZonePlace>,
    preview_key: Option<PreviewKey>,
    elapsed_ms: f32,
}

fn screen(w: f32, h: f32, (dw, dh): (f32, f32)) -> Rect {
    let ratio = ((w - PAD * 2.0) / dw.max(1.0))
        .min((h - PAD * 2.0) / dh.max(1.0))
        .max(0.0);
    let (sw, sh) = (ratio * dw, ratio * dh);
    Rect {
        x: (w - sw) * 0.5,
        y: (h - sh) * 0.5,
        w: sw,
        h: sh,
    }
}

fn zone_visual_rect(geom: ResolvedZoneGeometry, s: Rect, display: (f32, f32)) -> Rect {
    let sx = s.w / display.0.max(1.0);
    let sy = s.h / display.1.max(1.0);
    match geom {
        ResolvedZoneGeometry::Edge { edge, center, span } => match edge {
            DockPosition::Top => {
                let w = (span * sx).max(20.0).min(s.w * 0.45);
                let cx = s.x + center * sx;
                Rect {
                    x: (cx - w * 0.5).clamp(s.x + 12.0, (s.x + s.w - 12.0 - w).max(s.x)),
                    y: s.y - 5.0,
                    w,
                    h: 10.0,
                }
            }
            DockPosition::Bottom => {
                let w = (span * sx).max(20.0).min(s.w * 0.45);
                let cx = s.x + center * sx;
                Rect {
                    x: (cx - w * 0.5).clamp(s.x + 12.0, (s.x + s.w - 12.0 - w).max(s.x)),
                    y: s.y + s.h - 5.0,
                    w,
                    h: 10.0,
                }
            }
            DockPosition::Left => {
                let h = (span * sy).max(20.0).min(s.h * 0.45);
                let cy = s.y + center * sy;
                Rect {
                    x: s.x - 5.0,
                    y: (cy - h * 0.5).clamp(s.y + 12.0, (s.y + s.h - 12.0 - h).max(s.y)),
                    w: 10.0,
                    h,
                }
            }
            DockPosition::Right => {
                let h = (span * sy).max(20.0).min(s.h * 0.45);
                let cy = s.y + center * sy;
                Rect {
                    x: s.x + s.w - 5.0,
                    y: (cy - h * 0.5).clamp(s.y + 12.0, (s.y + s.h - 12.0 - h).max(s.y)),
                    w: 10.0,
                    h,
                }
            }
        },
        ResolvedZoneGeometry::Corner(corner) => {
            let (cx, cy) = corner_xy(corner, s);
            Rect {
                x: cx - 9.0,
                y: cy - 9.0,
                w: 18.0,
                h: 18.0,
            }
        }
    }
}

fn corner_xy(corner: Corner, s: Rect) -> (f32, f32) {
    match corner {
        Corner::TopLeft => (s.x, s.y),
        Corner::TopRight => (s.x + s.w, s.y),
        Corner::BottomLeft => (s.x, s.y + s.h),
        Corner::BottomRight => (s.x + s.w, s.y + s.h),
    }
}

fn place_center(place: HotZonePlace, s: Rect, display: (f32, f32)) -> (f32, f32) {
    match place {
        HotZonePlace::Corner { corner } => corner_xy(corner, s),
        HotZonePlace::Edge { edge, at } => {
            let sx = s.w / display.0.max(1.0);
            let sy = s.h / display.1.max(1.0);
            match edge {
                DockPosition::Top => (
                    s.x + edge_center_for_offset(display.0, at).unwrap_or(display.0 * 0.5) * sx,
                    s.y,
                ),
                DockPosition::Bottom => (
                    s.x + edge_center_for_offset(display.0, at).unwrap_or(display.0 * 0.5) * sx,
                    s.y + s.h,
                ),
                DockPosition::Left => (
                    s.x,
                    s.y + edge_center_for_offset(display.1, at).unwrap_or(display.1 * 0.5) * sy,
                ),
                DockPosition::Right => (
                    s.x + s.w,
                    s.y + edge_center_for_offset(display.1, at).unwrap_or(display.1 * 0.5) * sy,
                ),
            }
        }
    }
}

fn snap_offset(at: EdgeOffset) -> EdgeOffset {
    for stop in SNAP_STOPS {
        if at.permille().abs_diff(stop) <= SNAP_THRESHOLD {
            return EdgeOffset::clamped(stop);
        }
    }
    at
}

fn resolve_non_overlapping_offset(
    edge: DockPosition,
    desired: EdgeOffset,
    policy: &HotZonePolicy,
    ignore_index: Option<usize>,
) -> Option<EdgeOffset> {
    let mut others: Vec<u16> = policy
        .bindings
        .iter()
        .enumerate()
        .filter_map(|(i, b)| {
            if Some(i) == ignore_index {
                return None;
            }
            match b.place {
                HotZonePlace::Edge { edge: e, at } if e == edge => Some(at.permille()),
                _ => None,
            }
        })
        .collect();
    others.sort_unstable();
    let d = desired.permille();
    if others.iter().all(|&o| o.abs_diff(d) >= MIN_EDGE_OFFSET_GAP) {
        return Some(desired);
    }
    // Search nearest legal point on either side of blocked intervals.
    let mut best: Option<(u16, u16)> = None;
    let mut try_candidate = |c: u16| {
        if c <= EdgeOffset::MAX && others.iter().all(|&o| o.abs_diff(c) >= MIN_EDGE_OFFSET_GAP) {
            let dist = c.abs_diff(d);
            if best.is_none_or(|(_, bd)| dist < bd) {
                best = Some((c, dist));
            }
        }
    };
    try_candidate(0);
    try_candidate(EdgeOffset::MAX);
    for &o in &others {
        if let Some(low) = o.checked_sub(MIN_EDGE_OFFSET_GAP) {
            try_candidate(low);
        }
        let high = o.saturating_add(MIN_EDGE_OFFSET_GAP);
        if high <= EdgeOffset::MAX {
            try_candidate(high);
        }
    }
    best.map(|(c, _)| EdgeOffset::clamped(c))
}

/// Project a canvas-local cursor point onto the nearest valid perimeter place.
fn project_to_perimeter(
    (lx, ly): (f32, f32),
    s: Rect,
    display: (f32, f32),
    allow_corners: bool,
    policy: &HotZonePolicy,
    ignore_index: Option<usize>,
    strict_band: bool,
) -> Option<HotZonePlace> {
    if allow_corners {
        for corner in Corner::ALL {
            let (cx, cy) = corner_xy(corner, s);
            if (lx - cx).hypot(ly - cy) <= CORNER_SNAP_RADIUS {
                let occupied = policy.bindings.iter().enumerate().any(|(i, b)| {
                    Some(i) != ignore_index && b.place == HotZonePlace::corner(corner)
                });
                if !occupied {
                    return Some(HotZonePlace::corner(corner));
                }
            }
        }
    }

    let d_top = (ly - s.y).abs();
    let d_bottom = (ly - (s.y + s.h)).abs();
    let d_left = (lx - s.x).abs();
    let d_right = (lx - (s.x + s.w)).abs();
    let in_x = lx >= s.x - EDGE_BAND_RADIUS && lx <= s.x + s.w + EDGE_BAND_RADIUS;
    let in_y = ly >= s.y - EDGE_BAND_RADIUS && ly <= s.y + s.h + EDGE_BAND_RADIUS;
    if strict_band
        && !(in_x && (d_top <= EDGE_BAND_RADIUS || d_bottom <= EDGE_BAND_RADIUS)
            || in_y && (d_left <= EDGE_BAND_RADIUS || d_right <= EDGE_BAND_RADIUS))
    {
        return None;
    }

    let edge = if d_top <= d_bottom && d_top <= d_left && d_top <= d_right {
        DockPosition::Top
    } else if d_bottom <= d_left && d_bottom <= d_right {
        DockPosition::Bottom
    } else if d_left <= d_right {
        DockPosition::Left
    } else {
        DockPosition::Right
    };

    let raw = match edge {
        DockPosition::Top | DockPosition::Bottom => {
            let coord = ((lx - s.x) / s.w.max(1.0)) * display.0;
            edge_offset_for_coord(display.0, coord)
        }
        DockPosition::Left | DockPosition::Right => {
            let coord = ((ly - s.y) / s.h.max(1.0)) * display.1;
            edge_offset_for_coord(display.1, coord)
        }
    };
    let snapped = snap_offset(raw);
    let at = resolve_non_overlapping_offset(edge, snapped, policy, ignore_index)?;
    Some(HotZonePlace::edge(edge, at))
}

impl Editor {
    #[cfg(test)]
    pub(super) fn screen_bounds(&self) -> Option<Rect> {
        let s = self.screen_rect?;
        Some(Rect {
            x: self.canvas_origin.0 + s.x,
            y: self.canvas_origin.1 + s.y,
            w: s.w,
            h: s.h,
        })
    }

    pub(super) fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    fn hit_test(&self, (lx, ly): (f32, f32)) -> Option<usize> {
        let pad = 6.0;
        self.hits
            .iter()
            .filter(|h| {
                lx >= h.rect.x - pad
                    && lx <= h.rect.x + h.rect.w + pad
                    && ly >= h.rect.y - pad
                    && ly <= h.rect.y + h.rect.h + pad
            })
            .min_by(|a, b| {
                let da = (lx - (a.rect.x + a.rect.w * 0.5)).hypot(ly - (a.rect.y + a.rect.h * 0.5));
                let db = (lx - (b.rect.x + b.rect.w * 0.5)).hypot(ly - (b.rect.y + b.rect.h * 0.5));
                da.total_cmp(&db)
            })
            .map(|h| h.index)
    }

    /// Route pointer gestures inside the Zones Overview canvas. Returns `true`
    /// when a drag or interaction requires a repaint.
    pub(super) fn route(&mut self, host: &mut SettingsHost, input: &Input) -> bool {
        let Some((_, Panel::Zones { policy, .. })) = host.panel.as_ref() else {
            self.drag = None;
            return false;
        };
        if host.overlay_open {
            self.drag = None;
            return false;
        }
        let Some(s) = self.screen_rect else {
            return false;
        };
        let (cx, cy) = input.cursor();
        let local = (cx - self.canvas_origin.0, cy - self.canvas_origin.1);
        let pressed = input.mouse_pressed(MouseButton::Left);
        let down = input.mouse_down(MouseButton::Left);

        if let Some(drag) = &mut self.drag {
            if down {
                if let Some(next) = project_to_perimeter(
                    local,
                    s,
                    self.display,
                    drag.allow_corners,
                    &drag.policy,
                    Some(drag.index),
                    false,
                ) && next != drag.last_place
                {
                    drag.last_place = next;
                    drag.moved = true;
                    host.zone_event = Some(ZoneEvent::Move {
                        index: drag.index,
                        place: next,
                        dragging: true,
                    });
                    return true;
                }
                return false;
            } else {
                let Some(finished) = self.drag.take() else {
                    return false;
                };
                if finished.moved {
                    host.zone_event = Some(ZoneEvent::Move {
                        index: finished.index,
                        place: finished.last_place,
                        dragging: false,
                    });
                    return true;
                }
                return false;
            }
        }

        if pressed {
            if let Some(index) = self.hit_test(local) {
                if let Some(binding) = policy.bindings.get(index) {
                    let allow_corners = binding.target.capability().allow_corners
                        && binding
                            .secondary
                            .is_none_or(|t| t.capability().allow_corners);
                    self.drag = Some(DragState {
                        index,
                        allow_corners,
                        policy: policy.clone(),
                        last_place: binding.place,
                        moved: false,
                    });
                    host.zone_event = Some(ZoneEvent::Select(index));
                    return true;
                }
            } else if let Some(place) =
                project_to_perimeter(local, s, self.display, true, policy, None, true)
            {
                host.zone_event = Some(ZoneEvent::SelectEmpty(place));
                return true;
            }
        }

        let hovered_binding = self.hit_test(local);
        let hovered_place = if hovered_binding.is_some() {
            None
        } else {
            project_to_perimeter(local, s, self.display, true, policy, None, true)
        };
        if hovered_binding != self.hovered_binding || hovered_place != self.hovered_place {
            self.hovered_binding = hovered_binding;
            self.hovered_place = hovered_place;
            host.zone_event = Some(ZoneEvent::Hover {
                binding: hovered_binding,
                place: hovered_place,
            });
            return true;
        }
        false
    }

    pub(super) fn advance(
        &mut self,
        selected: Option<usize>,
        policy: &HotZonePolicy,
        preview_secondary: bool,
        replay: bool,
        dt: f32,
        reduced: bool,
    ) -> bool {
        let active = selected.and_then(|i| policy.bindings.get(i)).map(|b| {
            let (target, trigger, secondary) = if preview_secondary && let Some(sec) = b.secondary {
                (sec, HotZoneTrigger::Click, true)
            } else {
                (b.target, b.trigger, false)
            };
            PreviewKey {
                place: b.place,
                target,
                trigger,
                secondary,
            }
        });

        let Some(key) = active else {
            self.preview_key = None;
            self.elapsed_ms = 0.0;
            return false;
        };

        let lead = match key.trigger {
            HotZoneTrigger::Hover => HOVER_DWELL_MS,
            HotZoneTrigger::Click => CLICK_PULSE_MS,
        };
        let total = lead + REVEAL_MS;

        if self.drag.is_some() {
            // While dragging, show the steady landing silhouette without replaying.
            self.preview_key = Some(key);
            self.elapsed_ms = total;
            return false;
        }

        if reduced {
            self.preview_key = Some(key);
            self.elapsed_ms = total;
            return false;
        }

        if replay || self.preview_key != Some(key) {
            self.preview_key = Some(key);
            self.elapsed_ms = 0.0;
            return true;
        }

        if self.elapsed_ms < total {
            self.elapsed_ms = (self.elapsed_ms + dt * 1000.0).min(total);
            return self.elapsed_ms < total;
        }
        false
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn paint(
        &mut self,
        c: &CanvasCommands<'_>,
        r: Rect,
        display: (f32, f32),
        selected: Option<usize>,
        empty_place: Option<HotZonePlace>,
        policy: &HotZonePolicy,
        preview_secondary: bool,
        image: Option<&Image>,
    ) {
        let s = screen(r.w, r.h, display);
        self.canvas_origin = (r.x, r.y);
        self.screen_rect = Some(s);
        self.display = display;
        self.hits.clear();

        let accent = rgba(40, 113, 240, 255);
        let white = rgba(245, 249, 255, 255);
        let dark = rgba(24, 32, 48, 235);

        // 1. Mini desktop background (wallpaper + screen bezel).
        background(c, s, image);

        // 2. Live Overview preview of the selected binding's triggered effect.
        let active_binding = selected.and_then(|i| policy.bindings.get(i)).copied();
        paint_overview_scene(
            c,
            s,
            display,
            active_binding,
            policy.dock_edge(),
            preview_secondary,
            self.drag.is_some(),
            self.elapsed_ms,
        );

        // Screen border frame on top of interior scene.
        c.stroke_rrect(s.x, s.y, s.w, s.h, 10.0, 0.0, rgba(24, 32, 48, 200), 1.8);

        // 3. Snap tick marks along the active edge while dragging.
        if let Some(drag) = &self.drag
            && let HotZonePlace::Edge { edge, .. } = drag.last_place
        {
            for stop in SNAP_STOPS {
                let (tx, ty) = place_center(
                    HotZonePlace::edge(edge, EdgeOffset::clamped(stop)),
                    s,
                    display,
                );
                let tick = rgba(255, 255, 255, 165);
                if matches!(edge, DockPosition::Top | DockPosition::Bottom) {
                    c.fill_rect(tx - 0.75, ty - 7.0, 1.5, 14.0, tick);
                } else {
                    c.fill_rect(tx - 7.0, ty - 0.75, 14.0, 1.5, tick);
                }
            }
        }

        // 4. Subtle bezel-flush corner guides for unbound corners.
        c.save();
        c.clip_rect(s.x, s.y, s.w, s.h);
        for corner in Corner::ALL {
            if policy.binding_at_corner(corner).is_none() {
                let (cx, cy) = corner_xy(corner, s);
                let r_guide = 10.0;
                c.fill_rrect(
                    cx - r_guide,
                    cy - r_guide,
                    r_guide * 2.0,
                    r_guide * 2.0,
                    r_guide,
                    0.0,
                    rgba(24, 32, 48, 95),
                );
                c.stroke_rrect(
                    cx - r_guide,
                    cy - r_guide,
                    r_guide * 2.0,
                    r_guide * 2.0,
                    r_guide,
                    0.0,
                    rgba(255, 255, 255, 115),
                    1.0,
                );
            }
        }

        // 5. All resolved bound zones drawn with distinct bezel-flush Edge vs Corner styling.
        let resolved = resolve_hot_zones(&policy.bindings, display);
        for item in resolved {
            let rect = zone_visual_rect(item.geometry, s, display);
            self.hits.push(HitZone {
                index: item.binding_index,
                rect,
            });
            let is_selected = selected == Some(item.binding_index);
            let is_hovered = self.hovered_binding == Some(item.binding_index);
            let fill = if is_selected {
                accent
            } else if is_hovered {
                rgba(48, 66, 98, 245)
            } else {
                dark
            };
            let stroke = if is_selected {
                white
            } else {
                rgba(245, 249, 255, 200)
            };
            let stroke_w = if is_selected { 2.0 } else { 1.3 };

            match item.geometry {
                ResolvedZoneGeometry::Corner(corner) => {
                    // Bezel-flush quarter-arc hugging the inner screen vertex.
                    let (cx, cy) = corner_xy(corner, s);
                    let arc_r = if is_selected {
                        22.0
                    } else if is_hovered {
                        19.0
                    } else {
                        17.0
                    };
                    c.fill_rrect(
                        cx - arc_r,
                        cy - arc_r,
                        arc_r * 2.0,
                        arc_r * 2.0,
                        arc_r,
                        0.0,
                        fill,
                    );
                    c.stroke_rrect(
                        cx - arc_r,
                        cy - arc_r,
                        arc_r * 2.0,
                        arc_r * 2.0,
                        arc_r,
                        0.0,
                        stroke,
                        stroke_w,
                    );
                    let inset = arc_r * 0.46;
                    let ix = if matches!(corner, Corner::TopLeft | Corner::BottomLeft) {
                        cx + inset
                    } else {
                        cx - inset
                    };
                    let iy = if matches!(corner, Corner::TopLeft | Corner::TopRight) {
                        cy + inset
                    } else {
                        cy - inset
                    };
                    symbol(c, ix, iy, item.binding.target, white);
                    if item.binding.secondary.is_some() {
                        c.fill_rrect(
                            ix + 4.0,
                            iy - 6.0,
                            5.0,
                            5.0,
                            2.5,
                            0.0,
                            rgba(255, 183, 72, 255),
                        );
                    }
                }
                ResolvedZoneGeometry::Edge { edge, .. } => {
                    // Bezel-flush edge tab: flat against screen bezel, rounded inward.
                    let thick = if is_selected {
                        11.0
                    } else if is_hovered {
                        9.5
                    } else {
                        8.0
                    };
                    let tab = match edge {
                        DockPosition::Top => Rect {
                            x: rect.x,
                            y: s.y - thick,
                            w: rect.w,
                            h: thick * 2.0,
                        },
                        DockPosition::Bottom => Rect {
                            x: rect.x,
                            y: s.y + s.h - thick,
                            w: rect.w,
                            h: thick * 2.0,
                        },
                        DockPosition::Left => Rect {
                            x: s.x - thick,
                            y: rect.y,
                            w: thick * 2.0,
                            h: rect.h,
                        },
                        DockPosition::Right => Rect {
                            x: s.x + s.w - thick,
                            y: rect.y,
                            w: thick * 2.0,
                            h: rect.h,
                        },
                    };
                    c.fill_rrect(tab.x, tab.y, tab.w, tab.h, thick, 0.0, fill);
                    c.stroke_rrect(tab.x, tab.y, tab.w, tab.h, thick, 0.0, stroke, stroke_w);
                    // Subtle inner grip line along the tab axis.
                    let cx = rect.x + rect.w * 0.5;
                    let cy = rect.y + rect.h * 0.5;
                    match edge {
                        DockPosition::Top => {
                            c.fill_rrect(cx - 6.0, s.y + thick * 0.42, 12.0, 2.0, 1.0, 0.0, white)
                        }
                        DockPosition::Bottom => c.fill_rrect(
                            cx - 6.0,
                            s.y + s.h - thick * 0.42 - 2.0,
                            12.0,
                            2.0,
                            1.0,
                            0.0,
                            white,
                        ),
                        DockPosition::Left => {
                            c.fill_rrect(s.x + thick * 0.42, cy - 6.0, 2.0, 12.0, 1.0, 0.0, white)
                        }
                        DockPosition::Right => c.fill_rrect(
                            s.x + s.w - thick * 0.42 - 2.0,
                            cy - 6.0,
                            2.0,
                            12.0,
                            1.0,
                            0.0,
                            white,
                        ),
                    }
                    if item.binding.secondary.is_some() {
                        let (dx, dy) = match edge {
                            DockPosition::Top => (rect.x + rect.w - 8.0, s.y + 3.0),
                            DockPosition::Bottom => (rect.x + rect.w - 8.0, s.y + s.h - 8.0),
                            DockPosition::Left => (s.x + 3.0, rect.y + rect.h - 8.0),
                            DockPosition::Right => (s.x + s.w - 8.0, rect.y + rect.h - 8.0),
                        };
                        c.fill_rrect(dx, dy, 5.0, 5.0, 2.5, 0.0, rgba(255, 183, 72, 255));
                    }
                }
            }
        }
        c.restore();

        // 6. Selected empty candidate marker (`+`).
        if selected.is_none()
            && let Some(place) = empty_place
        {
            let (cx, cy) = place_center(place, s, display);
            c.fill_rrect(cx - 9.0, cy - 9.0, 18.0, 18.0, 9.0, 0.0, accent);
            c.stroke_rrect(cx - 9.0, cy - 9.0, 18.0, 18.0, 9.0, 0.0, white, 1.6);
            c.fill_rect(cx - 4.0, cy - 1.0, 8.0, 2.0, white);
            c.fill_rect(cx - 1.0, cy - 4.0, 2.0, 8.0, white);
        }
    }
}

fn ease_out_cubic(t: f32) -> f32 {
    let u = 1.0 - t.clamp(0.0, 1.0);
    1.0 - u * u * u
}

/// Compute a sheet's scaled rectangle inside `s` using the exact same anchor
/// formula as `tessera_shell::components::sheet::sheet_layout`.
fn mini_sheet_rect(
    s: Rect,
    display: (f32, f32),
    place: HotZonePlace,
    card_w: f32,
    card_h: f32,
) -> Rect {
    let margin = 6.0;
    let anchor = place.as_sheet_anchor();
    let sx = s.w / display.0.max(1.0);
    let sy = s.h / display.1.max(1.0);
    let align = |start: f32, end: f32, size: f32, length: f32, scale: f32| {
        let raw = if anchor.at == EdgeOffset::START {
            start
        } else if anchor.at == EdgeOffset::END {
            end - size
        } else {
            let center = edge_center_for_offset(length, anchor.at).unwrap_or(length * 0.5);
            start - margin + center * scale - size * 0.5
        };
        raw.clamp(start, (end - size).max(start))
    };
    let left = s.x + margin;
    let right = s.x + s.w - margin;
    let top = s.y + margin;
    let bottom = s.y + s.h - margin;
    let (x, y) = match anchor.edge {
        DockPosition::Top => (align(left, right, card_w, display.0, sx), top),
        DockPosition::Bottom => (align(left, right, card_w, display.0, sx), bottom - card_h),
        DockPosition::Left => (left, align(top, bottom, card_h, display.1, sy)),
        DockPosition::Right => (right - card_w, align(top, bottom, card_h, display.1, sy)),
    };
    Rect {
        x,
        y,
        w: card_w,
        h: card_h,
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_overview_scene(
    c: &CanvasCommands<'_>,
    s: Rect,
    display: (f32, f32),
    binding: Option<HotZoneBinding>,
    dock_edge: Option<DockPosition>,
    preview_secondary: bool,
    dragging: bool,
    elapsed_ms: f32,
) {
    let active = binding.map(|b| {
        if preview_secondary && let Some(sec) = b.secondary {
            (b.place, sec, HotZoneTrigger::Click)
        } else {
            (b.place, b.target, b.trigger)
        }
    });

    let (lead_t, reveal_t) = match active {
        Some((_, _, trigger)) => {
            let lead = match trigger {
                HotZoneTrigger::Hover => HOVER_DWELL_MS,
                HotZoneTrigger::Click => CLICK_PULSE_MS,
            };
            let lt = (elapsed_ms / lead).clamp(0.0, 1.0);
            let rt = ease_out_cubic(((elapsed_ms - lead) / REVEAL_MS).clamp(0.0, 1.0));
            (lt, rt)
        }
        None => (0.0, 0.0),
    };

    // Clip all interior overview chrome neatly to the mini screen.
    c.save();
    c.clip_rect(s.x, s.y, s.w, s.h);

    // Base simulated desktop windows (react to Overview and ShowDesktop).
    let win1_base = Rect {
        x: s.x + s.w * 0.12,
        y: s.y + s.h * 0.18,
        w: s.w * 0.44,
        h: s.h * 0.56,
    };
    let win2_base = Rect {
        x: s.x + s.w * 0.46,
        y: s.y + s.h * 0.28,
        w: s.w * 0.40,
        h: s.h * 0.48,
    };

    let (w1, w2, overview_focus) = match active {
        Some((_, HotZoneTarget::Overview, _)) => {
            let t = reveal_t;
            let lerp_r = |a: Rect, b: Rect| Rect {
                x: a.x + (b.x - a.x) * t,
                y: a.y + (b.y - a.y) * t,
                w: a.w + (b.w - a.w) * t,
                h: a.h + (b.h - a.h) * t,
            };
            let o1 = Rect {
                x: s.x + s.w * 0.10,
                y: s.y + s.h * 0.24,
                w: s.w * 0.36,
                h: s.h * 0.46,
            };
            let o2 = Rect {
                x: s.x + s.w * 0.54,
                y: s.y + s.h * 0.24,
                w: s.w * 0.36,
                h: s.h * 0.46,
            };
            (lerp_r(win1_base, o1), lerp_r(win2_base, o2), t)
        }
        Some((_, HotZoneTarget::ShowDesktop, _)) => {
            let shift = reveal_t * s.w * 0.52;
            (
                Rect {
                    x: win1_base.x - shift,
                    ..win1_base
                },
                Rect {
                    x: win2_base.x + shift,
                    ..win2_base
                },
                0.0,
            )
        }
        _ => (win1_base, win2_base, 0.0),
    };

    paint_mock_window(c, w1, overview_focus > 0.3);
    paint_mock_window(c, w2, false);

    // Subtle resting Dock silhouette if mounted and not currently previewing Dock itself.
    if let Some(edge) = dock_edge
        && !matches!(active, Some((_, HotZoneTarget::Dock, _)))
    {
        paint_mini_dock(c, s, edge, 0.35);
    }

    // Active target effect.
    if let Some((place, target, trigger)) = active {
        // Distinct Edge vs Corner trigger cue (Hover charge vs Click pulse).
        if !dragging && lead_t > 0.01 && lead_t < 1.0 {
            let alpha = ((1.0 - lead_t) * 225.0) as u8;
            match place {
                HotZonePlace::Corner { corner } => {
                    let (cx, cy) = corner_xy(corner, s);
                    match trigger {
                        HotZoneTrigger::Hover => {
                            let r = 18.0 + lead_t * 14.0;
                            c.fill_rrect(
                                cx - r,
                                cy - r,
                                r * 2.0,
                                r * 2.0,
                                r,
                                0.0,
                                rgba(96, 168, 255, (lead_t * 150.0) as u8),
                            );
                        }
                        HotZoneTrigger::Click => {
                            let r = 20.0 + lead_t * 18.0;
                            c.stroke_rrect(
                                cx - r,
                                cy - r,
                                r * 2.0,
                                r * 2.0,
                                r,
                                0.0,
                                rgba(120, 185, 255, alpha),
                                2.2,
                            );
                        }
                    }
                }
                HotZonePlace::Edge { edge, at } => {
                    let (tx, ty) = place_center(HotZonePlace::edge(edge, at), s, display);
                    let span = (s.w * 0.16).clamp(24.0, 48.0);
                    let depth = 8.0 + lead_t * 10.0;
                    let pulse = match edge {
                        DockPosition::Top => Rect {
                            x: tx - span * 0.5,
                            y: s.y - depth,
                            w: span,
                            h: depth * 2.0,
                        },
                        DockPosition::Bottom => Rect {
                            x: tx - span * 0.5,
                            y: s.y + s.h - depth,
                            w: span,
                            h: depth * 2.0,
                        },
                        DockPosition::Left => Rect {
                            x: s.x - depth,
                            y: ty - span * 0.5,
                            w: depth * 2.0,
                            h: span,
                        },
                        DockPosition::Right => Rect {
                            x: s.x + s.w - depth,
                            y: ty - span * 0.5,
                            w: depth * 2.0,
                            h: span,
                        },
                    };
                    match trigger {
                        HotZoneTrigger::Hover => c.fill_rrect(
                            pulse.x,
                            pulse.y,
                            pulse.w,
                            pulse.h,
                            depth,
                            0.0,
                            rgba(96, 168, 255, (lead_t * 155.0) as u8),
                        ),
                        HotZoneTrigger::Click => c.stroke_rrect(
                            pulse.x,
                            pulse.y,
                            pulse.w,
                            pulse.h,
                            depth,
                            0.0,
                            rgba(120, 185, 255, alpha),
                            2.0,
                        ),
                    }
                }
            }
        }

        match target {
            HotZoneTarget::ControlCenter => {
                let card = mini_sheet_rect(s, display, place, s.w * 0.28, s.h * 0.54);
                let slide = slide_rect(card, place.as_sheet_anchor().edge, 1.0 - reveal_t, 16.0);
                paint_mini_control_center(c, slide, dragging, reveal_t);
            }
            HotZoneTarget::Notifications => {
                let card = mini_sheet_rect(s, display, place, s.w * 0.29, s.h * 0.44);
                let slide = slide_rect(card, place.as_sheet_anchor().edge, 1.0 - reveal_t, 16.0);
                paint_mini_notifications(c, slide, dragging, reveal_t);
            }
            HotZoneTarget::Dock => {
                if let Some(edge) = place.dock_edge() {
                    paint_mini_dock(c, s, edge, if dragging { 0.8 } else { reveal_t });
                }
            }
            HotZoneTarget::GlanceHud => {
                let card = mini_sheet_rect(s, display, place, s.w * 0.26, s.h * 0.22);
                let slide = slide_rect(card, place.as_sheet_anchor().edge, 1.0 - reveal_t, 10.0);
                paint_mini_glance(c, slide, dragging, reveal_t);
            }
            HotZoneTarget::Pivot => {
                let alpha = (reveal_t * 95.0) as u8;
                c.fill_rect(s.x, s.y, s.w, s.h, rgba(12, 16, 26, alpha));
                let pw = s.w * 0.42;
                let ph = s.h * 0.48;
                let pr = Rect {
                    x: s.x + (s.w - pw) * 0.5,
                    y: s.y + (s.h - ph) * 0.5 + (1.0 - reveal_t) * 8.0,
                    w: pw,
                    h: ph,
                };
                paint_mini_pivot(c, pr, reveal_t);
            }
            HotZoneTarget::Overview => {
                // Workspace indicator pills along top of overview.
                let alpha = (reveal_t * 210.0) as u8;
                for i in 0..3 {
                    let bx = s.x + s.w * 0.5 - 16.0 + i as f32 * 13.0;
                    let fill = if i == 0 {
                        rgba(110, 175, 255, alpha)
                    } else {
                        rgba(255, 255, 255, (alpha as f32 * 0.55) as u8)
                    };
                    c.fill_rrect(bx, s.y + 10.0, 8.0, 5.0, 2.5, 0.0, fill);
                }
            }
            HotZoneTarget::ShowDesktop => {}
        }
    }

    c.restore();
}

fn slide_rect(mut r: Rect, edge: DockPosition, progress: f32, dist: f32) -> Rect {
    let off = progress * dist;
    match edge {
        DockPosition::Top => r.y -= off,
        DockPosition::Bottom => r.y += off,
        DockPosition::Left => r.x -= off,
        DockPosition::Right => r.x += off,
    }
    r
}

fn paint_mock_window(c: &CanvasCommands<'_>, r: Rect, highlighted: bool) {
    c.fill_rrect(r.x, r.y, r.w, r.h, 5.0, 0.0, rgba(240, 245, 255, 58));
    c.fill_rrect(r.x, r.y, r.w, 9.0, 5.0, 0.0, rgba(240, 245, 255, 72));
    for i in 0..3 {
        c.fill_rrect(
            r.x + 4.0 + i as f32 * 5.0,
            r.y + 3.0,
            3.0,
            3.0,
            1.5,
            0.0,
            rgba(255, 255, 255, 130),
        );
    }
    c.stroke_rrect(
        r.x,
        r.y,
        r.w,
        r.h,
        5.0,
        0.0,
        if highlighted {
            rgba(104, 168, 255, 235)
        } else {
            rgba(255, 255, 255, 75)
        },
        if highlighted { 1.6 } else { 0.9 },
    );
}

fn paint_mini_control_center(c: &CanvasCommands<'_>, r: Rect, ghost: bool, reveal: f32) {
    let a = ((if ghost { 0.55 } else { 0.92 }) * reveal * 255.0) as u8;
    if a == 0 {
        return;
    }
    c.fill_rrect(r.x, r.y, r.w, r.h, 7.0, 0.0, rgba(24, 33, 52, a));
    c.stroke_rrect(
        r.x,
        r.y,
        r.w,
        r.h,
        7.0,
        0.0,
        rgba(125, 180, 255, if ghost { 220 } else { 140 }),
        if ghost { 1.4 } else { 1.0 },
    );
    if ghost {
        return;
    }
    let pad = 5.0;
    let tw = (r.w - pad * 3.0) * 0.5;
    let th = (r.h * 0.42 - pad * 2.0).max(6.0);
    for row in 0..2 {
        for col in 0..2 {
            let fill = if row == 0 && col == 0 {
                rgba(66, 138, 245, a)
            } else {
                rgba(255, 255, 255, (a as f32 * 0.16) as u8)
            };
            c.fill_rrect(
                r.x + pad + col as f32 * (tw + pad),
                r.y + pad + row as f32 * (th + pad),
                tw,
                th,
                3.0,
                0.0,
                fill,
            );
        }
    }
    // Two slider bars at bottom.
    for i in 0..2 {
        let sy = r.y + r.h - 14.0 + i as f32 * 7.0;
        c.fill_rrect(
            r.x + pad,
            sy,
            r.w - pad * 2.0,
            3.5,
            1.75,
            0.0,
            rgba(255, 255, 255, 48),
        );
        c.fill_rrect(
            r.x + pad,
            sy,
            (r.w - pad * 2.0) * if i == 0 { 0.7 } else { 0.5 },
            3.5,
            1.75,
            0.0,
            rgba(105, 170, 255, a),
        );
    }
}

fn paint_mini_notifications(c: &CanvasCommands<'_>, r: Rect, ghost: bool, reveal: f32) {
    let a = ((if ghost { 0.55 } else { 0.92 }) * reveal * 255.0) as u8;
    if a == 0 {
        return;
    }
    let gap = 4.0;
    let row_h = ((r.h - gap * 2.0) / 3.0).max(8.0);
    for i in 0..3 {
        let y = r.y + i as f32 * (row_h + gap);
        c.fill_rrect(r.x, y, r.w, row_h, 5.0, 0.0, rgba(24, 33, 52, a));
        c.stroke_rrect(
            r.x,
            y,
            r.w,
            row_h,
            5.0,
            0.0,
            rgba(255, 195, 95, if ghost { 200 } else { 110 }),
            1.0,
        );
        if !ghost {
            c.fill_rrect(
                r.x + 5.0,
                y + 4.0,
                r.w * 0.45,
                2.5,
                1.0,
                0.0,
                rgba(240, 245, 255, a),
            );
            c.fill_rrect(
                r.x + 5.0,
                y + 9.0,
                r.w * 0.72,
                2.0,
                1.0,
                0.0,
                rgba(240, 245, 255, (a as f32 * 0.45) as u8),
            );
        }
    }
}

fn paint_mini_glance(c: &CanvasCommands<'_>, r: Rect, ghost: bool, reveal: f32) {
    let a = ((if ghost { 0.55 } else { 0.92 }) * reveal * 255.0) as u8;
    if a == 0 {
        return;
    }
    c.fill_rrect(r.x, r.y, r.w, r.h, 6.0, 0.0, rgba(24, 33, 52, a));
    c.stroke_rrect(
        r.x,
        r.y,
        r.w,
        r.h,
        6.0,
        0.0,
        rgba(120, 210, 195, if ghost { 220 } else { 140 }),
        1.0,
    );
    if !ghost {
        c.fill_rrect(
            r.x + 6.0,
            r.y + 6.0,
            r.w * 0.4,
            4.5,
            2.0,
            0.0,
            rgba(245, 249, 255, a),
        );
        c.fill_rrect(
            r.x + 6.0,
            r.y + r.h - 9.0,
            r.w * 0.65,
            2.5,
            1.2,
            0.0,
            rgba(245, 249, 255, (a as f32 * 0.5) as u8),
        );
    }
}

fn paint_mini_pivot(c: &CanvasCommands<'_>, r: Rect, reveal: f32) {
    let a = (0.94 * reveal * 255.0) as u8;
    if a == 0 {
        return;
    }
    c.fill_rrect(r.x, r.y, r.w, r.h, 8.0, 0.0, rgba(24, 33, 52, a));
    c.stroke_rrect(r.x, r.y, r.w, r.h, 8.0, 0.0, rgba(255, 255, 255, 95), 1.0);
    // Search bar.
    c.fill_rrect(
        r.x + 6.0,
        r.y + 6.0,
        r.w - 12.0,
        8.0,
        4.0,
        0.0,
        rgba(255, 255, 255, 45),
    );
    // 3x2 app grid.
    let cols = 3;
    let cell = ((r.w - 20.0) / cols as f32).min(12.0);
    let gx = r.x + (r.w - (cell * 3.0 + 8.0)) * 0.5;
    let colors = [
        rgba(96, 170, 255, a),
        rgba(255, 157, 83, a),
        rgba(123, 106, 232, a),
        rgba(38, 191, 145, a),
        rgba(242, 114, 145, a),
        rgba(110, 198, 255, a),
    ];
    for (idx, color) in colors.into_iter().enumerate() {
        let col = (idx % 3) as f32;
        let row = (idx / 3) as f32;
        c.fill_rrect(
            gx + col * (cell + 4.0),
            r.y + 19.0 + row * (cell + 4.0),
            cell,
            cell,
            3.0,
            0.0,
            color,
        );
    }
}

fn paint_mini_dock(c: &CanvasCommands<'_>, s: Rect, edge: DockPosition, strength: f32) {
    if strength <= 0.01 {
        return;
    }
    let a = (strength * 235.0) as u8;
    let vertical = edge.is_vertical();
    let (w, h) = if vertical {
        (13.0, (s.h * 0.44).clamp(36.0, 72.0))
    } else {
        ((s.w * 0.42).clamp(48.0, 96.0), 13.0)
    };
    let inset = 4.0;
    let (x, y) = match edge {
        DockPosition::Top => (s.x + (s.w - w) * 0.5, s.y + inset),
        DockPosition::Bottom => (s.x + (s.w - w) * 0.5, s.y + s.h - inset - h),
        DockPosition::Left => (s.x + inset, s.y + (s.h - h) * 0.5),
        DockPosition::Right => (s.x + s.w - inset - w, s.y + (s.h - h) * 0.5),
    };
    c.fill_rrect(x, y, w, h, 5.5, 0.0, rgba(22, 30, 48, a));
    let colors = [
        rgba(96, 170, 255, a),
        rgba(255, 157, 83, a),
        rgba(123, 106, 232, a),
        rgba(38, 191, 145, a),
    ];
    for (i, color) in colors.into_iter().enumerate() {
        if vertical {
            let iy = y + 6.0 + i as f32 * ((h - 12.0) / 4.0);
            c.fill_rrect(x + 3.0, iy, 7.0, 7.0, 2.0, 0.0, color);
        } else {
            let ix = x + 6.0 + i as f32 * ((w - 12.0) / 4.0);
            c.fill_rrect(ix, y + 3.0, 7.0, 7.0, 2.0, 0.0, color);
        }
    }
}

fn symbol(c: &CanvasCommands<'_>, x: f32, y: f32, target: HotZoneTarget, ink: u32) {
    let mark = |a: f32, b: f32, w: f32, h: f32| c.fill_rrect(x + a, y + b, w, h, 1.0, 0.0, ink);
    match target {
        HotZoneTarget::Dock => {
            for i in [-4.0, -1.0, 2.0] {
                mark(i, 0.0, 2.0, 3.0);
            }
            mark(-5.0, 4.0, 10.0, 1.0);
        }
        HotZoneTarget::ControlCenter => {
            for i in [-3.0, 2.0] {
                mark(-5.0, i, 10.0, 1.5);
                mark(i - 1.0, i - 1.0, 3.0, 3.5);
            }
        }
        HotZoneTarget::Notifications => {
            mark(-3.0, -4.0, 6.0, 6.0);
            mark(-5.0, 1.0, 10.0, 2.0);
            mark(-1.0, 4.0, 2.0, 1.0);
        }
        HotZoneTarget::GlanceHud => {
            mark(-5.0, -3.0, 10.0, 2.0);
            mark(-5.0, 1.0, 6.0, 2.0);
        }
        HotZoneTarget::ShowDesktop => {
            c.stroke_rrect(x - 5.0, y - 3.0, 10.0, 7.0, 1.0, 0.0, ink, 1.5)
        }
        HotZoneTarget::Overview => {
            mark(-5.0, -4.0, 4.0, 8.0);
            mark(0.0, -4.0, 5.0, 3.0);
            mark(0.0, 1.0, 5.0, 3.0);
        }
        HotZoneTarget::Pivot => {
            for i in [-4.0, 1.0] {
                for j in [-4.0, 1.0] {
                    mark(i, j, 3.0, 3.0);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projection_snaps_to_key_stops_and_blocks_overlapping_neighbors() {
        let s = screen(320.0, 200.0, (1920.0, 1080.0));
        let mut policy = HotZonePolicy::default();
        // Default has GlanceHud at Top 50% and ControlCenter at Top 75%.
        let near_center = (s.x + s.w * 0.505, s.y);
        let projected = project_to_perimeter(
            near_center,
            s,
            (1920.0, 1080.0),
            true,
            &policy,
            Some(1),
            false,
        )
        .unwrap();
        assert_eq!(
            projected,
            HotZonePlace::edge(DockPosition::Top, EdgeOffset::CENTER)
        );

        // Dragging index 1 onto ControlCenter (80%) must not collide with index 3.
        let on_cc = place_center(
            HotZonePlace::edge(DockPosition::Top, EdgeOffset::DEFAULT_TOP_CONTROLS),
            s,
            (1920.0, 1080.0),
        );
        let blocked =
            project_to_perimeter(on_cc, s, (1920.0, 1080.0), true, &policy, Some(1), false)
                .unwrap();
        let HotZonePlace::Edge { at, .. } = blocked else {
            panic!("expected edge");
        };
        assert!(at.abs_diff(EdgeOffset::DEFAULT_TOP_CONTROLS) >= MIN_EDGE_OFFSET_GAP);

        // Removing all bindings allows free placement anywhere including corners.
        policy.bindings.clear();
        let tl = corner_xy(Corner::TopLeft, s);
        assert_eq!(
            project_to_perimeter(tl, s, (1920.0, 1080.0), true, &policy, None, true),
            Some(HotZonePlace::corner(Corner::TopLeft))
        );
    }
}
