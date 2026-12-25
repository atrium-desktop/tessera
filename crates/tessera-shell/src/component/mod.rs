//! The Chrome contract for Tessera (ADR-0021, ADR-0349).
//!
//! This module is the pure, component-agnostic seam between the shell's chrome
//! host ([`crate::Shell`]) and every chrome component surface. It contains:
//!
//! 1. The [`Chrome`] component trait — generalized presentation roles,
//!    compositing/damage/input queries, and per-frame rendering. Component-
//!    specific commands and outputs stay on the concrete component types via
//!    typed accessors (`Shell::component::<T>()` / `with_component_mut::<T>()`).
//! 2. The host-owned types that flow across the seam: snapshot updates
//!    ([`ChromeUpdate`]), universal broadcast commands ([`ChromeCommand`]), the
//!    shared interaction sink ([`ChromeEvents`]), and [`AppCatalog`].
//! 3. Shared chrome declaration geometry: popup placement and text utilities.
//!
//! # Boundary
//!
//! The contract is `#![forbid(unsafe_code)]`, stateless, and knows nothing
//! about individual chrome components. Adding a new component crate requires
//! zero changes here.

#![forbid(unsafe_code)]

pub mod popup;
mod text;

pub use popup::{
    POPUP_GAP, POPUP_MARGIN, PopupSide, place_popup, place_popup_side, place_popup_side_with_gap,
};
pub use text::{ellipsize, fit_line, truncate, window_title};

/// Localization vocabulary carried across the chrome contract.
pub use tessera_i18n::{Localizer, Message};

pub use tessera_desktop::settings::SettingsAction;
pub use tessera_desktop::system::ResourceStats;
pub use tessera_desktop::system::SystemAction;
pub use tessera_desktop::system::SystemStatus;

use std::any::Any;
use std::collections::HashMap;
use std::os::raw::c_void;

use optics_ui::{Frame, Rect};
use tessera_authority::interaction_domain::InteractionDomainSnapshot;
use tessera_desktop::app::{ApplicationTarget, BuiltInApplication, Entry};
use tessera_desktop::window::Window;
use tessera_desktop::workspace::WorkspaceSnapshot;

/// Re-export so callers can construct input snapshots without depending on
/// `optics-ui` directly.
pub use optics_ui::Input;

/// Safe-area inset from the output's top and right edges for transient chrome
/// that hugs a corner — the notification toast stack and anchored sheets.
pub const SCREEN_CORNER_INSET: f32 = 12.0;

/// Edge space a chrome component reserves; tiled windows avoid it. Summed
/// across components by [`crate::Shell::reserved`] and subtracted from the
/// tiling work-area so tiles do not render under the dock or panels.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Reserved {
    pub top: i32,
    pub bottom: i32,
    pub left: i32,
    pub right: i32,
}

impl Reserved {
    /// Shrink `rect` by these margins, clamped so size never goes negative.
    pub fn inset(self, r: tessera_primitives::Rect) -> tessera_primitives::Rect {
        tessera_primitives::Rect {
            origin: tessera_primitives::Point {
                x: r.origin.x + self.left,
                y: r.origin.y + self.top,
            },
            size: tessera_primitives::Size {
                w: (r.size.w - self.left - self.right).max(0),
                h: (r.size.h - self.top - self.bottom).max(0),
            },
        }
    }
}

/// Icon-set keys for the dock's application launcher tile in dark and light appearances.
pub const LAUNCHER_ICON_DARK_KEY: &str = "__tessera_launcher_icon_dark__";
pub const LAUNCHER_ICON_LIGHT_KEY: &str = "__tessera_launcher_icon_light__";

/// Decoded icon texture handles shared with chrome components.
///
/// The textures are owned by the host's icon cache (`tessera-shell-catalog`);
/// an `IconSet` is a map of borrowed raw `optics_gfx_image` pointers keyed by
/// every lowercase id an application may run as. The owner must keep the
/// textures alive until it has pushed a replacement catalog via
/// [`crate::Shell::set_app_catalog`].
#[derive(Clone, Default)]
pub struct IconSet {
    map: HashMap<String, *mut c_void>,
    default_icon: Option<*mut c_void>,
}

impl IconSet {
    /// Wrap a raw handle map (`app_id` → borrowed `optics_gfx_image` pointer).
    pub fn from_raw(map: HashMap<String, *mut c_void>) -> IconSet {
        IconSet {
            map,
            default_icon: None,
        }
    }

    /// Wrap a raw handle map with a fallback default icon texture.
    pub fn from_raw_with_default(
        map: HashMap<String, *mut c_void>,
        default_icon: Option<*mut c_void>,
    ) -> IconSet {
        IconSet { map, default_icon }
    }

    /// The borrowed texture handle filed under `key`, if any.
    pub fn get(&self, key: &str) -> Option<*mut c_void> {
        self.map.get(key).copied()
    }

    /// Resolve desktop-file identifiers and their application aliases.
    pub fn for_app(&self, id: &str) -> Option<*mut c_void> {
        let key = id.trim().to_ascii_lowercase();
        // A runtime ID can itself end in ".desktop" (org.telegram.desktop).
        // Only interpret it as a filename after checking the full ID.
        self.get(&key).or_else(|| {
            let stem = key.strip_suffix(".desktop");
            stem.and_then(|id| self.get(id)).or_else(|| {
                let (_, short) = stem.unwrap_or(&key).rsplit_once('.')?;
                self.get(short)
            })
        })
    }

    /// The fallback default icon texture handle, if any.
    pub fn default_icon(&self) -> Option<*mut c_void> {
        self.default_icon
    }

    /// Look up an icon by key, falling back to the default icon when absent.
    pub fn get_or_default(&self, key: &str) -> Option<*mut c_void> {
        self.get(key).or(self.default_icon)
    }
}

/// One immutable snapshot of the host application catalog pushed to chrome.
#[derive(Clone, Default)]
pub struct AppCatalog {
    /// Every launchable entry: enumerated XDG applications plus
    /// compositor-owned built-ins.
    pub apps: Vec<Entry>,
    /// The user's pinned favorites, resolved against `apps` by the host.
    pub pinned: Vec<Entry>,
    /// Decoded icons keyed by every id an entry might run as.
    pub icons: IconSet,
    /// The dock's configured screen edge from `[dock] position`.
    pub position: tessera_desktop::dock::DockPosition,
}

/// Dock-pin mutation carried between the application catalog and dock menus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PinAction {
    Pin(String),
    Unpin(String),
}

/// Cursor shapes chrome can request from the host. Values deliberately mirror
/// `wp_cursor_shape_device_v1.shape`, so the executable can pass them through
/// without maintaining a second translation table.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum CursorShape {
    #[default]
    Default = 1,
    Pointer = 4,
    Crosshair = 8,
    Text = 9,
    NotAllowed = 15,
    Grab = 16,
    Grabbing = 17,
    ResizeEw = 26,
    ResizeNs = 27,
}

impl CursorShape {
    /// Map an optics-ui immediate-mode UI cursor hint to the corresponding Wayland cursor shape.
    pub fn from_hint(hint: optics_ui::CursorHint) -> Option<Self> {
        match hint {
            optics_ui::CursorHint::Default => None,
            optics_ui::CursorHint::Pointer => Some(Self::Pointer),
            optics_ui::CursorHint::Text => Some(Self::Text),
            optics_ui::CursorHint::ResizeNs => Some(Self::ResizeNs),
            optics_ui::CursorHint::ResizeEw => Some(Self::ResizeEw),
            optics_ui::CursorHint::Grab => Some(Self::Grab),
            optics_ui::CursorHint::Grabbing => Some(Self::Grabbing),
        }
    }
}

/// One ordered window-management action emitted by chrome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowAction {
    /// Focus and raise a window; focusing a minimized window restores it.
    Focus(tessera_desktop::window::WindowId),
    /// Hide a window while keeping its client and buffers alive.
    Minimize(tessera_desktop::window::WindowId),
    /// Set or clear compositor-managed maximization.
    SetMaximized(tessera_desktop::window::WindowId, bool),
    /// Set or clear the compositor-internal always-on-top flag.
    SetAlwaysOnTop(tessera_desktop::window::WindowId, bool),
    /// Ask a client to close one of its toplevels gracefully.
    Close(tessera_desktop::window::WindowId),
}

/// Cross-cutting interaction intents chrome components emit during a frame.
///
/// Only intents shared across multiple surfaces or consumed directly by
/// [`crate::Shell`] live here. Component-specific results live on the concrete
/// component structs and are drained via [`crate::Shell::component_mut`].
#[derive(Debug, Default)]
pub struct ChromeEvents {
    /// A component changed its own presentation state in a way no host-owned
    /// snapshot describes (e.g., a transient popup opening or closing without
    /// animation).
    pub scene_changed: bool,
    /// A component mutated its active navigation page during `render` and
    /// needs one neutral follow-up build pass in the same frame.
    pub immediate_rebuild: bool,
    /// Request to lock the session immediately.
    pub lock: bool,
    /// Window id a component asked to focus/activate.
    pub clicked: Option<tessera_desktop::window::WindowId>,
    /// Ordered window actions emitted by menus or chrome surfaces.
    pub window_actions: Vec<WindowAction>,
    /// A desktop entry the chrome asked to launch.
    pub spawn: Option<Entry>,
    /// A trusted compositor-owned application to present.
    pub open_builtin: Option<BuiltInApplication>,
    /// Text to copy to the system clipboard.
    pub clipboard_copy: Option<String>,
    /// Notification ids dismissed this frame, in order.
    pub dismissed_notifications: Vec<u64>,
    /// Ordered host-system mutations requested by chrome.
    pub system_actions: Vec<SystemAction>,
    /// Persistent-settings mutations requested by chrome; the `Option` is the
    /// expected snapshot revision for optimistic concurrency.
    pub settings_actions: Vec<(Option<u64>, tessera_desktop::settings::SettingsAction)>,
}

impl ChromeEvents {
    /// Activate one catalog entry through its declared target.
    pub fn activate_entry(&mut self, entry: Entry) {
        match entry.target {
            ApplicationTarget::External => self.spawn = Some(entry),
            ApplicationTarget::BuiltIn(app) => self.open_builtin = Some(app),
        }
    }
}

/// Universal lifecycle broadcast delivered to every registered [`Chrome`]
/// component. Component-specific commands go straight to the concrete type via
/// [`crate::Shell::with_component_mut`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChromeCommand {
    /// Force every active high-priority modal overlay to its safe-negative
    /// exit (the compositor panic chord, `Ctrl+Alt+Escape`).
    DismissModal,
    /// Close any open immersive surface (launcher, sheets, overview) when
    /// another exclusive or immersive surface takes ownership of the output.
    CloseImmersive,
}

/// Borrowed host snapshot or presentation-policy update.
///
/// Components that retain an update clone only the variant they consume.
#[derive(Clone, Copy)]
pub enum ChromeUpdate<'a> {
    DesktopControl(bool),
    SystemStatus(&'a SystemStatus),
    /// One notification was just posted (ADR-0297). Transient presenters
    /// react to it; the retention history is a separate snapshot.
    Notification(&'a tessera_desktop::notify::Notification),
    ResourceStats(&'a ResourceStats),
    InteractionDomains(&'a InteractionDomainSnapshot),
    AppCatalog(&'a AppCatalog),
    Windows {
        windows: &'a [Window],
        /// Whether the new snapshot can change anything a chrome surface
        /// paints: the set itself, identity, focus, modality, attention, or
        /// content type.
        identity_changed: bool,
        /// Whether the *set* changed (a window mapped, unmapped, or changed
        /// stacking role).
        membership_changed: bool,
    },
    /// Every mapped toplevel across all workspaces.
    AllWindows {
        windows: &'a [Window],
        identity_changed: bool,
        membership_changed: bool,
    },
    /// Device-pixel (HiDPI) scale of the output the chrome renders on.
    Scale(f32),
    /// The server-resolved space use of the presentation domain (ADR-0183).
    SpaceUse(tessera_desktop::window::SpaceUse),
    /// The shell-wide design snapshot for the resolved desktop appearance.
    Appearance(&'a tessera_design::Design),
    /// The persistent-settings snapshot.
    Settings(&'a tessera_desktop::settings::SettingsSnapshot),
    ReducedMotion(bool),
    ModalReserved(Reserved),
    /// Whether an immersive modal surface currently owns the output: persistent
    /// decorations floating inside its field hide or shed transient popovers.
    ImmersiveActive(bool),
    /// The retained notification history is visible; discard transient banners.
    DismissBanners,
    /// Resolved adaptive Hot Zone policy (ADR-0254).
    HotZones(&'a tessera_desktop::hot_zone::HotZonePolicy),
    /// Whether edge chrome (the dock) is expanded on its edge so edge Hot Zones
    /// stand down.
    DockExpanded(bool),
}

/// Pass-participation exclusivity of a [`Chrome`] surface for the current frame.
///
/// Higher tiers suppress lower tiers during scene building and input routing:
/// - [`None`](Self::None): ordinary chrome (suppressed by `Modal` unless
///   [`Chrome::visible_during_modal`] is true).
/// - [`Modal`](Self::Modal): ordinary modal overlay (sheets, launcher, overview);
///   preserves persistent decorations.
/// - [`Exclusive`](Self::Exclusive): high-priority modal barrier (consent prompts,
///   low-battery alert); suppresses persistent decorations as well.
/// - [`Superseding`](Self::Superseding): top-band presentation (`Reel`) that
///   temporarily supersedes even exclusive barriers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum ChromeExclusivity {
    #[default]
    None,
    Modal,
    Exclusive,
    Superseding,
}

/// Explicit stacking band (`z-order`) for compositor and shell [`Chrome`]
/// components (ADR-0314).
///
/// [`crate::Shell::add`] inserts components stably by ascending `ChromeLayer`,
/// so visual painting (bottom-to-top) and topmost input ownership
/// (top-to-bottom) follow this contract rather than `Shell::add` call order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum ChromeLayer {
    /// Per-window trusted guard over Agent-controlled read-only mirrors.
    WindowGuard,
    /// Non-interactive trusted feedback for Agent / workspace activity.
    AmbientFeedback,
    /// Persistent desktop chrome (Dock, Skylight HUD, Hot Zones, toasts).
    #[default]
    Decoration,
    /// Live full-output screen annotation glass above ordinary desktop chrome.
    Ink,
    /// Interactive modal overlays, sheets, launchers, and consent prompts.
    Modal,
    /// Exclusive full-output presentations (Reel, Aperture).
    Exclusive,
    /// Highest-trust always-on capture indicator (ADR-0313); never occluded.
    Privacy,
}

/// One pluggable chrome surface hosted by [`crate::Shell`].
///
/// A component renders itself for one frame from the shared snapshots and
/// input, drawing through `frame` and pushing cross-cutting intents into `out`.
/// Component-specific state, commands, and outputs live on the concrete struct
/// and are accessed via [`crate::Shell::component`] and
/// [`crate::Shell::with_component_mut`].
pub trait Chrome: Any {
    /// Stacking band (`z-order`) this component belongs to (ADR-0314).
    fn layer(&self) -> ChromeLayer {
        ChromeLayer::Decoration
    }

    /// Draw the component for this frame inside the core's `Ui::frame` envelope.
    fn render(
        &mut self,
        frame: &mut Frame,
        input: &Input,
        windows: &[Window],
        workspaces: &WorkspaceSnapshot,
        i18n: &Localizer,
        out: &mut ChromeEvents,
    );

    /// Whether this component currently captures new key sequences.
    fn captures_keyboard(&self) -> bool {
        false
    }

    /// Only a focused text editor opts in to IME.
    fn text_input_state(&self) -> Option<tessera_primitives::input::TextInputState> {
        None
    }

    /// Receive one completed IME transaction at the current text focus.
    fn edit_text(&mut self, _edit: crate::widgets::text_field::TextEdit, _out: &mut ChromeEvents) {}

    /// Handle one resolved key event while [`Chrome::captures_keyboard`] is true.
    fn key_char(&mut self, _kc: &tessera_primitives::input::KeyChar, _out: &mut ChromeEvents) {}

    /// Receive a universal host lifecycle broadcast.
    fn command(&mut self, _command: ChromeCommand, _out: &mut ChromeEvents) {}

    /// Receive a host-owned snapshot or presentation-policy update.
    fn update(&mut self, _update: ChromeUpdate<'_>) {}

    /// Whether this component owns pointer input at `(x, y)` in logical output pixels.
    fn captures_pointer(
        &self,
        _x: f32,
        _y: f32,
        _display: (f32, f32),
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
    ) -> bool {
        false
    }

    /// The output-logical rectangles where this component takes the pointer
    /// (the shell panel's input region, ADR-0297).
    fn input_region(
        &self,
        _display: (f32, f32),
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
    ) -> Vec<Rect> {
        Vec::new()
    }

    /// Whether this component temporarily owns the chrome presentation band as
    /// a modal overlay.
    fn modal_active(&self) -> bool {
        false
    }

    /// Whether this component temporarily owns the complete chrome band,
    /// suppressing even persistent decorations (e.g., consent barriers).
    fn exclusive_presentation_active(&self) -> bool {
        false
    }

    /// Pass-participation exclusivity tier for this frame.
    ///
    /// Defaults to [`ChromeExclusivity::Exclusive`] when
    /// [`Chrome::exclusive_presentation_active`] is true,
    /// [`ChromeExclusivity::Modal`] when [`Chrome::modal_active`] is true,
    /// and [`ChromeExclusivity::None`] otherwise. Top-band switchers (`Reel`)
    /// override this to return [`ChromeExclusivity::Superseding`] while open.
    fn exclusivity(&self) -> ChromeExclusivity {
        if self.exclusive_presentation_active() {
            ChromeExclusivity::Exclusive
        } else if self.modal_active() {
            ChromeExclusivity::Modal
        } else {
            ChromeExclusivity::None
        }
    }

    /// Whether this component owns the screen during a held display freeze
    /// (e.g., Aperture). While [`crate::Shell::aperture_freeze`] is held, only
    /// privacy indicators and freeze-exclusive surfaces participate.
    fn freeze_exclusive_active(&self) -> bool {
        false
    }

    /// Whether this component is part of the persistent desktop decoration layer.
    fn persistent_decoration(&self) -> bool {
        false
    }

    /// Whether this component remains visible and interactive while another
    /// component is modal.
    fn visible_during_modal(&self) -> bool {
        self.persistent_decoration()
    }

    /// Whether this component is an always-on privacy indicator (ADR-0313).
    fn privacy_indicator(&self) -> bool {
        false
    }

    /// Whether this component currently presents an immersive full-output
    /// surface (launcher, sheet, overview) that stands down edge chrome and
    /// floating decorations.
    fn immersive_active(&self) -> bool {
        false
    }

    /// Whether this component currently occupies its screen edge such that
    /// matching edge Hot Zones should stand down (e.g., an expanded dock).
    fn suppresses_edge_hot_zones(&self) -> bool {
        false
    }

    /// Whether this component is currently displaying retained notification
    /// history so transient notification banners should be suppressed.
    fn suppresses_notification_banners(&self) -> bool {
        false
    }

    /// Whether this component currently renders textures borrowed from the
    /// host's [`AppCatalog`] icon cache (used to gate catalog repaints).
    fn uses_app_catalog(&self) -> bool {
        false
    }

    /// Whether plain window-placement updates (without identity or membership
    /// changes) invalidate this component's scene (e.g., an active overview).
    fn invalidates_on_window_move(&self) -> bool {
        false
    }

    /// Resting tile-icon rectangles for running windows, in output coordinates
    /// — the compositor's minimize-animation flight targets (ADR-0029).
    fn minimize_targets(
        &self,
        _display: (f32, f32),
        _out: &mut Vec<(tessera_desktop::window::WindowId, tessera_primitives::Rect)>,
    ) {
    }

    /// Cursor shape to use while this component owns the pointer at `(x, y)`.
    fn cursor_shape_at(
        &self,
        _x: f32,
        _y: f32,
        _display: (f32, f32),
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
    ) -> Option<CursorShape> {
        None
    }

    /// Declarative Hot Zone mounting capability advertised by this component (ADR-0254).
    fn hot_zone_capability(&self) -> Option<tessera_desktop::hot_zone::HotZoneCapability> {
        None
    }

    /// Advance animation clocks and geometry prepass before damage and cover
    /// declarations are resolved for this frame (ADR-0171, ADR-0178).
    fn prepare_frame(
        &mut self,
        _input: &Input,
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
    ) {
    }

    /// Whether this component's rendered surface completely occludes the
    /// underlying desktop wallpaper and client windows at full opacity.
    fn occludes_desktop(&self) -> bool {
        false
    }

    /// Edge space this component reserves; tiled windows avoid it (ADR-0024).
    fn reserved(&self) -> Reserved {
        Reserved::default()
    }

    /// Whether this component has a multi-frame animation in flight.
    fn anim_pending(&self) -> bool {
        false
    }

    /// Whether this component owes a bounded damage-repair frame (ADR-0227).
    fn damage_pending(&self) -> bool {
        false
    }

    /// The output-logical regions this component's paint touches this frame.
    fn damage_regions(&self, _windows: &[Window], _display: (f32, f32)) -> Option<Vec<Rect>> {
        None
    }

    /// Encloses every currently visible pixel, including stationary content
    /// and effect halos.
    fn painted_regions(&self, _windows: &[Window], _display: (f32, f32)) -> Option<Vec<Rect>> {
        None
    }

    /// The output-logical regions a pointer move to `(x, y)` can repaint.
    fn pointer_damage_regions(
        &self,
        _x: f32,
        _y: f32,
        _display: (f32, f32),
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
    ) -> Option<Vec<Rect>> {
        None
    }

    /// Whether this component would draw visible pixels in the next frame.
    /// Deliberately has no default so every surface explicitly states its idle
    /// scanout contract.
    fn requires_composition(&self) -> bool;

    /// Stable diagnostic name used when this component blocks direct scanout.
    fn chrome_name(&self) -> &'static str {
        short_type_name(std::any::type_name::<Self>())
    }

    /// Exact time until this component next needs a frame without animating.
    fn animation_deadline_in(&self) -> Option<std::time::Duration> {
        None
    }

    /// Whether this component paints a full-output opaque cover.
    fn paints_opaque_cover(&self) -> bool {
        false
    }

    /// Opacity of [`Chrome::paints_opaque_cover`] this frame, `[0, 1]`.
    fn cover_opacity(&self) -> f32 {
        0.0
    }
}

/// Exact compositor-owned output requirements for primary-plane policy.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CompositionRequirements {
    /// At least one eligible chrome component would draw visible pixels.
    pub visible_pixels: bool,
    /// The first participating component, in registration order, that set
    /// `visible_pixels`.
    pub blocker: Option<&'static str>,
    /// How many participating components set `visible_pixels`.
    pub blocker_count: usize,
}

/// The whole output as an input region while `active`, else none.
#[must_use]
pub fn full_output_region(active: bool, display: (f32, f32)) -> Vec<Rect> {
    if active {
        vec![Rect {
            x: 0.0,
            y: 0.0,
            w: display.0.max(0.0),
            h: display.1.max(0.0),
        }]
    } else {
        Vec::new()
    }
}

/// The last path segment of a `type_name`, keeping generic arguments intact.
pub(crate) fn short_type_name(full: &'static str) -> &'static str {
    let base = full.split('<').next().unwrap_or(full);
    match base.rfind("::") {
        Some(index) => &full[index + 2..],
        None => full,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn modal_scrim_paints_the_whole_output_at_the_veil_tone() {
        for design in [
            tessera_design::Design::dark(),
            tessera_design::Design::light(),
        ] {
            let material = tessera_design::materials::modal_scrim(&design, 1.0);
            assert_eq!(material.bg, design.colors.modal_scrim);
            assert_eq!(
                material.corner_radii.tl, 0.0,
                "a full-output veil has no corners"
            );
            assert_eq!(material.border_width, 0.0);
            assert_eq!(material.padding, optics_ui::Insets::ZERO);
            let veil = material.bg.components().3;
            assert!(veil > 0, "the veil carries a visible wash");
            assert!(
                material_alpha_at(&design, 0.5) < veil,
                "the veil follows the cover's fade"
            );
        }
    }

    fn material_alpha_at(design: &tessera_design::Design, opacity: f32) -> u8 {
        tessera_design::materials::modal_scrim(design, opacity)
            .bg
            .components()
            .3
    }
}
