//! The Settings window: one `xdg_toplevel`, its seat input, the compositor
//! link, and the single-instance listener, all driven by one `poll` loop.

mod accounts;
pub mod clipboard;
pub(crate) mod device;
mod frame;
pub mod gpu;
mod illustration;
mod panels;
pub(crate) mod privacy;
mod seat;
mod selection;
mod window;
pub use illustration::paint_device;
pub mod input;
pub mod instance;
pub mod link;

use std::collections::HashMap;
use std::fs::File;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tessera_i18n::Localizer;
use tessera_wl_client::{
    AxisScroll, KeyEvent, Keysym, Modifiers, WakeReceiver, WakeSender, WakeSignal, XkbKeyboard,
    pipe_pair, run_event_loop, wake_channel,
};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, WEnum,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_callback::{self, WlCallback},
        wl_compositor::WlCompositor,
        wl_data_device::{self, WlDataDevice},
        wl_data_device_manager::WlDataDeviceManager,
        wl_data_offer::{self, WlDataOffer},
        wl_data_source::{self, WlDataSource},
        wl_keyboard::{self, KeyState, WlKeyboard},
        wl_output::WlOutput,
        wl_pointer::{self, Axis, ButtonState, WlPointer},
        wl_registry::{self, WlRegistry},
        wl_seat::{self, Capability, WlSeat},
        wl_surface::{self, WlSurface},
    },
};
use wayland_protocols::wp::pointer_gestures::zv1::client::{
    zwp_pointer_gesture_pinch_v1::{self, ZwpPointerGesturePinchV1},
    zwp_pointer_gestures_v1::ZwpPointerGesturesV1,
};
use wayland_protocols::wp::{
    cursor_shape::v1::client::{
        wp_cursor_shape_device_v1::{Shape, WpCursorShapeDeviceV1},
        wp_cursor_shape_manager_v1::WpCursorShapeManagerV1,
    },
    fractional_scale::v1::client::{
        wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
        wp_fractional_scale_v1::{self, WpFractionalScaleV1},
    },
    viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
};
use wayland_protocols::xdg::decoration::zv1::client::{
    zxdg_decoration_manager_v1::ZxdgDecorationManagerV1,
    zxdg_toplevel_decoration_v1::{Mode, ZxdgToplevelDecorationV1},
};
use wayland_protocols::xdg::shell::client::{
    xdg_surface::{self, XdgSurface},
    xdg_toplevel::{self, XdgToplevel},
    xdg_wm_base::{self, XdgWmBase},
};

use crate::SettingsHost;
use gpu::{Graphics, RenderSurface};
use input::InputState;
use link::{Link, LinkEvent};

const DEFAULT_SIZE: (u32, u32) = (960, 680);
const MIN_SIZE: (u32, u32) = (420, 360);

pub struct Options {
    pub socket: PathBuf,
    pub target: Option<String>,
    pub instance: Option<instance::Listener>,
    pub app_id: String,
    pub initial_size: Option<(u32, u32)>,
    pub ready_fd: Option<i32>,
}

type OfferEntry = (WlDataOffer, Arc<Mutex<Vec<String>>>);

struct App {
    connection: Connection,
    qh: QueueHandle<App>,
    _compositor: WlCompositor,
    wl_surface: WlSurface,
    _wm_base: XdgWmBase,
    _xdg_surface: XdgSurface,
    xdg_toplevel: XdgToplevel,
    titled_page: crate::module::ModuleId,
    _decoration: Option<ZxdgToplevelDecorationV1>,
    cursor_shapes: Option<WpCursorShapeManagerV1>,
    _viewporter: Option<WpViewporter>,
    _fractional: Option<WpFractionalScaleManagerV1>,
    viewport: Option<WpViewport>,
    _fractional_scale: Option<WpFractionalScaleV1>,
    geometry: window::Geometry,
    graphics: Graphics,
    images: panels::Loader,
    surface: Option<RenderSurface>,
    keyboard: Option<WlKeyboard>,
    xkb: XkbKeyboard,
    gestures: Option<ZwpPointerGesturesV1>,
    pinch: Option<ZwpPointerGesturePinchV1>,
    finger_scroll: bool,
    pointer: Option<WlPointer>,
    pointer_on_surface: bool,
    pointer_pos: (f64, f64),
    pointer_axis: (AxisScroll, AxisScroll),
    cursor_device: Option<WpCursorShapeDeviceV1>,
    last_pointer_serial: u32,
    input_serial: u32,
    cursor_shape: Option<Shape>,
    data_device_manager: Option<WlDataDeviceManager>,
    data_device: Option<WlDataDevice>,
    offers: HashMap<wayland_client::backend::ObjectId, OfferEntry>,
    selection_offer: Option<wayland_client::backend::ObjectId>,
    _copy_source: Option<WlDataSource>,
    copy_text: Option<String>,
    clipboard_host: Box<clipboard::Host>,
    clipboard_reads: WakeSender<clipboard::ReadFinished>,
    link_rx: WakeReceiver<LinkEvent>,
    target_rx: WakeReceiver<String>,
    clipboard_rx: WakeReceiver<clipboard::HostEvent>,
    read_rx: WakeReceiver<clipboard::ReadFinished>,
    input: InputState,
    host: SettingsHost,
    i18n: Localizer,
    link: Link,
    frames: frame::Schedule,
    frame_callback: Option<WlCallback>,
    exit: bool,
    fatal: Option<String>,
    ready_fd: Option<i32>,
}

pub fn run(options: Options) -> Result<(), Box<dyn std::error::Error>> {
    run_with_device(options, device::Device::detect())
}

/// Use the production renderer with a named illustration and no local
/// hardware details. Only the development preview exposes this selector.
pub fn preview_device(
    options: Options,
    family: tessera_design::device::Family,
) -> Result<(), Box<dyn std::error::Error>> {
    run_with_device(
        options,
        device::Device {
            family,
            model: family.id().to_owned(),
            ..Default::default()
        },
    )
}

fn run_with_device(
    options: Options,
    local: device::Device,
) -> Result<(), Box<dyn std::error::Error>> {
    let connection = Connection::connect_to_env()?;
    let (globals, mut event_queue) = registry_queue_init::<App>(&connection)?;
    let qh = event_queue.handle();
    let wake = WakeSignal::new()?;

    let (link_tx, link_rx) = wake_channel::<LinkEvent>(wake.clone());
    let link = Link::spawn(options.socket, link_tx)?;
    let (target_tx, target_rx) = wake_channel::<String>(wake.clone());
    let _instance_guard = match options.instance {
        Some(listener) => Some(listener.serve(target_tx)?),
        None => None,
    };
    let (clipboard_tx, clipboard_rx) = wake_channel::<clipboard::HostEvent>(wake.clone());
    let (read_tx, read_rx) = wake_channel::<clipboard::ReadFinished>(wake.clone());
    let clipboard_host = clipboard::Host::new(clipboard_tx);

    let i18n = Localizer::from_env();
    let compositor: WlCompositor = globals.bind(&qh, 4..=6, ())?;
    let wm_base: XdgWmBase = globals.bind(&qh, 1..=6, ())?;
    let data_device_manager: Option<WlDataDeviceManager> = globals.bind(&qh, 1..=3, ()).ok();
    let _seat: Option<WlSeat> = globals.bind(&qh, 1..=9, ()).ok();
    let decoration_manager: Option<ZxdgDecorationManagerV1> = globals.bind(&qh, 1..=1, ()).ok();

    let wl_surface = compositor.create_surface(&qh, ());
    let xdg_surface = wm_base.get_xdg_surface(&wl_surface, &qh, ());
    let xdg_toplevel = xdg_surface.get_toplevel(&qh, ());
    let preview_only = options.app_id != crate::APP_ID;
    xdg_toplevel.set_app_id(options.app_id);
    xdg_toplevel.set_min_size(MIN_SIZE.0 as i32, MIN_SIZE.1 as i32);
    let decoration = decoration_manager.map(|mgr| {
        let dec = mgr.get_toplevel_decoration(&xdg_toplevel, &qh, ());
        dec.set_mode(Mode::ServerSide);
        dec
    });
    wl_surface.commit();

    let viewporter: Option<WpViewporter> = globals.bind(&qh, 1..=1, ()).ok();
    let fractional: Option<WpFractionalScaleManagerV1> = globals.bind(&qh, 1..=1, ()).ok();
    let (viewport, fractional_scale) = match (&viewporter, &fractional) {
        (Some(viewporter), Some(manager)) => (
            Some(viewporter.get_viewport(&wl_surface, &qh, ())),
            Some(manager.get_fractional_scale(&wl_surface, &qh, ())),
        ),
        _ => (None, None),
    };

    let mut host = SettingsHost::with_modules(
        crate::catalog::with_local_data(
            local,
            accounts::local(),
            crate::modules::PrivacyModule::live(),
        ),
        options.target.as_deref(),
    );
    host.preview_only = preview_only;
    xdg_toplevel.set_title(host.window_title(&i18n));
    if let Some(target) = &options.target
        && !host.selected().as_str().eq_ignore_ascii_case(target.trim())
    {
        log::warn!("settings: unknown page {target:?}; opening the default page");
    }

    let initial_size = options
        .initial_size
        .map(|(w, h)| (w.max(MIN_SIZE.0), h.max(MIN_SIZE.1)))
        .unwrap_or(DEFAULT_SIZE);

    let mut app = App {
        connection: connection.clone(),
        qh: qh.clone(),
        _compositor: compositor,
        wl_surface,
        _wm_base: wm_base,
        _xdg_surface: xdg_surface,
        xdg_toplevel,
        titled_page: host.selected(),
        _decoration: decoration,
        cursor_shapes: globals.bind(&qh, 1..=1, ()).ok(),
        _viewporter: viewporter,
        _fractional: fractional,
        viewport,
        _fractional_scale: fractional_scale,
        geometry: window::Geometry::new(initial_size),
        graphics: Graphics::new(&connection)?,
        images: panels::Loader::new(wake.clone()),
        surface: None,
        keyboard: None,
        xkb: XkbKeyboard::new(),
        gestures: globals.bind(&qh, 1..=3, ()).ok(),
        pinch: None,
        finger_scroll: false,
        pointer: None,
        pointer_on_surface: false,
        pointer_pos: (0.0, 0.0),
        pointer_axis: (AxisScroll::default(), AxisScroll::default()),
        cursor_device: None,
        last_pointer_serial: 0,
        input_serial: 0,
        cursor_shape: None,
        data_device_manager,
        data_device: None,
        offers: HashMap::new(),
        selection_offer: None,
        _copy_source: None,
        copy_text: None,
        clipboard_host,
        clipboard_reads: read_tx,
        link_rx,
        target_rx,
        clipboard_rx,
        read_rx,
        input: InputState::default(),
        host,
        i18n,
        link,
        frames: frame::Schedule::new(),
        frame_callback: None,
        exit: false,
        fatal: None,
        ready_fd: options.ready_fd,
    };

    run_event_loop(
        &connection,
        &mut event_queue,
        &mut app,
        Some(&wake),
        |app| {
            app.drain_channels();
            // A single dispatch can contain several size and scale changes.
            if let Some((size, scale)) = app.geometry.take_change() {
                app.reconfigure(size, scale);
            }
            if !app.exit && app.should_render() {
                app.render();
                if app.titled_page != app.host.selected() {
                    app.titled_page = app.host.selected();
                    app.xdg_toplevel.set_title(app.host.window_title(&app.i18n));
                }
            }
            // Controls can queue edits during the build. Send them before poll.
            app.flush_outbox();
        },
        |app| app.exit,
        |app| app.idle_timeout(),
    )?;

    if let Some(surface) = app.surface.take() {
        app.graphics.destroy_surface(surface);
    }
    match app.fatal.take() {
        Some(error) => Err(error.into()),
        None => Ok(()),
    }
}

impl App {
    fn fail(&mut self, message: String) {
        log::error!("settings: {message}");
        self.fatal = Some(message);
        self.exit = true;
    }

    fn drain_channels(&mut self) {
        if let Some(surface) = &mut self.surface {
            let images_updated =
                self.images
                    .receive(&self.graphics.device, &mut surface.panels, &mut self.host);
            let wallpaper_updated =
                surface.receive_wallpaper(&self.graphics.device, &mut self.host);
            if images_updated || wallpaper_updated {
                self.frames.animating = true;
            }
        }
        while let Ok(event) = self.link_rx.try_recv() {
            self.link_event(event);
        }
        while let Ok(target) = self.target_rx.try_recv() {
            if !target.is_empty() && !self.host.navigate(&target) {
                log::warn!("settings: unknown page {target:?}");
            }
            self.link.focus_self();
            self.frames.animating = true;
        }
        while let Ok(event) = self.clipboard_rx.try_recv() {
            self.clipboard_event(event);
        }
        while let Ok(done) = self.read_rx.try_recv() {
            self.clipboard_read(done);
        }
    }

    fn link_event(&mut self, event: LinkEvent) {
        match event {
            LinkEvent::Snapshot(snapshot) => self.host.apply_snapshot(snapshot),
            LinkEvent::Rejected(detail) => self.host.rejected(detail),
            LinkEvent::Linked { read_only } => {
                if let Some(reason) = &read_only {
                    log::warn!("settings: read-only: {reason}");
                }
                self.host.linked(read_only);
            }
            LinkEvent::Lost(reason) => {
                log::debug!("settings: compositor link lost: {reason}");
                self.host.connection_lost(reason);
            }
        }
        self.frames.immediate = true;
    }

    fn flush_outbox(&mut self) {
        if !self.exit && self.input.primary_down() && self.host.pending_sound_drag() {
            return;
        }
        for (expected_revision, action) in self.host.take_outbox() {
            self.link.apply(expected_revision, action);
        }
    }
}
