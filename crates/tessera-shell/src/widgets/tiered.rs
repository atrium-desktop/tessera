//! Tiered segmented level control: an exclusive, discrete-value selector with
//! a spring-driven sliding indicator.
//!
//! Some system controls are *tiered*, not continuous. A laptop keyboard
//! backlight is the canonical case: the hardware exposes a small set of
//! illumination steps (ADR-0168), and a free-dragging fader both over-promises
//! precision the hardware does not have and misrepresents a discrete state as
//! an analogue one.
//!
//! This widget renders one segment per tier, marks the active tier, and slides a
//! single highlight between segments. A press can be released in place (a plain
//! click) or scrubbed across segments before release (a drag), the highlight
//! tracking the pointer in both cases through one under-damped spring, so the
//! travel reads as physical rather than as a hard jump. The *feel* is physical;
//! the *look* stays flat — this panel's design language is explicit that it does
//! not use skeuomorphic materials.
//!
//! It is deliberately built **here**, in `tessera-shell::widgets`, and not in
//! Optics:
//!
//! - Optics already ships the *static* form of this control
//!   (`optics_ui_segmented_control`, `libs/ui/include/optics/ui/patterns.h`), so the
//!   shape is not novel surface for upstream.
//! - The *animated* part is exactly what Optics' own ADRs exclude: ADR-0082
//!   sends compound widgets to userland, and ADR-0061 classifies spring
//!   physics and slides as "flavor" that "must not ship in the library".
//! - The motion math comes from the single authorized seam,
//!   [`crate::widgets::motion`] (`[INV-ARCH-49]`): this module never integrates
//!   a spring by hand.

use optics_ui::{Align, Color, Frame, LayoutOpts};
use tessera_design::{ControlCenterColors, themes};

use crate::widgets::motion::{Spring, SpringParams};

/// Indicator spring tuning: under-damped (ζ = 0.72), so the highlight overshoots
/// its target by ≈4% and settles in ≈0.29 s — one quick lift-and-settle that
/// reads as physical without ringing.
///
/// This replaces a critically-damped (`ζ = 1.0`) tuning that, by construction, could
/// not overshoot at all — the "bounce" the surrounding comments promised had
/// never been real.
pub const INDICATOR_SPRING: SpringParams = SpringParams::new(380.0, 0.72);

/// What a [`tiered_control`] call observed this frame.
///
/// The caller owns the policy (what a tier *means*, whether to dispatch, how to
/// preview a drag); the widget only reports what the pointer did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TieredOutcome {
    /// The segment released-on this frame, when the release landed on the same
    /// segment (an ordinary click, or an assistive-technology activation).
    pub clicked: Option<usize>,
    /// The segment currently under the pointer, whether or not a press is
    /// active. Drives the drag preview.
    pub hovered: Option<usize>,
    /// A press that began on a segment is still held, so a pointer move across
    /// segments should retarget the highlight.
    pub dragging: bool,
}

/// One tier of a [`tiered_control`] selector.
pub struct Tier {
    /// Short label drawn inside the segment (e.g. "Off", "33%").
    pub label: String,
    /// The action value this tier commits when selected. Opaque to the widget.
    pub value: u8,
    /// Whether the tier is currently available (unavailable tiers draw muted
    /// and reject clicks).
    pub enabled: bool,
}

impl Tier {
    /// A selectable tier.
    pub fn new(label: impl Into<String>, value: u8) -> Self {
        Self {
            label: label.into(),
            value,
            enabled: true,
        }
    }

    /// A tier that draws muted and rejects clicks (e.g. a level the current
    /// hardware does not expose).
    pub fn disabled(label: impl Into<String>, value: u8) -> Self {
        Self {
            label: label.into(),
            value,
            enabled: false,
        }
    }
}

/// The persistent, per-control spring state the caller owns across frames.
///
/// This is mechanism-free storage: the widget advances it through
/// [`crate::widgets::motion`], but the caller decides *when* it exists and
/// *what* its target is (policy), matching the `widgets/motion` contract.
#[derive(Debug, Clone, Copy, Default)]
pub struct TieredIndicator {
    /// Spring position in segment units (0.0 == first segment).
    pub spring: Spring,
    /// Whether the spring was primed for a first frame.
    primed: bool,
}

impl TieredIndicator {
    /// A fresh indicator resting on `index`.
    pub fn at(index: usize) -> Self {
        Self {
            spring: Spring::new(index as f32),
            primed: true,
        }
    }

    /// Advance the indicator toward `index` for this frame.
    ///
    /// `reduced_motion` resolves the travel in one frame, per ADR-0029 /
    /// `[INV-ARCH-45]`.
    pub fn advance(&mut self, index: usize, dt_seconds: f32, reduced_motion: bool) {
        let target = index as f32;
        if !self.primed {
            // A control that appears mid-session (hardware detected, tab
            // opened) must not fly in from segment zero.
            self.spring.snap_to(target);
            self.primed = true;
            return;
        }
        self.spring
            .advance(target, INDICATOR_SPRING, dt_seconds, reduced_motion);
    }

    /// Whether the indicator is still travelling; keeps the frame loop alive.
    pub fn anim_pending(&self, index: usize) -> bool {
        !self.spring.settled(index as f32, 0.01, 0.5)
    }
}

/// Draw a tiered segmented control and report what the pointer did.
///
/// The caller owns all policy: what a tier *means*, whether to dispatch, and how
/// to preview a drag. The widget reports the raw interaction in a
/// [`TieredOutcome`], which supports both a plain click and a press-and-drag:
///
/// - **Click** a segment: `clicked` names it.
/// - **Press and drag** across segments: `dragging` stays true and `hovered`
///   follows the pointer, so the caller can retarget the highlight as a live
///   preview; on release `hovered` names the segment under the pointer (which
///   may be `None` if the pointer left the control — a cancel, exactly like a
///   slider released off its track).
///
/// `indicator` is caller-owned spring state (see [`TieredIndicator`]); pass the
/// same instance every frame. `tiers` must be non-empty.
///
/// The control is built entirely from flow containers (a `stack` of the well,
/// the sliding highlight, and the hit rows), never from absolute placement:
/// `f.place` resolves to display coordinates and would escape the enclosing
/// card's flow (`[INV-ARCH-01]`, ADR-0171).
pub fn tiered_control(
    f: &mut Frame,
    id: &str,
    tiers: &[Tier],
    active: usize,
    indicator: &TieredIndicator,
    hud: ControlCenterColors,
    label_size: f32,
    size: (f32, f32),
) -> TieredOutcome {
    tiered(f, id, tiers, active, indicator, hud, Some(label_size), size)
}

/// A compact hardware ladder. The row supplies the current step label and
/// each segment keeps its own accessible name and full-height hit area.
#[cfg(feature = "chrome-control-center")]
pub(crate) fn tiered_level(
    f: &mut Frame,
    id: &str,
    tiers: &[Tier],
    active: usize,
    indicator: &TieredIndicator,
    hud: ControlCenterColors,
    size: (f32, f32),
) -> TieredOutcome {
    tiered(f, id, tiers, active, indicator, hud, None, size)
}

/// Peak hover lift for an unselected compact level mark, interpolated smoothly
/// along Optics' `hover_t` (which also covers keyboard focus).
const LEVEL_HOVER_LIFT: f32 = 0.16;

/// Peak press lift for an unselected compact level mark while held,
/// interpolated along Optics' `active_t`.
const LEVEL_PRESS_LIFT: f32 = 0.28;

/// Compute the fill color of one compact level mark from its spring proximity
/// (`selected` in `0.0..=1.0`) and Optics' smooth pointer/focus feedback.
fn level_mark_color(
    hud: ControlCenterColors,
    selected: f32,
    enabled: bool,
    hover_t: f32,
    active_t: f32,
) -> Color {
    let selected = selected.clamp(0.0, 1.0);
    if !enabled {
        return hud.control_track.lerp(hud.text, selected);
    }
    let lift = (LEVEL_HOVER_LIFT * hover_t.clamp(0.0, 1.0))
        .max(LEVEL_PRESS_LIFT * active_t.clamp(0.0, 1.0));
    hud.control_track.lerp(hud.text, selected.max(lift))
}

fn tiered(
    f: &mut Frame,
    id: &str,
    tiers: &[Tier],
    active: usize,
    indicator: &TieredIndicator,
    hud: ControlCenterColors,
    label_size: Option<f32>,
    size: (f32, f32),
) -> TieredOutcome {
    let mut outcome = TieredOutcome::default();
    if tiers.is_empty() || size.0 <= 1.0 || size.1 <= 1.0 {
        return outcome;
    }
    let original = f.theme();
    let inset = if label_size.is_some() { 4.0 } else { 0.0 };
    let inner_w = (size.0 - inset * 2.0).max(1.0);
    let inner_h = (size.1 - inset * 2.0).max(1.0);
    let seg_w = inner_w / tiers.len() as f32;
    let active = active.min(tiers.len() - 1);

    // The spring position is clamped to the segment range so an overshoot never
    // paints outside the well.
    let spring_pos = indicator.spring.value.clamp(0.0, (tiers.len() - 1) as f32);

    let mut selected = None;
    f.stack().width(size.0).height(size.1).show(|f| {
        if label_size.is_some() {
            // 1. Recessed well: the control's own track, one step below the card
            //    surface.
            let (well_border, well_border_w) = hud.tile_border(false);
            f.row()
                .with_opts(&LayoutOpts {
                    width: size.0,
                    height: size.1,
                    corner_radii: optics_ui::CornerRadii::uniform(size.1 * 0.5),
                    bg: hud.surface_recessed,
                    border: well_border,
                    border_width: well_border_w,
                    ..Default::default()
                })
                .show(|_| {});

            // 2. Sliding highlight, pushed to its spring position by a leading
            //    spacer inside a full-width row.
            f.row()
                .with_opts(&LayoutOpts {
                    width: size.0,
                    height: size.1,
                    cross: Align::Center,
                    ..Default::default()
                })
                .show(|f| {
                    f.spacer(inset + spring_pos * seg_w);
                    let (thumb_border, thumb_border_w) = hud.tile_border(true);
                    f.row()
                        .with_opts(&LayoutOpts {
                            width: seg_w,
                            height: inner_h,
                            corner_radii: optics_ui::CornerRadii::uniform(inner_h * 0.5),
                            bg: hud.selection_surface,
                            border: thumb_border,
                            border_width: thumb_border_w,
                            ..Default::default()
                        })
                        .show(|_| {});
                });
        }
        // 3. Hit areas, laid out across the inner width; they sit above the
        //    highlight in the stack so every segment stays reachable, including
        //    the one the highlight covers.
        f.row()
            .with_opts(&LayoutOpts {
                width: size.0,
                height: size.1,
                padding: optics_ui::Insets::all(inset),
                cross: Align::Center,
                ..Default::default()
            })
            .show(|f| {
                f.for_each(
                    tiers.iter().enumerate(),
                    |(index, _)| (id, *index),
                    |f, (index, tier)| {
                        let is_active = index == active;
                        let fg = if !tier.enabled {
                            hud.text_muted.with_alpha(140)
                        } else if is_active {
                            hud.accent
                        } else {
                            hud.text_muted
                        };
                        // Keep the full pointer target and keyboard focus ring. For
                        // hardware levels only the six-pixel mark responds, easing
                        // smoothly along Optics' `hover_t` / `active_t`.
                        let style = if label_size.is_none() {
                            optics_ui::Style::new()
                                .with_bg_hover(Color::TRANSPARENT)
                                .with_bg_pressed(Color::TRANSPARENT)
                        } else {
                            optics_ui::Style::default()
                        };
                        f.set_theme(themes::hud(&hud).with_fg(fg));
                        let (response, _) = f
                            .row()
                            .with_opts(&LayoutOpts {
                                width: seg_w,
                                height: inner_h,
                                style,
                                disabled: !tier.enabled,
                                cross: Align::Center,
                                corner_radii: optics_ui::CornerRadii::uniform(inner_h * 0.5),
                                bg: Color::TRANSPARENT,
                                ..Default::default()
                            })
                            .id_label(id, &tier.label)
                            .show(|f| {
                                // Read the pressable's response before any child
                                // replaces the last response.
                                let state = f.response();
                                let hover_t = if tier.enabled { state.hover_t } else { 0.0 };
                                let active_t = if tier.enabled { state.active_t } else { 0.0 };
                                f.centered(seg_w, inner_h, |f| {
                                    if let Some(label_size) = label_size {
                                        let label_fg = if tier.enabled && !is_active {
                                            let ink = hud.text_muted.lerp(hud.text, hover_t);
                                            let alpha = (f32::from(ink.a())
                                                * (1.0 - 0.18 * active_t))
                                                .round()
                                                as u8;
                                            ink.with_alpha(alpha)
                                        } else {
                                            fg
                                        };
                                        f.set_theme(themes::hud(&hud).with_fg(label_fg));
                                        f.label_with(
                                            &tier.label,
                                            &optics_ui::LabelOpts {
                                                size: label_size,
                                                weight: DISPLAY_WEIGHT,
                                                ..Default::default()
                                            },
                                        );
                                    } else {
                                        let selected =
                                            (1.0 - (spring_pos - index as f32).abs()).max(0.0);
                                        f.row()
                                            .with_opts(&LayoutOpts {
                                                width: (seg_w - 3.0).max(1.0),
                                                height: 6.0,
                                                corner_radii: optics_ui::CornerRadii::uniform(3.0),
                                                bg: level_mark_color(
                                                    hud,
                                                    selected,
                                                    tier.enabled,
                                                    hover_t,
                                                    active_t,
                                                ),
                                                ..Default::default()
                                            })
                                            .show(|_| {});
                                    }
                                });
                            });
                        // `pressed` is reported only by the segment that captured
                        // the press, and stays true for the whole hold — so any
                        // pressed segment means a drag is in flight.
                        if response.pressed {
                            outcome.dragging = true;
                        }
                        if response.hovered && tier.enabled {
                            outcome.hovered = Some(index);
                        }
                        if response.clicked && tier.enabled && !is_active {
                            selected = Some(index);
                        }
                    },
                );
            });
    });

    f.set_theme(original);
    outcome.clicked = selected;
    outcome
}

/// The panel's display label weight (bold sans, the game-HUD voice).
const DISPLAY_WEIGHT: f32 = 700.0;

#[cfg(test)]
mod tests {
    use super::*;
    use optics_ui::{Input, MouseButton, Ui};

    fn tiers() -> Vec<Tier> {
        vec![
            Tier::new("0%", 0),
            Tier::new("50%", 50),
            Tier::new("100%", 100),
        ]
    }

    /// Drive one frame and return the widget's outcome.
    fn frame(
        ui: &mut Ui,
        input: &Input,
        indicator: &TieredIndicator,
        active: usize,
    ) -> TieredOutcome {
        let mut outcome = TieredOutcome::default();
        ui.frame(input, |f| {
            outcome = tiered_control(
                f,
                "t",
                &tiers(),
                active,
                indicator,
                ControlCenterColors::dark(),
                12.0,
                (200.0, 24.0),
            );
        });
        let snap = ui.snapshot().unwrap();
        ui.activate(&snap).unwrap();
        outcome
    }

    #[test]
    fn click_reports_the_released_segment() {
        let mut ui = Ui::headless().unwrap();
        let indicator = TieredIndicator::at(0);
        // First frame resolves the widget's geometry.
        let _ = frame(&mut ui, &Input::new((200.0, 24.0), 0.05), &indicator, 0);
        // Segment centres are at x = 4 + (i + 0.5) * (192/3).
        let seg1_x = 4.0 + 1.5 * 64.0;
        let mut input = Input::new((200.0, 24.0), 0.05);
        input.set_cursor(seg1_x, 12.0);
        let _ = frame(&mut ui, &input, &indicator, 0);
        // Press on segment 1, then release on it.
        input.set_mouse_down(MouseButton::Left, true);
        input.set_mouse_pressed(MouseButton::Left, true);
        let pressed = frame(&mut ui, &input, &indicator, 0);
        assert!(pressed.dragging, "a held press reports a drag in flight");
        input.set_mouse_down(MouseButton::Left, false);
        input.set_mouse_pressed(MouseButton::Left, false);
        input.set_mouse_released(MouseButton::Left, true);
        let released = frame(&mut ui, &input, &indicator, 0);
        assert_eq!(released.clicked, Some(1));
        assert!(!released.dragging, "release ends the drag");
    }

    #[test]
    fn empty_tiers_is_inert() {
        let mut ui = Ui::headless().unwrap();
        let indicator = TieredIndicator::at(0);
        let input = Input::new((200.0, 24.0), 0.05);
        let mut outcome = TieredOutcome::default();
        ui.frame(&input, |f| {
            outcome = tiered_control(
                f,
                "t",
                &[],
                0,
                &indicator,
                ControlCenterColors::dark(),
                12.0,
                (200.0, 24.0),
            );
        });
        assert_eq!(outcome, TieredOutcome::default());
    }

    #[test]
    fn level_mark_color_interpolates_smoothly_for_hover_press_and_disabled() {
        for hud in [ControlCenterColors::dark(), ControlCenterColors::light()] {
            let rest = level_mark_color(hud, 0.0, true, 0.0, 0.0);
            let mid_hover = level_mark_color(hud, 0.0, true, 0.5, 0.0);
            let full_hover = level_mark_color(hud, 0.0, true, 1.0, 0.0);
            let full_press = level_mark_color(hud, 0.0, true, 1.0, 1.0);
            let active = level_mark_color(hud, 1.0, true, 1.0, 1.0);
            let disabled = level_mark_color(hud, 0.0, false, 1.0, 1.0);

            assert_eq!(rest, hud.control_track);
            assert_eq!(
                mid_hover,
                hud.control_track.lerp(hud.text, LEVEL_HOVER_LIFT * 0.5)
            );
            assert_eq!(
                full_hover,
                hud.control_track.lerp(hud.text, LEVEL_HOVER_LIFT)
            );
            assert_eq!(
                full_press,
                hud.control_track.lerp(hud.text, LEVEL_PRESS_LIFT)
            );
            assert_ne!(rest, mid_hover);
            assert_ne!(mid_hover, full_hover);
            assert_ne!(full_hover, full_press);
            assert_eq!(active, hud.text);
            assert_eq!(disabled, hud.control_track);
        }
    }

    #[cfg(feature = "chrome-control-center")]
    #[test]
    fn tiered_level_restores_parent_theme_and_reports_hover_and_click() {
        let mut ui = Ui::headless().unwrap();
        let indicator = TieredIndicator::at(0);
        let hud = ControlCenterColors::dark();
        let mut run = |input: &Input| {
            let mut outcome = TieredOutcome::default();
            ui.frame(input, |f| {
                let base = themes::hud(&hud).with_fg(hud.accent);
                f.set_theme(base);
                outcome = tiered_level(f, "kbd", &tiers(), 0, &indicator, hud, (180.0, 28.0));
                assert_eq!(f.theme().fg(), base.fg());
            });
            let snap = ui.snapshot().unwrap();
            ui.activate(&snap).unwrap();
            outcome
        };

        // First frame resolves geometry; cursor outside keeps hover empty.
        let mut input = Input::new((200.0, 40.0), 0.016);
        input.set_cursor(199.0, 39.0);
        assert_eq!(run(&input).hovered, None);

        // Moving onto segment 1 reports hover immediately while Optics eases hover_t.
        input.set_cursor(90.0, 14.0);
        let hovered = run(&input);
        assert_eq!(hovered.hovered, Some(1));

        // Pressing and releasing segment 1 commits the selection.
        input.set_mouse_down(MouseButton::Left, true);
        input.set_mouse_pressed(MouseButton::Left, true);
        let pressed = run(&input);
        assert!(pressed.dragging);
        input.set_mouse_down(MouseButton::Left, false);
        input.set_mouse_pressed(MouseButton::Left, false);
        input.set_mouse_released(MouseButton::Left, true);
        let released = run(&input);
        assert_eq!(released.clicked, Some(1));
        assert!(!released.dragging);
    }
}
