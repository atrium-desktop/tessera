//! Paint into the layout slot after Optics has resolved scrolling and sizing.
use crate::SettingsHost;
use optics_gfx::{Arena, Brush, CanvasCommands, FillRule, Path, rgba};
use optics_ui::{A11yRole, Input, MouseButton, Rect, Snapshot, Ui, sys};

#[derive(Default)]
pub(super) struct Preview {
    arena: Option<Arena>,
    motion: Motion,
    // Last presented bounds, in logical coordinates, after clipping.
    target: Option<Rect>,
}

#[derive(Default)]
struct Motion {
    progress: f32,
    offset: f32,
    drag: Option<Drag>,
    scroll_hold: f32,
}

struct Drag {
    start: (f32, f32),
    initial_offset: f32,
    moved: bool,
}

impl Motion {
    fn cancel_drag(&mut self) {
        self.drag = None;
        self.scroll_hold = 0.;
        self.offset = 0.;
    }

    fn update(&mut self, input: &Input, hit: bool, replay: bool, reduced: bool) -> bool {
        let dt = input.dt().max(0.);
        let (x, y) = input.cursor();
        if hit && input.mouse_pressed(MouseButton::Left) {
            self.scroll_hold = 0.;
            self.drag = Some(Drag {
                start: (x, y),
                initial_offset: self.offset,
                moved: false,
            });
        }
        let mut dragged = false;
        if let Some(drag) = &mut self.drag {
            let dx = x - drag.start.0;
            let dy = y - drag.start.1;
            drag.moved |= dx.abs().max(dy.abs()) >= 4.;
            dragged = drag.moved;
            // Wayland pointer leave releases held buttons with an off-window
            // sentinel. Never turn that sentinel into a full rotation.
            if dragged
                && x >= 0.
                && x < input.display_size().0
                && y >= 0.
                && y < input.display_size().1
            {
                self.offset = (drag.initial_offset + dx * 0.35).clamp(-74., 22.);
            }
            if !input.mouse_down(MouseButton::Left) {
                self.drag = None;
            }
        }
        if reduced {
            self.progress = 1.;
        } else if replay && !dragged {
            self.progress = 0.;
            self.offset = 0.;
        } else {
            self.progress = (self.progress + dt / 0.76).min(1.);
        }
        if self.scroll_hold > 0. {
            self.scroll_hold = (self.scroll_hold - dt).max(0.);
        } else if self.drag.is_none() {
            self.offset *= (-15. * dt).exp();
            if reduced || self.offset.abs() < 0.1 {
                self.offset = 0.;
            }
        }
        self.progress < 1. || (self.drag.is_none() && self.offset != 0.)
    }
}

pub(super) fn bounds(ui: &mut Ui, id: u64) -> Option<Rect> {
    // SAFETY: the current frame owns the node until the next build. Only
    // copy the final logical rectangle, never retain the node pointer.
    unsafe {
        let node = sys::optics_ui_find(ui.as_raw(), id);
        if node.is_null() {
            return None;
        }
        let r = sys::optics_ui_node_bounds(node);
        Some(Rect {
            x: r.x,
            y: r.y,
            w: r.w,
            h: r.h,
        })
    }
}

/// A preview shares the page's content clip and must leave overlays intact.
pub(super) fn canvas_slot(
    ui: &mut Ui,
    node: u64,
    snapshot: &Snapshot,
    host: &SettingsHost,
    input: &Input,
) -> Option<(Rect, Rect, Option<Rect>)> {
    let r = bounds(ui, node)?;
    let top = r.y.max(host.page_top);
    let bottom = (r.y + r.h).min(input.display_size().1);
    if bottom <= top || r.w <= 0. {
        return None;
    }
    let slot = Rect {
        y: top,
        h: bottom - top,
        ..r
    };
    let menu = if host.overlay_open {
        Some(
            snapshot
                .accessibility_nodes()
                .into_iter()
                .find(|n| n.role == A11yRole::Menu)?
                .bounds,
        )
    } else {
        None
    };
    Some((r, slot, menu))
}

// The canvas pass follows the UI snapshot. Exclude the compact page menu
// without hiding the entire illustration, including the parts beside it.
pub(super) fn visible_regions(slot: Rect, menu: Option<Rect>) -> [Rect; 4] {
    let Some(menu) = menu else {
        return [slot, Rect::ZERO, Rect::ZERO, Rect::ZERO];
    };
    let right = slot.x + slot.w;
    let bottom = slot.y + slot.h;
    let x0 = menu.x.clamp(slot.x, right);
    let x1 = (menu.x + menu.w).clamp(slot.x, right);
    let y0 = menu.y.clamp(slot.y, bottom);
    let y1 = (menu.y + menu.h).clamp(slot.y, bottom);
    [
        Rect {
            h: y0 - slot.y,
            ..slot
        },
        Rect {
            y: y1,
            h: bottom - y1,
            ..slot
        },
        Rect {
            y: y0,
            w: x0 - slot.x,
            h: y1 - y0,
            ..slot
        },
        Rect {
            x: x1,
            y: y0,
            w: right - x1,
            h: y1 - y0,
        },
    ]
}

impl Preview {
    pub(super) fn hit(&self, (x, y): (f32, f32)) -> bool {
        self.target
            .is_some_and(|r| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h)
    }

    pub(super) fn dragging(&self) -> bool {
        self.motion.drag.is_some()
    }

    // Route a predominantly horizontal two-finger gesture before Optics
    // consumes both axes in the page scroll area. Preserve vertical scrolling.
    pub(super) fn route_scroll(&mut self, input: &mut Input) -> bool {
        let (dx, dy) = input.scroll_pixels();
        if (dx == 0. && dy == 0.) || !self.hit(input.cursor()) || self.dragging() {
            return false;
        }
        let delta = if dx.abs() > dy.abs() {
            dx
        } else if input.mods() & optics_ui::mods::SHIFT != 0 {
            dy
        } else {
            return false;
        };
        self.motion.offset = (self.motion.offset + delta * 0.35).clamp(-74., 22.);
        // Keep the pose across gaps between wheel steps instead of springing
        // back against each incoming sample.
        self.motion.scroll_hold = 0.14 + input.dt();
        input.take_scroll_pixels();
        true
    }

    pub(super) fn render(
        &mut self,
        ui: &mut Ui,
        snapshot: &Snapshot,
        host: &SettingsHost,
        input: &Input,
        canvas: &CanvasCommands<'_>,
        scale: f32,
    ) -> Result<bool, optics_gfx::Error> {
        self.target = None;
        let Some(art) = host.illustration else {
            self.motion.cancel_drag();
            return Ok(false);
        };
        let Some((r, slot, menu)) = canvas_slot(ui, art.node, snapshot, host, input) else {
            self.motion.cancel_drag();
            return Ok(false);
        };
        if menu.is_some() {
            self.motion.cancel_drag();
        } else {
            self.target = Some(slot);
        }
        let hit = self.hit(input.cursor());
        let animating = menu.is_none()
            && self
                .motion
                .update(input, hit, art.replay, host.reduced_motion());
        let arena = match &mut self.arena {
            Some(arena) => arena,
            empty => empty.insert(Arena::with_capacity(8 * 1024)?),
        };
        for region in visible_regions(slot, menu) {
            if region.w <= 0. || region.h <= 0. {
                continue;
            }
            canvas.save();
            canvas.scale(scale, scale);
            canvas.clip_rect(region.x, region.y, region.w, region.h);
            canvas.translate(r.x + r.w / 2., r.y + r.h / 2.);
            let result = paint_device(
                canvas,
                arena,
                art.family,
                (r.w, r.h),
                self.motion.progress,
                self.motion.offset,
            );
            canvas.restore();
            result?;
        }
        Ok(animating)
    }
}

/// Draw a centered illustration in the caller's local coordinates. The
/// arena is scratch space and must not contain other live paths.
pub fn paint_device(
    canvas: &CanvasCommands<'_>,
    arena: &mut Arena,
    family: tessera_design::device::Family,
    size: (f32, f32),
    progress: f32,
    offset: f32,
) -> Result<(), optics_gfx::Error> {
    canvas.save();
    let (width, height) = tessera_design::device::VIEW_SIZE;
    let ratio = (size.0 / width).min(size.1 / height);
    canvas.scale(ratio, ratio);
    // Group consecutive same-colour quads (especially the keyboard) without
    // changing painter order. Twelve closed quads fit in 60 path segments.
    let mut quads = [[(0., 0.); 4]; 12];
    let mut used = 0;
    let mut color = 0;
    let mut result = Ok(());
    family.draw(progress, offset, |rgb, points| {
        if result.is_err() {
            return;
        }
        if used > 0 && (points.len() != 4 || rgb != color || used == quads.len()) {
            result = fill(
                canvas,
                arena,
                color,
                quads[..used].iter().map(|q| q.as_slice()),
            );
            used = 0;
            if result.is_err() {
                return;
            }
        }
        if let Ok(quad) = <[(_, _); 4]>::try_from(points) {
            color = rgb;
            quads[used] = quad;
            used += 1;
        } else {
            result = fill(canvas, arena, rgb, std::iter::once(points));
        }
    });
    if used > 0 {
        result = fill(
            canvas,
            arena,
            color,
            quads[..used].iter().map(|q| q.as_slice()),
        );
    }
    canvas.restore();
    result
}

fn fill<'a>(
    canvas: &CanvasCommands<'_>,
    arena: &mut Arena,
    rgb: u32,
    polygons: impl Iterator<Item = &'a [(f32, f32)]>,
) -> Result<(), optics_gfx::Error> {
    // fill_path consumes each batch synchronously.
    arena.reset();
    let path = Path::new(arena)?;
    for points in polygons {
        path.move_to(points[0].0, points[0].1);
        for &(x, y) in &points[1..] {
            path.line_to(x, y);
        }
        path.close();
    }
    if path.dropped_count() != 0 {
        return Err(optics_gfx::Error::from_raw(
            optics_gfx_sys::optics_gfx_result::OPTICS_GFX_ERROR_OUT_OF_MEMORY,
        ));
    }
    let [_, r, g, b] = rgb.to_be_bytes();
    canvas.fill_path(&path, FillRule::NonZero, &Brush::solid(rgba(r, g, b, 255)));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::device::Device;
    use optics_gfx::{Canvas, CanvasPassOptions};
    use tessera_design::device::Family;
    use tessera_i18n::Localizer;
    #[test]
    fn about_uses_final_layout_without_a_compositor() {
        let mut ui = Ui::headless().unwrap();
        let mut host = SettingsHost::with_modules(
            crate::catalog::with_device(Device {
                family: Family::ThinkPad,
                ..Default::default()
            }),
            Some("about"),
        );
        let input = Input::new((960., 720.), 0.016);
        let mut canvas = Canvas::new_cpu(960, 720, 1.).unwrap();
        let mut preview = Preview::default();
        ui.frame(&input, |f| {
            host.render(f, input.display_size(), &Localizer::new("en"))
        });
        let snapshot = ui.snapshot().unwrap();
        let slot = bounds(&mut ui, host.illustration.unwrap().node).unwrap();
        assert!(slot.w > 300. && slot.h > 150., "{slot:?}");
        let session = canvas
            .begin_session((), CanvasPassOptions::default())
            .unwrap();
        assert!(
            preview
                .render(&mut ui, &snapshot, &host, &input, &session, 1.)
                .unwrap()
        );
        session.end().unwrap();
        let mut settings = tessera_desktop::settings::SettingsSnapshot::default();
        settings.preferences.reduced_motion = true;
        host.apply_snapshot(settings);
        let session = canvas
            .begin_session((), CanvasPassOptions::default())
            .unwrap();
        assert!(
            !preview
                .render(&mut ui, &snapshot, &host, &input, &session, 1.)
                .unwrap()
        );
        session.end().unwrap();
        assert_eq!(preview.motion.progress, 1.);
        let (_, _, _, pixels) = canvas.read_pixels().unwrap();
        assert!(
            pixels
                .chunks_exact(4)
                .any(|px| px[0] > 230 && px[1] < 65 && px[2] < 90)
        );
        assert!(pixels.chunks_exact(4).filter(|px| px[3] > 0).count() > 12000);
    }

    fn pointer(x: f32, press: bool, held: bool) -> Input {
        let mut input = Input::new((960., 720.), 0.016);
        input
            .set_cursor(x, 100.)
            .set_mouse_down(MouseButton::Left, held)
            .set_mouse_pressed(MouseButton::Left, press);
        input
    }

    #[test]
    fn drag_return_and_leave_do_not_become_clicks() {
        let mut motion = Motion {
            progress: 1.,
            ..Default::default()
        };
        motion.update(&pointer(300., true, true), true, false, false);
        motion.update(&pointer(160., false, true), true, false, false);
        assert!(motion.offset < -40.);
        motion.update(&pointer(300., false, false), true, true, false);
        assert_eq!(motion.progress, 1.);
        motion.update(&pointer(300., true, true), true, false, false);
        motion.update(&pointer(320., false, true), true, false, false);
        motion.update(&pointer(-10000., false, false), false, false, false);
        assert!(motion.offset > 0.);
        for _ in 0..50 {
            motion.update(&pointer(400., false, false), true, false, false);
        }
        assert_eq!(motion.offset, 0.);
        assert!(motion.update(&pointer(400., false, false), true, true, false));
        assert_eq!(motion.progress, 0.);
        assert!(!motion.update(&pointer(400., false, false), true, true, true));
        assert_eq!(motion.progress, 1.);
    }

    #[test]
    fn every_profile_renders_on_a_scaled_canvas_without_leaking_into_the_toolbar() {
        let mut ui = Ui::headless().unwrap();
        let mut host = SettingsHost::new(Some("about"));
        let input = Input::new((420., 360.), 0.016);
        let scale = 1.5;
        ui.set_scale(scale);
        ui.frame(&input, |f| {
            host.render(f, input.display_size(), &Localizer::new("zh-CN"))
        });
        let snapshot = ui.snapshot().unwrap();
        let r = bounds(&mut ui, host.illustration.unwrap().node).unwrap();
        let mut canvas = Canvas::new_cpu(630, 540, 1.).unwrap();
        let mut preview = Preview::default();
        for &family in Family::ALL {
            host.illustration.as_mut().unwrap().family = family;
            for progress in [0., 0.45, 1.] {
                preview.motion.progress = progress;
                let session = canvas
                    .begin_session(
                        (),
                        CanvasPassOptions {
                            clear: Some(0),
                            ..Default::default()
                        },
                    )
                    .unwrap();
                let active = preview
                    .render(&mut ui, &snapshot, &host, &input, &session, scale)
                    .unwrap();
                assert_eq!(active, progress != 1.);
                session.end().unwrap();
                let (_, _, stride, pixels) = canvas.read_pixels().unwrap();
                let before = r.y.max(host.page_top) * scale;
                assert!(
                    pixels[..before.floor() as usize * stride as usize]
                        .iter()
                        .all(|&v| v == 0),
                    "{family:?}"
                );
                assert!(
                    pixels.chunks_exact(4).filter(|px| px[3] > 0).count() > 1000,
                    "{family:?} {progress}"
                );
            }
        }
        let mut seat = crate::app::input::InputState::default();
        seat.pointer_moved((200., 200.));
        seat.axis(
            Default::default(),
            tessera_wl_client::AxisScroll {
                absolute: r.y as f64,
                discrete: 0,
            },
        );
        let wheel = seat.take_frame(input.display_size(), 0.016);
        ui.activate(&snapshot).unwrap();
        ui.frame(&wheel, |f| {
            host.render(f, input.display_size(), &Localizer::new("zh-CN"));
        });
        let snapshot = ui.snapshot().unwrap();
        let scrolled = bounds(&mut ui, host.illustration.unwrap().node).unwrap();
        assert!(scrolled.y < host.page_top, "{scrolled:?} {r:?}");
        let session = canvas
            .begin_session(
                (),
                CanvasPassOptions {
                    clear: Some(0),
                    ..Default::default()
                },
            )
            .unwrap();
        preview
            .render(&mut ui, &snapshot, &host, &input, &session, scale)
            .unwrap();
        session.end().unwrap();
        let (_, _, stride, pixels) = canvas.read_pixels().unwrap();
        let toolbar = (host.page_top * scale).floor() as usize * stride as usize;
        assert!(pixels[..toolbar].iter().all(|&v| v == 0));
        assert!(pixels[toolbar..].iter().any(|&v| v != 0));
        assert!(host.navigate("display"));
        ui.frame(&input, |f| {
            host.render(f, input.display_size(), &Localizer::new("en"))
        });
        assert!(host.illustration.is_none());
    }

    #[test]
    fn menu_exclusion_neither_overdraws_nor_erases_uncovered_pixels() {
        let slot = Rect {
            x: 2.,
            y: 3.,
            w: 20.,
            h: 14.,
        };
        for (x, y) in [(0., 0.), (8., 8.), (19., 14.), (25., 30.)] {
            let menu = Rect {
                x,
                y,
                w: 10.,
                h: 9.,
            };
            let regions = visible_regions(slot, Some(menu));
            for row in 0..24 {
                for column in 0..25 {
                    let inside = |r: &Rect| {
                        let (x, y) = (column as f32, row as f32);
                        x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h
                    };
                    assert_eq!(
                        regions.iter().filter(|r| inside(r)).count(),
                        usize::from(inside(&slot) && !inside(&menu))
                    );
                }
            }
        }
    }

    #[test]
    fn touchpad_and_shift_wheel_rotate_only_over_art() {
        let mut preview = Preview {
            target: Some(Rect {
                x: 100.,
                y: 60.,
                w: 340.,
                h: 200.,
            }),
            ..Default::default()
        };
        preview.motion.progress = 1.;
        let mut input = pointer(200., false, false);
        input.set_scroll_pixels(20., 1.);
        assert!(preview.route_scroll(&mut input));
        assert_eq!(input.scroll_pixels(), (0., 0.));
        assert_eq!(preview.motion.offset, 7.);
        assert!(preview.motion.update(&input, true, false, false));
        assert_eq!(preview.motion.offset, 7.);
        input.set_scroll_pixels(2., -25.);
        assert!(!preview.route_scroll(&mut input));
        assert_eq!(input.scroll_pixels(), (2., -25.));
        assert_eq!(preview.motion.offset, 7.);
        input.set_mods(optics_ui::mods::SHIFT);
        assert!(preview.route_scroll(&mut input));
        assert_eq!(input.scroll_pixels(), (0., 0.));
        assert_eq!(preview.motion.offset, -1.75);
        input.set_cursor(20., 100.).set_scroll_pixels(-15., 0.);
        assert!(!preview.route_scroll(&mut input));
        assert_eq!(input.scroll_pixels(), (-15., 0.));
        for _ in 0..60 {
            preview.motion.update(&input, false, false, false);
        }
        assert_eq!(preview.motion.offset, 0.);
        assert!(!preview.motion.update(&input, false, false, false));
    }

    #[test]
    fn pointer_states_leave_the_card_background_unchanged() {
        let mut ui = Ui::headless().unwrap();
        let mut host = SettingsHost::new(Some("about"));
        let mut canvas = Canvas::new_cpu(960, 720, 1.).unwrap();
        let localizer = Localizer::new("zh-CN");
        let mut reference = None;
        for (inside, pressed, down, released) in [
            (false, false, false, false),
            (true, false, false, false),
            (true, true, true, false),
            (true, false, true, false),
            (true, false, false, true),
        ] {
            let mut input = Input::new((960., 720.), 0.060);
            input
                .set_cursor(if inside { 550. } else { 5. }, 210.)
                .set_mouse_down(MouseButton::Left, down)
                .set_mouse_pressed(MouseButton::Left, pressed)
                .set_mouse_released(MouseButton::Left, released);
            ui.frame(&input, |f| host.render(f, input.display_size(), &localizer));
            let snapshot = ui.snapshot().unwrap();
            let slot = bounds(&mut ui, host.illustration.unwrap().node).unwrap();
            let session = canvas
                .begin_session((), CanvasPassOptions::default())
                .unwrap();
            // SAFETY: the CPU canvas is live for this snapshot submission.
            unsafe {
                snapshot.submit(session.as_raw().cast()).unwrap();
            }
            ui.activate(&snapshot).unwrap();
            session.end().unwrap();
            let (_, _, stride, pixels) = canvas.read_pixels().unwrap();
            // Sample the card inside the pressable but well clear of the device.
            let i = (slot.y as usize + 30) * stride as usize + (slot.x as usize + 30) * 4;
            let rgba = &pixels[i..i + 4];
            assert_eq!(rgba[3], 255);
            assert_eq!(
                reference.get_or_insert_with(|| rgba.to_vec()).as_slice(),
                rgba
            );
            assert_eq!(host.illustration.unwrap().replay, released);
        }
    }
}
