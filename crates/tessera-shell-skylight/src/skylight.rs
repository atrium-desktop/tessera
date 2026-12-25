//! The Skylight HUD: one floating status body at its Hot Zone mount (ADR-0312).
//!
//! It appears in two forms:
//!
//! - **A moment**: one reading raised by a change, shown for about two
//!   seconds and never taking input. Host and compositor readings (volume,
//!   brightness, a wireless or Bluetooth link, an audio output, a battery
//!   crossing `[battery] warn_at`; formerly the system OSD), and the HUD's own
//!   output switching workspace, which the HUD observes in the workspace
//!   snapshot. A newer moment replaces the current one.
//! - **The card**: a summary opened by a click on the component's Hot Zone,
//!   `Double Super` or its key binding, which also close it: the time and
//!   date, workspace dots, icons for the readings that differ from normal, and
//!   a battery gauge with what its level means in time. Like a popup, it stays
//!   until dismissed and a press anywhere outside it closes it; a click on it
//!   opens Dial. A reading that arrives while it is open is shown
//!   inside it for a moment instead of replacing it.
//!
//! The body grows out of the mounted edge, reshapes between forms, and folds
//! back into the edge when it leaves. Recording and the microphone are not the
//! HUD's: the always-on [`super::PrivacyIndicator`] reports them (ADR-0313).
//!
//! Invariants enforced:
//! - `[INV-SKYLIGHT-01]` A moment never takes input; the open card takes the
//!   pointer over the output, so an outside press dismisses it, and never the
//!   keyboard.
//! - `[INV-SKYLIGHT-02]` Zero idle cost: once folded, no composition, damage,
//!   frames, wake or input region.

use optics_ui::{Align, CornerRadii, Frame, Input, Rect};
use tessera_design::{Design, SurfaceRole, materials};
use tessera_desktop::hot_zone::{HotZoneBinding, HotZoneCapability, HotZoneTarget};
use tessera_desktop::system::SystemStatus;
use tessera_desktop::window::Window;
use tessera_desktop::workspace::{WorkspaceId, WorkspaceSnapshot};
use tessera_i18n::Localizer;

use std::time::{Duration, Instant};

use super::skylight_model::{
    Anchor, CARD_DOTS_H, CARD_ICON, CARD_ICON_GAP, CARD_LINE_H, CARD_PAD, CARD_TIME_H, GAUGE_H,
    GAUGE_SPAN, GAUGE_W, MAX_DOTS, MOMENT_BAR_GAP, MOMENT_BAR_H, MOMENT_DETAIL_H, MOMENT_GLYPH,
    MOMENT_PAD, MOMENT_TITLE_H, MomentBody, PrivacyState, Readings, SlotInsets, card_size,
    chrome_output, dots_at, fill_at, gauge_at, mark_at, moment_size, text_at,
};
use crate::OsdParams;
use crate::clock::clock_strings_for;
use tessera_shell::component::{Chrome, ChromeEvents, ChromeUpdate, full_output_region};
use tessera_shell::widgets::geom::contains;

/// How long a moment holds before it folds. Long enough to read a two-word
/// headline and a number.
const MOMENT: Duration = Duration::from_millis(2_200);

/// The body has arrived when every edge is within this distance (px).
const SETTLED_PX: f32 = 0.5;
/// Content fades in over the last stretch of the body's travel (px).
const CONTENT_FADE_PX: f32 = 24.0;
/// Retirement drain frames after the body folds (ADR-0227).
const RETIRE_DRAIN_FRAMES: u8 = 4;

/// What the body is showing.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Form {
    Moment(MomentBody),
    /// The card, with a reading shown inside it until it expires.
    Card(Option<MomentBody>),
}

fn lerp_rect(a: Rect, b: Rect, t: f32) -> Rect {
    let mix = |a: f32, b: f32| a + (b - a) * t;
    Rect {
        x: mix(a.x, b.x),
        y: mix(a.y, b.y),
        w: mix(a.w, b.w),
        h: mix(a.h, b.h),
    }
}

fn distance(a: Rect, b: Rect) -> f32 {
    [
        (a.x - b.x).abs(),
        (a.y - b.y).abs(),
        (a.x + a.w - b.x - b.w).abs(),
        (a.y + a.h - b.y - b.h).abs(),
    ]
    .into_iter()
    .fold(0.0, f32::max)
}

fn union(a: Rect, b: Rect) -> Rect {
    let x0 = a.x.min(b.x);
    let y0 = a.y.min(b.y);
    Rect {
        x: x0,
        y: y0,
        w: (a.x + a.w).max(b.x + b.w) - x0,
        h: (a.y + a.h).max(b.y + b.h) - y0,
    }
}

/// Time until the wall clock's next minute, when the card's time changes.
fn until_next_minute() -> Duration {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    Duration::from_millis(60_000 - (now.as_millis() % 60_000) as u64)
}

/// The Skylight HUD chrome component.
pub struct Skylight {
    /// What is wanted on screen; `None` folds the body away.
    form: Option<Form>,
    /// When the current moment, or the card's inline reading, expires.
    ///
    /// Timers read the monotonic clock, never the frame delta: the host clamps
    /// `dt` for motion, so a timer summing it would outlive its deadline by
    /// every idle gap it slept through.
    until: Option<Instant>,
    /// The body's live box, `None` while folded away.
    body: Option<Rect>,
    /// The box the body has to repaint from on the next frame.
    previous: Option<Rect>,
    /// The size of the last form shown, so a fold heads to its own edge.
    fold_size: (f32, f32),
    retire_frames: u8,
    mount: Option<HotZoneBinding>,
    system_status: SystemStatus,
    desktop_control: bool,
    /// The HUD's output and the workspace it showed, so a switch there raises
    /// the workspace moment. A different output is a hotplug, not a switch.
    workspace_seen: Option<(String, WorkspaceId)>,
    /// Immersive chrome owns the output; the card stands aside.
    immersive: bool,
    reduced_motion: bool,
    design: Design,
    display: (f32, f32),
    readings: Readings,
    pending_open_dial: bool,
}

impl Default for Skylight {
    fn default() -> Self {
        Self::new()
    }
}

impl Skylight {
    #[must_use]
    pub fn new() -> Self {
        Self {
            form: None,
            until: None,
            body: None,
            previous: None,
            fold_size: (0.0, 0.0),
            retire_frames: 0,
            mount: None,
            system_status: SystemStatus::default(),
            desktop_control: false,
            workspace_seen: None,
            immersive: false,
            reduced_motion: false,
            design: Design::dark(),
            display: (0.0, 0.0),
            readings: Readings::default(),
            pending_open_dial: false,
        }
    }

    /// Raise a transient system OSD moment, replacing whatever reading is shown.
    pub fn show_osd(&mut self, params: OsdParams) {
        self.moment(MomentBody::Reading(params), Instant::now());
    }

    /// Whether a moment or card is currently active.
    #[must_use]
    pub fn is_osd_active(&self) -> bool {
        self.form.is_some()
    }

    /// Whether clicking the open Skylight card asked to open Dial this frame.
    pub fn take_open_dial(&mut self) -> bool {
        std::mem::take(&mut self.pending_open_dial)
    }

    /// Raise a moment. An open card keeps its place and shows the reading
    /// inside; the workspace moment it does not need, its dots already move.
    fn moment(&mut self, moment: MomentBody, now: Instant) {
        match &mut self.form {
            Some(Form::Card(_)) if moment == MomentBody::Workspace => return,
            Some(Form::Card(inline)) => *inline = Some(moment),
            _ => self.form = Some(Form::Moment(moment)),
        }
        self.until = Some(now + MOMENT);
    }

    /// Retire the moment, or the card's inline reading, once due.
    fn expire(&mut self, now: Instant) {
        if self.until.is_none_or(|until| now < until) {
            return;
        }
        self.until = None;
        match &mut self.form {
            Some(Form::Moment(_)) => self.form = None,
            Some(Form::Card(inline)) => *inline = None,
            None => {}
        }
    }

    /// Open the card, replacing a moment. Not while immersive chrome (Pivot,
    /// a sheet, the Vista, a modal prompt) owns the output: the card would
    /// open beneath it and share its pointer.
    pub fn open(&mut self) {
        if !self.card_open() && !self.immersive {
            self.form = Some(Form::Card(None));
            self.until = None;
        }
    }

    pub fn close(&mut self) {
        if self.card_open() {
            self.form = None;
        }
    }

    pub fn toggle(&mut self) {
        if self.card_open() {
            self.close();
        } else {
            self.open();
        }
    }

    #[must_use]
    pub fn card_open(&self) -> bool {
        matches!(self.form, Some(Form::Card(_)))
    }

    fn anchor(&self) -> Anchor {
        Anchor::resolve(self.mount, self.display)
    }

    fn privacy_state(&self) -> PrivacyState {
        PrivacyState::from_status(&self.system_status, self.desktop_control)
    }

    /// The centered privacy capsule at this mount when privacy activity is live.
    fn privacy_capsule(&self) -> Option<Rect> {
        self.privacy_state().capsule_rect(self.mount, self.display)
    }

    fn slot_insets(&self, base_pad: f32) -> SlotInsets {
        SlotInsets::for_capsule(self.anchor(), self.privacy_capsule(), base_pad)
    }

    /// The card's own height, without an inline reading.
    fn card_height(&self) -> f32 {
        let insets = self.slot_insets(CARD_PAD);
        card_size(&self.readings).1 + insets.height_delta()
    }

    fn size(&self, form: &Form) -> (f32, f32) {
        match form {
            Form::Moment(moment) => {
                let (w, h) = moment_size(moment, &self.readings);
                let insets = self.slot_insets(MOMENT_PAD);
                (w + insets.width_delta(), h + insets.height_delta())
            }
            Form::Card(None) => {
                let (w, h) = card_size(&self.readings);
                let insets = self.slot_insets(CARD_PAD);
                (w + insets.width_delta(), h + insets.height_delta())
            }
            // The reading continues the card below its content.
            Form::Card(Some(inline)) => {
                let (w, h) = card_size(&self.readings);
                let card_insets = self.slot_insets(CARD_PAD);
                let moment_insets = self.slot_insets(MOMENT_PAD);
                (
                    w + card_insets.width_delta(),
                    h + card_insets.top + moment_size(inline, &self.readings).1 - CARD_PAD
                        + moment_insets.bottom,
                )
            }
        }
    }

    /// Where the wanted form sits.
    fn target(&self) -> Option<Rect> {
        let form = self.form.as_ref()?;
        Some(self.anchor().place(self.size(form), self.display))
    }

    /// The box the body grows from and folds back into: the centered privacy
    /// capsule when privacy activity is live (ADR-0327), otherwise a zero-size
    /// point on the mounted edge.
    fn origin(&self) -> Rect {
        if let Some(capsule) = self.privacy_capsule() {
            return capsule;
        }
        let size = self
            .form
            .as_ref()
            .map_or(self.fold_size, |form| self.size(form));
        self.anchor().origin(size, self.display)
    }

    fn goal(&self) -> Rect {
        self.target().unwrap_or_else(|| self.origin())
    }

    fn animating(&self) -> bool {
        match self.body {
            Some(body) => distance(body, self.goal()) > SETTLED_PX,
            None => self.form.is_some(),
        }
    }

    fn halo(&self, rect: Rect) -> Rect {
        materials::elevation_bounds(&self.design, SurfaceRole::Chip, rect, 1.0)
    }

    /// Raise the workspace moment when the HUD's own output switched.
    fn observe_workspace(&mut self, workspaces: &WorkspaceSnapshot, now: Instant) {
        let seen = chrome_output(&self.system_status, workspaces)
            .and_then(|output| Some((output.connector.clone(), output.current?)));
        if let (Some((was_on, was)), Some((on, is))) = (&self.workspace_seen, &seen)
            && was_on == on
            && was != is
        {
            self.moment(MomentBody::Workspace, now);
        }
        self.workspace_seen = seen;
    }

    fn render_moment(
        &self,
        frame: &mut Frame,
        rect: Rect,
        insets: SlotInsets,
        moment: &MomentBody,
        opacity: f32,
        i18n: &Localizer,
    ) {
        let design = &self.design;
        let frame = &mut *tessera_design::materials::fade(frame, opacity);
        let inner = Rect {
            x: rect.x + MOMENT_PAD + insets.left,
            y: rect.y + MOMENT_PAD + insets.top,
            w: (rect.w - MOMENT_PAD * 2.0 - insets.width_delta()).max(0.0),
            h: (rect.h - MOMENT_PAD * 2.0 - insets.height_delta()).max(0.0),
        };
        let head = Rect {
            h: MOMENT_TITLE_H,
            ..inner
        };
        mark_at(
            frame,
            "tessera-skylight-moment-mark",
            Rect {
                x: head.x,
                y: head.y + (head.h - MOMENT_GLYPH) * 0.5,
                w: MOMENT_GLYPH,
                h: MOMENT_GLYPH,
            },
            moment.mark(&self.system_status),
            design,
        );
        let text_x = head.x + MOMENT_GLYPH + 10.0;
        let level = moment.level();
        // The headline already carries any number ("Volume · 40%"); the bar
        // below shows the level.
        text_at(
            frame,
            "tessera-skylight-moment-title",
            Rect {
                x: text_x,
                w: head.x + head.w - text_x,
                ..head
            },
            &moment.title(&self.readings, i18n),
            design.typography.label,
            500.0,
            design.colors.menu_text,
            Align::Start,
        );
        let mut y = head.y + head.h;
        if let Some(detail) = moment.detail() {
            text_at(
                frame,
                "tessera-skylight-moment-detail",
                Rect {
                    x: text_x,
                    y,
                    w: head.x + head.w - text_x,
                    h: MOMENT_DETAIL_H,
                },
                detail,
                design.typography.footnote,
                0.0,
                design.colors.menu_text.with_alpha(160),
                Align::Start,
            );
            y += MOMENT_DETAIL_H;
        }
        y += MOMENT_BAR_GAP;
        let bar = Rect {
            x: inner.x,
            y,
            w: inner.w,
            h: MOMENT_BAR_H,
        };
        if let Some(level) = level {
            // The bar turns a number into a feeling; the critical tone is the
            // one the compositor escalated.
            fill_at(
                frame,
                "tessera-skylight-moment-track",
                bar,
                design.colors.slider_track,
                MOMENT_BAR_H * 0.5,
            );
            let fill = moment.bar_fill(design);
            fill_at(
                frame,
                "tessera-skylight-moment-fill",
                Rect {
                    w: (bar.w * f32::from(level.min(100)) / 100.0).round(),
                    ..bar
                },
                fill,
                MOMENT_BAR_H * 0.5,
            );
        } else if matches!(moment, MomentBody::Workspace)
            && (2..=MAX_DOTS).contains(&self.readings.workspace.1)
        {
            dots_at(
                frame,
                "tessera-skylight-moment-dot",
                bar,
                self.readings.workspace,
                design,
            );
        }
    }

    fn render_card(
        &self,
        frame: &mut Frame,
        rect: Rect,
        insets: SlotInsets,
        opacity: f32,
        i18n: &Localizer,
    ) {
        let design = &self.design;
        let readings = &self.readings;
        let frame = &mut *tessera_design::materials::fade(frame, opacity);
        let (time, date) = clock_strings_for(i18n.language());
        let inner = Rect {
            x: rect.x + CARD_PAD + insets.left,
            y: rect.y + CARD_PAD + insets.top,
            w: (rect.w - CARD_PAD * 2.0 - insets.width_delta()).max(0.0),
            h: (rect.h - CARD_PAD * 2.0 - insets.height_delta()).max(0.0),
        };
        let secondary = design.colors.menu_text.with_alpha(160);

        // Row one: the time, then the status icons and the battery.
        let top = Rect {
            h: CARD_TIME_H,
            ..inner
        };
        text_at(
            frame,
            "tessera-skylight-time",
            top,
            &time,
            design.typography.hero,
            600.0,
            design.colors.menu_text,
            Align::Start,
        );
        let mut right = inner.x + inner.w;
        if let Some(battery) = &readings.battery {
            let percent_w = 34.0;
            right -= percent_w;
            text_at(
                frame,
                "tessera-skylight-battery-percent",
                Rect {
                    x: right,
                    w: percent_w,
                    ..top
                },
                &format!("{}%", battery.percent),
                design.typography.label,
                500.0,
                design.colors.menu_text,
                Align::End,
            );
            right -= 4.0 + GAUGE_SPAN;
            gauge_at(
                frame,
                Rect {
                    x: right,
                    y: top.y + (top.h - GAUGE_H) * 0.5,
                    w: GAUGE_W,
                    h: GAUGE_H,
                },
                battery,
                design,
            );
            right -= CARD_ICON_GAP;
        }
        for (i, mark) in readings.icons.iter().enumerate().rev() {
            right -= CARD_ICON;
            let cell = Rect {
                x: right,
                y: top.y + (top.h - CARD_ICON) * 0.5,
                w: CARD_ICON,
                h: CARD_ICON,
            };
            mark_at(
                frame,
                &format!("tessera-skylight-icon-{i}"),
                cell,
                *mark,
                design,
            );
            right -= CARD_ICON_GAP;
        }

        // Row two: the date (battery status is already carried by the gauge and percentage).
        let line = Rect {
            y: top.y + top.h + 2.0,
            h: CARD_LINE_H,
            ..inner
        };
        text_at(
            frame,
            "tessera-skylight-date",
            line,
            &date,
            design.typography.footnote,
            0.0,
            secondary,
            Align::Start,
        );

        // Row three: where you are among the workspaces.
        let (current, total) = readings.workspace;
        if total > 1 {
            let row = Rect {
                y: line.y + line.h + 2.0,
                h: CARD_DOTS_H - 2.0,
                ..inner
            };
            if total > MAX_DOTS {
                text_at(
                    frame,
                    "tessera-skylight-workspace",
                    row,
                    &i18n.skylight_workspace_position(current, total),
                    design.typography.caption,
                    0.0,
                    secondary,
                    Align::Center,
                );
            } else {
                dots_at(
                    frame,
                    "tessera-skylight-dot",
                    row,
                    readings.workspace,
                    design,
                );
            }
        }
    }
}

impl Chrome for Skylight {
    fn persistent_decoration(&self) -> bool {
        true
    }

    fn hot_zone_capability(&self) -> Option<HotZoneCapability> {
        Some(HotZoneTarget::Skylight.capability())
    }

    fn update(&mut self, update: ChromeUpdate<'_>) {
        match update {
            ChromeUpdate::DesktopControl(active) => self.desktop_control = active,
            ChromeUpdate::SystemStatus(status) => self.system_status = status.clone(),
            ChromeUpdate::ReducedMotion(reduced) => self.reduced_motion = reduced,
            ChromeUpdate::Appearance(design) => self.design = *design,
            ChromeUpdate::HotZones(policy) => {
                self.mount = policy.mount_of(HotZoneTarget::Skylight);
            }
            ChromeUpdate::ImmersiveActive(immersive) => {
                self.immersive = immersive;
                if immersive {
                    self.close();
                }
            }
            _ => {}
        }
    }

    fn prepare_frame(
        &mut self,
        input: &Input,
        _windows: &[Window],
        workspaces: &WorkspaceSnapshot,
    ) {
        let dt = input.dt().max(0.0);
        let now = Instant::now();
        self.display = input.display_size();
        self.observe_workspace(workspaces, now);
        self.expire(now);

        self.previous = self.body;
        if let Some(form) = &self.form {
            self.fold_size = self.size(form);
        }
        if self.form.is_none() && self.body.is_none() {
            self.retire_frames = self.retire_frames.saturating_sub(1);
            return;
        }
        let goal = self.goal();
        let from = self.body.unwrap_or_else(|| self.origin());
        let mut next = lerp_rect(
            from,
            goal,
            tessera_design::motion::MORPH.blend(dt, self.reduced_motion),
        );
        if distance(next, goal) <= SETTLED_PX {
            next = goal;
        }
        if self.form.is_none() && next == goal {
            // Folded back into the edge: drain the vacated pixels.
            self.body = None;
            self.retire_frames = RETIRE_DRAIN_FRAMES;
        } else {
            self.body = Some(next);
        }
    }

    fn render(
        &mut self,
        frame: &mut Frame,
        input: &Input,
        _windows: &[Window],
        workspaces: &WorkspaceSnapshot,
        i18n: &Localizer,
        out: &mut ChromeEvents,
    ) {
        self.display = input.display_size();
        self.readings = Readings::derive(&self.system_status, workspaces);

        // The open card is a popup: a press on it goes where every reading
        // has a control, a press anywhere else dismisses it.
        let left_pressed = input.mouse_pressed(optics_ui::MouseButton::Left);
        let any_pressed = left_pressed
            || input.mouse_pressed(optics_ui::MouseButton::Right)
            || input.mouse_pressed(optics_ui::MouseButton::Middle);
        if self.card_open() && any_pressed {
            let (cx, cy) = input.cursor();
            let on_card = self.target().is_some_and(|card| contains(card, cx, cy));
            if on_card && left_pressed {
                self.pending_open_dial = true;
            }
            self.close();
            out.scene_changed = true;
        }
        let Some(body) = self.body else {
            return;
        };

        let design = self.design;
        let mut style = materials::surface(&design, SurfaceRole::Chip);
        style.corner_radii = CornerRadii::uniform(design.radii.card.min(body.h * 0.5).max(0.0));
        // When morphing out of the live privacy capsule, stay solid so the
        // shell seamlessly expands from the resting pill; otherwise fade with size.
        let full = self.target().unwrap_or(body);
        let presence = if self.privacy_capsule().is_some() {
            1.0
        } else {
            ((body.w * body.h) / (full.w * full.h).max(1.0))
                .sqrt()
                .clamp(0.0, 1.0)
        };
        materials::place_floating(
            &mut materials::fade(frame, presence),
            "tessera-skylight",
            SurfaceRole::Chip,
            &design,
            body,
            style,
            |_| {},
        );

        // The content fades in over the last stretch of the body's travel.
        let Some(target) = self.target() else {
            return;
        };
        let content = (1.0 - distance(body, target) / CONTENT_FADE_PX).clamp(0.0, 1.0);
        if content <= 0.001 {
            return;
        }
        match self.form.clone() {
            Some(Form::Card(inline)) => {
                let card_insets = self.slot_insets(CARD_PAD);
                let top_card_insets = if inline.is_some() {
                    SlotInsets {
                        bottom: 0.0,
                        ..card_insets
                    }
                } else {
                    card_insets
                };
                let card_h = if inline.is_some() {
                    card_size(&self.readings).1 + top_card_insets.top
                } else {
                    self.card_height()
                };
                let card = Rect {
                    h: card_h,
                    ..target
                };
                self.render_card(frame, card, top_card_insets, content, i18n);
                if let Some(inline) = inline {
                    let moment_insets = SlotInsets {
                        top: 0.0,
                        ..self.slot_insets(MOMENT_PAD)
                    };
                    let reading = Rect {
                        y: card.y + card.h - CARD_PAD,
                        h: target.h - card.h + CARD_PAD,
                        ..target
                    };
                    self.render_moment(frame, reading, moment_insets, &inline, content, i18n);
                }
            }
            Some(Form::Moment(moment)) => {
                let insets = self.slot_insets(MOMENT_PAD);
                self.render_moment(frame, target, insets, &moment, content, i18n);
            }
            None => {}
        }
    }

    fn anim_pending(&self) -> bool {
        self.animating()
    }

    fn damage_pending(&self) -> bool {
        self.retire_frames > 0
    }

    fn requires_composition(&self) -> bool {
        self.body.is_some() || self.form.is_some() || self.retire_frames > 0
    }

    fn animation_deadline_in(&self) -> Option<std::time::Duration> {
        if self.animating() {
            return None;
        }
        let expires = self.until.map_or(Duration::MAX, |until| {
            until
                .saturating_duration_since(Instant::now())
                .max(Duration::from_millis(1))
        });
        Some(match self.form.as_ref()? {
            Form::Moment(_) => expires,
            // The card's clock reads minutes: wake when it turns over.
            Form::Card(_) => expires.min(until_next_minute()),
        })
    }

    fn damage_regions(&self, _windows: &[Window], display: (f32, f32)) -> Option<Vec<Rect>> {
        let reach = [self.body, self.previous, self.target()]
            .into_iter()
            .flatten()
            .reduce(union);
        let Some(reach) = reach else {
            return Some(Vec::new());
        };
        let halo = self.halo(reach);
        let x0 = halo.x.max(0.0);
        let y0 = halo.y.max(0.0);
        Some(vec![Rect {
            x: x0,
            y: y0,
            w: ((halo.x + halo.w).min(display.0) - x0).max(0.0),
            h: ((halo.y + halo.h).min(display.1) - y0).max(0.0),
        }])
    }

    fn painted_regions(&self, _windows: &[Window], _display: (f32, f32)) -> Option<Vec<Rect>> {
        Some(
            self.body
                .map(|body| vec![self.halo(body)])
                .unwrap_or_default(),
        )
    }

    fn pointer_damage_regions(
        &self,
        _x: f32,
        _y: f32,
        _display: (f32, f32),
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
    ) -> Option<Vec<Rect>> {
        // Hover changes nothing it paints; a press goes through `render`.
        Some(Vec::new())
    }

    fn captures_pointer(
        &self,
        _x: f32,
        _y: f32,
        _display: (f32, f32),
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
    ) -> bool {
        self.card_open()
    }

    fn input_region(
        &self,
        display: (f32, f32),
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
    ) -> Vec<Rect> {
        full_output_region(self.card_open(), display)
    }

    fn captures_keyboard(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{OsdKind, OsdParams};
    use tessera_desktop::dock::DockPosition;
    use tessera_desktop::hot_zone::HotZonePlace;
    use tessera_desktop::workspace::{OutputId, OutputSnapshot, WorkspaceEntry};

    const DISPLAY: (f32, f32) = (1920.0, 1080.0);

    fn mounted() -> Skylight {
        let mut hud = Skylight::new();
        hud.mount = Some(HotZoneBinding::new(
            HotZonePlace::edge_center(DockPosition::Top),
            HotZoneTarget::Skylight,
        ));
        hud.display = DISPLAY;
        hud
    }

    /// Expire what is due at `now` and settle the body on its goal.
    fn settle(hud: &mut Skylight, now: Instant) {
        hud.expire(now);
        hud.body = hud.target();
    }

    fn volume(level: u8) -> OsdParams {
        OsdParams {
            kind: OsdKind::Volume,
            title: format!("Volume · {level}%"),
            detail: None,
            level: Some(level),
            critical: false,
        }
    }

    fn reading(level: u8) -> MomentBody {
        MomentBody::Reading(volume(level))
    }

    fn snapshot(current: u64) -> WorkspaceSnapshot {
        WorkspaceSnapshot {
            outputs: vec![OutputSnapshot {
                id: OutputId(1),
                connector: "eDP-1".into(),
                current: Some(WorkspaceId(current)),
                workspaces: (1..=3)
                    .map(|id| WorkspaceEntry {
                        id: WorkspaceId(id),
                        label: None,
                        tiled: false,
                        toplevels: Vec::new(),
                    })
                    .collect(),
            }],
        }
    }

    fn no_workspaces() -> WorkspaceSnapshot {
        WorkspaceSnapshot {
            outputs: Vec::new(),
        }
    }

    #[test]
    fn folded_it_costs_nothing_and_takes_no_input() {
        let hud = mounted();
        assert!(!hud.requires_composition());
        assert!(!hud.anim_pending());
        assert!(!hud.damage_pending());
        assert!(!hud.is_osd_active());
        assert_eq!(hud.animation_deadline_in(), None);
        assert!(hud.input_region(DISPLAY, &[], &no_workspaces()).is_empty());
        assert!(!hud.captures_keyboard());
    }

    #[test]
    fn a_moment_lasts_its_time_on_the_clock_and_never_takes_input() {
        let mut hud = mounted();
        let t0 = Instant::now();
        hud.moment(reading(40), t0);
        settle(&mut hud, t0 + Duration::from_millis(100));
        hud.moment(reading(45), t0 + Duration::from_millis(100));
        assert_eq!(
            hud.form,
            Some(Form::Moment(reading(45))),
            "a burst of steps is one moment"
        );
        assert!(hud.input_region(DISPLAY, &[], &no_workspaces()).is_empty());
        assert!(!hud.captures_pointer(960.0, 20.0, DISPLAY, &[], &no_workspaces()));
        let raised = t0 + Duration::from_millis(100);
        settle(&mut hud, raised + MOMENT - Duration::from_millis(1));
        assert!(hud.is_osd_active(), "still inside its window");
        // However few frames were drawn meanwhile, the deadline is the clock's.
        settle(&mut hud, raised + MOMENT);
        assert!(
            !hud.is_osd_active(),
            "it leaves on time without being dismissed"
        );
    }

    #[test]
    fn the_open_card_is_a_popup_until_dismissed() {
        let mut hud = mounted();
        hud.toggle();
        assert!(hud.card_open());
        settle(&mut hud, Instant::now() + Duration::from_secs(600));
        assert!(hud.card_open(), "an opened card waits to be dismissed");
        // It takes the whole output, so an outside press reaches it.
        assert_eq!(
            hud.input_region(DISPLAY, &[], &no_workspaces()),
            full_output_region(true, DISPLAY)
        );
        assert!(hud.captures_pointer(5.0, 900.0, DISPLAY, &[], &no_workspaces()));
        assert!(!hud.captures_keyboard(), "typing still reaches the window");
        hud.toggle();
        assert!(!hud.card_open(), "the same request closes it");
        assert!(hud.input_region(DISPLAY, &[], &no_workspaces()).is_empty());
    }

    #[test]
    fn immersive_chrome_closes_the_card_and_keeps_it_closed() {
        let mut hud = mounted();
        hud.open();
        hud.update(ChromeUpdate::ImmersiveActive(true));
        assert!(!hud.card_open(), "Pivot, a sheet or a prompt takes over");
        hud.open();
        assert!(!hud.card_open(), "nor does it open beneath them");
        // Moments still report changes while they are up.
        hud.moment(reading(10), Instant::now());
        assert!(hud.is_osd_active());
        hud.update(ChromeUpdate::ImmersiveActive(false));
        hud.open();
        assert!(hud.card_open());
    }

    #[test]
    fn a_reading_shows_inside_the_open_card_and_then_leaves_it() {
        let mut hud = mounted();
        let t0 = Instant::now();
        hud.open();
        settle(&mut hud, t0);
        let plain = hud.target().unwrap();
        hud.moment(reading(30), t0);
        assert!(hud.card_open(), "the card keeps its place");
        let grown = hud.target().unwrap();
        assert!(grown.h > plain.h, "the reading continues the card");
        assert_eq!((grown.x, grown.y, grown.w), (plain.x, plain.y, plain.w));
        settle(&mut hud, t0 + MOMENT);
        assert!(hud.card_open());
        assert_eq!(hud.target().unwrap(), plain, "the reading leaves on time");
        // The privacy indicator clears the tallest card.
        let largest = crate::skylight_model::largest_rect(hud.mount, DISPLAY);
        assert!(largest.h >= grown.h, "{largest:?} vs {grown:?}");
    }

    #[test]
    fn a_switch_on_the_huds_output_raises_the_workspace_moment() {
        let mut hud = mounted();
        let now = Instant::now();
        // The first snapshot is a state, not a switch.
        hud.observe_workspace(&snapshot(1), now);
        assert!(hud.form.is_none());
        hud.observe_workspace(&snapshot(1), now);
        assert!(hud.form.is_none(), "an unchanged workspace raises nothing");
        hud.observe_workspace(&snapshot(2), now);
        assert_eq!(hud.form, Some(Form::Moment(MomentBody::Workspace)));

        // A hotplug that moves the HUD to another output is not a switch.
        hud.form = None;
        let mut moved = snapshot(3);
        moved.outputs[0].connector = "DP-1".into();
        hud.observe_workspace(&moved, now);
        assert!(hud.form.is_none());

        // The open card's dots already move; it needs no moment.
        hud.open();
        moved.outputs[0].current = Some(WorkspaceId(1));
        hud.observe_workspace(&moved, now);
        assert_eq!(hud.form, Some(Form::Card(None)));
    }

    #[test]
    fn privacy_activity_anchors_the_morph_origin_and_reserves_a_fused_slot() {
        let mut hud = mounted();
        hud.open();
        let plain = hud.target().unwrap();
        assert_eq!((hud.origin().w, hud.origin().h), (0.0, 0.0));

        hud.update(ChromeUpdate::SystemStatus(&SystemStatus {
            capture_streams: 1,
            microphone_active: true,
            ..SystemStatus::default()
        }));
        let capsule = hud.privacy_capsule().expect("privacy capsule active");
        assert_eq!(hud.origin(), capsule);
        let fused = hud.target().unwrap();
        assert!(
            fused.h > plain.h,
            "card reserves a slot for the fused capsule"
        );
        assert!(
            capsule.x >= fused.x
                && capsule.x + capsule.w <= fused.x + fused.w
                && capsule.y >= fused.y
                && capsule.y + capsule.h <= fused.y + fused.h,
            "capsule {capsule:?} must sit inside fused card {fused:?}"
        );
        // Content starts below the capsule on a top mount.
        let content_top = fused.y + CARD_PAD + hud.slot_insets(CARD_PAD).top;
        assert!(content_top > capsule.y + capsule.h);
    }

    #[test]
    fn a_settled_form_needs_no_frames_and_wakes_once() {
        let mut hud = mounted();
        hud.moment(reading(30), Instant::now());
        hud.body = hud.target();
        assert!(!hud.anim_pending(), "a settled moment does not animate");
        let wake = hud.animation_deadline_in().unwrap();
        assert!(wake <= MOMENT && wake > MOMENT / 2, "{wake:?}");
        hud.open();
        hud.body = hud.target();
        let wake = hud.animation_deadline_in().unwrap();
        assert!(
            wake <= Duration::from_secs(60),
            "the open card wakes when its minute turns over"
        );
    }

    fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
        tessera_shell_preview::png::encode_rgba(width, height, rgba).unwrap()
    }

    #[test]
    fn charging_bolt_renders_inside_battery_gauge_without_external_offset() {
        use tessera_desktop::system::{
            BatteryStatus, BatteryTime, BluetoothDevice, BluetoothKind, NetworkState, WifiLinkState,
        };

        let scale = 2.0f32;
        let mut ui = optics_ui::Ui::headless().unwrap();
        tessera_design::icons::install(&mut ui).unwrap();
        ui.set_scale(scale);

        let i18n = Localizer::new("en-US");
        let workspaces = snapshot(2);

        let render_case = |ui: &mut optics_ui::Ui,
                           design: &Design,
                           percent: u8,
                           charging: bool,
                           with_icons: bool,
                           bg: [u8; 4]|
         -> (u32, u32, Vec<u8>, Rect) {
            let mut hud = mounted();
            hud.design = *design;
            hud.display = (360.0, 140.0);
            let mut status = SystemStatus {
                battery: Some(BatteryStatus {
                    percent,
                    charging,
                    time: BatteryTime::Unknown,
                }),
                ..SystemStatus::default()
            };
            if with_icons {
                status.network = NetworkState::Wifi;
                status.wifi_enabled = Some(true);
                status.wifi_state = WifiLinkState::Connected;
                status.bluetooth_enabled = Some(true);
                status.bluetooth_devices.push(BluetoothDevice {
                    address: "AA:BB:CC:DD:EE:FF".into(),
                    name: "Headphones".into(),
                    kind: BluetoothKind::Audio,
                    paired: true,
                    connected: true,
                    trusted: true,
                });
                status.volume = Some(50);
                status.muted = true;
                status.do_not_disturb = true;
            }
            hud.update(ChromeUpdate::SystemStatus(&status));
            hud.observe_workspace(&workspaces, Instant::now());
            hud.readings = Readings::derive(&status, &workspaces);
            hud.open();
            hud.body = hud.target();
            let card = hud.body.unwrap();

            let input = optics_ui::Input::new((360.0, 140.0), 0.016);
            ui.frame(&input, |frame| {
                let mut out = ChromeEvents::default();
                hud.render(frame, &input, &[], &workspaces, &i18n, &mut out);
            });
            let scene = tessera_shell::scene::Scene::capture(ui).unwrap();

            let w = (360.0 * scale) as u32;
            let h = (140.0 * scale) as u32;
            let mut canvas = optics_gfx::Canvas::new_cpu(w, h, 1.0).unwrap();
            let clear = u32::from(bg[3]) << 24
                | u32::from(bg[0]) << 16
                | u32::from(bg[1]) << 8
                | u32::from(bg[2]);
            let pass = canvas
                .begin_session(
                    (),
                    optics_gfx::CanvasPassOptions {
                        clear: Some(clear),
                        ..Default::default()
                    },
                )
                .unwrap();
            // SAFETY: `pass` is an active CPU pass for this headless UI.
            unsafe {
                scene.draw(pass.as_raw().cast(), (0.0, 0.0)).unwrap();
            }
            pass.end().unwrap();
            let (_, _, stride, pixels) = canvas.read_pixels().unwrap();
            let mut tight = Vec::with_capacity((w * h * 4) as usize);
            for row in 0..h as usize {
                let start = row * stride as usize;
                tight.extend_from_slice(&pixels[start..start + (w as usize) * 4]);
            }

            // Compute exact battery gauge rect matching `render_card`.
            let inner_right = card.x + card.w - CARD_PAD;
            let inner_top = card.y + CARD_PAD;
            let gauge = Rect {
                x: inner_right - 34.0 - 4.0 - GAUGE_SPAN,
                y: inner_top + (CARD_TIME_H - GAUGE_H) * 0.5,
                w: GAUGE_W,
                h: GAUGE_H,
            };
            (w, h, tight, gauge)
        };

        let is_ink_bolt = |px: &[u8], design: &Design| {
            let (ir, ig, ib, _) = design.colors.menu_text.components();
            let dist =
                px[0].abs_diff(ir) as u16 + px[1].abs_diff(ig) as u16 + px[2].abs_diff(ib) as u16;
            dist <= 90
        };

        let count_ink_in = |rgba: &[u8], w: u32, rect: Rect, design: &Design| -> usize {
            let x0 = (rect.x * scale).floor().max(0.0) as u32;
            let y0 = (rect.y * scale).floor().max(0.0) as u32;
            let x1 = ((rect.x + rect.w) * scale).ceil().min(w as f32) as u32;
            let y1 = ((rect.y + rect.h) * scale).ceil() as u32;
            let mut count = 0;
            for y in y0..y1 {
                for x in x0..x1 {
                    let i = ((y * w + x) * 4) as usize;
                    if is_ink_bolt(&rgba[i..i + 4], design) {
                        count += 1;
                    }
                }
            }
            count
        };

        // Optional visual contact sheet for human/designer inspection.
        if let Ok(path) = std::env::var("TESSERA_SKYLIGHT_PREVIEW_PNG") {
            let cases = [(64u8, false), (5, true), (50, true), (100, true)];
            let themes = [
                (Design::dark(), [20u8, 24, 33, 255]),
                (Design::light(), [220u8, 227, 238, 255]),
            ];
            let zoom = 4u32;
            let zoom_w = ((GAUGE_SPAN + 8.0) * scale) as u32 * zoom;
            let cell_w = (360.0 * scale) as u32 + zoom_w + 24;
            let cell_h = (140.0 * scale) as u32;
            let sheet_w = cell_w * 2;
            let sheet_h = cell_h * cases.len() as u32;
            let mut sheet = vec![0u8; (sheet_w * sheet_h * 4) as usize];

            for (col, (design, bg)) in themes.iter().enumerate() {
                for (row, &(pct, charging)) in cases.iter().enumerate() {
                    let (w, h, pixels, gauge) =
                        render_case(&mut ui, design, pct, charging, true, *bg);
                    let ox = col as u32 * cell_w;
                    let oy = row as u32 * cell_h;
                    // Fill cell background
                    for y in 0..cell_h {
                        for x in 0..cell_w {
                            let dst = (((oy + y) * sheet_w + (ox + x)) * 4) as usize;
                            sheet[dst..dst + 4].copy_from_slice(bg);
                        }
                    }
                    // Blit full card
                    for y in 0..h {
                        let src = (y * w * 4) as usize;
                        let dst = (((oy + y) * sheet_w + ox) * 4) as usize;
                        sheet[dst..dst + (w * 4) as usize]
                            .copy_from_slice(&pixels[src..src + (w * 4) as usize]);
                    }
                    // Blit 4x zoomed battery gauge close-up
                    let gx0 = ((gauge.x - 4.0) * scale).floor().max(0.0) as u32;
                    let gy0 = ((gauge.y - 4.0) * scale).floor().max(0.0) as u32;
                    let gw = ((GAUGE_SPAN + 8.0) * scale) as u32;
                    let gh = ((GAUGE_H + 8.0) * scale) as u32;
                    let zox = ox + w + 12;
                    let zoy = oy + (cell_h.saturating_sub(gh * zoom)) / 2;
                    for dy in 0..gh {
                        for dx in 0..gw {
                            let src = (((gy0 + dy) * w + (gx0 + dx)) * 4) as usize;
                            let px = &pixels[src..src + 4];
                            for zy in 0..zoom {
                                for zx in 0..zoom {
                                    let dst = (((zoy + dy * zoom + zy) * sheet_w
                                        + (zox + dx * zoom + zx))
                                        * 4) as usize;
                                    sheet[dst..dst + 4].copy_from_slice(px);
                                }
                            }
                        }
                    }
                }
            }
            let png = encode_rgba_png(sheet_w, sheet_h, &sheet);
            std::fs::write(&path, png).unwrap();
        }

        // Verify invariants in both Dark and Light schemes.
        for (scheme_name, design, bg) in [
            ("dark", Design::dark(), [20, 24, 33, 255]),
            ("light", Design::light(), [220, 227, 238, 255]),
        ] {
            let (w, _, discharging_low_px, gauge) =
                render_case(&mut ui, &design, 5, false, false, bg);
            let gauge_center = Rect {
                x: gauge.x + 6.0,
                y: gauge.y + 2.0,
                w: gauge.w - 12.0,
                h: gauge.h - 4.0,
            };
            assert_eq!(
                count_ink_in(&discharging_low_px, w, gauge_center, &design),
                0,
                "{scheme_name}: discharging gauge must not draw a charging bolt in the empty center"
            );

            for pct in [5u8, 50, 100] {
                let (w, _, charging_px, gauge) =
                    render_case(&mut ui, &design, pct, true, false, bg);
                let inside = count_ink_in(&charging_px, w, gauge_center, &design);
                assert!(
                    inside >= 12,
                    "{scheme_name}: expected embedded charging bolt pixels inside gauge at {pct}%, found {inside}"
                );
                let left_of_gauge = Rect {
                    x: gauge.x - 16.0,
                    y: gauge.y - 2.0,
                    w: 14.0,
                    h: gauge.h + 4.0,
                };
                assert_eq!(
                    count_ink_in(&charging_px, w, left_of_gauge, &design),
                    0,
                    "{scheme_name}: no external charging bolt should be painted left of gauge at {pct}%"
                );
            }
        }
    }

    #[test]
    fn skylight_moment_and_card_converge_to_zero_composition_and_idle() {
        let display = (1920.0, 1080.0);
        let center = (960.0, 540.0);
        let dt = 1.0 / 60.0;

        let mut moments: Vec<(bool, tessera_shell::Shell)> = [false, true]
            .into_iter()
            .map(|reduced| {
                let mut shell = tessera_shell::Shell::headless().unwrap();
                shell.set_reduced_motion(reduced);
                shell.add(Box::new(Skylight::new()));
                shell.with_component_mut::<Skylight, _>(|s| {
                    s.show_osd(OsdParams {
                        kind: OsdKind::Volume,
                        title: "Volume · 50%".into(),
                        detail: None,
                        level: Some(50),
                        critical: false,
                    });
                });
                shell.prepare_frame(&tessera_shell_preview::testing::input_at(
                    display, dt, center,
                ));
                assert!(shell.requires_composition(), "the moment should be visible");
                (reduced, shell)
            })
            .collect();
        std::thread::sleep(std::time::Duration::from_millis(2_300));
        for (reduced, shell) in &mut moments {
            tessera_shell_preview::testing::assert_converges_to_idle(
                if *reduced {
                    "Skylight moment(reduced)"
                } else {
                    "Skylight moment"
                },
                shell,
                display,
                center,
                0.05,
                160,
            );
        }

        for reduced in [false, true] {
            let mut shell = tessera_shell::Shell::headless().unwrap();
            shell.set_reduced_motion(reduced);
            shell.add(Box::new(Skylight::new()));
            shell.with_component_mut::<Skylight, _>(Skylight::toggle);
            for _ in 0..30 {
                shell.prepare_frame(&tessera_shell_preview::testing::input_at(
                    display, 0.05, center,
                ));
                tessera_shell_preview::testing::present(&mut shell);
            }
            assert!(
                shell.requires_composition(),
                "the card stays until dismissed"
            );
            assert!(
                !shell.anim_pending(),
                "a settled card owes no frames between minutes"
            );
            shell.with_component_mut::<Skylight, _>(Skylight::toggle);
            tessera_shell_preview::testing::assert_converges_to_idle(
                if reduced {
                    "Skylight card(reduced)"
                } else {
                    "Skylight card"
                },
                &mut shell,
                display,
                center,
                0.05,
                200,
            );
        }
    }
}
