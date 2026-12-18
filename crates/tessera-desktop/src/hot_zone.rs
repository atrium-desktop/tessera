//! Flexible perimeter Hot Zones and shared anchor geometry.
//!
//! Edges are addressed continuously by [`EdgeOffset`] (`0..=1000`, permille
//! along the corner-safe span) and corners are addressed by [`Corner`]. The
//! compositor, shell chrome, sheets and Settings all resolve the exact same
//! [`resolve_hot_zones`] geometry.

use crate::dock::DockPosition;

/// Default pointer proximity radius (logical px) within which a bound Hot Zone
/// reveals its bezel-flush visual affordance.
pub const DEFAULT_HOT_ZONE_PROXIMITY_PX: f32 = 48.0;

/// Minimum allowed proximity radius (logical px).
pub const MIN_HOT_ZONE_PROXIMITY_PX: f32 = 12.0;

/// Maximum allowed proximity radius (logical px).
pub const MAX_HOT_ZONE_PROXIMITY_PX: f32 = 240.0;

/// Default intent dwell duration (ms) for `Hover`-triggered zones.
pub const DEFAULT_HOT_ZONE_HOVER_DWELL_MS: u32 = 140;

/// Maximum visual length of an edge Hot Zone tab (logical px).
pub const EDGE_TAB_LENGTH: f32 = 128.0;

/// Minimum length an edge Hot Zone tab can shrink to when sharing a tight edge.
pub const MIN_EDGE_TAB_LENGTH: f32 = 32.0;

/// Minimum gap kept between two adjacent edge tabs (logical px).
pub const EDGE_TAB_GAP: f32 = 8.0;

/// Visual thickness of a revealed edge tab protruding inward from the bezel.
pub const EDGE_TAB_THICKNESS: f32 = 6.0;

/// Physical edge trigger hitbox depth (logical px).
pub const EDGE_TRIGGER_DEPTH: f32 = 6.0;

/// Radius of the revealed corner transition arc hugging each screen corner.
pub const CORNER_ARC_RADIUS: f32 = 22.0;

/// Separation kept between corner spans and edge tabs so no two zones overlap.
pub const CORNER_EDGE_CLEARANCE: f32 = 16.0;

/// Trigger hitbox extent at each screen vertex (10×10 px).
pub const CORNER_TRIGGER_SIZE: f32 = 10.0;

/// Minimum normalized spacing (permille, 4%) between two bindings on the same edge.
pub const MIN_EDGE_OFFSET_GAP: u16 = 40;

/// One of the four screen corners.
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "kebab-case")
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Corner {
    pub const ALL: [Self; 4] = [
        Self::TopLeft,
        Self::TopRight,
        Self::BottomLeft,
        Self::BottomRight,
    ];

    #[inline]
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::TopLeft => "top-left",
            Self::TopRight => "top-right",
            Self::BottomLeft => "bottom-left",
            Self::BottomRight => "bottom-right",
        }
    }

    /// Corresponding horizontal edge and endpoint for sheet placement.
    #[inline]
    #[must_use]
    pub const fn as_sheet_anchor(self) -> SheetAnchor {
        match self {
            Self::TopLeft => SheetAnchor {
                edge: DockPosition::Top,
                at: EdgeOffset::START,
            },
            Self::TopRight => SheetAnchor {
                edge: DockPosition::Top,
                at: EdgeOffset::END,
            },
            Self::BottomLeft => SheetAnchor {
                edge: DockPosition::Bottom,
                at: EdgeOffset::START,
            },
            Self::BottomRight => SheetAnchor {
                edge: DockPosition::Bottom,
                at: EdgeOffset::END,
            },
        }
    }
}

/// Normalized position along an edge's corner-safe span, stored in permille
/// (`0..=1000`, where `0` is start, `500` is center and `1000` is end).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EdgeOffset(u16);

impl EdgeOffset {
    pub const MAX: u16 = 1000;
    pub const START: Self = Self(0);
    pub const QUARTER: Self = Self(250);
    pub const CENTER: Self = Self(500);
    pub const THREE_QUARTERS: Self = Self(750);
    pub const DEFAULT_TOP_CONTROLS: Self = Self(800);
    pub const END: Self = Self(1000);

    #[inline]
    #[must_use]
    pub const fn new(permille: u16) -> Option<Self> {
        if permille <= Self::MAX {
            Some(Self(permille))
        } else {
            None
        }
    }

    #[inline]
    #[must_use]
    pub const fn clamped(permille: u16) -> Self {
        if permille > Self::MAX {
            Self(Self::MAX)
        } else {
            Self(permille)
        }
    }

    #[inline]
    #[must_use]
    pub fn from_fraction(fraction: f32) -> Self {
        if !fraction.is_finite() {
            return Self::CENTER;
        }
        let clamped = fraction.clamp(0.0, 1.0);
        Self((clamped * f32::from(Self::MAX)).round() as u16)
    }

    #[inline]
    #[must_use]
    pub const fn permille(self) -> u16 {
        self.0
    }

    #[inline]
    #[must_use]
    pub fn as_fraction(self) -> f32 {
        f32::from(self.0) / f32::from(Self::MAX)
    }

    #[inline]
    #[must_use]
    pub fn percent(self) -> f32 {
        f32::from(self.0) / 10.0
    }

    #[inline]
    #[must_use]
    pub const fn abs_diff(self, other: Self) -> u16 {
        self.0.abs_diff(other.0)
    }
}

impl Default for EdgeOffset {
    fn default() -> Self {
        Self::CENTER
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for EdgeOffset {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_f64(f64::from(self.0) / f64::from(Self::MAX))
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for EdgeOffset {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = f64::deserialize(deserializer)?;
        if !value.is_finite() || !(0.0..=1.0).contains(&value) {
            return Err(serde::de::Error::custom(
                "edge offset must be a finite number between 0.0 and 1.0",
            ));
        }
        Ok(Self((value * f64::from(Self::MAX)).round() as u16))
    }
}

/// A physical location along the screen perimeter: any normalized position
/// along one of the four edges, or one of the four screen corners.
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "kind", rename_all = "kebab-case")
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HotZonePlace {
    Edge {
        edge: DockPosition,
        #[cfg_attr(feature = "serde", serde(default))]
        at: EdgeOffset,
    },
    Corner {
        corner: Corner,
    },
}

impl HotZonePlace {
    #[inline]
    #[must_use]
    pub const fn edge(edge: DockPosition, at: EdgeOffset) -> Self {
        Self::Edge { edge, at }
    }

    #[inline]
    #[must_use]
    pub const fn edge_center(edge: DockPosition) -> Self {
        Self::Edge {
            edge,
            at: EdgeOffset::CENTER,
        }
    }

    #[inline]
    #[must_use]
    pub const fn corner(corner: Corner) -> Self {
        Self::Corner { corner }
    }

    #[inline]
    #[must_use]
    pub const fn is_edge(self) -> bool {
        matches!(self, Self::Edge { .. })
    }

    #[inline]
    #[must_use]
    pub const fn is_corner(self) -> bool {
        matches!(self, Self::Corner { .. })
    }

    #[inline]
    #[must_use]
    pub const fn dock_edge(self) -> Option<DockPosition> {
        match self {
            Self::Edge { edge, .. } => Some(edge),
            Self::Corner { .. } => None,
        }
    }

    #[inline]
    #[must_use]
    pub const fn as_corner(self) -> Option<Corner> {
        match self {
            Self::Corner { corner } => Some(corner),
            Self::Edge { .. } => None,
        }
    }

    #[inline]
    #[must_use]
    pub const fn as_sheet_anchor(self) -> SheetAnchor {
        match self {
            Self::Edge { edge, at } => SheetAnchor { edge, at },
            Self::Corner { corner } => corner.as_sheet_anchor(),
        }
    }
}

/// How a pointer activates a mounted Hot Zone once inside its trigger hitbox.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "kebab-case"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotZoneTrigger {
    /// Activate after brief continuous dwell inside the trigger hitbox.
    Hover,
    /// Activate on a clean press-and-release inside the trigger hitbox.
    Click,
}

/// Chrome component that can be mounted onto a Hot Zone.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "kebab-case"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HotZoneTarget {
    /// Application Dock (edges only; adapts to horizontal or vertical layout).
    Dock,
    /// Glance HUD: moments and the clicked status card.
    GlanceHud,
    /// Window and workspace Overview.
    Overview,
    /// Quick settings sheet.
    ControlCenter,
    /// Retained notification history.
    Notifications,
    /// Pivot application launcher / intent surface.
    Pivot,
    /// Slide windows off screen to reveal the desktop, or restore them.
    ShowDesktop,
}

/// Declarative mounting capability advertised by a chrome component.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HotZoneCapability {
    /// Whether this component may be mounted in screen corners (all components
    /// support screen edges).
    pub allow_corners: bool,
    /// Default activation semantics when the user does not specify one.
    pub default_trigger: HotZoneTrigger,
}

impl HotZoneCapability {
    #[inline]
    #[must_use]
    pub const fn allows(self, place: HotZonePlace) -> bool {
        self.allow_corners || place.is_edge()
    }
}

impl HotZoneTarget {
    pub const ALL: [Self; 7] = [
        Self::ControlCenter,
        Self::Notifications,
        Self::GlanceHud,
        Self::Overview,
        Self::ShowDesktop,
        Self::Pivot,
        Self::Dock,
    ];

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
            HotZoneTarget::Dock => HotZoneCapability {
                allow_corners: false,
                default_trigger: HotZoneTrigger::Hover,
            },
            HotZoneTarget::GlanceHud
            | HotZoneTarget::Overview
            | HotZoneTarget::ControlCenter
            | HotZoneTarget::Notifications
            | HotZoneTarget::Pivot
            | HotZoneTarget::ShowDesktop => HotZoneCapability {
                allow_corners: true,
                default_trigger: HotZoneTrigger::Click,
            },
        }
    }
}

/// Edge and normalized coordinate where a sheet (Control Center or
/// Notifications) anchors and slides from.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SheetAnchor {
    pub edge: DockPosition,
    pub at: EdgeOffset,
}

impl Default for SheetAnchor {
    fn default() -> Self {
        Self {
            edge: DockPosition::Top,
            at: EdgeOffset::DEFAULT_TOP_CONTROLS,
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
    pub place: HotZonePlace,
    pub target: HotZoneTarget,
    #[cfg_attr(feature = "serde", serde(default))]
    pub secondary: Option<HotZoneTarget>,
    pub trigger: HotZoneTrigger,
}

impl HotZoneBinding {
    #[must_use]
    pub fn new(place: HotZonePlace, target: HotZoneTarget) -> Self {
        Self {
            place,
            target,
            secondary: None,
            trigger: target.capability().default_trigger,
        }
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
        self.resolve().sheet_anchors()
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
    /// Pointer proximity radius (logical px) that reveals bound hot zones.
    pub proximity_px: f32,
    /// Continuous dwell duration (ms) required for `Hover` triggers.
    pub hover_dwell_ms: u32,
    /// Ordered perimeter bindings.
    pub bindings: Vec<HotZoneBinding>,
}

/// Validation failure produced when checking a [`HotZonePolicy`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotZoneValidationError {
    DuplicateCorner {
        corner: Corner,
    },
    OverlappingEdge {
        edge: DockPosition,
    },
    UnsupportedPlace {
        target: HotZoneTarget,
        place: HotZonePlace,
    },
    DuplicateDockBinding,
    InvalidSecondary,
}

impl Default for HotZonePolicy {
    fn default() -> Self {
        Self::with_dock_position(DockPosition::Bottom)
    }
}

impl HotZonePolicy {
    /// Built-in perimeter mapping seeded with `dock_position`.
    #[must_use]
    pub fn with_dock_position(dock_position: DockPosition) -> Self {
        use HotZoneTarget::*;
        let glance_edge = if dock_position == DockPosition::Top {
            DockPosition::Bottom
        } else {
            DockPosition::Top
        };
        let shared = HotZoneBinding {
            secondary: Some(Notifications),
            ..HotZoneBinding::new(
                HotZonePlace::edge(DockPosition::Top, EdgeOffset::DEFAULT_TOP_CONTROLS),
                ControlCenter,
            )
        };
        Self {
            proximity_px: DEFAULT_HOT_ZONE_PROXIMITY_PX,
            hover_dwell_ms: DEFAULT_HOT_ZONE_HOVER_DWELL_MS,
            bindings: vec![
                HotZoneBinding::new(HotZonePlace::edge_center(dock_position), Dock),
                HotZoneBinding::new(HotZonePlace::edge_center(glance_edge), GlanceHud),
                HotZoneBinding::new(HotZonePlace::corner(Corner::TopLeft), Overview),
                shared,
                HotZoneBinding::new(HotZonePlace::corner(Corner::BottomRight), ShowDesktop),
            ],
        }
    }

    /// A primary action determines placement before a secondary shortcut.
    /// Equal priorities use declaration order, including for keyboard opens.
    #[must_use]
    pub fn sheet_anchors(&self) -> SheetAnchors {
        let find = |target| {
            self.bindings
                .iter()
                .find(|b| b.target == target)
                .or_else(|| self.bindings.iter().find(|b| b.secondary == Some(target)))
                .map(|b| b.place.as_sheet_anchor())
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
            for prev in &bindings[..i] {
                match (prev.place, binding.place) {
                    (HotZonePlace::Corner { corner: a }, HotZonePlace::Corner { corner: b })
                        if a == b =>
                    {
                        return Err(HotZoneValidationError::DuplicateCorner { corner: a });
                    }
                    (
                        HotZonePlace::Edge { edge: ea, at: a },
                        HotZonePlace::Edge { edge: eb, at: b },
                    ) if ea == eb && a.abs_diff(b) < MIN_EDGE_OFFSET_GAP => {
                        return Err(HotZoneValidationError::OverlappingEdge { edge: ea });
                    }
                    _ => {}
                }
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
                if !target.capability().allows(binding.place) {
                    return Err(HotZoneValidationError::UnsupportedPlace {
                        target,
                        place: binding.place,
                    });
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

    /// Return the edge currently bound to the Dock, if any.
    #[must_use]
    pub fn dock_edge(&self) -> Option<DockPosition> {
        self.bindings
            .iter()
            .find(|binding| {
                binding.target == HotZoneTarget::Dock
                    || binding.secondary == Some(HotZoneTarget::Dock)
            })
            .and_then(|binding| binding.place.dock_edge())
    }

    /// Where a component is mounted: its primary binding, if any. A
    /// secondary (right-click) action is a shortcut, not a mount.
    #[must_use]
    pub fn mount_of(&self, target: HotZoneTarget) -> Option<HotZoneBinding> {
        self.bindings.iter().copied().find(|b| b.target == target)
    }

    /// The binding at a specific corner, if any.
    #[must_use]
    pub fn binding_at_corner(&self, corner: Corner) -> Option<HotZoneBinding> {
        self.bindings
            .iter()
            .copied()
            .find(|b| b.place == HotZonePlace::corner(corner))
    }
}

/// Resolved physical geometry of one active Hot Zone on a concrete display.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ResolvedZoneGeometry {
    Edge {
        edge: DockPosition,
        center: f32,
        span: f32,
    },
    Corner(Corner),
}

/// One resolved Hot Zone ready for rendering, hit-testing and Settings preview.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedHotZone {
    pub binding_index: usize,
    pub binding: HotZoneBinding,
    pub geometry: ResolvedZoneGeometry,
}

/// Safe margin kept at both ends of every edge to stay clear of corners.
pub const EDGE_CORNER_SAFE_MARGIN: f32 = CORNER_ARC_RADIUS + CORNER_EDGE_CLEARANCE;

/// Map an [`EdgeOffset`] to a logical coordinate along an edge of `length` px.
///
/// Returns `None` if the edge is too short to hold even [`MIN_EDGE_TAB_LENGTH`]
/// between the two corner safety margins.
#[must_use]
pub fn edge_center_for_offset(length: f32, at: EdgeOffset) -> Option<f32> {
    let usable = length - 2.0 * EDGE_CORNER_SAFE_MARGIN;
    if usable < MIN_EDGE_TAB_LENGTH {
        return None;
    }
    let ideal_span = EDGE_TAB_LENGTH.min(usable);
    let min_center = EDGE_CORNER_SAFE_MARGIN + ideal_span * 0.5;
    let max_center = length - EDGE_CORNER_SAFE_MARGIN - ideal_span * 0.5;
    Some(min_center + at.as_fraction() * (max_center - min_center))
}

/// Inverse of [`edge_center_for_offset`]: convert a logical coordinate along
/// an edge of `length` px into a clamped [`EdgeOffset`].
#[must_use]
pub fn edge_offset_for_coord(length: f32, coord: f32) -> EdgeOffset {
    let usable = length - 2.0 * EDGE_CORNER_SAFE_MARGIN;
    if usable <= MIN_EDGE_TAB_LENGTH {
        return EdgeOffset::CENTER;
    }
    let ideal_span = EDGE_TAB_LENGTH.min(usable);
    let min_center = EDGE_CORNER_SAFE_MARGIN + ideal_span * 0.5;
    let max_center = length - EDGE_CORNER_SAFE_MARGIN - ideal_span * 0.5;
    let travel = max_center - min_center;
    if travel <= 0.5 {
        return EdgeOffset::CENTER;
    }
    EdgeOffset::from_fraction((coord - min_center) / travel)
}

/// Resolve all active Hot Zones for `display` (`(width, height)` in logical px).
///
/// Single source of truth shared by compositor/shell hit testing, rendering,
/// and the Settings overview canvas:
/// - Corners remain independent.
/// - Edge tabs never enter the corner safety bands.
/// - Adjacent edge tabs on a tight output shrink symmetrically around their
///   centers down to [`MIN_EDGE_TAB_LENGTH`]; if still unable to fit, the
///   earlier binding in declaration order wins.
#[must_use]
pub fn resolve_hot_zones(bindings: &[HotZoneBinding], display: (f32, f32)) -> Vec<ResolvedHotZone> {
    if display.0.min(display.1) < CORNER_ARC_RADIUS * 2.0 {
        return Vec::new();
    }
    let mut resolved = Vec::with_capacity(bindings.len());

    // Corners resolve directly.
    for (binding_index, &binding) in bindings.iter().enumerate() {
        if let HotZonePlace::Corner { corner } = binding.place {
            resolved.push(ResolvedHotZone {
                binding_index,
                binding,
                geometry: ResolvedZoneGeometry::Corner(corner),
            });
        }
    }

    // Resolve each edge independently with symmetric shrink + declaration-order
    // tie-breaking on extreme narrow outputs.
    for edge in [
        DockPosition::Top,
        DockPosition::Bottom,
        DockPosition::Left,
        DockPosition::Right,
    ] {
        let length = match edge {
            DockPosition::Top | DockPosition::Bottom => display.0,
            DockPosition::Left | DockPosition::Right => display.1,
        };
        let usable = length - 2.0 * EDGE_CORNER_SAFE_MARGIN;
        if usable < MIN_EDGE_TAB_LENGTH {
            continue;
        }
        let ideal_span = EDGE_TAB_LENGTH.min(usable);
        let mut items: Vec<(usize, HotZoneBinding, f32, f32)> = bindings
            .iter()
            .enumerate()
            .filter_map(|(idx, &b)| {
                let HotZonePlace::Edge { edge: e, at } = b.place else {
                    return None;
                };
                if e != edge {
                    return None;
                }
                let center = edge_center_for_offset(length, at)?;
                let max_half = (center - EDGE_CORNER_SAFE_MARGIN)
                    .min(length - EDGE_CORNER_SAFE_MARGIN - center);
                let span = ideal_span.min(2.0 * max_half);
                (span >= MIN_EDGE_TAB_LENGTH).then_some((idx, b, center, span))
            })
            .collect();

        items.sort_by(|a, b| a.2.total_cmp(&b.2).then_with(|| a.0.cmp(&b.0)));

        // Drop lower-priority (later declared) bindings only if two centers are
        // closer than MIN_EDGE_TAB_LENGTH + EDGE_TAB_GAP.
        loop {
            let mut drop_pos = None;
            for w in 0..items.len().saturating_sub(1) {
                let a = items[w];
                let b = items[w + 1];
                if (b.2 - a.2) < MIN_EDGE_TAB_LENGTH + EDGE_TAB_GAP {
                    drop_pos = Some(if a.0 > b.0 { w } else { w + 1 });
                    break;
                }
            }
            if let Some(pos) = drop_pos {
                items.remove(pos);
            } else {
                break;
            }
        }

        // Symmetrically shrink any remaining tabs that overlap their neighbor.
        let count = items.len();
        for i in 0..count {
            let (idx, binding, center, mut span) = items[i];
            if i > 0 {
                let prev_center = items[i - 1].2;
                let max_half = ((center - prev_center) - EDGE_TAB_GAP) * 0.5;
                span = span.min(2.0 * max_half);
            }
            if i + 1 < count {
                let next_center = items[i + 1].2;
                let max_half = ((next_center - center) - EDGE_TAB_GAP) * 0.5;
                span = span.min(2.0 * max_half);
            }
            if span >= MIN_EDGE_TAB_LENGTH {
                resolved.push(ResolvedHotZone {
                    binding_index: idx,
                    binding,
                    geometry: ResolvedZoneGeometry::Edge { edge, center, span },
                });
            }
        }
    }

    resolved.sort_by_key(|z| z.binding_index);
    resolved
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
            assert_eq!(policy.dock_edge(), Some(pos));
            assert_eq!(
                policy.binding_at_corner(Corner::BottomRight),
                Some(HotZoneBinding {
                    place: HotZonePlace::corner(Corner::BottomRight),
                    target: HotZoneTarget::ShowDesktop,
                    secondary: None,
                    trigger: HotZoneTrigger::Click,
                })
            );
        }
    }

    #[test]
    fn dock_rejects_corner_places() {
        let place = HotZonePlace::corner(Corner::TopLeft);
        let policy = HotZonePolicy {
            proximity_px: DEFAULT_HOT_ZONE_PROXIMITY_PX,
            hover_dwell_ms: DEFAULT_HOT_ZONE_HOVER_DWELL_MS,
            bindings: vec![HotZoneBinding {
                place,
                target: HotZoneTarget::Dock,
                secondary: None,
                trigger: HotZoneTrigger::Hover,
            }],
        };
        assert_eq!(
            policy.validate(),
            Err(HotZoneValidationError::UnsupportedPlace {
                target: HotZoneTarget::Dock,
                place,
            })
        );
    }

    #[test]
    fn overlapping_edge_bindings_are_rejected() {
        let policy = HotZonePolicy {
            proximity_px: DEFAULT_HOT_ZONE_PROXIMITY_PX,
            hover_dwell_ms: DEFAULT_HOT_ZONE_HOVER_DWELL_MS,
            bindings: vec![
                HotZoneBinding::new(
                    HotZonePlace::edge(DockPosition::Top, EdgeOffset::CENTER),
                    HotZoneTarget::GlanceHud,
                ),
                HotZoneBinding::new(
                    HotZonePlace::edge(DockPosition::Top, EdgeOffset::clamped(520)),
                    HotZoneTarget::Overview,
                ),
            ],
        };
        assert_eq!(
            policy.validate(),
            Err(HotZoneValidationError::OverlappingEdge {
                edge: DockPosition::Top,
            })
        );
    }

    #[test]
    fn edge_offset_round_trips_with_display_coords() {
        for length in [400.0, 1280.0, 1920.0, 3840.0] {
            for permille in [0, 125, 250, 500, 750, 875, 1000] {
                let at = EdgeOffset::new(permille).unwrap();
                let center = edge_center_for_offset(length, at).unwrap();
                let back = edge_offset_for_coord(length, center);
                assert!(
                    back.abs_diff(at) <= 2,
                    "length={length} at={permille} back={}",
                    back.permille()
                );
            }
        }
    }

    #[test]
    fn tight_edge_shrinks_adjacent_tabs_and_preserves_declaration_order() {
        let bindings = vec![
            HotZoneBinding::new(
                HotZonePlace::edge(DockPosition::Top, EdgeOffset::clamped(450)),
                HotZoneTarget::GlanceHud,
            ),
            HotZoneBinding::new(
                HotZonePlace::edge(DockPosition::Top, EdgeOffset::clamped(550)),
                HotZoneTarget::ControlCenter,
            ),
        ];
        // On a 1000px edge, 10% travel is ~79.6px -> tabs shrink below 128px
        // without overlapping.
        let zones = resolve_hot_zones(&bindings, (1000.0, 800.0));
        assert_eq!(zones.len(), 2);
        let ResolvedZoneGeometry::Edge {
            center: c0,
            span: s0,
            ..
        } = zones[0].geometry
        else {
            panic!("expected edge");
        };
        let ResolvedZoneGeometry::Edge {
            center: c1,
            span: s1,
            ..
        } = zones[1].geometry
        else {
            panic!("expected edge");
        };
        assert!(c0 + s0 * 0.5 + EDGE_TAB_GAP <= c1 - s1 * 0.5 + 0.01);

        // On an extremely narrow 300px output, both cannot fit -> earlier wins.
        let narrow = resolve_hot_zones(&bindings, (300.0, 300.0));
        assert_eq!(narrow.len(), 1);
        assert_eq!(narrow[0].binding.target, HotZoneTarget::GlanceHud);
    }

    #[cfg(feature = "serde")]
    #[test]
    fn settings_carry_distinct_anchors_across_the_shell_boundary() {
        use crate::settings::SettingsSnapshot;
        let mut settings = SettingsSnapshot::default();
        settings.hot_zones.bindings = Some(vec![
            HotZoneBinding::new(
                HotZonePlace::edge(DockPosition::Left, EdgeOffset::THREE_QUARTERS),
                HotZoneTarget::ControlCenter,
            ),
            HotZoneBinding::new(
                HotZonePlace::corner(Corner::BottomLeft),
                HotZoneTarget::Notifications,
            ),
        ]);
        let json = serde_json::to_string(&settings).unwrap();
        let decoded: SettingsSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.hot_zones, settings.hot_zones);
        let anchors = decoded.hot_zones.sheet_anchors();
        assert_eq!(
            anchors.controls,
            SheetAnchor {
                edge: DockPosition::Left,
                at: EdgeOffset::THREE_QUARTERS,
            }
        );
        assert_eq!(
            anchors.notifications,
            SheetAnchor {
                edge: DockPosition::Bottom,
                at: EdgeOffset::START,
            }
        );
    }
}
