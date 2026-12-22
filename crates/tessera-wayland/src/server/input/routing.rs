use super::pointer::PointerHit;
use crate::server::Derived;
use crate::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum InputSurfaceScope {
    HumanWorkspace,
    PhysicalDesktop,
    InteractionDomain,
}

impl Server {
    /// Validate the full batch against physical seat focus, stacking and
    /// output bounds before dispatch. Shell chrome is checked by the runtime.
    pub fn prepare_desktop_input(
        &self,
        window: tessera_primitives::WindowId,
        actions: &[tessera_primitives::input::SyntheticInputAction],
    ) -> Option<Vec<tessera_primitives::input::InputEvent>> {
        use tessera_primitives::input::InputEvent;
        if !self.desktop_input_ready() || self.workspace_slide_pending() {
            return None;
        }
        let events = self.prepare_synthetic_input_for_seat(
            HUMAN_SEAT,
            window,
            actions,
            InputSurfaceScope::PhysicalDesktop,
        )?;
        let focused = self.focused_toplevel_id() == Some(window);
        let allowed = events.iter().all(|e| match *e {
            InputEvent::Key { .. } => focused,
            InputEvent::PointerMotion { x, y, .. } => {
                self.output_infos().iter().any(|o| {
                    !o.kind.is_virtual()
                        && o.geometry
                            .logical_rect()
                            .contains(tessera_primitives::Point {
                                x: x as i32,
                                y: y as i32,
                            })
                }) && self.desktop_point_targets(window, x, y)
            }
            _ => true,
        });
        allowed.then_some(events)
    }

    /// Reject global-coordinate input covered by a different surface tree or a grab.
    fn desktop_point_targets(&self, window: tessera_primitives::WindowId, x: f32, y: f32) -> bool {
        let PointerHit::Surface(hit) = self.pointer_target_at(x, y) else {
            return false;
        };
        if extensions::desktop_pointer_constrained(&self.state, hit) {
            return false;
        }
        // SAFETY: pointer_target_at only returns a live surface on this dispatch thread.
        unsafe {
            let surface = ffi::wl_resource_get_user_data(hit) as *mut SurfaceRec;
            let target = self.find_surface_by_window_id(window);
            !target.is_null()
                && !surface.is_null()
                && surface_root_toplevel(surface) == target
                && topmost_grabbed_popup(&self.state, HUMAN_SEAT)
                    .is_none_or(|popup| surface_root_toplevel(popup) == target)
        }
    }

    fn desktop_input_ready(&self) -> bool {
        !self.state.session_lock_phase.is_active()
            && self.state.active_seat == HUMAN_SEAT
            && !extensions::shell_panel_holds_keyboard(&self.state)
            && !self.show_desktop_in_effect()
            && !self.state.compositor_pointer_grab
            && self.state.client_pressed_buttons.is_empty()
            && self.state.suppressed_shortcut_keys.is_empty()
            && !self.state.implicit_grab_active
            && self.state.drag.is_none()
            && self.state.interactive.is_none()
            && self.state.client_pressed_keys.is_empty()
            && self.depressed_modifiers().0 == 0
    }

    /// Surface generations distinguish replacement, repaint and popup changes
    /// without retaining pointers beyond the dispatch pass.
    pub fn desktop_surface_revisions(
        &self,
    ) -> std::collections::BTreeMap<tessera_primitives::WindowId, Vec<(u64, u64)>> {
        let mut revisions = std::collections::BTreeMap::<_, Vec<_>>::new();
        for surface in self.state.live_surfaces() {
            // SAFETY: the display thread owns the live list and parent tree.
            unsafe {
                if !(*surface).mapped {
                    continue;
                }
                let root = surface_root_toplevel(surface);
                if !root.is_null() && !(*root).xdg_toplevel.is_null() {
                    revisions
                        .entry((*root).window.id)
                        .or_default()
                        .push(((*surface).generation, (*surface).state_generation));
                }
            }
        }
        revisions
    }

    /// Forward a drained batch of input events from the backend to the focused
    /// client. Pointer motion drives hit-testing and enter/leave transitions;
    /// pointer buttons go to the current focus and also drive click-to-focus
    /// for the keyboard. Key events update xkbcommon state and post
    /// `wl_keyboard.key` plus any resulting `wl_keyboard.modifiers` change.
    /// Pointer-axis frames preserve source, high-resolution wheel data, and
    /// real sequence termination when translated to `wl_pointer`.
    pub fn forward_input(
        &mut self,
        events: &[tessera_primitives::input::InputEvent],
        keymap: &tessera_desktop::keybind::Keymap,
    ) -> Vec<tessera_desktop::keybind::Action> {
        let Some(_guard) = ActiveSeatGuard::enter(self.state.as_mut(), HUMAN_SEAT) else {
            log::error!("bootstrap human seat unavailable during forward_input");
            return Vec::new();
        };
        self.forward_input_active(events, Some(keymap))
    }

    /// Forward a physical-input batch whose client-owned key events were
    /// already prepared in the backend's original order.
    ///
    /// `prepared_keys` contains exactly one snapshot for each `Key` remaining
    /// in `events`; a missing snapshot means XKB initialization failed and the
    /// edge is safely dropped. Chrome-owned keys have already been removed
    /// from both slices. Pointer/touch events are still processed in their
    /// routed order.
    pub fn forward_prepared_input(
        &mut self,
        events: &[tessera_primitives::input::InputEvent],
        prepared_keys: &[Option<PreparedKeyboardEvent>],
        keymap: &tessera_desktop::keybind::Keymap,
    ) -> Vec<tessera_desktop::keybind::Action> {
        let Some(_guard) = ActiveSeatGuard::enter(self.state.as_mut(), HUMAN_SEAT) else {
            log::error!("bootstrap human seat unavailable during forward_prepared_input");
            return Vec::new();
        };
        self.forward_input_active_with_prepared(events, Some(keymap), Some(prepared_keys))
    }

    /// Route a synthetic batch through an agent's independent logical seat.
    /// Compositor-global key bindings and VT switching are deliberately
    /// disabled on this path; the batch can only become client protocol input.
    pub fn forward_agent_input(
        &mut self,
        seat: SeatId,
        events: &[tessera_primitives::input::InputEvent],
    ) -> Result<(), InteractionDomainRuntimeError> {
        let _guard = ActiveSeatGuard::enter(self.state.as_mut(), seat)
            .ok_or(InteractionDomainRuntimeError::SeatUnavailable(seat))?;
        self.forward_input_active(events, None);
        Ok(())
    }

    /// Deliver a previously validated target-local batch through one agent
    /// seat. The target is re-authorized on the main thread immediately
    /// before delivery, keyboard focus is scoped to that seat, and pointer
    /// hit-testing is pinned to the target root for the complete batch.
    pub fn forward_agent_input_to(
        &mut self,
        seat: SeatId,
        window: tessera_desktop::window::WindowId,
        events: &[tessera_primitives::input::InputEvent],
    ) -> Result<(), InteractionDomainRuntimeError> {
        if !self.state.authority.seat_controls_window(seat, window) {
            return Err(InteractionDomainError::UnknownWindow(window).into());
        }
        let rec = self.find_surface_by_window_id(window);
        if rec.is_null() || unsafe { (*rec).xdg_toplevel.is_null() || !(*rec).mapped } {
            return Err(InteractionDomainError::UnknownWindow(window).into());
        }
        let _guard = ActiveSeatGuard::enter(self.state.as_mut(), seat)
            .ok_or(InteractionDomainRuntimeError::SeatUnavailable(seat))?;
        self.state.synthetic_target = Some(window);
        // On the human seat only a click should transfer keyboard focus.
        if seat != HUMAN_SEAT {
            self.change_keyboard_focus(unsafe { (*rec).resource });
        }
        self.forward_input_active(events, None);
        self.state.synthetic_target = None;
        Ok(())
    }

    pub(crate) fn forward_input_active(
        &mut self,
        events: &[tessera_primitives::input::InputEvent],
        keymap: Option<&tessera_desktop::keybind::Keymap>,
    ) -> Vec<tessera_desktop::keybind::Action> {
        self.forward_input_active_with_prepared(events, keymap, None)
    }

    fn forward_input_active_with_prepared(
        &mut self,
        events: &[tessera_primitives::input::InputEvent],
        keymap: Option<&tessera_desktop::keybind::Keymap>,
        prepared_keys: Option<&[Option<PreparedKeyboardEvent>]>,
    ) -> Vec<tessera_desktop::keybind::Action> {
        let mut actions = Vec::new();
        let time = self.epoch.elapsed().as_millis() as u32;
        let mut prepared_keys = prepared_keys.map(|keys| keys.iter().copied());
        for event in events {
            use tessera_primitives::input::InputEvent::*;
            match *event {
                PointerMotion {
                    x,
                    y,
                    dx,
                    dy,
                    dx_unaccel,
                    dy_unaccel,
                } => self.pointer_motion(x, y, dx, dy, dx_unaccel, dy_unaccel),
                PointerButton { button, state } => self.pointer_button(button, state),
                PointerLeave => self.pointer_leave_all(),
                PointerAxis(frame) => self.pointer_axis(frame),
                TouchDown { id, x, y } => self.touch_down(time, id, x, y),
                TouchMotion { id, x, y } => self.touch_motion(time, id, x, y),
                TouchUp { id } => self.touch_up(time, id),
                TouchFrame => self.touch_frame(),
                TouchCancel => self.touch_cancel(),
                Key { code, state } => {
                    let action = if let Some(keys) = prepared_keys.as_mut() {
                        let next_prepared = keys.next();
                        debug_assert!(
                            next_prepared.is_some(),
                            "every routed physical key must have a prepared snapshot"
                        );
                        if let Some(prepared) = next_prepared.flatten() {
                            debug_assert_eq!(prepared.evdev_code, code);
                            debug_assert_eq!(prepared.state, state);
                            self.deliver_prepared_keyboard_event(prepared, keymap)
                        } else {
                            None
                        }
                    } else {
                        self.keyboard_key(code, state, keymap)
                    };
                    if let Some(a) = action {
                        actions.push(a);
                    }
                }
                Tablet { event } => self.tablet_event(event),
            }
        }
        debug_assert!(
            prepared_keys
                .as_mut()
                .is_none_or(|prepared| prepared.next().is_none()),
            "prepared key snapshots must match the routed key stream"
        );
        unsafe { ffi::wl_display_flush_clients(self.state.display) };
        actions
    }

    /// Mark real user input activity for ext-idle-notify. Synthetic IPC input
    /// intentionally does not call this method, so automation cannot keep a
    /// session awake indefinitely.
    pub fn note_user_activity(&mut self) {
        unsafe { extensions::idle_user_activity(self.state.as_mut()) };
    }

    /// Record synthetic user activity requested over IPC (for example D-Bus
    /// `org.freedesktop.ScreenSaver.SimulateUserActivity`). Ignored while the
    /// session is locked so background callers cannot wake powered-off outputs
    /// or arm late inhibitors behind the lock screen.
    pub fn simulate_user_activity(&mut self) {
        if self.state.session_lock_phase.is_active() {
            log::debug!("idle: ignoring simulated user activity while session is locked");
            return;
        }
        unsafe { extensions::idle_user_activity(self.state.as_mut()) };
    }

    /// Take a pending console VT switch request (Ctrl+Alt+Fn), if any.
    /// The main loop forwards it to the backend (libseat on DRM; a no-op
    /// nested).
    pub fn take_vt_switch(&mut self) -> Option<i32> {
        self.state.pending_vt_switch.take()
    }

    /// Current pointer focus, as the surface resource pointer. For the
    /// shell's hit-test of "is the pointer over chrome".
    pub fn pointer_focus_surface(&self) -> Option<*mut ffi::wl_resource> {
        if self.state.pointer_focus.is_null() {
            None
        } else {
            Some(self.state.pointer_focus)
        }
    }

    /// Last reported pointer position in compositor logical space.
    pub fn pointer_position(&self) -> (f32, f32) {
        (self.state.pointer_x, self.state.pointer_y)
    }

    /// Whether a logical output point is occupied by client content or its
    /// compositor-owned resize affordance. Consumers that react only to
    /// exposed desktop background use this semantic query instead of
    /// inferring visibility from the current Wayland focus pointer.
    pub fn client_occupies_point(&self, x: f32, y: f32) -> bool {
        !matches!(self.pointer_target_at(x, y), PointerHit::None)
    }

    /// Current depressed keyboard modifiers after the most recently routed
    /// key event. The composition root uses this to keep held-modifier chrome
    /// (notably Super+Tab) open until the modifier is actually released.
    pub fn depressed_modifiers(&self) -> tessera_primitives::input::Mods {
        self.state.depressed_mods
    }

    /// Validate and translate target-local automation actions into the same
    /// backend-agnostic events used by physical input. The method is pure with
    /// respect to compositor state: the caller can reject the complete batch
    /// (for example because shell chrome covers a point) before forwarding any
    /// event.
    pub fn prepare_synthetic_input(
        &self,
        window_id: tessera_desktop::window::WindowId,
        actions: &[tessera_primitives::input::SyntheticInputAction],
    ) -> Option<Vec<tessera_primitives::input::InputEvent>> {
        self.prepare_synthetic_input_for_seat(
            HUMAN_SEAT,
            window_id,
            actions,
            InputSurfaceScope::HumanWorkspace,
        )
    }

    /// Validate an agent's target-local batch without consulting the physical
    /// desktop workspace. The window must be controlled by `seat`; observation
    /// authority alone never permits input.
    pub fn prepare_agent_synthetic_input(
        &self,
        seat: SeatId,
        window_id: tessera_desktop::window::WindowId,
        actions: &[tessera_primitives::input::SyntheticInputAction],
    ) -> Option<Vec<tessera_primitives::input::InputEvent>> {
        self.prepare_synthetic_input_for_seat(
            seat,
            window_id,
            actions,
            InputSurfaceScope::InteractionDomain,
        )
    }

    /// Validate and translate output-local remote input actions (`0..logical_w`
    /// × `0..logical_h` of `connector`) into global human-seat events
    /// (`[INV-ARCH-78]`, ADR-0186). Refuses unknown connectors, out-of-bounds
    /// coordinates, active interactive/drag grabs on the human seat, and
    /// locked sessions.
    pub fn prepare_output_synthetic_input(
        &self,
        connector: &str,
        actions: &[tessera_primitives::input::SyntheticInputAction],
    ) -> Option<Vec<tessera_primitives::input::InputEvent>> {
        use tessera_primitives::input::ButtonState;
        use tessera_primitives::input::InputEvent;
        use tessera_primitives::input::SyntheticInputAction;

        let runtime = self.state.seat_runtime(HUMAN_SEAT)?;
        if self.state.session_lock_phase.is_active()
            || actions.is_empty()
            || actions.len() > 64
            || runtime.interactive.is_some()
            || runtime.drag.is_some()
        {
            return None;
        }
        let output = self
            .state
            .output_infos
            .iter()
            .find(|candidate| candidate.connector == connector)?;
        let rect = output.geometry.logical_rect();
        if rect.size.w <= 0 || rect.size.h <= 0 {
            return None;
        }
        let to_global = |local: tessera_primitives::Point| -> Option<(f32, f32)> {
            if local.x < 0 || local.y < 0 || local.x >= rect.size.w || local.y >= rect.size.h {
                return None;
            }
            let x = rect.origin.x.checked_add(local.x)?;
            let y = rect.origin.y.checked_add(local.y)?;
            Some((x as f32, y as f32))
        };

        for action in actions.iter().copied() {
            if let Some(position) = action.pointer_position() {
                to_global(position)?;
            }
            match action {
                SyntheticInputAction::Click { button, .. }
                | SyntheticInputAction::PointerButton { button, .. }
                    if !(0x110..=0x117).contains(&button) =>
                {
                    return None;
                }
                SyntheticInputAction::Scroll { dx, dy, .. }
                    if !dx.is_finite()
                        || !dy.is_finite()
                        || dx.abs() > 1_000.0
                        || dy.abs() > 1_000.0 =>
                {
                    return None;
                }
                SyntheticInputAction::KeyPress { code }
                | SyntheticInputAction::Key { code, .. }
                    if code > 0x2ff =>
                {
                    return None;
                }
                _ => {}
            }
        }

        let mut events = Vec::with_capacity(actions.len() * 3);
        for action in actions.iter().copied() {
            match action {
                SyntheticInputAction::PointerMove { position } => {
                    let (x, y) = to_global(position)?;
                    events.push(InputEvent::pointer_move_to(x, y));
                }
                SyntheticInputAction::Click { position, button } => {
                    let (x, y) = to_global(position)?;
                    events.push(InputEvent::pointer_move_to(x, y));
                    events.push(InputEvent::PointerButton {
                        button,
                        state: ButtonState::Pressed,
                    });
                    events.push(InputEvent::PointerButton {
                        button,
                        state: ButtonState::Released,
                    });
                }
                SyntheticInputAction::PointerButton {
                    position,
                    button,
                    state,
                } => {
                    if let Some(pos) = position {
                        let (x, y) = to_global(pos)?;
                        events.push(InputEvent::pointer_move_to(x, y));
                    }
                    events.push(InputEvent::PointerButton { button, state });
                }
                SyntheticInputAction::Scroll { position, dx, dy } => {
                    let (x, y) = to_global(position)?;
                    events.push(InputEvent::pointer_move_to(x, y));
                    events.push(InputEvent::PointerAxis(
                        tessera_primitives::input::PointerAxisFrame::from_values(
                            self.epoch.elapsed().as_millis() as u32,
                            Some(tessera_primitives::input::PointerAxisSource::Continuous),
                            dx,
                            dy,
                        ),
                    ));
                }
                SyntheticInputAction::KeyPress { code } => {
                    events.push(InputEvent::Key {
                        code,
                        state: ButtonState::Pressed,
                    });
                    events.push(InputEvent::Key {
                        code,
                        state: ButtonState::Released,
                    });
                }
                SyntheticInputAction::Key { code, state } => {
                    events.push(InputEvent::Key { code, state });
                }
            }
        }
        Some(events)
    }

    fn prepare_synthetic_input_for_seat(
        &self,
        seat: SeatId,
        window_id: tessera_desktop::window::WindowId,
        actions: &[tessera_primitives::input::SyntheticInputAction],
        scope: InputSurfaceScope,
    ) -> Option<Vec<tessera_primitives::input::InputEvent>> {
        use tessera_primitives::input::ButtonState;
        use tessera_primitives::input::InputEvent;
        use tessera_primitives::input::SyntheticInputAction;

        let runtime = self.state.seat_runtime(seat)?;
        let rec = self.find_surface_by_window_id(window_id);
        if rec.is_null() {
            return None;
        }
        let is_same_window_drag = runtime.drag.as_ref().is_some_and(|drag| unsafe {
            drag.origin == (*rec).resource
                || (!runtime.implicit_grab_surface.is_null()
                    && runtime.implicit_grab_surface == (*rec).resource)
        });
        if self.state.session_lock_phase.is_active()
            || actions.is_empty()
            || actions.len() > 64
            || runtime.interactive.is_some()
            || (runtime.drag.is_some() && !is_same_window_drag)
            || !self.state.authority.seat_controls_window(seat, window_id)
        {
            return None;
        }
        if unsafe {
            (*rec).xdg_toplevel.is_null()
                || !(*rec).mapped
                || (*rec).window.minimized
                || (scope != InputSurfaceScope::InteractionDomain
                    && !self.visible().contains(&window_id))
                || (runtime.implicit_grab_active
                    && !runtime.implicit_grab_surface.is_null()
                    && runtime.implicit_grab_surface != (*rec).resource)
        } {
            return None;
        }
        let (origin, size) = unsafe {
            let size = if (*rec).window.size.w > 0 && (*rec).window.size.h > 0 {
                (*rec).window.size
            } else {
                surface_logical_size(&*rec)
            };
            ((*rec).position, size)
        };
        if size.w <= 0 || size.h <= 0 {
            return None;
        }
        // A keyboard-only batch has no pointer hit to establish physical
        // visibility. Workspace membership alone includes virtual extensions.
        if scope == InputSurfaceScope::PhysicalDesktop {
            let bounds = tessera_primitives::Rect { origin, size };
            if !self.output_infos().iter().any(|output| {
                output.kind.is_physical()
                    && output.geometry.logical_rect().intersect(bounds).is_some()
            }) {
                return None;
            }
        }
        let to_global = |local: tessera_primitives::Point| -> Option<(f32, f32)> {
            let in_root = local.x >= 0 && local.y >= 0 && local.x < size.w && local.y < size.h;
            let x = origin.x.checked_add(local.x)? as f32;
            let y = origin.y.checked_add(local.y)? as f32;
            let mut hit = std::ptr::null_mut();
            if in_root {
                unsafe { Self::hit_test_tree(&*rec, x, y, &mut hit, 0) };
            }
            // xdg_popup roots are separate from the wl_subsurface tree. A
            // validated image point may lie beyond the toplevel's geometry.
            // Physical and window-local input retain their original bounds.
            if hit.is_null() && scope == InputSurfaceScope::InteractionDomain && seat != HUMAN_SEAT
            {
                for ptr in self.state.live_surfaces() {
                    let popup = unsafe { &*ptr };
                    if popup.mapped
                        && !popup.xdg_popup.is_null()
                        && unsafe { surface_root_toplevel(ptr) } == rec
                    {
                        Self::hit_test_tree(popup, x, y, &mut hit, 0);
                        if !hit.is_null() {
                            // The popup tree is already pinned to this target root.
                            return Some((x, y));
                        }
                    }
                }
            }
            if hit.is_null() {
                return None;
            }
            let hit_rec = unsafe { ffi::wl_resource_get_user_data(hit) as *mut SurfaceRec };
            let root = unsafe { surface_root_toplevel(hit_rec) };
            (root == rec).then_some((x, y))
        };

        // Validate the complete action list before emitting any event.
        for action in actions.iter().copied() {
            match action {
                SyntheticInputAction::Click { button, .. }
                | SyntheticInputAction::PointerButton { button, .. }
                    if !(0x110..=0x117).contains(&button) =>
                {
                    return None;
                }
                SyntheticInputAction::Scroll { dx, dy, .. }
                    if !dx.is_finite()
                        || !dy.is_finite()
                        || dx.abs() > 1_000.0
                        || dy.abs() > 1_000.0 =>
                {
                    return None;
                }
                SyntheticInputAction::KeyPress { code }
                | SyntheticInputAction::Key { code, .. }
                    if code > 0x2ff =>
                {
                    return None;
                }
                _ => {}
            }
        }

        // Translation checks every coordinate before returning the batch.
        let mut events = Vec::with_capacity(actions.len() * 3);
        for action in actions.iter().copied() {
            match action {
                SyntheticInputAction::PointerMove { position } => {
                    let (x, y) = to_global(position)?;
                    events.push(InputEvent::pointer_move_to(x, y));
                }
                SyntheticInputAction::Click { position, button } => {
                    let (x, y) = to_global(position)?;
                    events.push(InputEvent::pointer_move_to(x, y));
                    events.push(InputEvent::PointerButton {
                        button,
                        state: ButtonState::Pressed,
                    });
                    events.push(InputEvent::PointerButton {
                        button,
                        state: ButtonState::Released,
                    });
                }
                SyntheticInputAction::PointerButton {
                    position,
                    button,
                    state,
                } => {
                    if let Some(pos) = position {
                        let (x, y) = to_global(pos)?;
                        events.push(InputEvent::pointer_move_to(x, y));
                    }
                    events.push(InputEvent::PointerButton { button, state });
                }
                SyntheticInputAction::Scroll { position, dx, dy } => {
                    let (x, y) = to_global(position)?;
                    events.push(InputEvent::pointer_move_to(x, y));
                    events.push(InputEvent::PointerAxis(
                        tessera_primitives::input::PointerAxisFrame::from_values(
                            self.epoch.elapsed().as_millis() as u32,
                            Some(tessera_primitives::input::PointerAxisSource::Continuous),
                            dx,
                            dy,
                        ),
                    ));
                }
                SyntheticInputAction::KeyPress { code } => {
                    events.push(InputEvent::Key {
                        code,
                        state: ButtonState::Pressed,
                    });
                    events.push(InputEvent::Key {
                        code,
                        state: ButtonState::Released,
                    });
                }
                SyntheticInputAction::Key { code, state } => {
                    events.push(InputEvent::Key { code, state });
                }
            }
        }
        Some(events)
    }

    /// Resolve who presents the outputs for this frame (ADR-0183, ADR-0259).
    ///
    /// `live_surfaces()` is ordered bottom-to-top (Z-order). A visible,
    /// non-minimized toplevel owns fullscreen presentation only when it sits
    /// at the top of the stacking order with no non-fullscreen window raised
    /// above it. Chrome space policy
    /// ([`SpaceUse`](tessera_desktop::window::SpaceUse)), Hot Zones, Dock,
    /// Control Center, and wallpaper suspension all consume this one verdict;
    /// none of them re-derive it.
    ///
    /// Cheaper than a full window snapshot: no `Window` clones, single pass
    /// over live surfaces in Z-order.
    pub fn space_use(&self) -> tessera_desktop::window::SpaceUse {
        let mut visible = self.visible();
        // A displaced fullscreen client no longer covers the wallpaper.
        if let Some(sd) = &self.state.show_desktop
            && sd.active
        {
            for window in &sd.windows {
                visible.remove(&window.id);
            }
        }
        // The presented output geometry — the same rect the occlusion walk,
        // hit testing, and tiling use. `output_infos` also carries connectors
        // whose configured positions the compositor does not lay out (ADR-0185),
        // so testing them would invent an owner the compositor never presents.
        let output = self.output_logical_rect();
        tessera_desktop::window::SpaceUse::resolve(self.state.live_surfaces().filter_map(
            |pointer| {
                // SAFETY: `live_surfaces` yields non-null records owned by this
                // single-threaded server for the duration of the call.
                let surface = unsafe { &*pointer };
                // Exactly the set chrome is shown: presentation-visible and
                // observed by the human Interaction Domain. A window handed to
                // another domain is not the human's presentation and must not
                // stand the human's chrome down.
                (surface.mapped
                    && !surface.xdg_toplevel.is_null()
                    && visible.contains(&surface.window.id)
                    && self.state.authority.interaction_domain_observes_window(
                        HUMAN_INTERACTION_DOMAIN,
                        surface.window.id,
                    ))
                .then(|| {
                    tessera_desktop::window::SpaceOccupant::new(
                        &surface.window,
                        surface_owns_an_output(surface, output),
                    )
                })
            },
        ))
    }

    /// Enumerate every mapped toplevel across all workspaces, not just the
    /// visible set. The dock consumes this so its running-window strip is
    /// global; ordering follows the same stable live-surface walk as
    /// the window snapshot, and the same interaction-domain observation filter
    /// applies.
    pub fn all_windows(&self) -> Vec<tessera_desktop::window::Window> {
        self.windows_filtered(|_| true)
    }

    /// Map every live mapped toplevel to its kernel-verified owning process id
    /// (`wl_client_get_credentials`). Internal compositor authority metadata
    /// only — never exposed on public IPC window snapshots.
    pub fn window_owner_pids(
        &self,
    ) -> std::collections::HashMap<tessera_desktop::window::WindowId, u32> {
        let mut map = std::collections::HashMap::new();
        for pointer in self.state.live_surfaces() {
            let surface = unsafe { &*pointer };
            if !surface.mapped || surface.xdg_toplevel.is_null() {
                continue;
            }
            if let Some(&pid) = self.state.client_process_ids.get(&surface.client_id)
                && pid > 0
            {
                map.insert(surface.window.id, pid);
            }
        }
        map
    }

    fn windows_filtered(
        &self,
        in_set: impl Fn(&SurfaceRec) -> bool,
    ) -> Vec<tessera_desktop::window::Window> {
        let content_types = self.window_content_types();
        // One index per derivation, not one walk per window. The previous shape
        // answered "is this parent live?" and "does this root have a modal
        // child?" by rescanning the whole surface table for every window, which
        // is O(windows × surfaces) — quadratic on a browser's subsurface tree
        // and paid on every frame a window moved.
        let live: std::collections::HashSet<*const SurfaceRec> = self
            .state
            .live_surfaces()
            .map(|p| p as *const SurfaceRec)
            .collect();
        // Roots that have a live mapped non-minimized transient descendant.
        // Marking each qualifying toplevel's ancestor chain is exactly the
        // relation `is_transient_descendant_of` defines, evaluated once per
        // descendant instead of once per (root, candidate) pair.
        let mut modal_roots: std::collections::HashSet<tessera_desktop::window::WindowId> =
            std::collections::HashSet::new();
        for pointer in self.state.live_surfaces() {
            let surface = unsafe { &*pointer };
            if !surface.mapped || surface.xdg_toplevel.is_null() || surface.window.minimized {
                continue;
            }
            let mut current = pointer;
            for _ in 0..32 {
                let Some(parent) = (unsafe { (*current).window.parent }) else {
                    break;
                };
                let parent = parent as *mut SurfaceRec;
                if parent.is_null() || !live.contains(&(parent as *const SurfaceRec)) {
                    break;
                }
                modal_roots.insert(unsafe { (*parent).window.id });
                current = parent;
            }
        }
        let now = self.now_ms();
        self.state
            .live_surfaces()
            .map(|p| unsafe { &*p })
            .filter(|s| {
                s.mapped
                    && !s.xdg_toplevel.is_null()
                    && in_set(s)
                    && self
                        .state
                        .authority
                        .interaction_domain_observes_window(HUMAN_INTERACTION_DOMAIN, s.window.id)
            })
            .map(|s| {
                let mut w = s.window.clone();
                w.read_only = !self.state.authority.seat_controls_window(HUMAN_SEAT, w.id);
                w.state.activated = self.seat_focuses_window(HUMAN_SEAT, w.id);
                // Resolve durable parent WindowId
                w.parent_id = s.window.parent.and_then(|ptr| {
                    let parent_rec = ptr as *mut SurfaceRec;
                    live.contains(&(parent_rec as *const SurfaceRec))
                        .then(|| unsafe { (*parent_rec).window.id })
                });
                // Published from the index built above.
                w.suspended_by_modal = modal_roots.contains(&w.id);
                // Check if attention pulse is active
                w.attention_pulse = self.attention_pulse_active(w.id);
                w.content_type = content_types
                    .get(&(s as *const SurfaceRec))
                    .copied()
                    .unwrap_or_default();
                // Publish only in-flight transitions; settled ones are noise
                // to chrome and IPC consumers (ADR-0029).
                let target = tessera_primitives::Rect {
                    origin: w.position,
                    size: w.size,
                };
                if w.transition.and_then(|t| t.rect_at(target, now)).is_none() {
                    w.transition = None;
                }
                w
            })
            .collect()
    }

    /// One derivation of the visible window set.
    ///
    /// This is the *only* place the frame loop observes window state on the
    /// visible workspace. It walks the live surface table once, resolves the
    /// transient/Interaction-Domain questions that used to be re-answered per
    /// consumer, and returns the set together with its identity and its
    /// difference from the previous derivation.
    #[must_use]
    pub fn derive_visible_windows(&self, previous: Option<&Derived>) -> Derived {
        let visible = self.visible();
        Derived::observe(
            self.windows_filtered(|s| visible.contains(&s.window.id)),
            previous,
        )
    }

    /// One derivation of the workspace-global window set. Same contract as
    /// [`Self::derive_visible_windows`]; the dock's running strip and window
    /// capture consume it.
    #[must_use]
    pub fn derive_all_windows(&self, previous: Option<&Derived>) -> Derived {
        Derived::observe(self.windows_filtered(|_| true), previous)
    }

    /// Committed `wp_content_type_v1` type per toplevel, folded over every
    /// mapped surface of its tree (subsurfaces and popups included). Only
    /// roots with a non-`None` type appear.
    fn window_content_types(
        &self,
    ) -> std::collections::HashMap<*const SurfaceRec, tessera_primitives::ContentType> {
        let mut types = std::collections::HashMap::new();
        for pointer in self.state.live_surfaces() {
            let surface = unsafe { &*pointer };
            if !surface.mapped || surface.content_type == tessera_primitives::ContentType::None {
                continue;
            }
            let root = unsafe { crate::surface_root_toplevel(pointer) };
            if root.is_null() {
                continue;
            }
            let entry = types
                .entry(root as *const SurfaceRec)
                .or_insert(tessera_primitives::ContentType::None);
            *entry = entry.max(surface.content_type);
        }
        types
    }

    pub const ATTENTION_PULSE_DURATION_MS: u64 = 300;

    /// Trigger a visual attention pulse on a window (e.g. when an input attempt
    /// lands on a suspended parent and is redirected to this modal child).
    pub fn trigger_attention_pulse(&mut self, window_id: tessera_desktop::window::WindowId) {
        let now = self.now_ms();
        self.state.attention_pulses.insert(window_id, now);
    }

    /// Whether an attention pulse is currently active for `window_id`.
    pub fn attention_pulse_active(&self, window_id: tessera_desktop::window::WindowId) -> bool {
        let now = self.now_ms();
        self.state
            .attention_pulses
            .get(&window_id)
            .is_some_and(|&ts| now.saturating_sub(ts) < Self::ATTENTION_PULSE_DURATION_MS)
    }

    /// Enumerate all transient descendant WindowIds whose ancestor chain leads to `window_id`.
    pub fn transient_descendant_window_ids(
        &self,
        window_id: tessera_desktop::window::WindowId,
    ) -> Vec<tessera_desktop::window::WindowId> {
        let root = self
            .state
            .live_surfaces()
            .find(|p| unsafe { (**p).window.id == window_id && !(**p).xdg_toplevel.is_null() });
        let Some(root) = root else {
            return Vec::new();
        };
        self.state
            .live_surfaces()
            .filter(|&candidate| unsafe {
                candidate != root
                    && !(*candidate).xdg_toplevel.is_null()
                    && is_transient_descendant_of(candidate, root, &self.state)
            })
            .map(|s| unsafe { (*s).window.id })
            .collect()
    }

    /// Whether compositor-owned physical chrome may mutate this window.
    /// Presentation-only mirrors deliberately return false even though they
    /// remain visible and can be transferred through Interaction Domain management.
    pub fn human_controls_window(&self, window: tessera_desktop::window::WindowId) -> bool {
        self.state
            .authority
            .seat_controls_window(HUMAN_SEAT, window)
    }

    pub(crate) fn seat_focuses_window(
        &self,
        seat: SeatId,
        window: tessera_desktop::window::WindowId,
    ) -> bool {
        let Some(runtime) = self.state.seat_runtime(seat) else {
            return false;
        };
        if runtime.keyboard_focus.is_null() {
            return false;
        }
        let focused =
            unsafe { ffi::wl_resource_get_user_data(runtime.keyboard_focus) as *mut SurfaceRec };
        let root = unsafe { surface_root_toplevel(focused) };
        !root.is_null() && unsafe { (*root).window.id == window }
    }

    /// Ask a toplevel to close by posting `xdg_toplevel.close`. The client
    /// responds by destroying its `xdg_toplevel` (and usually the surface).
    /// No-op if `surface_id` does not name a live toplevel or the physical
    /// human seat has observation-only authority for it.
    pub fn close_toplevel(&mut self, surface_id: tessera_desktop::window::WindowId) {
        if !self.human_controls_window(surface_id) {
            return;
        }
        for p in self.state.live_surfaces() {
            let s = unsafe { &*p };
            if s.window.id == surface_id && !s.xdg_toplevel.is_null() {
                unsafe {
                    ffi::wl_resource_post_event(s.xdg_toplevel, ffi::XDG_TOPLEVEL_CLOSE);
                }
                unsafe { ffi::wl_display_flush_clients(self.state.display) };
                return;
            }
        }
    }

    /// Minimize a toplevel from compositor chrome or IPC. This is the
    /// compositor-side counterpart of the client's
    /// `xdg_toplevel.set_minimized` request and shares the same focus cleanup.
    /// Presentation-only mirrors are immutable from the physical session.
    pub fn minimize_toplevel(&mut self, surface_id: tessera_desktop::window::WindowId) {
        if !self.human_controls_window(surface_id) {
            return;
        }
        let rec = self.find_surface_by_window_id(surface_id);
        if rec.is_null() || unsafe { (*rec).xdg_toplevel.is_null() } {
            return;
        }
        unsafe { minimize_toplevel_record(rec) };
    }

    /// Whether macOS-style Show Desktop is currently active (windows pushed
    /// toward the four corners or animating outward).
    pub fn show_desktop_active(&self) -> bool {
        self.state.show_desktop.as_ref().is_some_and(|sd| sd.active)
    }

    /// Whether Show Desktop currently has any active displacement (either
    /// revealed, animating outward, or animating back to normal).
    pub fn show_desktop_in_effect(&self) -> bool {
        let now = self.now_ms();
        self.state
            .show_desktop
            .as_ref()
            .is_some_and(|sd| sd.active || sd.is_animating_at(now))
    }

    /// Whether the Show Desktop corner-flight animation is currently in motion.
    pub fn show_desktop_animating(&self) -> bool {
        let now = self.now_ms();
        self.state
            .show_desktop
            .as_ref()
            .is_some_and(|sd| sd.is_animating_at(now))
    }

    /// Smoothly dismiss Show Desktop (gliding windows back from the four
    /// corners to their normal positions), optionally focusing `focus_override`
    /// instead of the previously focused window.
    ///
    /// Returns `true` if Show Desktop was active and began dismissing.
    pub fn dismiss_show_desktop(
        &mut self,
        focus_override: Option<tessera_desktop::window::WindowId>,
    ) -> bool {
        let now = self.now_ms();
        let reduced_motion = self.state.reduced_motion;
        let restore_focus = {
            let Some(sd) = self.state.show_desktop.as_mut() else {
                return false;
            };
            if !sd.active {
                return false;
            }
            sd.retarget(false, now, reduced_motion);
            focus_override.or(sd.focused)
        };

        if let Some(target_id) = restore_focus
            && self.human_controls_window(target_id)
        {
            let rec = self.find_surface_by_window_id(target_id);
            if !rec.is_null()
                && unsafe {
                    !(*rec).xdg_toplevel.is_null() && (*rec).mapped && !(*rec).window.minimized
                }
            {
                let resource = unsafe { (*rec).resource };
                self.change_keyboard_focus(resource);
            }
        }
        if reduced_motion {
            self.state.show_desktop = None;
        }
        self.rehit_pointer_after_stack_change();
        unsafe { ffi::wl_display_flush_clients(self.state.display) };
        true
    }

    /// Toggle macOS-style Show Desktop (triggered by the bottom-right hot
    /// corner):
    ///
    /// - When inactive (or animating closed), glide all currently visible,
    ///   seat-controlled toplevels past the four screen corners
    ///   without minimizing them.
    /// - When active, smoothly glide them back from the corners to their exact
    ///   positions and restore keyboard focus.
    /// - Re-triggering mid-flight reverses smoothly from the current progress.
    ///
    /// Returns `true` if Show Desktop state changed.
    pub fn toggle_show_desktop(&mut self) -> bool {
        let now = self.now_ms();
        let reduced_motion = self.state.reduced_motion;

        if let Some(sd) = self.state.show_desktop.as_mut() {
            if sd.active {
                return self.dismiss_show_desktop(None);
            }
            // Currently animating back to normal: seamlessly reverse back to
            // the revealed corners with C¹ velocity continuity.
            if sd.is_animating_at(now) {
                sd.retarget(true, now, reduced_motion);
                self.change_keyboard_focus(std::ptr::null_mut());
                self.rehit_pointer_after_stack_change();
                unsafe { ffi::wl_display_flush_clients(self.state.display) };
                return true;
            }
            // Settled closed: fall through to start a fresh reveal.
            self.state.show_desktop = None;
        }

        let visible = self.state.workspaces.visible_toplevels();
        let focused = self.focused_toplevel_id();
        let entries: Vec<ShowDesktopWindow> = self
            .state
            .live_surfaces()
            .map(|p| unsafe { &*p })
            .filter(|s| {
                s.mapped
                    && !s.xdg_toplevel.is_null()
                    && !s.window.minimized
                    && visible.contains(&s.window.id)
                    && self.human_controls_window(s.window.id)
            })
            .enumerate()
            .map(|(index, s)| {
                let win_size = if s.window.size.w > 0 && s.window.size.h > 0 {
                    s.window.size
                } else {
                    surface_logical_size(s)
                };
                let win_rect = tessera_primitives::Rect {
                    origin: s.position,
                    size: win_size,
                };
                let output_rect = self.state.output_rect_for_window(s.window.id);
                let quadrant = tessera_desktop::transition::show_desktop_quadrant(
                    win_rect,
                    output_rect,
                    index,
                );
                ShowDesktopWindow {
                    id: s.window.id,
                    quadrant,
                }
            })
            .collect();

        if entries.is_empty() {
            return false;
        }

        self.state.show_desktop = Some(ShowDesktopState {
            windows: entries,
            focused,
            active: true,
            spring: tessera_desktop::transition::AnalyticSpring::new(
                0.0,
                0.0,
                1.0,
                tessera_desktop::transition::SHOW_DESKTOP_SPRING_STIFFNESS,
                now,
                reduced_motion,
            ),
            settled_notified: false,
        });
        self.change_keyboard_focus(std::ptr::null_mut());
        self.rehit_pointer_after_stack_change();
        unsafe { ffi::wl_display_flush_clients(self.state.display) };
        true
    }

    /// Set or clear compositor-managed maximization. The existing
    /// `reconfigure_with_state` path owns work-area placement and restores the
    /// saved floating rectangle when maximization is cleared.
    pub fn set_toplevel_maximized(
        &mut self,
        surface_id: tessera_desktop::window::WindowId,
        maximized: bool,
    ) -> bool {
        if !self.human_controls_window(surface_id) {
            return false;
        }
        let rec = self.find_surface_by_window_id(surface_id);
        if rec.is_null()
            || unsafe {
                (*rec).xdg_toplevel.is_null()
                    || (*rec).window.minimized
                    || (*rec).window.state.fullscreen
                    || (*rec).window.state.maximized == maximized
            }
        {
            return false;
        }
        self.change_keyboard_focus(unsafe { (*rec).resource });
        unsafe {
            (*rec).window.state.maximized = maximized;
            reconfigure_with_state(rec);
            ffi::wl_display_flush_clients(self.state.display);
        }
        true
    }

    /// Whether a live toplevel currently holds the fullscreen state bit.
    /// The keybinding dispatcher reads this to compute the toggle target of
    /// `Action::ToggleFullscreen`.
    pub fn toplevel_fullscreen(&self, surface_id: tessera_desktop::window::WindowId) -> bool {
        let rec = self.find_surface_by_window_id(surface_id);
        !rec.is_null() && unsafe { (*rec).window.state.fullscreen }
    }

    /// Whether a live toplevel currently holds the session-scoped always-on-top
    /// flag (ADR-0084, ADR-0256).
    pub fn toplevel_always_on_top(&self, surface_id: tessera_desktop::window::WindowId) -> bool {
        let rec = self.find_surface_by_window_id(surface_id);
        !rec.is_null() && unsafe { (*rec).window.always_on_top }
    }

    /// Set or clear compositor-managed fullscreen. This is the compositor's
    /// half of the xdg-shell fullscreen state: it flips the same
    /// `XDG_TOPLEVEL_STATE_FULLSCREEN` bit a client's own
    /// `set_fullscreen`/`unset_fullscreen` request would set, then runs the
    /// shared `reconfigure_with_state` path — the window covers the whole
    /// output (not the chrome-inset work area), the floating rect is saved on
    /// entry and restored on exit, and the chrome-suppressing `SpaceUse`
    /// derivation follows from the same state. A window that is already
    /// fullscreen, minimized, or not controlled by the physical seat is a
    /// no-op.
    ///
    /// Clearing fullscreen on a window that also holds the maximized bit
    /// keeps that bit set and lands the window in the maximized rect, which
    /// is what a client sees when it unsets fullscreen after maximizing.
    pub fn set_toplevel_fullscreen(
        &mut self,
        surface_id: tessera_desktop::window::WindowId,
        fullscreen: bool,
    ) -> bool {
        if !self.human_controls_window(surface_id) {
            return false;
        }
        let rec = self.find_surface_by_window_id(surface_id);
        if rec.is_null()
            || unsafe {
                (*rec).xdg_toplevel.is_null()
                    || (*rec).window.minimized
                    || (*rec).window.state.fullscreen == fullscreen
            }
        {
            return false;
        }
        self.change_keyboard_focus(unsafe { (*rec).resource });
        unsafe {
            (*rec).window.state.fullscreen = fullscreen;
            reconfigure_with_state(rec);
            ffi::wl_display_flush_clients(self.state.display);
        }
        true
    }

    /// Set or clear the compositor-internal always-on-top flag. Enabling
    /// raises the window so its surface tree enters the always-on-top band at
    /// the top of the stacking order; disabling only clears the flag and
    /// leaves the stacking position untouched. No xdg configure is sent: the
    /// protocol has no always-on-top state. Idempotent, and a no-op when the
    /// physical human seat does not control the window.
    pub fn set_toplevel_always_on_top(
        &mut self,
        surface_id: tessera_desktop::window::WindowId,
        on_top: bool,
    ) {
        if !self.human_controls_window(surface_id) {
            return;
        }
        let rec = self.find_surface_by_window_id(surface_id);
        if rec.is_null()
            || unsafe { (*rec).xdg_toplevel.is_null() || (*rec).window.always_on_top == on_top }
        {
            return;
        }
        unsafe { (*rec).window.always_on_top = on_top };
        if on_top {
            let resource = unsafe { (*rec).resource };
            self.raise_toplevel(resource);
        }
    }

    /// Mark a toplevel as activated (or not) and emit a configure so the
    /// client updates its focus state. The shell calls this when keyboard
    /// focus changes; M1's click-to-focus already posts keyboard enter/leave,
    /// and this complements it with the toplevel-state side.
    pub fn set_toplevel_activated(
        &mut self,
        surface_id: tessera_desktop::window::WindowId,
        activated: bool,
    ) {
        for p in self.state.live_surfaces() {
            let s = unsafe { &mut *p };
            if s.window.id == surface_id && !s.xdg_toplevel.is_null() {
                if s.window.state.activated == activated {
                    return;
                }
                s.window.state.activated = activated;
                unsafe { reconfigure_with_state(s as *mut SurfaceRec) };
                unsafe { ffi::wl_display_flush_clients(self.state.display) };
                return;
            }
        }
    }

    /// Begin an interactive move from the shell (for example, an vista
    /// drag). Unlike the client-initiated
    /// `xdg_toplevel.move` path, no serial validation is performed — the
    /// compositor is initiating the grab itself. No-op if a grab is already
    /// active, the surface is not a live toplevel, or the active seat does not
    /// control the surface. The latter check is deliberately repeated below
    /// the main-loop command gateway so future compositor callers cannot turn
    /// an observation mirror into an input target.
    pub fn start_interactive_move(&mut self, surface_id: tessera_desktop::window::WindowId) {
        if self.state.interactive.is_some()
            || !self
                .state
                .authority
                .seat_controls_window(self.state.active_seat, surface_id)
        {
            return;
        }
        let rec = self.find_surface_by_window_id(surface_id);
        if rec.is_null() || unsafe { (*rec).xdg_toplevel.is_null() } {
            return;
        }
        self.change_keyboard_focus(unsafe { (*rec).resource });
        unsafe {
            crate::protocol::begin_toplevel_interactive_move(
                rec,
                (self.state.pointer_x, self.state.pointer_y),
            );
        }
    }

    /// Begin an interactive move targeting a specific surface with an explicit
    /// cursor origin point (for example, when a border gesture passes its initial
    /// press coordinates).
    pub fn start_interactive_move_for_seat(
        &mut self,
        surface_id: tessera_desktop::window::WindowId,
        origin: (f32, f32),
    ) {
        if self.state.interactive.is_some()
            || !self
                .state
                .authority
                .seat_controls_window(self.state.active_seat, surface_id)
        {
            return;
        }
        let rec = self.find_surface_by_window_id(surface_id);
        if rec.is_null() || unsafe { (*rec).xdg_toplevel.is_null() } {
            return;
        }
        self.change_keyboard_focus(unsafe { (*rec).resource });
        unsafe {
            crate::protocol::begin_toplevel_interactive_move(rec, origin);
        }
    }

    /// Begin an interactive move of a read-only mirror, initiated by trusted
    /// shell chrome (the mirror guard's drag). Unlike
    /// [`start_interactive_move`](Self::start_interactive_move) this targets a
    /// window the human only observes: keyboard focus and stacking stay
    /// untouched — focusing a mirror would defocus the human's own window,
    /// and moving must not grant the Agent's window any new prominence.
    /// `origin` is the physical cursor position supplied by chrome, because
    /// pointer motion is not forwarded to the server while the guard captures
    /// the pointer. Agent input uses target-local coordinates, so an applied
    /// operation stays correct while the mirror moves.
    pub fn start_mirror_move(
        &mut self,
        surface_id: tessera_desktop::window::WindowId,
        origin: (f32, f32),
    ) {
        let observed_mirror = !self
            .state
            .authority
            .seat_controls_window(HUMAN_SEAT, surface_id)
            && self.state.authority.interaction_domain_observes_window(
                tessera_authority::interaction_domain::HUMAN_INTERACTION_DOMAIN,
                surface_id,
            );
        if self.state.interactive.is_some() || !observed_mirror {
            return;
        }
        let rec = self.find_surface_by_window_id(surface_id);
        if rec.is_null() || unsafe { (*rec).xdg_toplevel.is_null() } {
            return;
        }
        unsafe {
            crate::protocol::begin_toplevel_interactive_move(rec, origin);
        }
    }

    /// Begin an interactive resize from the shell. Same serial-less contract
    /// as [`start_interactive_move`](Self::start_interactive_move).
    pub fn start_interactive_resize(
        &mut self,
        surface_id: tessera_desktop::window::WindowId,
        edges: tessera_desktop::window::ResizeEdges,
    ) {
        if self.state.interactive.is_some()
            || !self
                .state
                .authority
                .seat_controls_window(self.state.active_seat, surface_id)
        {
            return;
        }
        let rec = self.find_surface_by_window_id(surface_id);
        if rec.is_null() || unsafe { (*rec).xdg_toplevel.is_null() } {
            return;
        }
        if edges.is_none() {
            return;
        }
        self.change_keyboard_focus(unsafe { (*rec).resource });
        unsafe {
            (*rec).window.layout_role = tessera_desktop::layout::LayoutRole::Floating;
            (*rec).window.state.maximized = false;
            (*rec).window.state.fullscreen = false;
            (*rec).window.state.resizing = true;
            reconfigure_with_state(rec);
        }
        let start_size = unsafe {
            if (*rec).window.size.w > 0 && (*rec).window.size.h > 0 {
                (*rec).window.size
            } else {
                (*rec)
                    .window_geometry
                    .map(|geometry| geometry.size)
                    .unwrap_or_else(|| surface_logical_size(&*rec))
            }
        };
        self.state.interactive = Some(tessera_desktop::window::Interactive::Resize {
            window_id: surface_id,
            edges,
            origin: (self.state.pointer_x, self.state.pointer_y),
            start_position: unsafe { (*rec).position },
            start_size,
        });
        self.state.compositor_pointer_grab = false;
    }

    /// Apply an explicit floating-window rectangle without simulating a
    /// pointer grab. Invalid or stale targets are no-ops. Client size hints
    /// are authoritative; callers observe the clamped result through the next
    /// window snapshot or journal event.
    pub fn set_window_geometry(
        &mut self,
        window_id: tessera_desktop::window::WindowId,
        rect: tessera_primitives::Rect,
    ) -> bool {
        if !self.human_controls_window(window_id) || rect.size.w <= 0 || rect.size.h <= 0 {
            return false;
        }
        let rec = self.find_surface_by_window_id(window_id);
        if rec.is_null()
            || unsafe { (*rec).xdg_toplevel.is_null() || !(*rec).mapped || (*rec).window.minimized }
        {
            return false;
        }
        if self.state.interactive.is_some()
            || self.state.drag.is_some()
            || self.state.implicit_grab_active
        {
            return false;
        }
        let hints = unsafe { (*rec).window.size_hints };
        let size = clamp_size_to_hints(rect.size, hints);
        unsafe {
            let was_layout_state = (*rec).window.state.maximized || (*rec).window.state.fullscreen;
            let unchanged = (*rec).position == rect.origin
                && (*rec).window.size == size
                && (*rec).window.layout_role == tessera_desktop::layout::LayoutRole::Floating
                && !was_layout_state;
            if unchanged {
                return false;
            }
            let old = tessera_primitives::Rect {
                origin: (*rec).position,
                size: (*rec).window.size,
            };
            consume_placement_nudge(&mut *rec, rect.origin);
            reposition_toplevel_with_popups(rec, rect.origin);
            (*rec).window.size = size;
            (*rec).window.layout_role = tessera_desktop::layout::LayoutRole::Floating;
            (*rec).layout_target = None;
            // The IPC rectangle replaces the floating geometry outright: drop
            // the state bits and their save/restore bookkeeping together, or
            // a later maximize would skip its capture and the following
            // restore would resurrect the stale pre-IPC floating size.
            leave_state_floating_geometry(rec);
            if was_layout_state && old.size != size && old.size.w > 0 && old.size.h > 0 {
                // Leaving maximized/fullscreen directly to an explicit floating
                // size: guard against in-flight maximized/fullscreen commits.
                (*rec).restore_pending_size = Some(size);
                (*rec).restore_stale_size = Some(old.size);
            }
            self.note_transition(rec, old);
            reconfigure_with_size(rec, size.w, size.h);
            if (*rec).window.parent.is_none()
                && let Some(app_id) = (*rec).window.app_id.as_deref()
                && !app_id.is_empty()
                && let Some(persisted) = persistable_floating_rect(&*rec)
            {
                let ws_idx = self.state.workspace_number_for_window((*rec).window.id);
                self.state.persist_app_geometry(
                    app_id,
                    persisted,
                    ws_idx,
                    Some((*rec).window.layout_role),
                );
            }
            ffi::wl_display_flush_clients(self.state.display);
        }
        true
    }

    /// Whether an interactive grab (move or resize) is currently active.
    /// The shell uses this to change the cursor or suppress vista
    /// animations during a grab.
    pub fn interactive(&self) -> Option<tessera_desktop::window::Interactive> {
        self.state.interactive
    }

    /// Whether a client currently owns the data-device pointer grab. The
    /// shell uses this to keep forwarding motion/release while the pointer is
    /// visually over compositor chrome, allowing the server to emit leave or
    /// cancel the drag instead of stranding it.
    pub fn drag_active(&self) -> bool {
        self.state.drag.is_some()
    }

    /// Focus a toplevel by its surface id. Used by the shell's window list
    /// (click-to-focus from chrome) and by future vista / launcher
    /// surfaces. Equivalent to the click-to-focus path driven from a pointer
    /// button press, but initiated by the compositor. No-op if the id does
    /// not name a live toplevel.
    ///
    /// When the target lives on a hidden workspace, its output first switches
    /// to that workspace (the usual slide animation and hidden-focus cleanup
    /// in [`Self::switch_workspace_to`]), so a focus request never lands on a
    /// window the user cannot see.
    pub fn focus_surface_by_id(&mut self, surface_id: tessera_desktop::window::WindowId) {
        self.focus_surface_by_id_reveal(surface_id, true);
    }

    /// Focus a toplevel by id like [`Self::focus_surface_by_id`], but with
    /// explicit control over view switching. With `reveal = false` the output
    /// never switches workspace: a window on a hidden workspace is only raised
    /// within its own workspace's z-order and unminimized — it does NOT receive
    /// keyboard focus (the physical seat must never type into an invisible
    /// window). A window on the current workspace is focused normally.
    ///
    /// The landing honors ADR-0148: a suspended tree activates its modal
    /// leaf, so switcher commit, dock, vista, and shell window-list
    /// clicks land in the dialog that is blocking the requested window
    /// rather than in the suspended window itself.
    pub fn focus_surface_by_id_reveal(
        &mut self,
        surface_id: tessera_desktop::window::WindowId,
        reveal: bool,
    ) {
        if reveal && self.show_desktop_active() {
            self.dismiss_show_desktop(Some(surface_id));
        }
        let rec = self.find_surface_by_window_id(surface_id);
        if rec.is_null() {
            return;
        }
        let rec = unsafe { activation_modal_target(rec, &self.state) };
        let off_workspace = self
            .state
            .workspaces
            .workspace_of(surface_id)
            .filter(|workspace| {
                self.state
                    .workspaces
                    .workspace(*workspace)
                    .and_then(|ws| self.state.workspaces.current_workspace(ws.output))
                    != Some(*workspace)
            });
        if let Some(workspace) = off_workspace {
            if reveal {
                // The switch ends with `drop_focus_if_hidden`; the focus below is
                // applied afterwards so it survives the cleanup.
                self.switch_workspace_to(workspace);
            } else {
                // Agent workspace isolation (ADR-0118): raise and
                // unminimize the window in place so it is
                // ready when the user switches over, but never switch the view
                // or type into an invisible window.
                unsafe {
                    if (*rec).xdg_toplevel.is_null() || !(*rec).mapped {
                        return;
                    }
                }
                // `WorkspaceModel` has no raise method; re-placing on the same
                // workspace removes then re-pushes the id, landing it at the
                // most-recently-placed (top) end of the workspace's z-order.
                // The workspace stays non-empty, so the invariant/reap work in
                // `place_toplevel` is a no-op here.
                self.state.workspaces.place_toplevel(workspace, surface_id);
                unsafe { self.unminimize_toplevel(rec) };
                unsafe { ffi::wl_display_flush_clients(self.state.display) };
                return;
            }
        }
        unsafe {
            if (*rec).xdg_toplevel.is_null() || !(*rec).mapped {
                return;
            }
            self.unminimize_toplevel(rec);
        }
        let resource = unsafe { (*rec).resource };
        self.change_keyboard_focus(resource);
        unsafe { ffi::wl_display_flush_clients(self.state.display) };
    }

    /// Focus exactly the named window with no ADR-0148 modal redirect. This
    /// is the synthetic-input path: an authorized batch addresses exactly the
    /// granted window (ADR-0103), so its keyboard focus must land there even
    /// when a modal descendant suspends the tree — silently retargeting
    /// across clients would deliver the agent's keystrokes to a process it
    /// was never granted. User-facing activation (switcher, dock, vista,
    /// pointer press) keeps using [`Self::focus_surface_by_id_reveal`].
    pub fn focus_surface_exact_for_synthetic_input(
        &mut self,
        surface_id: tessera_desktop::window::WindowId,
    ) {
        let rec = self.find_surface_by_window_id(surface_id);
        if rec.is_null() {
            return;
        }
        unsafe {
            if (*rec).xdg_toplevel.is_null() || !(*rec).mapped {
                return;
            }
            self.unminimize_toplevel(rec);
        }
        let resource = unsafe { (*rec).resource };
        self.change_keyboard_focus(resource);
        unsafe { ffi::wl_display_flush_clients(self.state.display) };
    }

    /// Reverse a minimize in place: restore the pre-minimize rect without
    /// touching `saved_floating_rect`, clear the flag, and fly back out of the
    /// same dock icon (or stub point) the minimize flight landed on.
    unsafe fn unminimize_toplevel(&mut self, rec: *mut SurfaceRec) {
        unsafe {
            if !(*rec).window.minimized {
                return;
            }
            let restored = restore_minimized_geometry(rec);
            let window_id = (*rec).window.id;
            // The flight leaves from the same dock icon (or stub point)
            // the minimize flight landed on.
            let from = minimize_flight_target(&self.state, window_id, restored);
            let styled = self.state.minimize_targets.contains_key(&window_id);
            if styled && !self.state.reduced_motion {
                // Carry the minimize effect so a genie flight warps back
                // out of the icon; the scene derives the reversed
                // direction from the cleared minimized flag.
                (*rec).window.transition = Some(minimize_transition(&self.state, window_id, from));
            } else {
                self.note_transition(rec, from);
            }
        }
    }

    /// Surface id of the toplevel currently holding keyboard focus, if any.
    /// Returns `None` when no surface is focused or the focus is not a
    /// toplevel. Used by the keybind dispatcher to target the focused window.
    pub fn focused_toplevel_id(&self) -> Option<tessera_desktop::window::WindowId> {
        let f = self.state.keyboard_focus;
        if f.is_null() {
            return None;
        }
        self.state
            .live_surfaces()
            .map(|p| unsafe { &*p })
            .find(|s| s.resource == f)
            .and_then(|s| {
                // Keyboard focus may rest on a subsurface (it received the
                // pointer click); the window it belongs to is the root.
                let root =
                    unsafe { surface_root_toplevel(s as *const SurfaceRec as *mut SurfaceRec) };
                if root.is_null() {
                    return None;
                }
                let root = unsafe { &*root };
                if root.xdg_toplevel.is_null() {
                    None
                } else {
                    Some(root.window.id)
                }
            })
    }

    /// The last cursor shape requested by the focused client
    /// (`wp_cursor_shape_device_v1.set_shape`), or 0 for the default arrow.
    /// The renderer consults this to pick which cursor to paint.
    pub fn cursor_shape(&self) -> u32 {
        self.state.cursor_shape
    }

    /// The last cursor shape requested on a specific seat, or `None` if the
    /// seat has no runtime allocated.
    pub fn seat_cursor_shape(&self, seat: SeatId) -> Option<u32> {
        self.state
            .seat_runtime(seat)
            .map(|runtime| runtime.cursor_shape.max(1))
    }

    /// Whether the outer host cursor must be hidden because the focused
    /// client supplied a custom cursor surface or explicitly selected no
    /// cursor.
    pub fn cursor_hidden(&self) -> bool {
        self.state.cursor_hidden
    }

    /// Whether the focused client supplied a wl_surface cursor. Unlike an
    /// explicitly hidden cursor, this surface moves with the pointer and must
    /// participate in compositor damage; it cannot be represented by the
    /// compositor-owned KMS cursor sprite.
    pub fn client_cursor_surface_active(&self) -> bool {
        !self.state.cursor_surface.is_null()
    }

    /// Cursor shape owned by compositor-side window manipulation. Active
    /// grabs take precedence; otherwise a floating window's outer resize
    /// margin advertises the edge/corner before the user presses it, unless
    /// an active drag/implicit grab/popup grab or a higher layer (foreground
    /// window, popup, shell panel, or lock screen) owns that point.
    pub fn compositor_cursor_shape(&self) -> Option<u32> {
        match self.state.interactive {
            Some(tessera_desktop::window::Interactive::Move { .. }) => Some(17), // grabbing
            Some(tessera_desktop::window::Interactive::Resize { edges, .. }) => {
                Some(resize_cursor_shape(edges))
            }
            None => {
                if self.state.drag.is_some()
                    || self.state.implicit_grab_active
                    || topmost_grabbed_popup(&self.state, HUMAN_SEAT).is_some()
                {
                    return None;
                }
                match self.pointer_target_at(self.state.pointer_x, self.state.pointer_y) {
                    PointerHit::ResizeHalo { edges, .. } => Some(resize_cursor_shape(edges)),
                    PointerHit::Surface(_) | PointerHit::None => None,
                }
            }
        }
    }

    /// Drain text-input state committed by the focused inner client. The
    /// nested backend mirrors each state to the host compositor's IME.
    pub fn take_text_input_states(&mut self) -> Vec<tessera_primitives::input::TextInputState> {
        std::mem::take(&mut self.state.pending_text_input_states)
    }

    /// Route one host IME event to the enabled text-input object belonging to
    /// the keyboard-focused inner client.
    pub fn text_input_event(&mut self, event: &tessera_primitives::input::TextInputEvent) {
        unsafe { extensions::forward_text_input_event(self.state.as_mut(), event) };
    }

    /// Commit a bounded UTF-8 string directly via `seat`'s live `text-input-v3`
    /// session focused on `window`, without touching any other seat's IME
    /// composition or selection (Stage 4 / ADR-0299).
    pub fn commit_agent_text(
        &mut self,
        seat: tessera_authority::interaction_domain::SeatId,
        window: tessera_desktop::window::WindowId,
        text: &str,
    ) -> Result<(), String> {
        if self.session_locked() {
            return Err("session is locked".into());
        }
        if !self.state.authority.seat_controls_window(seat, window) {
            return Err("seat does not control target window".into());
        }
        let Some(_guard) = ActiveSeatGuard::enter_existing(self.state.as_mut(), seat) else {
            return Err("domain seat is unavailable".into());
        };
        unsafe { extensions::commit_agent_text_on_seat(self.state.as_mut(), window, text) }
    }

    /// Forward a host touchpad gesture to gesture objects belonging to the
    /// client that held pointer focus when the gesture began.
    pub fn pointer_gesture_event(
        &mut self,
        event: &tessera_primitives::input::PointerGestureEvent,
    ) {
        use tessera_primitives::input::PointerGestureEvent::*;
        unsafe {
            match *event {
                SwipeBegin { time, fingers } => {
                    let surface = self.state.pointer_focus;
                    if surface.is_null() {
                        return;
                    }
                    let client = ffi::wl_resource_get_client(surface);
                    self.state.swipe_gesture_client = client;
                    let serial = ffi::wl_display_next_serial(self.state.display);
                    for resource in self
                        .state
                        .pointer_gesture_swipes
                        .iter()
                        .copied()
                        .filter(|r| ffi::wl_resource_get_client(*r) == client)
                    {
                        ffi::wl_resource_post_event(
                            resource,
                            ffi::ZWP_POINTER_GESTURE_SWIPE_V1_BEGIN,
                            serial,
                            time,
                            surface,
                            fingers,
                        );
                    }
                }
                SwipeUpdate { time, dx, dy } => {
                    let client = self.state.swipe_gesture_client;
                    if client.is_null() {
                        return;
                    }
                    let dx = ffi::wl_fixed_from_f32(dx);
                    let dy = ffi::wl_fixed_from_f32(dy);
                    for resource in self
                        .state
                        .pointer_gesture_swipes
                        .iter()
                        .copied()
                        .filter(|r| ffi::wl_resource_get_client(*r) == client)
                    {
                        ffi::wl_resource_post_event(
                            resource,
                            ffi::ZWP_POINTER_GESTURE_SWIPE_V1_UPDATE,
                            time,
                            dx,
                            dy,
                        );
                    }
                }
                SwipeEnd { time, cancelled } => {
                    let client = std::mem::replace(
                        &mut self.state.swipe_gesture_client,
                        std::ptr::null_mut(),
                    );
                    if client.is_null() {
                        return;
                    }
                    let serial = ffi::wl_display_next_serial(self.state.display);
                    for resource in self
                        .state
                        .pointer_gesture_swipes
                        .iter()
                        .copied()
                        .filter(|r| ffi::wl_resource_get_client(*r) == client)
                    {
                        ffi::wl_resource_post_event(
                            resource,
                            ffi::ZWP_POINTER_GESTURE_SWIPE_V1_END,
                            serial,
                            time,
                            cancelled as i32,
                        );
                    }
                }
                PinchBegin { time, fingers } => {
                    let surface = self.state.pointer_focus;
                    if surface.is_null() {
                        return;
                    }
                    let client = ffi::wl_resource_get_client(surface);
                    self.state.pinch_gesture_client = client;
                    let serial = ffi::wl_display_next_serial(self.state.display);
                    for resource in self
                        .state
                        .pointer_gesture_pinches
                        .iter()
                        .copied()
                        .filter(|r| ffi::wl_resource_get_client(*r) == client)
                    {
                        ffi::wl_resource_post_event(
                            resource,
                            ffi::ZWP_POINTER_GESTURE_PINCH_V1_BEGIN,
                            serial,
                            time,
                            surface,
                            fingers,
                        );
                    }
                }
                PinchUpdate {
                    time,
                    dx,
                    dy,
                    scale,
                    rotation,
                } => {
                    let client = self.state.pinch_gesture_client;
                    if client.is_null() {
                        return;
                    }
                    let values = [dx, dy, scale, rotation].map(ffi::wl_fixed_from_f32);
                    for resource in self
                        .state
                        .pointer_gesture_pinches
                        .iter()
                        .copied()
                        .filter(|r| ffi::wl_resource_get_client(*r) == client)
                    {
                        ffi::wl_resource_post_event(
                            resource,
                            ffi::ZWP_POINTER_GESTURE_PINCH_V1_UPDATE,
                            time,
                            values[0],
                            values[1],
                            values[2],
                            values[3],
                        );
                    }
                }
                PinchEnd { time, cancelled } => {
                    let client = std::mem::replace(
                        &mut self.state.pinch_gesture_client,
                        std::ptr::null_mut(),
                    );
                    if client.is_null() {
                        return;
                    }
                    let serial = ffi::wl_display_next_serial(self.state.display);
                    for resource in self
                        .state
                        .pointer_gesture_pinches
                        .iter()
                        .copied()
                        .filter(|r| ffi::wl_resource_get_client(*r) == client)
                    {
                        ffi::wl_resource_post_event(
                            resource,
                            ffi::ZWP_POINTER_GESTURE_PINCH_V1_END,
                            serial,
                            time,
                            cancelled as i32,
                        );
                    }
                }
                HoldBegin { time, fingers } => {
                    let surface = self.state.pointer_focus;
                    if surface.is_null() {
                        return;
                    }
                    let client = ffi::wl_resource_get_client(surface);
                    self.state.hold_gesture_client = client;
                    let serial = ffi::wl_display_next_serial(self.state.display);
                    for resource in self
                        .state
                        .pointer_gesture_holds
                        .iter()
                        .copied()
                        .filter(|r| ffi::wl_resource_get_client(*r) == client)
                    {
                        ffi::wl_resource_post_event(
                            resource,
                            ffi::ZWP_POINTER_GESTURE_HOLD_V1_BEGIN,
                            serial,
                            time,
                            surface,
                            fingers,
                        );
                    }
                }
                HoldEnd { time, cancelled } => {
                    let client = std::mem::replace(
                        &mut self.state.hold_gesture_client,
                        std::ptr::null_mut(),
                    );
                    if client.is_null() {
                        return;
                    }
                    let serial = ffi::wl_display_next_serial(self.state.display);
                    for resource in self
                        .state
                        .pointer_gesture_holds
                        .iter()
                        .copied()
                        .filter(|r| ffi::wl_resource_get_client(*r) == client)
                    {
                        ffi::wl_resource_post_event(
                            resource,
                            ffi::ZWP_POINTER_GESTURE_HOLD_V1_END,
                            serial,
                            time,
                            cancelled as i32,
                        );
                    }
                }
            }
        }
    }
}
