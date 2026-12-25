//! Pure desktop chrome host, component contract, widgets, and shared layout
//! primitives (ADR-0021, ADR-0349).
//!
//! [`Shell`] owns the `optics-ui` context, scene lifecycle, damage/caret
//! tracking, z-order layering, and snapshot fan-out. Concrete chrome surfaces
//! live in separate component crates and plug in through [`Chrome`].

use std::any::Any;
use std::os::raw::c_void;

pub use crate::component::{
    AppCatalog, Chrome, ChromeCommand, ChromeEvents, ChromeExclusivity, ChromeLayer, ChromeUpdate,
    CompositionRequirements, CursorShape, Input, PinAction, Reserved, ResourceStats, SystemAction,
    SystemStatus, WindowAction,
};
#[cfg(test)]
use optics_ui::Frame;
use optics_ui::Ui;
pub use tessera_i18n::Localizer;

pub mod callout;
pub mod component;
pub mod privacy_slot;
pub mod scene;
pub mod sheet;
pub mod widgets;

mod shell_commands;
mod shell_queries;

/// Upper bound on the rectangles [`Shell::chrome_damage_regions`] collects from a
/// single optics-ui frame. Matches `OPTICS_UI_DAMAGE_RECTS_CAPACITY`; fixing it at
/// compile time keeps the damage path allocation-free.
pub const UI_DAMAGE_CAPACITY: usize = 64;

/// How long a failed chrome-scene build waits before the next attempt (ADR-0223).
pub const BUILD_RETRY_BACKOFF: std::time::Duration = std::time::Duration::from_millis(250);

/// How often a live caret blink clock must be allowed to advance (Optics ADR-0151).
pub const CARET_TICK_INTERVAL: std::time::Duration = std::time::Duration::from_millis(250);

use tessera_authority::interaction_domain::InteractionDomainSnapshot;
use tessera_desktop::app::{BuiltInApplication, Entry};
use tessera_desktop::window::Window;
use tessera_desktop::workspace::WorkspaceSnapshot;

/// Whether one component participates in the current shell pass.
fn participates_in_shell_pass(
    component: &dyn Chrome,
    aperture_freeze: bool,
    max_exclusivity: ChromeExclusivity,
) -> bool {
    if component.privacy_indicator() {
        return true;
    }
    if aperture_freeze {
        return component.freeze_exclusive_active();
    }
    match max_exclusivity {
        ChromeExclusivity::None => true,
        ChromeExclusivity::Modal => {
            component.visible_during_modal() || component.exclusivity() >= ChromeExclusivity::Modal
        }
        ChromeExclusivity::Exclusive => component.exclusivity() >= ChromeExclusivity::Exclusive,
        ChromeExclusivity::Superseding => component.exclusivity() >= ChromeExclusivity::Superseding,
    }
}

fn max_exclusivity(components: &[Box<dyn Chrome>]) -> ChromeExclusivity {
    components
        .iter()
        .map(|component| component.exclusivity())
        .max()
        .unwrap_or(ChromeExclusivity::None)
}

/// Errors from the shell.
#[derive(Debug)]
pub enum ShellError {
    Create(optics_ui::Error),
    Render(optics_ui::Error),
    Scene(String),
    Graphics(optics_gfx::Error),
}

impl std::fmt::Display for ShellError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Create(err) => write!(f, "shell create: {err}"),
            Self::Render(err) => write!(f, "shell render: {err}"),
            Self::Scene(message) => f.write_str(message),
            Self::Graphics(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for ShellError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Create(err) | Self::Render(err) => Some(err),
            Self::Graphics(err) => Some(err),
            Self::Scene(_) => None,
        }
    }
}

/// The core chrome host.
///
/// Owns an `optics-ui` context bound to the host's gfx device, per-frame
/// desktop snapshots, the shared interaction sink, and a z-ordered registry of
/// [`Chrome`] components. It has no built-in chrome of its own; each host
/// binary composes it from component crates.
pub struct Shell {
    ui: Ui,
    windows: Vec<Window>,
    all_windows: Vec<Window>,
    space_use: tessera_desktop::window::SpaceUse,
    workspaces: WorkspaceSnapshot,
    i18n: Localizer,
    system_status: SystemStatus,
    settings: Option<tessera_desktop::settings::SettingsSnapshot>,
    resource_stats: ResourceStats,
    interaction_domains: InteractionDomainSnapshot,
    catalog: AppCatalog,
    events: ChromeEvents,
    components: Vec<Box<dyn Chrome>>,
    reduced_motion: bool,
    scale: f32,
    design: tessera_design::Design,
    aperture_freeze: bool,
    pending_scene: Option<std::rc::Rc<scene::Scene>>,
    last_good_scene: Option<std::rc::Rc<scene::Scene>>,
    backdrop_bodies: Vec<tessera_design::materials::BackdropBody>,
    material_resolution: Option<tessera_desktop::settings::ResolvedMaterial>,
    build_retry_at: Option<std::time::Instant>,
    caret: CaretBlink,
    caret_tick_at: Option<std::time::Instant>,
    dirty: bool,
    hot_zones: tessera_desktop::hot_zone::HotZonePolicy,
    last_input_cursor: (f32, f32),
    dock_expanded_elsewhere: bool,
    immersive_elsewhere: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct CaretBlink {
    flip_pending: bool,
    clock_live: bool,
}

impl Shell {
    /// Bind to the host's gfx device. Starts with no chrome registered; add
    /// components with [`Shell::add`].
    ///
    /// # Safety
    /// `device` must be a live `optics_gfx_device` (from `optics_gfx::Device::as_raw`)
    /// and outlive the `Shell`.
    pub unsafe fn new(device: *mut c_void) -> Result<Shell, ShellError> {
        unsafe {
            let mut ui = Ui::with_device(device as *mut optics_ui::sys::optics_gfx_device)
                .map_err(ShellError::Create)?;
            ui.set_panic_on_duplicate_id(cfg!(debug_assertions));
            if let Err(error) = tessera_design::icons::install(&mut ui) {
                log::error!("shell: chrome glyphs unavailable: {error}");
            }
            Ok(Self::from_ui(ui))
        }
    }

    /// Create a headless shell without a GPU device, suitable for unit tests,
    /// headless layout, and CPU-backed previews.
    pub fn headless() -> Result<Shell, ShellError> {
        let mut ui = Ui::headless().map_err(ShellError::Create)?;
        ui.set_panic_on_duplicate_id(cfg!(debug_assertions));
        if let Err(error) = tessera_design::icons::install(&mut ui) {
            log::error!("shell: chrome glyphs unavailable: {error}");
        }
        Ok(Self::from_ui(ui))
    }

    fn from_ui(ui: Ui) -> Self {
        Self {
            ui,
            windows: Vec::new(),
            all_windows: Vec::new(),
            space_use: tessera_desktop::window::SpaceUse::default(),
            workspaces: WorkspaceSnapshot {
                outputs: Vec::new(),
            },
            i18n: Localizer::from_env(),
            system_status: SystemStatus::default(),
            settings: None,
            resource_stats: ResourceStats::default(),
            interaction_domains:
                tessera_authority::interaction_domain::InteractionDomainModel::new().snapshot(),
            catalog: AppCatalog::default(),
            events: ChromeEvents::default(),
            components: Vec::new(),
            reduced_motion: false,
            scale: 1.0,
            design: tessera_design::Design::dark(),
            aperture_freeze: false,
            pending_scene: None,
            last_good_scene: None,
            backdrop_bodies: Vec::new(),
            material_resolution: None,
            build_retry_at: None,
            caret: CaretBlink::default(),
            caret_tick_at: None,
            dirty: true,
            hot_zones: tessera_desktop::hot_zone::HotZonePolicy::default(),
            last_input_cursor: (-1.0, -1.0),
            dock_expanded_elsewhere: false,
            immersive_elsewhere: false,
        }
    }

    /// Borrow a registered component by concrete type.
    #[must_use]
    pub fn component<T: Chrome + 'static>(&self) -> Option<&T> {
        self.components
            .iter()
            .find_map(|c| (c.as_ref() as &dyn Any).downcast_ref::<T>())
    }

    /// Mutably borrow a registered component by concrete type without marking
    /// the shell dirty (suitable for draining per-component output queues).
    pub fn component_mut<T: Chrome + 'static>(&mut self) -> Option<&mut T> {
        self.components
            .iter_mut()
            .find_map(|c| (c.as_mut() as &mut dyn Any).downcast_mut::<T>())
    }

    /// Mutate a registered component by concrete type and mark the shell dirty
    /// so the next `prepare_frame` rebuilds the chrome scene.
    pub fn with_component_mut<T: Chrome + 'static, R>(
        &mut self,
        f: impl FnOnce(&mut T) -> R,
    ) -> Option<R> {
        let component = self
            .components
            .iter_mut()
            .find_map(|c| (c.as_mut() as &mut dyn Any).downcast_mut::<T>())?;
        self.dirty = true;
        Some(f(component))
    }

    /// Mutate a registered component with access to the shared [`ChromeEvents`]
    /// sink and mark the shell dirty (for commands that may emit side-effect
    /// intents such as stopping Bluetooth/Cast discovery on close).
    pub fn with_component_events<T: Chrome + 'static, R>(
        &mut self,
        f: impl FnOnce(&mut T, &mut ChromeEvents) -> R,
    ) -> Option<R> {
        let component = self
            .components
            .iter_mut()
            .find_map(|c| (c.as_mut() as &mut dyn Any).downcast_mut::<T>())?;
        self.dirty = true;
        Some(f(component, &mut self.events))
    }

    /// Execute one UI layout frame headlessly without submitting to a GPU canvas.
    pub fn frame_headless(&mut self, input: &Input) {
        if self.components.is_empty() {
            return;
        }
        let windows = &self.windows;
        let workspaces = &self.workspaces;
        let i18n = &self.i18n;
        let events = &mut self.events;
        let components = &mut self.components;
        let freeze = self.aperture_freeze;
        let exclusivity = max_exclusivity(components);
        self.ui.frame(input, |f| {
            for component in components.iter_mut() {
                if participates_in_shell_pass(component.as_ref(), freeze, exclusivity) {
                    component.render(f, input, windows, workspaces, i18n, events);
                }
            }
        });
    }

    /// Mark the shell scene as dirty, requiring a scene rebuild on the next prepared frame.
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// Whether the shell scene is marked dirty awaiting a rebuild.
    #[must_use]
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Register a chrome component. Components are stably ordered by ascending
    /// [`Chrome::layer`] (`z-order`, ADR-0314); within the same layer they
    /// render in registration order.
    pub fn add(&mut self, mut component: Box<dyn Chrome>) {
        self.dirty = true;
        component.update(ChromeUpdate::SystemStatus(&self.system_status));
        component.update(ChromeUpdate::ResourceStats(&self.resource_stats));
        component.update(ChromeUpdate::InteractionDomains(&self.interaction_domains));
        component.update(ChromeUpdate::ReducedMotion(self.reduced_motion));
        component.update(ChromeUpdate::Scale(self.scale));
        component.update(ChromeUpdate::Appearance(&self.design));
        component.update(ChromeUpdate::AppCatalog(&self.catalog));
        component.update(ChromeUpdate::Windows {
            windows: &self.windows,
            identity_changed: true,
            membership_changed: true,
        });
        component.update(ChromeUpdate::AllWindows {
            windows: &self.all_windows,
            identity_changed: true,
            membership_changed: true,
        });
        component.update(ChromeUpdate::SpaceUse(self.space_use));
        component.update(ChromeUpdate::HotZones(&self.hot_zones));
        if let Some(settings) = &self.settings {
            component.update(ChromeUpdate::Settings(settings));
        }
        let layer = component.layer();
        let insert_at = self
            .components
            .iter()
            .position(|existing| existing.layer() > layer)
            .unwrap_or(self.components.len());
        self.components.insert(insert_at, component);
    }

    fn broadcast_command(&mut self, command: ChromeCommand) {
        self.dirty = true;
        let events = &mut self.events;
        for component in &mut self.components {
            component.command(command, events);
        }
    }

    /// Set the shell-wide reduced-motion policy (ADR-0029).
    pub fn set_reduced_motion(&mut self, reduced: bool) {
        if self.reduced_motion != reduced {
            self.reduced_motion = reduced;
            self.dirty = true;
            self.ui.set_reduced_motion(reduced);
            self.apply_caret_blink();
            for component in &mut self.components {
                component.update(ChromeUpdate::ReducedMotion(reduced));
            }
        }
    }

    fn apply_caret_blink(&mut self) {
        let period = if self.reduced_motion {
            0.0
        } else {
            optics_ui::DEFAULT_CARET_BLINK_PERIOD_S
        };
        self.ui.set_caret_blink(period);
    }

    /// Whether the reduced-motion policy is currently enabled.
    pub fn reduced_motion(&self) -> bool {
        self.reduced_motion
    }

    /// Set the device-pixel (HiDPI) scale for the chrome.
    pub fn set_scale(&mut self, scale: f32) {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale.clamp(0.25, 16.0)
        } else {
            1.0
        };
        self.ui.set_scale(scale);
        if self.scale != scale {
            self.scale = scale;
            self.dirty = true;
            for component in self.components.iter_mut() {
                component.update(ChromeUpdate::Scale(scale));
            }
        }
    }

    /// Record how the material preference resolved, for Settings to show.
    pub fn set_material_resolution(
        &mut self,
        resolution: tessera_desktop::settings::ResolvedMaterial,
    ) {
        self.material_resolution = Some(resolution);
    }

    /// The last recorded material resolution.
    pub fn material_resolution(&self) -> Option<tessera_desktop::settings::ResolvedMaterial> {
        self.material_resolution
    }

    /// The live system status chrome renders from.
    pub fn system_status(&self) -> &SystemStatus {
        &self.system_status
    }

    pub fn set_appearance(
        &mut self,
        preferences: &tessera_desktop::settings::DesktopPreferences,
        theme: Option<tessera_desktop::settings::ColorTheme>,
        material: tessera_desktop::settings::Material,
    ) {
        self.set_design(
            tessera_design::Design::from_theme(preferences, theme).with_material(material),
        );
    }

    pub fn set_design(&mut self, design: tessera_design::Design) {
        if self.design != design {
            self.design = design;
            self.dirty = true;
            self.ui
                .set_theme(tessera_design::themes::application_base(&design));
            for component in self.components.iter_mut() {
                component.update(ChromeUpdate::Appearance(&self.design));
            }
        }
    }

    /// The design snapshot components currently paint from.
    pub fn design(&self) -> &tessera_design::Design {
        &self.design
    }

    /// Where the compositor must draw the backdrop material beneath chrome
    /// (ADR-0253).
    pub fn backdrop_bodies(&self) -> &[tessera_design::materials::BackdropBody] {
        if self.design.material.samples_backdrop() {
            &self.backdrop_bodies
        } else {
            &[]
        }
    }

    /// Select chrome translations from a POSIX locale or BCP-47 language tag.
    pub fn set_locale(&mut self, locale: &str) {
        self.i18n = Localizer::new(locale);
        self.dirty = true;
    }

    /// Canonical locale tag of the active shell translation catalog.
    pub fn locale(&self) -> &'static str {
        self.i18n.locale()
    }

    /// The active translation catalog.
    #[must_use]
    pub fn localizer(&self) -> Localizer {
        self.i18n
    }

    /// Run the animation clock and geometry prepass, then build this frame's
    /// chrome scene (ADR-0171, ADR-0178, ADR-0203).
    pub fn prepare_frame(&mut self, input: &Input) {
        let exclusivity = max_exclusivity(&self.components);
        let immersive_active = exclusivity >= ChromeExclusivity::Modal
            || self.immersive_elsewhere
            || self
                .components
                .iter()
                .any(|component| component.immersive_active());
        let dock_expanded = self.dock_expanded_elsewhere
            || self
                .components
                .iter()
                .any(|component| component.suppresses_edge_hot_zones());
        for component in &mut self.components {
            component.update(ChromeUpdate::ImmersiveActive(immersive_active));
            component.update(ChromeUpdate::DockExpanded(dock_expanded));
        }
        let freeze = self.aperture_freeze;
        // Capture whether any participating component was animating or owed
        // damage *before* stepping its prepass: a spring that settles on this
        // frame flips `anim_pending()` to `false` inside `prepare_frame`, yet
        // the scene still owes one final build to present the settled state.
        let was_animating = self.anim_pending() || self.damage_pending();
        for component in &mut self.components {
            if participates_in_shell_pass(component.as_ref(), freeze, exclusivity) {
                component.prepare_frame(input, &self.windows, &self.workspaces);
            }
        }

        let cursor = input.cursor();
        let display = input.display_size();
        let pointer_moved = cursor != self.last_input_cursor;
        let pointer_captured = pointer_moved
            && (self.captures_pointer_at(cursor.0, cursor.1, display)
                || self.captures_pointer_at(
                    self.last_input_cursor.0,
                    self.last_input_cursor.1,
                    display,
                ));
        let buttons = [
            optics_ui::MouseButton::Left,
            optics_ui::MouseButton::Right,
            optics_ui::MouseButton::Middle,
        ];
        let (scroll_x, scroll_y) = input.scroll();
        let (scroll_pixels_x, scroll_pixels_y) = input.scroll_pixels();
        let input_active = pointer_captured
            || buttons
                .iter()
                .any(|&b| input.mouse_pressed(b) || input.mouse_released(b) || input.mouse_down(b))
            || scroll_x != 0.0
            || scroll_y != 0.0
            || scroll_pixels_x != 0.0
            || scroll_pixels_y != 0.0
            || input.as_raw().key_count > 0
            || !input.text().is_empty()
            || input.preedit().is_some();
        self.last_input_cursor = cursor;

        let now = std::time::Instant::now();
        let caret_tick_due = self.caret_tick_at.is_some_and(|at| at <= now);
        let retry_due = self.build_retry_at.is_some_and(|at| now >= at);
        let needs_build = self.dirty
            || input_active
            || was_animating
            || self.anim_pending()
            || self.damage_pending()
            || caret_tick_due
            || retry_due
            || (self.pending_scene.is_none() && self.last_good_scene.is_none());

        if needs_build
            && self
                .build_retry_at
                .is_some_and(|at| std::time::Instant::now() < at)
        {
            if caret_tick_due {
                self.caret_tick_at = Some(now + CARET_TICK_INTERVAL);
            }
            return;
        }

        // SAFETY: the device behind `ui` outlives the Shell (construction
        // contract), and this mutates no host state.
        if needs_build && let Err(error) = unsafe { self.build_scene(input) } {
            self.build_retry_at = Some(std::time::Instant::now() + BUILD_RETRY_BACKOFF);
            log::warn!(
                "shell: chrome scene build failed: {error}; drawing the last good scene and \
                 retrying in {:?}",
                BUILD_RETRY_BACKOFF
            );
        }

        if !needs_build {
            return;
        }

        self.caret = CaretBlink {
            flip_pending: self.ui.caret_flip_pending(),
            clock_live: self.ui.caret_clock_live(),
        };
        self.caret_tick_at = self
            .caret
            .clock_live
            .then(|| std::time::Instant::now() + CARET_TICK_INTERVAL);
    }

    /// Whether a scene is built and awaiting [`Shell::submit`].
    #[doc(hidden)]
    pub fn has_pending_scene(&self) -> bool {
        self.pending_scene.is_some()
    }

    /// Whether any participating component completely occludes the desktop
    /// scene with an opaque full-output canvas this frame.
    pub fn occludes_desktop(&self) -> bool {
        let exclusivity = max_exclusivity(&self.components);
        self.components
            .iter()
            .filter(|component| {
                participates_in_shell_pass(component.as_ref(), self.aperture_freeze, exclusivity)
            })
            .any(|component| component.occludes_desktop())
    }

    /// Whether any modal or exclusive presentation surface is currently active.
    pub fn modal_or_exclusive_active(&self) -> bool {
        self.aperture_freeze || max_exclusivity(&self.components) >= ChromeExclusivity::Modal
    }

    /// Aggregate every component's resting minimize-flight targets.
    pub fn minimize_targets(
        &self,
        display: (f32, f32),
    ) -> Vec<(tessera_desktop::window::WindowId, tessera_primitives::Rect)> {
        let mut targets = Vec::new();
        for component in &self.components {
            component.minimize_targets(display, &mut targets);
        }
        targets
    }

    /// Whether a participating component paints an opaque full-output cover
    /// at full strength this frame.
    pub fn opaque_cover_active(&self) -> bool {
        let exclusivity = max_exclusivity(&self.components);
        self.components
            .iter()
            .filter(|component| {
                participates_in_shell_pass(component.as_ref(), self.aperture_freeze, exclusivity)
            })
            .any(|component| component.paints_opaque_cover() && component.cover_opacity() >= 0.999)
    }

    /// Draw the scene `prepare_frame` built onto `canvas`.
    ///
    /// # Safety
    /// `canvas` must be a live `optics_gfx_canvas` whose pass is open for drawing.
    pub unsafe fn submit(&mut self, canvas: *mut c_void) -> Result<(), ShellError> {
        unsafe { self.submit_at(canvas, (0.0, 0.0)) }
    }

    /// Draw the scene into a buffer starting at the given output pixel.
    ///
    /// # Safety
    /// The canvas must satisfy the same open-pass requirements as [`Self::submit`].
    pub unsafe fn submit_at(
        &mut self,
        canvas: *mut c_void,
        offset: (f32, f32),
    ) -> Result<(), ShellError> {
        let Some(scene) = self
            .pending_scene
            .as_ref()
            .or(self.last_good_scene.as_ref())
        else {
            return Ok(());
        };
        unsafe { scene.draw(canvas, offset) }?;
        self.activate_scene()
    }

    /// Publish the built scene for input.
    pub fn activate_scene(&mut self) -> Result<(), ShellError> {
        if let Some(scene) = self
            .pending_scene
            .as_ref()
            .or(self.last_good_scene.as_ref())
        {
            scene.activate(&mut self.ui)?;
        }
        self.pending_scene = None;
        Ok(())
    }

    unsafe fn build_scene(&mut self, input: &Input) -> Result<(), ShellError> {
        let windows = &self.windows;
        let workspaces = &self.workspaces;
        let i18n = &self.i18n;
        let events = &mut self.events;
        let components = &mut self.components;
        let freeze = self.aperture_freeze;
        let exclusivity = max_exclusivity(components);
        let modal_reserved = components
            .iter()
            .filter(|component| component.persistent_decoration())
            .filter(|component| participates_in_shell_pass(component.as_ref(), freeze, exclusivity))
            .fold(Reserved::default(), |mut total, component| {
                let edge = component.reserved();
                total.top += edge.top;
                total.bottom += edge.bottom;
                total.left += edge.left;
                total.right += edge.right;
                total
            });
        let immersive_active = exclusivity >= ChromeExclusivity::Modal
            || self.immersive_elsewhere
            || components
                .iter()
                .any(|component| component.immersive_active());
        let dock_expanded = self.dock_expanded_elsewhere
            || components
                .iter()
                .any(|component| component.suppresses_edge_hot_zones());
        for component in components.iter_mut() {
            component.update(ChromeUpdate::ModalReserved(modal_reserved));
            component.update(ChromeUpdate::ImmersiveActive(immersive_active));
            component.update(ChromeUpdate::DockExpanded(dock_expanded));
        }
        let ui = &mut self.ui;
        let mut draw = |input: &Input, events: &mut ChromeEvents| {
            let ((), bodies) = tessera_design::materials::record_backdrop_bodies(|| {
                ui.frame(input, |f| {
                    for component in components.iter_mut() {
                        if participates_in_shell_pass(component.as_ref(), freeze, exclusivity) {
                            component.render(f, input, windows, workspaces, i18n, events);
                        }
                    }
                });
            });
            bodies
        };
        let mut backdrop_bodies = draw(input, events);
        if std::mem::take(&mut events.immediate_rebuild) {
            let mut follow_up = Input::new(input.display_size(), 0.0);
            let (cx, cy) = input.cursor();
            follow_up.set_cursor(cx, cy);
            for button in [
                optics_ui::MouseButton::Left,
                optics_ui::MouseButton::Right,
                optics_ui::MouseButton::Middle,
            ] {
                follow_up.set_mouse_down(button, input.mouse_down(button));
            }
            backdrop_bodies = draw(&follow_up, events);
            events.immediate_rebuild = false;
        }
        if immersive_active {
            self.dismiss_banners_if_suppressed();
        }
        let snapshot = std::rc::Rc::new(scene::Scene::capture(&mut self.ui)?);
        self.backdrop_bodies = backdrop_bodies;
        self.last_good_scene = Some(std::rc::Rc::clone(&snapshot));
        self.build_retry_at = None;
        self.pending_scene = Some(snapshot);
        self.dirty = false;
        Ok(())
    }

    /// Take the one-shot structural scene-change flag from the last build.
    pub fn take_scene_changed(&mut self) -> bool {
        std::mem::take(&mut self.events.scene_changed)
    }
}

#[cfg(test)]
mod tests;
