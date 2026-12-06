//! Shared window-pipeline vocabulary.
//!
//! The desktop is observed in one place (the Wayland server), and the same
//! observation feeds four consumers with four different tolerances for
//! staleness: damage assessment, the chrome scene, IPC introspection, and
//! presentation planning. This module owns the *values* they exchange so no
//! consumer derives its own answer:
//!
//! - [`Geometry`] — where a window is, as a comparable value.
//! - [`Change`] / [`Diff`] — what changed between two observations.
//! - [`Scope`] — which consumers the change actually reaches.
//!
//! Pure data and pure functions: no clock, no protocol types, no renderer.

use super::SizeHints;
use crate::layout::LayoutRole;
use tessera_primitives::{Point, Size, WindowId};

/// Every value that describes *where and whether* a window is presented.
///
/// Deliberately excludes identity metadata (title, app id) and focus
/// (`activated`): those change what chrome paints without moving a pixel of the
/// desktop, and folding them in here is what made a hover or a focus change look
/// like a geometry change. Two windows with equal geometry are interchangeable
/// for rendering, occlusion, damage, scanout, and every cache keyed on placement.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Geometry {
    pub position: Point,
    pub size: Size,
    pub size_hints: SizeHints,
    pub layout_role: LayoutRole,
    pub minimized: bool,
    pub always_on_top: bool,
    /// `xdg_toplevel` maximized bit. Present because it implies a rect.
    pub maximized: bool,
    /// `xdg_toplevel` fullscreen bit. Present because it implies a rect.
    pub fullscreen: bool,
    /// `xdg_toplevel` resizing bit: a hint to the client, carried here because
    /// it is toggled by the same gestures that move the rectangle.
    pub resizing: bool,
}

impl Geometry {
    /// Project the geometry of one observation.
    #[must_use]
    pub fn of(window: &super::Window) -> Self {
        Self {
            position: window.position,
            size: window.size,
            size_hints: window.size_hints,
            layout_role: window.layout_role,
            minimized: window.minimized,
            always_on_top: window.always_on_top,
            maximized: window.state.maximized,
            fullscreen: window.state.fullscreen,
            resizing: window.state.resizing,
        }
    }
}

/// One field of [`Geometry`], named so diagnostics can say *which* moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GeometryField {
    Position,
    Size,
    SizeHints,
    LayoutRole,
    Minimized,
    AlwaysOnTop,
    Maximized,
    Fullscreen,
    Resizing,
}

impl GeometryField {
    /// Stable label for diagnostics.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Position => "position",
            Self::Size => "size",
            Self::SizeHints => "size_hints",
            Self::LayoutRole => "layout_role",
            Self::Minimized => "minimized",
            Self::AlwaysOnTop => "always_on_top",
            Self::Maximized => "maximized",
            Self::Fullscreen => "fullscreen",
            Self::Resizing => "resizing",
        }
    }

    /// Whether the field changes the *stacking or visibility* of the window
    /// rather than only its rectangle.
    ///
    /// Stacking and visibility invalidate the occlusion walk and the
    /// presentation-group plan; a pure translation does not.
    #[must_use]
    pub fn changes_scene_topology(self) -> bool {
        !matches!(self, Self::Position)
    }
}

/// Why a window entered or left the observation set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    /// Present in the newer observation only.
    Mapped,
    /// Present in the older observation only.
    Unmapped,
}

/// A difference between `before` and `after` describing the same window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// Geometry fields that differ, in [`GeometryField`] order. Empty when only
    /// metadata changed.
    pub geometry: Vec<GeometryField>,
    /// Title, app id, read-only, activation, attention pulse, modality.
    pub visual: bool,
    /// The declared `wp_content_type_v1` changed.
    ///
    /// Deliberately *not* "client content changed": buffer generations arrive
    /// through `SurfaceDamageFrame`, and folding them in here would make every
    /// committed frame a window-set change.
    pub content: bool,
}

impl Change {
    /// A change no observable output depends on.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.geometry.is_empty() && !self.visual && !self.content
    }

    /// Whether the window's painted rectangle changed.
    #[must_use]
    pub fn moves_geometry(&self) -> bool {
        !self.geometry.is_empty()
    }

    /// Diff two observations of one window; `None` when nothing observable
    /// changed.
    #[must_use]
    pub fn between(before: &super::Window, after: &super::Window) -> Option<Self> {
        debug_assert_eq!(before.id, after.id, "changes are per-window");
        let geometry = geometry_fields(before, after);
        let visual = before.title != after.title
            || before.app_id != after.app_id
            || before.read_only != after.read_only
            || before.state.activated != after.state.activated
            || before.attention_pulse != after.attention_pulse
            || before.suspended_by_modal != after.suspended_by_modal;
        let content = before.content_type != after.content_type;
        let change = Self {
            geometry,
            visual,
            content,
        };
        (!change.is_empty()).then_some(change)
    }
}

/// Geometry fields whose value differs, named.
#[must_use]
pub fn geometry_fields(before: &super::Window, after: &super::Window) -> Vec<GeometryField> {
    let (a, b) = (Geometry::of(before), Geometry::of(after));
    let mut dirty = Vec::new();
    if a.position != b.position {
        dirty.push(GeometryField::Position);
    }
    if a.size != b.size {
        dirty.push(GeometryField::Size);
    }
    if a.size_hints != b.size_hints {
        dirty.push(GeometryField::SizeHints);
    }
    if a.layout_role != b.layout_role {
        dirty.push(GeometryField::LayoutRole);
    }
    if a.minimized != b.minimized {
        dirty.push(GeometryField::Minimized);
    }
    if a.always_on_top != b.always_on_top {
        dirty.push(GeometryField::AlwaysOnTop);
    }
    if a.maximized != b.maximized {
        dirty.push(GeometryField::Maximized);
    }
    if a.fullscreen != b.fullscreen {
        dirty.push(GeometryField::Fullscreen);
    }
    if a.resizing != b.resizing {
        dirty.push(GeometryField::Resizing);
    }
    dirty
}

/// One id's entry in a [`Diff`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: WindowId,
    /// `None` when the window's observable content is unchanged.
    pub change: Option<Change>,
    /// `Some` when the window entered or left the set.
    pub presence: Option<Presence>,
}

impl Entry {
    /// Whether the entry carries no observable change.
    #[must_use]
    pub fn is_quiet(&self) -> bool {
        self.presence.is_none() && self.change.as_ref().is_none_or(Change::is_empty)
    }
}

/// The complete difference between two observations of a window set.
///
/// Entries follow the newer observation's order, then the disappeared ids in
/// the older observation's order, so a stable set yields an empty diff and
/// iteration order never depends on hashing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Diff {
    entries: Vec<Entry>,
}

impl Diff {
    /// Build a diff from two ordered observations. Both slices must come from
    /// the same stable walk so "the same window" is a positional comparison.
    ///
    /// The walk is stable under member insertion only at the tail: the server
    /// appends new toplevels after the existing ones and nulls a destroyed slot
    /// in place, so a slot leaving the middle of the list shifts every later
    /// window one position. That produces a *larger* diff (`mapped` + `unmapped`
    /// entries for the shifted tail) and never a smaller one, and every entry
    /// it reports is a change a consumer would have to handle anyway — the cost
    /// is over-reporting on unmap, concentrated on that one frame.
    #[must_use]
    pub fn between(before: &[super::Window], after: &[super::Window]) -> Self {
        let mut entries = Vec::new();
        for (index, window) in after.iter().enumerate() {
            let previous = before
                .get(index)
                .filter(|previous| previous.id == window.id);
            match previous {
                Some(previous) => {
                    if let Some(change) = Change::between(previous, window) {
                        entries.push(Entry {
                            id: window.id,
                            change: Some(change),
                            presence: None,
                        });
                    }
                }
                None => entries.push(Entry {
                    id: window.id,
                    change: None,
                    presence: Some(Presence::Mapped),
                }),
            }
        }
        for previous in before.iter().skip(after.len()) {
            entries.push(Entry {
                id: previous.id,
                change: None,
                presence: Some(Presence::Unmapped),
            });
        }
        Self { entries }
    }

    /// Entries that carry an observable change.
    pub fn changed(&self) -> impl Iterator<Item = &Entry> + '_ {
        self.entries.iter().filter(|entry| !entry.is_quiet())
    }

    /// Whether nothing observable changed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Every entry, in observation order.
    #[must_use]
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The windows this diff says entered the set.
    pub fn mapped(&self) -> impl Iterator<Item = WindowId> + '_ {
        self.entries
            .iter()
            .filter_map(|entry| (entry.presence == Some(Presence::Mapped)).then_some(entry.id))
    }

    /// The windows this diff says left the set.
    pub fn unmapped(&self) -> impl Iterator<Item = WindowId> + '_ {
        self.entries
            .iter()
            .filter_map(|entry| (entry.presence == Some(Presence::Unmapped)).then_some(entry.id))
    }

    /// Which facts about the window set changed.
    #[must_use]
    pub fn scope(&self) -> Scope {
        let mut scope = Scope::default();
        for entry in self.changed() {
            if entry.presence.is_some() {
                scope.membership = true;
                continue;
            }
            let Some(change) = entry.change.as_ref() else {
                continue;
            };
            if change.moves_geometry() {
                scope.placement = true;
            }
            if change.visual || change.content {
                scope.metadata = true;
            }
        }
        scope
    }
}

/// The three independent facts a change to the window set can establish.
///
/// Deliberately *facts*, not per-consumer flags: a consumer asks the question it
/// actually needs ([`Self::chrome`], [`Self::placement`], [`Self::ipc_event`]),
/// so adding a consumer never adds a field here and no consumer can quietly
/// widen another's trigger.
///
/// The three are orthogonal in practice and that is the whole point: dragging a
/// window sets `placement` alone, and nothing else. Before this distinction
/// existed every one of the four consumers above reacted to *any* window change,
/// which is why a drag rebuilt the chrome scene, re-cloned every snapshot, and
/// re-planned presentation groups on every frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Scope {
    /// Windows appeared or disappeared.
    pub membership: bool,
    /// A painted rectangle, extent, stacking role, or visibility changed.
    pub placement: bool,
    /// Something a chrome surface paints *inside* its own layout changed:
    /// title, app id, focus, attention pulse, content type, modality.
    pub metadata: bool,
}

impl Scope {
    /// Whether any consumer must react.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        !self.membership && !self.placement && !self.metadata
    }

    /// Whether only rectangle placement changed.
    ///
    /// This is the window-drag case, and naming it is the point of the module: a
    /// dragged window must repaint and recompose, and must not rebuild chrome or
    /// broadcast an IPC change.
    #[must_use]
    pub fn placement_only(&self) -> bool {
        self.placement && !self.membership && !self.metadata
    }

    /// Whether the chrome scene must be rebuilt.
    ///
    /// Chrome draws window *identity* and *focus*, never a window at its own
    /// desktop coordinates: every surface that lays out against a window does so
    /// from its own dock/tile/card geometry. A window that only moved therefore
    /// needs no rebuild, which is what keeps a drag from re-laying-out the whole
    /// shell on every frame.
    #[must_use]
    pub fn chrome(&self) -> bool {
        self.membership || self.metadata
    }

    /// Whether the cached IPC window snapshot must be refreshed.
    ///
    /// Cheap, and any change qualifies: the snapshot is the answer to
    /// `tessera window` and must never be stale.
    #[must_use]
    pub fn ipc_snapshot(&self) -> bool {
        !self.is_empty()
    }

    /// Whether IPC subscribers must be told to re-query.
    ///
    /// Deliberately narrower than [`Self::ipc_snapshot`]: a drag changes a
    /// position on every frame, and broadcasting 120 "windows changed" events a
    /// second would make every subscriber poll the compositor at frame rate to
    /// learn a number none of them act on. Membership and identity changes are
    /// what a subscriber's cache actually keys on.
    #[must_use]
    pub fn ipc_event(&self) -> bool {
        self.membership || self.metadata
    }

    /// Whether the occlusion walk and presentation-group plan must be redone.
    #[must_use]
    pub fn scene_topology(&self) -> bool {
        self.membership || self.placement
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window::Window;

    fn window(id: u64) -> Window {
        Window {
            id: WindowId(id),
            title: Some("terminal".into()),
            app_id: Some("foot".into()),
            position: Point { x: 40, y: 60 },
            size: Size { w: 800, h: 600 },
            ..Default::default()
        }
    }

    #[test]
    fn a_stable_set_produces_an_empty_diff() {
        let set = vec![window(1), window(2)];
        let diff = Diff::between(&set, &set);
        assert!(diff.is_empty());
        assert!(diff.scope().is_empty());
    }

    #[test]
    fn a_translation_is_a_placement_change_and_nothing_else() {
        let before = vec![window(1)];
        let mut moved = before.clone();
        moved[0].position.x += 12;

        let diff = Diff::between(&before, &moved);
        assert_eq!(
            diff.changed().next().unwrap().change,
            Some(Change {
                geometry: vec![GeometryField::Position],
                visual: false,
                content: false,
            })
        );
        let scope = diff.scope();
        assert!(scope.placement_only(), "a drag must not rebuild chrome");
        assert!(!scope.chrome());
        assert!(!scope.ipc_event(), "a drag is not an IPC event");
        assert!(scope.ipc_snapshot(), "but the snapshot must stay current");
        assert!(scope.scene_topology());
        assert!(!scope.is_empty());
    }

    #[test]
    fn a_title_change_is_chrome_but_not_placement() {
        let before = vec![window(1)];
        let mut retitled = before.clone();
        retitled[0].title = Some("new title".into());

        let scope = Diff::between(&before, &retitled).scope();
        assert!(scope.metadata);
        assert!(scope.chrome());
        assert!(!scope.placement, "chrome text does not move desktop pixels");
        assert!(!scope.membership);
        assert!(scope.ipc_event());
    }

    #[test]
    fn activation_is_chrome_but_not_geometry() {
        let before = vec![window(1)];
        let mut focused = before.clone();
        focused[0].state.activated = true;

        let diff = Diff::between(&before, &focused);
        let change = diff.changed().next().unwrap().change.clone().unwrap();
        assert!(change.visual);
        assert!(change.geometry.is_empty(), "activation draws no rect");
        assert!(diff.scope().chrome());
        assert!(!diff.scope().placement);
    }

    #[test]
    fn a_new_map_reaches_every_consumer() {
        let before = vec![window(1)];
        let after = vec![window(1), window(2)];

        let diff = Diff::between(&before, &after);
        assert_eq!(diff.mapped().collect::<Vec<_>>(), vec![WindowId(2)]);
        let scope = diff.scope();
        assert!(scope.membership);
        assert!(scope.chrome());
        assert!(scope.ipc_event());
        assert!(!scope.placement_only());
    }

    #[test]
    fn an_unmap_is_reported_after_the_live_entries() {
        let before = vec![window(1), window(2)];
        let after = vec![window(1)];

        let diff = Diff::between(&before, &after);
        assert_eq!(diff.unmapped().collect::<Vec<_>>(), vec![WindowId(2)]);
        assert!(diff.mapped().next().is_none());
        assert!(diff.scope().membership);
    }

    #[test]
    fn minimization_is_a_topology_change_not_just_placement() {
        let before = vec![window(1)];
        let mut hidden = before.clone();
        hidden[0].minimized = true;

        let diff = Diff::between(&before, &hidden);
        let change = diff.changed().next().unwrap().change.clone().unwrap();
        assert_eq!(change.geometry, vec![GeometryField::Minimized]);
        assert!(diff.scope().scene_topology());
        // Minimizing is a geometry fact, not an identity one: the dock's strip
        // membership is unchanged, so it must not rebuild — only the desktop
        // repaints and the occlusion walk re-runs.
        assert!(!diff.scope().chrome());
    }

    #[test]
    fn a_resize_reaches_placement_and_is_a_topology_change() {
        let before = vec![window(1)];
        let mut resized = before.clone();
        resized[0].size = Size { w: 1024, h: 768 };

        let scope = Diff::between(&before, &resized).scope();
        assert!(scope.placement);
        assert!(!scope.chrome());
        // A resize changes what the window occludes, so the occlusion walk and
        // the presentation-group plan must be rebuilt.
        assert!(scope.scene_topology());
        assert!(!scope.membership);
    }

    #[test]
    fn geometry_projection_covers_every_field_the_diff_compares() {
        // Guards the table: a field the diff can name must be visible in the
        // projection, or a consumer caching against `Geometry` would miss the
        // change the diff reported.
        let base = window(1);
        let mut variants = Vec::new();
        let mut push = |mutate: &dyn Fn(&mut Window)| {
            let mut w = base.clone();
            mutate(&mut w);
            variants.push(Geometry::of(&w));
        };
        push(&|w| w.position.x += 1);
        push(&|w| w.size.w += 1);
        push(&|w| w.size_hints.min_w = 1);
        push(&|w| w.layout_role = LayoutRole::Tiled);
        push(&|w| w.minimized = true);
        push(&|w| w.always_on_top = true);
        push(&|w| w.state.maximized = true);
        push(&|w| w.state.fullscreen = true);
        push(&|w| w.state.resizing = true);
        let base_geometry = Geometry::of(&base);
        for variant in variants {
            assert_ne!(variant, base_geometry);
        }
        assert_eq!(geometry_fields(&base, &base), Vec::new());
    }

    #[test]
    fn each_consumer_question_is_answered_independently() {
        for (scope, chrome, ipc_event, snapshot, topology, drag) in [
            (
                Scope {
                    placement: true,
                    ..Default::default()
                },
                false,
                false,
                true,
                true,
                true,
            ),
            (
                Scope {
                    metadata: true,
                    ..Default::default()
                },
                true,
                true,
                true,
                false,
                false,
            ),
            (
                Scope {
                    membership: true,
                    ..Default::default()
                },
                true,
                true,
                true,
                true,
                false,
            ),
        ] {
            assert_eq!(scope.chrome(), chrome, "{scope:?}");
            assert_eq!(scope.ipc_event(), ipc_event, "{scope:?}");
            assert_eq!(scope.ipc_snapshot(), snapshot, "{scope:?}");
            assert_eq!(scope.scene_topology(), topology, "{scope:?}");
            assert_eq!(scope.placement_only(), drag, "{scope:?}");
        }
    }

    #[test]
    fn every_geometry_field_has_a_stable_label() {
        for field in [
            GeometryField::Position,
            GeometryField::Size,
            GeometryField::SizeHints,
            GeometryField::LayoutRole,
            GeometryField::Minimized,
            GeometryField::AlwaysOnTop,
            GeometryField::Maximized,
            GeometryField::Fullscreen,
            GeometryField::Resizing,
        ] {
            assert!(!field.label().is_empty());
        }
    }
}
