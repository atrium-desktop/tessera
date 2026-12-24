//! The shell's own Vulkan device and the panel's swapchain.
//!
//! The panel surface is created when a component draws and destroyed when
//! none does, so an idle shell holds no swapchain and the compositor sees an
//! unmapped surface (ADR-0297).

use std::ffi::CStr;
use std::os::raw::c_void;

use ash::vk::{self, Handle};
use wayland_client::{Connection, Proxy, protocol::wl_surface::WlSurface};

const INSTANCE_EXTENSIONS: [&CStr; 2] = [c"VK_KHR_surface", c"VK_KHR_wayland_surface"];
const DEVICE_EXTENSIONS: [&CStr; 1] = [c"VK_KHR_swapchain"];

#[derive(Debug)]
pub enum RenderError {
    Vulkan,
    Gfx(optics_gfx::Error),
    Shell(Box<tessera_shell::ShellError>),
}

impl std::fmt::Display for RenderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Vulkan => f.write_str("Vulkan is unavailable"),
            Self::Gfx(error) => write!(f, "{error}"),
            Self::Shell(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for RenderError {}

impl From<optics_gfx::Error> for RenderError {
    fn from(error: optics_gfx::Error) -> Self {
        Self::Gfx(error)
    }
}

impl From<tessera_shell::ShellError> for RenderError {
    fn from(error: tessera_shell::ShellError) -> Self {
        Self::Shell(Box::new(error))
    }
}

/// The device every shell surface renders with. It outlives the chrome host
/// built on it.
pub struct Graphics {
    device: optics_gfx::Device,
    ash: AshBridge,
}

impl Graphics {
    pub fn new(connection: &Connection) -> Result<Self, RenderError> {
        let device = optics_gfx::Device::new_with_options(optics_gfx::DeviceOptions {
            headless: true,
            instance_extensions: &INSTANCE_EXTENSIONS,
            device_extensions: &DEVICE_EXTENSIONS,
            frames_in_flight: 2,
            optional_features: optics_gfx::DeviceFeatures::HIGH_PRIORITY_QUEUE,
            ..optics_gfx::DeviceOptions::default()
        })?;
        log::info!(
            "shell: Vulkan graphics queue global priority = {}",
            device.queue_global_priority()
        );
        let ash = AshBridge::new(connection, &device)?;
        Ok(Self { device, ash })
    }

    /// The device chrome components create their own resources on.
    pub fn device(&self) -> &optics_gfx::Device {
        &self.device
    }

    /// The raw device handle for [`tessera_shell::Shell::new`].
    pub fn raw_device(&self) -> *mut c_void {
        self.device.as_raw() as *mut c_void
    }

    pub fn create_surface(
        &self,
        connection: &Connection,
        wl_surface: &WlSurface,
        physical: (u32, u32),
    ) -> Result<PanelSurface, RenderError> {
        let vk_surface = self.ash.create_surface(connection, wl_surface)?;
        // SAFETY: `vk_surface` was created on this device's instance and lives
        // until `destroy_surface`, which drops the gfx surface first.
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
            Err(error) => {
                self.ash.destroy_surface(vk_surface);
                return Err(error.into());
            }
        };
        let canvas = match optics_gfx::Canvas::new(&surface) {
            Ok(canvas) => canvas,
            Err(error) => {
                drop(surface);
                self.ash.destroy_surface(vk_surface);
                return Err(error.into());
            }
        };
        Ok(PanelSurface {
            surface,
            canvas,
            vk_surface,
            presented_geometry: None,
        })
    }

    pub fn destroy_surface(&self, surface: PanelSurface) {
        if let Err(error) = self.device.wait_idle() {
            log::error!("GPU wait failed during surface teardown: {error}");
        }
        let vk_surface = surface.vk_surface;
        drop(surface);
        self.ash.destroy_surface(vk_surface);
    }
}

/// The panel's swapchain while the shell has something to draw.
pub struct PanelSurface {
    surface: optics_gfx::Surface,
    canvas: optics_gfx::Canvas,
    vk_surface: vk::SurfaceKHR,
    presented_geometry: Option<PanelGeometry>,
}

#[derive(Clone, Copy, PartialEq)]
pub struct PanelGeometry {
    pub output: tessera_primitives::Rect,
    pub buffer: tessera_primitives::Rect,
    pub paint: Option<tessera_primitives::Rect>,
    pub scale: f32,
}

impl PanelGeometry {
    pub fn new(
        logical: (u32, u32),
        scale: f32,
        paint: Option<tessera_primitives::Rect>,
        crop: bool,
    ) -> Self {
        use tessera_primitives::Rect;
        let output = Rect::new(0, 0, logical.0 as i32, logical.1 as i32);
        let buffer = paint
            .filter(|_| crop)
            .and_then(|r| r.intersect(output))
            .map_or(output, |r| {
                // Integral physical origins at every Wayland fractional scale (n/120).
                // Reuse the same swapchain as animations move inside these tiles.
                const TILE: i32 = 120;
                let x = r.origin.x / TILE * TILE;
                let y = r.origin.y / TILE * TILE;
                let round_up = |v: i32| v.saturating_add(TILE - 1) / TILE * TILE;
                Rect::new(
                    x,
                    y,
                    round_up(r.origin.x + r.size.w).min(output.size.w) - x,
                    round_up(r.origin.y + r.size.h).min(output.size.h) - y,
                )
            });
        Self {
            output,
            buffer,
            paint,
            scale,
        }
    }

    fn damage(self, rects: Option<Vec<tessera_primitives::Rect>>) -> optics_gfx::Damage {
        let translated = rects.map(|rects| {
            rects
                .into_iter()
                .filter_map(|r| {
                    let mut r = r.intersect(self.buffer)?;
                    r.origin.x -= self.buffer.origin.x;
                    r.origin.y -= self.buffer.origin.y;
                    Some(r)
                })
                .collect()
        });
        panel_damage(translated, self.scale)
    }
}

impl PanelSurface {
    pub fn resize(&mut self, physical: (u32, u32)) -> Result<(), RenderError> {
        if self.surface.size() != physical {
            self.surface.resize(physical.0, physical.1)?;
            self.presented_geometry = None;
        }
        Ok(())
    }

    /// Draw the chrome scene `shell` built this frame onto a transparent
    /// frame and present it.
    pub fn render(
        &mut self,
        shell: &mut tessera_shell::Shell,
        geometry: PanelGeometry,
        damage: Option<Vec<tessera_primitives::Rect>>,
        stage_role_state: impl FnOnce(bool),
    ) -> Result<bool, RenderError> {
        let geometry_changed = self.presented_geometry != Some(geometry);
        if geometry_changed {
            log::trace!(target: "tessera::shell_frame",
                "kind=state stage=panel_geometry output={:?} buffer={:?} physical={:?} scale={} paint_bounds={:?}",
                geometry.output, geometry.buffer, self.surface.size(), geometry.scale, geometry.paint);
        }
        let damage = if geometry_changed {
            geometry.damage(geometry.paint.map(|rect| vec![rect]))
        } else {
            geometry.damage(damage)
        };
        if damage == optics_gfx::Damage::None {
            shell.activate_scene()?;
            stage_role_state(false);
            return Ok(false);
        }
        let mut frame = self.surface.begin_frame_with_damage(&damage)?;
        let repaint = match frame.repaint_scope()? {
            optics_gfx::Damage::None => None,
            optics_gfx::Damage::Area(rects) => Some(rects),
            // A fresh slot has undefined pixels. The compositor clips to the
            // same committed footprint. An expansion dirties the new bounds.
            optics_gfx::Damage::Full => {
                Some(match geometry.damage(geometry.paint.map(|r| vec![r])) {
                    optics_gfx::Damage::Area(areas) => areas,
                    _ => Vec::new(),
                })
            }
        };
        if let Some(damage) = repaint {
            let session = self.canvas.begin_session(
                &mut frame,
                optics_gfx::CanvasPassOptions {
                    clear: Some(optics_gfx::rgba(0, 0, 0, 0)),
                    damage,
                },
            )?;
            // SAFETY: the canvas session is open until `end` and owns its target.
            unsafe {
                shell.submit_at(
                    session.as_raw() as *mut c_void,
                    (
                        geometry.buffer.origin.x as f32 * geometry.scale,
                        geometry.buffer.origin.y as f32 * geometry.scale,
                    ),
                )
            }?;
            crate::pace::measure("panel_canvas_end", || session.end())?;
        } else {
            shell.activate_scene()?;
        }
        let submitted = crate::pace::measure("panel_submit", || frame.submit())?;
        stage_role_state(geometry_changed);
        crate::pace::measure("panel_present", || submitted.present())?;
        self.presented_geometry = Some(geometry);
        Ok(true)
    }
}

fn panel_damage(logical: Option<Vec<tessera_primitives::Rect>>, scale: f32) -> optics_gfx::Damage {
    let Some(logical) = logical else {
        return optics_gfx::Damage::Full;
    };
    if logical.is_empty() {
        return optics_gfx::Damage::None;
    }
    optics_gfx::Damage::Area(
        logical
            .into_iter()
            .map(|rect| {
                let x0 = (rect.origin.x as f32 * scale).floor();
                let y0 = (rect.origin.y as f32 * scale).floor();
                let x1 = (rect.origin.x.saturating_add(rect.size.w) as f32 * scale).ceil();
                let y1 = (rect.origin.y.saturating_add(rect.size.h) as f32 * scale).ceil();
                optics_gfx::CanvasRenderArea {
                    x: x0,
                    y: y0,
                    width: x1 - x0,
                    height: y1 - y0,
                }
            })
            .collect(),
    )
}

struct AshBridge {
    _entry: ash::Entry,
    _instance: ash::Instance,
    wayland: ash::khr::wayland_surface::Instance,
    surface: ash::khr::surface::Instance,
}

impl AshBridge {
    fn new(connection: &Connection, device: &optics_gfx::Device) -> Result<Self, RenderError> {
        // SAFETY: loading the system Vulkan loader has no preconditions.
        let entry = unsafe { ash::Entry::load() }.map_err(|_| RenderError::Vulkan)?;
        // SAFETY: gfx created this instance and keeps it alive with the device.
        let instance = unsafe {
            ash::Instance::load(
                entry.static_fn(),
                vk::Instance::from_raw(device.vk_instance() as usize as u64),
            )
        };
        let wayland = ash::khr::wayland_surface::Instance::new(&entry, &instance);
        let surface = ash::khr::surface::Instance::new(&entry, &instance);
        if connection.backend().display_ptr().is_null() {
            return Err(RenderError::Vulkan);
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
    ) -> Result<vk::SurfaceKHR, RenderError> {
        let display = connection.backend().display_ptr();
        let proxy = surface.id().as_ptr();
        if display.is_null() || proxy.is_null() {
            return Err(RenderError::Vulkan);
        }
        let info = vk::WaylandSurfaceCreateInfoKHR::default()
            .display(display.cast())
            .surface(proxy.cast());
        // SAFETY: display and surface are live proxies of this connection.
        unsafe { self.wayland.create_wayland_surface(&info, None) }.map_err(|_| RenderError::Vulkan)
    }

    fn destroy_surface(&self, surface: vk::SurfaceKHR) {
        // SAFETY: callers destroy the gfx surface built on it first.
        unsafe { self.surface.destroy_surface(surface, None) };
    }
}

/// Buffer extent for a logical size at a (possibly fractional) scale.
pub fn physical_size(logical: (u32, u32), scale: f32) -> (u32, u32) {
    let scale = scale.max(0.01);
    (
        (logical.0.max(1) as f32 * scale).round().max(1.0) as u32,
        (logical.1.max(1) as f32 * scale).round().max(1.0) as u32,
    )
}

#[cfg(test)]
mod tests {
    use super::{panel_damage, physical_size};

    #[test]
    fn panel_damage_rounds_both_edges_at_fractional_scale() {
        let rect = tessera_primitives::Rect::new(1, 3, 2, 3);
        let optics_gfx::Damage::Area(areas) = panel_damage(Some(vec![rect]), 1.25) else {
            panic!("expected regional damage");
        };
        assert_eq!(areas.len(), 1);
        let area = areas[0];
        assert_eq!(
            (area.x, area.y, area.width, area.height),
            (1.0, 3.0, 3.0, 5.0)
        );
        assert!(matches!(panel_damage(None, 1.25), optics_gfx::Damage::Full));
        assert_eq!(
            panel_damage(Some(Vec::new()), 1.25),
            optics_gfx::Damage::None
        );
    }

    #[test]
    fn fractional_scales_round_to_whole_device_pixels() {
        assert_eq!(physical_size((1920, 1080), 1.25), (2400, 1350));
        assert_eq!(physical_size((0, 0), 2.0), (2, 2));
    }
}
