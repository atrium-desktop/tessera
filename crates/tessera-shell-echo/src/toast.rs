//! Echo transient banners share their cards with the Echo sheet.
//! Only new posts start a banner's local lifetime. The compositor retains
//! history independently, including messages received before shell startup.

use std::time::{Duration, Instant};

use optics_ui::{Frame, Input, Rect};

use tessera_design::materials;
use tessera_design::{Design, SurfaceRole};
use tessera_desktop::notify::Notification;
use tessera_desktop::window::Window;
use tessera_desktop::workspace::WorkspaceSnapshot;
use tessera_i18n::Localizer;
use tessera_shell::component::{Chrome, ChromeEvents, ChromeUpdate};

use super::{
    card::Cards,
    layout::{MAX_VISIBLE, Stack, grows_up},
};
use tessera_design::motion::SLIDE;
use tessera_desktop::hot_zone::SheetAnchor;
use tessera_shell::component::{IconSet, Reserved};
use tessera_shell::sheet::{SheetLayout, sheet_layout};
use tessera_shell::widgets::motion::Spring;

/// How long a toast stays on screen after it was posted.
pub const TOAST_TTL: Duration = Duration::from_secs(3);
/// Enter fade/slide-in duration.
const TOAST_ENTER: Duration = Duration::from_millis(400);
/// Exit fade/slide-out duration.
const TOAST_FADE: Duration = Duration::from_millis(400);
/// Elapsed instant when the exit fade begins.
const TOAST_HOLD: Duration = Duration::from_millis(2_600);
/// Swapchain retirement drain frames after the last toast expires (ADR-0227).
const RETIRE_DRAIN_FRAMES: u8 = 4;

/// One presented notification and the shell-local instant it arrived.
#[derive(Debug, Clone)]
struct Posted {
    notification: Notification,
    at: Instant,
}

/// Shows recent notifications newest first for up to `TOAST_TTL`.
/// The strip captures no input.
pub struct EchoToast {
    posted: Vec<Posted>,
    icons: IconSet,
    reserved: Reserved,
    anchor: SheetAnchor,
    do_not_disturb: bool,
    reduced_motion: bool,
    retire_frames: u8,
    last_band: Option<Rect>,
    /// The design snapshot the toast paints from, from
    /// [`ChromeUpdate::Appearance`].
    design: Design,
}

impl Default for EchoToast {
    fn default() -> Self {
        Self::new()
    }
}

impl EchoToast {
    pub fn new() -> EchoToast {
        EchoToast {
            posted: Vec::new(),
            icons: IconSet::default(),
            reserved: Reserved::default(),
            anchor: SheetAnchor::default(),
            do_not_disturb: false,
            reduced_motion: false,
            retire_frames: 0,
            last_band: None,
            design: Design::dark(),
        }
    }

    fn opacity_for(age: Duration, reduced_motion: bool) -> f32 {
        if age >= TOAST_TTL {
            return 0.0;
        }
        if reduced_motion {
            return 1.0;
        }
        let (from, elapsed) = if age < TOAST_ENTER {
            (0.0, age)
        } else if age >= TOAST_HOLD {
            (1.0, (age - TOAST_HOLD).min(TOAST_FADE))
        } else {
            return 1.0;
        };
        // Sample the same spring as the sheet. Optics caps each advance at
        // 100ms, so subdivide absolute ages to survive a delayed first frame.
        let mut spring = Spring::new(from);
        let mut remaining = elapsed.as_secs_f32();
        while remaining > 0.0 {
            SLIDE.advance(&mut spring, 1.0 - from, remaining.min(0.1), false);
            remaining -= 0.1;
        }
        spring.value.clamp(0.0, 1.0)
    }

    fn layout(&self, display: (f32, f32), count: usize) -> (SheetLayout, Stack) {
        let available = sheet_layout(display, self.reserved, f32::MAX, self.anchor);
        let stack = Stack::new(count, available.card.h);
        (
            sheet_layout(display, self.reserved, stack.height, self.anchor),
            stack,
        )
    }

    fn band(&self, display: (f32, f32), count: usize, halo: f32) -> Option<Rect> {
        (count > 0).then(|| {
            let (sheet, _) = self.layout(display, count);
            let area = sheet.footprint(halo);
            let x = area.x.max(0.0);
            let y = area.y.max(0.0);
            Rect {
                x,
                y,
                w: (area.x + area.w).min(display.0) - x,
                h: (area.y + area.h).min(display.1) - y,
            }
        })
    }

    fn halo_reach(design: &Design) -> f32 {
        materials::elevation_halo_reach(design, SurfaceRole::Sheet)
    }

    /// The toasts presentable at `now`, newest first, including the backs.
    fn presentable(&self, now: Instant) -> impl Iterator<Item = &Posted> {
        let dnd = self.do_not_disturb;
        self.posted
            .iter()
            .rev()
            .filter(move |posted| !dnd && now.saturating_duration_since(posted.at) < TOAST_TTL)
    }

    fn post(&mut self, notification: Notification, at: Instant) {
        // Drop what can never be presented again so a long session does not
        // accumulate every notification it ever toasted.
        self.posted
            .retain(|posted| at.saturating_duration_since(posted.at) < TOAST_TTL);
        // Older posts expire first. Only the five faces and two backs
        // can ever affect what is painted.
        if self.posted.len() == MAX_VISIBLE + 2 {
            self.posted.remove(0);
        }
        self.posted.push(Posted { notification, at });
    }
}

impl Chrome for EchoToast {
    fn render(
        &mut self,
        f: &mut Frame,
        input: &Input,
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
        _i18n: &Localizer,
        _out: &mut ChromeEvents,
    ) {
        let disp = input.display_size();
        let design = self.design;
        let now = Instant::now();
        let visible_count = self.presentable(now).count();
        if visible_count > 0 {
            self.last_band = self.band(disp, visible_count, Self::halo_reach(&design));
            self.retire_frames = 0;
        } else {
            if self.last_band.is_none() {
                return;
            }
            if self.retire_frames == 0 {
                self.retire_frames = RETIRE_DRAIN_FRAMES;
            } else {
                self.retire_frames -= 1;
                if self.retire_frames == 0 {
                    self.last_band = None;
                }
            }
            return;
        }
        let (bounds, stack) = self.layout(disp, visible_count);
        for (slot, posted) in self.presentable(now).take(stack.visible).enumerate() {
            let opacity = Self::opacity_for(
                now.saturating_duration_since(posted.at),
                self.reduced_motion,
            );
            if opacity <= 0.001 {
                continue;
            }

            let f = &mut *tessera_design::materials::fade(f, opacity);
            Cards {
                design: &design,
                icons: &self.icons,
                stack,
                bounds: bounds.shifted(opacity).card,
                upward: grows_up(self.anchor),
                dismiss_label: None,
            }
            .draw(f, &posted.notification, slot, visible_count - stack.visible);
        }
    }

    fn update(&mut self, update: ChromeUpdate<'_>) {
        match update {
            ChromeUpdate::AppCatalog(catalog) => self.icons = catalog.icons.clone(),
            ChromeUpdate::ModalReserved(reserved) => self.reserved = reserved,
            ChromeUpdate::Appearance(design) => self.design = *design,
            ChromeUpdate::ReducedMotion(flag) => self.reduced_motion = flag,
            ChromeUpdate::HotZones(policy) => {
                self.anchor = policy.sheet_anchors().notifications;
            }
            ChromeUpdate::Settings(snapshot) => {
                self.anchor = snapshot.hot_zones.sheet_anchors().notifications
            }
            ChromeUpdate::SystemStatus(status) => {
                self.do_not_disturb = status.do_not_disturb;
                if self.do_not_disturb {
                    self.posted.clear();
                }
            }
            ChromeUpdate::DismissBanners => self.posted.clear(),
            ChromeUpdate::Notification(notification) if !self.do_not_disturb => {
                self.post(notification.clone(), Instant::now());
            }
            _ => {}
        }
    }

    fn anim_pending(&self) -> bool {
        if self.reduced_motion {
            return false;
        }
        let now = Instant::now();
        self.presentable(now).any(|posted| {
            let age = now.saturating_duration_since(posted.at);
            age < TOAST_ENTER || age >= TOAST_HOLD
        })
    }

    fn animation_deadline_in(&self) -> Option<Duration> {
        let now = Instant::now();
        self.presentable(now)
            .map(|posted| {
                let age = now.saturating_duration_since(posted.at);
                if self.reduced_motion || age >= TOAST_HOLD {
                    TOAST_TTL.saturating_sub(age)
                } else {
                    TOAST_HOLD.saturating_sub(age)
                }
            })
            .min()
    }

    fn damage_pending(&self) -> bool {
        self.retire_frames > 0
    }

    fn damage_regions(&self, _windows: &[Window], display: (f32, f32)) -> Option<Vec<Rect>> {
        let count = self.presentable(Instant::now()).count();
        if count > 0 {
            self.band(display, count, Self::halo_reach(&self.design))
                .map(|band| vec![band])
        } else if self.retire_frames > 0 {
            self.last_band.map(|band| vec![band])
        } else {
            None
        }
    }

    fn requires_composition(&self) -> bool {
        self.presentable(Instant::now()).next().is_some() || self.retire_frames > 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notification(id: u64) -> Notification {
        Notification {
            id,
            summary: "title".into(),
            body: String::new(),
            app_id: None,
            external_id: None,
            at_ms: 0,
        }
    }

    #[test]
    fn toast_copy_is_unicode_safe_and_bounded() {
        assert_eq!(
            tessera_shell::component::truncate("Fuji connected", 20),
            "Fuji connected"
        );
        assert_eq!(
            tessera_shell::component::truncate("真实通知已经联通", 6),
            "真实通知已…"
        );
    }

    #[test]
    fn a_posted_toast_is_presented_for_its_window_on_the_shell_clock() {
        let mut toast = EchoToast::new();
        let posted = Instant::now();
        toast.post(notification(1), posted);
        assert_eq!(toast.presentable(posted).count(), 1);
        assert_eq!(
            toast
                .presentable(posted + TOAST_TTL - Duration::from_millis(1))
                .count(),
            1
        );
        assert_eq!(toast.presentable(posted + TOAST_TTL).count(), 0);
    }

    #[test]
    fn do_not_disturb_hides_every_toast_and_idles_the_component() {
        let mut toast = EchoToast::new();
        toast.update(ChromeUpdate::Notification(&notification(1)));
        assert!(toast.requires_composition());
        assert!(toast.animation_deadline_in().is_some());
        let status = tessera_shell::SystemStatus {
            do_not_disturb: true,
            ..Default::default()
        };
        toast.update(ChromeUpdate::SystemStatus(&status));
        assert!(!toast.requires_composition());
        assert!(toast.animation_deadline_in().is_none());
        toast.update(ChromeUpdate::Notification(&notification(2)));
        toast.update(ChromeUpdate::SystemStatus(
            &tessera_shell::SystemStatus::default(),
        ));
        assert!(!toast.requires_composition());
    }

    #[test]
    fn the_stack_is_newest_first_and_capped() {
        let mut toast = EchoToast::new();
        let now = Instant::now();
        for id in 0..8 {
            toast.post(notification(id), now);
        }
        let (_, stack) = toast.layout((1920.0, 1080.0), toast.presentable(now).count());
        assert_eq!(toast.presentable(now).count(), 7);
        let ids: Vec<u64> = toast
            .presentable(now)
            .take(stack.visible)
            .map(|posted| posted.notification.id)
            .collect();
        assert_eq!(ids, vec![7, 6, 5, 4, 3]);
    }

    #[test]
    fn banners_follow_the_sheet_spring_and_respect_reduced_motion() {
        let mut spring = Spring::new(0.0);
        for tick in 1..=7 {
            SLIDE.advance(&mut spring, 1.0, 0.05, false);
            let age = Duration::from_millis(tick * 50);
            let enter = EchoToast::opacity_for(age, false);
            let exit = EchoToast::opacity_for(TOAST_HOLD + age, false);
            assert!((enter - spring.value).abs() < 0.001);
            assert!((enter + exit - 1.0).abs() < 0.001);
            assert_eq!(EchoToast::opacity_for(TOAST_HOLD + age, true), 1.0);
        }
        assert_eq!(EchoToast::opacity_for(TOAST_TTL, true), 0.0);
    }

    #[test]
    fn short_displays_reserve_the_dock_and_keep_the_backs_inside_damage() {
        let mut toast = EchoToast::new();
        toast.reserved.bottom = 78;
        let display = (340.0, 320.0);
        let (bounds, stack) = toast.layout(display, 7);
        assert_eq!(stack.visible, 2);
        let bounds = bounds.card;
        assert_eq!(bounds.x, tessera_shell::component::SCREEN_CORNER_INSET);
        assert!(bounds.y + bounds.h <= display.1 - 78.0);
        assert!(toast.band(display, 7, 0.0).unwrap().h >= bounds.y + bounds.h);
    }

    #[test]
    fn expired_toasts_are_released_on_the_next_post() {
        let mut toast = EchoToast::new();
        let first = Instant::now();
        toast.post(notification(1), first);
        toast.post(notification(2), first + TOAST_TTL);
        assert_eq!(toast.posted.len(), 1);
        assert_eq!(toast.posted[0].notification.id, 2);
    }

    #[test]
    fn the_band_owns_the_elevation_halo_of_the_last_toast() {
        let design = Design::dark();
        let halo = EchoToast::halo_reach(&design);
        assert!(halo > 0.0, "a toast floats, so it casts");
        let bare = EchoToast::new().band((1920.0, 1080.0), 2, 0.0).unwrap();
        let owned = EchoToast::new().band((1920.0, 1080.0), 2, halo).unwrap();
        assert_eq!(owned.h, bare.h + halo);
        assert_eq!(owned.x, bare.x - halo);
        let expected_center = tessera_desktop::hot_zone::edge_center_for_offset(
            1920.0,
            tessera_desktop::hot_zone::EdgeOffset::DEFAULT_TOP_CONTROLS,
        )
        .unwrap();
        assert!((bare.x + bare.w * 0.5 - expected_center).abs() < 1.0);
        assert_eq!(owned.x + owned.w, bare.x + bare.w + halo);
        assert!(EchoToast::new().band((1920.0, 1080.0), 0, halo).is_none());
    }

    #[test]
    fn banners_follow_live_history_placement_independently_of_controls() {
        use tessera_desktop::{
            dock::DockPosition::*,
            hot_zone::{EdgeOffset, HotZoneBinding, HotZonePlace, HotZoneTarget},
            settings::SettingsSnapshot,
        };
        let mut toast = EchoToast::new();
        let mut settings = SettingsSnapshot::default();
        let display = (1440., 1080.);
        for (edge, at) in [
            (Bottom, EdgeOffset::END),
            (Left, EdgeOffset::CENTER),
            (Right, EdgeOffset::START),
            (Top, EdgeOffset::QUARTER),
        ] {
            settings.hot_zones.bindings = Some(vec![HotZoneBinding::new(
                HotZonePlace::edge(edge, at),
                HotZoneTarget::Notifications,
            )]);
            toast.update(ChromeUpdate::Settings(&settings));
            let (sheet, stack) = toast.layout(display, 8);
            let history = sheet_layout(
                display,
                Reserved::default(),
                stack.height + 64.,
                SheetAnchor { edge, at },
            );
            assert_eq!(sheet.anchor, history.anchor);
            assert_eq!(sheet.card.x, history.card.x);
            let up = grows_up(sheet.anchor);
            let first = stack.row(sheet.card, 0, up);
            let last = stack.row(sheet.card, stack.visible - 1, up);
            assert_eq!(first.y > last.y, edge == Bottom);
            assert!(last.y >= sheet.card.y && last.y + last.h <= sheet.card.y + sheet.card.h);
            let band = toast.band(display, 8, 20.).unwrap();
            assert!(band.x <= sheet.card.x && band.y <= sheet.card.y);
            assert!(
                band.x + band.w >= sheet.card.x + sheet.card.w
                    && band.y + band.h >= sheet.card.y + sheet.card.h
            );
        }
    }

    #[test]
    fn echo_toast_converges_to_zero_composition_and_idle() {
        let display = (1920.0, 1080.0);
        let center = (960.0, 540.0);
        let dt = 1.0 / 60.0;
        let mut shell = tessera_shell::Shell::headless().unwrap();
        shell.add(Box::new(EchoToast::new()));
        let notification = tessera_desktop::notify::Notification {
            id: 1,
            summary: "Hello".into(),
            body: "World".into(),
            app_id: Some("org.tessera.Test".into()),
            external_id: None,
            at_ms: 0,
        };
        shell.post_notification(&notification);
        shell.prepare_frame(&tessera_shell_preview::testing::input_at(
            display, dt, center,
        ));
        assert!(shell.requires_composition(), "EchoToast should be visible");
        shell.set_system_status(tessera_shell::SystemStatus {
            do_not_disturb: true,
            ..Default::default()
        });
        tessera_shell_preview::testing::assert_converges_to_idle(
            "EchoToast",
            &mut shell,
            display,
            center,
            dt,
            60,
        );
    }
}
