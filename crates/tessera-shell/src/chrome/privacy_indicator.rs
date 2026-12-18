//! The privacy indicator: an always-on mark while the screen or the
//! microphone is being captured (ADR-0313, restating ADR-0128 §4 and
//! ADR-0216).
//!
//! A small capsule holds one dot per live capture: red while the screen is
//! recorded or cast (`capture_streams`/`cast_streams`), orange while an
//! application captures audio (`microphone_active`). It exists only while one
//! of them is live and is otherwise absent.
//!
//! It sits beside the Skylight HUD's largest form at the HUD's Hot Zone mount,
//! so the place a user looks for status also answers "is anything listening"
//! and the HUD never covers it.
//!
//! The compositor draws it, above every other chrome, in every presentation:
//! over fullscreen windows, modal prompts, the window switcher, the Vista
//! and the screenshot freeze. An indicator that steps aside is a promise the
//! desktop cannot keep, so while it is visible it vetoes direct scanout, and
//! it is part of captured frames.
//!
//! Invariants enforced:
//! - `[INV-PRIVACY-01]` Visible exactly while a capture is live, in every
//!   presentation state.
//! - `[INV-PRIVACY-02]` Never takes the pointer or the keyboard; cannot be
//!   dismissed.
//! - `[INV-PRIVACY-03]` Static: no animation frames or wake; damage only on
//!   the frame its set of dots or its place changes.

use optics_ui::{CornerRadii, Frame, Input, Rect};
use tessera_design::{Design, SurfaceRole, materials};
use tessera_desktop::dock::DockPosition;
use tessera_desktop::hot_zone::{Corner, HotZoneBinding, HotZonePlace, HotZoneTarget};
use tessera_desktop::system::SystemStatus;
use tessera_desktop::window::Window;
use tessera_desktop::workspace::WorkspaceSnapshot;
use tessera_i18n::Localizer;

use super::skylight_model::{Anchor, EDGE_INSET, Tone, fill_at, largest_rect};
use crate::component::{Chrome, ChromeEvents, ChromeUpdate};

const DOT: f32 = 8.0;
const DOT_GAP: f32 = 5.0;
const PAD: f32 = 5.0;
const HEIGHT: f32 = DOT + PAD * 2.0;
/// Distance kept from the HUD's largest form (logical px).
const HUD_GAP: f32 = 8.0;
/// Retirement drain frames after the capsule leaves a region (ADR-0227).
const RETIRE_DRAIN_FRAMES: u8 = 4;

/// What is being captured.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Captures {
    screen: bool,
    microphone: bool,
}

impl Captures {
    fn of(status: &SystemStatus) -> Self {
        Captures {
            screen: status.capture_streams > 0 || status.cast_streams > 0,
            microphone: status.microphone_active,
        }
    }

    /// The dots to draw, screen first.
    fn tones(self) -> impl Iterator<Item = Tone> {
        [
            self.screen.then_some(Tone::Critical),
            self.microphone.then_some(Tone::Warning),
        ]
        .into_iter()
        .flatten()
    }

    fn count(self) -> usize {
        usize::from(self.screen) + usize::from(self.microphone)
    }
}

/// The capsule's box: beside the HUD's largest form, toward the output's
/// interior, or on the other side when there is no room.
const CONTROL_WIDTH: f32 = 102.;
fn placement(
    mount: Option<HotZoneBinding>,
    captures: Captures,
    display: (f32, f32),
    control: bool,
) -> Rect {
    let n = captures.count() as f32;
    let w = (PAD * 2.0
        + n * DOT
        + (n - 1.0).max(0.0) * DOT_GAP
        + if control { CONTROL_WIDTH } else { 0. })
    .min(display.0);
    let (dw, dh) = display;
    let hud = largest_rect(mount, display);
    let fits_x = |x: f32| x >= EDGE_INSET && x + w <= dw - EDGE_INSET;
    let fits_y = |y: f32| y >= EDGE_INSET && y + HEIGHT <= dh - EDGE_INSET;
    let after_x = hud.x + hud.w + HUD_GAP;
    let before_x = hud.x - HUD_GAP - w;
    let below_y = hud.y + hud.h + HUD_GAP;
    let above_y = hud.y - HUD_GAP - HEIGHT;
    let (x, y) = match Anchor::resolve(mount, display).place_kind() {
        // Along a horizontal edge, level with the HUD's first row.
        HotZonePlace::Edge {
            edge: DockPosition::Top,
            ..
        }
        | HotZonePlace::Corner {
            corner: Corner::TopLeft,
        } => (if fits_x(after_x) { after_x } else { before_x }, EDGE_INSET),
        HotZonePlace::Corner {
            corner: Corner::TopRight,
        } => (
            if fits_x(before_x) { before_x } else { after_x },
            EDGE_INSET,
        ),
        HotZonePlace::Edge {
            edge: DockPosition::Bottom,
            ..
        }
        | HotZonePlace::Corner {
            corner: Corner::BottomLeft,
        } => (
            if fits_x(after_x) { after_x } else { before_x },
            dh - EDGE_INSET - HEIGHT,
        ),
        HotZonePlace::Corner {
            corner: Corner::BottomRight,
        } => (
            if fits_x(before_x) { before_x } else { after_x },
            dh - EDGE_INSET - HEIGHT,
        ),
        // Along a vertical edge, under the HUD.
        HotZonePlace::Edge {
            edge: DockPosition::Left,
            ..
        } => (EDGE_INSET, if fits_y(below_y) { below_y } else { above_y }),
        HotZonePlace::Edge {
            edge: DockPosition::Right,
            ..
        } => (
            dw - EDGE_INSET - w,
            if fits_y(below_y) { below_y } else { above_y },
        ),
    };
    Rect {
        x: x.clamp(0.0, (dw - w).max(0.0)),
        y: y.clamp(0.0, (dh - HEIGHT).max(0.0)),
        w,
        h: HEIGHT,
    }
}

/// The compositor-drawn privacy indicator.
pub struct PrivacyIndicator {
    desktop_control: bool,
    captures: Captures,
    mount: Option<HotZoneBinding>,
    design: Design,
    display: (f32, f32),
    /// The box painted on the last frame, if any.
    painted: Option<Rect>,
    /// The box painted before a change, kept until the change is repaired.
    vacated: Option<Rect>,
    retire_frames: u8,
}

impl Default for PrivacyIndicator {
    fn default() -> Self {
        Self::new()
    }
}

impl PrivacyIndicator {
    #[must_use]
    pub fn new() -> Self {
        Self {
            desktop_control: false,
            captures: Captures::default(),
            mount: None,
            design: Design::dark(),
            display: (0.0, 0.0),
            painted: None,
            vacated: None,
            retire_frames: 0,
        }
    }

    fn rect(&self) -> Option<Rect> {
        ((self.desktop_control || self.captures.count() > 0)
            && self.display.0 > 0.0
            && self.display.1 > 0.0)
            .then(|| {
                placement(
                    self.mount,
                    self.captures,
                    self.display,
                    self.desktop_control,
                )
            })
    }

    fn halo(&self, rect: Rect) -> Rect {
        materials::elevation_bounds(&self.design, SurfaceRole::Chip, rect, 1.0)
    }
}

impl Chrome for PrivacyIndicator {
    fn layer(&self) -> crate::ChromeLayer {
        crate::ChromeLayer::Privacy
    }

    fn persistent_decoration(&self) -> bool {
        true
    }

    fn privacy_indicator(&self) -> bool {
        true
    }

    fn update(&mut self, update: ChromeUpdate<'_>) {
        match update {
            ChromeUpdate::DesktopControl(active) => self.desktop_control = active,
            ChromeUpdate::SystemStatus(status) => self.captures = Captures::of(status),
            ChromeUpdate::Appearance(design) => self.design = *design,
            ChromeUpdate::HotZones(policy) => {
                self.mount = policy.mount_of(HotZoneTarget::Skylight);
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
        self.display = input.display_size();
        if self.retire_frames > 0 {
            self.retire_frames -= 1;
            if self.retire_frames == 0 {
                self.vacated = None;
            }
        }
    }

    fn render(
        &mut self,
        frame: &mut Frame,
        input: &Input,
        _windows: &[Window],
        _workspaces: &WorkspaceSnapshot,
        _i18n: &Localizer,
        out: &mut ChromeEvents,
    ) {
        self.display = input.display_size();
        let rect = self.rect();
        if rect != self.painted {
            // A dot or the place changed: repaint both boxes.
            self.vacated = self.painted.or(self.vacated);
            self.painted = rect;
            self.retire_frames = RETIRE_DRAIN_FRAMES;
            out.scene_changed = true;
        }
        let Some(rect) = rect else {
            return;
        };
        let design = self.design;
        let mut body = materials::surface(&design, SurfaceRole::Chip);
        body.corner_radii = CornerRadii::uniform(HEIGHT * 0.5);
        materials::place_floating(
            frame,
            "tessera-privacy-indicator",
            SurfaceRole::Chip,
            &design,
            rect,
            1.0,
            body,
            |f| {
                if self.desktop_control {
                    f.centered(104., HEIGHT, |f| {
                        f.label_with(
                            "AI  •  Esc",
                            &optics_ui::LabelOpts {
                                size: design.typography.footnote,
                                ..Default::default()
                            },
                        )
                    });
                }
            },
        );
        let mut x = rect.x
            + PAD
            + if self.desktop_control {
                CONTROL_WIDTH
            } else {
                0.
            };
        for (i, tone) in self.captures.tones().enumerate() {
            let dot = Rect {
                x,
                y: rect.y + PAD,
                w: DOT,
                h: DOT,
            };
            fill_at(
                frame,
                &format!("tessera-privacy-indicator-dot-{i}"),
                dot,
                tone.color(&design),
                DOT * 0.5,
            );
            x += DOT + DOT_GAP;
        }
    }

    fn damage_pending(&self) -> bool {
        self.retire_frames > 0
    }

    fn requires_composition(&self) -> bool {
        // A live capture claims the output before the first frame places it.
        self.desktop_control
            || self.captures.count() > 0
            || self.painted.is_some()
            || self.retire_frames > 0
    }

    fn damage_regions(&self, _windows: &[Window], display: (f32, f32)) -> Option<Vec<Rect>> {
        let regions = [self.painted, self.vacated]
            .into_iter()
            .flatten()
            .map(|rect| {
                let halo = self.halo(rect);
                let x0 = halo.x.max(0.0);
                let y0 = halo.y.max(0.0);
                Rect {
                    x: x0,
                    y: y0,
                    w: ((halo.x + halo.w).min(display.0) - x0).max(0.0),
                    h: ((halo.y + halo.h).min(display.1) - y0).max(0.0),
                }
            })
            .collect();
        Some(regions)
    }

    fn painted_regions(&self, _windows: &[Window], _display: (f32, f32)) -> Option<Vec<Rect>> {
        Some(
            self.painted
                .map(|rect| vec![self.halo(rect)])
                .unwrap_or_default(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessera_desktop::hot_zone::{EdgeOffset, HotZonePolicy};

    const DISPLAY: (f32, f32) = (1920.0, 1080.0);

    fn live(microphone: bool, streams: u32) -> SystemStatus {
        SystemStatus {
            microphone_active: microphone,
            capture_streams: streams,
            ..SystemStatus::default()
        }
    }

    fn indicator(status: &SystemStatus) -> PrivacyIndicator {
        let mut indicator = PrivacyIndicator::new();
        indicator.update(ChromeUpdate::HotZones(&HotZonePolicy::default()));
        indicator.update(ChromeUpdate::SystemStatus(status));
        indicator.display = DISPLAY;
        indicator
    }

    #[test]
    fn desktop_control_keeps_the_indicator_visible_without_capture() {
        let mut chip = indicator(&SystemStatus::default());
        chip.update(ChromeUpdate::DesktopControl(true));
        assert!(chip.requires_composition());
        assert!(chip.rect().unwrap().w >= CONTROL_WIDTH);
        chip.update(ChromeUpdate::DesktopControl(false));
        assert!(chip.rect().is_none());
    }

    #[test]
    fn it_exists_exactly_while_a_capture_is_live() {
        let idle = indicator(&SystemStatus::default());
        assert!(idle.rect().is_none());
        assert!(
            !idle.requires_composition(),
            "idle, it never blocks scanout"
        );

        let mic = indicator(&live(true, 0));
        assert!(mic.requires_composition());
        assert_eq!(
            mic.captures.tones().collect::<Vec<_>>(),
            vec![Tone::Warning]
        );

        let both = indicator(&SystemStatus {
            cast_streams: 1,
            ..live(true, 0)
        });
        assert_eq!(
            both.captures.tones().collect::<Vec<_>>(),
            vec![Tone::Critical, Tone::Warning],
            "the screen first, then the microphone"
        );
        assert!(both.rect().unwrap().w > mic.rect().unwrap().w);
    }

    #[test]
    fn it_takes_no_input_and_never_animates() {
        let on = indicator(&live(true, 1));
        let rect = on.rect().unwrap();
        let ws = WorkspaceSnapshot {
            outputs: Vec::new(),
        };
        assert!(!on.captures_pointer(rect.x + 2.0, rect.y + 2.0, DISPLAY, &[], &ws));
        assert!(on.input_region(DISPLAY, &[], &ws).is_empty());
        assert!(!on.captures_keyboard());
        assert!(!on.anim_pending());
        assert_eq!(on.animation_deadline_in(), None);
    }

    #[test]
    fn it_participates_in_every_presentation_state() {
        let on = indicator(&live(true, 0));
        for (freeze, modal, switcher, exclusive) in [
            (true, false, false, false),
            (false, true, false, false),
            (false, false, true, false),
            (false, false, false, true),
            (true, true, true, true),
        ] {
            assert!(crate::participates_in_shell_pass(
                &on, freeze, modal, switcher, exclusive
            ));
        }
    }

    #[test]
    fn it_sits_beside_the_hud_and_clears_it_on_every_mount() {
        let captures = Captures {
            screen: true,
            microphone: true,
        };
        for place in [
            HotZonePlace::edge(DockPosition::Top, EdgeOffset::CENTER),
            HotZonePlace::edge(DockPosition::Top, EdgeOffset::END),
            HotZonePlace::edge(DockPosition::Bottom, EdgeOffset::START),
            HotZonePlace::edge(DockPosition::Left, EdgeOffset::CENTER),
            HotZonePlace::edge(DockPosition::Right, EdgeOffset::END),
            HotZonePlace::corner(Corner::TopLeft),
            HotZonePlace::corner(Corner::TopRight),
            HotZonePlace::corner(Corner::BottomRight),
        ] {
            let mount = Some(HotZoneBinding::new(place, HotZoneTarget::Skylight));
            let rect = placement(mount, captures, DISPLAY, false);
            let hud = largest_rect(mount, DISPLAY);
            let overlaps = rect.x < hud.x + hud.w
                && rect.x + rect.w > hud.x
                && rect.y < hud.y + hud.h
                && rect.y + rect.h > hud.y;
            assert!(!overlaps, "{place:?}: {rect:?} under {hud:?}");
            assert!(rect.x >= 0.0 && rect.x + rect.w <= DISPLAY.0, "{place:?}");
            assert!(rect.y >= 0.0 && rect.y + rect.h <= DISPLAY.1, "{place:?}");
        }
        // Unmounted, it sits beside where the HUD opens: top centre.
        let rect = placement(None, captures, DISPLAY, false);
        assert_eq!(rect.y, EDGE_INSET);
        assert!(rect.x > DISPLAY.0 * 0.5);
    }
}
