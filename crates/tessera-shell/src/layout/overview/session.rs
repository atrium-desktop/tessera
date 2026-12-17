//! One layout per open overview. Reflow and reveal have independent clocks.
use super::{
    LABEL_GAP, LABEL_HEIGHT, PreviewCell, Rect, SLOT_GAP, Window, WindowId, animated_target,
    lerp_rect, mission_control_layout,
};
use std::collections::HashMap;

const REFLOW_SECONDS: f32 = 0.18;

#[derive(Clone)]
struct Track {
    source: Rect,
    from: Rect,
    placed: Rect,
    target: Rect,
    visible: Rect,
    emphasis: f32,
}

/// Shared read-only with the compositor after the chrome scene is built.
#[derive(Clone, Default)]
pub struct OverviewLayout {
    bounds: Option<(Rect, Rect)>,
    tracks: HashMap<WindowId, Track>,
    elapsed: f32,
}

fn source(w: &Window) -> Rect {
    Rect {
        origin: w.position,
        size: w.size,
    }
}

fn clear(a: Rect, b: Rect) -> bool {
    let below = LABEL_GAP + LABEL_HEIGHT + SLOT_GAP;
    a.origin.x + a.size.w + SLOT_GAP <= b.origin.x
        || b.origin.x + b.size.w + SLOT_GAP <= a.origin.x
        || a.origin.y + a.size.h + below <= b.origin.y
        || b.origin.y + b.size.h + below <= a.origin.y
}

impl OverviewLayout {
    pub fn preview(&self, id: WindowId) -> Option<(Rect, f32)> {
        self.tracks.get(&id).map(|t| (t.visible, t.emphasis))
    }

    pub(crate) fn emphasis(&mut self, id: WindowId) -> Option<&mut f32> {
        self.tracks.get_mut(&id).map(|t| &mut t.emphasis)
    }

    pub(crate) fn moving(&self) -> bool {
        self.elapsed < REFLOW_SECONDS && !self.tracks.is_empty()
    }

    pub(crate) fn update(
        &mut self,
        display: Rect,
        area: Rect,
        windows: &[Window],
        reveal: f32,
        dt: f32,
        reduced_motion: bool,
    ) -> Vec<PreviewCell> {
        // Removal alone cannot invalidate separating constraints. Leave the
        // vacancy until the next open or geometry change so the item under
        // the pointer stays put, even after a long run of closes.
        let same_frame = self.bounds == Some((display, area));
        let mut edits = windows.iter().enumerate().filter_map(|(i, w)| {
            self.tracks
                .get(&w.id)
                .is_none_or(|t| t.source != source(w))
                .then_some(i)
        });
        let edit = edits.next();
        let changed = !same_frame || edit.is_some();
        let single_edit = same_frame && edit.is_some() && edits.next().is_none();
        let was_moving = self.moving();
        if !changed && self.tracks.len() != windows.len() {
            self.tracks = windows
                .iter()
                .filter_map(|w| self.tracks.remove(&w.id).map(|t| (w.id, t)))
                .collect();
        }
        if changed {
            let sources: Vec<_> = windows.iter().map(|w| (w.id, source(w))).collect();
            let mut moving = false;
            let mut targets = mission_control_layout(display, area, &sources);
            // A single new or moved client often fits without disturbing
            // anyone else. Existing targets are already mutually separated.
            if single_edit
                && let Some((edited, candidate)) = edit.and_then(|i| targets.get(i)).copied()
                && targets.iter().all(|(id, _)| {
                    *id == edited
                        || self
                            .tracks
                            .get(id)
                            .is_some_and(|t| clear(t.target, candidate))
                })
            {
                for (id, rect) in &mut targets {
                    if *id != edited {
                        *rect = self.tracks[id].target;
                    }
                }
            }
            let next = targets
                .into_iter()
                .zip(sources)
                .map(|((id, target), (_, source))| {
                    let old = self.tracks.get(&id);
                    // Rebase interrupted motion at the last presented placement,
                    // before applying the independent workspace reveal.
                    let from = old.map_or(target, |t| t.placed);
                    moving |= from != target;
                    (
                        id,
                        Track {
                            source,
                            from,
                            placed: from,
                            target,
                            visible: from,
                            emphasis: old.map_or(0.0, |t| t.emphasis),
                        },
                    )
                })
                .collect();
            self.tracks = next;
            self.bounds = Some((display, area));
            self.elapsed = if moving { 0.0 } else { REFLOW_SECONDS };
        }
        if reduced_motion {
            self.elapsed = REFLOW_SECONDS;
        } else if self.moving() && (!changed || was_moving) {
            // The first frame after an idle period may carry a long delta.
            // It predates the new targets and must not consume the transition.
            self.elapsed = (self.elapsed + dt.max(0.0)).min(REFLOW_SECONDS);
        }
        let t = crate::widgets::motion::smoothstep(self.elapsed / REFLOW_SECONDS);
        windows
            .iter()
            .filter_map(|w| {
                let track = self.tracks.get_mut(&w.id)?;
                track.placed = if t >= 1.0 {
                    track.target
                } else {
                    lerp_rect(track.from, track.target, t)
                };
                track.visible = animated_target(track.placed, track.source, reveal);
                Some(PreviewCell {
                    target: track.target,
                    visible: track.visible,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client(id: u64, x: i32, y: i32) -> Window {
        Window {
            id: WindowId(id),
            position: tessera_primitives::Point { x, y },
            size: tessera_primitives::Size { w: 400, h: 280 },
            ..Default::default()
        }
    }

    #[test]
    fn removal_and_restacking_keep_survivors_under_the_pointer() {
        let display = Rect::new(0, 0, 1200, 800);
        let mut layout = OverviewLayout::default();
        let mut clients = vec![
            client(1, 400, 250),
            client(2, 400, 250),
            client(3, 400, 250),
        ];
        let first = layout.update(display, display, &clients, 1.0, 0.0, false);
        clients.reverse();
        clients.remove(1);
        let next = layout.update(display, display, &clients, 1.0, 0.5, false);
        assert_eq!(next[0].visible, first[2].visible);
        assert_eq!(next[1].visible, first[0].visible);
        assert!(layout.preview(WindowId(2)).is_none());
        assert!(!layout.moving());
        let fresh = OverviewLayout::default().update(display, display, &clients, 1.0, 0.0, false);
        assert_ne!(fresh[0].visible, next[0].visible);
    }

    #[test]
    fn insertion_into_free_space_does_not_move_the_existing_target() {
        let display = Rect::new(0, 0, 2000, 1200);
        let mut layout = OverviewLayout::default();
        let clients = [client(1, 40, 40), client(2, 1550, 850)];
        let first = layout.update(display, display, &clients[..1], 1.0, 0.0, false);
        let next = layout.update(display, display, &clients, 1.0, 0.0, false);
        assert_eq!(first[0].target, next[0].target);
        assert!(clear(next[0].target, next[1].target));
        assert!(!layout.moving());
    }

    #[test]
    fn insertion_retargets_in_flight_and_reduced_motion_settles_immediately() {
        let display = Rect::new(0, 0, 1200, 800);
        let mut layout = OverviewLayout::default();
        let mut clients = vec![client(1, 400, 250)];
        let initial = layout.update(display, display, &clients, 1.0, 0.0, false)[0].visible;
        clients.push(client(2, 400, 250));
        let added = layout.update(display, display, &clients, 1.0, 3.0, false);
        assert_eq!(added[0].visible, initial);
        assert!(layout.moving());
        let mid = layout.update(display, display, &clients, 1.0, 0.09, false);
        assert_ne!(mid[0].visible, initial);
        assert_ne!(mid[0].visible, mid[0].target);
        assert_eq!(layout.preview(WindowId(1)).unwrap().0, mid[0].visible);
        clients[0].position.y = 0;
        let retarget = layout.update(display, display, &clients, 1.0, 0.0, false);
        assert_eq!(retarget[0].visible, mid[0].visible);
        let done = layout.update(display, display, &clients, 1.0, 0.0, true);
        assert_eq!(done[0].visible, done[0].target);
        assert!(!layout.moving());
    }

    #[test]
    fn refresh_rate_does_not_change_the_motion_path() {
        let display = Rect::new(0, 0, 1200, 800);
        let run = |hz| {
            let mut layout = OverviewLayout::default();
            let clients = [client(1, 400, 250), client(2, 400, 250)];
            layout.update(display, display, &clients[..1], 1.0, 0.0, false);
            layout.update(display, display, &clients, 1.0, 0.0, false);
            let mut samples = Vec::new();
            for i in 1..=hz / 5 {
                let cells = layout.update(display, display, &clients, 1.0, 1.0 / hz as f32, false);
                if i % (hz / 20) == 0 {
                    samples.push(cells[0].visible);
                }
            }
            assert!(!layout.moving());
            samples
        };
        assert_eq!(run(60), run(120));
        assert_eq!(run(120), run(240));
    }
}
