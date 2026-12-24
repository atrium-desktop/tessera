//! Desktop shell host and built-in UI components.
//! Feature modules share one component protocol and own their presentation state.

use std::os::raw::c_void;

pub use crate::component::{
    AgentActivity, AppCatalog, AppPickParams, BatteryAlertParams, CapabilityPickParams,
    CapabilityPickResult, Chrome, ChromeCommand, ChromeEvents, ChromeLayer, ChromeUpdate,
    CompositionRequirements, ConfirmAnswer, ConfirmPickParams, CursorShape, Input,
    InteractionDomainIntent, MirrorMove, OsdKind, OsdParams, PickerMode, PinAction,
    ReelPresentation, Reserved, ResourceStats, SecretPromptParams, SystemAction, SystemStatus,
    WindowAction,
};
#[cfg(test)]
use optics_ui::Frame;
use optics_ui::Ui;
pub use tessera_i18n::Localizer;
pub use tessera_launch_services::DesktopEntrySpec;

pub(crate) mod callout;
mod chrome;
pub mod clock;
pub use components::echo::EchoToast;

pub use chrome::{
    AgentFeedback, Aperture, AppPicker, BatteryAlert, CapabilityPrompt, ConfirmPrompt,
    ControlledWindowGuard, HotZones, Ink, InkAction, InkMode, InkStroke, InkText, InkTool,
    PrivacyIndicator, Reel, SecretPrompt, Skylight, Vista,
};

pub mod accessibility;
mod scene;

/// Upper bound on the rectangles [`Shell::chrome_damage_regions`] collects from a
/// single optics-ui frame. Matches `OPTICS_UI_DAMAGE_RECTS_CAPACITY`; fixing it at compile
/// time keeps the damage path allocation-free.
pub const UI_DAMAGE_CAPACITY: usize = 64;

/// How long a failed chrome-scene build waits before the next attempt
/// (ADR-0223).
///
/// A build failure is normally one degenerate draw command, and gfx's encoder
/// makes it sticky for the remainder of that frame — so the retry cannot
/// succeed sooner than the next build with different inputs. 250 ms is the
/// window's own idle-tick order of magnitude: fast enough that a transient
/// failure (a spring overshoot producing a non-finite rect) recovers before the
/// user notices, slow enough that a persistent one costs four rebuild attempts
/// per second instead of one per frame.
pub const BUILD_RETRY_BACKOFF: std::time::Duration = std::time::Duration::from_millis(250);

/// How often a live caret blink clock must be allowed to advance.
///
/// A blink is a *phase* optics-ui integrates from the frame delta, so a host that
/// stopped producing frames could never reach its next flip and the caret
/// would freeze mid-blink (Optics ADR-0151). This is the low idle tick that
/// keeps the clock moving — not a paint cadence: the tick itself draws
/// nothing, and the frame a flip lands on is owed a paint through that
/// frame's own damage.
///
/// 250 ms matches Optics' own `window` pacer, whose idle tick target is that same
/// value: four samples per second against a 530 ms half-cycle, so a flip is
/// observed and presented within one tick of becoming due. Slower would let the
/// caret sit in the wrong phase for a visible interval; faster is pure wakeup
/// cost, which is the defect that record removed — and the reason it cannot be
/// tied to the refresh interval either, which is exactly the level/edge
/// confusion that record is about.
pub const CARET_TICK_INTERVAL: std::time::Duration = std::time::Duration::from_millis(250);

use tessera_authority::interaction_domain::InteractionDomainSnapshot;
use tessera_desktop::app::BuiltInApplication;
use tessera_desktop::app::Entry;
use tessera_desktop::window::Window;
use tessera_desktop::workspace::WorkspaceSnapshot;

/// Whether one component participates in the current shell pass. Ordinary
/// modal overlays preserve persistent decorations; an exclusive presentation
/// temporarily owns the complete chrome band. A held Aperture freeze
/// outranks every other state: the frozen snapshot already contains the other
/// components (an open Control Center included), so only the selector itself
/// may draw and receive input until it closes.
fn participates_in_shell_pass(
    component: &dyn Chrome,
    aperture_freeze: bool,
    modal_active: bool,
    reel_active: bool,
    exclusive_presentation_active: bool,
) -> bool {
    if component.privacy_indicator() {
        return true;
    }
    if aperture_freeze {
        return component.aperture_active();
    }
    (!reel_active || component.reel_active())
        && (!exclusive_presentation_active || component.exclusive_presentation_active())
        && (!modal_active || component.visible_during_modal())
}

/// Errors from the shell.
///
/// Each variant carries the optics-ui error, which carries gfx's own diagnostic
/// (Optics ADR-0153). Formatting that with `{:?}` — as this type used to —
/// prints the binding's `Error` enum structurally and hides the one field a
/// reader needs: the gfx entry point, its source line, and the message that
/// says *which* argument or state was wrong. `Display` forwards to it.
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
/// Owns an optics-ui context bound to the compositor's gfx device, the per-frame
/// window snapshot, the interaction sink, and a registry of [`Chrome`]
/// components. The host renders the chrome into the output canvas each frame by
/// running every registered component inside one `Ui::frame` envelope. It has
/// no built-in chrome of its own; the binary composes it from components.
pub struct Shell {
    ui: Ui,
    windows: Vec<Window>,
    /// Every mapped toplevel across all workspaces; pushed by the host
    /// alongside [`Self::windows`] and fanned out as
    /// [`ChromeUpdate::AllWindows`] for workspace-global components (the dock).
    all_windows: Vec<Window>,
    /// The server-resolved output space use (ADR-0183), fanned out as
    /// [`ChromeUpdate::SpaceUse`]. Chrome consumes this verdict instead of
    /// inferring presentation ownership from the window snapshot.
    space_use: tessera_desktop::window::SpaceUse,
    workspaces: WorkspaceSnapshot,
    i18n: Localizer,
    system_status: SystemStatus,
    /// The most recently published persistent-settings snapshot, seeded into
    /// every registered component (including ones added later) by
    /// [`Shell::add`] and fanned out as [`ChromeUpdate::Settings`].
    settings: Option<tessera_desktop::settings::SettingsSnapshot>,
    resource_stats: ResourceStats,
    interaction_domains: InteractionDomainSnapshot,
    /// The most recently pushed host application catalog, seeded into every
    /// registered component (including ones added later) by [`Shell::add`].
    catalog: AppCatalog,
    events: ChromeEvents,
    components: Vec<Box<dyn Chrome>>,
    /// Accessibility reduced-motion policy (ADR-0029), fanned out to every
    /// registered component (including ones added later) and to optics-ui.
    reduced_motion: bool,
    /// Most recently reported device-pixel scale, fanned out to components as
    /// [`ChromeUpdate::Scale`].
    scale: f32,
    /// The resolved appearance every component paints from, seeded by
    /// [`Shell::add`] and fanned out as [`ChromeUpdate::Appearance`]. Starts
    /// dark; the compositor pushes the configured scheme after startup.
    design: tessera_design::Design,
    /// While the Aperture freeze holds the screen, only Aperture
    /// itself renders; every other component is part of the frozen snapshot
    /// and must not draw (or advance its animations) on top of it.
    aperture_freeze: bool,
    /// The scene `prepare_frame` built this frame, awaiting [`Shell::submit`]
    /// at draw time (ADR-0203).
    ///
    /// Building the tree and drawing it are two phases of one frame. Damage
    /// assessment must observe the tree the renderer is about to draw — the
    /// optics-ui damage query is only meaningful for a frame already built — but it
    /// cannot run between a canvas pass's begin and its draws. Holding the
    /// built scene here lets `prepare_frame` (before damage assessment) do the
    /// building and `submit` (inside the pass) do only the drawing.
    pending_scene: Option<std::rc::Rc<scene::Scene>>,
    /// The last scene that was successfully built, retained so a failed build
    /// degrades to the previous chrome instead of to no chrome at all.
    ///
    /// A build failure is almost always one degenerate draw command (a
    /// non-finite rect, radius or opacity from a layout that divided by a
    /// collapsed extent). gfx's encoder makes that sticky for the rest of the
    /// frame, so the whole tree is lost, not the one offending widget. Holding
    /// the last good snapshot keeps the desktop usable while the defect exists,
    /// and — together with the retry backoff below — stops the failure from
    /// becoming a per-frame rebuild loop.
    last_good_scene: Option<std::rc::Rc<scene::Scene>>,
    /// The backdrop-sampling bodies of the scene in `last_good_scene`, in
    /// logical output pixels and paint order (ADR-0253). Replaced only by a
    /// successful build, so it always describes the scene `submit` draws.
    backdrop_bodies: Vec<tessera_design::materials::BackdropBody>,
    /// How the runtime resolved the material preference last (ADR-0252):
    /// carried for Settings, never consulted to draw. `None` until the
    /// runtime applies an appearance.
    material_resolution: Option<tessera_desktop::settings::ResolvedMaterial>,
    /// Backoff gate for rebuilding after a failed build.
    ///
    /// Without it, `pending_scene == None` makes `needs_build` permanently
    /// true, so a persistent build failure rebuilds the entire chrome tree and
    /// logs a warning on *every* frame, at output rate, forever. Retrying on a
    /// deadline keeps the recovery (a transient failure heals on the next
    /// attempt) without paying the cost on every frame.
    build_retry_at: Option<std::time::Instant>,
    /// The caret blink's damage state as optics-ui reported it for the frame just
    /// built (Optics ADR-0151). Both answers are only meaningful between
    /// `optics_ui_end` and the next `optics_ui_begin`, and damage assessment runs after
    /// the build but before draw time — so they are latched here rather than
    /// re-queried at an interval where they would describe nothing.
    caret: CaretBlink,
    /// When the next caret tick is due, or `None` when no blink clock is live.
    ///
    /// A blink clock only advances inside a build (optics-ui integrates the frame
    /// delta in `optics_ui_begin`), so a host that stopped building could never
    /// reach the next flip and the caret would freeze mid-blink. The tick is
    /// the low idle wakeup that keeps the clock moving; it is not a paint
    /// cadence, and the loop hints it through
    /// [`Shell::next_animation_deadline`].
    caret_tick_at: Option<std::time::Instant>,
    /// Whether any component, layout, or model state changed requiring
    /// a new UI scene build (ADR-0210, INV-ARCH-103).
    dirty: bool,
    /// Resolved adaptive Hot Zone policy pushed on startup and config reload (ADR-0254).
    hot_zones: tessera_desktop::hot_zone::HotZonePolicy,
    /// Last sampled input cursor coordinates to detect pointer motion.
    last_input_cursor: (f32, f32),
    /// Whether a dock hosted by another process is shown (ADR-0297), so the
    /// dock's hot zone stands down exactly as for a hosted dock.
    dock_expanded_elsewhere: bool,
    /// Whether an immersive surface hosted by another process (Pivot, the
    /// Control Center) owns the output (ADR-0297).
    immersive_elsewhere: bool,
}

/// What the last chrome build said about the caret (Optics ADR-0151).
///
/// optics-ui owns the blink clock — it integrates the phase from the frame delta and
/// compares it against the phase a *presented* snapshot put on screen — so the
/// shell must neither model a blink nor derive one. The two facts it reports
/// are separate because they call for different host behaviour:
///
/// * [`Self::flip_pending`] — the phase changed and has not reached the display
///   yet, so one frame is owed a *paint*;
/// * [`Self::clock_live`] — a blink clock is running, so the loop must keep a
///   low idle *tick* alive or the phase could never advance again.
///
/// Collapsing them, or reporting "a caret exists" as damage, is exactly the
/// defect that record removed: it made every focused text field a permanent
/// animation, and the compositor amplified that into a full composite per
/// display interval for a window displaying a static document.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct CaretBlink {
    /// `optics_ui_caret_flip_pending`: the current phase differs from the presented
    /// one.
    flip_pending: bool,
    /// `optics_ui_caret_clock_live`: a text widget holds focus and the blink is
    /// enabled.
    clock_live: bool,
}

impl Shell {
    /// Bind to the compositor's gfx device. The host starts with no chrome
    /// registered; add components with [`Shell::add`].
    ///
    /// # Safety
    /// `device` must be a live `optics_gfx_device` (from `optics_gfx::Device::as_raw`) and
    /// outlive the `Shell`. The pointer crosses from the `gfx` bindings' type
    /// to optics-ui's distinct-but-ABI-identical `optics_gfx_device`.
    pub unsafe fn new(device: *mut c_void) -> Result<Shell, ShellError> {
        unsafe {
            let mut ui = Ui::with_device(device as *mut optics_ui::sys::optics_gfx_device)
                .map_err(ShellError::Create)?;
            ui.set_panic_on_duplicate_id(cfg!(debug_assertions));
            // Chrome glyphs are host-registered per context since Optics
            // v0.0.88; a failure leaves those icons blank, never wrong.
            if let Err(error) = tessera_design::icons::install(&mut ui) {
                log::error!("shell: chrome glyphs unavailable: {error}");
            }
            Ok(Shell {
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
            })
        }
    }

    /// Create a headless shell without a GPU device, suitable for unit tests and headless layout.
    pub fn headless() -> Result<Shell, ShellError> {
        let mut ui = Ui::headless().map_err(ShellError::Create)?;
        ui.set_panic_on_duplicate_id(cfg!(debug_assertions));
        Ok(Shell {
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
        })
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
        let modal_active = components.iter().any(|component| component.modal_active());
        let reel_active = components.iter().any(|component| component.reel_active());
        let exclusive_presentation_active = components
            .iter()
            .any(|component| component.exclusive_presentation_active());
        self.ui.frame(input, |f| {
            for component in components.iter_mut() {
                if participates_in_shell_pass(
                    component.as_ref(),
                    freeze,
                    modal_active,
                    reel_active,
                    exclusive_presentation_active,
                ) {
                    component.render(f, input, windows, workspaces, i18n, events);
                }
            }
        });
    }

    /// Mark the shell scene as dirty, requiring a scene rebuild on the next prepared frame.
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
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

    fn broadcast_command(&mut self, command: ChromeCommand<'_>) {
        self.dirty = true;
        let events = &mut self.events;
        for component in &mut self.components {
            component.command(&command, events);
        }
    }

    /// Set the shell-wide reduced-motion policy (ADR-0029): every component
    /// transition and every optics-ui eased value resolves in one frame when on.
    ///
    /// The caret blink is part of that policy and belongs to optics-ui (Optics
    /// ADR-0151): the host owns the *preference*, optics-ui owns the clock. Reducing
    /// motion disables the blink outright rather than slowing it, so the caret
    /// stays solid and reports no damage at all — a blink is motion, and
    /// "resolve it in one frame" has no meaning for a state that repeats
    /// forever.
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

    /// Push the reduced-motion preference into optics-ui's caret blink clock.
    ///
    /// `period <= 0` is optics-ui's spelling of "no blink" and there is no
    /// "restore the library default" call, so re-enabling names the binding's
    /// [`optics_ui::DEFAULT_CARET_BLINK_PERIOD_S`] — the library's own value, not a
    /// number copied here, which is what keeps a preference toggle from
    /// silently changing the blink rate when Optics tunes it.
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

    /// Set the device-pixel (HiDPI) scale for the chrome. Layout and input
    /// stay in logical pixels; optics-ui scales the canvas transform on render so
    /// chrome rasterises crisply on a scaled output. The main loop reports the
    /// backend's output scale here each time it changes.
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

    /// Set the shell-wide appearance: the desktop color scheme
    /// (`[appearance] color_scheme`) and the chrome material every surface is
    /// drawn in (ADR-0252).
    ///
    /// `material` is the *effective* material, already capped by
    /// [`tessera_desktop::settings::resolve_material`] — the shell draws what
    /// it is told and holds no policy about it. `System` resolves to the dark
    /// fallback inside [`tessera_design::Design::for_scheme`]. Every component
    /// receives the resulting design snapshot through
    /// [`ChromeUpdate::Appearance`] when it actually changes, which is how the
    /// dock, the Control Center, notifications and alerts switch material in
    /// the same frame.
    /// Record how the material preference resolved, for Settings to show.
    /// Drawing follows [`Shell::set_appearance`] alone.
    pub fn set_material_resolution(
        &mut self,
        resolution: tessera_desktop::settings::ResolvedMaterial,
    ) {
        self.material_resolution = Some(resolution);
    }

    /// The last recorded material resolution, see
    /// [`Shell::set_material_resolution`].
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
            // Keep optics-ui's own widget defaults on the same tonal side as the
            // design: bare icons and any unstyled widget draw with the
            // context theme's foreground, which otherwise stays on the
            // creation-time dark token set even in the light appearance
            // (near-white glyphs on a near-white body).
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

    /// Where the compositor must draw the backdrop material beneath chrome:
    /// every floating body of the scene `submit` draws, in logical output
    /// pixels and paint order (ADR-0253). Empty unless the effective material
    /// samples the backdrop, so an opaque or translucent shell never asks for
    /// a capture.
    pub fn backdrop_bodies(&self) -> &[tessera_design::materials::BackdropBody] {
        if self.design.material.samples_backdrop() {
            &self.backdrop_bodies
        } else {
            &[]
        }
    }

    /// Select chrome translations from a POSIX locale or BCP-47 language tag.
    /// Unsupported locales use the English fallback catalog. The shell starts
    /// with the process message locale (`LC_ALL` > `LC_MESSAGES` > `LANG`).
    pub fn set_locale(&mut self, locale: &str) {
        self.i18n = Localizer::new(locale);
        self.dirty = true;
    }

    /// Canonical locale tag of the active shell translation catalog.
    pub fn locale(&self) -> &'static str {
        self.i18n.locale()
    }

    /// The active translation catalog, so the composition root's own surfaces
    /// (the battery policy) name things the way chrome does instead of carrying
    /// a second copy of the strings.
    #[must_use]
    pub fn localizer(&self) -> Localizer {
        self.i18n
    }

    /// Run the animation clock and geometry prepass, then build this frame's
    /// chrome scene. Call once after input is built and before querying damage
    /// or backdrop regions (ADR-0171, ADR-0178, ADR-0203).
    ///
    /// The scene is built here rather than at draw time so that everything
    /// damage assessment reads — `anim_pending`, `chrome_damage_regions`, and
    /// optics-ui's own `damage_rect` — describes the tree the renderer is about to
    /// draw. Building at draw time made the optics-ui damage query describe the
    /// *previous* frame, which is why `chrome_damage_regions` had to fall back to
    /// a full-output repaint for any settling optics-ui widget.
    pub fn prepare_frame(&mut self, input: &Input) {
        let modal_active = self
            .components
            .iter()
            .any(|component| component.modal_active());
        let reel_active = self.reel_active();
        let exclusive_presentation_active = self.exclusive_presentation_active();
        let immersive_active = modal_active
            || reel_active
            || self.immersive_elsewhere
            || self.components.iter().any(|component| {
                component.pivot_active() || component.sheet_active() || component.vista_active()
            });
        let dock_expanded = self.dock_expanded_elsewhere
            || self
                .components
                .iter()
                .any(|component| component.dock_expanded());
        for component in &mut self.components {
            component.update(ChromeUpdate::LauncherActive(immersive_active));
            component.update(ChromeUpdate::DockExpanded(dock_expanded));
        }
        let freeze = self.aperture_freeze;
        for component in &mut self.components {
            if participates_in_shell_pass(
                component.as_ref(),
                freeze,
                modal_active,
                reel_active,
                exclusive_presentation_active,
            ) {
                component.prepare_frame(input, &self.windows, &self.workspaces);
            }
        }

        let cursor = input.cursor();
        let display = input.display_size();
        let pointer_moved = cursor != self.last_input_cursor;
        // Pure pointer motion outside every chrome component's capture area
        // (and when neither the old nor the new cursor position was captured by
        // chrome) cannot alter any widget's hover state, so it must not force a
        // full optics-ui scene rebuild on every mouse report over client windows or
        // the desktop wallpaper. Any edge trigger handled by `component.prepare_frame`
        // above (such as auto-hide dock edge reveal) sets `anim_pending()`,
        // which independently triggers `needs_build` below.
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

        // The caret blink advances only inside a build (optics-ui integrates the
        // frame delta in `optics_ui_begin`), so a live clock makes the next *tick* a
        // reason to build — not a reason to paint. The distinction is the whole
        // point of Optics ADR-0151: building is layout plus a display-list
        // capture, painting is a full composite, and a blink only needs the
        // latter when its phase actually flipped.
        let now = std::time::Instant::now();
        let caret_tick_due = self.caret_tick_at.is_some_and(|at| at <= now);

        // A caret *flip* is deliberately not a rebuild trigger: it changes what
        // the next paint shows, not which widgets exist. It is read below, from
        // the frame that was just built, and reaches damage assessment as that
        // frame's own damage.
        //
        // `submit()` clears `pending_scene` after drawing while retaining
        // `last_good_scene` for subsequent quiescent frames. Gate the initial
        // build on *both* being absent (plus an elapsed failure-retry deadline)
        // so static chrome is not rebuilt on every composited frame.
        let retry_due = self.build_retry_at.is_some_and(|at| now >= at);
        let needs_build = self.dirty
            || input_active
            || self.anim_pending()
            || self.damage_pending()
            || caret_tick_due
            || retry_due
            || (self.pending_scene.is_none() && self.last_good_scene.is_none());

        // A failed build must not become a per-frame rebuild loop (ADR-0223).
        // `pending_scene == None` makes `needs_build` permanently true, so
        // without a gate one degenerate chrome draw command would rebuild the
        // whole tree and log a warning on every frame, forever. Retry on a
        // deadline instead: the recovery still happens (a transient failure
        // heals on the next attempt) but the cost is bounded, and `submit`
        // keeps drawing the last good scene in the meantime.
        if needs_build
            && self
                .build_retry_at
                .is_some_and(|at| std::time::Instant::now() < at)
        {
            // The caret's tick deadline has to move forward even though nothing
            // was built: leaving it in the past would turn the loop's pacing
            // hint into a zero-length sleep, i.e. a busy spin for as long as the
            // backoff lasts. The caret holds its phase instead — a frozen caret
            // is part of "chrome is degraded", which the caller already logs.
            if caret_tick_due {
                self.caret_tick_at = Some(now + CARET_TICK_INTERVAL);
            }
            return;
        }

        // SAFETY: the device behind `ui` outlives the Shell (construction
        // contract), and this mutates no host state.
        if needs_build && let Err(error) = unsafe { self.build_scene(input) } {
            // The build publishes into `pending_scene`; on failure it is left
            // untouched, so `submit` falls back to the last scene that did
            // build. A chrome-less desktop is a much worse failure mode than
            // slightly stale chrome: the dock is how the user recovers.
            self.build_retry_at = Some(std::time::Instant::now() + BUILD_RETRY_BACKOFF);
            // The error carries gfx's own diagnostic — which entry point
            // rejected the call, at which source line, and why. Without it this
            // log line said only `OPTICS_GFX_ERROR_INVALID_ARGUMENT`, which cannot
            // distinguish a non-finite rect from an out-of-bounds render area
            // from a double-begun pass, so no reader could act on it.
            log::warn!(
                "shell: chrome scene build failed: {error}; drawing the last good scene and \
                 retrying in {:?}",
                BUILD_RETRY_BACKOFF
            );
        }

        if !needs_build {
            // Nothing was built, so optics-ui qualified nothing new; the answers
            // latched by the last build still describe the frame on screen, and
            // the caret deadline it armed is still correct.
            return;
        }

        // Read the caret's damage state from the frame that was just built.
        // This has to happen here, on the same frame: both answers are
        // *transition* queries, valid only between `optics_ui_end` and the next
        // `optics_ui_begin`, and damage assessment runs after the build but before
        // draw time.
        //
        // `as_raw` is the binding's documented escape hatch: `optics-ui` exposes
        // no accessor for these queries yet, and modelling a blink host-side is
        // precisely what Optics ADR-0151 forbids — two clocks in one system
        // drift, and the host cannot know which phase actually reached the
        // display.
        self.caret = CaretBlink {
            flip_pending: self.ui.caret_flip_pending(),
            clock_live: self.ui.caret_clock_live(),
        };
        // A live clock owes the next tick (ADR-0151), and only a live clock
        // does: `None` releases the deadline the moment no caret is focused,
        // which is how a settled desktop reaches quiescence instead of waking
        // four times a second forever.
        self.caret_tick_at = self
            .caret
            .clock_live
            .then(|| std::time::Instant::now() + CARET_TICK_INTERVAL);
    }

    /// Whether a scene is built and awaiting [`Shell::submit`]. Test and
    /// diagnostic seam for the `prepare_frame` → `submit` split.
    #[doc(hidden)]
    pub fn has_pending_scene(&self) -> bool {
        self.pending_scene.is_some()
    }

    /// Whether any participating component completely occludes the desktop
    /// scene with an opaque full-output canvas this frame.
    pub fn occludes_desktop(&self) -> bool {
        let modal_active = self
            .components
            .iter()
            .any(|component| component.modal_active());
        let reel_active = self.reel_active();
        let exclusive_presentation_active = self.exclusive_presentation_active();
        self.components
            .iter()
            .filter(|component| {
                participates_in_shell_pass(
                    component.as_ref(),
                    self.aperture_freeze,
                    modal_active,
                    reel_active,
                    exclusive_presentation_active,
                )
            })
            .any(|component| component.occludes_desktop())
    }

    /// Whether any modal or exclusive presentation surface is currently active.
    pub fn modal_or_exclusive_active(&self) -> bool {
        self.aperture_freeze
            || self.reel_active()
            || self.exclusive_presentation_active()
            || self
                .components
                .iter()
                .any(|component| component.modal_active())
    }

    /// Aggregate every component's resting minimize-flight targets (the
    /// dock's tile icons), in output coordinates. The main loop pushes these
    /// into the server each frame so even a client-initiated minimize
    /// animates toward the real icon instead of a hardcoded point.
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
    /// at full strength this frame, so no desktop pixel can survive it.
    ///
    /// The compositor consumes this to skip the base desktop pass. A cover
    /// mid-fade is *not* opaque: its body is still draining, so the desktop
    /// beneath it is visible and must be drawn.
    pub fn opaque_cover_active(&self) -> bool {
        let modal_active = self
            .components
            .iter()
            .any(|component| component.modal_active());
        let reel_active = self.reel_active();
        let exclusive_presentation_active = self.exclusive_presentation_active();
        self.components
            .iter()
            .filter(|component| {
                participates_in_shell_pass(
                    component.as_ref(),
                    self.aperture_freeze,
                    modal_active,
                    reel_active,
                    exclusive_presentation_active,
                )
            })
            .any(|component| component.paints_opaque_cover() && component.cover_opacity() >= 0.999)
    }

    /// Draw the scene `prepare_frame` built onto `canvas`.
    ///
    /// This is the half of a frame that must run inside an open canvas pass.
    /// All of the building — and therefore every state mutation — happened
    /// earlier, so this performs no layout and touches no chrome state. It
    /// takes exactly the `pending_scene` `prepare_frame` stored; calling it
    /// twice in one frame draws once and then nothing.
    ///
    /// # Safety
    /// `canvas` must be a live `optics_gfx_canvas` (from `optics_gfx::Canvas::as_raw`)
    /// whose pass is currently open for drawing and whose target outlives the
    /// call. It must outlive every `Snapshot` this `Shell` has produced.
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
        // The scene to draw: this frame's build when there is one, else the
        // last scene that built successfully (ADR-0223). A failed build leaves
        // `pending_scene` empty, and drawing nothing would take the dock — the
        // user's means of recovery — off the screen. Slightly stale chrome is
        // strictly better than no chrome.
        let Some(scene) = self
            .pending_scene
            .as_ref()
            .or(self.last_good_scene.as_ref())
        else {
            // Nothing has ever been built (no participating chrome). Draw
            // nothing: the pass keeps the desktop it already holds.
            return Ok(());
        };
        // SAFETY: `canvas` is the caller's live `optics_gfx_canvas`, open for
        // drawing; the snapshot borrows only its own display list.
        unsafe { scene.draw(canvas, offset) }?;
        self.activate_scene()
    }

    /// Publish the built scene for input. A host that has verified an empty
    /// repaint can keep its presented pixels and still adopt new hit regions.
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

    /// Build this frame's chrome scene without drawing it.
    ///
    /// Runs the optics-ui frame and captures the resulting snapshot into
    /// [`Shell::pending_scene`], so [`Shell::chrome_damage_regions`] can report the
    /// real damage footprint (ADR-0203) and [`Shell::submit`] can draw it later
    /// inside a canvas pass. Every state mutation of a frame happens here.
    unsafe fn build_scene(&mut self, input: &Input) -> Result<(), ShellError> {
        {
            let windows = &self.windows;
            let workspaces = &self.workspaces;
            let i18n = &self.i18n;
            let events = &mut self.events;
            let components = &mut self.components;
            let freeze = self.aperture_freeze;
            let modal_active = components.iter().any(|component| component.modal_active());
            let reel_active = components.iter().any(|component| component.reel_active());
            let exclusive_presentation_active = components
                .iter()
                .any(|component| component.exclusive_presentation_active());
            let modal_reserved = components
                .iter()
                .filter(|component| component.persistent_decoration())
                .filter(|component| {
                    participates_in_shell_pass(
                        component.as_ref(),
                        freeze,
                        modal_active,
                        reel_active,
                        exclusive_presentation_active,
                    )
                })
                .fold(Reserved::default(), |mut total, component| {
                    let edge = component.reserved();
                    total.top += edge.top;
                    total.bottom += edge.bottom;
                    total.left += edge.left;
                    total.right += edge.right;
                    total
                });
            // Immersive modal surfaces (Pivot, Control Center, Vista, Reel)
            // own the whole output: persistent decorations floating inside the field
            // hide or shed their transient popovers.
            let immersive_active = modal_active
                || reel_active
                || self.immersive_elsewhere
                || components.iter().any(|component| {
                    component.pivot_active() || component.sheet_active() || component.vista_active()
                });
            let dock_expanded = self.dock_expanded_elsewhere
                || components.iter().any(|component| component.dock_expanded());
            for component in components.iter_mut() {
                component.update(ChromeUpdate::ModalReserved(modal_reserved));
                component.update(ChromeUpdate::LauncherActive(immersive_active));
                component.update(ChromeUpdate::DockExpanded(dock_expanded));
            }
            let ui = &mut self.ui;
            let mut draw = |input: &Input, events: &mut ChromeEvents| {
                let ((), bodies) = tessera_design::materials::record_backdrop_bodies(|| {
                    ui.frame(input, |f| {
                        for component in components.iter_mut() {
                            if participates_in_shell_pass(
                                component.as_ref(),
                                freeze,
                                modal_active,
                                reel_active,
                                exclusive_presentation_active,
                            ) {
                                component.render(f, input, windows, workspaces, i18n, events);
                            }
                        }
                    });
                });
                bodies
            };
            let mut backdrop_bodies = draw(input, events);
            // Navigation can change the active page while building it. Replay
            // once with the same pointer state but no extra elapsed time or
            // input edges. Only the presented pass contributes backdrop bodies.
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
            // An in-sheet bell press can switch to history during render.
            if immersive_active {
                self.dismiss_banners_in_history();
            }
            let snapshot = std::rc::Rc::new(scene::Scene::capture(&mut self.ui)?);
            self.backdrop_bodies = backdrop_bodies;
            // Retain the scene that is about to be presented so a later failed
            // build can fall back to it (ADR-0223). `Snapshot` is refcounted,
            // so this is a retain, not a copy of the display list.
            self.last_good_scene = Some(std::rc::Rc::clone(&snapshot));
            self.build_retry_at = None;
            self.pending_scene = Some(snapshot);
            self.dirty = false;
            Ok(())
        }
    }

    /// Take the one-shot "a component changed its own presentation structure"
    /// report from the last scene build.
    ///
    /// Consumed by damage assessment so a popup that opened or closed without an
    /// animation still repaints its footprint on this frame. Reading clears it:
    /// the rebuild it asks for has already happened, so re-reporting it would
    /// keep the frame loop awake forever.
    pub fn take_scene_changed(&mut self) -> bool {
        std::mem::take(&mut self.events.scene_changed)
    }
}

#[cfg(test)]
mod tests;

/// Application discovery and the icon cache (ADR-0297).
#[cfg(feature = "app-catalog")]
pub mod catalog;
pub mod component;
pub mod components;

pub mod widgets;

pub mod layout;

#[cfg(feature = "chrome-tray")]
pub mod tray;

mod shell_commands;
mod shell_queries;
