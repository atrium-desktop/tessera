//! Adaptive perimeter bindings and panel placement (ADR-0308).
//! The compositor resolves input. Settings and the shell use the same bindings.

use crate::dock::DockPosition;

/// Default pointer proximity radius (in logical pixels) within which a bound
/// Hot Zone reveals its bezel-flush visual affordance.
pub const DEFAULT_HOT_ZONE_PROXIMITY_PX: f32 = 48.0;

/// Minimum allowed proximity radius (logical pixels).
pub const MIN_HOT_ZONE_PROXIMITY_PX: f32 = 12.0;

/// Maximum allowed proximity radius (logical pixels).
pub const MAX_HOT_ZONE_PROXIMITY_PX: f32 = 240.0;

/// Default intent dwell duration (in milliseconds) for `Hover`-triggered slots.
pub const DEFAULT_HOT_ZONE_HOVER_DWELL_MS: u32 = 140;

/// A physical edge or corner. Edge positions are resolved independently per axis.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "kebab-case"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HotZoneSlot {
    Top,
    Bottom,
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl HotZoneSlot {
    /// All eight perimeter slots in deterministic order (edges then corners).
    pub const ALL: [HotZoneSlot; 8] = [
        HotZoneSlot::Top,
        HotZoneSlot::Bottom,
        HotZoneSlot::Left,
        HotZoneSlot::Right,
        HotZoneSlot::TopLeft,
        HotZoneSlot::TopRight,
        HotZoneSlot::BottomLeft,
        HotZoneSlot::BottomRight,
    ];

    /// Whether this slot lies along one of the four screen edges.
    #[inline]
    #[must_use]
    pub const fn is_edge(self) -> bool {
        matches!(
            self,
            HotZoneSlot::Top | HotZoneSlot::Bottom | HotZoneSlot::Left | HotZoneSlot::Right
        )
    }

    /// Whether this slot lies at one of the four screen corners.
    #[inline]
    #[must_use]
    pub const fn is_corner(self) -> bool {
        !self.is_edge()
    }

    /// Convert an edge slot into the matching [`DockPosition`]; returns `None`
    /// for corner slots.
    #[inline]
    #[must_use]
    pub const fn as_dock_position(self) -> Option<DockPosition> {
        match self {
            HotZoneSlot::Top => Some(DockPosition::Top),
            HotZoneSlot::Bottom => Some(DockPosition::Bottom),
            HotZoneSlot::Left => Some(DockPosition::Left),
            HotZoneSlot::Right => Some(DockPosition::Right),
            HotZoneSlot::TopLeft
            | HotZoneSlot::TopRight
            | HotZoneSlot::BottomLeft
            | HotZoneSlot::BottomRight => None,
        }
    }

    /// Convert a [`DockPosition`] into its corresponding edge slot.
    #[inline]
    #[must_use]
    pub const fn from_dock_position(position: DockPosition) -> HotZoneSlot {
        match position {
            DockPosition::Top => HotZoneSlot::Top,
            DockPosition::Bottom => HotZoneSlot::Bottom,
            DockPosition::Left => HotZoneSlot::Left,
            DockPosition::Right => HotZoneSlot::Right,
        }
    }

    /// Single-bit mask identifying this slot.
    #[inline]
    #[must_use]
    pub const fn bit(self) -> u8 {
        match self {
            HotZoneSlot::Top => 1 << 0,
            HotZoneSlot::Bottom => 1 << 1,
            HotZoneSlot::Left => 1 << 2,
            HotZoneSlot::Right => 1 << 3,
            HotZoneSlot::TopLeft => 1 << 4,
            HotZoneSlot::TopRight => 1 << 5,
            HotZoneSlot::BottomLeft => 1 << 6,
            HotZoneSlot::BottomRight => 1 << 7,
        }
    }

    /// Canonical kebab-case name used in configuration and diagnostics.
    #[inline]
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            HotZoneSlot::Top => "top",
            HotZoneSlot::Bottom => "bottom",
            HotZoneSlot::Left => "left",
            HotZoneSlot::Right => "right",
            HotZoneSlot::TopLeft => "top-left",
            HotZoneSlot::TopRight => "top-right",
            HotZoneSlot::BottomLeft => "bottom-left",
            HotZoneSlot::BottomRight => "bottom-right",
        }
    }
}

/// Compact bitmask over the eight [`HotZoneSlot`]s used by chrome components
/// to declare valid mounting positions (`[INV-HOTZONE-03]`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HotZoneSlotMask(u8);

impl HotZoneSlotMask {
    pub const NONE: Self = Self(0);
    pub const TOP: Self = Self(HotZoneSlot::Top.bit());
    pub const BOTTOM: Self = Self(HotZoneSlot::Bottom.bit());
    pub const LEFT: Self = Self(HotZoneSlot::Left.bit());
    pub const RIGHT: Self = Self(HotZoneSlot::Right.bit());
    pub const TOP_LEFT: Self = Self(HotZoneSlot::TopLeft.bit());
    pub const TOP_RIGHT: Self = Self(HotZoneSlot::TopRight.bit());
    pub const BOTTOM_LEFT: Self = Self(HotZoneSlot::BottomLeft.bit());
    pub const BOTTOM_RIGHT: Self = Self(HotZoneSlot::BottomRight.bit());

    pub const EDGES: Self = Self(
        HotZoneSlot::Top.bit()
            | HotZoneSlot::Bottom.bit()
            | HotZoneSlot::Left.bit()
            | HotZoneSlot::Right.bit(),
    );
    pub const CORNERS: Self = Self(
        HotZoneSlot::TopLeft.bit()
            | HotZoneSlot::TopRight.bit()
            | HotZoneSlot::BottomLeft.bit()
            | HotZoneSlot::BottomRight.bit(),
    );
    pub const ALL: Self = Self(0xFF);

    /// Combine two slot masks.
    #[inline]
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Whether `slot` is permitted by this mask.
    #[inline]
    #[must_use]
    pub const fn contains(self, slot: HotZoneSlot) -> bool {
        (self.0 & slot.bit()) != 0
    }
}

/// How a pointer activates a mounted Hot Zone once inside its trigger hitbox.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "kebab-case"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotZoneTrigger {
    /// Activate after brief continuous dwell inside the edge/corner trigger hitbox.
    Hover,
    /// Activate on a clean press-and-release inside the trigger hitbox.
    Click,
}

/// Chrome component that can be mounted onto a Hot Zone slot.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "kebab-case"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HotZoneTarget {
    /// Application Dock (edges only; adapts to horizontal or vertical layout).
    Dock,
    /// Glance HUD: its always-visible marker and the card it opens (ADR-0312).
    GlanceHud,
    /// Window and workspace Overview.
    Overview,
    /// Quick settings sheet.
    ControlCenter,
    /// Retained notification history.
    Notifications,
    /// Pivot application launcher / intent surface.
    Pivot,
    /// Toggle macOS-style Show Desktop (glide visible windows semi-transparently
    /// toward the four screen corners to reveal the desktop, or smoothly restore
    /// them).
    ShowDesktop,
}

/// Declarative Hot Zone mounting contract advertised by a chrome component.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HotZoneCapability {
    /// Perimeter slots this component supports mounting onto.
    pub allowed_slots: HotZoneSlotMask,
    /// Default activation semantics when the user does not specify one.
    pub default_trigger: HotZoneTrigger,
}

impl HotZoneTarget {
    /// Canonical kebab-case name used in configuration and diagnostics.
    #[inline]
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            HotZoneTarget::Dock => "dock",
            HotZoneTarget::GlanceHud => "glance-hud",
            HotZoneTarget::Overview => "overview",
            HotZoneTarget::ControlCenter => "control-center",
            HotZoneTarget::Notifications => "notifications",
            HotZoneTarget::Pivot => "pivot",
            HotZoneTarget::ShowDesktop => "show-desktop",
        }
    }

    /// Component-declared mounting capability and default trigger mode.
    #[inline]
    #[must_use]
    pub const fn capability(self) -> HotZoneCapability {
        match self {
            // A linear icon strip only makes geometric sense along a screen edge.
            HotZoneTarget::Dock => HotZoneCapability {
                allowed_slots: HotZoneSlotMask::EDGES,
                default_trigger: HotZoneTrigger::Hover,
            },
            // A pass along the edge must not raise it (ADR-0312): its marker
            // already answers the common question, so the card is a click.
            HotZoneTarget::GlanceHud => HotZoneCapability {
                allowed_slots: HotZoneSlotMask::ALL,
                default_trigger: HotZoneTrigger::Click,
            },
            HotZoneTarget::Overview => HotZoneCapability {
                allowed_slots: HotZoneSlotMask::ALL,
                default_trigger: HotZoneTrigger::Click,
            },
            HotZoneTarget::ControlCenter | HotZoneTarget::Notifications => HotZoneCapability {
                allowed_slots: HotZoneSlotMask::ALL,
                default_trigger: HotZoneTrigger::Click,
            },
            HotZoneTarget::Pivot => HotZoneCapability {
                allowed_slots: HotZoneSlotMask::ALL,
                default_trigger: HotZoneTrigger::Click,
            },
            HotZoneTarget::ShowDesktop => HotZoneCapability {
                allowed_slots: HotZoneSlotMask::ALL,
                default_trigger: HotZoneTrigger::Click,
            },
        }
    }
}

/// Positions have stable names as the logical edge grows. Start and end
/// are the outermost slots. Before and after flank the center. The last
/// pair fills the gaps between them on wide outputs.
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "kebab-case")
)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum EdgePosition {
    Start,
    NearStart,
    Before,
    #[default]
    Center,
    After,
    NearEnd,
    End,
}

impl EdgePosition {
    pub const ALL: [Self; 7] = [
        Self::Start,
        Self::NearStart,
        Self::Before,
        Self::Center,
        Self::After,
        Self::NearEnd,
        Self::End,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::NearStart => "near-start",
            Self::Before => "before",
            Self::Center => "center",
            Self::After => "after",
            Self::NearEnd => "near-end",
            Self::End => "end",
        }
    }

    #[must_use]
    pub fn capacity(length: f32) -> usize {
        if length < 800.0 {
            1
        } else if length < 1200.0 {
            3
        } else if length < 1800.0 {
            5
        } else {
            7
        }
    }

    /// Absent positions are dormant, never relocated over another binding.
    #[must_use]
    pub fn fraction(self, length: f32) -> Option<f32> {
        let n = Self::capacity(length);
        let index = match self {
            Self::Center => n.div_ceil(2),
            Self::Start if n >= 3 => 1,
            Self::End if n >= 3 => n,
            Self::Before if n >= 5 => n / 2,
            Self::After if n >= 5 => n / 2 + 2,
            Self::NearStart if n == 7 => 2,
            Self::NearEnd if n == 7 => 6,
            _ => return None,
        };
        Some(index as f32 / (n + 1) as f32)
    }
}

#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SheetAnchor {
    pub edge: DockPosition,
    pub position: EdgePosition,
}

impl Default for SheetAnchor {
    fn default() -> Self {
        Self {
            edge: DockPosition::Top,
            position: EdgePosition::End,
        }
    }
}

#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SheetAnchors {
    pub controls: SheetAnchor,
    pub notifications: SheetAnchor,
}

#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HotZoneBinding {
    pub slot: HotZoneSlot,
    pub position: EdgePosition,
    pub target: HotZoneTarget,
    pub secondary: Option<HotZoneTarget>,
    pub trigger: HotZoneTrigger,
}

impl HotZoneBinding {
    #[must_use]
    pub fn new(slot: HotZoneSlot, target: HotZoneTarget) -> Self {
        Self {
            slot,
            position: EdgePosition::Center,
            target,
            secondary: None,
            trigger: target.capability().default_trigger,
        }
    }

    fn anchor(self) -> SheetAnchor {
        use HotZoneSlot::*;
        let (edge, position) = match self.slot {
            TopLeft => (DockPosition::Top, EdgePosition::Start),
            TopRight => (DockPosition::Top, EdgePosition::End),
            BottomLeft => (DockPosition::Bottom, EdgePosition::Start),
            BottomRight => (DockPosition::Bottom, EdgePosition::End),
            Top => (DockPosition::Top, self.position),
            Bottom => (DockPosition::Bottom, self.position),
            Left => (DockPosition::Left, self.position),
            Right => (DockPosition::Right, self.position),
        };
        SheetAnchor { edge, position }
    }
}

/// `None` tracks the Dock and the built-in mapping. An explicit empty list
/// disables the perimeter. Preserve the distinction across edits and restarts.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HotZoneSettings {
    pub dock_position: DockPosition,
    pub bindings: Option<Vec<HotZoneBinding>>,
}

impl HotZoneSettings {
    /// Both presenters derive placement from the same ordered bindings.
    #[must_use]
    pub fn sheet_anchors(&self) -> SheetAnchors {
        self.bindings
            .as_deref()
            .map(HotZonePolicy::anchors_for)
            .unwrap_or_default()
    }

    #[must_use]
    pub fn resolve(&self) -> HotZonePolicy {
        if let Some(bindings) = &self.bindings {
            HotZonePolicy {
                bindings: bindings.clone(),
                proximity_px: DEFAULT_HOT_ZONE_PROXIMITY_PX,
                hover_dwell_ms: DEFAULT_HOT_ZONE_HOVER_DWELL_MS,
            }
        } else {
            HotZonePolicy::with_dock_position(self.dock_position)
        }
    }
}

/// Resolved Hot Zone policy consumed by the shell host and Hot Zone chrome.
#[derive(Debug, Clone, PartialEq)]
pub struct HotZonePolicy {
    /// Pointer proximity radius (logical pixels) that reveals bound hot zones.
    pub proximity_px: f32,
    /// Continuous dwell duration (milliseconds) required for `Hover` triggers.
    pub hover_dwell_ms: u32,
    /// At most one binding at each (slot, position).
    pub bindings: Vec<HotZoneBinding>,
}

/// Validation failure produced when checking a [`HotZonePolicy`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotZoneValidationError {
    DuplicateSlot {
        slot: HotZoneSlot,
    },
    UnsupportedSlot {
        target: HotZoneTarget,
        slot: HotZoneSlot,
    },
    DuplicateDockBinding,
    CornerPosition,
    InvalidSecondary,
}

impl Default for HotZonePolicy {
    fn default() -> Self {
        Self::with_dock_position(DockPosition::Bottom)
    }
}

impl HotZonePolicy {
    /// The top-right corner is also available on small screens where the
    /// end tab does not fit. It is a shortcut to the same pair of sheets.
    #[must_use]
    pub fn with_dock_position(dock_position: DockPosition) -> Self {
        use HotZoneSlot::*;
        use HotZoneTarget::*;
        let dock = HotZoneSlot::from_dock_position(dock_position);
        let glance = if dock == Top { Bottom } else { Top };
        let shared = HotZoneBinding {
            position: EdgePosition::End,
            secondary: Some(Notifications),
            ..HotZoneBinding::new(Top, ControlCenter)
        };
        Self {
            proximity_px: DEFAULT_HOT_ZONE_PROXIMITY_PX,
            hover_dwell_ms: DEFAULT_HOT_ZONE_HOVER_DWELL_MS,
            bindings: vec![
                HotZoneBinding::new(dock, Dock),
                HotZoneBinding::new(glance, GlanceHud),
                HotZoneBinding::new(TopLeft, Overview),
                shared,
                HotZoneBinding {
                    slot: TopRight,
                    position: EdgePosition::Center,
                    ..shared
                },
                HotZoneBinding::new(BottomRight, ShowDesktop),
            ],
        }
    }

    /// A primary action determines placement before a secondary shortcut.
    /// Equal priorities use declaration order, including for keyboard opens.
    #[must_use]
    pub fn sheet_anchors(&self) -> SheetAnchors {
        Self::anchors_for(&self.bindings)
    }

    fn anchors_for(bindings: &[HotZoneBinding]) -> SheetAnchors {
        let find = |target| {
            bindings
                .iter()
                .find(|b| b.target == target)
                .or_else(|| bindings.iter().find(|b| b.secondary == Some(target)))
                .map(|b| b.anchor())
                .unwrap_or_default()
        };
        SheetAnchors {
            controls: find(HotZoneTarget::ControlCenter),
            notifications: find(HotZoneTarget::Notifications),
        }
    }

    pub fn validate(&self) -> Result<(), HotZoneValidationError> {
        Self::validate_bindings(&self.bindings)
    }

    pub fn validate_bindings(bindings: &[HotZoneBinding]) -> Result<(), HotZoneValidationError> {
        let mut dock = false;
        for (i, binding) in bindings.iter().enumerate() {
            let slot = binding.slot;
            if slot.is_corner() && binding.position != EdgePosition::Center {
                return Err(HotZoneValidationError::CornerPosition);
            }
            if bindings[..i]
                .iter()
                .any(|b| b.slot == slot && b.position == binding.position)
            {
                return Err(HotZoneValidationError::DuplicateSlot { slot });
            }
            if binding.secondary.is_some_and(|target| {
                target == binding.target || binding.trigger != HotZoneTrigger::Click
            }) {
                return Err(HotZoneValidationError::InvalidSecondary);
            }
            for target in [Some(binding.target), binding.secondary]
                .into_iter()
                .flatten()
            {
                if !target.capability().allowed_slots.contains(slot) {
                    return Err(HotZoneValidationError::UnsupportedSlot { target, slot });
                }
                if target == HotZoneTarget::Dock {
                    if dock {
                        return Err(HotZoneValidationError::DuplicateDockBinding);
                    }
                    dock = true;
                }
            }
        }
        Ok(())
    }

    /// Return the edge slot currently bound to the Dock, if any.
    #[must_use]
    pub fn dock_slot(&self) -> Option<HotZoneSlot> {
        self.bindings
            .iter()
            .find(|binding| {
                binding.target == HotZoneTarget::Dock
                    || binding.secondary == Some(HotZoneTarget::Dock)
            })
            .map(|binding| binding.slot)
    }

    /// Where a component is mounted: its primary binding, if any. A
    /// secondary (right-click) action is a shortcut, not a mount.
    #[must_use]
    pub fn mount_of(&self, target: HotZoneTarget) -> Option<HotZoneBinding> {
        self.bindings.iter().copied().find(|b| b.target == target)
    }

    /// The binding at a specific edge position. Corners use `Center`.
    #[must_use]
    pub fn binding_for(&self, slot: HotZoneSlot, position: EdgePosition) -> Option<HotZoneBinding> {
        self.bindings
            .iter()
            .copied()
            .find(|binding| binding.slot == slot && binding.position == position)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_policy_is_valid_for_every_dock_edge() {
        for pos in [
            DockPosition::Top,
            DockPosition::Bottom,
            DockPosition::Left,
            DockPosition::Right,
        ] {
            let policy = HotZonePolicy::with_dock_position(pos);
            assert_eq!(policy.validate(), Ok(()));
            assert_eq!(
                policy.dock_slot(),
                Some(HotZoneSlot::from_dock_position(pos))
            );
            assert_eq!(
                policy.binding_for(HotZoneSlot::BottomRight, EdgePosition::Center),
                Some(HotZoneBinding {
                    position: EdgePosition::Center,
                    secondary: None,
                    slot: HotZoneSlot::BottomRight,
                    target: HotZoneTarget::ShowDesktop,
                    trigger: HotZoneTrigger::Click,
                })
            );
        }
    }

    #[test]
    fn dock_rejects_corner_slots() {
        let policy = HotZonePolicy {
            proximity_px: DEFAULT_HOT_ZONE_PROXIMITY_PX,
            hover_dwell_ms: DEFAULT_HOT_ZONE_HOVER_DWELL_MS,
            bindings: vec![HotZoneBinding {
                position: EdgePosition::Center,
                secondary: None,
                slot: HotZoneSlot::TopLeft,
                target: HotZoneTarget::Dock,
                trigger: HotZoneTrigger::Hover,
            }],
        };
        assert_eq!(
            policy.validate(),
            Err(HotZoneValidationError::UnsupportedSlot {
                target: HotZoneTarget::Dock,
                slot: HotZoneSlot::TopLeft,
            })
        );
    }

    #[test]
    fn duplicate_slot_is_rejected() {
        let policy = HotZonePolicy {
            proximity_px: DEFAULT_HOT_ZONE_PROXIMITY_PX,
            hover_dwell_ms: DEFAULT_HOT_ZONE_HOVER_DWELL_MS,
            bindings: vec![
                HotZoneBinding {
                    position: EdgePosition::Center,
                    secondary: None,
                    slot: HotZoneSlot::Top,
                    target: HotZoneTarget::GlanceHud,
                    trigger: HotZoneTrigger::Hover,
                },
                HotZoneBinding {
                    position: EdgePosition::Center,
                    secondary: None,
                    slot: HotZoneSlot::Top,
                    target: HotZoneTarget::Overview,
                    trigger: HotZoneTrigger::Click,
                },
            ],
        };
        assert_eq!(
            policy.validate(),
            Err(HotZoneValidationError::DuplicateSlot {
                slot: HotZoneSlot::Top
            })
        );
    }

    #[test]
    fn positions_keep_their_order_and_fill_only_supported_slots() {
        use EdgePosition::*;
        for (length, count) in [
            (799.9, 1),
            (800., 3),
            (1199.9, 3),
            (1200., 5),
            (1799.9, 5),
            (1800., 7),
            (3840., 7),
        ] {
            let active: Vec<_> = [Start, NearStart, Before, Center, After, NearEnd, End]
                .into_iter()
                .filter_map(|p| p.fraction(length))
                .collect();
            let expected: Vec<_> = (1..=count).map(|i| i as f32 / (count + 1) as f32).collect();
            assert_eq!(active, expected);
            assert_eq!(Center.fraction(length), Some(0.5));
        }
    }

    #[test]
    fn defaults_share_the_outer_top_slot_and_the_corner_shortcut() {
        use HotZoneTarget::*;
        let policy = HotZonePolicy::default();
        let mut shared = policy.bindings.iter().filter(|b| b.target == ControlCenter);
        for (slot, position) in [
            (HotZoneSlot::Top, EdgePosition::End),
            (HotZoneSlot::TopRight, EdgePosition::Center),
        ] {
            let b = shared.next().unwrap();
            assert_eq!(
                (b.slot, b.position, b.secondary, b.trigger),
                (slot, position, Some(Notifications), HotZoneTrigger::Click)
            );
        }
        assert!(shared.next().is_none());
        assert_eq!(policy.sheet_anchors(), SheetAnchors::default());
    }

    #[cfg(feature = "serde")]
    #[test]
    fn settings_carry_distinct_anchors_across_the_shell_boundary() {
        use crate::settings::SettingsSnapshot;
        let mut settings = SettingsSnapshot::default();
        settings.hot_zones.bindings = Some(vec![
            HotZoneBinding {
                position: EdgePosition::After,
                ..HotZoneBinding::new(HotZoneSlot::Left, HotZoneTarget::ControlCenter)
            },
            HotZoneBinding::new(HotZoneSlot::BottomLeft, HotZoneTarget::Notifications),
        ]);
        let json = serde_json::to_string(&settings).unwrap();
        let decoded: SettingsSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.hot_zones, settings.hot_zones);
        let anchors = decoded.hot_zones.sheet_anchors();
        assert_eq!(
            anchors.controls,
            SheetAnchor {
                edge: DockPosition::Left,
                position: EdgePosition::After
            }
        );
        assert_eq!(
            anchors.notifications,
            SheetAnchor {
                edge: DockPosition::Bottom,
                position: EdgePosition::Start
            }
        );
    }
}
