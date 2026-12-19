use super::*;

pub(super) struct PhysicalInputOutcome {
    pub(super) input: tessera_shell::component::Input,
    pub(super) had_input: bool,
    pub(super) non_cursor_input: bool,
    pub(super) pointer_motion_only: bool,
    pub(super) pointer_before: (f32, f32),
    pub(super) shell_scroll: (f32, f32),
    pub(super) shell_scroll_pixels: (f32, f32),
}

impl CompositorRuntime<'_> {
    pub(super) fn dispatch_interaction_domain_damage(&mut self) {
        // Read-only revision probe: `process_input` runs on every event-loop
        // iteration, and the full snapshot deep-clones every client record
        // the session has ever accepted. The cheap accessor exists exactly
        // for this hot path.
        let interaction_domain_revision = self.server.interaction_domain_revision();
        for (interaction_domain, damage) in self.server.take_interaction_domain_damage() {
            self.interaction_domains.interaction_domain_damage_sequence = self
                .interaction_domains
                .interaction_domain_damage_sequence
                .saturating_add(1);
            // ADR-0301: Record scoped visual-update facts for Actor wait predicates.
            if !damage.is_empty() {
                let placements = self
                    .server
                    .interaction_domain_window_placements(interaction_domain);
                for rect in &damage {
                    for placement in &placements {
                        let r = placement.output_rect;
                        let ix1 = rect.origin.x.max(r.origin.x);
                        let iy1 = rect.origin.y.max(r.origin.y);
                        let ix2 = rect
                            .origin
                            .x
                            .saturating_add(rect.size.w)
                            .min(r.origin.x.saturating_add(r.size.w));
                        let iy2 = rect
                            .origin
                            .y
                            .saturating_add(rect.size.h)
                            .min(r.origin.y.saturating_add(r.size.h));
                        if ix2 > ix1 && iy2 > iy1 {
                            let local_region = tessera_primitives::Rect::new(
                                ix1 - r.origin.x,
                                iy1 - r.origin.y,
                                ix2 - ix1,
                                iy2 - iy1,
                            );
                            self.live.record_actor_change(
                                interaction_domain,
                                tessera_protocol::ActorChangeFact::WindowRegionUpdated {
                                    window: placement.window,
                                    region: local_region,
                                },
                            );
                        }
                    }
                }
            }
            if let Some(ipc) = &self.ipc {
                ipc.broadcast(tessera_protocol::Event::InteractionDomainDamaged {
                    interaction_domain,
                    sequence: self.interaction_domains.interaction_domain_damage_sequence,
                    revision: interaction_domain_revision,
                    damage,
                });
            }
        }
        for state in self.server.take_text_input_states() {
            self.host.set_text_input_state(state);
        }
    }

    pub(super) fn dispatch_physical_input(
        &mut self,
        mut events: Vec<tessera_primitives::input::InputEvent>,
        text: Vec<tessera_primitives::input::TextInputEvent>,
        gestures: Vec<tessera_primitives::input::PointerGestureEvent>,
        session_locked: bool,
    ) -> PhysicalInputOutcome {
        let mut had_input = false;
        let mut non_cursor_input = false;
        for event in text {
            had_input = true;
            non_cursor_input = true;
            self.server.text_input_event(&event);
        }
        for event in gestures {
            had_input = true;
            non_cursor_input = true;
            // Swipes claimed by the gesture map (built-in defaults plus
            // `[[gesture]]` overrides, ADR-0082) are compositor-owned and
            // never reach client pointer-gesture objects; anything else
            // forwards unchanged.
            if self.claim_swipe(&event) {
                continue;
            }
            self.server.pointer_gesture_event(&event);
        }
        // Drain backend input: forward to clients (via the server's seat) and
        // mirror into the shell's input snapshot so chrome gets first dibs on
        // clicks (e.g. the Quit button). The chrome reads the same pointer
        // position; routing priority is decided by the shell's hit-test.
        //
        // The per-frame `Input` snapshot is rebuilt from the accumulator each
        // iteration: only level state (cursor position, button-held, display
        // size) is carried in; edge flags (pressed/released/scroll/keys/text)
        // start at zero so a press/release in one frame can never bleed into
        // the next and trigger phantom clicks in immediate-mode widgets.
        let mut input = tessera_shell::component::Input::default();
        input.set_display_size(self.input_acc.display_size.0, self.input_acc.display_size.1);
        input.set_cursor(self.input_acc.cursor.0, self.input_acc.cursor.1);
        input.set_mouse_down(optics_ui::MouseButton::Left, self.input_acc.mouse_down[0]);
        input.set_mouse_down(optics_ui::MouseButton::Right, self.input_acc.mouse_down[1]);
        input.set_mouse_down(optics_ui::MouseButton::Middle, self.input_acc.mouse_down[2]);
        let mut shell_scroll = (0.0_f32, 0.0_f32);
        let mut shell_scroll_pixels = (0.0_f32, 0.0_f32);
        let pointer_before = self.input_acc.cursor;
        let mut route_down = [self.input_acc.mouse_down[0], self.input_acc.mouse_down[1]];
        let pointer_motion_only = !events.is_empty()
            && events.iter().all(|event| {
                matches!(
                    event,
                    tessera_primitives::input::InputEvent::PointerMotion { .. }
                )
            });
        if !events.is_empty() {
            had_input = true;
            non_cursor_input |= !pointer_motion_only;
            self.server.note_user_activity();
        }
        // Coordinate contract: backends emit absolute coordinates in their
        // native space — the nested host in its already-scaled logical
        // pixels, direct KMS in physical panel pixels. The compositor's
        // logical space follows the server's output geometry, which may
        // carry a configured scale override, so convert to logical once
        // here instead of every consumer doing it. On nested the factor is
        // 1.0; on DRM with an unmodified backend scale it is 1.0 too —
        // only a configured override changes it.
        let effective_scale = self
            .server
            .output_infos()
            .first()
            .map(|o| o.geometry.scale.as_f32())
            .filter(|s| *s > 0.0)
            .unwrap_or_else(|| self.host.scale());
        let coord_factor = self.host.scale() / effective_scale;
        let has_virtual_outputs = self
            .server
            .output_infos()
            .iter()
            .any(|output| output.kind.is_virtual());
        let desktop_bounds = self.server.desktop_logical_bounds();
        if (coord_factor - 1.0).abs() > f32::EPSILON || has_virtual_outputs {
            let mut running_cursor = self.input_acc.cursor;
            for ev in &mut events {
                use tessera_primitives::input::InputEvent::*;
                use tessera_primitives::input::TabletEvent;
                match ev {
                    PointerMotion { x, y, dx, dy, .. } => {
                        *x *= coord_factor;
                        *y *= coord_factor;
                        // Keep the accelerated deltas in the same logical
                        // space as the absolute position; the unaccelerated
                        // channel stays in raw device units by definition.
                        *dx *= f64::from(coord_factor);
                        *dy *= f64::from(coord_factor);
                        if has_virtual_outputs && (*dx != 0.0 || *dy != 0.0) {
                            let max_x =
                                (desktop_bounds.origin.x + desktop_bounds.size.w.max(1) - 1) as f32;
                            let max_y =
                                (desktop_bounds.origin.y + desktop_bounds.size.h.max(1) - 1) as f32;
                            running_cursor.0 = (running_cursor.0 + *dx as f32)
                                .clamp(desktop_bounds.origin.x as f32, max_x);
                            running_cursor.1 = (running_cursor.1 + *dy as f32)
                                .clamp(desktop_bounds.origin.y as f32, max_y);
                            *x = running_cursor.0;
                            *y = running_cursor.1;
                        } else {
                            running_cursor = (*x, *y);
                        }
                    }
                    TouchDown { x, y, .. }
                    | TouchMotion { x, y, .. }
                    | Tablet {
                        event: TabletEvent::Proximity { x, y, .. } | TabletEvent::Axes { x, y, .. },
                    } => {
                        *x *= coord_factor;
                        *y *= coord_factor;
                    }
                    _ => {}
                }
            }
        }
        // Chrome capture chooses the owner of each new key press without
        // changing the focused Wayland surface. Ownership remains fixed until
        // the matching release, even when the overlay opens or closes between
        // those two events.
        let keyboard_captured = !session_locked && self.shell.captures_keyboard();
        if !events.is_empty() {
            let classified = self.classify_physical_events(
                &events,
                pointer_before,
                session_locked,
                keyboard_captured,
                &mut input,
                &mut shell_scroll,
                &mut shell_scroll_pixels,
            );
            self.route_physical_events(
                &events,
                &classified,
                pointer_before,
                session_locked,
                &mut route_down,
            );
        }

        if self.drain_desktop_requests(had_input) {
            had_input = true;
            non_cursor_input = true;
            self.damage.mark_chrome_dirty();
        }
        PhysicalInputOutcome {
            input,
            had_input,
            non_cursor_input,
            pointer_motion_only,
            pointer_before,
            shell_scroll,
            shell_scroll_pixels,
        }
    }
}

struct ClassifiedEvents {
    chrome_owned_key_events: Vec<bool>,
    modal_escape_chord_events: Vec<bool>,
    chrome_key_chars: Vec<Option<tessera_primitives::input::KeyChar>>,
    chrome_actions: Vec<Option<KeybindingInvocation>>,
    client_action_candidates: Vec<Option<KeybindingInvocation>>,
    prepared_key_events: Vec<Option<tessera_wayland::PreparedKeyboardEvent>>,
}

impl CompositorRuntime<'_> {
    fn classify_physical_events(
        &mut self,
        events: &[tessera_primitives::input::InputEvent],
        pointer_before: (f32, f32),
        session_locked: bool,
        keyboard_captured: bool,
        input: &mut tessera_shell::component::Input,
        shell_scroll: &mut (f32, f32),
        shell_scroll_pixels: &mut (f32, f32),
    ) -> ClassifiedEvents {
        let mut event_cursor = pointer_before;
        let mut chrome_owned_key_events = vec![false; events.len()];
        let mut modal_escape_chord_events = vec![false; events.len()];
        let mut chrome_key_chars = vec![None; events.len()];
        let mut chrome_actions = vec![None; events.len()];
        let mut client_action_candidates = vec![None; events.len()];
        let mut prepared_key_events = vec![None; events.len()];
        for (event_index, ev) in events.iter().enumerate() {
            use tessera_primitives::input::InputEvent::*;
            match *ev {
                PointerMotion { x, y, .. } => {
                    event_cursor = (x, y);
                    input.set_cursor(x, y);
                    self.input_acc.cursor = (x, y);
                }
                PointerButton { button, state } => {
                    if state.is_pressed() {
                        // Cancel any in-progress bare Super tap so Super+drag /
                        // Super+click never triggers Skylight HUD ([INV-SKYLIGHT-03]).
                        self.double_super.on_other_input();
                    }
                    // Map Linux BTN_* codes (0x110=left, 0x111=right,
                    // 0x112=middle) to optics-ui's MouseButton. Other buttons
                    // are dropped; the chrome only consumes these three.
                    let mapped = match button {
                        0x110 => Some(optics_ui::MouseButton::Left),
                        0x111 => Some(optics_ui::MouseButton::Right),
                        0x112 => Some(optics_ui::MouseButton::Middle),
                        _ => None,
                    };
                    if let Some(b) = mapped {
                        if state.is_pressed() {
                            input.set_mouse_pressed(b, true);
                            input.set_mouse_down(b, true);
                            self.input_acc.set_mouse_down(b, true);
                        } else {
                            input.set_mouse_released(b, true);
                            input.set_mouse_down(b, false);
                            self.input_acc.set_mouse_down(b, false);
                        }
                    }
                }
                PointerLeave => {
                    event_cursor = (-1.0, -1.0);
                    input.set_cursor(-1.0, -1.0);
                    self.input_acc.cursor = (-1.0, -1.0);
                }
                Key { code, state } => {
                    // Advance the physical XKB state here, in backend
                    // arrival order, before shell/client ownership can
                    // split this batch into separate delivery paths.
                    let prepared = self.server.prepare_keyboard_event(code, state);
                    prepared_key_events[event_index] = prepared;
                    // Bare Double-Super detection for the transient Skylight
                    // HUD ([INV-SKYLIGHT-03], ADR-0255): any non-Super key
                    // cancels a pending bare tap so Super chords never
                    // trigger the HUD.
                    if session_locked {
                        self.double_super.reset();
                    } else if let Some(kc) = prepared.and_then(|p| p.key_char()) {
                        let is_super_key = matches!(kc.keysym, 0xffeb | 0xffec);
                        if is_super_key {
                            if state.is_pressed() {
                                let other_mods = kc.mods.has(tessera_primitives::input::Mods::CTRL)
                                    || kc.mods.has(tessera_primitives::input::Mods::ALT)
                                    || kc.mods.has(tessera_primitives::input::Mods::SHIFT);
                                self.double_super.on_super_press(other_mods);
                            } else {
                                let now_ms = self.start.elapsed().as_millis() as u64;
                                if self.double_super.on_super_release(now_ms) {
                                    self.server.send_shell_command(
                                        &tessera_wayland::ShellCommand::Present {
                                            surface: tessera_wayland::ShellSurface::Skylight,
                                            mode: tessera_wayland::ShellPresentMode::Toggle,
                                        },
                                    );
                                    let _ = self.probes.status_refresh_tx.try_send(());
                                }
                            }
                        } else if state.is_pressed() {
                            self.double_super.on_other_input();
                        }
                    } else if state.is_pressed() {
                        self.double_super.on_other_input();
                    }
                    // The modal escape hatch outranks chrome/client
                    // ownership: the chord is consumed by the compositor
                    // on both edges and never forwarded, so a stuck modal
                    // cannot hold the session hostage. The press fires in
                    // the routing pass below.
                    let escape_chord = !session_locked
                        && is_modal_escape_chord(prepared.and_then(|prepared| prepared.key_char()));
                    modal_escape_chord_events[event_index] = escape_chord;
                    let route = self.keyboard_capture.route(code, state, keyboard_captured);
                    let chrome_owned =
                        route == tessera_primitives::input::KeyRoute::Chrome || escape_chord;
                    chrome_owned_key_events[event_index] = chrome_owned;
                    if !chrome_owned
                        && state.is_pressed()
                        && let Some(key) = prepared.and_then(|prepared| prepared.key_char())
                        && let Some(action) = self.keymap.match_key(key.mods, key.keysym)
                    {
                        // The compositor confirms below whether shortcut
                        // inhibition permits this candidate. Keeping the
                        // event-local pointer here lets an accepted
                        // screenshot binding retain its exact trigger
                        // coordinates even if this input batch contains a
                        // later motion event.
                        client_action_candidates[event_index] =
                            Some(keybinding_invocation(action, event_cursor, key));
                    }

                    if chrome_owned && !escape_chord {
                        // XKB was already advanced above on both edges;
                        // only feed prepared presses to chrome so text is
                        // not duplicated and no route can reorder state.
                        if let Some(kc) = prepared.and_then(|event| event.key_char())
                            && state.is_pressed()
                        {
                            // A small explicit set of compositor controls
                            // remains reachable while modal chrome owns
                            // new key sequences.
                            let switcher_action = self
                                .shell
                                .window_switcher_active()
                                .then(|| self.keymap.match_key(kc.mods, kc.keysym))
                                .flatten()
                                .filter(|action| {
                                    matches!(
                                        action,
                                        tessera_desktop::keybind::Action::CycleFocus
                                            | tessera_desktop::keybind::Action::CycleFocusBack
                                    )
                                });
                            if let Some(action) = switcher_action.or_else(|| {
                                self.keymap
                                    .match_key_during_keyboard_capture(kc.mods, kc.keysym)
                            }) {
                                chrome_actions[event_index] =
                                    Some(keybinding_invocation(action, event_cursor, kc));
                            } else {
                                chrome_key_chars[event_index] = Some(kc);
                            }
                        }
                    }
                }
                PointerAxis(frame) => {
                    use tessera_primitives::input::PointerAxisSource;
                    // Wayland axis values are positive for a downward
                    // scroll gesture, while optics-ui input follows the
                    // conventional UI delta contract in which scrolling
                    // down is negative (its scroll containers apply
                    // `offset -= delta`). Invert once at this platform
                    // boundary, the same way window does for standalone
                    // optics-ui apps.
                    if matches!(
                        frame.source,
                        Some(PointerAxisSource::Wheel | PointerAxisSource::WheelTilt)
                    ) {
                        shell_scroll.0 -= frame.horizontal.wheel_steps();
                        shell_scroll.1 -= frame.vertical.wheel_steps();
                    } else {
                        shell_scroll_pixels.0 -= frame.dx();
                        shell_scroll_pixels.1 -= frame.dy();
                    }
                }
                // Touch events are not handled by the shell chrome yet;
                // they route to clients via forward_input below.
                TouchDown { .. }
                | TouchMotion { .. }
                | TouchUp { .. }
                | TouchFrame
                | TouchCancel
                | Tablet { .. } => {}
            }
        }
        ClassifiedEvents {
            chrome_owned_key_events,
            modal_escape_chord_events,
            chrome_key_chars,
            chrome_actions,
            client_action_candidates,
            prepared_key_events,
        }
    }

    fn route_physical_events(
        &mut self,
        events: &[tessera_primitives::input::InputEvent],
        classified: &ClassifiedEvents,
        pointer_before: (f32, f32),
        session_locked: bool,
        route_down: &mut [bool; 2],
    ) {
        let ClassifiedEvents {
            chrome_owned_key_events,
            modal_escape_chord_events,
            chrome_key_chars,
            chrome_actions,
            client_action_candidates,
            prepared_key_events,
        } = classified;
        // Route the batch a second time with compositor overlays removed
        // from the client stream. Flush at shortcut and held-modifier
        // boundaries so their effects occur in physical event order. In
        // particular, a Super release commits the preview before a later
        // click or wheel frame in this same backend batch is routed.
        let display = self.input_acc.display_size;
        let mut route_cursor = pointer_before;
        let mut forwarded = Vec::with_capacity(events.len() + 1);
        let mut forwarded_keys = Vec::new();
        let mut forwarded_candidates = Vec::new();
        for (event_index, ev) in events.iter().copied().enumerate() {
            use tessera_primitives::input::InputEvent::*;
            match ev {
                Key { code, state } if chrome_owned_key_events[event_index] => {
                    self.flush_physical_input_segment(
                        &mut forwarded,
                        &mut forwarded_keys,
                        &mut forwarded_candidates,
                        session_locked,
                    );
                    if modal_escape_chord_events[event_index] {
                        if state.is_pressed() {
                            self.shell.dismiss_modal_overlays();
                            self.server
                                .send_shell_command(&tessera_wayland::ShellCommand::DismissModal);
                            // ADR-0299: Physical reclaim gesture owned by the
                            // compositor runtime; survives Shell stalls and
                            // takes precedence over all client grabs.
                            self.reclaim_all_delegated_groups();
                        }
                    } else if let Some(invocation) = chrome_actions[event_index] {
                        self.dispatch_keybinding(invocation, session_locked);
                    } else if let Some(key) = chrome_key_chars[event_index] {
                        self.shell.key_char(key);
                    }
                    // Escape cancels instead of committing when the later
                    // Super release from this batch is observed.
                    if self.shell.take_window_switcher_cancel() {
                        self.server.cancel_window_switcher();
                        self.shell.finish_window_switcher();
                    }
                    let super_held_at_event = prepared_key_events[event_index]
                        .and_then(|prepared| prepared.key_char())
                        .is_some_and(|key| key.mods.has(tessera_primitives::input::Mods::SUPER));
                    if !state.is_pressed()
                        && matches!(
                            code,
                            tessera_primitives::input::KEY_LEFTMETA
                                | tessera_primitives::input::KEY_RIGHTMETA
                        )
                        && !super_held_at_event
                    {
                        self.finish_keyboard_switcher_if_released(false);
                    }
                }
                Key { code, state } => {
                    // Pressing bare Escape while Show Desktop is active
                    // smoothly glides all windows back from the corners.
                    if state.is_pressed()
                        && self.server.show_desktop_active()
                        && prepared_key_events[event_index]
                            .and_then(|prepared| prepared.key_char())
                            .is_some_and(|key| {
                                key.keysym == tessera_primitives::input::XKB_KEY_Escape
                                    && key.mods == tessera_primitives::input::Mods::NONE
                            })
                    {
                        if self.server.dismiss_show_desktop(None) {
                            self.damage.mark_chrome_dirty();
                        }
                        continue;
                    }
                    forwarded.push(ev);
                    forwarded_keys.push(prepared_key_events[event_index]);
                    if let Some(candidate) = client_action_candidates[event_index] {
                        forwarded_candidates.push(candidate);
                    }
                    let super_held_at_event = prepared_key_events[event_index]
                        .and_then(|prepared| prepared.key_char())
                        .is_some_and(|key| key.mods.has(tessera_primitives::input::Mods::SUPER));
                    let super_released = !state.is_pressed()
                        && matches!(
                            code,
                            tessera_primitives::input::KEY_LEFTMETA
                                | tessera_primitives::input::KEY_RIGHTMETA
                        )
                        && !super_held_at_event;
                    if client_action_candidates[event_index].is_some() || super_released {
                        self.flush_physical_input_segment(
                            &mut forwarded,
                            &mut forwarded_keys,
                            &mut forwarded_candidates,
                            session_locked,
                        );
                    }
                    if super_released {
                        self.finish_keyboard_switcher_if_released(false);
                    }
                }
                PointerMotion { x, y, .. } => {
                    self.synthetic_pointer_active = false;
                    route_cursor = (x, y);
                    let captured = !session_locked && self.shell.captures_pointer_at(x, y, display);
                    if route_down.contains(&true) {
                        self.shell.route_hot_zone_pointer(
                            display,
                            captured.then_some(route_cursor),
                            *route_down,
                        );
                    }
                    if captured {
                        if !self.chrome_pointer_captured {
                            forwarded.push(PointerLeave);
                        }
                        // A title-bar move or edge resize begins after
                        // chrome handles the press. Once active, pointer
                        // motion still has to reach the server even while
                        // the cursor remains inside that chrome region.
                        if self.server.interactive().is_some() || self.server.drag_active() {
                            forwarded.push(ev);
                        }
                    } else {
                        forwarded.push(ev);
                    }
                    self.chrome_pointer_captured = captured;
                }
                PointerButton { button, state } => {
                    let captured = !session_locked
                        && self
                            .shell
                            .captures_pointer_at(route_cursor.0, route_cursor.1, display);
                    if matches!(button, 0x110 | 0x111) {
                        route_down[(button - 0x110) as usize] = state.is_pressed();
                        self.shell.route_hot_zone_pointer(
                            display,
                            captured.then_some(route_cursor),
                            *route_down,
                        );
                    }
                    if self.synthetic_pointer_active {
                        if !captured {
                            forwarded.push(tessera_primitives::input::InputEvent::pointer_move_to(
                                route_cursor.0,
                                route_cursor.1,
                            ));
                        }
                        self.synthetic_pointer_active = false;
                    }
                    if captured {
                        if !self.chrome_pointer_captured {
                            forwarded.push(PointerLeave);
                        }
                        // Chrome-initiated move/resize grabs still need a
                        // release edge to terminate even though ordinary
                        // clicks over the overlay are consumed.
                        if !state.is_pressed()
                            && (self.server.interactive().is_some() || self.server.drag_active())
                        {
                            forwarded.push(ev);
                        }
                    } else {
                        // A button/axis can be the first event after an
                        // overlay closes. Re-establish client focus before
                        // forwarding it because the enter-side motion was
                        // consumed while chrome owned the pointer.
                        if self.chrome_pointer_captured {
                            forwarded.push(tessera_primitives::input::InputEvent::pointer_move_to(
                                route_cursor.0,
                                route_cursor.1,
                            ));
                        }
                        forwarded.push(ev);
                    }
                    self.chrome_pointer_captured = captured;
                }
                PointerAxis(_) => {
                    let captured = !session_locked
                        && self
                            .shell
                            .captures_pointer_at(route_cursor.0, route_cursor.1, display);
                    if self.synthetic_pointer_active {
                        if !captured {
                            forwarded.push(tessera_primitives::input::InputEvent::pointer_move_to(
                                route_cursor.0,
                                route_cursor.1,
                            ));
                        }
                        self.synthetic_pointer_active = false;
                    }
                    if captured {
                        if !self.chrome_pointer_captured {
                            forwarded.push(PointerLeave);
                        }
                    } else {
                        if self.chrome_pointer_captured {
                            forwarded.push(tessera_primitives::input::InputEvent::pointer_move_to(
                                route_cursor.0,
                                route_cursor.1,
                            ));
                        }
                        forwarded.push(ev);
                    }
                    self.chrome_pointer_captured = captured;
                }
                PointerLeave => {
                    self.synthetic_pointer_active = false;
                    route_cursor = (-1.0, -1.0);
                    self.shell
                        .route_hot_zone_pointer(display, None, *route_down);
                    self.chrome_pointer_captured = false;
                    forwarded.push(PointerLeave);
                }
                TouchDown { x, y, .. } if self.synthetic_pointer_active => {
                    // Touch delivery shares the server's pointer focus.
                    // Re-hit-test at the physical contact before routing
                    // the down event after a synthetic pointer move.
                    self.synthetic_pointer_active = false;
                    forwarded.push(tessera_primitives::input::InputEvent::pointer_move_to(x, y));
                    forwarded.push(ev);
                }
                _ => forwarded.push(ev),
            }
        }
        self.flush_physical_input_segment(
            &mut forwarded,
            &mut forwarded_keys,
            &mut forwarded_candidates,
            session_locked,
        );
        // Safety net for a chrome implementation that raises cancellation
        // outside the key path above.
        if self.shell.take_window_switcher_cancel() {
            self.server.cancel_window_switcher();
            self.shell.finish_window_switcher();
        }
        let super_held = self
            .server
            .depressed_modifiers()
            .has(tessera_primitives::input::Mods::SUPER);
        self.finish_keyboard_switcher_if_released(super_held);
        // Ctrl+Alt+Fn: the compositor performs console VT switches itself
        // through libseat (the kernel never sees the key once libinput
        // owns evdev). No-op on the nested backend.
        if let Some(vt) = self.server.take_vt_switch() {
            log::info!("{}: VT switch requested to tty{vt}", self.host.name());
            self.host.switch_vt(vt);
        }
    }
}
