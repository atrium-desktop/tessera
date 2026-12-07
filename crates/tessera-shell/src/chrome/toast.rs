//! Notification toasts: a display-only strip stacked at the top-right, newest
//! on top, with no pointer capture. Each toast is a floating body in the
//! shell's material (ADR-0252) — the same body the system OSD and the
//! Control Center are made of, so a notification reads as part of the same
//! desktop rather than as text pasted over a window. Each toast is visible
//! for [`TOAST_TTL`] and then simply gone; every interaction (dismissal)
//! lives in the Control Center's notifications card, which reads the
//! compositor's much longer retention history.
//!
//! The toast runs in the shell client (ADR-0297). It reacts to each posted
//! notification ([`ChromeUpdate::Notification`]) and times its presentation
//! on the shell's own monotonic clock, so it needs no shared queue and no
//! clock agreement with the compositor. Notifications that existed before
//! the shell connected are history, not toasts.

use std::time::{Duration, Instant};

use optics_ui::{Align, Frame, Input, LayoutOpts, Rect};

use crate::component::{Chrome, ChromeEvents, ChromeUpdate, ellipsize};
use tessera_design::materials;
use tessera_design::{Design, SurfaceRole};
use tessera_desktop::notify::Notification;
use tessera_desktop::window::Window;
use tessera_desktop::workspace::WorkspaceSnapshot;
use tessera_i18n::Localizer;

const TOAST_W: f32 = 300.0;
const TOAST_H: f32 = 64.0;
const TOAST_GAP: f32 = 8.0;
const TOAST_TOP_MARGIN: f32 = crate::component::SCREEN_CORNER_INSET;
const TOAST_RIGHT_MARGIN: f32 = crate::component::SCREEN_CORNER_INSET;
/// The role a toast's body is drawn in: a compact floating reading, like the
/// system OSD.
const TOAST_ROLE: SurfaceRole = SurfaceRole::Chip;
/// Cap the visible stack so a flood does not fill the screen.
const MAX_VISIBLE: usize = 5;
/// How long a toast stays on screen after it was posted.
pub const TOAST_TTL: Duration = Duration::from_secs(3);

/// One presented notification and the shell-local instant it arrived.
#[derive(Debug, Clone)]
struct Posted {
    notification: Notification,
    at: Instant,
}

/// The notification toast strip: the notifications posted within the last
/// [`TOAST_TTL`], newest first. It captures no input.
pub struct Toast {
    posted: Vec<Posted>,
    do_not_disturb: bool,
    /// The design snapshot the toast paints from, from
    /// [`ChromeUpdate::Appearance`].
    design: Design,
}

impl Default for Toast {
    fn default() -> Self {
        Self::new()
    }
}

impl Toast {
    pub fn new() -> Toast {
        Toast {
            posted: Vec::new(),
            do_not_disturb: false,
            design: Design::dark(),
        }
    }

    /// The stacked strip's painted band for `count` visible toasts.
    fn band(display: (f32, f32), count: usize, halo: f32) -> Option<Rect> {
        (count > 0).then(|| {
            // The painted elevation halo reaches past each body; the band owns
            // it so a leaving toast leaves no shadow behind.
            let width = (TOAST_W + TOAST_RIGHT_MARGIN + halo).min(display.0.max(1.0));
            let height = TOAST_TOP_MARGIN
                + count as f32 * TOAST_H
                + (count.saturating_sub(1)) as f32 * TOAST_GAP
                + halo;
            Rect {
                x: (display.0 - width).max(0.0),
                y: 0.0,
                w: width.ceil(),
                h: height.ceil(),
            }
        })
    }

    /// How far a toast's elevation halo reaches past its body, below and to
    /// the left (the band already runs to the top and right screen edges).
    fn halo_reach(design: &Design) -> f32 {
        let style = design.surfaces.for_role(TOAST_ROLE);
        (style.shadow_blur + style.shadow_offset_y).ceil()
    }

    /// The toasts presentable at `now`, newest first and capped.
    fn presentable(&self, now: Instant) -> impl Iterator<Item = &Posted> {
        let dnd = self.do_not_disturb;
        self.posted
            .iter()
            .rev()
            .filter(move |posted| !dnd && now.saturating_duration_since(posted.at) < TOAST_TTL)
            .take(MAX_VISIBLE)
    }

    fn post(&mut self, notification: Notification, at: Instant) {
        // Drop what can never be presented again so a long session does not
        // accumulate every notification it ever toasted.
        self.posted
            .retain(|posted| at.saturating_duration_since(posted.at) < TOAST_TTL);
        self.posted.push(Posted { notification, at });
    }
}

impl Chrome for Toast {
    fn render(
        &mut self,
        f: &mut Frame,
        input: &Input,
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
        _i18n: &Localizer,
        _out: &mut ChromeEvents,
    ) {
        let disp = input.as_raw().display_size;
        let design = self.design;
        let now = Instant::now();
        for (slot, posted) in self.presentable(now).enumerate() {
            let n = &posted.notification;
            let rect = Rect {
                x: disp.x - TOAST_W - TOAST_RIGHT_MARGIN,
                y: TOAST_TOP_MARGIN + slot as f32 * (TOAST_H + TOAST_GAP),
                w: TOAST_W,
                h: TOAST_H,
            };
            let mut body = materials::panel(&design);
            body.corner_radii = optics_ui::CornerRadii::uniform(design.radii.card);
            let overlay_id = format!("tessera-toast-{}", n.id);
            materials::place_floating(f, &overlay_id, TOAST_ROLE, &design, rect, 1.0, body, |f| {
                let title = match &n.app_id {
                    Some(app) => format!("{} · {app}", n.summary),
                    None => n.summary.clone(),
                };
                f.column()
                    .with_opts(&LayoutOpts {
                        width: rect.w,
                        height: rect.h,
                        gap: 3.0,
                        padding: optics_ui::Insets::all(9.0),
                        cross: Align::Start,
                        ..Default::default()
                    })
                    .show(|f| {
                        let text_width = (rect.w - 18.0).max(0.0);
                        let title = ellipsize(f, &title, design.typography.label, text_width);
                        f.label_with(
                            &title,
                            &optics_ui::LabelOpts {
                                size: design.typography.label,
                                ..Default::default()
                            },
                        );
                        if !n.body.is_empty() {
                            let body =
                                ellipsize(f, &n.body, design.typography.footnote, text_width);
                            f.label_with(
                                &body,
                                &optics_ui::LabelOpts {
                                    size: design.typography.footnote,
                                    ..Default::default()
                                },
                            );
                        }
                    });
            });
        }
    }

    fn update(&mut self, update: ChromeUpdate<'_>) {
        match update {
            ChromeUpdate::Appearance(design) => self.design = *design,
            ChromeUpdate::SystemStatus(status) => self.do_not_disturb = status.do_not_disturb,
            ChromeUpdate::Notification(notification) => {
                self.post(notification.clone(), Instant::now());
            }
            _ => {}
        }
    }

    fn animation_deadline_in(&self) -> Option<Duration> {
        // Wake exactly when the oldest presented toast leaves its window; the
        // host rebuilds on that deadline.
        let now = Instant::now();
        self.presentable(now)
            .map(|posted| TOAST_TTL.saturating_sub(now.saturating_duration_since(posted.at)))
            .min()
    }

    fn damage_regions(&self, _windows: &[Window], display: (f32, f32)) -> Option<Vec<Rect>> {
        let count = self.presentable(Instant::now()).count();
        Self::band(display, count, Self::halo_reach(&self.design)).map(|band| vec![band])
    }

    fn requires_composition(&self) -> bool {
        self.presentable(Instant::now()).next().is_some()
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
            crate::component::truncate("Fuji connected", 20),
            "Fuji connected"
        );
        assert_eq!(
            crate::component::truncate("真实通知已经联通", 6),
            "真实通知已…"
        );
    }

    #[test]
    fn a_posted_toast_is_presented_for_its_window_on_the_shell_clock() {
        let mut toast = Toast::new();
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
        let mut toast = Toast::new();
        toast.update(ChromeUpdate::Notification(&notification(1)));
        assert!(toast.requires_composition());
        assert!(toast.animation_deadline_in().is_some());
        let status = crate::SystemStatus {
            do_not_disturb: true,
            ..Default::default()
        };
        toast.update(ChromeUpdate::SystemStatus(&status));
        assert!(!toast.requires_composition());
        assert!(toast.animation_deadline_in().is_none());
    }

    #[test]
    fn the_stack_is_newest_first_and_capped() {
        let mut toast = Toast::new();
        let now = Instant::now();
        for id in 0..8 {
            toast.post(notification(id), now);
        }
        let ids: Vec<u64> = toast
            .presentable(now)
            .map(|posted| posted.notification.id)
            .collect();
        assert_eq!(ids, vec![7, 6, 5, 4, 3]);
    }

    #[test]
    fn expired_toasts_are_released_on_the_next_post() {
        let mut toast = Toast::new();
        let first = Instant::now();
        toast.post(notification(1), first);
        toast.post(notification(2), first + TOAST_TTL);
        assert_eq!(toast.posted.len(), 1);
        assert_eq!(toast.posted[0].notification.id, 2);
    }

    #[test]
    fn the_band_owns_the_elevation_halo_of_the_last_toast() {
        let design = Design::dark();
        let halo = Toast::halo_reach(&design);
        assert!(halo > 0.0, "a toast floats, so it casts");
        let bare = Toast::band((1920.0, 1080.0), 2, 0.0).unwrap();
        let owned = Toast::band((1920.0, 1080.0), 2, halo).unwrap();
        assert_eq!(owned.h, bare.h + halo);
        assert_eq!(owned.w, bare.w + halo);
        assert_eq!(owned.x + owned.w, 1920.0, "the band still runs to the edge");
        assert!(Toast::band((1920.0, 1080.0), 0, halo).is_none());
    }
}
