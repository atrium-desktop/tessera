//! Adaptive perimeter Hot Zones (ADR-0308).
//!
//! Renders bezel-flush visual affordances along the four screen edges (right
//! angles against the physical edge, continuous curvature on the desktop-facing
//! corners) and smooth corner-transition arcs at the four screen vertices.
//!
//! Invariants enforced:
//! - `[INV-HOTZONE-01]` Zero idle cost: completely invisible when the pointer
//!   is outside every bound slot's proximity band; submits zero damage and
//!   requests zero animation frames.
//! - `[INV-HOTZONE-02]` Mutual exclusion: edge slots strictly avoid corner
//!   spans, and each position has at most one binding.
//! - `[INV-HOTZONE-04]` Fullscreen silence: under `SpaceUse::Fullscreen`, all
//!   slots remain hidden and non-interactive.

use optics_ui::{CornerRadii, Frame, Input, LayoutOpts, Rect};
use tessera_design::{Design, materials};
use tessera_desktop::hot_zone::{
    HotZoneBinding, HotZonePolicy, HotZoneSlot, HotZoneTarget, HotZoneTrigger,
};
use tessera_desktop::window::{SpaceUse, Window};
use tessera_desktop::workspace::WorkspaceSnapshot;
use tessera_i18n::{Localizer, Message};

use crate::component::{Chrome, ChromeCommand, ChromeEvents, ChromeUpdate};
use crate::widgets::geom::contains;
use crate::widgets::motion::approach;

/// Maximum visual length of an edge Hot Zone tab (logical px).
pub const EDGE_TAB_LENGTH: f32 = 128.0;
/// Visual thickness of a revealed edge tab protruding inward from the bezel.
pub const EDGE_TAB_THICKNESS: f32 = 6.0;
/// Interior corner radius for an edge tab (matches full thickness so the
/// exposed inner corners curve continuously into crisp 90° bezel vertices).
pub const EDGE_TAB_INNER_RADIUS: f32 = EDGE_TAB_THICKNESS;
/// Continuous G2 squircle curvature blend for Hot Zone profiles (ADR-0254 / ADR-0267).
const HOT_ZONE_CURVATURE: f32 = 0.6;
/// Physical edge trigger hitbox depth (logical px). Tightly hugs the bezel so
/// Fitts's Law makes blind edge throws effortless without swallowing interior
/// window controls.
pub const EDGE_TRIGGER_DEPTH: f32 = 6.0;

/// Radius of the revealed corner transition arc hugging each screen corner.
pub const CORNER_ARC_RADIUS: f32 = 22.0;
/// Separation kept between corner spans and edge tabs so no two slots overlap.
pub const CORNER_EDGE_CLEARANCE: f32 = 16.0;
/// Trigger hitbox extent at each screen vertex (10×10 px) — small enough to
/// avoid maximized window corner buttons while trivial to hit by throwing the
/// pointer into the corner.
pub const CORNER_TRIGGER_SIZE: f32 = 10.0;

/// Exponential approach speed for proximity reveal/hide.
const REVEAL_RATE: f32 = 16.0;
/// A two-action click target only describes its buttons after deliberate rest.
const HINT_DELAY_SECS: f32 = 0.45;
/// Bounded swapchain retirement drain frames after a zone fully hides (ADR-0227).
const RETIRE_DRAIN_FRAMES: u8 = 4;

#[derive(Debug, Clone, Default)]
struct SlotRuntime {
    reveal: f32,
    in_trigger: bool,
    dwell_secs: f32,
    hover_latched: bool,
    armed_button: Option<usize>,
    retire_frames: u8,
    dirty: bool,
}

/// One geometry calculation drives painting, hit testing, hints and damage.
/// No geometry exists for a slot the current logical edge cannot accommodate.
#[derive(Clone, Copy, Debug)]
struct Zone {
    slot: HotZoneSlot,
    display: (f32, f32),
    center: f32,
    span: f32,
}

impl Zone {
    fn resolve(binding: HotZoneBinding, display: (f32, f32)) -> Option<Self> {
        let slot = binding.slot;
        if display.0.min(display.1) < CORNER_ARC_RADIUS * 2.0 {
            return None;
        }
        if slot.is_corner() {
            return Some(Self {
                slot,
                display,
                center: 0.0,
                span: 0.0,
            });
        }
        let length = if matches!(slot, HotZoneSlot::Top | HotZoneSlot::Bottom) {
            display.0
        } else {
            display.1
        };
        let center = length * binding.position.fraction(length)?;
        let span = EDGE_TAB_LENGTH
            .min(2.0 * (center.min(length - center) - CORNER_ARC_RADIUS - CORNER_EDGE_CLEARANCE));
        (span > 0.0).then_some(Self {
            slot,
            display,
            center,
            span,
        })
    }

    fn shape(self, thickness: f32, r: f32) -> (Rect, CornerRadii) {
        let (w, h) = self.display;
        let x = self.center - self.span * 0.5;
        let t = thickness;
        let radius = t.min(EDGE_TAB_INNER_RADIUS);
        use HotZoneSlot::*;
        match self.slot {
            Top => (
                Rect {
                    x,
                    y: 0.0,
                    w: self.span,
                    h: t,
                },
                CornerRadii::bottom(radius),
            ),
            Bottom => (
                Rect {
                    x,
                    y: h - t,
                    w: self.span,
                    h: t,
                },
                CornerRadii::top(radius),
            ),
            Left => (
                Rect {
                    x: 0.0,
                    y: x,
                    w: t,
                    h: self.span,
                },
                CornerRadii::right(radius),
            ),
            Right => (
                Rect {
                    x: w - t,
                    y: x,
                    w: t,
                    h: self.span,
                },
                CornerRadii::left(radius),
            ),
            TopLeft => (
                Rect {
                    x: 0.0,
                    y: 0.0,
                    w: r,
                    h: r,
                },
                CornerRadii::new(0.0, 0.0, r, 0.0),
            ),
            TopRight => (
                Rect {
                    x: w - r,
                    y: 0.0,
                    w: r,
                    h: r,
                },
                CornerRadii::new(0.0, 0.0, 0.0, r),
            ),
            BottomLeft => (
                Rect {
                    x: 0.0,
                    y: h - r,
                    w: r,
                    h: r,
                },
                CornerRadii::new(0.0, r, 0.0, 0.0),
            ),
            BottomRight => (
                Rect {
                    x: w - r,
                    y: h - r,
                    w: r,
                    h: r,
                },
                CornerRadii::new(r, 0.0, 0.0, 0.0),
            ),
        }
    }
    fn paint(self, reveal: f32) -> (Rect, CornerRadii) {
        self.shape(EDGE_TAB_THICKNESS * reveal, CORNER_ARC_RADIUS * reveal)
    }
    fn trigger(self) -> Rect {
        self.shape(EDGE_TRIGGER_DEPTH, CORNER_TRIGGER_SIZE).0
    }
    fn near(self, (x, y): (f32, f32), proximity: f32) -> bool {
        let (w, h) = self.display;
        if x < 0.0 || y < 0.0 || x > w || y > h {
            return false;
        }
        let p = proximity.max(EDGE_TRIGGER_DEPTH);
        if self.slot.is_corner() {
            let dx = if matches!(self.slot, HotZoneSlot::TopLeft | HotZoneSlot::BottomLeft) {
                x
            } else {
                w - x
            };
            let dy = if matches!(self.slot, HotZoneSlot::TopLeft | HotZoneSlot::TopRight) {
                y
            } else {
                h - y
            };
            return dx * dx + dy * dy <= p * p;
        }
        let (along, depth) = match self.slot {
            HotZoneSlot::Top => (x, y),
            HotZoneSlot::Bottom => (x, h - y),
            HotZoneSlot::Left => (y, x),
            _ => (y, w - x),
        };
        depth <= p && (along - self.center).abs() <= self.span * 0.5
    }
    fn damage(self) -> Rect {
        let r = self.paint(1.0).0;
        let x = (r.x - 2.0).floor().max(0.0);
        let y = (r.y - 2.0).floor().max(0.0);
        Rect {
            x,
            y,
            w: (r.x + r.w + 2.0).ceil().min(self.display.0) - x,
            h: (r.y + r.h + 2.0).ceil().min(self.display.1) - y,
        }
    }
    fn hint(self) -> Rect {
        let r = self.trigger();
        let w = (self.display.0 - 32.0).clamp(1.0, 228.0);
        let h = 60.0;
        Rect {
            x: (r.x + r.w * 0.5 - w * 0.5).clamp(16.0, (self.display.0 - w - 16.0).max(16.0)),
            y: (r.y + r.h * 0.5 - h * 0.5).clamp(28.0, (self.display.1 - h - 28.0).max(28.0)),
            w,
            h,
        }
    }
}

fn target_label(target: HotZoneTarget) -> Message {
    match target {
        HotZoneTarget::ControlCenter => Message::ControlCenter,
        HotZoneTarget::Notifications => Message::Notifications,
        HotZoneTarget::Dock => Message::Dock,
        HotZoneTarget::GlanceHud => Message::ZoneGlance,
        HotZoneTarget::Overview => Message::ZoneOverview,
        HotZoneTarget::Pivot => Message::Applications,
        HotZoneTarget::ShowDesktop => Message::ZoneShowDesktop,
    }
}

/// Per-binding interaction state. Unbound positions allocate no runtime.
pub struct HotZones {
    policy: HotZonePolicy,
    slots: Vec<SlotRuntime>,
    display: (f32, f32),
    retired: Vec<(Rect, u8)>,
    space_use: SpaceUse,
    dock_expanded: bool,
    launcher_active: bool,
    reduced_motion: bool,
    prev_down: [bool; 2],
    visual_dirty: bool,
    pending_summon: Option<(HotZoneSlot, HotZoneTarget)>,
    design: Design,
}

impl Default for HotZones {
    fn default() -> Self {
        Self::new(HotZonePolicy::default())
    }
}

impl HotZones {
    #[must_use]
    pub fn new(policy: HotZonePolicy) -> Self {
        Self {
            slots: vec![SlotRuntime::default(); policy.bindings.len()],
            policy,
            display: (0.0, 0.0),
            retired: Vec::new(),
            space_use: SpaceUse::Available,
            dock_expanded: false,
            launcher_active: false,
            reduced_motion: false,
            prev_down: [false; 2],
            visual_dirty: false,
            pending_summon: None,
            design: Design::dark(),
        }
    }

    /// Replace the active Hot Zone policy (startup or live config reload).
    pub fn set_policy(&mut self, policy: HotZonePolicy) {
        if self.policy == policy {
            return;
        }
        self.retire_layout();
        self.slots
            .resize(policy.bindings.len(), SlotRuntime::default());
        self.policy = policy;
        self.visual_dirty = true;
    }

    fn retire_layout(&mut self) {
        for (&binding, runtime) in self.policy.bindings.iter().zip(&mut self.slots) {
            if (runtime.reveal > 0.002 || runtime.retire_frames > 0 || runtime.dirty)
                && let Some(zone) = Zone::resolve(binding, self.display)
            {
                self.retired.push((zone.damage(), RETIRE_DRAIN_FRAMES));
                if binding.secondary.is_some() {
                    self.retired.push((zone.hint(), RETIRE_DRAIN_FRAMES));
                }
            }
            *runtime = SlotRuntime::default();
        }
        self.pending_summon = None;
    }

    #[must_use]
    pub fn policy(&self) -> &HotZonePolicy {
        &self.policy
    }

    #[cfg(test)]
    fn runtime(&self, slot: HotZoneSlot) -> &SlotRuntime {
        let index = self
            .policy
            .bindings
            .iter()
            .position(|b| {
                b.slot == slot && b.position == tessera_desktop::hot_zone::EdgePosition::Center
            })
            .unwrap();
        &self.slots[index]
    }

    /// Whether `binding` is currently suppressed (fullscreen, modal launcher,
    /// or an already-pinned/expanded Dock on that edge).
    fn is_suppressed(&self, binding: HotZoneBinding) -> bool {
        if self.space_use == SpaceUse::Fullscreen || self.launcher_active {
            return true;
        }
        // A shared target must stay available for its other button.
        self.dock_expanded && binding.target == HotZoneTarget::Dock && binding.secondary.is_none()
    }

    fn dwell_threshold(&self) -> f32 {
        (self.policy.hover_dwell_ms as f32 / 1000.0).max(0.02)
    }

    fn dwell_boost_for(
        binding: HotZoneBinding,
        runtime: &SlotRuntime,
        dwell_threshold: f32,
    ) -> f32 {
        if !runtime.in_trigger {
            return 0.0;
        }
        match binding.trigger {
            HotZoneTrigger::Hover => {
                if runtime.hover_latched {
                    1.0
                } else {
                    (runtime.dwell_secs / dwell_threshold).clamp(0.0, 1.0)
                }
            }
            HotZoneTrigger::Click => 1.0,
        }
    }

    fn advance_slots(&mut self, cursor: (f32, f32), display: (f32, f32), dt: f32) {
        let proximity = self.policy.proximity_px;
        let dwell_threshold = self.dwell_threshold();
        self.retired.retain_mut(|(_, frames)| {
            *frames -= 1;
            *frames > 0
        });
        if self.display != display {
            self.retire_layout();
            self.display = display;
        }
        let visual_dirty = std::mem::take(&mut self.visual_dirty);
        for (idx, &binding) in self.policy.bindings.iter().enumerate() {
            let Some(zone) = Zone::resolve(binding, display) else {
                continue;
            };
            let suppressed = self.is_suppressed(binding);
            let runtime = &mut self.slots[idx];
            let prev_reveal = runtime.reveal;
            let prev_in_trigger = runtime.in_trigger;
            let prev_dwell = runtime.dwell_secs;
            let prev_latched = runtime.hover_latched;
            runtime.dirty = false;

            if suppressed {
                // Suppressed slots stop drawing immediately (Dock expanded,
                // modal/launcher active, or fullscreen): retire cleanly in one
                // bounded drain instead of decaying invisibly across ~20 frames.
                if prev_reveal > 0.002 {
                    runtime.retire_frames = RETIRE_DRAIN_FRAMES;
                    runtime.dirty = true;
                } else if runtime.retire_frames > 0 {
                    runtime.retire_frames -= 1;
                }
                runtime.reveal = 0.0;
                runtime.in_trigger = false;
                runtime.dwell_secs = 0.0;
                runtime.hover_latched = false;
                runtime.armed_button = None;
                continue;
            }

            let target = if zone.near(cursor, proximity) {
                1.0
            } else {
                0.0
            };
            let in_trigger = contains(zone.trigger(), cursor.0, cursor.1);
            runtime.in_trigger = in_trigger;
            if !in_trigger {
                runtime.armed_button = None;
            }

            let was_visible = prev_reveal > 0.002;
            runtime.reveal = approach(prev_reveal, target, REVEAL_RATE, dt, self.reduced_motion);
            if target == 0.0 && runtime.reveal <= 0.002 {
                runtime.reveal = 0.0;
                if was_visible {
                    runtime.retire_frames = RETIRE_DRAIN_FRAMES;
                } else if runtime.retire_frames > 0 {
                    runtime.retire_frames -= 1;
                }
            } else if runtime.reveal > 0.002 {
                runtime.retire_frames = 0;
            }

            if binding.trigger == HotZoneTrigger::Hover || binding.secondary.is_some() {
                let dwell_threshold = if binding.trigger == HotZoneTrigger::Hover {
                    dwell_threshold
                } else {
                    HINT_DELAY_SECS
                };
                if in_trigger {
                    if !runtime.hover_latched {
                        runtime.dwell_secs += dt;
                        if runtime.dwell_secs >= dwell_threshold {
                            runtime.hover_latched = true;
                            runtime.dwell_secs = dwell_threshold;
                            if binding.trigger == HotZoneTrigger::Hover {
                                self.pending_summon = Some((binding.slot, binding.target));
                            }
                        }
                    }
                } else {
                    runtime.dwell_secs = 0.0;
                    runtime.hover_latched = false;
                }
            }
            if (runtime.reveal - prev_reveal).abs() > 1e-4
                || runtime.in_trigger != prev_in_trigger
                || (runtime.dwell_secs - prev_dwell).abs() > 1e-4
                || runtime.hover_latched != prev_latched
                || (visual_dirty && (runtime.reveal > 0.002 || runtime.retire_frames > 0))
            {
                runtime.dirty = true;
            }
        }
    }
}

impl Chrome for HotZones {
    fn command(&mut self, command: &ChromeCommand<'_>, out: &mut ChromeEvents) {
        let ChromeCommand::HotZonePointer {
            display,
            cursor,
            down,
        } = *command
        else {
            return;
        };
        if self.display != display {
            self.retire_layout();
            self.display = display;
        }
        let previous = std::mem::replace(&mut self.prev_down, down);
        for (idx, &binding) in self.policy.bindings.iter().enumerate() {
            if binding.trigger != HotZoneTrigger::Click {
                continue;
            }
            let inside = !self.is_suppressed(binding)
                && cursor.is_some_and(|(x, y)| {
                    Zone::resolve(binding, display)
                        .is_some_and(|zone| contains(zone.trigger(), x, y))
                });
            let armed = &mut self.slots[idx].armed_button;
            if !inside || down == [true, true] {
                *armed = None;
                continue;
            }
            for (button, target) in [Some(binding.target), binding.secondary]
                .into_iter()
                .enumerate()
            {
                if previous[button] == down[button] {
                    continue;
                }
                let Some(target) = target else { continue };
                if target == HotZoneTarget::Dock && self.dock_expanded {
                    *armed = None;
                } else if down[button] {
                    *armed = Some(button);
                } else if armed.take() == Some(button) {
                    out.hot_zone_summons.push_back((binding.slot, target));
                }
            }
        }
    }

    fn persistent_decoration(&self) -> bool {
        true
    }

    fn update(&mut self, update: ChromeUpdate<'_>) {
        match update {
            ChromeUpdate::SpaceUse(space_use) => {
                if self.space_use != space_use {
                    self.space_use = space_use;
                    self.visual_dirty = true;
                }
                if space_use == SpaceUse::Fullscreen {
                    self.pending_summon = None;
                    for slot in &mut self.slots {
                        if slot.reveal > 0.0 {
                            slot.retire_frames = RETIRE_DRAIN_FRAMES;
                        }
                        slot.reveal = 0.0;
                        slot.in_trigger = false;
                        slot.dwell_secs = 0.0;
                        slot.hover_latched = false;
                        slot.armed_button = None;
                    }
                }
            }
            ChromeUpdate::DockExpanded(expanded) => {
                if self.dock_expanded != expanded {
                    self.dock_expanded = expanded;
                    self.visual_dirty = true;
                }
            }
            ChromeUpdate::LauncherActive(active) => {
                if self.launcher_active != active {
                    self.launcher_active = active;
                    self.visual_dirty = true;
                }
            }
            ChromeUpdate::ReducedMotion(reduced) => {
                self.reduced_motion = reduced;
            }
            ChromeUpdate::Appearance(design) => {
                self.design = *design;
                self.visual_dirty = true;
            }
            ChromeUpdate::HotZones(policy) => {
                self.set_policy(policy.clone());
            }
            _ => {}
        }
    }

    fn prepare_frame(
        &mut self,
        input: &Input,
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
    ) {
        let display = input.display_size();
        if display.0 <= 0.0 || display.1 <= 0.0 {
            return;
        }
        let cursor = input.cursor();
        let dt = input.dt().clamp(0.0, 0.1);
        self.advance_slots(cursor, display, dt);
    }

    fn render(
        &mut self,
        frame: &mut Frame,
        input: &Input,
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
        i18n: &Localizer,
        out: &mut ChromeEvents,
    ) {
        if let Some(summon) = self.pending_summon.take() {
            out.hot_zone_summons.push_back(summon);
        }

        let display = input.display_size();
        if display.0 <= 0.0 || display.1 <= 0.0 {
            return;
        }
        let cursor = input.cursor();
        let dwell_threshold = self.dwell_threshold();
        for (idx, &binding) in self.policy.bindings.iter().enumerate() {
            let Some(zone) = Zone::resolve(binding, display) else {
                continue;
            };
            if self.is_suppressed(binding) {
                self.slots[idx].armed_button = None;
                continue;
            }

            let in_trigger = contains(zone.trigger(), cursor.0, cursor.1);
            let runtime = &self.slots[idx];
            let reveal = runtime.reveal;
            if reveal <= 0.002 {
                continue;
            }

            let (paint_rect, corner_radii) = zone.paint(reveal);
            if paint_rect.w <= 0.0 || paint_rect.h <= 0.0 {
                continue;
            }

            let dwell_boost =
                Self::dwell_boost_for(binding, runtime, dwell_threshold).clamp(0.0, 1.0);
            let alpha = ((0.42 + 0.48 * dwell_boost) * reveal * 255.0).round() as u8;
            let fill = self
                .design
                .colors
                .menu_text
                .lerp(self.design.colors.application_accent, dwell_boost)
                .with_alpha(alpha);

            frame.place(
                &format!("tessera-hot-zone-{idx}"),
                &materials::chrome_place(
                    paint_rect,
                    LayoutOpts {
                        bg: fill,
                        corner_radii,
                        corner_curvature: HOT_ZONE_CURVATURE,
                        border_width: 0.0,
                        padding: optics_ui::Insets::ZERO,
                        ..materials::surface_layout()
                    },
                ),
                |_| {},
            );
            if let Some(secondary) = binding.secondary
                && runtime.hover_latched
                && in_trigger
            {
                let bounds = zone.hint();
                let old = frame.theme();
                let hud = self.design.control_center_colors();
                let theme = tessera_design::themes::hud(&hud);
                frame.place(
                    "hot-zone-sheet-hint",
                    &materials::chrome_place(
                        bounds,
                        materials::surface(&self.design, tessera_design::SurfaceRole::Tooltip),
                    ),
                    |f| {
                        f.column()
                            .with_opts(&LayoutOpts {
                                width: bounds.w,
                                height: bounds.h,
                                padding: optics_ui::Insets::all(10.0),
                                ..Default::default()
                            })
                            .show(|f| {
                                for (button, sheet) in [
                                    (Message::AgentClick, target_label(binding.target)),
                                    (Message::AgentRightClick, target_label(secondary)),
                                ] {
                                    f.row()
                                        .with_opts(&LayoutOpts {
                                            width: bounds.w - 20.0,
                                            height: 20.0,
                                            cross: optics_ui::Align::Center,
                                            ..Default::default()
                                        })
                                        .show(|f| {
                                            f.set_theme(theme);
                                            f.label(i18n.text(sheet));
                                            f.flex(1.0);
                                            f.spacer(0.0);
                                            f.set_theme(theme.with_fg(hud.text_muted));
                                            f.label(i18n.text(button));
                                        });
                                }
                            });
                    },
                );
                frame.set_theme(old);
            }
        }
    }

    fn captures_pointer(
        &self,
        x: f32,
        y: f32,
        display: (f32, f32),
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
    ) -> bool {
        if self.space_use == SpaceUse::Fullscreen || self.launcher_active {
            return false;
        }
        // Only Click-triggered slots capture pointer presses inside their tight
        // bezel-flush trigger hitbox; proximity bands and Hover slots never
        // steal clicks from windows beneath.
        self.policy.bindings.iter().any(|&binding| {
            binding.trigger == HotZoneTrigger::Click
                && !self.is_suppressed(binding)
                && Zone::resolve(binding, display)
                    .is_some_and(|zone| contains(zone.trigger(), x, y))
        })
    }

    fn anim_pending(&self) -> bool {
        if self.space_use == SpaceUse::Fullscreen || self.launcher_active {
            return false;
        }
        self.policy
            .bindings
            .iter()
            .zip(&self.slots)
            .any(|(&binding, rt)| {
                if self.is_suppressed(binding) {
                    return false;
                }

                let waiting = (binding.trigger == HotZoneTrigger::Hover
                    || binding.secondary.is_some())
                    && rt.in_trigger
                    && !rt.hover_latched;
                (rt.reveal > 0.002 && rt.reveal < 0.998) || waiting
            })
    }

    fn damage_pending(&self) -> bool {
        !self.retired.is_empty()
            || self.slots.iter().any(|rt| rt.retire_frames > 0 || rt.dirty)
            || self.pending_summon.is_some()
    }

    fn requires_composition(&self) -> bool {
        !self.retired.is_empty()
            || self
                .slots
                .iter()
                .any(|rt| rt.reveal > 0.002 || rt.retire_frames > 0 || rt.dirty)
    }

    fn damage_regions(&self, _windows: &[Window], display: (f32, f32)) -> Option<Vec<Rect>> {
        let mut regions: Vec<_> = self.retired.iter().map(|(rect, _)| *rect).collect();
        for (&binding, rt) in self.policy.bindings.iter().zip(&self.slots) {
            if (rt.reveal > 0.002 || rt.retire_frames > 0 || rt.dirty)
                && let Some(zone) = Zone::resolve(binding, display)
            {
                regions.push(zone.damage());
                if binding.secondary.is_some()
                    && (rt.hover_latched || rt.dirty || rt.retire_frames > 0)
                {
                    regions.push(zone.hint());
                }
            }
        }
        Some(regions)
    }

    fn painted_regions(&self, windows: &[Window], display: (f32, f32)) -> Option<Vec<Rect>> {
        // Each revealed slot contributes its complete padded footprint.
        self.damage_regions(windows, display)
    }

    fn pointer_damage_regions(
        &self,
        x: f32,
        y: f32,
        display: (f32, f32),
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
    ) -> Option<Vec<Rect>> {
        if self.space_use == SpaceUse::Fullscreen || self.launcher_active {
            return Some(Vec::new());
        }
        let mut regions = Vec::new();
        for (&binding, rt) in self.policy.bindings.iter().zip(&self.slots) {
            if !self.is_suppressed(binding)
                && let Some(zone) = Zone::resolve(binding, display)
                && (zone.near((x, y), self.policy.proximity_px) || contains(zone.trigger(), x, y))
            {
                regions.push(zone.damage());
                if binding.secondary.is_some() && rt.hover_latched {
                    regions.push(zone.hint());
                }
            }
        }
        Some(regions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rects_overlap(a: Rect, b: Rect) -> bool {
        a.x < b.x + b.w && a.x + a.w > b.x && a.y < b.y + b.h && a.y + a.h > b.y
    }

    fn rect_contained_in(inner: Rect, outer: Rect) -> bool {
        inner.x >= outer.x - 1e-4
            && inner.y >= outer.y - 1e-4
            && inner.x + inner.w <= outer.x + outer.w + 1e-4
            && inner.y + inner.h <= outer.y + outer.h + 1e-4
    }

    #[test]
    fn adaptive_slots_are_pairwise_disjoint() {
        use tessera_desktop::hot_zone::EdgePosition::*;
        for display in [
            (640., 480.),
            (800., 600.),
            (1280., 900.),
            (1920., 1080.),
            (1080., 2560.),
        ] {
            let mut zones: Vec<Zone> = Vec::new();
            for slot in HotZoneSlot::ALL {
                for position in [Start, NearStart, Before, Center, After, NearEnd, End] {
                    if slot.is_corner() && position != Center {
                        continue;
                    }
                    let b = HotZoneBinding {
                        position,
                        ..HotZoneBinding::new(slot, HotZoneTarget::Overview)
                    };
                    if let Some(zone) = Zone::resolve(b, display) {
                        for other in &zones {
                            assert!(!rects_overlap(zone.paint(1.0).0, other.paint(1.0).0));
                            assert!(!rects_overlap(zone.trigger(), other.trigger()));
                        }
                        zones.push(zone);
                    }
                }
            }
        }
    }

    #[test]
    fn bezel_flush_geometry_stays_strictly_inside_visual_bounds_and_viewport() {
        let display = (1920.0, 1080.0);
        let viewport = Rect {
            x: 0.0,
            y: 0.0,
            w: display.0,
            h: display.1,
        };
        for slot in HotZoneSlot::ALL {
            let zone =
                Zone::resolve(HotZoneBinding::new(slot, HotZoneTarget::Overview), display).unwrap();
            let bounds = zone.paint(1.0).0;
            for reveal in [0.05_f32, 0.25, 0.5, 1.0] {
                let (rect, radii) = zone.paint(reveal);
                assert!(
                    rect_contained_in(rect, viewport),
                    "{slot:?} at reveal={reveal} overflowed viewport: {rect:?}"
                );
                assert!(
                    rect_contained_in(rect, bounds),
                    "{slot:?} at reveal={reveal} overflowed visual_bounds {bounds:?}: {rect:?}"
                );
                match slot {
                    HotZoneSlot::Top => {
                        assert_eq!((radii.tl, radii.tr), (0.0, 0.0));
                        assert!(radii.bl > 0.0 && radii.br > 0.0);
                    }
                    HotZoneSlot::Bottom => {
                        assert_eq!((radii.bl, radii.br), (0.0, 0.0));
                        assert!(radii.tl > 0.0 && radii.tr > 0.0);
                    }
                    HotZoneSlot::Left => {
                        assert_eq!((radii.tl, radii.bl), (0.0, 0.0));
                        assert!(radii.tr > 0.0 && radii.br > 0.0);
                    }
                    HotZoneSlot::Right => {
                        assert_eq!((radii.tr, radii.br), (0.0, 0.0));
                        assert!(radii.tl > 0.0 && radii.bl > 0.0);
                    }
                    HotZoneSlot::TopLeft => {
                        assert_eq!((radii.tl, radii.tr, radii.bl), (0.0, 0.0, 0.0));
                        assert!(radii.br > 0.0);
                    }
                    HotZoneSlot::TopRight => {
                        assert_eq!((radii.tl, radii.tr, radii.br), (0.0, 0.0, 0.0));
                        assert!(radii.bl > 0.0);
                    }
                    HotZoneSlot::BottomLeft => {
                        assert_eq!((radii.tl, radii.br, radii.bl), (0.0, 0.0, 0.0));
                        assert!(radii.tr > 0.0);
                    }
                    HotZoneSlot::BottomRight => {
                        assert_eq!((radii.tr, radii.br, radii.bl), (0.0, 0.0, 0.0));
                        assert!(radii.tl > 0.0);
                    }
                }
            }
        }
    }

    #[test]
    fn idle_hot_zones_have_zero_cost() {
        let mut hz = HotZones::default();
        hz.advance_slots((960.0, 540.0), (1920.0, 1080.0), 0.016);
        assert!(!hz.anim_pending());
        assert!(!hz.damage_pending());
        assert!(!hz.requires_composition());
        assert_eq!(hz.damage_regions(&[], (1920.0, 1080.0)), Some(Vec::new()));
    }

    #[test]
    fn proximity_reveals_only_approached_slot_and_fullscreen_silences_all() {
        let mut hz = HotZones::default();
        let display = (1920.0, 1080.0);
        for _ in 0..4 {
            hz.advance_slots((960.0, 10.0), display, 0.05);
        }
        assert!(hz.runtime(HotZoneSlot::Top).reveal > 0.5);
        assert_eq!(hz.runtime(HotZoneSlot::Bottom).reveal, 0.0);
        assert!(hz.requires_composition());

        hz.update(ChromeUpdate::SpaceUse(SpaceUse::Fullscreen));
        assert_eq!(hz.runtime(HotZoneSlot::Top).reveal, 0.0);
        assert!(!hz.anim_pending());
    }

    #[test]
    fn suppression_retires_immediately_without_invisible_decay_frames() {
        let mut hz = HotZones::default();
        let display = (1920.0, 1080.0);
        for _ in 0..8 {
            hz.advance_slots((960.0, 1070.0), display, 0.05);
        }
        assert!(hz.runtime(HotZoneSlot::Bottom).reveal > 0.8);

        // Expanding the Dock suppresses the Bottom hot zone immediately.
        hz.update(ChromeUpdate::DockExpanded(true));
        hz.advance_slots((960.0, 1070.0), display, 0.016);
        let rt = hz.runtime(HotZoneSlot::Bottom);
        assert_eq!(rt.reveal, 0.0);
        assert_eq!(rt.retire_frames, RETIRE_DRAIN_FRAMES);
        assert!(!hz.anim_pending());

        // Bounded drain finishes in exactly RETIRE_DRAIN_FRAMES additional frames.
        for _ in 0..RETIRE_DRAIN_FRAMES {
            hz.advance_slots((960.0, 1070.0), display, 0.016);
        }
        assert!(!hz.damage_pending());
        assert!(!hz.requires_composition());
    }

    #[test]
    fn hover_dwell_advances_in_prepare_frame_and_keeps_accent_boost_when_latched() {
        let mut hz = HotZones::default();
        let display = (1920.0, 1080.0);
        let binding = hz
            .policy
            .binding_for(
                HotZoneSlot::Bottom,
                tessera_desktop::hot_zone::EdgePosition::Center,
            )
            .unwrap();
        let threshold = hz.dwell_threshold();

        // Dwell inside the bottom edge trigger (the Dock hovers) past threshold.
        hz.advance_slots((960.0, 1078.0), display, threshold * 0.6);
        assert!(hz.pending_summon.is_none());
        assert!(hz.anim_pending());

        hz.advance_slots((960.0, 1078.0), display, threshold * 0.6);
        assert_eq!(
            hz.pending_summon,
            Some((HotZoneSlot::Bottom, HotZoneTarget::Dock))
        );
        // Accent boost remains 1.0 on the summon frame (no colour flicker back to neutral).
        let rt = hz.runtime(HotZoneSlot::Bottom);
        assert!(rt.hover_latched);
        assert_eq!(HotZones::dwell_boost_for(binding, rt, threshold), 1.0);
    }

    #[test]
    fn click_slot_captures_only_tight_trigger_hitbox_and_bounds_pointer_damage() {
        let hz = HotZones::default();
        let display = (1920.0, 1080.0);
        let ws = WorkspaceSnapshot {
            outputs: Vec::new(),
        };
        assert!(hz.captures_pointer(2.0, 2.0, display, &[], &ws));
        let ptr_dmg = hz
            .pointer_damage_regions(2.0, 2.0, display, &[], &ws)
            .expect("HotZones must localize pointer hover damage");
        assert_eq!(ptr_dmg.len(), 1);
        assert!(ptr_dmg[0].w <= CORNER_ARC_RADIUS + 4.0);
        assert!(ptr_dmg[0].h <= CORNER_ARC_RADIUS + 4.0);
        assert!(!hz.captures_pointer(30.0, 30.0, display, &[], &ws));
        assert!(!hz.captures_pointer(960.0, 1078.0, display, &[], &ws));

        // Bottom-right Show Desktop hot corner captures clicks strictly inside
        // its tight corner hitbox and localizes hover damage.
        assert!(hz.captures_pointer(1918.0, 1078.0, display, &[], &ws));
        let br_dmg = hz
            .pointer_damage_regions(1918.0, 1078.0, display, &[], &ws)
            .expect("HotZones must localize bottom-right hover damage");
        assert_eq!(br_dmg.len(), 1);
        assert!(br_dmg[0].w <= CORNER_ARC_RADIUS + 4.0);
        assert!(br_dmg[0].h <= CORNER_ARC_RADIUS + 4.0);
        assert!(!hz.captures_pointer(1890.0, 1050.0, display, &[], &ws));
    }

    #[test]
    fn reduced_motion_and_trigger_toggle_emit_exact_damage_and_settle_idle() {
        let mut hz = HotZones::default();
        let display = (1920.0, 1080.0);
        hz.update(ChromeUpdate::ReducedMotion(true));

        hz.advance_slots((20.0, 20.0), display, 0.016);
        assert_eq!(hz.runtime(HotZoneSlot::TopLeft).reveal, 1.0);
        assert!(hz.damage_pending());
        assert_eq!(hz.damage_regions(&[], display).unwrap().len(), 1);

        hz.advance_slots((20.0, 20.0), display, 0.016);
        assert!(!hz.damage_pending());

        hz.advance_slots((3.0, 3.0), display, 0.016);
        assert!(hz.damage_pending());

        hz.advance_slots((20.0, 20.0), display, 0.016);
        assert!(hz.damage_pending());

        for _ in 0..=RETIRE_DRAIN_FRAMES + 1 {
            hz.advance_slots((960.0, 540.0), display, 0.016);
        }
        assert!(!hz.anim_pending());
        assert!(!hz.damage_pending());
        assert!(!hz.requires_composition());
    }

    #[test]
    fn shared_corner_waits_for_a_click_and_dispatches_both_buttons() {
        // Default policy no longer binds TopRight to Control Center.
        let default_zones = HotZones::default();
        let ws = WorkspaceSnapshot {
            outputs: Vec::new(),
        };
        assert!(!default_zones.captures_pointer(1918.0, 2.0, (1920.0, 1080.0), &[], &ws));

        // An explicit shared corner binding still waits for click and dispatches both buttons.
        let mut policy = HotZonePolicy::default();
        policy.bindings.push(HotZoneBinding {
            secondary: Some(HotZoneTarget::Notifications),
            ..HotZoneBinding::new(HotZoneSlot::TopRight, HotZoneTarget::ControlCenter)
        });
        let mut zones = HotZones::new(policy.clone());
        zones.advance_slots((1918.0, 2.0), (1920.0, 1080.0), 0.5);
        assert!(zones.pending_summon.is_none());
        assert!(zones.runtime(HotZoneSlot::TopRight).hover_latched);
        let mut shell = crate::Shell::headless().unwrap();
        shell.set_hot_zones(policy);
        shell.add(Box::new(zones));
        for (button, target) in [
            (optics_ui::MouseButton::Left, HotZoneTarget::ControlCenter),
            (optics_ui::MouseButton::Right, HotZoneTarget::Notifications),
        ] {
            for pressed in [true, false] {
                shell.route_hot_zone_pointer(
                    (1920., 1080.),
                    Some((1918.0, 2.0)),
                    [
                        button == optics_ui::MouseButton::Left && pressed,
                        button == optics_ui::MouseButton::Right && pressed,
                    ],
                );
                assert_eq!(
                    shell.take_hot_zone_summon(),
                    (!pressed).then_some((HotZoneSlot::TopRight, target))
                );
            }
        }
    }

    #[test]
    fn bottom_right_hot_corner_click_emits_show_desktop_summon() {
        let mut shell = crate::Shell::headless().expect("headless shell");
        shell.add(Box::new(HotZones::default()));

        let display = (1920., 1080.);
        let corner = Some((1918., 1078.));
        shell.route_hot_zone_pointer(display, corner, [true, false]);
        assert_eq!(shell.take_hot_zone_summon(), None);
        shell.route_hot_zone_pointer(display, corner, [false, false]);
        let mut moved = Input::new(display, 0.016);
        moved.set_cursor(100., 100.);
        shell.frame_headless(&moved);
        assert_eq!(
            shell.take_hot_zone_summon(),
            Some((HotZoneSlot::BottomRight, HotZoneTarget::ShowDesktop))
        );
    }

    #[test]
    fn hot_zone_preserves_multiple_clicks_and_cancels_interrupted_presses() {
        let mut shell = crate::Shell::headless().unwrap();
        shell.add(Box::new(HotZones::default()));
        let display = (1920., 1080.);
        let corner = Some((1918., 1078.));
        for _ in 0..2 {
            shell.route_hot_zone_pointer(display, corner, [true, false]);
            shell.route_hot_zone_pointer(display, corner, [false, false]);
        }
        for _ in 0..2 {
            assert_eq!(
                shell.take_hot_zone_summon(),
                Some((HotZoneSlot::BottomRight, HotZoneTarget::ShowDesktop))
            );
        }
        shell.route_hot_zone_pointer(display, corner, [true, false]);
        shell.set_screenshot_freeze(true);
        shell.route_hot_zone_pointer(display, corner, [false, false]);
        shell.set_screenshot_freeze(false);
        shell.route_hot_zone_pointer(display, corner, [true, false]);
        shell.route_hot_zone_pointer(display, None, [true, false]);
        shell.route_hot_zone_pointer(display, corner, [false, false]);
        assert_eq!(shell.take_hot_zone_summon(), None);
    }

    #[test]
    fn shared_edge_opens_the_requested_sheet_only_on_release() {
        let mut shell = crate::Shell::headless().unwrap();
        shell.add(Box::new(HotZones::default()));
        for (button, target) in [
            (optics_ui::MouseButton::Left, HotZoneTarget::ControlCenter),
            (optics_ui::MouseButton::Right, HotZoneTarget::Notifications),
        ] {
            for down in [true, false] {
                shell.route_hot_zone_pointer(
                    (1920., 1080.),
                    Some((1200., 1.)),
                    [
                        button == optics_ui::MouseButton::Left && down,
                        button == optics_ui::MouseButton::Right && down,
                    ],
                );
                assert_eq!(
                    shell.take_hot_zone_summon(),
                    (!down).then_some((HotZoneSlot::Top, target))
                );
            }
        }
    }

    #[test]
    fn dormant_and_empty_positions_never_intercept_or_animate() {
        let workspaces = WorkspaceSnapshot {
            outputs: Vec::new(),
        };
        let mut zones = HotZones::default();
        for (display, x) in [((1920., 1080.), 1680.), ((1000., 900.), 667.)] {
            zones.advance_slots((x, 1.), display, 0.5);
            assert!(!zones.captures_pointer(x, 1., display, &[], &workspaces));
            assert!(
                !zones.anim_pending() && !zones.requires_composition() && !zones.damage_pending()
            );
            assert_eq!(
                zones.pointer_damage_regions(x, 1., display, &[], &workspaces),
                Some(vec![])
            );
            assert_eq!(zones.pending_summon, None);
        }
    }

    #[test]
    fn layout_changes_disarm_and_retire_the_old_tab_and_hint() {
        let mut zones = HotZones::default();
        let display = (1920., 1080.);
        zones.advance_slots((1200., 1.), display, 0.5);
        let old = zones.damage_regions(&[], display).unwrap();
        assert_eq!(old.len(), 2);
        let mut policy = zones.policy().clone();
        policy.bindings.clear();
        zones.set_policy(policy);
        assert_eq!(zones.damage_regions(&[], display), Some(old));
        for _ in 0..RETIRE_DRAIN_FRAMES {
            zones.advance_slots((1200., 1.), display, 0.05);
        }
        assert_eq!(zones.damage_regions(&[], display), Some(vec![]));
        assert!(!zones.requires_composition());
    }

    #[test]
    fn resize_rebind_and_drag_out_cancel_a_press_even_if_the_pointer_returns() {
        let mut zones = HotZones::default();
        let display = (1920., 1080.);
        let mut events = ChromeEvents::default();
        let mut frame = |zones: &mut HotZones, size: (f32, f32), x: f32, down: bool| {
            zones.command(
                &ChromeCommand::HotZonePointer {
                    display: size,
                    cursor: Some((x, 1.)),
                    down: [false, down],
                },
                &mut events,
            );
            assert!(events.hot_zone_summons.is_empty());
        };
        frame(&mut zones, display, 1200., true);
        frame(&mut zones, display, 1500., true);
        frame(&mut zones, display, 1200., false);
        frame(&mut zones, display, 1200., true);
        frame(&mut zones, (1600., 1080.), 1067., false);
        frame(&mut zones, display, 1200., true);
        let mut changed = zones.policy().clone();
        changed
            .bindings
            .iter_mut()
            .find(|b| b.slot == HotZoneSlot::Top && b.secondary.is_some())
            .unwrap()
            .secondary = Some(HotZoneTarget::Pivot);
        zones.set_policy(changed);
        frame(&mut zones, display, 1200., false);
    }

    #[test]
    fn shared_hover_hint_survives_a_zero_time_first_frame_without_opening_anything() {
        let mut zones = HotZones::default();
        zones.update(ChromeUpdate::ReducedMotion(true));
        zones.advance_slots((1200., 1.), (1920., 1080.), 0.);
        assert!(zones.anim_pending());
        zones.advance_slots((1200., 1.), (1920., 1080.), HINT_DELAY_SECS);
        assert!(!zones.anim_pending());
        assert_eq!(zones.pending_summon, None);
    }
}
