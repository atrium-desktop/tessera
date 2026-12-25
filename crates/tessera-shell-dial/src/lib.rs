//! Dial (Super+S) and Echo (Super+N) share a modal
//! input grab and resolve placement from their edge bindings. Only one sheet is visible at a time.
//! Switching clears transient controls and releases discovery sessions.
//!
//! Persistent settings are not edited here. They belong to the Settings
//! application (`tessera-settings`), which the header's gear opens; the sheet
//! only toggles the color scheme, because that is a daily control rather than
//! configuration.
//!
//! Scope (ADR-0115): the sheet is the display-and-control surface for
//! desktop-computer behavior — sound, displays, network and Bluetooth, power,
//! the session, notifications, the tray, and the user's persona. Compositor
//! mechanism (window-tree internals, IPC state, introspection) stays in the CLI
//! and MCP.
//!
//! The component owns presentation and interaction state only. Snapshots
//! arrive through the `Chrome` trait; intents leave through `ChromeEvents` and
//! the shared tray command channel.

use std::ffi::c_void;
use std::sync::{Arc, Mutex};

use optics_ui::{Align, Color, Frame, Input, LayoutOpts, Rect};
use tessera_avatar::persona::{
    DefaultPortraitPalette, Portrait, PortraitConfig, PortraitWatcher, Profile,
};
use tessera_design::motion::{EXPAND, FEEDBACK, SLIDE, SWITCH};
use tessera_design::tokens::TypeScale;
use tessera_design::{AvatarRole, Design, DialColors, SurfaceRole, materials, themes};
use tessera_desktop::hot_zone::{SheetAnchor, SheetAnchors};
use tessera_desktop::notify::NotificationQueue;
use tessera_shell::component::{
    Chrome, ChromeCommand, ChromeEvents, ChromeUpdate, IconSet, Localizer, Message, PopupSide,
    Reserved, SystemAction, SystemStatus, ellipsize, place_popup_side, truncate,
};
use tessera_shell::sheet::{HEADER_BUTTON, SheetLayout, display_label, sheet_layout};
use tessera_shell::widgets::motion::Spring;
use tessera_shell::widgets::tiered::TieredIndicator;
use tessera_shell_echo::Echo;

use tessera_desktop::settings::DesktopPreferences;
use tessera_desktop::window::Window;
use tessera_desktop::workspace::WorkspaceSnapshot;
use tessera_primitives::input::KeyChar;

pub mod tray;
use crate::tray::{MenuNode, MenuState, TrayCommand, TrayHandle, TrayProjection};

mod artwork;
mod layout;
mod mpris;
mod rendering;
mod scan;
mod tray_shelf;

use mpris::{MediaCommand, MediaHandle};
use rendering::*;

#[cfg(test)]
mod tests;

// ---- controls card rhythm -------------------------------------------------

/// The persona header row.
const HEADER_H: f32 = 48.0;
/// The session strip the power button discloses under the header.
const SESSION_STRIP_H: f32 = 40.0;
/// One tile row in the toggle grid.
const TILE_H: f32 = 58.0;
const TILE_GAP: f32 = 8.0;
/// One inline level row, including the pointer target around the track.
const FADER_H: f32 = 40.0;
const FADER_PAD: f32 = 4.0;
/// Both the scroll budget and media card use this exact row geometry.
const MEDIA_PAD: f32 = 12.0;
const MEDIA_ART: f32 = 48.0;
const MEDIA_GAP: f32 = 8.0;
const MEDIA_PLAY: f32 = 40.0;
const MEDIA_H: f32 = MEDIA_PAD * 2.0 + MEDIA_ART + MEDIA_GAP + MEDIA_PLAY;
/// One tray cell: the hover plate / hit area around the icon. A pager chevron
/// is the same size, so turning a page never demands more precision than
/// pressing the icon beside it (ADR-0221).
const TRAY_CELL: f32 = 40.0;
/// The SNI glyph itself, centered in the cell.
const TRAY_ICON: f32 = 22.0;
/// Horizontal rhythm between tray slots (ADR-0221).
const TRAY_GAP: f32 = 4.0;
/// Inset between the tray capsule and its icons.
const TRAY_PAD: f32 = 6.0;
/// The tray row: one cell plus the capsule's inset.
const TRAY_ROW_H: f32 = TRAY_CELL + TRAY_PAD * 2.0;
/// Space a scrolling column leaves for its scrollbar.
const SCROLL_GUTTER: f32 = 12.0;

/// Header avatar base diameter.
const AVATAR_SIZE: f32 = 40.0;
/// Outer halo ring diameter around the header avatar.
const AVATAR_RING_SIZE: f32 = AVATAR_SIZE + 6.0;
/// Stroke width of the header avatar's outer halo ring.
const AVATAR_RING_STROKE: f32 = 1.0;
/// Square footprint reserved for the avatar and its outer ring, including
/// stroke/AA clearance on all sides so the ring never clips against the
/// controls card's inner clip boundary (`HEADER_H`).
const AVATAR_SLOT: f32 = AVATAR_RING_SIZE + AVATAR_RING_STROKE * 2.0;

// dbusmenu popover geometry. Placement follows the shared shell popup policy.
const MENU_WIDTH: f32 = 236.0;
const MENU_PAD: f32 = 7.0;
const MENU_ROW_HEIGHT: f32 = 28.0;
const MENU_HEADER_HEIGHT: f32 = 23.0;
const MENU_SEP_GAP: f32 = 4.0;
const MENU_SEPARATOR_HEIGHT: f32 = MENU_SEP_GAP * 2.0 + 1.0;

/// Horizontal drill-in / drill-out travel when switching pages inside the card.
const PAGE_SLIDE_PX: f32 = 18.0;
/// Normalized `page_reveal` progress at which the outgoing page finishes fading out.
const PAGE_OUTGOING_END: f32 = 0.55;
/// Normalized `page_reveal` progress at which the incoming page reaches full opacity.
const PAGE_INCOMING_FULL: f32 = 0.72;
/// Frames the sheet keeps reporting its footprint after its reveal settles
/// (ADR-0227): every swapchain ring slot must repaint the pixels the cards
/// covered or uncovered. One more than `OPTICS_GFX_MAX_FRAMES_IN_FLIGHT` (3).
const RETIRE_FRAMES: u8 = 4;
/// Delay before a hovered icon button's tooltip starts to appear.
const TOOLTIP_DELAY: f32 = 0.45;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sheet {
    Controls,
    Echo,
}

/// What the controls card shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Page {
    Main,
    Wifi,
    Bluetooth,
    Sound,
    Microphone,
    Profiles,
    Cast,
}

/// An icon-only control whose name is shown as a tooltip on hover.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tip {
    Battery,
    Settings,
    Lock,
    Power,
    Action(Message),
    Sound,
    Microphone,
    Profiles,
    Cast,
    Media(Message),
    Tray(usize),
}

/// One SNI cell to draw this frame, distilled from the tray snapshot.
#[derive(Clone)]
pub(crate) struct SniCell {
    key: String,
    title: String,
    has_menu: bool,
    item_is_menu: bool,
    textured: bool,
}

/// The per-cell visuals for the tray row, distilled before the layout
/// closures so they borrow no `self` state.
struct TrayCellVisual {
    key: String,
    title: String,
    has_menu: bool,
    item_is_menu: bool,
    texture: Option<*mut optics_ui::sys::optics_gfx_image>,
    fallback: Option<*mut optics_ui::sys::optics_gfx_image>,
}

/// Render-side cache of the shared dbusmenu tree, tagged with the worker's
/// `menu_revision` so the tree is re-cloned only when the menu changed.
struct MenuSnapshotCache {
    revision: u64,
    menu: Option<Arc<MenuState>>,
}

pub struct Dial {
    open: bool,
    surface: Sheet,
    /// A release changed the content after its widgets were built.
    rebuild: bool,
    /// Reveal spring (0 = hidden, 1 = presented) driving the cards' fade and
    /// slide. A spring, not an exponential follow, so convergence is bounded
    /// and the frame loop can prove when it has settled (ADR-0172).
    reveal: Spring,
    /// Critically damped height spring (logical px) driving smooth collapse
    /// and expansion when switching pages or updating live lists.
    height_spring: Spring,
    /// Clamped target card height for the active surface and page.
    target_height: f32,
    /// Directional cross-fade and slide (0 -> 1) when navigating between pages.
    page_reveal: Spring,
    /// `+1.0` when drilling into a detail page, `-1.0` when returning to main.
    page_slide_dir: f32,
    /// Previous page kept briefly during a directional cross-fade so switching
    /// pages never cuts to an empty card while the incoming page fades in.
    outgoing_page: Option<Page>,
    /// Inner height of `outgoing_page` frozen at the moment of navigation so
    /// the fading-out page never squashes or reflows as the card resizes.
    outgoing_height: f32,
    /// True while painting the non-interactive outgoing cross-fade layer.
    rendering_outgoing: bool,
    /// Smooth fade (0 -> 1) for the expandable power session strip.
    session_reveal: Spring,
    /// Smooth sliding thumb progress (0 -> 1) for the active detail power switch.
    power_switch: Spring,
    /// Which detail page `power_switch` currently tracks (snaps on page entry).
    power_switch_page: Option<Page>,
    /// Frames left in the post-settle retirement window (ADR-0227).
    retire_frames: u8,
    /// Previous sheet footprint retired when the sheet shrinks or moves.
    retired_sheet: Option<(Rect, u8)>,
    page: Page,
    /// The session strip (Suspend · Restart · Power off) under the header.
    session_open: bool,
    /// The authoritative desktop preferences, so the dark-mode tile can flip
    /// the scheme without resetting the rest of the profile.
    preferences: Option<DesktopPreferences>,
    design: Design,
    reduced_motion: bool,
    prev_down: bool,
    status: SystemStatus,
    /// Local account behind the header, resolved once at construction.
    profile: Profile,
    /// User photo or built-in silhouette. Initials cover texture upload failure.
    avatar: Option<Portrait>,
    portrait_config: PortraitConfig,
    /// Non-owning view of the compositor device, used only on the render
    /// thread to upload player art and rebuild portraits.
    device: Option<optics_gfx::Device>,
    /// Filesystem observation is notification-only; decode and GPU work stay
    /// on the render thread.
    avatar_watcher: Option<PortraitWatcher>,
    icons: IconSet,
    echo: Echo,
    anchors: SheetAnchors,
    tray: Option<TrayProjection>,
    /// Session-bus MPRIS source. The worker owns all D-Bus calls.
    media: Option<MediaHandle>,
    // Freeze the player and texture together for layout and paint.
    now_playing: mpris::MediaSnapshot,
    cover: Option<optics_gfx::Image>,
    /// SNI item key whose dbusmenu popover is showing.
    menu_open_for: Option<String>,
    /// Breadcrumb of submenu ids from root to the current view.
    menu_path: Vec<i32>,
    /// The tray cell rect that opened the popover.
    menu_owner: Rect,
    /// Suppresses the press that opened the menu from also closing it.
    menu_just_opened: bool,
    /// The tray row's current page (ADR-0221).
    tray_page: usize,
    /// Edge space the shell's persistent decorations reserve; the sheet never
    /// crosses it (ADR-0197).
    reserved: Reserved,
    /// The tray layout resolved by the last frame (ADR-0221).
    tray_shelf: Option<tray_shelf::TrayShelfLayout>,
    menu_cache: Option<MenuSnapshotCache>,
    kbd_backlight_indicator: TieredIndicator,
    /// The tier a press-and-drag over the keyboard-backlight control previews.
    kbd_backlight_preview: Option<usize>,
    /// The icon control under the pointer and how long it has been there.
    tip: Option<(Tip, Rect)>,
    tip_seen: bool,
    tray_tip: String,
    tip_dwell: f32,
    tip_reveal: f32,
    /// The action whose system-level confirmation is pending; the runtime owns
    /// the confirmation chrome.
    power_pending_confirm: Option<SystemAction>,
    frame_prepared: bool,
    /// The sheet resolved for the last frame's output.
    sheet: SheetLayout,
    display: (f32, f32),
    pub(crate) wifi_input_ssid: Option<String>,
    pub(crate) wifi_input_field: tessera_shell::widgets::text_field::TextField,
    pub(crate) wifi_show_password: bool,
    pub(crate) wifi_caret_phase: f32,
    pub(crate) wifi_caret_x: f32,
    pub(crate) wifi_caret_target_x: f32,
    pub(crate) wifi_caret_snap: bool,
    pub(crate) wifi_input_dragging: bool,
    pub(crate) wifi_input_scroll_byte: usize,
    pub(crate) wifi_last_click: Option<(std::time::Instant, f32)>,
    pub(crate) wifi_expanded_ssid: Option<String>,
    pub(crate) bluetooth_expanded_address: Option<String>,
    scan: scan::ScanIndicator,
    /// Test-only tray contents standing in for a session bus.
    #[cfg(test)]
    test_cells: Vec<SniCell>,
}

impl Dial {
    /// Construct Dial. The gfx device is borrowed (non-owning,
    /// like [`tessera_shell::Shell::new`]) to upload tray pixmaps and the portrait; the
    /// caller keeps it alive past the panel. The tray handle comes from the
    /// composition root's single `crate::tray::spawn()`.
    pub fn new(
        device: &optics_gfx::Device,
        tray: Option<TrayHandle>,
        notifications: Arc<Mutex<NotificationQueue>>,
    ) -> Dial {
        Self::with_wake(device, tray, notifications, || {})
    }

    /// Schedule a shell frame when the player or its artwork changes.
    pub fn with_wake(
        device: &optics_gfx::Device,
        tray: Option<TrayHandle>,
        notifications: Arc<Mutex<NotificationQueue>>,
        wake: impl Fn() + Send + 'static,
    ) -> Dial {
        let tray = tray.map(|handle| {
            // SAFETY: the composition root declares its gfx device before the
            // shell and drops it after; the panel touches it on the render
            // thread only.
            let device = unsafe { optics_gfx::Device::borrow_raw(device.as_raw()) };
            TrayProjection::new(device, handle)
        });
        let mut panel = Self::bare(notifications);
        let portrait_config = PortraitConfig::current();
        let avatar = match Portrait::load(
            device,
            &portrait_config,
            Self::avatar_palette(&panel.design),
        ) {
            Ok(loaded) => Some(loaded),
            Err(error) => {
                log::warn!("dial: avatar load failed, using initials: {error}");
                None
            }
        };
        // SAFETY: as above.
        let device = unsafe { optics_gfx::Device::borrow_raw(device.as_raw()) };
        let avatar_watcher = match PortraitWatcher::new(&portrait_config) {
            Ok(watcher) => Some(watcher),
            Err(error) => {
                log::warn!("dial: avatar hot reload disabled: {error}");
                None
            }
        };
        panel.avatar = avatar;
        panel.portrait_config = portrait_config;
        panel.device = Some(device);
        panel.avatar_watcher = avatar_watcher;
        panel.tray = tray;
        panel.media = mpris::spawn(wake);
        panel
    }

    fn bare(notifications: Arc<Mutex<NotificationQueue>>) -> Dial {
        Dial {
            open: false,
            surface: Sheet::Controls,
            rebuild: false,
            reveal: Spring::new(0.0),
            height_spring: Spring::new(0.0),
            target_height: 0.0,
            page_reveal: Spring::new(1.0),
            page_slide_dir: 0.0,
            outgoing_page: None,
            outgoing_height: 0.0,
            rendering_outgoing: false,
            session_reveal: Spring::new(0.0),
            power_switch: Spring::new(0.0),
            power_switch_page: None,
            retire_frames: 0,
            retired_sheet: None,
            page: Page::Main,
            session_open: false,
            preferences: None,
            design: Design::dark(),
            reduced_motion: false,
            prev_down: false,
            status: SystemStatus::default(),
            profile: Profile::current().unwrap_or_else(|_| Profile::fallback()),
            avatar: None,
            portrait_config: PortraitConfig::new(Vec::new()),
            device: None,
            avatar_watcher: None,
            icons: IconSet::default(),
            echo: Echo::new(notifications),
            anchors: SheetAnchors::default(),
            tray: None,
            media: None,
            now_playing: mpris::MediaSnapshot::default(),
            cover: None,
            menu_open_for: None,
            menu_path: Vec::new(),
            menu_owner: Rect {
                x: 0.0,
                y: 0.0,
                w: 0.0,
                h: 0.0,
            },
            menu_just_opened: false,
            tray_page: 0,
            reserved: Reserved::default(),
            tray_shelf: None,
            menu_cache: None,
            kbd_backlight_indicator: TieredIndicator::default(),
            kbd_backlight_preview: None,
            tip: None,
            tip_seen: false,
            tray_tip: String::new(),
            tip_dwell: 0.0,
            tip_reveal: 0.0,
            power_pending_confirm: None,
            frame_prepared: false,
            sheet: sheet_layout((0.0, 0.0), Reserved::default(), 1.0, SheetAnchor::default()),
            display: (0.0, 0.0),
            wifi_input_ssid: None,
            wifi_input_field: tessera_shell::widgets::text_field::TextField::default(),
            wifi_show_password: false,
            wifi_caret_phase: 0.0,
            wifi_caret_x: 0.0,
            wifi_caret_target_x: 0.0,
            wifi_caret_snap: true,
            wifi_input_dragging: false,
            wifi_input_scroll_byte: 0,
            wifi_last_click: None,
            wifi_expanded_ssid: None,
            bluetooth_expanded_address: None,
            scan: scan::ScanIndicator::default(),
            #[cfg(test)]
            test_cells: Vec::new(),
        }
    }

    /// Construct a headless Dial without a GPU device, tray, or D-Bus
    /// sources — suitable for offline previews and headless unit tests.
    pub fn headless(notifications: Arc<Mutex<NotificationQueue>>) -> Dial {
        Self::bare(notifications)
    }

    /// Test constructor without a GPU device, tray, or bus.
    #[cfg(test)]
    pub(crate) fn without_sources() -> Dial {
        Self::headless(Arc::new(Mutex::new(NotificationQueue::new(3_600_000))))
    }

    /// Visible or mid reveal/close: owns the input and the modal layer.
    fn presented(&self) -> bool {
        self.open || self.reveal.value > 0.005
    }

    /// Presented, or still repairing the pixels it last covered.
    fn active(&self) -> bool {
        self.presented() || self.retire_frames > 0 || self.retired_sheet.is_some()
    }

    fn reveal(&self) -> f32 {
        self.reveal.value.clamp(0.0, 1.0)
    }

    fn panel_colors(&self) -> DialColors {
        // In the shell's material, not the bare palette: the sheet's cards are
        // chrome bodies and switch with the Dock (ADR-0252).
        self.design.dial_colors()
    }

    /// Reach of the cards' elevation halo beyond their bodies.
    fn halo_reach(&self) -> f32 {
        materials::elevation_halo_reach(&self.design, SurfaceRole::Sheet)
    }

    /// Toggle the Dial quick-settings sheet open or closed.
    pub fn toggle_dial(&mut self, out: &mut ChromeEvents) {
        self.present(Sheet::Controls, true, out);
    }

    /// Open the Dial quick-settings sheet.
    pub fn open_dial(&mut self, out: &mut ChromeEvents) {
        self.present(Sheet::Controls, false, out);
    }

    /// Close the Dial quick-settings sheet if currently presented.
    pub fn close_dial(&mut self, out: &mut ChromeEvents) {
        if self.open && self.surface == Sheet::Controls {
            self.close(out);
        }
    }

    /// Toggle the Echo notification-history sheet open or closed.
    pub fn toggle_echo(&mut self, out: &mut ChromeEvents) {
        self.present(Sheet::Echo, true, out);
    }

    /// Open the Echo notification-history sheet.
    pub fn open_echo(&mut self, out: &mut ChromeEvents) {
        self.present(Sheet::Echo, false, out);
    }

    /// Close the Echo notification-history sheet if currently presented.
    pub fn close_echo(&mut self, out: &mut ChromeEvents) {
        if self.open && self.surface == Sheet::Echo {
            self.close(out);
        }
    }

    /// Close whichever sheet (Dial or Echo) is currently open.
    pub fn close_sheet(&mut self, out: &mut ChromeEvents) {
        if self.open {
            self.close(out);
        }
    }

    /// Whether the Dial quick-settings sheet is open or animating.
    #[must_use]
    pub fn is_dial_active(&self) -> bool {
        self.surface == Sheet::Controls && self.presented()
    }

    /// Whether the Echo notification-history sheet is open or animating.
    #[must_use]
    pub fn is_echo_active(&self) -> bool {
        self.surface == Sheet::Echo && self.presented()
    }

    /// Whether either sheet (Dial or Echo) currently owns the modal grab.
    #[must_use]
    pub fn is_sheet_active(&self) -> bool {
        self.presented()
    }

    fn present(&mut self, surface: Sheet, toggle: bool, out: &mut ChromeEvents) {
        if self.open && self.surface == surface {
            if toggle {
                self.close(out);
            }
            return;
        }
        if self.open {
            self.close(out);
        }
        let was_presented = self.presented();
        let previous = self.anchor();
        self.surface = surface;
        if !was_presented || previous != self.anchor() {
            self.height_spring.snap_to(0.0);
        }
        if previous != self.anchor() && !self.reduced_motion {
            self.reveal.snap_to(0.0);
        }
        self.echo.scroll = 0.0;
        self.open = true;
        self.page = Page::Main;
        self.page_reveal.snap_to(1.0);
        self.page_slide_dir = 0.0;
        self.outgoing_page = None;
        self.session_reveal.snap_to(0.0);
        self.power_switch_page = None;
    }

    /// Close the sheet. Detail pages, the session strip, the tray popover, and
    /// hover latches all go with it, so a reopened sheet starts at rest and a
    /// latch can never keep a closed sheet animating.
    fn close(&mut self, out: &mut ChromeEvents) {
        if self.rendering_outgoing {
            return;
        }
        self.open = false;
        self.show_page(Page::Main, out);
        self.session_open = false;
        self.session_reveal.snap_to(0.0);
        self.page_reveal.snap_to(1.0);
        self.outgoing_page = None;
        self.power_switch_page = None;
        self.power_pending_confirm = None;
        self.tray_page = 0;
        self.kbd_backlight_preview = None;
        self.tip = None;
        self.tip_dwell = 0.0;
        self.tip_reveal = 0.0;
        if let Some(key) = self.menu_open_for.take() {
            self.menu_path.clear();
            self.menu_just_opened = false;
            self.send_tray_command(TrayCommand::CloseMenu { key });
        }
    }

    /// Switch the controls card's page, ending the side effects of the page
    /// being left: Cast discovery stops and a half-typed Wi-Fi passphrase is
    /// dropped. Entering a page starts its scan.
    pub(crate) fn show_page(&mut self, page: Page, out: &mut ChromeEvents) {
        if self.rendering_outgoing || self.page == page {
            return;
        }
        let prev_page = self.page;
        match self.page {
            Page::Cast => out.system_actions.push(SystemAction::StopCastDiscovery),
            Page::Wifi => {
                self.clear_wifi_passphrase();
                self.wifi_expanded_ssid = None;
            }
            Page::Bluetooth => {
                self.bluetooth_expanded_address = None;
            }
            Page::Main | Page::Sound | Page::Microphone | Page::Profiles => {}
        }
        match page {
            Page::Wifi => out.system_actions.push(SystemAction::ScanWifi),
            Page::Bluetooth => {
                if self.status.bluetooth_enabled == Some(true) {
                    out.system_actions.push(SystemAction::ScanBluetooth);
                }
            }
            Page::Cast => out.system_actions.push(SystemAction::ScanCast),
            Page::Main | Page::Sound | Page::Microphone | Page::Profiles => {}
        }
        self.page = page;
        self.session_open = false;
        self.session_reveal.snap_to(0.0);
        if self.open {
            if self.reduced_motion {
                self.page_reveal.snap_to(1.0);
                self.page_slide_dir = 0.0;
                self.outgoing_page = None;
            } else {
                self.outgoing_page = Some(prev_page);
                self.outgoing_height = (self.sheet.card.h - layout::CARD_PAD * 2.0).max(1.0);
                self.page_reveal.snap_to(0.0);
                self.page_slide_dir = if page == Page::Main { -1.0 } else { 1.0 };
            }
            if let Some(target) = self.active_power_target() {
                self.power_switch.snap_to(target);
                self.power_switch_page = Some(page);
            } else {
                self.power_switch_page = None;
            }
            if self.display.0 > 0.0 && self.display.1 > 0.0 {
                self.target_height = self.compute_target_height(self.display);
                if self.reduced_motion {
                    self.height_spring.snap_to(self.target_height);
                }
            }
        } else {
            self.outgoing_page = None;
        }
    }

    /// Advance clocks and the portrait watcher before damage is queried.
    fn prepare_frame(&mut self, input: &Input) {
        let display = input.display_size();
        if display.0 > 0.0 && display.1 > 0.0 {
            self.display = display;
        }
        let dt = input.dt().max(0.0);
        self.advance(dt);
        self.reload_avatar_if_ready();
        if self.open && self.surface == Sheet::Controls && self.page == Page::Main {
            self.refresh_media();
        }
        self.frame_prepared = true;
    }

    fn avatar_reload_pending(&self) -> bool {
        self.avatar_watcher
            .as_ref()
            .is_some_and(PortraitWatcher::needs_poll)
    }

    fn avatar_palette(design: &Design) -> DefaultPortraitPalette {
        design
            .avatars
            .for_role(AvatarRole::PersonaHeader)
            .default_portrait
            .to_rgb_triples()
            .into()
    }

    /// Rebuild the portrait on the render thread and publish only a complete
    /// replacement; a failed decode keeps the current one and retries later.
    fn reload_avatar_if_ready(&mut self) {
        let ready = self
            .avatar_watcher
            .as_mut()
            .is_some_and(PortraitWatcher::poll);
        if !ready {
            return;
        }
        if let Some(watcher) = &mut self.avatar_watcher
            && let Err(error) = watcher.refresh()
        {
            log::warn!("dial: could not refresh avatar watches: {error}");
        }
        let Some(device) = &self.device else {
            return;
        };
        let palette = Self::avatar_palette(&self.design);
        match Portrait::load_transactional(device, &self.portrait_config, palette) {
            Ok(replacement) => {
                self.avatar = Some(replacement);
                log::info!("dial: avatar hot reloaded");
            }
            Err(error) => {
                log::warn!("dial: avatar hot reload failed, keeping current: {error}");
                if let Some(watcher) = &mut self.avatar_watcher {
                    watcher.retry();
                }
            }
        }
    }

    fn navigation_state(&self) -> (Sheet, Page, bool, usize, usize, usize) {
        (
            self.surface,
            self.page,
            self.session_open,
            self.tray_page,
            self.menu_path.len(),
            self.echo.scroll.round() as usize,
        )
    }

    fn reveal_target(&self) -> f32 {
        if self.open { 1.0 } else { 0.0 }
    }

    fn reveal_settled(&self) -> bool {
        SLIDE.settled(&self.reveal, self.reveal_target())
    }

    fn height_settled(&self) -> bool {
        self.target_height <= 0.0 || EXPAND.settled(&self.height_spring, self.target_height)
    }

    fn page_reveal_settled(&self) -> bool {
        SLIDE.settled(&self.page_reveal, 1.0)
    }

    fn session_reveal_settled(&self) -> bool {
        !self.session_open || SLIDE.settled(&self.session_reveal, 1.0)
    }

    fn active_power_target(&self) -> Option<f32> {
        match self.page {
            Page::Wifi => Some(
                if self.status.wifi_enabled.unwrap_or(false) || self.status.wifi_ssid.is_some() {
                    1.0
                } else {
                    0.0
                },
            ),
            Page::Bluetooth => self
                .status
                .bluetooth_enabled
                .map(|on| if on { 1.0 } else { 0.0 }),
            _ => None,
        }
    }

    fn power_switch_settled(&self) -> bool {
        let Some(target) = self.active_power_target() else {
            return true;
        };
        self.power_switch_page != Some(self.page) || SWITCH.settled(&self.power_switch, target)
    }

    pub(crate) fn power_switch_progress(&mut self) -> f32 {
        if self.rendering_outgoing {
            return self.power_switch.value.clamp(0.0, 1.0);
        }
        let Some(target) = self.active_power_target() else {
            return 0.0;
        };
        if self.power_switch_page != Some(self.page) || self.reduced_motion {
            self.power_switch.snap_to(target);
            self.power_switch_page = Some(self.page);
        }
        self.power_switch.value.clamp(0.0, 1.0)
    }

    fn kbd_backlight_index(&self) -> usize {
        self.kbd_backlight_preview
            .unwrap_or_else(|| self.status.kbd_brightness_tier_index())
    }

    fn advance(&mut self, dt: f32) {
        let reduced = self.reduced_motion;
        self.advance_scan(dt);
        let was_moving = !self.reveal_settled();
        let target = self.reveal_target();
        SLIDE.advance(&mut self.reveal, target, dt, reduced);
        let mut height_just_settled = false;
        if self.open && self.display.0 > 0.0 && self.display.1 > 0.0 {
            let target = self.compute_target_height(self.display);
            self.target_height = target;
            if self.height_spring.value <= 0.0 || reduced {
                self.height_spring.snap_to(target);
            } else {
                let height_was_moving = !self.height_settled();
                EXPAND.advance(&mut self.height_spring, target, dt, reduced);
                height_just_settled = self.height_settled() && height_was_moving;
            }
        }
        if let Some((_, frames)) = &mut self.retired_sheet {
            *frames = frames.saturating_sub(1);
            if *frames == 0 {
                self.retired_sheet = None;
            }
        }
        if !self.reveal_settled() || (self.open && !self.height_settled()) {
            self.retire_frames = 0;
        } else if was_moving || height_just_settled {
            self.retire_frames = RETIRE_FRAMES;
        } else if self.retire_frames > 0 {
            self.retire_frames -= 1;
        }
        if self.open {
            SLIDE.advance(&mut self.page_reveal, 1.0, dt, reduced);
            if self.page_reveal.value >= PAGE_OUTGOING_END || self.page_reveal_settled() {
                self.outgoing_page = None;
            }
            if self.session_open {
                SLIDE.advance(&mut self.session_reveal, 1.0, dt, reduced);
            } else {
                // Hidden strips must never keep ticking an invisible spring.
                self.session_reveal.snap_to(0.0);
            }
            if let Some(power_target) = self.active_power_target() {
                if self.power_switch_page != Some(self.page) || reduced {
                    self.power_switch.snap_to(power_target);
                    self.power_switch_page = Some(self.page);
                } else {
                    SWITCH.advance(&mut self.power_switch, power_target, dt, reduced);
                }
            }
        }
        if self.status.kbd_brightness.is_some() {
            self.kbd_backlight_indicator
                .advance(self.kbd_backlight_index(), dt, reduced);
        }
        // A tooltip appears after a short dwell and leaves at once.
        if self.tip.is_some() {
            self.tip_dwell += dt;
        } else {
            self.tip_dwell = 0.0;
        }
        let tip_target = if self.tip.is_some() && self.tip_dwell >= TOOLTIP_DELAY {
            1.0
        } else {
            0.0
        };
        self.tip_reveal = FEEDBACK.unit(self.tip_reveal, tip_target, dt, reduced);
        self.advance_wifi_caret(dt, reduced);
    }

    /// A visible scan, backlight transition, micro-transition, caret blink or tooltip needs another frame.
    fn interaction_anim_pending(&self) -> bool {
        self.scan_animating()
            || (self.open && !self.page_reveal_settled())
            || (self.open && !self.session_reveal_settled())
            || (self.open && !self.power_switch_settled())
            || (self.status.kbd_brightness.is_some()
                && self
                    .kbd_backlight_indicator
                    .anim_pending(self.kbd_backlight_index()))
            || (self.tip.is_some() && self.tip_reveal < 1.0)
            || (self.tip.is_none() && self.tip_reveal > 0.0)
            || (self.wifi_passphrase_active() && !self.reduced_motion)
    }

    // ---- content-driven geometry --------------------------------------

    fn refresh_media(&mut self) {
        let Some(media) = &self.media else { return };
        let next = media.snapshot();
        if !matches!((&self.now_playing.art, &next.art), (Some(old), Some(new)) if Arc::ptr_eq(old, new))
        {
            self.cover = next.art.as_ref().and_then(|art| {
                optics_gfx::Image::from_bytes(
                    self.device.as_ref()?,
                    art.width(),
                    art.height(),
                    optics_gfx::Format::Bgra8Unorm,
                    art.as_bgra(),
                )
                .ok()
            });
        }
        self.now_playing = next;
    }

    fn microphone_visible(&self) -> bool {
        self.status.microphone_volume.is_some() || !self.status.audio_inputs.is_empty()
    }

    /// Reserve the device column only if a visible audio row uses it.
    fn has_audio_disclosure(&self) -> bool {
        (self.status.volume.is_some() && Self::audio_output_disclosure_visible(&self.status))
            || self.status.has_audio_input_choice()
    }

    /// Reserve the scrollbar gutter even before overflow is known, so
    /// crossing the scroll threshold never changes the row count.
    fn pair_backlights(&self) -> bool {
        let width = sheet_layout(self.display, self.reserved, 1.0, self.anchor())
            .card
            .w;
        self.status.brightness.is_some()
            && self.status.kbd_brightness.is_some()
            && self
                .status
                .kbd_brightness_tiers()
                .is_none_or(|tiers| tiers.len() <= 4)
            && (self.display.0 == 0.0
                || backlight_width(
                    width - layout::CARD_PAD * 2.0 - SCROLL_GUTTER,
                    self.has_audio_disclosure(),
                ) >= 328.0)
    }

    /// Whether a page whose inner content needs `content_height` overflows the
    /// resolved target card height (so it must mount a scroll viewport and
    /// reserve the scrollbar gutter). Comparing against `target_height` rather
    /// than the mid-animation `area.h` prevents scrollbar flicker and horizontal
    /// width jitter while the card animates between heights.
    pub(crate) fn page_scrolls(&self, content_height: f32) -> bool {
        let target_inner_h = if self.rendering_outgoing && self.outgoing_height > 0.0 {
            self.outgoing_height
        } else {
            let target_h = if self.target_height > 0.0 {
                self.target_height
            } else {
                self.sheet.card.h
            };
            (target_h - layout::CARD_PAD * 2.0).max(1.0)
        };
        content_height > target_inner_h + 0.5
    }

    /// Natural card height of `Page::Main` (including outer card padding).
    pub(crate) fn main_natural_height(&self) -> f32 {
        let mut sections: Vec<f32> = vec![HEADER_H];
        if self.session_open {
            sections.push(SESSION_STRIP_H);
        }
        sections.push(TILE_H * 2.0 + TILE_GAP);
        let faders = [
            self.status.volume.is_some(),
            self.status.brightness.is_some(),
            self.microphone_visible(),
            self.status.kbd_brightness.is_some() && !self.pair_backlights(),
        ]
        .into_iter()
        .filter(|visible| *visible)
        .count();
        if faders > 0 {
            sections.push(FADER_H * faders as f32 + FADER_PAD * 2.0);
        }
        if self.now_playing.available {
            sections.push(MEDIA_H);
        }
        if self.has_sni_cells() {
            sections.push(TRAY_ROW_H);
        }
        sections.iter().sum::<f32>()
            + layout::SECTION_GAP * (sections.len() - 1) as f32
            + layout::CARD_PAD * 2.0
    }

    /// The controls card's height when nothing constrains it.
    fn controls_natural_height(&mut self) -> f32 {
        match self.page {
            Page::Sound | Page::Microphone => self.audio_content_height() + layout::CARD_PAD * 2.0,
            Page::Bluetooth => self.bluetooth_content_height() + layout::CARD_PAD * 2.0,
            Page::Wifi => self.wifi_content_height() + layout::CARD_PAD * 2.0,
            Page::Cast => self.cast_content_height() + layout::CARD_PAD * 2.0,
            Page::Profiles => self.profiles_content_height() + layout::CARD_PAD * 2.0,
            Page::Main => self.main_natural_height(),
        }
    }

    fn anchor(&self) -> SheetAnchor {
        match self.surface {
            Sheet::Controls => self.anchors.controls,
            Sheet::Echo => self.anchors.notifications,
        }
    }

    /// Target card height clamped to `display` and `reserved`.
    fn compute_target_height(&mut self, display: (f32, f32)) -> f32 {
        let height = match self.surface {
            Sheet::Controls => self.controls_natural_height(),
            Sheet::Echo => {
                let available = sheet_layout(display, self.reserved, f32::MAX, self.anchor());
                self.echo.natural_height(available.card.h)
            }
        };
        sheet_layout(display, self.reserved, height, self.anchor())
            .card
            .h
    }

    /// Resolve and cache the sheet for `display`.
    fn resolve_sheet(&mut self, display: (f32, f32)) -> SheetLayout {
        let prev = self.sheet;
        let had_display = self.display.0 > 0.0 && self.display.1 > 0.0;
        self.display = display;
        let target = if self.open || self.height_spring.value <= 0.0 {
            self.compute_target_height(display)
        } else {
            // While closing, hold the last open height steady so resetting
            // transient page state on close never jumps the exiting card.
            self.height_spring.value
        };
        self.target_height = target;
        if self.height_spring.value <= 0.0
            || (self.open && self.reduced_motion)
            || !self.presented()
        {
            self.height_spring.snap_to(target);
        }
        let rendered_h = self.height_spring.value.max(1.0);
        self.sheet = sheet_layout(display, self.reserved, rendered_h, self.anchor());
        if had_display && self.presented() {
            let halo = self.halo_reach();
            let prev_fp = prev.footprint(halo);
            let curr_fp = self.sheet.footprint(halo);
            if prev.anchor != self.sheet.anchor || !rect_contains_rect(curr_fp, prev_fp) {
                let retired = match self.retired_sheet {
                    Some((existing, _)) => union_rect(existing, prev_fp),
                    None => prev_fp,
                };
                self.retired_sheet = Some((retired, RETIRE_FRAMES));
            }
        }
        self.sheet
    }

    // ---- shared sources ------------------------------------------------

    fn send_tray_command(&self, command: TrayCommand) {
        if let Some(tray) = &self.tray {
            // The worker may be gone (bus disconnected); clicks just drop.
            let _ = tray.handle().send(command);
        }
    }

    fn themed_icon(&self, name: &str) -> Option<*mut c_void> {
        self.icons.get(&format!("tessera-hud:{name}"))
    }

    /// Read the shared menu snapshot, memoized on the worker's
    /// `menu_revision`. A contended lock serves the cached menu rather than
    /// blocking the frame.
    fn menu_snapshot(&mut self) -> Option<Arc<MenuState>> {
        let tray = self.tray.as_ref()?;
        if let Ok(snapshot) = tray.handle().snapshot().try_lock() {
            let stale = self
                .menu_cache
                .as_ref()
                .is_none_or(|cache| cache.revision != snapshot.menu_revision);
            if stale {
                self.menu_cache = Some(MenuSnapshotCache {
                    revision: snapshot.menu_revision,
                    menu: snapshot.menu.clone().map(Arc::new),
                });
            }
        }
        self.menu_cache.as_ref()?.menu.clone()
    }

    /// Fast check for whether the tray row is visible without cloning cell data.
    fn has_sni_cells(&self) -> bool {
        #[cfg(test)]
        if !self.test_cells.is_empty() {
            return true;
        }
        self.tray.as_ref().is_some_and(TrayProjection::has_cells)
    }

    /// Project the SNI tray for this frame.
    fn sni_cells(&mut self) -> Vec<SniCell> {
        #[cfg(test)]
        if !self.test_cells.is_empty() {
            return self.test_cells.clone();
        }
        self.tray
            .as_mut()
            .map(TrayProjection::cells)
            .unwrap_or_default()
            .into_iter()
            .map(|cell| SniCell {
                key: cell.key,
                title: cell.title,
                has_menu: cell.has_menu,
                item_is_menu: cell.item_is_menu,
                textured: cell.textured,
            })
            .collect()
    }

    fn close_menu(&mut self, key: String) {
        self.menu_open_for = None;
        self.menu_path.clear();
        self.menu_just_opened = false;
        self.send_tray_command(TrayCommand::CloseMenu { key });
    }

    /// Bounds of the tray's dbusmenu popover, if one is open.
    fn open_popover_bounds(&mut self) -> Option<Rect> {
        let key = self.menu_open_for.clone()?;
        let menu = self.menu_snapshot().filter(|menu| menu.key == key)?;
        tray::visible_children(&menu.root, &self.menu_path)
            .map(|visible| menu_bounds(self.menu_owner, visible, self.display))
    }
}

mod presentation;

impl Chrome for Dial {
    fn layer(&self) -> tessera_shell::ChromeLayer {
        tessera_shell::ChromeLayer::Modal
    }

    fn hot_zone_capability(&self) -> Option<tessera_desktop::hot_zone::HotZoneCapability> {
        Some(tessera_desktop::hot_zone::HotZoneTarget::Dial.capability())
    }
    fn prepare_frame(
        &mut self,
        input: &Input,
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
    ) {
        self.prepare_frame(input);
    }

    fn render(
        &mut self,
        f: &mut Frame,
        input: &Input,
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
        i18n: &Localizer,
        out: &mut ChromeEvents,
    ) {
        if !self.frame_prepared {
            self.prepare_frame(input);
        }
        self.frame_prepared = false;
        let display = input.display_size();
        let cursor = input.cursor();
        let down = input.mouse_down(optics_ui::MouseButton::Left);
        let pressed = down && !self.prev_down;
        self.prev_down = down;
        if !self.presented() {
            return;
        }
        let sheet = self.resolve_sheet(display);

        // A press outside the active sheet and any open popover dismisses the sheet.
        let on_popover = self
            .open_popover_bounds()
            .is_some_and(|rect| contains(rect, cursor.0, cursor.1));
        if pressed && self.open && !sheet.contains(cursor.0, cursor.1) && !on_popover {
            self.close(out);
        }
        let pressed = pressed && self.open;

        // Drive slide and opacity directly from the critically damped reveal
        // spring; layering `ease_out_cubic` on top double-eased enters and
        // inverted exits into a sluggish-start slam-shut.
        let reveal = self.reveal().clamp(0.0, 1.0);
        let shifted = sheet.shifted(reveal);

        // optics-ui stamps every built node with the context opacity, so one switch
        // fades a card's text, icons, images, and controls together.
        self.tip_seen = false;
        let f = &mut *tessera_design::materials::fade(f, reveal);
        if self.open && self.surface == Sheet::Echo && sheet.contains(cursor.0, cursor.1) {
            let (_, scroll_y) = input.scroll();
            let (_, scroll_pixels_y) = input.scroll_pixels();
            self.echo
                .scroll_by(sheet.anchor, -scroll_y, -scroll_pixels_y);
        }
        let before = self.navigation_state();
        let wifi_visual_before = (
            self.wifi_input_ssid.is_some(),
            self.wifi_show_password,
            self.wifi_input_field.cursor_byte(),
            self.wifi_input_field.selection_range(),
        );
        match self.surface {
            Sheet::Controls => {
                f.push_style(themes::dial_feedback(&self.panel_colors()));
                self.render_controls_card(
                    f,
                    shifted.card,
                    cursor,
                    input.mouse_down(optics_ui::MouseButton::Left),
                    i18n,
                    out,
                );
                f.pop_style();
            }
            Sheet::Echo => {
                if self
                    .echo
                    .render(f, shifted, i18n, out, &self.design, &self.icons)
                {
                    self.present(Sheet::Controls, false, out);
                }
            }
        }
        if self.menu_open_for.is_some()
            && let Some(menu) = self.menu_snapshot()
            && Some(&menu.key) == self.menu_open_for.as_ref()
        {
            self.render_tray_menu(f, &menu, display, cursor, pressed, i18n);
        }
        if !self.tip_seen || self.menu_open_for.is_some() {
            self.tip = None;
        }
        let wifi_visual_after = (
            self.wifi_input_ssid.is_some(),
            self.wifi_show_password,
            self.wifi_input_field.cursor_byte(),
            self.wifi_input_field.selection_range(),
        );
        let after = self.navigation_state();
        self.rebuild = before != after || wifi_visual_before != wifi_visual_after;
        if self.open && before.1 != after.1 {
            // Page navigation happened mid-render (click on Back or tile
            // chevron): ask `Shell::build_scene` for one immediate neutral
            // follow-up pass so the transition starts on this frame instead
            // of presenting the stale previous page for an extra vblank.
            // Only the newly selected page missed the pre-pass. Other
            // animations have already consumed this frame's time.
            let step_dt = input.dt().clamp(1.0 / 120.0, 1.0 / 60.0);
            SLIDE.advance(&mut self.page_reveal, 1.0, step_dt, self.reduced_motion);
            if self.target_height > 0.0 && self.height_spring.value > 0.0 {
                EXPAND.advance(
                    &mut self.height_spring,
                    self.target_height,
                    step_dt,
                    self.reduced_motion,
                );
            }
            self.frame_prepared = true;
            out.immediate_rebuild = true;
        }
        if self.open && display.0 > 0.0 && display.1 > 0.0 {
            let next_target = self.compute_target_height(display);
            if (next_target - self.target_height).abs() > 0.5 {
                self.target_height = next_target;
                self.rebuild = true;
                if self.reduced_motion {
                    self.height_spring.snap_to(next_target);
                }
            }
        }
        self.render_tip(f, i18n);
    }

    fn captures_keyboard(&self) -> bool {
        self.presented()
    }

    fn text_input_state(&self) -> Option<tessera_primitives::input::TextInputState> {
        if self.wifi_passphrase_active() {
            let mut ctx = self.wifi_input_field.context();
            // Wayland zwp_text_input_v3 content_purpose::password = 10;
            // content_hint::hidden_text (0x10) | sensitive_data (0x40).
            ctx.content_purpose = 10;
            ctx.content_hint = 0x50;
            if !self.wifi_show_password {
                ctx.surrounding_text = None;
            }
            Some(ctx)
        } else {
            None
        }
    }

    fn edit_text(
        &mut self,
        edit: tessera_shell::widgets::text_field::TextEdit,
        _out: &mut ChromeEvents,
    ) {
        if self.wifi_passphrase_active() {
            self.wifi_input_field.apply(edit);
            self.wifi_caret_phase = 0.0;
        }
    }

    fn key_char(&mut self, kc: &KeyChar, out: &mut ChromeEvents) {
        if !self.open {
            return;
        }
        if self.surface == Sheet::Echo {
            match kc.keysym {
                tessera_primitives::input::XKB_KEY_Up => {
                    self.echo.scroll_by(self.anchor(), -1., 0.)
                }
                tessera_primitives::input::XKB_KEY_Down => {
                    self.echo.scroll_by(self.anchor(), 1., 0.)
                }
                _ => {}
            }
        }
        if self.wifi_key_char(kc, out) {
            return;
        }
        if kc.keysym != tessera_primitives::input::XKB_KEY_Escape {
            return;
        }
        // Escape peels the innermost layer first: the tray popover, the
        // session strip, a detail page, then the sheet itself.
        if let Some(key) = self.menu_open_for.clone() {
            self.close_menu(key);
        } else if self.session_open {
            self.session_open = false;
        } else if self.page != Page::Main {
            self.show_page(Page::Main, out);
        } else {
            self.close(out);
        }
    }

    fn command(&mut self, command: ChromeCommand, out: &mut ChromeEvents) {
        match command {
            ChromeCommand::DismissModal | ChromeCommand::CloseImmersive if self.open => {
                self.close(out);
            }
            _ => {}
        }
    }

    fn immersive_active(&self) -> bool {
        self.presented()
    }

    fn suppresses_notification_banners(&self) -> bool {
        self.is_echo_active()
    }

    /// While presented the sheet owns the whole pointer: a press outside the
    /// cards dismisses it and must not also reach the window beneath.
    fn captures_pointer(
        &self,
        _x: f32,
        _y: f32,
        _display: (f32, f32),
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
    ) -> bool {
        self.presented()
    }

    fn pointer_damage_regions(
        &self,
        _x: f32,
        _y: f32,
        _display: (f32, f32),
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
    ) -> Option<Vec<Rect>> {
        // Hover feedback lands on the cards and on an open popover; a pointer
        // over the desktop changes nothing the sheet paints.
        self.footprint()
    }

    /// The open sheet takes every pointer event, inside its cards and out: a
    /// press outside them dismisses it.
    fn input_region(
        &self,
        display: (f32, f32),
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
    ) -> Vec<Rect> {
        tessera_shell::component::full_output_region(self.presented(), display)
    }

    fn modal_active(&self) -> bool {
        self.presented()
    }

    fn visible_during_modal(&self) -> bool {
        true
    }

    fn update(&mut self, update: ChromeUpdate<'_>) {
        match update {
            ChromeUpdate::AppCatalog(catalog) => self.icons = catalog.icons.clone(),
            ChromeUpdate::SystemStatus(status) => {
                self.status = status.clone();
                if self.open {
                    if self.reduced_motion
                        && let Some(target) = self.active_power_target()
                    {
                        self.power_switch.snap_to(target);
                        self.power_switch_page = Some(self.page);
                    }
                    if self.display.0 > 0.0 && self.display.1 > 0.0 {
                        self.target_height = self.compute_target_height(self.display);
                        if self.reduced_motion {
                            self.height_spring.snap_to(self.target_height);
                        }
                    }
                }
            }
            ChromeUpdate::Appearance(design) => {
                let old_palette = Self::avatar_palette(&self.design);
                let new_palette = Self::avatar_palette(design);
                self.design = *design;
                if old_palette != new_palette
                    && self.avatar.as_ref().is_some_and(Portrait::is_default)
                    && let Some(device) = &self.device
                {
                    match Portrait::default_styled(device, new_palette) {
                        Ok(replacement) => self.avatar = Some(replacement),
                        Err(error) => {
                            log::warn!("dial: default avatar re-tint failed: {error}");
                        }
                    }
                }
            }
            ChromeUpdate::HotZones(policy) => {
                self.anchors = policy.sheet_anchors();
            }
            ChromeUpdate::Settings(snapshot) => {
                self.anchors = snapshot.hot_zones.sheet_anchors();
                self.preferences = Some(snapshot.preferences.clone());
            }
            ChromeUpdate::SpaceUse(space_use) => {
                // A client that takes the whole output takes it from the sheet.
                if space_use.client_owns_output() && self.open {
                    self.close(&mut ChromeEvents::default());
                }
            }
            ChromeUpdate::ModalReserved(reserved) => self.reserved = reserved,
            ChromeUpdate::ReducedMotion(reduced) => {
                self.reduced_motion = reduced;
                if reduced {
                    let mut snapped = false;
                    if (self.reveal.value - self.reveal_target()).abs() > 0.0 {
                        self.reveal.snap_to(self.reveal_target());
                        snapped = true;
                    }
                    if self.target_height > 0.0 && !self.height_settled() {
                        self.height_spring.snap_to(self.target_height);
                        snapped = true;
                    }
                    if !self.page_reveal_settled() {
                        self.page_reveal.snap_to(1.0);
                        self.outgoing_page = None;
                        snapped = true;
                    }
                    if !self.session_reveal_settled() {
                        self.session_reveal.snap_to(1.0);
                        snapped = true;
                    }
                    if let Some(power_target) = self.active_power_target()
                        && !self.power_switch_settled()
                    {
                        self.power_switch.snap_to(power_target);
                        snapped = true;
                    }
                    if snapped {
                        self.retire_frames = RETIRE_FRAMES;
                    }
                }
            }
            _ => {}
        }
    }

    fn anim_pending(&self) -> bool {
        !self.reveal_settled()
            || (self.open && !self.height_settled())
            || (self.open && self.rebuild)
            || self.avatar_reload_pending()
            || (self.presented() && self.interaction_anim_pending())
    }

    fn damage_pending(&self) -> bool {
        self.retire_frames > 0 || self.retired_sheet.is_some()
    }

    fn damage_regions(&self, _windows: &[Window], _display: (f32, f32)) -> Option<Vec<Rect>> {
        if !self.active() {
            return None;
        }
        self.footprint()
    }

    fn requires_composition(&self) -> bool {
        self.active()
    }
}

impl Dial {
    /// Every pixel the sheet may change: the active card with its halo and reveal
    /// slide, plus the tray popover.
    fn footprint(&self) -> Option<Vec<Rect>> {
        let mut rects = vec![self.sheet.footprint(self.halo_reach())];
        if let Some((retired, _)) = self.retired_sheet {
            rects.push(retired);
        }
        if self.menu_open_for.is_some()
            && let Some(key) = self.menu_open_for.as_deref()
            && let Some(cache) = &self.menu_cache
            && let Some(menu) = cache.menu.as_ref().filter(|menu| menu.key == key)
            && let Some(visible) = tray::visible_children(&menu.root, &self.menu_path)
        {
            let bounds = menu_bounds(self.menu_owner, visible, self.display);
            rects.push(materials::elevation_bounds(
                &self.design,
                SurfaceRole::Menu,
                bounds,
                1.0,
            ));
        }
        Some(rects)
    }
}

fn rect_contains_rect(outer: Rect, inner: Rect) -> bool {
    outer.x <= inner.x
        && outer.y <= inner.y
        && outer.x + outer.w >= inner.x + inner.w
        && outer.y + outer.h >= inner.y + inner.h
}

fn union_rect(a: Rect, b: Rect) -> Rect {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    Rect {
        x,
        y,
        w: (a.x + a.w).max(b.x + b.w) - x,
        h: (a.y + a.h).max(b.y + b.h) - y,
    }
}
