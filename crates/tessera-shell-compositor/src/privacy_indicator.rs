//! The privacy indicator: an always-on mark while the screen or the
//! microphone is being captured (ADR-0313, amended by ADR-0327, restating
//! ADR-0128 §4 and ADR-0216).
//!
//! A small capsule holds one dot per live capture: red while the screen is
//! recorded or cast (`capture_streams`/`cast_streams`), orange while an
//! application captures audio (`microphone_active`). It exists only while one
//! of them is live and is otherwise absent.
//!
//! It sits centered on Skylight's Hot Zone mount (top center by default) as
//! Skylight's non-collapsed resting state (ADR-0327). When Skylight expands
//! into a moment or card, Skylight morphs out of this exact capsule rectangle
//! and reserves a matching slot along its mounted side so the privacy dots
//! fuse seamlessly into the expanded body.
//!
//! The compositor draws it, above every other chrome, in every presentation:
//! over fullscreen windows, modal prompts, Reel, the Vista
//! and the Aperture freeze. An indicator that steps aside is a promise the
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
use tessera_desktop::hot_zone::{HotZoneBinding, HotZoneTarget};
use tessera_desktop::window::Window;
use tessera_desktop::workspace::WorkspaceSnapshot;
use tessera_i18n::Localizer;

use tessera_shell::component::{Chrome, ChromeEvents, ChromeUpdate};
use tessera_shell::privacy_slot::{
    PRIVACY_CONTROL_WIDTH, PRIVACY_DOT, PRIVACY_DOT_GAP, PRIVACY_HEIGHT, PRIVACY_PAD, PrivacyState,
    fill_at,
};

/// Retirement drain frames after the capsule leaves a region (ADR-0227).
const RETIRE_DRAIN_FRAMES: u8 = 4;

/// The compositor-drawn privacy indicator.
pub struct PrivacyIndicator {
    privacy: PrivacyState,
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
            privacy: PrivacyState::default(),
            mount: None,
            design: Design::dark(),
            display: (0.0, 0.0),
            painted: None,
            vacated: None,
            retire_frames: 0,
        }
    }

    fn rect(&self) -> Option<Rect> {
        self.privacy.capsule_rect(self.mount, self.display)
    }

    fn halo(&self, rect: Rect) -> Rect {
        materials::elevation_bounds(&self.design, SurfaceRole::Chip, rect, 1.0)
    }
}

impl Chrome for PrivacyIndicator {
    fn layer(&self) -> tessera_shell::ChromeLayer {
        tessera_shell::ChromeLayer::Privacy
    }

    fn persistent_decoration(&self) -> bool {
        true
    }

    fn privacy_indicator(&self) -> bool {
        true
    }

    fn update(&mut self, update: ChromeUpdate<'_>) {
        match update {
            ChromeUpdate::DesktopControl(active) => self.privacy.desktop_control = active,
            ChromeUpdate::SystemStatus(status) => {
                self.privacy = PrivacyState::from_status(status, self.privacy.desktop_control);
            }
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
        body.corner_radii = CornerRadii::uniform(PRIVACY_HEIGHT * 0.5);
        materials::place_floating(
            frame,
            "tessera-privacy-indicator",
            SurfaceRole::Chip,
            &design,
            rect,
            body,
            |f| {
                if self.privacy.desktop_control {
                    f.centered(PRIVACY_CONTROL_WIDTH, PRIVACY_HEIGHT, |f| {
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
            + PRIVACY_PAD
            + if self.privacy.desktop_control {
                PRIVACY_CONTROL_WIDTH
            } else {
                0.
            };
        for (i, tone) in self.privacy.tones().enumerate() {
            let dot = Rect {
                x,
                y: rect.y + PRIVACY_PAD,
                w: PRIVACY_DOT,
                h: PRIVACY_DOT,
            };
            fill_at(
                frame,
                &format!("tessera-privacy-indicator-dot-{i}"),
                dot,
                tone.color(&design),
                PRIVACY_DOT * 0.5,
            );
            x += PRIVACY_DOT + PRIVACY_DOT_GAP;
        }
    }

    fn damage_pending(&self) -> bool {
        self.retire_frames > 0
    }

    fn requires_composition(&self) -> bool {
        // A live capture claims the output before the first frame places it.
        self.privacy.is_active() || self.painted.is_some() || self.retire_frames > 0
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
    use tessera_desktop::dock::DockPosition;
    use tessera_desktop::hot_zone::{Corner, EdgeOffset, HotZonePlace, HotZonePolicy};
    use tessera_desktop::system::SystemStatus;
    use tessera_shell::privacy_slot::{Anchor, EDGE_INSET, Tone};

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
        assert!(chip.rect().unwrap().w >= PRIVACY_CONTROL_WIDTH);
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
        assert_eq!(mic.privacy.tones().collect::<Vec<_>>(), vec![Tone::Warning]);

        let both = indicator(&SystemStatus {
            cast_streams: 1,
            ..live(true, 0)
        });
        assert_eq!(
            both.privacy.tones().collect::<Vec<_>>(),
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
        let mut shell = tessera_shell::Shell::headless().unwrap();
        shell.add(Box::new(PrivacyIndicator::new()));
        shell.set_system_status(live(true, 0));
        shell.set_aperture_freeze(true);
        assert!(shell.requires_composition());
        shell.add(Box::new(crate::SecretPrompt::new()));
        shell.with_component_mut::<crate::SecretPrompt, _>(|p| {
            p.start(crate::SecretPromptParams {
                title: "Unlock".into(),
                reason: None,
            })
        });
        shell.set_aperture_freeze(false);
        assert!(shell.requires_composition());
    }

    #[test]
    fn it_sits_centered_on_skylights_mount_as_resting_state() {
        let privacy = PrivacyState {
            screen: true,
            microphone: true,
            desktop_control: false,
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
            let rect = privacy.capsule_rect(mount, DISPLAY).unwrap();
            let hud = Anchor::resolve(mount, DISPLAY).place((296.0, 140.0), DISPLAY);
            assert!(
                rect.x >= hud.x
                    && rect.x + rect.w <= hud.x + hud.w
                    && rect.y >= hud.y
                    && rect.y + rect.h <= hud.y + hud.h,
                "{place:?}: {rect:?} must fuse inside {hud:?}"
            );
            assert!(rect.x >= 0.0 && rect.x + rect.w <= DISPLAY.0, "{place:?}");
            assert!(rect.y >= 0.0 && rect.y + rect.h <= DISPLAY.1, "{place:?}");
        }
        // Unmounted, it sits centered at the top edge.
        let rect = privacy.capsule_rect(None, DISPLAY).unwrap();
        assert_eq!(rect.y, EDGE_INSET);
        assert!(((rect.x + rect.w * 0.5) - DISPLAY.0 * 0.5).abs() < 0.01);
    }
}
