use super::*;

pub(super) fn valid_policy_size(
    size: tessera_primitives::Size,
) -> Option<tessera_primitives::Size> {
    (size.w >= 100 && size.h >= 100).then_some(size)
}

/// Size to advertise in the first toplevel configure.
///
/// At the initial no-buffer commit, xdg-shell metadata (including
/// `set_parent`) is complete. This is the first safe point to restore a
/// main-window size: doing it from `set_app_id` races the transient
/// relationship, while doing it after the first buffer maps visibly resizes
/// the window.
pub(crate) unsafe fn initial_toplevel_size(
    rec: *mut SurfaceRec,
) -> Option<tessera_primitives::Size> {
    unsafe {
        if rec.is_null() || (*rec).state.is_null() {
            return None;
        }
        if (*rec).window.state.maximized || (*rec).window.state.fullscreen {
            return valid_policy_size((*rec).window.size);
        }
        let state = &*(*rec).state;
        let rule = state
            .window_rules
            .iter()
            .find(|rule| {
                rule.matches(
                    (*rec).window.app_id.as_deref(),
                    (*rec).window.title.as_deref(),
                )
            })
            .cloned();
        if let Some(size) = rule.as_ref().and_then(|rule| rule.size) {
            return valid_policy_size(size);
        }
        // Application-level remembered state belongs to primary windows,
        // never to an xdg_toplevel transient. Dialogs commonly share the
        // exact app_id of their parent.
        if (*rec).window.parent.is_some()
            || !state.remember_window_positions
            || !rule.as_ref().and_then(|rule| rule.remember).unwrap_or(true)
        {
            return None;
        }
        (*rec)
            .window
            .app_id
            .as_deref()
            .and_then(|app_id| state.window_state_store.get(app_id))
            .and_then(|saved| saved.size)
            .and_then(valid_policy_size)
    }
}

/// Center a transient in its parent and keep it inside the output whenever
/// the transient fits. Both rectangles use compositor-logical coordinates.
pub(crate) fn centered_transient_position(
    parent: tessera_primitives::Rect,
    child: tessera_primitives::Size,
    output: tessera_primitives::Rect,
) -> tessera_primitives::Point {
    let centered = tessera_primitives::Point {
        x: parent.origin.x + (parent.size.w - child.w) / 2,
        y: parent.origin.y + (parent.size.h - child.h) / 2,
    };
    let max_x = output
        .origin
        .x
        .saturating_add(output.size.w)
        .saturating_sub(child.w)
        .max(output.origin.x);
    let max_y = output
        .origin
        .y
        .saturating_add(output.size.h)
        .saturating_sub(child.h)
        .max(output.origin.y);
    tessera_primitives::Point {
        x: centered.x.clamp(output.origin.x, max_x),
        y: centered.y.clamp(output.origin.y, max_y),
    }
}

/// Diagonal nudge step, in logical pixels, for resolving origin collisions
/// between newly mapped windows (ADR-0131). Matches the legacy fallback
/// cascade's step so staggered windows keep the familiar rhythm.
pub(crate) const PLACEMENT_NUDGE_STEP: i32 = 32;

/// Maximum nudge attempts before the collision is accepted as-is. Bounds the
/// scan to a single output diagonal strip; a densely packed screen accepts
/// the last candidate rather than failing the map.
pub(crate) const PLACEMENT_NUDGE_MAX_STEPS: i32 = 8;

/// Resolve a newly mapped root toplevel's origin when it exactly collides
/// with a live window's origin (ADR-0131). Walks the diagonal from `base` in
/// `PLACEMENT_NUDGE_STEP` increments and returns the first origin that no
/// live mapped root toplevel occupies, clamped into `output`. `None` means
/// the origin does not collide or every candidate collides; either way the
/// window keeps `base`.
///
/// Pure and testable: `occupied` is the set of origins the caller considers
/// taken, in compositor-logical coordinates. Note this is an origin test, not
/// a rect-intersection test — remembered placement is per-application, so the
/// realistic collision is an exact stack of same-app or same-rule windows,
/// and a full overlap solver was rejected (see ADR-0116's rejection of
/// relaxation layouts).
pub(crate) fn nudged_origin_if_colliding(
    base: tessera_primitives::Point,
    occupied: &[tessera_primitives::Point],
    output: tessera_primitives::Rect,
) -> Option<tessera_primitives::Point> {
    if !occupied.contains(&base) {
        return None;
    }
    // Clamp bounds keep the title bar reachable: the same 100 px inset the
    // remembered-position path uses.
    let max_x = output
        .origin
        .x
        .saturating_add(output.size.w)
        .saturating_sub(100)
        .max(output.origin.x);
    let max_y = output
        .origin
        .y
        .saturating_add(output.size.h)
        .saturating_sub(100)
        .max(output.origin.y);
    let mut candidate = base;
    for _ in 0..PLACEMENT_NUDGE_MAX_STEPS {
        candidate = tessera_primitives::Point {
            x: candidate.x.saturating_add(PLACEMENT_NUDGE_STEP).min(max_x),
            y: candidate.y.saturating_add(PLACEMENT_NUDGE_STEP).min(max_y),
        };
        if !occupied.contains(&candidate) {
            return Some(candidate);
        }
    }
    None
}

/// Fold a floating rect's origin back to its pre-nudge base (ADR-0131).
/// Called by `persistable_floating_rect` before `persist_app_geometry`: while the
/// rect still rests exactly on the nudged origin — whether read from the
/// live position or from a `saved_floating_rect` captured there — the
/// compositor-invented offset is removed so it is never written to the
/// remembered-geometry store or `last_app_geometries`. Any other origin
/// (the user moved the window, or it was never nudged) passes through
/// unchanged.
pub(crate) fn fold_nudged_origin(
    rec: &SurfaceRec,
    mut rect: tessera_primitives::Rect,
) -> tessera_primitives::Rect {
    if let Some(nudge) = rec.placement_nudge
        && rect.origin == nudge.nudged
    {
        rect.origin = nudge.base;
    }
    rect
}

/// Resolve the authoritative floating rectangle eligible for persistence
/// (`window_state_store` / `last_app_geometries`).
///
/// Enforces the invariant that maximized, fullscreen, and minimized dock-flight
/// geometries are never persisted as a window's floating size:
/// - While maximized or fullscreen, only an explicit non-zero
///   `saved_floating_rect` is persistable; if none was captured (e.g. pre-map
///   maximize with no prior history), returns `None` rather than leaking the
///   work-area or output dimensions.
/// - While minimized (and floating), persists `saved_minimize_rect` rather than
///   the temporary dock-icon flight target.
/// - Otherwise persists the live floating `(position, window.size)`.
pub(crate) fn persistable_floating_rect(rec: &SurfaceRec) -> Option<tessera_primitives::Rect> {
    let raw = if rec.window.state.maximized || rec.window.state.fullscreen {
        rec.saved_floating_rect
    } else if rec.window.minimized {
        rec.saved_minimize_rect
    } else {
        Some(tessera_primitives::Rect {
            origin: rec.position,
            size: rec.window.size,
        })
    }?;
    if raw.size.w <= 0 || raw.size.h <= 0 {
        return None;
    }
    Some(fold_nudged_origin(rec, raw))
}

/// Look up a remembered floating rectangle for a primary toplevel from the
/// persistent store or session geometry cache, respecting `remember_window_positions`
/// and window-rule opt-outs. Used to seed `saved_floating_rect` when a client
/// requests maximize/fullscreen before its first buffer commit (`0x0` live size).
pub(crate) unsafe fn remembered_floating_rect(
    rec: *mut SurfaceRec,
) -> Option<tessera_primitives::Rect> {
    unsafe {
        if rec.is_null() || (*rec).state.is_null() || (*rec).window.parent.is_some() {
            return None;
        }
        let state = &*(*rec).state;
        if !state.remember_window_positions {
            return None;
        }
        let app_id = (*rec).window.app_id.as_deref()?;
        if app_id.is_empty() {
            return None;
        }
        let rule = state
            .window_rules
            .iter()
            .find(|r| r.matches(Some(app_id), (*rec).window.title.as_deref()));
        if !rule.and_then(|r| r.remember).unwrap_or(true) {
            return None;
        }
        if let Some(saved) = state.window_state_store.get(app_id)
            && let Some(size) = saved.size.and_then(valid_policy_size)
        {
            let origin = saved
                .position
                .or_else(|| state.last_app_geometries.get(app_id).map(|r| r.origin))
                .unwrap_or((*rec).position);
            return Some(tessera_primitives::Rect { origin, size });
        }
        state
            .last_app_geometries
            .get(app_id)
            .copied()
            .filter(|rect| valid_policy_size(rect.size).is_some())
    }
}

/// Consume a placement nudge once the window is explicitly repositioned by
/// the user or an agent (ADR-0131): interactive move, interactive resize,
/// `set-geometry`. From that moment the operator owns the position, so the
/// persistence fold-back no longer applies. A reposition to exactly the
/// nudged origin is a no-op and keeps the fold-back armed; policy-driven
/// moves (tiling, maximize/fullscreen, minimize) do not call this at all.
pub(crate) fn consume_placement_nudge(rec: &mut SurfaceRec, new_origin: tessera_primitives::Point) {
    if let Some(nudge) = rec.placement_nudge
        && new_origin != nudge.nudged
    {
        rec.placement_nudge = None;
    }
}

/// The live, mapped parent toplevel record behind a transient's protocol
/// parent pointer. Verify that the protocol-object pointer still names a live
/// surface before dereferencing it; a parent may be destroyed first.
pub(super) unsafe fn live_transient_parent(rec: *mut SurfaceRec) -> Option<*mut SurfaceRec> {
    unsafe {
        let parent = (*rec).window.parent? as *mut SurfaceRec;
        if parent.is_null() || (*rec).state.is_null() {
            return None;
        }
        let live = (*(*rec).state)
            .live_surfaces()
            .any(|candidate| candidate == parent);
        if !live || !(*parent).mapped || (*parent).xdg_toplevel.is_null() {
            return None;
        }
        Some(parent)
    }
}

pub(super) unsafe fn transient_parent_rect(
    rec: *mut SurfaceRec,
) -> Option<tessera_primitives::Rect> {
    unsafe {
        let parent = live_transient_parent(rec)?;
        Some(tessera_primitives::Rect {
            origin: (*parent).position,
            size: (*parent).window.size,
        })
    }
}

/// A cross-client or in-client dialog: a toplevel with a live mapped parent
/// (an `xdg_toplevel.set_parent` child, or a portal prompter that imported the
/// app's surface through `zxdg_importer_v2`). Dialogs are answers to
/// something the focused window asked for, so they are always user-solicited
/// from the seat's point of view.
///
/// Re-resolves the live parent here rather than trusting the caller: the
/// `transient_parent_id` captured before the `st` borrow can go stale if an
/// earlier branch of this dispatch reaped the parent.
pub(crate) unsafe fn toplevel_has_live_parent(rec: *mut SurfaceRec) -> bool {
    unsafe { live_transient_parent(rec).is_some() }
}

/// Whether this mapped toplevel currently belongs to another client's tree:
/// its live parent link was established through an xdg-foreign import. In
/// practice this is the portal prompter wired over `zxdg_importer_v2`
/// (ADR-0099). Such a surface is part of the requesting app's activation
/// unit (ADR-0148), not an independent switchable window: the switcher
/// reaches it through the app's card and the modal-landing rule. In-app
/// dialogs parented through `xdg_toplevel.set_parent` have no foreign owner
/// and stay switchable. A dead parent link dissolves the relationship —
/// the production lifecycle clears both the link and its owner, and the
/// liveness check here keeps the predicate honest against racing states.
pub(crate) unsafe fn is_cross_client_dialog(rec: *mut SurfaceRec) -> bool {
    unsafe {
        !rec.is_null()
            && !(*rec).foreign_parent_owner.is_null()
            && live_transient_parent(rec).is_some()
    }
}

/// Checks if `child` is a transient descendant of `parent` in the surface tree.
pub(crate) unsafe fn is_transient_descendant_of(
    child: *mut SurfaceRec,
    parent: *mut SurfaceRec,
    state: &State,
) -> bool {
    unsafe {
        if child.is_null() || parent.is_null() || child == parent {
            return false;
        }
        let mut current = child;
        let mut depth = 0;
        while depth < 32 {
            let current_parent_ptr = (*current).window.parent;
            let Some(p_raw) = current_parent_ptr else {
                return false;
            };
            let p = p_raw as *mut SurfaceRec;
            if p.is_null() || !state.live_surfaces_pub().any(|c| c == p) {
                return false;
            }
            if p == parent {
                return true;
            }
            current = p;
            depth += 1;
        }
        false
    }
}

/// Returns the topmost mapped, non-minimized descendant in the transient tree of `rec`, if any.
/// If `rec` has no mapped modal children, returns `None`.
pub(crate) unsafe fn topmost_modal_descendant(
    rec: *mut SurfaceRec,
    state: &State,
) -> Option<*mut SurfaceRec> {
    unsafe {
        if rec.is_null() {
            return None;
        }
        let mut live_descendants = Vec::new();
        for candidate in state.live_surfaces_pub() {
            if candidate == rec {
                continue;
            }
            let surface = &*candidate;
            if !surface.mapped || surface.xdg_toplevel.is_null() || surface.window.minimized {
                continue;
            }
            if is_transient_descendant_of(candidate, rec, state) {
                live_descendants.push(candidate);
            }
        }
        if live_descendants.is_empty() {
            return None;
        }
        live_descendants.into_iter().max_by_key(|&s| (*s).index)
    }
}

/// The window user activation lands on when `rec` is asked for focus
/// (ADR-0148). A suspended tree — the root has a live modal descendant —
/// activates its modal leaf, so the user is never delivered to a window they
/// cannot operate and a portal prompter can never be left buried behind its
/// parent after a switch away and back. A tree without a live modal leaf
/// activates `rec` itself.
///
/// This is the single landing rule behind pointer press, touch press, and
/// `focus_surface_by_id` (switcher commit, dock, overview, shell window
/// list). Agent seats bypass it on purpose: `forward_agent_input_to`
/// addresses exactly the granted window (ADR-0103) and must not be silently
/// retargeted to another client's prompter.
pub(crate) unsafe fn activation_modal_target(
    rec: *mut SurfaceRec,
    state: &State,
) -> *mut SurfaceRec {
    unsafe { topmost_modal_descendant(rec, state).unwrap_or(rec) }
}

/// Move a toplevel to `new_origin`, carrying its whole popup subtree with
/// the same delta so menus, tooltips, and combo boxes stay anchored to the
/// window they belong to. Subsurfaces need no handling here: their draw
/// origin is already derived from the parent's position at render time.
///
/// This is the xdg-shell contract for a compositor that does not implement
/// `xdg_positioner.set_reactive` (v3): without reconstraint, the popup must
/// at minimum keep its position *relative to the parent* — leaving it at a
/// stale absolute origin is how menus end up floating over other windows.
///
/// Only `position` (the compositor-side origin) moves; no configure is sent,
/// because popup coordinates in `xdg_popup.configure` are parent-relative
/// and have not changed.
pub(crate) unsafe fn reposition_toplevel_with_popups(
    rec: *mut SurfaceRec,
    new_origin: tessera_primitives::Point,
) {
    unsafe {
        if rec.is_null() {
            return;
        }
        let old = (*rec).position;
        if old == new_origin {
            return;
        }
        let delta = tessera_primitives::Point {
            x: new_origin.x.saturating_sub(old.x),
            y: new_origin.y.saturating_sub(old.y),
        };
        (*rec).position = new_origin;
        (*rec).window.position = new_origin;
        shift_popup_subtree(rec, delta, 0);
        shift_transient_subtree(rec, delta, 0);
    }
}

/// Recursively shift every live transient child anchored to `rec`, keeping
/// dialogs and prompters centered / relative to their parent window.
pub(super) unsafe fn shift_transient_subtree(
    rec: *mut SurfaceRec,
    delta: tessera_primitives::Point,
    depth: u32,
) {
    unsafe {
        if rec.is_null() || depth >= 32 || (*rec).state.is_null() {
            return;
        }
        let child_ptrs: Vec<*mut SurfaceRec> = (*(*rec).state)
            .live_surfaces_pub()
            .filter(|p| {
                let p = *p;
                !p.is_null()
                    && !(*p).xdg_toplevel.is_null()
                    && (*p).window.parent == Some(rec as usize)
                    && (*p).mapped
            })
            .collect();
        for ptr in child_ptrs {
            let new_child_origin = tessera_primitives::Point {
                x: (*ptr).position.x.saturating_add(delta.x),
                y: (*ptr).position.y.saturating_add(delta.y),
            };
            (*ptr).position = new_child_origin;
            (*ptr).window.position = new_child_origin;
            shift_popup_subtree(ptr, delta, 0);
            shift_transient_subtree(ptr, delta, depth + 1);
        }
    }
}

/// Recursively shift every live popup anchored (directly or through another
/// popup) to `rec`, preserving the parent-relative placement the positioner
/// computed at `get_popup` time. The depth cap breaks reference cycles
/// defensively; the destroy path detaches popups, so live chains are short.
pub(super) unsafe fn shift_popup_subtree(
    rec: *mut SurfaceRec,
    delta: tessera_primitives::Point,
    depth: u32,
) {
    unsafe {
        if rec.is_null() || depth >= 32 || (*rec).state.is_null() {
            return;
        }
        for ptr in (*(*rec).state).live_surfaces_pub().filter(|p| {
            let p = *p;
            !p.is_null() && !(*p).popup_parent.is_null() && (*p).popup_parent == rec && (*p).mapped
        }) {
            (*ptr).position = tessera_primitives::Point {
                x: (*ptr).position.x.saturating_add(delta.x),
                y: (*ptr).position.y.saturating_add(delta.y),
            };
            shift_popup_subtree(ptr, delta, depth + 1);
        }
    }
}

/// Inputs to [`should_focus_mapped_toplevel`], one per policy question.
/// Grouped as a struct so the call site reads as a policy record and the
/// predicate signature stays clippy-clean as the policy grows.
#[derive(Debug, Clone, Copy)]
pub(crate) struct MappedToplevelFocusInputs {
    /// The toplevel is on a currently visible workspace.
    pub(crate) visible: bool,
    /// The human seat controls the window (not read-only / observed).
    pub(crate) human_controls: bool,
    /// The toplevel is minimized.
    pub(crate) minimized: bool,
    /// A pending launch placement matched this map (explicit user launch).
    pub(crate) is_user_launch: bool,
    /// The mapping client already owns keyboard focus (in-app child window).
    pub(crate) is_focused_client: bool,
    /// A live mapped parent exists (dialog, incl. cross-client portal
    /// prompters via `zxdg_importer_v2`).
    pub(crate) is_dialog: bool,
    /// No other live root toplevel shares this app_id: the app was not
    /// running, so this map is the user launching it.
    pub(crate) is_first_app_window: bool,
    /// The target workspace has no other mapped toplevel.
    pub(crate) is_empty_workspace: bool,
    /// An xdg-activation token already targets this surface.
    pub(crate) has_pending_activation: bool,
}

/// Determine whether a newly mapped toplevel should receive initial focus and raise
/// (`DirectFocus`) versus being placed passively in the background (`PassivePlacement`).
///
/// Focus Stealing Prevention (FSP): A newly mapped window only takes initial focus if
/// it was explicitly launched by the user (pending launch placement), belongs to the
/// currently focused client (in-app child window / dialog), is a dialog of a live
/// parent (including cross-client portal prompters), is the first window of an
/// application not yet running this session (a launch the user just performed by any
/// means — dock, launcher, terminal, D-Bus activation), is mapping to a previously
/// empty workspace, or holds an explicit activation token. Unsolicited background
/// windows are placed passively without stealing focus.
pub(crate) fn should_focus_mapped_toplevel(input: MappedToplevelFocusInputs) -> bool {
    let MappedToplevelFocusInputs {
        visible,
        human_controls,
        minimized,
        is_user_launch,
        is_focused_client,
        is_dialog,
        is_first_app_window,
        is_empty_workspace,
        has_pending_activation,
    } = input;
    visible
        && human_controls
        && !minimized
        && (is_user_launch
            || is_focused_client
            || is_dialog
            || is_first_app_window
            || is_empty_workspace
            || has_pending_activation)
}

/// Whether this map is the first live toplevel of its application in the
/// session. An app that is not running cannot have just decided to spawn a
/// window on its own: a first map is, by construction, the consequence of the
/// user launching that app (dock, launcher, terminal, D-Bus activation, or a
/// portal spawn whose launch placement did not match). Focusing it is what
/// every mainstream compositor does and what the user expects from "open an
/// app"; FSP demotion stays reserved for *additional* windows of an app that
/// is already running and is not the focused client.
pub(crate) unsafe fn is_first_toplevel_of_app(rec: *mut SurfaceRec) -> bool {
    unsafe {
        let app_id = (*rec).window.app_id.as_deref();
        match app_id {
            Some(app_id) if !app_id.is_empty() => {
                let state = (*rec).state;
                if state.is_null() {
                    return false;
                }
                !(*state).live_surfaces().any(|p| {
                    p != rec
                        && (*p).mapped
                        && !(*p).xdg_toplevel.is_null()
                        && (*p).window.parent.is_none()
                        && (*p).window.app_id.as_deref() == Some(app_id)
                })
            }
            // No app_id (X11-ish or bespoke clients): keep the conservative
            // FSP read. Such clients are rarely user launches through the
            // launcher, and a wrong demotion here is recoverable by clicking.
            _ => false,
        }
    }
}

/// Move a newly mapped background toplevel and its surface tree to the bottom
/// of the stacking order (index 0 of normal windows, before any existing windows).
/// Retained for callers that explicitly want a bottom-of-stack placement; the
/// first-map FSP path no longer uses it (ADR-0133).
#[cfg(test)]
pub(crate) unsafe fn lower_toplevel_surfaces(state: &mut State, resource: *mut ffi::wl_resource) {
    let Some(pos) = state.surfaces.iter().position(|p| {
        !p.is_null() && unsafe { (**p).resource == resource && !(**p).xdg_toplevel.is_null() }
    }) else {
        return;
    };
    let root = state.surfaces[pos];
    let mut lowered = Vec::new();
    let mut rest = Vec::with_capacity(state.surfaces.len());
    for ptr in state.surfaces.drain(..) {
        if !ptr.is_null() && unsafe { surface_root_toplevel(ptr) == root } {
            lowered.push(ptr);
        } else {
            rest.push(ptr);
        }
    }
    lowered.append(&mut rest);
    state.surfaces = lowered;
    for (index, ptr) in state.surfaces.iter().copied().enumerate() {
        if !ptr.is_null() {
            unsafe { (*ptr).index = index };
        }
    }
}

/// Return focus to the closest live, mapped transient parent after an
/// `xdg_toplevel` disappears. Walking past an already-unmapped intermediate
/// dialog handles nested dialog teardown in one dispatch batch.
pub(crate) unsafe fn transient_parent_keyboard_focus(
    surface: *mut SurfaceRec,
) -> *mut ffi::wl_resource {
    unsafe {
        if surface.is_null() || (*surface).state.is_null() {
            return std::ptr::null_mut();
        }
        let state = &*(*surface).state;
        let mut parent = (*surface)
            .window
            .parent
            .map_or(std::ptr::null_mut(), |parent| parent as *mut SurfaceRec);
        for _ in 0..32 {
            if parent.is_null() || !state.live_surfaces().any(|candidate| candidate == parent) {
                return std::ptr::null_mut();
            }
            if (*parent).mapped && !(*parent).xdg_toplevel.is_null() {
                return (*parent).resource;
            }
            parent = (*parent)
                .window
                .parent
                .map_or(std::ptr::null_mut(), |parent| parent as *mut SurfaceRec);
        }
        std::ptr::null_mut()
    }
}

/// Focus target when a focused window (or its popup) disappears without a
/// transient parent to return to: the topmost mapped, visible, non-minimized
/// toplevel the seat controls. The stacking Vec doubles as the focus MRU
/// because every focus change raises the focused window's tree, so scanning
/// from the tail finds the window that held focus before. This keeps typing
/// continuity instead of leaving the seat unfocused.
pub(crate) unsafe fn keyboard_focus_fallback(
    state: &State,
    seat: SeatId,
    exclude: *mut ffi::wl_resource,
) -> *mut ffi::wl_resource {
    let visible = state.workspaces.visible_toplevels();
    for ptr in state.surfaces.iter().rev() {
        if ptr.is_null() {
            continue;
        }
        let rec = *ptr;
        unsafe {
            if (*rec).resource == exclude
                || !(*rec).mapped
                || (*rec).xdg_toplevel.is_null()
                || (*rec).window.minimized
            {
                continue;
            }
            let id = (*rec).window.id;
            if !visible.contains(&id) || !state.authority.seat_controls_window(seat, id) {
                continue;
            }
            return (*rec).resource;
        }
    }
    std::ptr::null_mut()
}

/// SurfaceRec backing a wl_surface resource, resolved by walking the live
/// surface list instead of `wl_resource_get_user_data`, so state-level unit
/// tests can use synthetic resource pointers. Null for stale resources.
pub(crate) unsafe fn surface_rec_for_resource(
    state: &State,
    resource: *mut ffi::wl_resource,
) -> *mut SurfaceRec {
    if resource.is_null() {
        return std::ptr::null_mut();
    }
    state
        .live_surfaces()
        .find(|p| unsafe { (**p).resource == resource })
        .unwrap_or(std::ptr::null_mut())
}

/// Whether a deferred focus restoration still applies when `dispatch` drains
/// it. Restoration must not steal focus once the seat has moved to a
/// different mapped toplevel — a dialog mapped in the same dispatch batch, or
/// the user explicitly switching windows while the popup was open. Focus on
/// the dismissed surface itself, no focus, or focus anywhere inside the
/// target's own surface tree (a parent popup in a nested menu) all still
/// apply.
pub(crate) unsafe fn deferred_focus_restoration_applies(
    state: &State,
    current: *mut ffi::wl_resource,
    restoring_from: *mut ffi::wl_resource,
    target: *mut ffi::wl_resource,
) -> bool {
    if restoring_from.is_null() || current.is_null() || current == restoring_from {
        return true;
    }
    unsafe {
        let current_root = surface_root_toplevel(surface_rec_for_resource(state, current));
        if current_root.is_null()
            || !(*current_root).mapped
            || (*current_root).xdg_toplevel.is_null()
        {
            return true;
        }
        let target_root = surface_root_toplevel(surface_rec_for_resource(state, target));
        current_root == target_root
    }
}

/// Defer the focus transition required when a toplevel unmaps or loses its
/// role. Only seats whose focus rests on that surface's tree (or that already
/// have a pending transition onto it) are affected. A transient returns to
/// its nearest mapped parent; otherwise focus falls back to the most recently
/// raised window the seat controls, so closing a window never strands the
/// seat without focus while another candidate remains.
pub(crate) unsafe fn defer_keyboard_focus_after_toplevel_unmap(surface: *mut SurfaceRec) {
    unsafe {
        if surface.is_null() || (*surface).state.is_null() {
            return;
        }
        let state = &mut *(*surface).state;
        let resource = (*surface).resource;
        let transient_parent = transient_parent_keyboard_focus(surface);
        if state
            .pending_activation
            .is_some_and(|(_, pending)| pending == resource)
        {
            state.pending_activation = None;
        }
        let affected_seats = state
            .seats
            .iter()
            .filter_map(|(seat, runtime)| {
                let focused_root =
                    surface_root_toplevel(surface_rec_for_resource(state, runtime.keyboard_focus));
                (!focused_root.is_null() && focused_root == surface
                    || state
                        .pending_keyboard_focus
                        .get(seat)
                        .is_some_and(|pending| pending.target == resource))
                .then_some(*seat)
            })
            .collect::<Vec<_>>();
        for seat in affected_seats {
            let target = if transient_parent.is_null() {
                keyboard_focus_fallback(state, seat, resource)
            } else {
                transient_parent
            };
            state.pending_keyboard_focus.insert(
                seat,
                DeferredKeyboardFocus {
                    target,
                    restoring_from: resource,
                },
            );
        }
    }
}

/// Latch the just-committed size as the live window size for a mapped
/// toplevel. While a maximize/fullscreen restore is pending
/// (`restore_pending_size`), a commit that still carries a different size is
/// the client's pre-resize buffer — clients acknowledge the restore configure
/// long before they actually resize — and must not be latched: doing so would
/// restore the maximized size into `window.size`, and the next focus or
/// decoration `reconfigure_with_state` would replay it back to the client,
/// so the window never returns to its floating size.
pub(crate) unsafe fn apply_committed_window_size(rec: *mut SurfaceRec) {
    unsafe {
        // A minimized toplevel parks its live geometry at the dock flight target;
        // late client commits must not clobber that animation geometry.
        if (*rec).window.minimized {
            return;
        }
        let committed = (*rec)
            .window_geometry
            .map(|geometry| geometry.size)
            .unwrap_or_else(|| surface_logical_size(&*rec));
        let is_stale_restore_commit = match ((*rec).restore_pending_size, (*rec).restore_stale_size)
        {
            (Some(target), _) if committed == target => false,
            (Some(_), Some(stale)) => committed == stale,
            (Some(target), None) => committed != target,
            (None, _) => false,
        };
        if !is_stale_restore_commit {
            (*rec).window.size = committed;
            (*rec).restore_pending_size = None;
            (*rec).restore_stale_size = None;
        }
    }
}
