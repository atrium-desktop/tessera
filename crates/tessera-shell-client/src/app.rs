//! The shell process: one panel surface, the chrome host drawn into it, and
//! the compositor link, driven by one `poll` loop.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tessera_desktop::notify::NotificationQueue;
use tessera_shell_catalog::{IconCache, ScanRequest, Scanner};

use tessera_shell::Shell;
use tessera_wl_client::{WakeReceiver, WakeSignal, XkbKeyboard, run_event_loop, wake_channel};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_callback::{self, WlCallback},
        wl_compositor::WlCompositor,
        wl_keyboard::WlKeyboard,
        wl_pointer::WlPointer,
        wl_region::WlRegion,
        wl_registry::{self, WlRegistry},
        wl_seat::WlSeat,
        wl_surface::{self, WlSurface},
    },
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
    text_input::zv3::client::{
        zwp_text_input_manager_v3::ZwpTextInputManagerV3, zwp_text_input_v3::ZwpTextInputV3,
    },
    viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
};

use crate::actions::{self, Intent};
use crate::dock::DockHost;
use crate::gpu::{Graphics, PanelGeometry, PanelSurface, physical_size};
use crate::input::{Keyboard, Pointer};
use crate::link::{Link, LinkEvent};
use crate::protocol::tessera_shell_panel_v1::TesseraShellPanelV1;
use crate::protocol::tessera_shell_v1::TesseraShellV1;
use crate::role::RoleState;

/// How often installed applications are rescanned; a scan that finds no
/// change costs no upload.
const APP_RESCAN_INTERVAL: Duration = Duration::from_secs(30);
/// The retention of the compositor's notification history is the
/// compositor's; the mirror only replaces snapshots, so its own TTL is moot.
const MIRROR_TTL_MS: u64 = u64::MAX;

/// Fallback tick while an animation has no mapped panel to request a frame on.
const ANIMATION_TICK: Duration = Duration::from_millis(8);

pub struct Options {
    pub socket: PathBuf,
}

pub(crate) struct App {
    connection: Connection,
    pub(crate) qh: QueueHandle<App>,
    wl_surface: WlSurface,
    compositor: WlCompositor,
    _manager: TesseraShellV1,
    panel: TesseraShellPanelV1,
    viewport: Option<WpViewport>,
    _fractional_scale: Option<WpFractionalScaleV1>,
    scale_120: u32,
    /// The panel's configured logical size; `None` until the first configure.
    pub(crate) logical_size: Option<(u32, u32)>,
    // Seat state. Pointer events arrive only inside the committed input
    // region; keyboard events only while the compositor granted exclusive
    // keyboard interactivity.
    pub(crate) _seat: Option<WlSeat>,
    pub(crate) wl_pointer: Option<WlPointer>,
    pub(crate) wl_keyboard: Option<WlKeyboard>,
    pub(crate) _text_input_manager: Option<ZwpTextInputManagerV3>,
    pub(crate) text_input: Option<ZwpTextInputV3>,
    pub(crate) ime: crate::ime::Session,
    pub(crate) clipboard: Option<crate::clipboard::Clipboard>,
    pub(crate) input_serial: u32,
    pub(crate) cursor_shapes: Option<WpCursorShapeManagerV1>,
    pub(crate) cursor_device: Option<WpCursorShapeDeviceV1>,
    pub(crate) pointer_serial: u32,
    cursor_shape: Option<Shape>,
    pub(crate) pointer: Pointer,
    pub(crate) keyboard: Keyboard,
    pub(crate) xkb: XkbKeyboard,
    /// The panel role state last requested of the compositor.
    role: RoleState,
    published_backdrop_bodies: Option<Vec<u8>>,
    dock: DockHost,
    /// The discovered applications the catalog was last built from.
    apps: Vec<tessera_desktop::app::Entry>,
    /// Whether the first asynchronous XDG application scan has been installed.
    catalog_loaded: bool,
    // Drop order matters: the swapchain, the chrome host and the icon
    // textures it borrows are released before the device they live on.
    surface: Option<PanelSurface>,
    animation_callback: Option<WlCallback>,
    pub(crate) shell: Shell,
    icons: IconCache,
    graphics: Graphics,
    link: Link,
    link_rx: WakeReceiver<LinkEvent>,
    /// The compositor's notification history, mirrored for the Control
    /// Center; replaced wholesale by each snapshot.
    notifications: Arc<Mutex<NotificationQueue>>,
    scanner: Scanner,
    /// The scan the catalog last asked for and when to ask again.
    scan: Option<ScanRequest>,
    next_scan: Instant,
    /// A rebuild is owed: a snapshot, a configure, input or a scale change.
    pub(crate) dirty: bool,
    /// Whether the previous frame left an active animation pending. Used to
    /// distinguish continuous animation steps from idle-wake frames so elapsed
    /// idle time is never fed into newly started springs.
    was_animating: bool,
    /// When a component asked to be rebuilt without animating.
    deadline: Option<Instant>,
    last_frame: Instant,
    pub(crate) exit: bool,
    fatal: Option<String>,
}

pub fn run(options: Options) -> Result<(), Box<dyn std::error::Error>> {
    // `WAYLAND_SOCKET` names the endpoint the compositor created for this
    // shell generation; libwayland consumes and unsets it.
    let connection = Connection::connect_to_env()?;
    // Create the shell's Vulkan device first (consuming `CAP_SYS_NICE` for
    // `VK_QUEUE_GLOBAL_PRIORITY_HIGH/REALTIME` when granted) and immediately
    // drop all process capabilities BEFORE spawning Link, Scanner, or tray
    // worker threads (ADR-0305).
    let graphics = Graphics::new(&connection)?;
    tessera_env::capabilities::drop_all_and_log("shell")?;

    let (globals, mut event_queue) = registry_queue_init::<App>(&connection)?;
    let qh = event_queue.handle();
    let wake = WakeSignal::new()?;
    let (link_tx, link_rx) = wake_channel::<LinkEvent>(wake.clone());
    #[cfg(feature = "chrome-dial")]
    let panel_tx = link_tx.clone();
    #[cfg(feature = "chrome-dial")]
    let panel_changed = move || {
        let _ = panel_tx.send(LinkEvent::DialChanged);
    };
    let link = Link::spawn(options.socket, link_tx)?;
    let scanner_wake = wake.clone();
    let scanner = Scanner::spawn(|| {}, move || scanner_wake.wake())?;

    let compositor: WlCompositor = globals.bind(&qh, 4..=6, ())?;
    let manager: TesseraShellV1 = globals
        .bind(&qh, 5..=5, ())
        .map_err(|_| "the compositor did not grant the shell role to this connection")?;
    let wl_surface = compositor.create_surface(&qh, ());
    let panel = manager.get_panel(&wl_surface, &qh, ());
    let seat: Option<WlSeat> = globals.bind(&qh, 1..=9, ()).ok();
    let text_input_manager: Option<ZwpTextInputManagerV3> = globals.bind(&qh, 1..=1, ()).ok();
    let text_input = seat
        .as_ref()
        .zip(text_input_manager.as_ref())
        .map(|(seat, manager)| manager.get_text_input(seat, &qh, ()));

    let viewporter: Option<WpViewporter> = globals.bind(&qh, 1..=1, ()).ok();
    let fractional: Option<WpFractionalScaleManagerV1> = globals.bind(&qh, 1..=1, ()).ok();
    let (viewport, fractional_scale) = match (&viewporter, &fractional) {
        (Some(viewporter), Some(manager)) => (
            Some(viewporter.get_viewport(&wl_surface, &qh, ())),
            Some(manager.get_fractional_scale(&wl_surface, &qh, ())),
        ),
        _ => (None, None),
    };
    wl_surface.commit();

    // SAFETY: the device is owned by `graphics`, which the App drops after
    // the shell (field order).
    let mut shell = unsafe { Shell::new(graphics.raw_device()) }?;
    let notifications = Arc::new(Mutex::new(NotificationQueue::new(MIRROR_TTL_MS)));
    // Registration order is paint order: the Dock first, transient readings
    // above it, Pivot and Dial sheet above those, the battery
    // barrier above everything.
    let dock = DockHost::load();
    // Seed the shell with the embedded built-in textures (Applications
    // launcher variants and the unknown-application icon) before adding
    // components so frame one renders canonical icons instead of waiting on
    // the background XDG catalog scan.
    let icons = tessera_shell_catalog::build_builtin_icon_cache(graphics.device(), 1);
    shell.set_app_catalog(dock.builtin_catalog(&icons));
    #[cfg(feature = "chrome-dock")]
    shell.add(Box::new(tessera_shell_dock::Dock::new()));
    shell.add(Box::new(tessera_shell_skylight::Skylight::new()));
    shell.add(Box::new(tessera_shell_echo::EchoToast::new()));
    #[cfg(feature = "chrome-pivot")]
    shell.add(Box::new(tessera_shell_pivot::Pivot::new()));
    // The SNI tray host lives with its only consumer.
    #[cfg(feature = "chrome-dial")]
    shell.add(Box::new(tessera_shell_dial::Dial::with_wake(
        graphics.device(),
        tessera_shell_dial::tray::spawn_with_wake(panel_changed.clone()),
        Arc::clone(&notifications),
        panel_changed,
    )));
    shell.add(Box::new(tessera_shell_skylight::BatteryAlert::new()));
    apply_preview_request(&mut shell);

    let mut app = App {
        connection: connection.clone(),
        qh: qh.clone(),
        wl_surface,
        compositor,
        _manager: manager,
        panel,
        viewport,
        _fractional_scale: fractional_scale,
        scale_120: 120,
        logical_size: None,
        clipboard: seat
            .as_ref()
            .and_then(|seat| crate::clipboard::Clipboard::new(&globals, seat, &qh)),
        input_serial: 0,
        _seat: seat,
        wl_pointer: None,
        wl_keyboard: None,
        _text_input_manager: text_input_manager,
        text_input,
        ime: Default::default(),
        cursor_shapes: globals.bind(&qh, 1..=1, ()).ok(),
        cursor_device: None,
        pointer_serial: 0,
        cursor_shape: None,
        pointer: Pointer::default(),
        keyboard: Keyboard::default(),
        xkb: XkbKeyboard::new(),
        role: RoleState::default(),
        published_backdrop_bodies: None,
        dock,
        apps: Vec::new(),
        catalog_loaded: false,
        surface: None,
        animation_callback: None,
        shell,
        icons,
        graphics,
        link,
        link_rx,
        notifications,
        scanner,
        scan: None,
        next_scan: Instant::now(),
        dirty: true,
        was_animating: false,
        deadline: None,
        last_frame: Instant::now(),
        exit: false,
        fatal: None,
    };

    run_event_loop(
        &connection,
        &mut event_queue,
        &mut app,
        Some(&wake),
        App::tick,
        |app| app.exit,
        App::poll_timeout,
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
    fn scale(&self) -> f32 {
        self.scale_120 as f32 / 120.0
    }

    fn icon_scale(&self) -> u32 {
        self.scale_120.div_ceil(120).max(1)
    }

    fn set_scale_120(&mut self, scale_120: u32) {
        let scale_120 = scale_120.max(1);
        if scale_120 == self.scale_120 {
            return;
        }
        let previous_icon_scale = self.icon_scale();
        self.scale_120 = scale_120;
        self.dirty = true;
        let icon_scale = self.icon_scale();
        if !self.catalog_loaded && icon_scale != previous_icon_scale {
            // Re-rasterize the preloaded built-in icons at the real display
            // scale if PreferredScale arrives before the first XDG scan lands.
            let icons =
                tessera_shell_catalog::build_builtin_icon_cache(self.graphics.device(), icon_scale);
            self.shell
                .set_app_catalog(self.dock.builtin_catalog(&icons));
            self.icons = icons;
        }
        self.want_scan(None);
    }

    fn fail(&mut self, message: String) {
        log::error!("shell: {message}");
        self.fatal = Some(message);
        self.exit = true;
    }

    fn tick(&mut self) {
        while let Ok(event) = self.link_rx.try_recv() {
            self.link_event(event);
        }
        self.maintain_catalog();
        for key in self.keyboard.repeats(Instant::now()) {
            self.deliver_key(key);
        }
        let now = Instant::now();
        let deadline_due = self.deadline.is_some_and(|at| now >= at);
        if deadline_due {
            // A component's timed state change (a toast leaving its window)
            // is not an animation; the host rebuilds when it falls due.
            self.shell.mark_dirty();
            self.deadline = None;
            self.dirty = true;
        }
        if self.can_render_now()
            && (self.dirty || self.animation_deadline(now).is_some_and(|at| now >= at))
        {
            self.frame();
        }
    }

    /// True when no compositor frame callback is in flight. Coalescing `dirty`
    /// updates behind an active `wl_surface.frame` prevents high-rate pointer
    /// motion or async status snapshots from submitting unpaced mid-cycle
    /// frames that jitter animation `dt` and stall on swapchain acquire.
    fn can_render_now(&self) -> bool {
        self.animation_callback.is_none()
    }

    fn animation_deadline(&self, now: Instant) -> Option<Instant> {
        if self.logical_size.is_none() || !self.can_render_now() || !self.shell.anim_pending() {
            return None;
        }
        Some(if self.surface.is_some() {
            now
        } else {
            self.last_frame + ANIMATION_TICK
        })
    }

    fn poll_timeout(&self) -> Option<Duration> {
        if self.dirty && self.can_render_now() {
            return Some(Duration::ZERO);
        }
        let now = Instant::now();
        [
            self.can_render_now().then_some(self.deadline).flatten(),
            self.animation_deadline(now),
            self.keyboard.next_repeat(),
            self.scan.is_some().then_some(self.next_scan),
        ]
        .into_iter()
        .flatten()
        .min()
        .map(|at| at.saturating_duration_since(now))
    }

    /// Hand one resolved key to the chrome that captures the keyboard.
    pub(crate) fn deliver_key(&mut self, key: tessera_primitives::input::KeyChar) {
        if self.shell.captures_keyboard() {
            self.shell.key_char(key);
            self.dirty = true;
            self.dispatch_intents();
        }
    }

    /// Send what the components asked for to where it is executed.
    fn dispatch_intents(&mut self) {
        self.apply_dock_intents();
        for intent in actions::drain(&mut self.shell) {
            match intent {
                Intent::Copy(text) => {
                    if let Some(clipboard) = &self.clipboard {
                        clipboard.copy(&self.qh, self.input_serial, text);
                    } else {
                        log::warn!("shell: clipboard unavailable");
                    }
                }
                Intent::Entry(dispatch) => self.link.act(dispatch),
                Intent::Session(action) => self.panel.session_action(action),
                Intent::OpenBuiltin(app) => self.panel.open_builtin(app),
                Intent::DismissLocally(id) => {
                    self.notifications
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .dismiss(id);
                }
            }
        }
    }

    /// Persist the dock's pin, order and edge edits, and hand the resolved
    /// catalog back; the dock applied each edit optimistically.
    fn apply_dock_intents(&mut self) {
        let pins = crate::chrome::take_dock_pin_actions(&mut self.shell);
        let reorder = crate::chrome::take_dock_reorder(&mut self.shell);
        let position = crate::chrome::take_dock_position(&mut self.shell);
        let mut changed = false;
        if self.catalog_loaded {
            changed |= self.dock.pin(&self.apps, &self.icons, &pins);
            if let Some(order) = reorder {
                changed |= self.dock.reorder(order);
            }
        }
        if let Some(position) = position {
            changed |= self.dock.move_to(position);
        }
        if changed {
            let catalog = if self.catalog_loaded {
                self.dock.catalog(&self.apps, &self.icons)
            } else {
                self.dock.builtin_catalog(&self.icons)
            };
            self.shell.set_app_catalog(catalog);
            self.dirty = true;
        }
    }

    /// Ask for a scan when the theme or scale changed or the rescan interval
    /// elapsed, and install a changed result.
    fn maintain_catalog(&mut self) {
        if let Some(result) = self.scanner.try_result() {
            // Upload first; the catalog that names the textures is pushed in
            // the same step, and the old cache is released only after it.
            let icons = crate::pace::measure("catalog_upload", || {
                tessera_shell_catalog::build_icon_cache(self.graphics.device(), &result.decoded)
            });
            crate::pace::measure("catalog_install", || {
                self.shell
                    .set_app_catalog(self.dock.catalog(&result.apps, &icons));
                self.apps = result.apps;
                self.icons = icons;
                self.catalog_loaded = true;
            });
            self.dirty = true;
        }
        if let Some(request) = &self.scan
            && Instant::now() >= self.next_scan
        {
            self.scanner.request(request.clone());
            self.next_scan = Instant::now() + APP_RESCAN_INTERVAL;
        }
    }

    /// The catalog follows the configured icon theme and the panel's scale.
    fn want_scan(&mut self, icon_theme: Option<String>) {
        let icon_theme =
            icon_theme.or_else(|| self.scan.as_ref().map(|scan| scan.icon_theme.clone()));
        let Some(icon_theme) = icon_theme else {
            return;
        };
        let request = ScanRequest {
            icon_theme,
            scale: self.icon_scale(),
        };
        if self.scan.as_ref() != Some(&request) {
            self.scan = Some(request);
            self.next_scan = Instant::now();
        }
    }

    fn link_event(&mut self, event: LinkEvent) {
        match event {
            LinkEvent::Settings(snapshot) => {
                let preferences = &snapshot.preferences;
                let material = snapshot
                    .material
                    .map_or(preferences.material, |resolved| resolved.effective);
                self.shell
                    .set_appearance(preferences, snapshot.color_theme, material);
                self.shell.set_reduced_motion(preferences.reduced_motion);
                let icon_theme = preferences.icon_theme.clone();
                self.shell.set_hot_zones(snapshot.hot_zones.resolve());
                self.shell.set_settings(*snapshot);
                self.want_scan(Some(icon_theme));
            }
            LinkEvent::SystemStatus(status) => {
                {
                    let mut history = self.notifications.lock().unwrap_or_else(|e| e.into_inner());
                    if history.do_not_disturb() != status.do_not_disturb {
                        history.set_do_not_disturb(status.do_not_disturb);
                    }
                }
                self.shell.set_system_status(*status);
            }
            LinkEvent::DesktopEntries(entries) => {
                crate::chrome::set_desktop_entries(&mut self.shell, &entries);
            }
            #[cfg(feature = "chrome-dial")]
            LinkEvent::DialChanged => {
                if !crate::chrome::dial_active(&self.shell) {
                    return;
                }
                self.shell.mark_dirty();
            }
            LinkEvent::Notifications(entries) => {
                self.notifications
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .replace(entries);
                if crate::chrome::sheet_active(&self.shell) {
                    self.shell.mark_dirty();
                }
            }
            LinkEvent::Windows { visible, all } => {
                self.shell.set_windows(visible, true, true);
                self.shell.set_all_windows(all, true, true);
            }
            LinkEvent::SpaceUse(space_use) => self.shell.set_space_use(space_use),
            LinkEvent::Refused(reason) => log::debug!("shell: refused: {reason}"),
            LinkEvent::Notified(notification) => self.shell.post_notification(&notification),
            LinkEvent::Workspaces(workspaces) => self.shell.set_workspaces(*workspaces),
        }
        self.dirty = true;
    }

    fn frame(&mut self) {
        self.dirty = false;
        let Some(logical) = self.logical_size else {
            return;
        };
        let now = Instant::now();
        let dt = frame_dt(now.duration_since(self.last_frame), self.was_animating);
        self.last_frame = now;
        self.shell.set_scale(self.scale());
        let display = (logical.0 as f32, logical.1 as f32);
        let input = self.pointer.take_frame(display, dt);
        // Publishing a scene can create several icon masks and glyph textures.
        // Flush their writes together before a panel frame samples the scene.
        let prepared = crate::pace::measure("panel_prepare", || {
            let mut uploads = self.graphics.device().uploads_begin()?;
            self.shell.prepare_frame(&input);
            uploads.flush()
        });
        if let Err(error) = prepared {
            self.fail(format!("prepare panel uploads: {error}"));
            return;
        }
        self.dispatch_intents();
        self.sync_text_input();
        let role_changed = self.sync_role_state(display);
        if self.shell.requires_composition() {
            let scene_changed = self.shell.take_scene_changed();
            let damage = self.shell.chrome_damage_regions(display, scene_changed);
            self.present(logical, damage, role_changed);
        } else if !self.unmap() && role_changed {
            // Nothing else commits this frame; the double-buffered input
            // region and keyboard mode still have to apply.
            self.wl_surface.commit();
        }
        self.sync_cursor(display);
        self.was_animating = self.shell.anim_pending();
        self.deadline = self
            .shell
            .next_animation_deadline()
            .map(|delay| Instant::now() + delay);
    }

    fn present(
        &mut self,
        logical: (u32, u32),
        damage: Option<Vec<tessera_primitives::Rect>>,
        role_changed: bool,
    ) {
        let scale = self.scale();
        let display = (logical.0 as f32, logical.1 as f32);
        let bounds = (self.panel.version() >= 2)
            .then(|| self.shell.painted_regions(display))
            .flatten()
            .and_then(|regions| regions.into_iter().reduce(|a, b| a.union(b)))
            .and_then(|rect| {
                rect.intersect(tessera_primitives::Rect::new(
                    0,
                    0,
                    logical.0 as i32,
                    logical.1 as i32,
                ))
            });
        let geometry = PanelGeometry::new(logical, scale, bounds, self.panel.version() >= 3);
        let size = geometry.buffer.size;
        let physical = physical_size((size.w as u32, size.h as u32), scale);
        let result = match &mut self.surface {
            Some(surface) => surface.resize(physical),
            None => self
                .graphics
                .create_surface(&self.connection, &self.wl_surface, physical)
                .map(|surface| self.surface = Some(surface)),
        };
        if let Err(error) = result {
            self.fail(format!("panel surface: {error}"));
            return;
        }
        // Mesa commits the matching panel buffer in queue present. Send the
        // shapes on the same display before presenting that buffer.
        let extended_shapes = self.panel.version() >= 4;
        let bodies = self
            .shell
            .backdrop_bodies()
            .iter()
            .take(32)
            .flat_map(|body| {
                let bounds = body.bounds;
                let (beak_side, beak_offset, beak_width, beak_height) = match body.beak {
                    Some(beak) => (
                        f32::from(beak.side as u8),
                        beak.offset,
                        beak.width,
                        beak.height,
                    ),
                    None => (0.0, 0.0, 0.0, 0.0),
                };
                [
                    bounds.x,
                    bounds.y,
                    bounds.w,
                    bounds.h,
                    body.radius,
                    body.opacity,
                    body.curvature,
                    beak_side,
                    beak_offset,
                    beak_width,
                    beak_height,
                ]
                .into_iter()
                .take(if extended_shapes { 11 } else { 6 })
            })
            .flat_map(f32::to_le_bytes)
            .collect();
        let backdrop_changed = self.published_backdrop_bodies.as_ref() != Some(&bodies);
        if let Some(surface) = &mut self.surface {
            let request_frame = self.animation_callback.is_none() && self.shell.anim_pending();
            match surface.render(&mut self.shell, geometry, damage, |geometry_changed| {
                if request_frame {
                    self.animation_callback = Some(self.wl_surface.frame(&self.qh, ()));
                }
                if geometry_changed {
                    if self.panel.version() >= 2 {
                        let rect = bounds.unwrap_or_default();
                        self.panel.set_paint_bounds(
                            rect.origin.x,
                            rect.origin.y,
                            rect.size.w as u32,
                            rect.size.h as u32,
                        );
                    }
                    if self.panel.version() >= 3 {
                        let rect = geometry.buffer;
                        self.panel.set_buffer_rect(
                            rect.origin.x,
                            rect.origin.y,
                            size.w as u32,
                            size.h as u32,
                        );
                    }
                    if let Some(viewport) = &self.viewport {
                        viewport.set_destination(size.w, size.h);
                    } else {
                        self.wl_surface
                            .set_buffer_scale(self.scale_120.div_ceil(120) as i32);
                    }
                }
                if backdrop_changed {
                    if extended_shapes {
                        self.panel.set_backdrop_shapes(bodies.clone());
                    } else {
                        self.panel.set_backdrop_bodies(bodies.clone());
                    }
                    self.published_backdrop_bodies = Some(bodies);
                }
            }) {
                Ok(false) if role_changed || backdrop_changed || request_frame => {
                    self.wl_surface.commit();
                }
                Ok(_) => (),
                Err(error) => self.fail(format!("render: {error}")),
            }
        }
    }

    /// Withdraw the panel's pixels: destroy the swapchain and commit a null
    /// buffer, so the compositor keeps direct scanout while nothing draws.
    /// Returns whether it committed.
    fn unmap(&mut self) -> bool {
        let Some(surface) = self.surface.take() else {
            return false;
        };
        self.graphics.destroy_surface(surface);
        self.animation_callback = None;
        self.was_animating = false;
        self.published_backdrop_bodies = None;
        self.wl_surface.attach(None, 0, 0);
        self.wl_surface.commit();
        true
    }

    /// Request the role state this frame's chrome needs: input region,
    /// keyboard mode, work-area reservation, the dock's edge, minimize
    /// targets and live previews. All are double-buffered and apply with the
    /// frame's commit. Returns whether anything was requested.
    fn sync_role_state(&mut self, display: (f32, f32)) -> bool {
        let wanted = crate::role::wanted(&self.shell, display, self.dock.position());
        self.role.apply(
            wanted,
            &self.panel,
            &self.wl_surface,
            &self.compositor,
            &self.qh,
        )
    }

    /// Show the cursor shape the chrome under the pointer asks for.
    fn sync_cursor(&mut self, display: (f32, f32)) {
        let Some((x, y)) = self.pointer.position() else {
            return;
        };
        let shape = self
            .shell
            .cursor_shape_at(x, y, display)
            .and_then(|shape| Shape::try_from(shape as u32).ok())
            .unwrap_or(Shape::Default);
        if self.cursor_shape == Some(shape) {
            return;
        }
        if let Some(device) = &self.cursor_device {
            device.set_shape(self.pointer_serial, shape);
            self.cursor_shape = Some(shape);
        }
    }

    /// The pointer entered the panel: the cursor must be set again.
    pub(crate) fn forget_cursor(&mut self) {
        self.cursor_shape = None;
    }
}

impl Dispatch<WlCallback, ()> for App {
    fn event(
        app: &mut Self,
        callback: &WlCallback,
        _: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // A callback from before an unmap can arrive after the panel remaps.
        if app.animation_callback.as_ref() == Some(callback) {
            app.animation_callback = None;
        }
    }
}

impl Dispatch<WpFractionalScaleV1, ()> for App {
    fn event(
        app: &mut Self,
        _: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            app.set_scale_120(scale);
        }
    }
}

impl Dispatch<WlSurface, ()> for App {
    fn event(
        app: &mut Self,
        _: &WlSurface,
        event: wl_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // Without fractional scaling the integer preferred scale decides.
        if let wl_surface::Event::PreferredBufferScale { factor } = event
            && app.viewport.is_none()
        {
            app.set_scale_120((factor.max(1) as u32) * 120);
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for App {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

wayland_client::delegate_noop!(App: ignore WlCompositor);
wayland_client::delegate_noop!(App: ignore WpCursorShapeManagerV1);
wayland_client::delegate_noop!(App: ignore WpCursorShapeDeviceV1);
wayland_client::delegate_noop!(App: ignore WlRegion);
wayland_client::delegate_noop!(App: ignore TesseraShellV1);
wayland_client::delegate_noop!(App: ignore WpViewporter);
wayland_client::delegate_noop!(App: ignore WpViewport);
wayland_client::delegate_noop!(App: ignore WpFractionalScaleManagerV1);
wayland_client::delegate_noop!(App: ignore ZwpTextInputManagerV3);

/// Compute the animation delta for this frame. When waking from quiescence
/// (`!was_animating`), wall-clock idle time is not an animation step: cap it
/// to a single 60 Hz frame so newly triggered springs begin smoothly instead
/// of jumping ~64% on frame 1.
fn frame_dt(elapsed: Duration, was_animating: bool) -> f32 {
    let max_dt = if was_animating { 0.1 } else { 1.0 / 60.0 };
    elapsed.as_secs_f32().clamp(0.0, max_dt)
}

/// `TESSERA_PREVIEW` opens a shell surface at startup for design review, as
/// it does for compositor chrome.
fn apply_preview_request(shell: &mut Shell) {
    if let Ok(preview) = std::env::var("TESSERA_PREVIEW") {
        match preview.trim().to_ascii_lowercase().as_str() {
            "dial" | "control-center" | "control_center" => crate::chrome::toggle_dial(shell),
            "echo" => crate::chrome::open_echo(shell),
            "pivot" => crate::chrome::toggle_pivot(shell),
            "skylight" => crate::chrome::open_skylight(shell),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_wake_caps_dt_to_one_frame_while_active_animation_tracks_real_elapsed() {
        let idle_wake = frame_dt(Duration::from_secs(2), false);
        assert!((idle_wake - (1.0 / 60.0)).abs() < 1e-5);

        let short_idle = frame_dt(Duration::from_millis(8), false);
        assert!((short_idle - 0.008).abs() < 1e-5);

        let active_step = frame_dt(Duration::from_millis(33), true);
        assert!((active_step - 0.033).abs() < 1e-5);

        let active_clamped = frame_dt(Duration::from_millis(250), true);
        assert!((active_clamped - 0.1).abs() < 1e-5);
    }
}
