//! Hardware-accelerated Vulkan GPU Wayland `xdg_toplevel` host and offline PNG
//! renderer for per-component previews (ADR-0278, ADR-0349).
//!
//! Shares the same GPU rendering, fractional HiDPI, cursor-shape, `ScrollFrame`,
//! and vsync frame-pacing architecture as `tessera-settings` and
//! `tessera-shell-client`:
//!
//! - Renders the unobstructed production [`tessera_shell::Shell`] stage and
//!   optional attached right-hand Inspector drawer into a single Vulkan
//!   `optics_gfx::Canvas` pass with hardware clip rects and zero CPU pixel copies.
//! - Uses [`tessera_wl_client::ScrollFrame`] for native mouse-wheel steps vs
//!   touchpad pixel deltas, and vsync `wl_surface.frame` coalescing for locked
//!   native refresh-rate scrolling and animations.
//! - Offline `--png` and `--ready-fd` captures render strictly the pure stage
//!   without the Inspector drawer.

use std::ffi::CStr;
use std::fs::File;
use std::io::Write;
use std::os::fd::{AsFd, FromRawFd};
use std::os::raw::c_void;
use std::path::Path;
use std::time::{Duration, Instant};

use ash::vk::{self, Handle};
use optics_ui::{CursorHint, MouseButton};
use tessera_design::SettingsColors;
use tessera_primitives::input::{KeyChar, Mods};
use tessera_shell::Input;
use tessera_wl_client::{
    BTN_LEFT, BTN_MIDDLE, BTN_RIGHT, Keysym, Scroll, ScrollFrame, XkbKeyboard, run_event_loop,
};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{
    wl_callback::{self, WlCallback},
    wl_compositor::WlCompositor,
    wl_keyboard::{self, WlKeyboard},
    wl_pointer::{self, WlPointer},
    wl_registry::{self, WlRegistry},
    wl_seat::{self, WlSeat},
    wl_surface::{self, WlSurface},
};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum};
use wayland_protocols::wp::cursor_shape::v1::client::{
    wp_cursor_shape_device_v1::{Shape, WpCursorShapeDeviceV1},
    wp_cursor_shape_manager_v1::WpCursorShapeManagerV1,
};
use wayland_protocols::wp::fractional_scale::v1::client::{
    wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
    wp_fractional_scale_v1::{self, WpFractionalScaleV1},
};
use wayland_protocols::wp::viewporter::client::{
    wp_viewport::WpViewport, wp_viewporter::WpViewporter,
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

use crate::PreviewApp;
use crate::controls::{
    Control, ControlEvent, ID_EXPORT_PNG, ID_HIDE_DRAWER, ID_HIGH_CONTRAST, ID_REDUCED_MOTION,
    ID_REOPEN, ID_THEME, INSPECTOR_BOTTOM_HEIGHT, INSPECTOR_DRAWER_WIDTH, InspectorUi, SeamEdge,
};
use crate::host::HostState;
use crate::png;

const INSTANCE_EXTENSIONS: [&CStr; 2] = [c"VK_KHR_surface", c"VK_KHR_wayland_surface"];
const DEVICE_EXTENSIONS: [&CStr; 1] = [c"VK_KHR_swapchain"];

const STAGE_MIN_WIDTH: u32 = 320;
const WINDOW_MIN_HEIGHT: u32 = 280;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pane {
    Stage,
    Drawer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DrawerDock {
    None,
    Right,
    Bottom,
}

#[derive(Debug, Clone, Copy)]
struct PaneLayout {
    dock: DrawerDock,
    /// Stage extent in logical pixels at `(0, 0)`.
    stage: (u32, u32),
    /// Drawer rect `(x, y, w, h)` in logical pixels.
    drawer: (u32, u32, u32, u32),
}

impl PaneLayout {
    fn seam(&self) -> SeamEdge {
        match self.dock {
            DrawerDock::Bottom => SeamEdge::Top,
            DrawerDock::Right | DrawerDock::None => SeamEdge::Left,
        }
    }
}

fn prefers_bottom_dock(stage_default: (u32, u32)) -> bool {
    stage_default.0 >= 800 && stage_default.1 <= 420
}

/// Configuration passed from CLI into the live GPU preview host.
#[derive(Debug, Clone, Copy)]
pub struct RunConfig {
    pub dark: bool,
    pub high_contrast: bool,
    pub reduced_motion: bool,
    pub stage_size: (u32, u32),
    pub ready_fd: Option<i32>,
    pub open_inspector: bool,
}

fn submit_cpu_frame(
    shell: &mut tessera_shell::Shell,
    canvas: &mut optics_gfx::Canvas,
    pw: u32,
    ph: u32,
    bg: [u8; 4],
) -> Result<(u32, u32, Vec<u8>), String> {
    let clear = argb_u32(bg);
    let pass = canvas
        .begin_session(
            (),
            optics_gfx::CanvasPassOptions {
                clear: Some(clear),
                ..Default::default()
            },
        )
        .map_err(|e| format!("begin_session: {e}"))?;
    // SAFETY: `pass` is an active CPU canvas pass for this frame.
    unsafe {
        shell
            .submit(pass.as_raw().cast())
            .map_err(|e| format!("submit: {e}"))?;
    }
    pass.end().map_err(|e| format!("end pass: {e}"))?;

    let (_, _, stride, pixels) = canvas
        .read_pixels()
        .ok_or_else(|| "read_pixels returned None".to_string())?;
    let mut tight = Vec::with_capacity((pw * ph * 4) as usize);
    for y in 0..ph as usize {
        let start = y * stride as usize;
        tight.extend_from_slice(&pixels[start..start + (pw as usize) * 4]);
    }
    Ok((pw, ph, tight))
}

fn argb_u32(rgba: [u8; 4]) -> u32 {
    u32::from(rgba[3]) << 24
        | u32::from(rgba[0]) << 16
        | u32::from(rgba[1]) << 8
        | u32::from(rgba[2])
}

pub(crate) fn export_dark_light_pair_for<A: PreviewApp + ?Sized>(
    app: &mut A,
    path: &Path,
    logical_size: (f32, f32),
    scale: f32,
    settle_frames: usize,
) -> Result<(), String> {
    let pw = (logical_size.0 * scale).round().max(1.0) as u32;
    let ph = (logical_size.1 * scale).round().max(1.0) as u32;
    let mut panels = Vec::with_capacity(2);
    for dark in [true, false] {
        let mut host = HostState::new(dark, scale)?;
        host.reduced_motion = true;
        host.sync_design();
        app.mount(&mut host);
        let mut canvas =
            optics_gfx::Canvas::new_cpu(pw, ph, 1.0).map_err(|e| format!("cpu canvas: {e}"))?;
        let input = Input::new(logical_size, 0.016);
        for _ in 0..settle_frames.max(1) {
            app.before_frame(&mut host, &input);
            host.shell.mark_dirty();
            host.shell.prepare_frame(&input);
        }
        let bg = host.backdrop_rgba();
        let (_, _, rgba) = submit_cpu_frame(&mut host.shell, &mut canvas, pw, ph, bg)?;
        panels.push(rgba);
    }
    write_side_by_side_png(path, pw, ph, &panels[0], &panels[1])
}

fn write_side_by_side_png(
    path: &Path,
    pw: u32,
    ph: u32,
    left: &[u8],
    right: &[u8],
) -> Result<(), String> {
    let sheet_w = pw * 2;
    let sheet_h = ph;
    let mut sheet = vec![0u8; (sheet_w * sheet_h * 4) as usize];
    png::blit(&mut sheet, sheet_w, 0, 0, left, pw, ph);
    png::blit(&mut sheet, sheet_w, pw, 0, right, pw, ph);
    let bytes = png::encode_rgba(sheet_w, sheet_h, &sheet)?;
    std::fs::write(path, bytes).map_err(|e| format!("write {}: {e}", path.display()))
}

// ---------------------------------------------------------------------------
// Vulkan GPU device & Wayland swapchain bridge (matches tessera-settings)
// ---------------------------------------------------------------------------

struct AshBridge {
    _entry: ash::Entry,
    _instance: ash::Instance,
    wayland: ash::khr::wayland_surface::Instance,
    surface: ash::khr::surface::Instance,
}

impl AshBridge {
    fn new(connection: &Connection, device: &optics_gfx::Device) -> Result<Self, String> {
        // SAFETY: loading the system Vulkan loader has no preconditions.
        let entry = unsafe { ash::Entry::load() }.map_err(|_| "Vulkan loader unavailable")?;
        // SAFETY: `device` owns this VkInstance and outlives `AshBridge`.
        let instance = unsafe {
            ash::Instance::load(
                entry.static_fn(),
                vk::Instance::from_raw(device.vk_instance() as usize as u64),
            )
        };
        let wayland = ash::khr::wayland_surface::Instance::new(&entry, &instance);
        let surface = ash::khr::surface::Instance::new(&entry, &instance);
        if connection.backend().display_ptr().is_null() {
            return Err("Wayland display pointer is null".into());
        }
        Ok(Self {
            _entry: entry,
            _instance: instance,
            wayland,
            surface,
        })
    }

    fn create_surface(
        &self,
        connection: &Connection,
        surface: &WlSurface,
    ) -> Result<vk::SurfaceKHR, String> {
        let display = connection.backend().display_ptr();
        let proxy = surface.id().as_ptr();
        if display.is_null() || proxy.is_null() {
            return Err("Wayland surface proxy is null".into());
        }
        let info = vk::WaylandSurfaceCreateInfoKHR::default()
            .display(display.cast())
            .surface(proxy.cast());
        // SAFETY: `display` and `proxy` are live proxies of `connection`.
        unsafe { self.wayland.create_wayland_surface(&info, None) }
            .map_err(|e| format!("vkCreateWaylandSurfaceKHR failed: {e}"))
    }

    fn destroy_surface(&self, surface: vk::SurfaceKHR) {
        // SAFETY: callers destroy the `optics_gfx::Surface` built on it first.
        unsafe { self.surface.destroy_surface(surface, None) };
    }
}

struct Graphics {
    device: optics_gfx::Device,
    ash: AshBridge,
}

impl Graphics {
    fn new(connection: &Connection) -> Result<Self, String> {
        let device = optics_gfx::Device::new(true, &INSTANCE_EXTENSIONS, &DEVICE_EXTENSIONS, 2)
            .map_err(|e| format!("Vulkan device init failed: {e}"))?;
        let ash = AshBridge::new(connection, &device)?;
        Ok(Self { device, ash })
    }

    fn raw_device(&self) -> *mut c_void {
        self.device.as_raw().cast()
    }

    fn create_surface(
        &self,
        connection: &Connection,
        wl_surface: &WlSurface,
        logical_size: (u32, u32),
        scale: f32,
    ) -> Result<GpuSurface, String> {
        let physical = physical_size(logical_size, scale);
        let vk_surface = self.ash.create_surface(connection, wl_surface)?;
        // SAFETY: `vk_surface` was created on this device's instance and is destroyed
        // after `optics_gfx::Surface` in `destroy_surface`.
        let surface = match unsafe {
            optics_gfx::Surface::from_vk(
                &self.device,
                vk_surface.as_raw() as usize as *mut c_void,
                physical.0,
                physical.1,
                true,
            )
        } {
            Ok(surface) => surface,
            Err(err) => {
                self.ash.destroy_surface(vk_surface);
                return Err(format!("optics_gfx::Surface::from_vk: {err}"));
            }
        };
        let canvas = match optics_gfx::Canvas::new(&surface) {
            Ok(canvas) => canvas,
            Err(err) => {
                drop(surface);
                self.ash.destroy_surface(vk_surface);
                return Err(format!("optics_gfx::Canvas::new: {err}"));
            }
        };
        Ok(GpuSurface {
            surface,
            canvas,
            vk_surface,
            logical_size,
            scale,
        })
    }

    fn destroy_surface(&self, surface: GpuSurface) {
        let _ = self.device.wait_idle();
        let vk_surface = surface.vk_surface;
        drop(surface);
        self.ash.destroy_surface(vk_surface);
    }
}

struct GpuSurface {
    surface: optics_gfx::Surface,
    canvas: optics_gfx::Canvas,
    vk_surface: vk::SurfaceKHR,
    logical_size: (u32, u32),
    scale: f32,
}

impl GpuSurface {
    fn resize(&mut self, logical_size: (u32, u32), scale: f32) -> Result<(), String> {
        let physical = physical_size(logical_size, scale);
        if self.surface.size() != physical {
            self.surface
                .resize(physical.0, physical.1)
                .map_err(|e| format!("surface resize: {e}"))?;
        }
        self.logical_size = logical_size;
        self.scale = scale;
        Ok(())
    }
}

fn physical_size(logical: (u32, u32), scale: f32) -> (u32, u32) {
    let scale = scale.max(0.01);
    (
        (logical.0.max(1) as f32 * scale).round().max(1.0) as u32,
        (logical.1.max(1) as f32 * scale).round().max(1.0) as u32,
    )
}

// ---------------------------------------------------------------------------
// Geometry coalescing & vsync frame pacing (matches tessera-settings)
// ---------------------------------------------------------------------------

struct Geometry {
    size: (u32, u32),
    proposed: Option<(u32, u32)>,
    scale_120: u32,
    configured: bool,
    applied: Option<((u32, u32), u32)>,
}

impl Geometry {
    fn new(size: (u32, u32)) -> Self {
        Self {
            size,
            proposed: None,
            scale_120: 120,
            configured: false,
            applied: None,
        }
    }

    fn propose(&mut self, width: i32, height: i32) {
        let dim = |val: i32, current: u32, min: u32| {
            if val > 0 {
                (val as u32).max(min)
            } else {
                current
            }
        };
        self.proposed = Some((
            dim(width, self.size.0, STAGE_MIN_WIDTH),
            dim(height, self.size.1, WINDOW_MIN_HEIGHT),
        ));
    }

    fn acknowledge(&mut self) {
        self.configured = true;
        if let Some(size) = self.proposed.take() {
            self.size = size;
        }
    }

    fn set_size(&mut self, size: (u32, u32)) {
        self.size = (size.0.max(STAGE_MIN_WIDTH), size.1.max(WINDOW_MIN_HEIGHT));
    }

    fn take_change(&mut self) -> Option<((u32, u32), u32)> {
        let next = (self.size, self.scale_120);
        if !self.configured || self.applied == Some(next) {
            return None;
        }
        self.applied = Some(next);
        Some(next)
    }
}

struct Schedule {
    last_frame: Instant,
    immediate: bool,
    continuous: bool,
    animating: bool,
}

impl Schedule {
    fn new() -> Self {
        Self {
            last_frame: Instant::now(),
            immediate: true,
            continuous: false,
            animating: false,
        }
    }

    fn discrete_input(&mut self) {
        self.immediate = true;
    }

    fn continuous_input(&mut self) {
        self.continuous = true;
    }

    fn due(&self, waiting_callback: bool) -> bool {
        self.immediate || (!waiting_callback && (self.continuous || self.animating))
    }

    fn finish(&mut self, animating: bool, extra_immediate: bool) {
        self.immediate = extra_immediate;
        self.continuous = false;
        self.animating = animating;
    }
}

// ---------------------------------------------------------------------------
// Live Wayland GPU application state
// ---------------------------------------------------------------------------

struct App<A: PreviewApp + 'static> {
    connection: Connection,
    qh: QueueHandle<Self>,
    graphics: Graphics,

    wl_surface: WlSurface,
    _xdg_surface: XdgSurface,
    xdg_toplevel: XdgToplevel,
    _decoration: Option<ZxdgToplevelDecorationV1>,
    viewport: Option<WpViewport>,
    _fractional_scale: Option<WpFractionalScaleV1>,
    cursor_shapes: Option<WpCursorShapeManagerV1>,
    cursor_device: Option<WpCursorShapeDeviceV1>,
    cursor_shape: Option<Shape>,
    last_pointer_serial: u32,

    pointer: Option<WlPointer>,
    keyboard: Option<WlKeyboard>,
    xkb: XkbKeyboard,
    mods_depressed: u32,

    geometry: Geometry,
    stage_default: (u32, u32),
    gpu_surface: Option<GpuSurface>,
    frame_callback: Option<WlCallback>,
    schedule: Schedule,

    inspector_open: bool,
    inspector_ui: Option<InspectorUi>,

    cursor: (f32, f32),
    pointer_inside: bool,
    pointer_capture: Option<Pane>,
    left_down: bool,
    right_down: bool,
    pending_press: Option<MouseButton>,
    pending_release: Option<MouseButton>,
    scroll_frame: ScrollFrame,
    pending_scroll_steps: (f32, f32),
    pending_scroll_pixels: (f32, f32),
    pending_text: String,

    ready_fd: Option<i32>,
    app: A,
    host: Option<HostState>,
    exit: bool,
}

impl<A: PreviewApp + 'static> App<A> {
    fn host(&self) -> Option<&HostState> {
        self.host.as_ref()
    }

    fn host_mut(&mut self) -> Option<&mut HostState> {
        self.host.as_mut()
    }

    /// Partition the current logical window into stage + optional Inspector drawer.
    ///
    /// Automatically docks the Inspector on the bottom for wide-short components
    /// (Dock, Reel) or when a tiling compositor constrains a portrait window too
    /// narrowly for a side-by-side layout, so neither component nor controls get
    /// squished.
    fn pane_layout(&self, total: (u32, u32)) -> PaneLayout {
        let total_w = total.0.max(1);
        let total_h = total.1.max(1);
        if !self.inspector_open {
            return PaneLayout {
                dock: DrawerDock::None,
                stage: (total_w, total_h),
                drawer: (0, 0, 0, 0),
            };
        }

        let wide_short = prefers_bottom_dock(self.stage_default);
        let comfortable_stage_w = self.stage_default.0.clamp(420, 560);
        let fits_side_by_side =
            total_w >= comfortable_stage_w.saturating_add(INSPECTOR_DRAWER_WIDTH);

        if wide_short || (!fits_side_by_side && total_h >= 540) {
            let preferred_h = if wide_short {
                INSPECTOR_BOTTOM_HEIGHT
            } else {
                (total_h * 38 / 100).clamp(240, 340)
            };
            let drawer_h = preferred_h.min(total_h.saturating_sub(220).max(160));
            let stage_h = total_h.saturating_sub(drawer_h).max(1);
            PaneLayout {
                dock: DrawerDock::Bottom,
                stage: (total_w, stage_h),
                drawer: (0, stage_h, total_w, drawer_h),
            }
        } else {
            let max_drawer = total_w.saturating_sub(STAGE_MIN_WIDTH);
            let drawer_w = if max_drawer >= INSPECTOR_DRAWER_WIDTH {
                INSPECTOR_DRAWER_WIDTH
            } else {
                ((total_w * 44) / 100)
                    .clamp(220, INSPECTOR_DRAWER_WIDTH)
                    .min(total_w.saturating_sub(1))
            };
            let stage_w = total_w.saturating_sub(drawer_w).max(1);
            PaneLayout {
                dock: DrawerDock::Right,
                stage: (stage_w, total_h),
                drawer: (stage_w, 0, drawer_w, total_h),
            }
        }
    }

    fn active_pane(&self, total: (u32, u32)) -> Pane {
        if !self.inspector_open {
            return Pane::Stage;
        }
        if let Some(captured) = self.pointer_capture {
            return captured;
        }
        if !self.pointer_inside {
            return Pane::Stage;
        }
        let layout = self.pane_layout(total);
        match layout.dock {
            DrawerDock::None => Pane::Stage,
            DrawerDock::Right => {
                if self.cursor.0 >= layout.drawer.0 as f32 {
                    Pane::Drawer
                } else {
                    Pane::Stage
                }
            }
            DrawerDock::Bottom => {
                if self.cursor.1 >= layout.drawer.1 as f32 {
                    Pane::Drawer
                } else {
                    Pane::Stage
                }
            }
        }
    }

    fn set_cursor(&mut self, shape: Shape) {
        if self.cursor_shape == Some(shape) {
            return;
        }
        if let Some(device) = &self.cursor_device {
            device.set_shape(self.last_pointer_serial, shape);
            self.cursor_shape = Some(shape);
        }
    }

    fn sync_window_title(&self) {
        let base = self.app.meta().title;
        let title = if self.inspector_open {
            base.to_string()
        } else {
            format!("{base}  [F12 Inspector]")
        };
        self.xdg_toplevel.set_title(title);
    }

    fn ensure_inspector_ui(&mut self, scale: f32) -> bool {
        if self.inspector_ui.is_some() {
            return true;
        }
        // SAFETY: `graphics` outlives `inspector_ui` (torn down explicitly on exit).
        match unsafe { InspectorUi::with_device(self.graphics.raw_device(), scale) } {
            Ok(ui) => {
                self.inspector_ui = Some(ui);
                true
            }
            Err(err) => {
                eprintln!("preview: failed to initialize GPU inspector UI: {err}");
                false
            }
        }
    }

    fn toggle_inspector(&mut self) {
        let current_size = self.geometry.size;
        let scale = self.geometry.scale_120 as f32 / 120.0;
        if self.inspector_open {
            let layout = self.pane_layout(current_size);
            self.inspector_open = false;
            self.pointer_capture = None;
            self.geometry.set_size(layout.stage);
        } else if self.ensure_inspector_ui(scale) {
            self.inspector_open = true;
            if prefers_bottom_dock(self.stage_default) {
                self.geometry.set_size((
                    current_size.0,
                    current_size.1.saturating_add(INSPECTOR_BOTTOM_HEIGHT),
                ));
            } else {
                self.geometry.set_size((
                    current_size.0.saturating_add(INSPECTOR_DRAWER_WIDTH),
                    current_size.1,
                ));
            }
        }
        self.sync_window_title();
        if let Some(host) = self.host_mut() {
            host.dirty = true;
        }
        self.schedule.discrete_input();
    }

    fn reconfigure(&mut self, size: (u32, u32), scale_120: u32) {
        let scale = scale_120 as f32 / 120.0;
        if let Some(viewport) = &self.viewport {
            viewport.set_destination(size.0 as i32, size.1 as i32);
        } else {
            self.wl_surface
                .set_buffer_scale(scale_120.div_ceil(120) as i32);
        }
        if let Some(host) = self.host_mut() {
            host.set_scale(scale);
        }
        if let Some(ui) = &mut self.inspector_ui {
            ui.set_scale(scale);
        }

        let res = match &mut self.gpu_surface {
            Some(surface) => surface.resize(size, scale),
            None => self
                .graphics
                .create_surface(&self.connection, &self.wl_surface, size, scale)
                .map(|surface| {
                    self.gpu_surface = Some(surface);
                }),
        };
        if let Err(err) = res {
            eprintln!("preview: GPU surface configure failed: {err}");
            self.exit = true;
            return;
        }
        self.schedule.discrete_input();
    }

    fn signal_ready(&mut self) {
        let Some(fd) = self.ready_fd.take() else {
            return;
        };
        // SAFETY: caller supplied `--ready-fd` as an open writable file descriptor.
        let mut file = unsafe { File::from_raw_fd(fd) };
        let _ = file.write_all(b"1");
        let _ = file.flush();
    }

    fn export_png_shortcut(&mut self) {
        let out = format!("/tmp/tessera-{}.png", self.app.meta().example);
        match self.app.export_png(Path::new(&out), 2.0) {
            Ok(()) => {
                eprintln!("preview: wrote {out}");
                if let Some(ui) = &mut self.inspector_ui {
                    ui.set_status(format!("Saved {out}"));
                }
            }
            Err(err) => {
                eprintln!("preview: export failed: {err}");
                if let Some(ui) = &mut self.inspector_ui {
                    ui.set_status(format!("Export failed: {err}"));
                }
            }
        }
        self.schedule.discrete_input();
    }

    fn build_inspector_controls(&self) -> Vec<Control> {
        let Some(host) = self.host() else {
            return Vec::new();
        };
        let mut controls = self.app.controls(host);
        controls.push(Control::Section("Appearance"));
        controls.push(Control::Choice {
            id: ID_THEME,
            label: "Theme",
            options: &[("dark", "Dark"), ("light", "Light")],
            selected: if host.dark { "dark" } else { "light" },
        });
        controls.push(Control::Toggle {
            id: ID_HIGH_CONTRAST,
            label: "High Contrast",
            active: host.high_contrast,
        });
        controls.push(Control::Toggle {
            id: ID_REDUCED_MOTION,
            label: "Reduced Motion",
            active: host.reduced_motion,
        });
        controls.push(Control::Action {
            id: ID_EXPORT_PNG,
            label: "Export Dark + Light PNG",
            accent: false,
        });
        controls
    }

    /// Apply one Inspector control event. Returns `(immediate_refresh, vsync_refresh)`.
    fn handle_inspector_event(&mut self, event: ControlEvent) -> (bool, bool) {
        match event {
            ControlEvent::Action(ID_REOPEN) => {
                let mut host = self.host.take();
                if let Some(host_ref) = host.as_mut() {
                    self.app.reopen(host_ref);
                    host_ref.dirty = true;
                }
                self.host = host;
                (true, false)
            }
            ControlEvent::Action(ID_HIDE_DRAWER) => {
                if self.inspector_open {
                    self.toggle_inspector();
                }
                (true, false)
            }
            ControlEvent::Choice(ID_THEME, val) => {
                if let Some(host) = self.host_mut() {
                    host.dark = val != "light";
                    host.sync_design();
                }
                (true, false)
            }
            ControlEvent::Toggle(ID_HIGH_CONTRAST, active) => {
                if let Some(host) = self.host_mut() {
                    host.high_contrast = active;
                    host.sync_design();
                }
                (true, false)
            }
            ControlEvent::Toggle(ID_REDUCED_MOTION, active) => {
                if let Some(host) = self.host_mut() {
                    host.reduced_motion = active;
                    host.sync_design();
                }
                (true, false)
            }
            ControlEvent::Action(ID_EXPORT_PNG) => {
                self.export_png_shortcut();
                (true, false)
            }
            ControlEvent::Stepper(id, val) => {
                let mut host = self.host.take();
                if let Some(host_ref) = host.as_mut() {
                    self.app
                        .apply_control(ControlEvent::Stepper(id, val), host_ref);
                    host_ref.dirty = true;
                }
                self.host = host;
                // Slider scrubbing is continuous: pace to vsync rather than spinning.
                (false, true)
            }
            other => {
                let mut host = self.host.take();
                if let Some(host_ref) = host.as_mut() {
                    self.app.apply_control(other, host_ref);
                    host_ref.dirty = true;
                }
                self.host = host;
                (true, false)
            }
        }
    }

    fn tick(&mut self) {
        if let Some((size, scale_120)) = self.geometry.take_change() {
            self.reconfigure(size, scale_120);
        }
        if self.exit || self.gpu_surface.is_none() {
            return;
        }
        let host_needs = self
            .host()
            .is_some_and(|h| h.dirty || h.shell.anim_pending() || h.shell.damage_pending());
        let due = self.schedule.due(self.frame_callback.is_some())
            || (host_needs && self.frame_callback.is_none());
        if !due {
            return;
        }
        self.render_frame();
    }

    fn render_frame(&mut self) {
        let Some((logical_size, scale)) =
            self.gpu_surface.as_ref().map(|s| (s.logical_size, s.scale))
        else {
            return;
        };

        let now = Instant::now();
        let dt = now
            .saturating_duration_since(self.schedule.last_frame)
            .as_secs_f32()
            .clamp(0.001, 0.05);
        self.schedule.last_frame = now;

        let active = self.active_pane(logical_size);
        let press = self.pending_press.take();
        let release = self.pending_release.take();
        if !self.left_down && !self.right_down {
            self.pointer_capture = None;
        }
        let scroll_steps = self.pending_scroll_steps;
        let scroll_pixels = self.pending_scroll_pixels;
        self.pending_scroll_steps = (0.0, 0.0);
        self.pending_scroll_pixels = (0.0, 0.0);

        let layout_before = self.pane_layout(logical_size);

        // 1. Step Inspector drawer ONCE with real input (zero double-build lag!).
        let mut extra_immediate = false;
        let mut extra_vsync = false;
        let mut drawer_cursor = CursorHint::Default;
        if layout_before.dock != DrawerDock::None
            && layout_before.drawer.2 > 0
            && layout_before.drawer.3 > 0
            && self.ensure_inspector_ui(scale)
        {
            let (dx, dy, dw, dh) = layout_before.drawer;
            let drawer_input = build_pane_input(
                (dw as f32, dh as f32),
                dt,
                if active == Pane::Drawer && self.pointer_inside {
                    (self.cursor.0 - dx as f32, self.cursor.1 - dy as f32)
                } else {
                    (-10_000.0, -10_000.0)
                },
                active == Pane::Drawer && self.left_down,
                active == Pane::Drawer && self.right_down,
                if active == Pane::Drawer { press } else { None },
                if active == Pane::Drawer {
                    release
                } else {
                    None
                },
                if active == Pane::Drawer {
                    scroll_steps
                } else {
                    (0.0, 0.0)
                },
                if active == Pane::Drawer {
                    scroll_pixels
                } else {
                    (0.0, 0.0)
                },
            );
            let controls = self.build_inspector_controls();
            let (design, reduced_motion, visible) = self.host().map_or_else(
                || (tessera_design::Design::dark(), false, false),
                |h| (h.design(), h.reduced_motion, h.shell.requires_composition()),
            );
            let seam = layout_before.seam();
            let triggered = if let Some(ui) = self.inspector_ui.as_mut() {
                ui.set_scale(scale);
                ui.set_reduced_motion(reduced_motion);
                let ev = match ui.prepare(&drawer_input, &design, visible, seam, &controls) {
                    Ok(ev) => ev,
                    Err(err) => {
                        eprintln!("inspector: {err}");
                        None
                    }
                };
                drawer_cursor = ui.cursor_hint();
                ev
            } else {
                None
            };
            if let Some(event) = triggered {
                let (imm, vsync) = self.handle_inspector_event(event);
                extra_immediate |= imm;
                extra_vsync |= vsync;
            }
        }

        // If the user clicked "Hide", reconfigure immediately before drawing.
        if let Some((new_size, new_scale_120)) = self.geometry.take_change() {
            self.reconfigure(new_size, new_scale_120);
        }
        let Some((logical_size, scale)) =
            self.gpu_surface.as_ref().map(|s| (s.logical_size, s.scale))
        else {
            return;
        };
        let layout = self.pane_layout(logical_size);
        let (total_pw, total_ph) = physical_size(logical_size, scale);
        let (stage_pw, stage_ph, drawer_px, drawer_py, drawer_pw, drawer_ph) = match layout.dock {
            DrawerDock::None => (total_pw, total_ph, 0, 0, 0, 0),
            DrawerDock::Right => {
                let spw = ((layout.stage.0 as f32 * scale).round().max(1.0) as u32).min(total_pw);
                (
                    spw,
                    total_ph,
                    spw,
                    0,
                    total_pw.saturating_sub(spw),
                    total_ph,
                )
            }
            DrawerDock::Bottom => {
                let sph = ((layout.stage.1 as f32 * scale).round().max(1.0) as u32).min(total_ph);
                (
                    total_pw,
                    sph,
                    0,
                    sph,
                    total_pw,
                    total_ph.saturating_sub(sph),
                )
            }
        };

        // 2. Step the pure production Shell stage.
        let mut stage_input = build_pane_input(
            (layout.stage.0 as f32, layout.stage.1 as f32),
            dt,
            if active == Pane::Stage && self.pointer_inside {
                self.cursor
            } else {
                (-10_000.0, -10_000.0)
            },
            active == Pane::Stage && self.left_down,
            active == Pane::Stage && self.right_down,
            if active == Pane::Stage { press } else { None },
            if active == Pane::Stage { release } else { None },
            if active == Pane::Stage {
                scroll_steps
            } else {
                (0.0, 0.0)
            },
            if active == Pane::Stage {
                scroll_pixels
            } else {
                (0.0, 0.0)
            },
        );
        if !self.pending_text.is_empty() {
            stage_input.set_text(&self.pending_text);
            self.pending_text.clear();
        }
        let stage_had_click = active == Pane::Stage && (press.is_some() || release.is_some());

        let (was_visible, is_visible, stage_clear, drawer_clear, shell_anim) = {
            let mut host = self.host.take();
            let result = if let Some(h) = host.as_mut() {
                let was_visible = h.shell.requires_composition();
                // Clicking an empty retracted stage immediately reopens the component.
                if !was_visible
                    && !h.shell.anim_pending()
                    && stage_input.mouse_pressed(MouseButton::Left)
                {
                    self.app.reopen(h);
                    h.dirty = true;
                    stage_input.set_mouse_pressed(MouseButton::Left, false);
                }
                self.app.before_frame(h, &stage_input);
                h.shell.prepare_frame(&stage_input);
                h.drain_common_actions();
                self.app.drain_actions(h);
                h.dirty = false;

                let is_visible = h.shell.requires_composition();
                let stage_clear = argb_u32(h.backdrop_rgba());
                let rail = SettingsColors::for_design(&h.design()).rail.components();
                let drawer_clear = argb_u32([rail.0, rail.1, rail.2, 255]);
                let anim = h.shell.anim_pending() || h.shell.damage_pending();
                (was_visible, is_visible, stage_clear, drawer_clear, anim)
            } else {
                (false, false, 0xFF14_1821, 0xFF1C_1E24, false)
            };
            self.host = host;
            result
        };

        if self.inspector_open && (was_visible != is_visible || stage_had_click) {
            extra_immediate = true;
        }

        // Update native cursor shape for the active pane.
        let cursor_shape = if active == Pane::Drawer && self.inspector_open {
            cursor_shape_for(drawer_cursor)
        } else {
            Shape::Default
        };
        self.set_cursor(cursor_shape);

        // 3. Submit BOTH stage and attached drawer in ONE Vulkan GPU canvas pass!
        if self.frame_callback.is_none() {
            self.frame_callback = Some(self.wl_surface.frame(&self.qh, ()));
        }

        let present_res: Result<(), String> = (|| {
            let Some(gpu) = self.gpu_surface.as_mut() else {
                return Ok(());
            };
            let mut frame = gpu
                .surface
                .begin_frame()
                .map_err(|e| format!("begin_frame: {e}"))?;
            let pass = gpu
                .canvas
                .begin_session(
                    &mut frame,
                    optics_gfx::CanvasPassOptions {
                        clear: Some(stage_clear),
                        ..Default::default()
                    },
                )
                .map_err(|e| format!("begin_session: {e}"))?;

            // Stage pane clipped strictly to [0..stage_pw, 0..stage_ph].
            pass.save();
            pass.clip_rect(0.0, 0.0, stage_pw as f32, stage_ph as f32);
            if let Some(host) = self.host.as_mut() {
                // SAFETY: `pass` is an active GPU canvas pass on `graphics.device`.
                unsafe { host.shell.submit(pass.as_raw().cast()) }
                    .map_err(|e| format!("shell submit: {e}"))?;
            }
            pass.restore();

            // Attached Inspector drawer clipped to its exact dock rect.
            if layout.dock != DrawerDock::None && drawer_pw > 0 && drawer_ph > 0 {
                pass.save();
                pass.clip_rect(
                    drawer_px as f32,
                    drawer_py as f32,
                    drawer_pw as f32,
                    drawer_ph as f32,
                );
                pass.fill_rect(
                    drawer_px as f32,
                    drawer_py as f32,
                    drawer_pw as f32,
                    drawer_ph as f32,
                    drawer_clear,
                );
                if let Some(ui) = self.inspector_ui.as_ref() {
                    // SAFETY: `pass` is an active GPU canvas pass on `graphics.device`.
                    unsafe {
                        ui.submit_at(pass.as_raw().cast(), (drawer_px as f32, drawer_py as f32))
                    }?;
                }
                pass.restore();
            }

            pass.end().map_err(|e| format!("pass end: {e}"))?;
            frame
                .submit()
                .map_err(|e| format!("frame submit: {e}"))?
                .present()
                .map_err(|e| format!("frame present: {e}"))?;
            Ok(())
        })();

        if let Err(err) = present_res {
            eprintln!("preview: GPU frame failed: {err}");
        }

        let insp_anim = self.inspector_open
            && self
                .inspector_ui
                .as_ref()
                .is_some_and(InspectorUi::anim_pending);
        self.schedule
            .finish(shell_anim || insp_anim || extra_vsync, extra_immediate);
        self.signal_ready();
    }

    fn timeout(&self) -> Option<Duration> {
        if self.schedule.immediate {
            return Some(Duration::ZERO);
        }
        if self.frame_callback.is_some() {
            return None;
        }
        if self.schedule.continuous || self.schedule.animating {
            return Some(Duration::ZERO);
        }
        let host = self.host.as_ref()?;
        if host.dirty {
            return Some(Duration::ZERO);
        }
        host.shell.next_animation_deadline()
    }
}

#[allow(clippy::too_many_arguments)]
fn build_pane_input(
    size: (f32, f32),
    dt: f32,
    cursor: (f32, f32),
    left_down: bool,
    right_down: bool,
    press: Option<MouseButton>,
    release: Option<MouseButton>,
    scroll_steps: (f32, f32),
    scroll_pixels: (f32, f32),
) -> Input {
    let mut input = Input::new(size, dt);
    input.set_cursor(cursor.0, cursor.1);
    input.set_mouse_down(MouseButton::Left, left_down);
    input.set_mouse_down(MouseButton::Right, right_down);
    if let Some(btn) = press {
        input.set_mouse_pressed(btn, true);
    }
    if let Some(btn) = release {
        input.set_mouse_released(btn, true);
    }
    if scroll_steps != (0.0, 0.0) {
        input.set_scroll(scroll_steps.0, scroll_steps.1);
    }
    if scroll_pixels != (0.0, 0.0) {
        input.set_scroll_pixels(scroll_pixels.0, scroll_pixels.1);
    }
    input
}

fn cursor_shape_for(hint: CursorHint) -> Shape {
    match hint {
        CursorHint::Default | CursorHint::Pointer => Shape::Default,
        CursorHint::Text => Shape::Text,
        CursorHint::ResizeNs => Shape::NsResize,
        CursorHint::ResizeEw => Shape::EwResize,
        CursorHint::Grab => Shape::Grab,
        CursorHint::Grabbing => Shape::Grabbing,
    }
}

/// Open a hardware-accelerated Vulkan GPU Wayland preview window (with optional
/// attached right-hand Inspector drawer) and run the interactive event loop.
pub fn run<A: PreviewApp + 'static>(mut app_impl: A, cfg: RunConfig) -> Result<(), String> {
    let connection = Connection::connect_to_env().map_err(|e| {
        format!("failed to connect to Wayland display (is WAYLAND_DISPLAY set?): {e}")
    })?;
    let (globals, mut event_queue) = registry_queue_init::<App<A>>(&connection)
        .map_err(|e| format!("wayland registry init: {e}"))?;
    let qh = event_queue.handle();

    let graphics = Graphics::new(&connection)?;

    // Build GPU-backed Shell host and mount the component before mapping the surface.
    // SAFETY: `graphics` outlives `host` (torn down explicitly after the event loop).
    let mut host = unsafe { HostState::with_device(graphics.raw_device(), cfg.dark, 1.0) }?;
    host.high_contrast = cfg.high_contrast;
    host.reduced_motion = cfg.reduced_motion;
    host.sync_design();
    app_impl.mount(&mut host);

    let compositor: WlCompositor = globals
        .bind(&qh, 1..=6, ())
        .map_err(|e| format!("wl_compositor: {e}"))?;
    let wm_base: XdgWmBase = globals
        .bind(&qh, 1..=6, ())
        .map_err(|e| format!("xdg_wm_base: {e}"))?;
    let _seat: Option<WlSeat> = globals.bind(&qh, 1..=9, ()).ok();
    let deco_mgr: Option<ZxdgDecorationManagerV1> = globals.bind(&qh, 1..=1, ()).ok();
    let viewporter: Option<WpViewporter> = globals.bind(&qh, 1..=1, ()).ok();
    let frac_mgr: Option<WpFractionalScaleManagerV1> = globals.bind(&qh, 1..=1, ()).ok();
    let cursor_shapes: Option<WpCursorShapeManagerV1> = globals.bind(&qh, 1..=1, ()).ok();

    let meta = app_impl.meta();
    let wl_surface = compositor.create_surface(&qh, ());
    let xdg_surface = wm_base.get_xdg_surface(&wl_surface, &qh, ());
    let xdg_toplevel = xdg_surface.get_toplevel(&qh, ());
    xdg_toplevel.set_app_id(meta.app_id.to_string());
    xdg_toplevel.set_min_size(STAGE_MIN_WIDTH as i32, WINDOW_MIN_HEIGHT as i32);

    let decoration = deco_mgr.map(|mgr| {
        let d = mgr.get_toplevel_decoration(&xdg_toplevel, &qh, ());
        d.set_mode(Mode::ServerSide);
        d
    });
    let viewport = viewporter.map(|vp| vp.get_viewport(&wl_surface, &qh, ()));
    let fractional_scale = frac_mgr.map(|fm| fm.get_fractional_scale(&wl_surface, &qh, ()));

    wl_surface.commit();

    let initial_size = if cfg.open_inspector {
        if prefers_bottom_dock(cfg.stage_size) {
            (
                cfg.stage_size.0,
                cfg.stage_size.1.saturating_add(INSPECTOR_BOTTOM_HEIGHT),
            )
        } else {
            (
                cfg.stage_size.0.saturating_add(INSPECTOR_DRAWER_WIDTH),
                cfg.stage_size.1.max(540),
            )
        }
    } else {
        cfg.stage_size
    };
    let inspector_ui = if cfg.open_inspector {
        // SAFETY: `graphics` outlives `inspector_ui` (torn down explicitly on exit).
        unsafe { InspectorUi::with_device(graphics.raw_device(), 1.0) }.ok()
    } else {
        None
    };
    let inspector_open = cfg.open_inspector && inspector_ui.is_some();

    let mut app = App {
        connection: connection.clone(),
        qh,
        graphics,
        wl_surface,
        _xdg_surface: xdg_surface,
        xdg_toplevel,
        _decoration: decoration,
        viewport,
        _fractional_scale: fractional_scale,
        cursor_shapes,
        cursor_device: None,
        cursor_shape: None,
        last_pointer_serial: 0,
        pointer: None,
        keyboard: None,
        xkb: XkbKeyboard::new(),
        mods_depressed: 0,
        geometry: Geometry::new(initial_size),
        stage_default: cfg.stage_size,
        gpu_surface: None,
        frame_callback: None,
        schedule: Schedule::new(),
        inspector_open,
        inspector_ui,
        cursor: (-10_000.0, -10_000.0),
        pointer_inside: false,
        pointer_capture: None,
        left_down: false,
        right_down: false,
        pending_press: None,
        pending_release: None,
        scroll_frame: ScrollFrame::default(),
        pending_scroll_steps: (0.0, 0.0),
        pending_scroll_pixels: (0.0, 0.0),
        pending_text: String::new(),
        ready_fd: cfg.ready_fd,
        app: app_impl,
        host: Some(host),
        exit: false,
    };
    app.sync_window_title();

    let loop_result = run_event_loop(
        &connection,
        &mut event_queue,
        &mut app,
        None,
        |state| state.tick(),
        |state| state.exit,
        |state| state.timeout(),
    )
    .map_err(|e| format!("wayland event loop: {e}"));

    // Deterministic Vulkan teardown order: wait idle, drop all UI/Shell contexts
    // and swapchain surface BEFORE `graphics` (`optics_gfx::Device`) drops.
    let _ = app.graphics.device.wait_idle();
    drop(app.host.take());
    drop(app.inspector_ui.take());
    if let Some(surface) = app.gpu_surface.take() {
        app.graphics.destroy_surface(surface);
    }

    loop_result
}

fn single_printable(text: &str) -> Option<char> {
    let mut chars = text.chars();
    let ch = chars.next()?;
    if chars.next().is_none() && !ch.is_control() {
        Some(ch)
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Wayland protocol dispatchers
// ---------------------------------------------------------------------------

impl<A: PreviewApp + 'static> Dispatch<WlRegistry, GlobalListContents> for App<A> {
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

macro_rules! noop_dispatch {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl<A: PreviewApp + 'static> Dispatch<$ty, ()> for App<A> {
                fn event(
                    _: &mut Self,
                    _: &$ty,
                    _: <$ty as Proxy>::Event,
                    _: &(),
                    _: &Connection,
                    _: &QueueHandle<Self>,
                ) {
                }
            }
        )+
    };
}

noop_dispatch!(
    WlCompositor,
    ZxdgDecorationManagerV1,
    ZxdgToplevelDecorationV1,
    WpCursorShapeManagerV1,
    WpCursorShapeDeviceV1,
    WpViewporter,
    WpViewport,
    WpFractionalScaleManagerV1,
);

impl<A: PreviewApp + 'static> Dispatch<WlSurface, ()> for App<A> {
    fn event(
        app: &mut Self,
        _: &WlSurface,
        event: wl_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_surface::Event::PreferredBufferScale { factor } = event
            && app.viewport.is_none()
        {
            app.geometry.scale_120 = (factor.max(1) as u32).saturating_mul(120);
        }
    }
}

impl<A: PreviewApp + 'static> Dispatch<WpFractionalScaleV1, ()> for App<A> {
    fn event(
        app: &mut Self,
        _: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            app.geometry.scale_120 = scale.max(1);
        }
    }
}

impl<A: PreviewApp + 'static> Dispatch<WlCallback, ()> for App<A> {
    fn event(
        app: &mut Self,
        callback: &WlCallback,
        _: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if app.frame_callback.as_ref() == Some(callback) {
            app.frame_callback = None;
        }
    }
}

impl<A: PreviewApp + 'static> Dispatch<XdgWmBase, ()> for App<A> {
    fn event(
        _: &mut Self,
        wm: &XdgWmBase,
        event: xdg_wm_base::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            wm.pong(serial);
        }
    }
}

impl<A: PreviewApp + 'static> Dispatch<XdgSurface, ()> for App<A> {
    fn event(
        app: &mut Self,
        xdg_surface: &XdgSurface,
        event: xdg_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            xdg_surface.ack_configure(serial);
            app.geometry.acknowledge();
            app.schedule.discrete_input();
        }
    }
}

impl<A: PreviewApp + 'static> Dispatch<XdgToplevel, ()> for App<A> {
    fn event(
        app: &mut Self,
        _: &XdgToplevel,
        event: xdg_toplevel::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            xdg_toplevel::Event::Configure { width, height, .. } => {
                app.geometry.propose(width, height);
            }
            xdg_toplevel::Event::Close => {
                app.exit = true;
            }
            _ => {}
        }
    }
}

impl<A: PreviewApp + 'static> Dispatch<WlSeat, ()> for App<A> {
    fn event(
        app: &mut Self,
        seat: &WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(caps),
        } = event
        {
            if caps.contains(wl_seat::Capability::Pointer) && app.pointer.is_none() {
                let pointer = seat.get_pointer(qh, ());
                app.cursor_device = app
                    .cursor_shapes
                    .as_ref()
                    .map(|mgr| mgr.get_pointer(&pointer, qh, ()));
                app.pointer = Some(pointer);
            }
            if caps.contains(wl_seat::Capability::Keyboard) && app.keyboard.is_none() {
                app.keyboard = Some(seat.get_keyboard(qh, ()));
            }
        }
    }
}

impl<A: PreviewApp + 'static> Dispatch<WlPointer, ()> for App<A> {
    fn event(
        app: &mut Self,
        _: &WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_pointer::Event::Enter {
                serial,
                surface_x,
                surface_y,
                ..
            } => {
                app.pointer_inside = true;
                app.last_pointer_serial = serial;
                app.cursor_shape = None;
                app.cursor = (surface_x as f32, surface_y as f32);
                app.schedule.discrete_input();
            }
            wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => {
                if app.pointer_inside {
                    app.cursor = (surface_x as f32, surface_y as f32);
                    app.schedule.continuous_input();
                }
            }
            wl_pointer::Event::Leave { .. } => {
                app.pointer_inside = false;
                app.pointer_capture = None;
                app.scroll_frame = ScrollFrame::default();
                app.cursor = (-10_000.0, -10_000.0);
                app.left_down = false;
                app.right_down = false;
                app.schedule.discrete_input();
            }
            wl_pointer::Event::Button {
                serial,
                button,
                state: WEnum::Value(state),
                ..
            } => {
                if !app.pointer_inside {
                    return;
                }
                app.last_pointer_serial = serial;
                let mb = match button {
                    BTN_LEFT => Some(MouseButton::Left),
                    BTN_RIGHT => Some(MouseButton::Right),
                    BTN_MIDDLE => Some(MouseButton::Middle),
                    _ => None,
                };
                if let Some(mb) = mb {
                    match state {
                        wl_pointer::ButtonState::Pressed => {
                            if !app.left_down && !app.right_down {
                                let total = app
                                    .gpu_surface
                                    .as_ref()
                                    .map_or(app.geometry.size, |s| s.logical_size);
                                app.pointer_capture = Some(app.active_pane(total));
                            }
                            if mb == MouseButton::Left {
                                app.left_down = true;
                            } else if mb == MouseButton::Right {
                                app.right_down = true;
                            }
                            app.pending_press = Some(mb);
                        }
                        wl_pointer::ButtonState::Released => {
                            if mb == MouseButton::Left {
                                app.left_down = false;
                            } else if mb == MouseButton::Right {
                                app.right_down = false;
                            }
                            app.pending_release = Some(mb);
                        }
                        _ => {}
                    }
                    app.schedule.discrete_input();
                }
            }
            other => {
                if app.pointer_inside
                    && let Some(delta) = app.scroll_frame.handle(other)
                {
                    match delta {
                        Scroll::Steps(dx, dy) => {
                            app.pending_scroll_steps.0 += dx;
                            app.pending_scroll_steps.1 += dy;
                        }
                        Scroll::Pixels(dx, dy) => {
                            app.pending_scroll_pixels.0 += dx;
                            app.pending_scroll_pixels.1 += dy;
                        }
                    }
                    app.schedule.continuous_input();
                }
            }
        }
    }
}

impl<A: PreviewApp + 'static> Dispatch<WlKeyboard, ()> for App<A> {
    fn event(
        app: &mut Self,
        _: &WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Keymap {
                format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1),
                fd,
                size,
            } => {
                app.xkb.load_keymap(fd.as_fd(), size);
            }
            wl_keyboard::Event::Modifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
                ..
            } => {
                app.mods_depressed = mods_depressed;
                app.xkb
                    .update_modifiers(mods_depressed, mods_latched, mods_locked, group);
            }
            wl_keyboard::Event::Key {
                key,
                state: WEnum::Value(wl_keyboard::KeyState::Pressed),
                time,
                ..
            } => {
                let ev = app.xkb.key_event(key, time);
                let raw = ev.keysym.raw();
                let mods = Mods(app.mods_depressed);

                if raw == Keysym::F12.raw() {
                    app.toggle_inspector();
                    return;
                }

                // Universal Ctrl+ shortcuts never steal plain text input.
                if mods.has(Mods::CTRL) {
                    if raw == Keysym::q.raw() || raw == Keysym::Q.raw() {
                        app.exit = true;
                        return;
                    }
                    if raw == Keysym::t.raw() || raw == Keysym::T.raw() {
                        if let Some(host) = app.host_mut() {
                            host.dark = !host.dark;
                            host.sync_design();
                        }
                        app.schedule.discrete_input();
                        return;
                    }
                    if raw == Keysym::h.raw() || raw == Keysym::H.raw() {
                        if let Some(host) = app.host_mut() {
                            host.high_contrast = !host.high_contrast;
                            host.sync_design();
                        }
                        app.schedule.discrete_input();
                        return;
                    }
                    if raw == Keysym::m.raw() || raw == Keysym::M.raw() {
                        if let Some(host) = app.host_mut() {
                            host.reduced_motion = !host.reduced_motion;
                            host.sync_design();
                        }
                        app.schedule.discrete_input();
                        return;
                    }
                    if raw == Keysym::p.raw() || raw == Keysym::P.raw() {
                        app.export_png_shortcut();
                        return;
                    }
                }

                let mut host = app.host.take();
                let handled = if let Some(h) = host.as_mut() {
                    app.app.handle_key(&ev, mods, h)
                } else {
                    false
                };
                app.host = host;
                if handled {
                    app.schedule.discrete_input();
                    return;
                }

                if app.host().is_some_and(|h| h.shell.captures_keyboard()) {
                    let mut host = app.host.take();
                    if let Some(h) = host.as_mut() {
                        h.shell.key_char(KeyChar {
                            keysym: raw,
                            ch: ev.utf8.as_deref().and_then(single_printable),
                            mods,
                        });
                        if let Some(utf8) = ev.utf8
                            && !mods.has(Mods::CTRL)
                            && !mods.has(Mods::ALT)
                            && !mods.has(Mods::SUPER)
                        {
                            app.pending_text.push_str(&utf8);
                        }
                        h.drain_common_actions();
                        app.app.drain_actions(h);
                    }
                    app.host = host;
                    app.schedule.discrete_input();
                    return;
                }

                // When retracted, Space immediately reopens the component.
                if raw == Keysym::space.raw()
                    && app.host().is_some_and(|h| !h.shell.requires_composition())
                {
                    let mut host = app.host.take();
                    if let Some(h) = host.as_mut() {
                        app.app.reopen(h);
                        h.dirty = true;
                    }
                    app.host = host;
                    app.schedule.discrete_input();
                    return;
                }

                if raw == Keysym::Escape.raw() {
                    app.exit = true;
                }
            }
            _ => {}
        }
    }
}
