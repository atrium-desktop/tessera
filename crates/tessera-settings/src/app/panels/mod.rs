//! Native previews occupy normal layout nodes. Use the same geometry for
//! painting and hit testing, and keep the compositor menu above every panel.
mod chooser;
mod dock;
mod images;
mod studio;
mod zones;

use super::illustration::{canvas_slot, visible_regions};
use crate::{
    SettingsHost,
    kit::{Panel, Zone},
};
pub(super) use images::Loader;
use optics_gfx::{CanvasCommands, Image, ImageDrawOpts, rgba};
use optics_ui::{Input, Rect, Snapshot, Ui};

#[derive(Default)]
pub(super) struct Panels {
    pub(super) wallpaper: Option<Image>,
    portrait: Option<Image>,
    pub(super) studio: Option<studio::Studio>,
    loaded: bool,
    targets: Vec<(Zone, f32, f32)>,
    dock: dock::Demo,
}

impl Panels {
    pub(super) fn pick(&self, input: &Input) -> Option<Zone> {
        let (x, y) = input.cursor();
        self.targets
            .iter()
            .map(|&(zone, a, b)| (zone, (x - a).hypot(y - b)))
            .filter(|(_, distance)| *distance <= 16.)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(zone, _)| zone)
    }

    pub(super) fn paint(
        &mut self,
        ui: &mut Ui,
        snapshot: &Snapshot,
        host: &SettingsHost,
        input: &Input,
        c: &CanvasCommands<'_>,
        scale: f32,
    ) -> bool {
        self.targets.clear();
        if let Some(studio) = &mut self.studio {
            studio.viewport = None;
        }
        if !matches!(host.panel, Some((_, Panel::Dock { .. }))) {
            self.dock = Default::default();
        }
        let Some((id, panel)) = host.panel.as_ref() else {
            return false;
        };
        let Some((r, slot, menu)) = canvas_slot(ui, *id, snapshot, host, input) else {
            return false;
        };
        let mut animate = false;
        if let Panel::Dock { style, replay } = panel {
            animate = self
                .dock
                .advance(*style, *replay, input.dt(), host.reduced_motion());
        }
        if let Panel::Zones { display, .. } = panel
            && menu.is_none()
        {
            zones::markers(r.w, r.h, *display, |zone, x, y| {
                if (slot.y..slot.y + slot.h).contains(&(y + r.y)) {
                    self.targets.push((zone, x + r.x, y + r.y));
                }
            });
        }
        for region in visible_regions(slot, menu) {
            if region.w <= 0. || region.h <= 0. {
                continue;
            }
            c.save();
            c.scale(scale, scale);
            c.clip_rect(region.x, region.y, region.w, region.h);
            c.translate(r.x, r.y);
            match panel {
                Panel::Zones {
                    display,
                    selected,
                    policy,
                } => zones::paint(c, r, *display, *selected, policy, self.wallpaper.as_ref()),
                Panel::Dock { style, .. } => self.dock.paint(c, r, *style, self.wallpaper.as_ref()),
                Panel::Editor(_) => {
                    if let Some(studio) = &mut self.studio {
                        studio.draw(c, r);
                    }
                }
                Panel::Portrait(_) => {
                    let d = r.h.min(r.w);
                    let x = (r.w - d) * 0.5;
                    if let Some(p) = &self.portrait {
                        c.draw_image(p, x, 0., d, d);
                    } else {
                        c.fill_rrect(x, 0., d, d, d / 2., 0., rgba(55, 76, 112, 255));
                        c.fill_rrect(
                            x + d * 0.33,
                            d * 0.18,
                            d * 0.34,
                            d * 0.34,
                            d * 0.17,
                            0.,
                            rgba(191, 216, 249, 255),
                        );
                        c.fill_rrect(
                            x + d * 0.2,
                            d * 0.57,
                            d * 0.6,
                            d * 0.27,
                            d * 0.135,
                            0.,
                            rgba(191, 216, 249, 255),
                        );
                    }
                }
            }
            c.restore();
        }
        animate
    }
}

fn background(c: &CanvasCommands<'_>, r: Rect, image: Option<&Image>) {
    if let Some(image) = image {
        let (w, h) = image.size();
        let ratio = r.w * h as f32 / (r.h * w as f32);
        let (u, v) = (ratio.min(1.), ratio.recip().min(1.));
        c.draw_image_with(
            image,
            (r.x, r.y, r.w, r.h),
            &ImageDrawOpts {
                src: Some(((1. - u) / 2., (1. - v) / 2., u, v)),
                radii: 10.0.into(),
                ..Default::default()
            },
        );
    } else {
        c.fill_rrect(r.x, r.y, r.w, r.h, 10., 0., rgba(55, 85, 134, 255));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::illustration::bounds;
    use optics_gfx::{Canvas, CanvasPassOptions};
    use optics_ui::MouseButton;
    use tessera_desktop::{
        hot_zone::{EdgePosition, HotZoneSlot},
        settings::SettingsSnapshot,
    };
    use tessera_i18n::Localizer;

    #[test]
    fn preview_clicks_change_local_selection_without_sending_settings() {
        let size = (960., 720.);
        let i = Localizer::new("zh-CN");
        for page in ["users", "hot-zones", "dock"] {
            let mut host = SettingsHost::new(Some(page));
            if page != "users" {
                host.apply_snapshot(SettingsSnapshot::default());
            }
            let mut ui = Ui::headless().unwrap();
            tessera_design::icons::install(&mut ui).unwrap();
            let mut panels = Panels::default();
            let mut canvas = Canvas::new_cpu(960, 720, 1.).unwrap();
            let mut at = (0., 0.);
            for n in 0..4 {
                let mut input = Input::new(size, 0.016);
                input
                    .set_cursor(at.0, at.1)
                    .set_mouse_down(MouseButton::Left, n == 2)
                    .set_mouse_pressed(MouseButton::Left, n == 2)
                    .set_mouse_released(MouseButton::Left, n == 3);
                host.zone_pick = panels.pick(&input);
                ui.frame(&input, |f| host.render(f, size, &i));
                let snapshot = ui.snapshot().unwrap();
                let session = canvas
                    .begin_session((), CanvasPassOptions::default())
                    .unwrap();
                // SAFETY: submit the current snapshot to the live CPU canvas.
                unsafe {
                    snapshot.submit(session.as_raw().cast()).unwrap();
                }
                panels.paint(&mut ui, &snapshot, &host, &input, &session, 1.);
                session.end().unwrap();
                ui.activate(&snapshot).unwrap();
                if n == 0 {
                    let rect = bounds(&mut ui, host.panel.as_ref().unwrap().0).unwrap();
                    at = (rect.x + rect.w / 2., rect.y + rect.h / 2.);
                    if page == "hot-zones" {
                        let &(_, x, y) = panels
                            .targets
                            .iter()
                            .find(|(z, _, _)| *z == (HotZoneSlot::Left, EdgePosition::Center))
                            .unwrap();
                        at = (x, y);
                    }
                }
            }
            match host.panel.take().unwrap().1 {
                Panel::Zones { selected, .. } => {
                    assert_eq!(selected, (HotZoneSlot::Left, EdgePosition::Center))
                }
                Panel::Dock { replay, .. } => assert!(replay),
                Panel::Editor(None) => assert_eq!(page, "users"),
                _ => panic!("unexpected preview action"),
            }
            assert!(host.take_outbox().is_empty());
        }
    }
}
