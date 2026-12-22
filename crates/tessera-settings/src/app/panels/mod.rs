//! Native previews occupy normal layout nodes. Use the same geometry for
//! painting and hit testing, and keep the compositor menu above every panel.
mod chooser;
mod dock;
mod images;
mod studio;
mod wallpaper;
mod zones;

use super::illustration::{canvas_slot, visible_regions};
use crate::{SettingsHost, kit::Panel};
pub(super) use images::Loader;
use optics_gfx::{CanvasCommands, Image, ImageDrawOpts, rgba};
use optics_ui::{Input, Rect, Snapshot, Ui};

#[derive(Default)]
pub(super) struct Panels {
    pub(super) wallpaper: Option<Image>,
    portrait: Option<Image>,
    pub(super) studio: Option<studio::Studio>,
    wallpaper_preview: Option<wallpaper::WallpaperPreview>,
    loaded: bool,
    zones: zones::Editor,
    dock: dock::Demo,
}

impl Panels {
    pub(super) fn wallpaper_step(
        &mut self,
        device: &optics_gfx::Device,
        host: &mut SettingsHost,
        wake: &tessera_wl_client::WakeSignal,
        i18n: &tessera_i18n::Localizer,
    ) -> bool {
        if matches!(host.panel, Some((_, Panel::Wallpaper { .. }))) {
            let preview = self
                .wallpaper_preview
                .get_or_insert_with(|| wallpaper::WallpaperPreview::new(wake.clone()));
            preview.step(device, host, i18n)
        } else if let Some(mut preview) = self.wallpaper_preview.take() {
            preview.clear(device, host);
            false
        } else {
            false
        }
    }

    pub(super) fn wallpaper_wakeup(&self) -> Option<std::time::Duration> {
        self.wallpaper_preview
            .as_ref()
            .and_then(wallpaper::WallpaperPreview::next_wakeup)
    }

    pub(super) fn receive_wallpaper(
        &mut self,
        device: &optics_gfx::Device,
        surface: &optics_gfx::Surface,
        host: &mut SettingsHost,
    ) -> bool {
        self.wallpaper_preview
            .as_mut()
            .is_some_and(|preview| preview.receive(device, surface, host))
    }

    pub(super) fn prepare_wallpaper_frame(
        &mut self,
        device: &optics_gfx::Device,
        canvas: &mut optics_gfx::Canvas,
        frame: &mut optics_gfx::Frame<'_>,
        surface_format: optics_gfx::Format,
        host: &SettingsHost,
    ) {
        if matches!(host.panel, Some((_, Panel::Wallpaper { .. })))
            && let Some(preview) = self.wallpaper_preview.as_mut()
        {
            preview.prepare_frame(device, canvas, frame, surface_format, host.reduced_motion());
        }
    }
    pub(super) fn route_zones(&mut self, host: &mut SettingsHost, input: &Input) -> bool {
        self.zones.route(host, input)
    }

    pub(super) fn zones_dragging(&self) -> bool {
        self.zones.dragging()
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
        if let Panel::Zones {
            selected,
            policy,
            preview_secondary,
            replay,
            ..
        } = panel
        {
            animate = self.zones.advance(
                *selected,
                policy,
                *preview_secondary,
                *replay,
                input.dt(),
                host.reduced_motion(),
            );
        }
        if matches!(panel, Panel::Wallpaper { .. })
            && let Some(preview) = self.wallpaper_preview.as_mut()
        {
            let cursor = input.cursor();
            let inside = cursor.0 >= r.x
                && cursor.0 <= r.x + r.w
                && cursor.1 >= r.y
                && cursor.1 <= r.y + r.h;
            let rel = inside.then_some((cursor.0 - r.x, cursor.1 - r.y));
            preview.set_pointer(rel, (r.w, r.h));
            animate |= preview.needs_immediate_frame();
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
                    empty_place,
                    policy,
                    preview_secondary,
                    ..
                } => self.zones.paint(
                    c,
                    r,
                    *display,
                    *selected,
                    *empty_place,
                    policy,
                    *preview_secondary,
                    self.wallpaper.as_ref(),
                ),
                Panel::Dock { style, .. } => self.dock.paint(c, r, *style, self.wallpaper.as_ref()),
                Panel::Editor(_) => {
                    if let Some(studio) = &mut self.studio {
                        studio.draw(c, r);
                    }
                }
                Panel::Wallpaper { .. } => {
                    let target = self
                        .wallpaper_preview
                        .as_ref()
                        .and_then(wallpaper::WallpaperPreview::target);
                    background(
                        c,
                        Rect {
                            x: 0.,
                            y: 0.,
                            w: r.w,
                            h: r.h,
                        },
                        target,
                    );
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
    use tessera_desktop::{dock::DockPosition, hot_zone::HotZonePlace, settings::SettingsSnapshot};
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
                panels.route_zones(&mut host, &input);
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
                        let s = panels.zones.screen_bounds().unwrap();
                        // Click along the empty left edge of the mini screen.
                        at = (s.x, s.y + s.h * 0.5);
                    }
                }
            }
            match host.panel.take().unwrap().1 {
                Panel::Zones {
                    selected,
                    empty_place,
                    ..
                } => {
                    assert_eq!(selected, None);
                    assert!(matches!(
                        empty_place,
                        Some(HotZonePlace::Edge {
                            edge: DockPosition::Left,
                            ..
                        })
                    ));
                }
                Panel::Dock { replay, .. } => assert!(replay),
                Panel::Editor(None) => assert_eq!(page, "users"),
                _ => panic!("unexpected preview action"),
            }
            assert!(host.take_outbox().is_empty());
        }
    }
}
