//! One editor session owns an isolated Vulkan worker. Request the next frame
//! only after presenting the previous one, so a slow GPU cannot queue frames.
use super::*;
use crate::editor::{Command, Editor};
use optics_gfx::{Canvas, CanvasPassOptions, Device, Surface};
use optics_ui::{CanvasDrag, MouseButton};
use std::{path::Path, sync::mpsc, time::Instant};
use tessera_avatar::persona::{
    MotionInfo, MotionKind, Portrait, PortraitConfig,
    portrait::{Draft, ModelSource, Presentation},
};
use tessera_i18n::{Localizer, Message};
use tessera_wl_client::{WakeReceiver, WakeSignal, wake_channel};

struct Request {
    cmd: Option<Command>,
    settings: Presentation,
    playing: bool,
    title: &'static str,
}
struct Model {
    names: Vec<(String, bool)>,
    selected: usize,
    clips: Vec<MotionInfo>,
    settings: Presentation,
}
enum Reply {
    Loaded(Model),
    Pixels(Vec<u8>, bool),
    Saved,
    Cancelled,
}
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

struct Worker {
    active: Option<(Draft, Portrait)>,
    models: Vec<ModelSource>,
    installed: usize,
    config: PortraitConfig,
    canvas: Canvas,
    surface: Surface,
    device: Device,
    last: Instant,
}

const SIZE: u32 = 256;

impl Worker {
    fn new() -> Result<Self> {
        let device = Device::new(true, &[], &[], 1)?;
        let surface = Surface::offscreen_readback(&device, SIZE, SIZE)?;
        let canvas = Canvas::new(&surface)?;
        let config = PortraitConfig::current();
        let models = config.models();
        Ok(Self {
            active: None,
            installed: models.len(),
            models,
            config,
            canvas,
            surface,
            device,
            last: Instant::now(),
        })
    }

    fn load(device: &Device, draft: &Draft) -> Result<Portrait> {
        let mut portrait = Portrait::load(device, &draft.config(), draft.presentation.camera)?
            .ok_or("model unavailable")?;
        portrait.bind_idle(&draft.presentation.idle);
        portrait.advance(0.)?;
        Ok(portrait)
    }

    fn select(&mut self, index: usize, import: Option<ModelSource>) -> Result<Reply> {
        let source = import
            .as_ref()
            .or_else(|| self.models.get(index))
            .ok_or("no model")?;
        let draft = Draft::open(source, index >= self.installed)?;
        let portrait = Self::load(&self.device, &draft)?;
        if let Some(source) = import {
            self.models.push(source);
        }
        self.active = Some((draft, portrait));
        self.loaded(index)
    }

    fn loaded(&self, selected: usize) -> Result<Reply> {
        let (draft, portrait) = self.active.as_ref().ok_or("no model")?;
        Ok(Reply::Loaded(Model {
            names: self
                .models
                .iter()
                .map(|m| (m.name.clone(), m.saved))
                .collect(),
            selected,
            clips: portrait.motions(),
            settings: draft.presentation.clone(),
        }))
    }

    fn request(&mut self, req: Request, selected: usize, preview: bool) -> Result<Reply> {
        if let Some((draft, portrait)) = &mut self.active {
            if req.settings.idle != draft.presentation.idle {
                portrait.bind_idle(&req.settings.idle);
            }

            draft.presentation = req.settings;
        }
        match req.cmd {
            Some(Command::Select(0)) if self.active.is_none() => {
                for index in 0..self.models.len() {
                    match self.select(index, None) {
                        Ok(loaded) => return Ok(loaded),
                        Err(err) => log::warn!("skipping unusable avatar: {err}"),
                    }
                }
                return Err("no usable model".into());
            }
            Some(Command::Select(index)) => return self.select(index, None),
            Some(Command::Import(kind, path)) => {
                let Some(path) = (match path {
                    Some(p) => Some(p),
                    None => super::chooser::choose(req.title).map_err(|_| "portal unavailable")?,
                }) else {
                    return Ok(Reply::Cancelled);
                };
                let path = Path::new(&path);
                if !path.is_absolute() {
                    return Err("absolute path required".into());
                }
                let Some(kind) = kind else {
                    let source = ModelSource {
                        saved: false,
                        name: path
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .ok_or("invalid name")?
                            .to_owned(),
                        model: path.into(),
                    };
                    return self.select(self.models.len(), Some(source));
                };
                let (draft, active) = self.active.as_mut().ok_or("no model")?;
                let dest = draft.add_motion(path, kind)?;
                match Self::load(&self.device, draft) {
                    Ok(portrait) => *active = portrait,
                    Err(err) => {
                        std::fs::remove_file(dest)?;
                        return Err(err);
                    }
                }
                return self.loaded(selected);
            }
            Some(Command::Save) => {
                if !preview {
                    self.active
                        .as_ref()
                        .ok_or("no model")?
                        .0
                        .save(&self.config)?;
                }
                return Ok(Reply::Saved);
            }
            Some(Command::Play(name)) => {
                if !self.active.as_mut().ok_or("no model")?.1.play_motion(&name) {
                    return Err("unknown motion".into());
                }
                self.last = Instant::now();
            }
            Some(Command::Cancel) => return Ok(Reply::Cancelled),
            None => {}
        }
        let (draft, portrait) = self.active.as_mut().ok_or("no model")?;
        let now = Instant::now();
        let dt = now.duration_since(self.last).as_secs_f32().min(0.1);
        self.last = now;
        portrait.preview(draft.presentation.camera, if req.playing { dt } else { 0. })?;
        let mut frame = self.surface.begin_frame()?;
        let session = self.canvas.begin_session(
            &mut frame,
            CanvasPassOptions {
                clear: Some(0),
                ..Default::default()
            },
        )?;
        session.draw_image(portrait.texture(), 0., 0., SIZE as f32, SIZE as f32);
        session.end()?;
        frame.submit()?.present()?;
        let mut pixels = vec![0; (SIZE * SIZE * 4) as usize];
        self.surface.read_pixels(&mut pixels)?;
        Ok(Reply::Pixels(pixels, portrait.is_animated()))
    }
}

pub(in crate::app) struct Studio {
    tx: mpsc::Sender<Request>,
    rx: WakeReceiver<std::result::Result<Reply, ()>>,
    image: Option<Image>,
    pub(super) viewport: Option<Rect>,
    pinch_start: Option<f32>,
    last_click: Option<(Instant, f32, f32)>,
    drag: CanvasDrag,
    inflight: bool,
    pending: Option<Command>,
    animate: bool,
    sent: Option<Presentation>,
}

impl Studio {
    fn start(wake: WakeSignal, preview: bool) -> Self {
        let (tx, requests) = mpsc::channel();
        let (results, rx) = wake_channel(wake);
        std::thread::spawn(move || {
            let mut worker = match Worker::new() {
                Ok(worker) => worker,
                Err(err) => {
                    log::warn!("avatar preview: {err}");
                    let _ = results.send(Err(()));
                    return;
                }
            };
            let mut selected = 0;
            for req in requests {
                let result = worker
                    .request(req, selected, preview)
                    .map_err(|err| log::warn!("avatar editor: {err}"));
                if let Ok(Reply::Loaded(model)) = &result {
                    selected = model.selected;
                }
                if results.send(result).is_err() {
                    break;
                }
            }
        });
        Self {
            tx,
            rx,
            image: None,
            viewport: None,
            pinch_start: None,
            last_click: None,
            drag: CanvasDrag::default(),
            inflight: false,
            pending: None,
            animate: false,
            sent: None,
        }
    }

    fn hovered(&self, host: &SettingsHost, (x, y): (f64, f64)) -> bool {
        let (x, y) = (x as f32, y as f32);
        !host.overlay_open
            && self.viewport.is_some_and(|r| {
                x >= r.x && x <= r.x + r.w && y >= r.y.max(host.page_top) && y <= r.y + r.h
            })
    }
    pub(in crate::app) fn begin_pinch(
        &mut self,
        host: &SettingsHost,
        at: (f64, f64),
        fingers: u32,
    ) {
        self.pinch_start = host
            .editor
            .as_ref()
            .filter(|e| {
                fingers == 2 && self.hovered(host, at) && e.borrow().ready && !e.borrow().busy
            })
            .map(|e| e.borrow().settings.camera.visible_height_ratio);
    }
    pub(in crate::app) fn finish_pinch(&mut self, host: &SettingsHost, cancelled: bool) -> bool {
        if let Some(start) = self.pinch_start.take()
            && cancelled
            && let Some(e) = &host.editor
        {
            e.borrow_mut().settings.camera.visible_height_ratio = start;
            return true;
        }
        false
    }
    pub(in crate::app) fn pinch(&self, host: &SettingsHost, scale: f32) -> bool {
        if let (Some(start), Some(e)) = (self.pinch_start, &host.editor)
            && self.viewport.is_some()
            && !host.overlay_open
            && scale.is_finite()
            && scale > 0.
            && !e.borrow().busy
        {
            e.borrow_mut().settings.camera.visible_height_ratio = (start / scale).clamp(0.12, 1.5);
            return true;
        }
        false
    }
    fn translate(c: &mut tessera_avatar::persona::VrmCamera, r: Rect, dx: f32, dy: f32) {
        c.horizontal_offset_ratio =
            (c.horizontal_offset_ratio + dx / r.w * c.visible_height_ratio).clamp(-0.75, 0.75);
        c.center_from_top_ratio = (c.center_from_top_ratio - dy / r.h).clamp(-1., 3.);
    }

    pub(in crate::app) fn pan(
        &self,
        host: &SettingsHost,
        at: (f64, f64),
        dx: f32,
        dy: f32,
    ) -> bool {
        if let Some(r) = self.viewport.filter(|r| r.w > 0. && r.h > 0.)
            && self.hovered(host, at)
            && let Some(e) = &host.editor
            && !e.borrow().busy
        {
            let mut e = e.borrow_mut();
            Self::translate(&mut e.settings.camera, r, dx, dy);
            return true;
        }
        false
    }

    pub(in crate::app) fn route(&mut self, host: &SettingsHost, input: &mut Input) -> bool {
        let Some(cell) = &host.editor else {
            return false;
        };
        let mut editor = cell.borrow_mut();
        let Some(r) = self
            .viewport
            .filter(|r| !editor.busy && !host.overlay_open && r.w > 0. && r.h > 0.)
        else {
            self.drag = CanvasDrag::default();
            return false;
        };
        let (x, y) = input.cursor();
        let hit = self.hovered(host, (x.into(), y.into()));
        let c = &mut editor.settings.camera;
        let old = *c;
        if hit && input.mouse_pressed(MouseButton::Left) {
            if self.last_click.take().is_some_and(|(time, a, b)| {
                time.elapsed().as_millis() <= 350 && (x - a).hypot(y - b) < 5.
            }) {
                *c = Default::default();
            } else {
                self.last_click = Some((Instant::now(), x, y));
            }
        }
        if let Some((button, (dx, dy))) =
            self.drag
                .update(input, hit, &[MouseButton::Left, MouseButton::Right])
        {
            if button == MouseButton::Right {
                c.yaw = (c.yaw + dx * 0.6).clamp(-180., 180.);
                c.pitch = (c.pitch + dy * 0.5).clamp(-75., 75.);
            } else {
                Self::translate(c, r, dx, dy);
            }
        }
        if hit {
            let (dx, dy) = input.take_scroll_pixels();
            c.yaw = (c.yaw + dx * 0.35).clamp(-180., 180.);
            c.visible_height_ratio =
                (c.visible_height_ratio * (-dy * 0.003).exp()).clamp(0.12, 1.5);
        }
        old != *c
    }

    pub(super) fn draw(&mut self, c: &CanvasCommands<'_>, r: Rect) {
        let d = r.h.min(r.w);
        let x = (r.w - d) * 0.5;
        self.viewport = Some(Rect {
            x: r.x + x,
            y: r.y,
            w: d,
            h: d,
        });
        c.fill_rrect(x, 0., d, d, d * 0.5, 0., rgba(102, 139, 185, 52));
        if let Some(image) = &self.image {
            c.draw_image(image, x, 0., d, d);
        }
    }
}

impl Panels {
    pub(in crate::app) fn editor_step(
        &mut self,
        host: &mut SettingsHost,
        wake: &WakeSignal,
        i: &Localizer,
    ) -> bool {
        let Some((_, Panel::Editor(cmd))) = &mut host.panel else {
            self.studio = None;
            host.editor = None;
            return false;
        };
        let mut cmd = cmd.take();
        if matches!(cmd, Some(Command::Cancel)) {
            self.studio = None;
            host.editor = None;
            return true;
        }
        let animate = !host.reduced_motion();
        let (studio, editor) = match (&mut self.studio, &mut host.editor) {
            (Some(studio), Some(editor)) => (studio, editor),
            (studio, editor) => {
                cmd = Some(Command::Select(0));
                (
                    studio.insert(Studio::start(wake.clone(), host.preview_only)),
                    editor.insert(Editor::new(animate).into()),
                )
            }
        };
        let e = editor.get_mut();
        if studio.inflight {
            if cmd.is_some() {
                e.busy = !matches!(cmd, Some(Command::Play(_)));
                studio.pending = cmd;
            }
            return false;
        }
        let cmd = cmd.or_else(|| studio.pending.take());
        if cmd.is_none()
            && (e.busy
                || !e.ready
                || studio.viewport.is_none()
                || (!studio.animate || !e.playing) && studio.sent.as_ref() == Some(&e.settings))
        {
            return false;
        }
        let title = i.text(match cmd {
            Some(Command::Import(Some(MotionKind::Idle), _)) => Message::AvatarImportIdle,
            Some(Command::Import(Some(MotionKind::Action), _)) => Message::AvatarImportAction,
            _ => Message::AvatarImport,
        });
        e.busy = cmd.is_some() && !matches!(cmd, Some(Command::Play(_)));
        if e.busy {
            e.error = false;
        }
        studio.sent = Some(e.settings.clone());
        studio.inflight = true;
        if studio
            .tx
            .send(Request {
                cmd,
                settings: e.settings.clone(),
                playing: e.playing,
                title,
            })
            .is_err()
        {
            e.error = true;
            e.busy = false;
            e.ready = false;
        }
        e.busy
    }

    pub(super) fn receive_editor(&mut self, device: &Device, host: &mut SettingsHost) -> bool {
        let (Some(studio), Some(cell)) = (&mut self.studio, &mut host.editor) else {
            return false;
        };
        let Ok(result) = studio.rx.try_recv() else {
            return false;
        };
        let e = cell.get_mut();
        studio.inflight = false;
        match result {
            Ok(Reply::Loaded(model)) => {
                e.busy = false;
                e.ready = true;
                studio.pinch_start = None;
                e.settings = model.settings;
                e.models = model.names;
                e.selected = model.selected;
                e.clips = model.clips;
                e.imported();
                if studio.image.is_some() {
                    device.wait_idle();
                    studio.image = None;
                }
                studio.sent = None;
            }
            Ok(Reply::Pixels(bytes, animate)) => {
                let uploaded = match &studio.image {
                    Some(img) => img.update_region(0, 0, SIZE, SIZE, &bytes),
                    None => Image::from_bytes(
                        device,
                        SIZE,
                        SIZE,
                        optics_gfx::Format::Rgba8Unorm,
                        &bytes,
                    )
                    .map(|img| studio.image = Some(img)),
                };
                studio.animate = animate && uploaded.is_ok();
                if uploaded.is_err() {
                    e.error = true;
                }
                e.busy =
                    studio.pending.is_some() && !matches!(studio.pending, Some(Command::Play(_)));
            }
            Ok(Reply::Saved) => {
                host.portrait_status = Some(if host.preview_only {
                    Message::AccountPreview
                } else {
                    Message::AccountSaved
                });
                self.loaded = studio.image.is_some();
                if self.loaded {
                    device.wait_idle();
                    self.portrait = studio.image.take();
                }
                self.studio = None;
                host.editor = None;
            }
            Ok(Reply::Cancelled) => e.busy = false,
            Err(()) => {
                e.busy = false;
                e.error = true;
                studio.animate = false;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires Vulkan"]
    fn live_preview_handles_input_pause_and_cancel() {
        let wake = WakeSignal::new().unwrap();
        let mut host = SettingsHost::new(Some("users"));
        host.preview_only = true;
        let i = Localizer::new("en");
        let mut panels = Panels::default();
        let d = Device::new(true, &[], &[], 1).unwrap();
        host.panel = Some((0, Panel::Editor(None)));
        assert!(panels.editor_step(&mut host, &wake, &i));
        fn receive(panels: &mut Panels, d: &Device, host: &mut SettingsHost) {
            let start = Instant::now();
            while !panels.receive_editor(d, host) {
                assert!(start.elapsed().as_secs() < 12);
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        receive(&mut panels, &d, &mut host);
        let e = host.editor.as_mut().unwrap().get_mut();
        assert!(e.ready);
        e.playing = false;
        let height = e.settings.camera.visible_height_ratio;
        panels.studio.as_mut().unwrap().viewport = Some(Rect {
            x: 0.,
            y: 0.,
            w: 200.,
            h: 200.,
        });
        panels.editor_step(&mut host, &wake, &i);
        receive(&mut panels, &d, &mut host);
        assert!(panels.studio.as_ref().unwrap().image.is_some());
        panels.editor_step(&mut host, &wake, &i);
        let studio = panels.studio.as_mut().unwrap();
        assert!(!studio.inflight);
        studio.begin_pinch(&host, (80., 80.), 3);
        assert!(!studio.pinch(&host, 1.5));
        studio.begin_pinch(&host, (230., 80.), 2);
        assert!(!studio.pinch(&host, 1.5));
        studio.begin_pinch(&host, (80., 80.), 2);
        assert!(!studio.pinch(&host, f32::NAN));
        assert!(!studio.pinch(&host, 0.));
        assert!(studio.pinch(&host, 1.5));
        assert!(
            host.editor
                .as_ref()
                .unwrap()
                .borrow()
                .settings
                .camera
                .visible_height_ratio
                < height
        );
        studio.finish_pinch(&host, false);
        assert!(!studio.pinch(&host, 2.));
        let mut input = Input::new((500., 500.), 0.016);
        input.set_cursor(20., 70.).set_scroll_pixels(0., -25.);
        assert!(studio.route(&host, &mut input));
        assert_eq!(input.scroll_pixels(), (0., 0.));
        panels.editor_step(&mut host, &wake, &i);
        receive(&mut panels, &d, &mut host);
        assert!(!host.editor.as_ref().unwrap().borrow().error);
        host.panel = Some((0, Panel::Editor(Some(Command::Cancel))));
        panels.editor_step(&mut host, &wake, &i);
        assert!(host.editor.is_none() && panels.studio.is_none());
    }
}
