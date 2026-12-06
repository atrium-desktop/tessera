//! One derivation pass per frame over the window set.
//!
//! Observing the window set means walking the live surface table, cloning a
//! `Window` per toplevel, walking transient trees, and resolving Interaction
//! Domain ownership. The frame loop needs that answer from four different
//! consumers every frame:
//!
//! | consumer | needs |
//! |---|---|
//! | damage assessment | placement, ordered snapshot |
//! | chrome scene | identity + focus, and *whether it must rebuild* |
//! | IPC mirror | the snapshot and whether subscribers must re-query |
//! | presentation planning | membership and placement only |
//!
//! Deriving the set once per consumer paid for the walk four to eight times per
//! frame. Worse, the only change signal was one millisecond-keyed content hash,
//! so every consumer shared one answer: a window drag hashed as a change, and a
//! drag rebuilt the entire chrome tree and re-cloned every snapshot on every
//! frame.
//!
//! This module is the single derivation. It owns the *identity* of a window set
//! (what it contains, and the shape of what it contains), and derives the
//! change between two sets with [`tessera_desktop::window::Diff`]. The
//! composition root holds one [`Derived`] per set per frame and asks it for
//! those answers; nothing else compares window state.
//!
//! Everything here is a pure function of values: no clock, no interior
//! mutability, no protocol types. That is what makes the frame-loop behaviour
//! testable as a table rather than observable only on a running desktop.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use tessera_desktop::window::{Diff, Scope, Window};

/// The identity of one window set: what it contains, and the shape of what it
/// contains.
///
/// The two halves are deliberately separate. `membership` and `metadata` are
/// what a *cache* of the set can key on: a subscriber, a dock strip, or a chrome
/// scene that rebuilds from this snapshot is correct as long as these hold. A
/// position-only change leaves both untouched, so it cannot invalidate a cache
/// that does not display coordinates.
///
/// `placement` exists for the consumers that *do* care where windows are —
/// occlusion, damage, presentation groups — and it is the only half a drag
/// moves.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Signature {
    /// Ids present, in walk order.
    pub membership: u64,
    /// Per-window identity and focus: title, app id, read-only, activation,
    /// attention pulse, modality, content type.
    pub metadata: u64,
    /// Per-window rectangle and stacking facts.
    pub placement: u64,
}

impl Signature {
    /// Hash one observation of a window set.
    #[must_use]
    pub fn of(windows: &[Window]) -> Self {
        let mut membership = DefaultHasher::new();
        let mut metadata = DefaultHasher::new();
        let mut placement = DefaultHasher::new();
        for window in windows {
            window.id.hash(&mut membership);

            window.title.hash(&mut metadata);
            window.app_id.hash(&mut metadata);
            window.read_only.hash(&mut metadata);
            window.state.activated.hash(&mut metadata);
            window.attention_pulse.hash(&mut metadata);
            window.suspended_by_modal.hash(&mut metadata);
            window.content_type.hash(&mut metadata);
            window.parent_id.hash(&mut metadata);

            let geometry = tessera_desktop::window::Geometry::of(window);
            geometry.position.x.hash(&mut placement);
            geometry.position.y.hash(&mut placement);
            geometry.size.w.hash(&mut placement);
            geometry.size.h.hash(&mut placement);
            geometry.size_hints.min_w.hash(&mut placement);
            geometry.size_hints.min_h.hash(&mut placement);
            geometry.size_hints.max_w.hash(&mut placement);
            geometry.size_hints.max_h.hash(&mut placement);
            (geometry.layout_role as u8).hash(&mut placement);
            geometry.minimized.hash(&mut placement);
            geometry.always_on_top.hash(&mut placement);
            geometry.maximized.hash(&mut placement);
            geometry.fullscreen.hash(&mut placement);
            geometry.resizing.hash(&mut placement);
            // A settled transition publishes as `None`; only a live one is
            // placement, and its identity is `(from, started, duration)`.
            let transition = window.transition;
            transition.is_some().hash(&mut placement);
            if let Some(transition) = transition {
                transition.from.origin.x.hash(&mut placement);
                transition.from.origin.y.hash(&mut placement);
                transition.from.size.w.hash(&mut placement);
                transition.from.size.h.hash(&mut placement);
                transition.started_ms.hash(&mut placement);
                transition.duration_ms.hash(&mut placement);
            }
        }
        Self {
            membership: membership.finish(),
            metadata: metadata.finish(),
            placement: placement.finish(),
        }
    }

    /// Which facts differ between two observations.
    #[must_use]
    pub fn scope(&self, next: Self) -> Scope {
        let membership = self.membership != next.membership;
        let placement = self.placement != next.placement;
        let metadata = self.metadata != next.metadata;
        Scope {
            membership,
            placement,
            // A different membership means the *set* of titles changed, which a
            // chrome surface drawing a list must reflect; folding it in here
            // keeps `Scope::chrome` a single question.
            metadata: metadata || membership,
        }
    }
}

/// What one derivation pass learned about one window set.
#[derive(Debug, Clone, Default)]
pub struct Derived {
    /// The set itself, in the server's stable walk order.
    ///
    /// The order is the comparison order for the next frame's [`Diff`], so a
    /// consumer must never re-sort it in place: doing so would turn the next
    /// derivation into a full membership change.
    pub windows: Vec<Window>,
    /// Its identity.
    pub signature: Signature,
    /// What changed since the previous derivation of the same set.
    pub scope: Scope,
    /// Per-window changes, for consumers that need the rects.
    pub diff: Diff,
}

impl Derived {
    /// Derive the set from a fresh observation, diffing against `previous`.
    ///
    /// The diff is only built when the signature says something changed: a
    /// settled desktop re-observes every frame, and a per-window diff of an
    /// unchanged set is pure waste. `signature` is always recomputed, because it
    /// is the comparison itself.
    #[must_use]
    pub fn observe(windows: Vec<Window>, previous: Option<&Derived>) -> Self {
        let signature = Signature::of(&windows);
        let scope = previous
            .map(|previous| previous.signature.scope(signature))
            // The first observation of a process is not a change: nothing has
            // rendered yet, so there is nothing to invalidate and no snapshots
            // to publish. Reporting it as one would make every consumer open
            // with a spurious rebuild.
            .unwrap_or_default();
        let diff = match previous {
            Some(previous) if !scope.is_empty() => Diff::between(&previous.windows, &windows),
            _ => Diff::default(),
        };
        Self {
            windows,
            signature,
            scope,
            diff,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessera_primitives::{Point, Size, WindowId};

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
    fn a_drag_changes_only_placement() {
        let first = Derived::observe(vec![window(1)], None);
        let mut moved = vec![window(1)];
        moved[0].position.x += 7;

        let second = Derived::observe(moved, Some(&first));
        assert!(second.scope.placement_only());
        assert_eq!(first.signature.membership, second.signature.membership);
        assert_eq!(first.signature.metadata, second.signature.metadata);
        assert_ne!(first.signature.placement, second.signature.placement);
    }

    #[test]
    fn the_first_observation_is_not_a_change() {
        let derived = Derived::observe(vec![window(1)], None);
        assert!(derived.scope.is_empty());
        assert!(derived.diff.is_empty());
    }

    #[test]
    fn a_retitle_is_metadata_and_leaves_placement_alone() {
        let first = Derived::observe(vec![window(1)], None);
        let mut retitled = vec![window(1)];
        retitled[0].title = Some("vim".into());

        let second = Derived::observe(retitled, Some(&first));
        assert!(second.scope.metadata);
        assert!(!second.scope.placement);
        assert!(!second.scope.membership);
        assert!(second.scope.chrome());
        assert!(!second.scope.placement_only());
    }

    #[test]
    fn adding_a_window_is_membership() {
        let first = Derived::observe(vec![window(1)], None);
        let second = Derived::observe(vec![window(1), window(2)], Some(&first));
        assert!(second.scope.membership);
        assert_eq!(second.diff.mapped().collect::<Vec<_>>(), vec![WindowId(2)]);
    }

    #[test]
    fn a_closed_window_is_membership_and_reaches_every_consumer() {
        let first = Derived::observe(vec![window(1), window(2)], None);
        let second = Derived::observe(vec![window(1)], Some(&first));
        assert!(second.scope.membership);
        assert!(second.scope.chrome());
        assert!(second.scope.ipc_event());
        assert_eq!(
            second.diff.unmapped().collect::<Vec<_>>(),
            vec![WindowId(2)]
        );
    }

    #[test]
    fn an_unchanged_set_has_an_idle_scope() {
        let first = Derived::observe(vec![window(1), window(2)], None);
        let second = Derived::observe(first.windows.clone(), Some(&first));
        assert!(second.scope.is_empty());
        assert_eq!(second.signature, first.signature);
    }

    #[test]
    fn a_live_transition_is_placement() {
        let first = Derived::observe(vec![window(1)], None);
        let mut animated = vec![window(1)];
        animated[0].transition = Some(tessera_desktop::transition::WindowTransition {
            from: tessera_primitives::Rect {
                origin: Point { x: 0, y: 0 },
                size: Size { w: 400, h: 300 },
            },
            started_ms: 12,
            duration_ms: 180,
            easing: Default::default(),
            effect: None,
        });
        let second = Derived::observe(animated, Some(&first));
        assert!(second.scope.placement);
        assert!(!second.scope.metadata);
    }
}
