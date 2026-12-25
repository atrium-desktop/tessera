//! Shared edge-anchored slot geometry and privacy capsule metrics
//! (ADR-0312, ADR-0313, ADR-0327).
//!
//! Both `tessera-shell-skylight` (shell-process HUD) and
//! `tessera-shell-compositor::PrivacyIndicator` (always-on compositor
//! capture indicator) resolve their resting slot from this module so the
//! two processes agree on exact coordinates without depending on each other.

use optics_ui::{Color, CornerRadii, Frame, LayoutOpts, Rect};
use tessera_design::{Design, SettingsColors, materials};
use tessera_desktop::dock::DockPosition;
use tessera_desktop::hot_zone::{Corner, HotZoneBinding, HotZonePlace, edge_center_for_offset};
use tessera_desktop::system::SystemStatus;

/// Distance from the mounted edge to the body, and the least distance kept
/// from every other edge (logical px). Clears the 6 px Hot Zone tab.
pub const EDGE_INSET: f32 = 10.0;

/// Shared geometry for the always-on privacy capsule (ADR-0313, ADR-0327).
pub const PRIVACY_DOT: f32 = 8.0;
pub const PRIVACY_DOT_GAP: f32 = 5.0;
pub const PRIVACY_PAD: f32 = 5.0;
pub const PRIVACY_HEIGHT: f32 = PRIVACY_DOT + PRIVACY_PAD * 2.0;
pub const PRIVACY_CONTROL_WIDTH: f32 = 102.0;
/// Breathing clearance between the fused privacy capsule and Skylight content.
const PRIVACY_SLOT_CLEARANCE: f32 = 4.0;

/// Semantic color tone of one status or privacy reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Normal,
    /// Present but not working: a radio that is off or without a link.
    Dim,
    Success,
    Warning,
    Critical,
}

impl Tone {
    /// Resolve this tone against the active desktop design palette.
    #[must_use]
    pub fn color(self, design: &Design) -> Color {
        let status = SettingsColors::for_design(design);
        match self {
            Tone::Normal => design.colors.menu_text,
            Tone::Dim => design.colors.menu_text.with_alpha(110),
            Tone::Success => status.success,
            Tone::Warning => status.warning,
            Tone::Critical => status.critical,
        }
    }
}

/// Live privacy state shared by `PrivacyIndicator` and `Skylight` so both
/// resolve the exact same resting capsule box.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PrivacyState {
    pub screen: bool,
    pub microphone: bool,
    pub desktop_control: bool,
}

impl PrivacyState {
    #[must_use]
    pub fn from_status(status: &SystemStatus, desktop_control: bool) -> Self {
        Self {
            screen: status.capture_streams > 0 || status.cast_streams > 0,
            microphone: status.microphone_active,
            desktop_control,
        }
    }

    #[must_use]
    pub fn dot_count(self) -> usize {
        usize::from(self.screen) + usize::from(self.microphone)
    }

    #[must_use]
    pub fn is_active(self) -> bool {
        self.desktop_control || self.dot_count() > 0
    }

    /// The dots to draw, screen first.
    pub fn tones(self) -> impl Iterator<Item = Tone> {
        [
            self.screen.then_some(Tone::Critical),
            self.microphone.then_some(Tone::Warning),
        ]
        .into_iter()
        .flatten()
    }

    #[must_use]
    pub fn capsule_size(self, display: (f32, f32)) -> Option<(f32, f32)> {
        if !self.is_active() || display.0 <= 0.0 || display.1 <= 0.0 {
            return None;
        }
        let n = self.dot_count() as f32;
        let w = (PRIVACY_PAD * 2.0
            + n * PRIVACY_DOT
            + (n - 1.0).max(0.0) * PRIVACY_DOT_GAP
            + if self.desktop_control {
                PRIVACY_CONTROL_WIDTH
            } else {
                0.0
            })
        .min(display.0);
        Some((w, PRIVACY_HEIGHT))
    }

    /// The resting privacy capsule box, centered on Skylight's Hot Zone mount.
    #[must_use]
    pub fn capsule_rect(self, mount: Option<HotZoneBinding>, display: (f32, f32)) -> Option<Rect> {
        let size = self.capsule_size(display)?;
        Some(Anchor::resolve(mount, display).place(size, display))
    }
}

/// Extra `(top, right, bottom, left)` padding reserved inside an expanded
/// Skylight form so the centered privacy capsule sits cleanly without
/// overlapping text or icons.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SlotInsets {
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
}

impl SlotInsets {
    #[must_use]
    pub fn for_capsule(anchor: Anchor, capsule: Option<Rect>, base_pad: f32) -> Self {
        let Some(capsule) = capsule else {
            return Self::default();
        };
        match anchor.place_kind() {
            HotZonePlace::Edge {
                edge: DockPosition::Top,
                ..
            }
            | HotZonePlace::Corner {
                corner: Corner::TopLeft | Corner::TopRight,
            } => Self {
                top: (capsule.h + PRIVACY_SLOT_CLEARANCE - base_pad).max(0.0),
                ..Self::default()
            },
            HotZonePlace::Edge {
                edge: DockPosition::Bottom,
                ..
            }
            | HotZonePlace::Corner {
                corner: Corner::BottomLeft | Corner::BottomRight,
            } => Self {
                bottom: (capsule.h + PRIVACY_SLOT_CLEARANCE - base_pad).max(0.0),
                ..Self::default()
            },
            HotZonePlace::Edge {
                edge: DockPosition::Left,
                ..
            } => Self {
                left: (capsule.w + PRIVACY_SLOT_CLEARANCE - base_pad).max(0.0),
                ..Self::default()
            },
            HotZonePlace::Edge {
                edge: DockPosition::Right,
                ..
            } => Self {
                right: (capsule.w + PRIVACY_SLOT_CLEARANCE - base_pad).max(0.0),
                ..Self::default()
            },
        }
    }

    #[must_use]
    pub fn width_delta(self) -> f32 {
        self.left + self.right
    }

    #[must_use]
    pub fn height_delta(self) -> f32 {
        self.top + self.bottom
    }
}

/// Where an edge-mounted status body sits: the mounted perimeter place and its
/// coordinate along that edge. With no mount it sits top centre.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Anchor {
    place: HotZonePlace,
    along: f32,
}

impl Anchor {
    #[must_use]
    pub fn place_kind(self) -> HotZonePlace {
        self.place
    }

    #[must_use]
    pub fn resolve(mount: Option<HotZoneBinding>, display: (f32, f32)) -> Self {
        let Some(binding) = mount else {
            return Anchor {
                place: HotZonePlace::edge_center(DockPosition::Top),
                along: display.0 * 0.5,
            };
        };
        let along = match binding.place {
            HotZonePlace::Edge { edge, at } => {
                let length = match edge {
                    DockPosition::Left | DockPosition::Right => display.1,
                    DockPosition::Top | DockPosition::Bottom => display.0,
                };
                edge_center_for_offset(length, at).unwrap_or(length * 0.5)
            }
            HotZonePlace::Corner { .. } => 0.0,
        };
        Anchor {
            place: binding.place,
            along,
        }
    }

    /// A `size` box placed against this anchor, inside the output.
    #[must_use]
    pub fn place(self, size: (f32, f32), display: (f32, f32)) -> Rect {
        let (w, h) = size;
        let (dw, dh) = display;
        let (x, y) = match self.place {
            HotZonePlace::Edge {
                edge: DockPosition::Top,
                ..
            } => (self.along - w * 0.5, EDGE_INSET),
            HotZonePlace::Edge {
                edge: DockPosition::Bottom,
                ..
            } => (self.along - w * 0.5, dh - EDGE_INSET - h),
            HotZonePlace::Edge {
                edge: DockPosition::Left,
                ..
            } => (EDGE_INSET, self.along - h * 0.5),
            HotZonePlace::Edge {
                edge: DockPosition::Right,
                ..
            } => (dw - EDGE_INSET - w, self.along - h * 0.5),
            HotZonePlace::Corner {
                corner: Corner::TopLeft,
            } => (EDGE_INSET, EDGE_INSET),
            HotZonePlace::Corner {
                corner: Corner::TopRight,
            } => (dw - EDGE_INSET - w, EDGE_INSET),
            HotZonePlace::Corner {
                corner: Corner::BottomLeft,
            } => (EDGE_INSET, dh - EDGE_INSET - h),
            HotZonePlace::Corner {
                corner: Corner::BottomRight,
            } => (dw - EDGE_INSET - w, dh - EDGE_INSET - h),
        };
        let clamp = |v: f32, size: f32, extent: f32| {
            v.clamp(
                EDGE_INSET.min(extent - size),
                (extent - size - EDGE_INSET).max(0.0),
            )
        };
        Rect {
            x: clamp(x, w, dw),
            y: clamp(y, h, dh),
            w,
            h,
        }
    }

    /// The zero-size point the body grows out of and folds back into: the
    /// middle of where a `size` box would sit, pulled to the mounted edge.
    #[must_use]
    pub fn origin(self, size: (f32, f32), display: (f32, f32)) -> Rect {
        let rect = self.place(size, display);
        let (x, y) = match self.place {
            HotZonePlace::Edge {
                edge: DockPosition::Top,
                ..
            }
            | HotZonePlace::Corner {
                corner: Corner::TopLeft | Corner::TopRight,
            } => (rect.x + rect.w * 0.5, rect.y),
            HotZonePlace::Edge {
                edge: DockPosition::Bottom,
                ..
            }
            | HotZonePlace::Corner {
                corner: Corner::BottomLeft | Corner::BottomRight,
            } => (rect.x + rect.w * 0.5, rect.y + rect.h),
            HotZonePlace::Edge {
                edge: DockPosition::Left,
                ..
            } => (rect.x, rect.y + rect.h * 0.5),
            HotZonePlace::Edge {
                edge: DockPosition::Right,
                ..
            } => (rect.x + rect.w, rect.y + rect.h * 0.5),
        };
        Rect {
            x,
            y,
            w: 0.0,
            h: 0.0,
        }
    }
}

/// Place one filled rounded rectangle in chrome coordinates.
pub fn fill_at(frame: &mut Frame, id: &str, rect: Rect, color: Color, radius: f32) {
    frame.place(
        id,
        &materials::chrome_place(
            rect,
            LayoutOpts {
                bg: color,
                corner_radii: CornerRadii::uniform(radius),
                padding: optics_ui::Insets::ZERO,
                ..materials::surface_layout()
            },
        ),
        |_| {},
    );
}
