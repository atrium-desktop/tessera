//! Notification Center owns pagination and dismissal. The host owns the modal grab.

use super::{
    card::Cards,
    layout::{GAP, HEIGHT, Stack, grows_up},
};
use crate::component::{ChromeEvents, IconSet, Localizer, Message, ellipsize};
use crate::components::sheet::{HEADER_BUTTON, SheetLayout, display_label};
use optics_ui::{Align, Color, Frame, Icon, IconId, LayoutOpts, Rect};
use std::sync::{Arc, Mutex};
use tessera_design::{Design, SurfaceRole, icons::Glyph, materials, themes};
use tessera_desktop::{
    hot_zone::SheetAnchor,
    notify::{Notification, NotificationQueue},
};

pub(crate) const LIST_HEADER_H: f32 = 56.0;
pub(crate) const EMPTY_LIST_H: f32 = 64.0;

pub(crate) struct NotificationCenter {
    pub(crate) queue: Arc<Mutex<NotificationQueue>>,
    /// Fractional rows accumulate touchpad input between whole-card steps.
    pub(crate) scroll: f32,
    cache: Option<(u64, Arc<Vec<Notification>>)>,
}

impl NotificationCenter {
    pub fn new(queue: Arc<Mutex<NotificationQueue>>) -> Self {
        Self {
            queue,
            scroll: 0.0,
            cache: None,
        }
    }

    pub fn has_entries(&self) -> bool {
        !self
            .queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty()
    }

    pub fn scroll_by(&mut self, anchor: SheetAnchor, rows: f32, pixels: f32) {
        let delta = rows + pixels / (HEIGHT + GAP);
        self.scroll += if grows_up(anchor) { -delta } else { delta };
    }

    /// Fit whole rows and the toolbar in the available space.
    pub fn natural_height(&mut self, available: f32) -> f32 {
        let count = self.snapshot().len();
        let header = LIST_HEADER_H + GAP;
        header
            + if count == 0 {
                EMPTY_LIST_H
            } else {
                Stack::new(count, available - header).height
            }
    }

    /// Clone the notification queue, memoized on its revision.
    pub fn snapshot(&mut self) -> Arc<Vec<Notification>> {
        let queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        let revision = queue.revision();
        match &self.cache {
            Some((cached, list)) if *cached == revision => Arc::clone(list),
            _ => {
                let mut newest_first = queue.snapshot();
                newest_first.reverse();
                let list = Arc::new(newest_first);
                self.cache = Some((revision, Arc::clone(&list)));
                list
            }
        }
    }

    /// Returns true when the user requests the controls sheet.
    pub fn render(
        &mut self,
        f: &mut Frame,
        sheet: SheetLayout,
        i18n: &Localizer,
        out: &mut ChromeEvents,
        design: &Design,
        icons: &IconSet,
    ) -> bool {
        let rect = sheet.card;
        let upward = grows_up(sheet.anchor);
        let hud = design.control_center_colors();
        let base = themes::hud(&hud);
        let notifications = self.snapshot();
        let empty = notifications.is_empty();
        let list = Rect {
            y: if upward {
                rect.y
            } else {
                rect.y + LIST_HEADER_H + GAP
            },
            h: (rect.h - LIST_HEADER_H - GAP).max(0.0),
            ..rect
        };
        let stack = Stack::new(notifications.len(), list.h);
        let max_scroll = notifications.len() - stack.visible;
        self.scroll = self.scroll.clamp(0.0, max_scroll as f32);
        let offset = self.scroll.round() as usize;
        let original = f.theme();
        f.set_theme(base);
        let mut controls = false;
        let header = Rect {
            y: if upward {
                rect.y + (rect.h - LIST_HEADER_H).max(0.0)
            } else {
                rect.y
            },
            h: LIST_HEADER_H.min(rect.h),
            ..rect
        };
        materials::place_floating(
            f,
            "history-header",
            SurfaceRole::Sheet,
            design,
            header,
            f.opacity(),
            materials::canvas_panel(design, &hud),
            |f| {
                f.row()
                    .with_opts(&LayoutOpts {
                        width: rect.w,
                        height: header.h,
                        gap: 6.0,
                        padding: optics_ui::Insets {
                            left: 10.0,
                            right: 12.0,
                            top: 0.0,
                            bottom: 0.0,
                        },
                        cross: Align::Center,
                        ..Default::default()
                    })
                    .show(|f| {
                        controls = header_button(
                            f,
                            "history-controls",
                            i18n.text(Message::ControlCenter),
                            Glyph::Sliders.id(),
                            hud.surface_recessed,
                        );
                        let nav_w = if max_scroll > 0 { 84.0 } else { 0.0 };
                        let title = ellipsize(
                            f,
                            i18n.text(Message::Notifications),
                            design.typography.headline,
                            (rect.w - 154.0 - nav_w).max(1.0),
                        );
                        display_label(f, &title, design.typography.headline);
                        f.flex(1.0);
                        f.spacer(0.0);
                        if max_scroll > 0 {
                            for (up, enabled, id, label, icon) in [
                                (
                                    true,
                                    if upward {
                                        offset < max_scroll
                                    } else {
                                        offset > 0
                                    },
                                    "history-up",
                                    Message::AgentScrollUp,
                                    Icon::ChevronUp,
                                ),
                                (
                                    false,
                                    if upward {
                                        offset > 0
                                    } else {
                                        offset < max_scroll
                                    },
                                    "history-down",
                                    Message::AgentScrollDown,
                                    Icon::ChevronDown,
                                ),
                            ] {
                                f.set_theme(base.with_fg(if enabled {
                                    hud.text
                                } else {
                                    hud.text_muted.with_alpha(96)
                                }));
                                if header_button(
                                    f,
                                    id,
                                    i18n.text(label),
                                    icon.into(),
                                    Color::TRANSPARENT,
                                ) && enabled
                                {
                                    let step = stack.visible as f32;
                                    let change = if up != upward { -step } else { step };
                                    self.scroll =
                                        (offset as f32 + change).clamp(0.0, max_scroll as f32);
                                }
                            }
                        }
                        if !empty {
                            f.set_theme(base.with_fg(hud.accent));
                            if f.button_with_variant(
                                i18n.text(Message::ClearAllNotifications),
                                optics_ui::ButtonVariant::Subtle,
                            ) {
                                out.dismissed_notifications
                                    .extend(notifications.iter().map(|n| n.id));
                            }
                        }
                    });
            },
        );
        if empty {
            f.set_theme(themes::hud_muted(base, &hud));
            materials::place_floating(
                f,
                "history-empty",
                SurfaceRole::Sheet,
                design,
                list,
                f.opacity(),
                materials::canvas_panel(design, &hud),
                |f| {
                    f.centered(rect.w, list.h, |f| {
                        display_label(
                            f,
                            i18n.text(Message::NoNotifications),
                            design.typography.body,
                        )
                    });
                },
            );
        } else {
            let cards = Cards {
                design,
                icons,
                upward,
                stack,
                bounds: list,
                dismiss_label: Some(i18n.text(Message::SettingsDismiss)),
            };
            for (index, n) in notifications
                .iter()
                .skip(offset)
                .take(stack.visible)
                .enumerate()
            {
                if cards.draw(f, n, index, max_scroll - offset) {
                    out.dismissed_notifications.push(n.id);
                }
            }
        }
        f.set_theme(original);
        controls
    }
}

fn header_button(f: &mut Frame, id: &str, label: &str, icon: IconId, bg: Color) -> bool {
    f.row()
        .with_opts(&LayoutOpts {
            width: HEADER_BUTTON,
            height: HEADER_BUTTON,
            bg,
            corner_radii: optics_ui::CornerRadii::uniform(HEADER_BUTTON * 0.5),
            ..Default::default()
        })
        .id_label(id, label)
        .show(|f| f.centered(HEADER_BUTTON, HEADER_BUTTON, |f| f.icon(icon, 18.0)))
        .0
        .clicked
}
