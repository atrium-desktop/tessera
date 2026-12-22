use super::*;

mod capture_queue;
mod cursor;
mod events;
mod synthetic;

pub(super) struct FrameState {
    pub(super) input: tessera_shell::component::Input,
    pub(super) session_locked: bool,
    pub(super) cursor_hidden: bool,
    pub(super) cursor_shape: u32,
    /// Any host input (physical, gesture, or text) or synthetic input was
    /// applied this iteration; conservatively forces a full-damage frame.
    pub(super) had_input: bool,
    /// `had_input` came from pointer motion alone (no buttons, keys, touch,
    /// or synthetic input). Lets the damage assessment localize the repaint
    /// to the cursor footprint and the chrome band it hovers.
    pub(super) input_pointer_only: bool,
    /// Pointer motion passed the hardware-cursor fast-path gate this
    /// iteration (`cursor_plane_only` in the input pass): no other input,
    /// no chrome capture, no drag, no client cursor surface, no parallax
    /// sampling, session unlocked. The event loop may then land the cursor
    /// on its KMS plane out-of-band, independent of the composite frame
    /// schedule.
    pub(super) cursor_fast_path: bool,
}

#[derive(Debug, Clone, Copy)]
struct KeybindingInvocation {
    action: tessera_desktop::keybind::Action,
    cursor: (f32, f32),
    /// Modifier state at the triggering key press, not at the end of the
    /// backend batch. A batch may contain both Tab and the following Super
    /// release; collapsing those edges would turn a preview step into an
    /// immediate focus change.
    super_held: bool,
}

const VISTA_TRAVEL: f32 = 240.0;

fn vista_swipe_destination(open: bool, dy: f32, cancelled: bool) -> bool {
    let travel = if open { dy } else { -dy };
    if cancelled || travel < VISTA_TRAVEL * 0.5 {
        open
    } else {
        !open
    }
}

fn keybinding_invocation(
    action: tessera_desktop::keybind::Action,
    cursor: (f32, f32),
    key: tessera_primitives::input::KeyChar,
) -> KeybindingInvocation {
    KeybindingInvocation {
        action,
        cursor,
        super_held: key.mods.has(tessera_primitives::input::Mods::SUPER),
    }
}

/// The compositor-owned panic chord, `Ctrl+Alt+Escape`: force every active
/// modal chrome overlay to its safe-negative exit. Matched before
/// chrome/client ownership is decided and consumed on both edges, so a
/// stuck modal can never hold the session hostage and the focused client
/// never observes the chord. Like the VT-switch chords it is deliberately
/// not a configurable `[[keybind]]` entry: the escape hatch must survive
/// every configuration.
fn is_modal_escape_chord(key: Option<tessera_primitives::input::KeyChar>) -> bool {
    key.is_some_and(|key| {
        key.keysym == tessera_primitives::input::XKB_KEY_Escape
            && key.mods
                == tessera_primitives::input::Mods::CTRL | tessera_primitives::input::Mods::ALT
    })
}

impl FrameState {
    /// Preserve edge-triggered chrome input while the presentation backend
    /// owns an in-flight frame. Level state comes from the newest snapshot;
    /// button/key/text/scroll edges accumulate until the next redraw.
    pub(super) fn merge(&mut self, newer: FrameState) {
        let src = newer.input.as_raw();
        let dst = self.input.as_raw_mut();

        dst.cursor = src.cursor;
        dst.display_size = src.display_size;
        dst.mouse_down = src.mouse_down;
        dst.mods = src.mods;
        for (dst, src) in dst.mouse_pressed.iter_mut().zip(&src.mouse_pressed) {
            *dst |= *src;
        }
        for (dst, src) in dst.mouse_released.iter_mut().zip(&src.mouse_released) {
            *dst |= *src;
        }
        dst.scroll_x += src.scroll_x;
        dst.scroll_y += src.scroll_y;
        dst.scroll_pixels_x += src.scroll_pixels_x;
        dst.scroll_pixels_y += src.scroll_pixels_y;
        dst.ime_delete_before = dst.ime_delete_before.saturating_add(src.ime_delete_before);
        dst.ime_delete_after = dst.ime_delete_after.saturating_add(src.ime_delete_after);
        append_c_text(&mut dst.text_utf8, &src.text_utf8);
        if src.preedit_utf8.first().copied().unwrap_or_default() != 0 {
            dst.preedit_utf8 = src.preedit_utf8;
            dst.preedit_cursor = src.preedit_cursor;
            dst.preedit_sel_lo = src.preedit_sel_lo;
            dst.preedit_sel_hi = src.preedit_sel_hi;
        }

        let dst_keys = (dst.key_count as usize).min(dst.keys.len());
        let src_keys = (src.key_count as usize).min(src.keys.len());
        let copy_keys = src_keys.min(dst.keys.len().saturating_sub(dst_keys));
        for (d, s) in dst.keys[dst_keys..dst_keys + copy_keys]
            .iter_mut()
            .zip(&src.keys[..copy_keys])
        {
            *d = *s;
        }
        dst.key_count = (dst_keys + copy_keys) as u32;

        self.session_locked = newer.session_locked;
        self.cursor_hidden = newer.cursor_hidden;
        self.cursor_shape = newer.cursor_shape;
        // [INV-ARCH-71]: Merging a non-input wakeup (e.g. a DRM page-flip
        // completion or client commit with `had_input == false`) must preserve
        // an earlier iteration's pointer-only/fast-path classification rather
        // than clearing it to `false` and escalating pointer motion into
        // full-output damage. Two input-bearing iterations still intersect, so
        // a later iteration that captured the pointer disqualifies the batch.
        let merge_classification =
            |accumulated: bool, accumulated_had_input: bool, newer: bool, newer_had_input: bool| {
                match (accumulated_had_input, newer_had_input) {
                    (true, true) => accumulated && newer,
                    (true, false) => accumulated,
                    (false, true) => newer,
                    (false, false) => false,
                }
            };
        let had_input_before = self.had_input;
        self.input_pointer_only = merge_classification(
            self.input_pointer_only,
            had_input_before,
            newer.input_pointer_only,
            newer.had_input,
        );
        self.cursor_fast_path = merge_classification(
            self.cursor_fast_path,
            had_input_before,
            newer.cursor_fast_path,
            newer.had_input,
        );
        self.had_input |= newer.had_input;
    }

    pub(super) fn set_dt(&mut self, dt: f32) {
        self.input.set_dt(dt);
    }
}

fn append_c_text(dst: &mut [std::os::raw::c_char], src: &[std::os::raw::c_char]) {
    let dst_len = dst
        .iter()
        .position(|value| *value == 0)
        .unwrap_or(dst.len());
    let src_len = src
        .iter()
        .position(|value| *value == 0)
        .unwrap_or(src.len());
    if dst_len >= dst.len() || src_len == 0 {
        return;
    }
    let copied = src_len.min(dst.len() - dst_len - 1);
    for (d, s) in dst[dst_len..dst_len + copied]
        .iter_mut()
        .zip(&src[..copied])
    {
        *d = *s;
    }
    dst[dst_len + copied] = 0;
}

pub(super) fn agent_activities_from_applied_input(
    interaction_domain: tessera_authority::interaction_domain::InteractionDomainId,
    interaction_domain_label: &str,
    window: tessera_desktop::window::WindowId,
    actions: &[tessera_primitives::input::SyntheticInputAction],
    events: &[tessera_primitives::input::InputEvent],
    sequence: &mut u64,
    cursor_shape: Option<u32>,
) -> Vec<tessera_shell::component::AgentActivity> {
    use tessera_primitives::input::InputEvent;
    use tessera_primitives::input::SyntheticInputAction;

    // Every prepared pointer action contributes exactly one global motion
    // event before its button/axis events. Reading those positions preserves
    // the exact coordinates the server applied rather than remapping target-
    // local coordinates a second time in the presentation layer.
    let mut pointer_positions = events.iter().filter_map(|event| match *event {
        InputEvent::PointerMotion { x, y, .. } => Some(tessera_primitives::Point {
            x: x.round() as i32,
            y: y.round() as i32,
        }),
        _ => None,
    });
    actions
        .iter()
        .filter_map(|action| {
            let (position, kind) = match *action {
                SyntheticInputAction::PointerMove { .. } => (
                    Some(pointer_positions.next()?),
                    tessera_shell::component::AgentInputKind::PointerMove,
                ),
                SyntheticInputAction::Click { button, .. } => (
                    Some(pointer_positions.next()?),
                    tessera_shell::component::AgentInputKind::Click { button },
                ),
                SyntheticInputAction::Scroll { dx, dy, .. } => (
                    Some(pointer_positions.next()?),
                    tessera_shell::component::AgentInputKind::Scroll { dx, dy },
                ),
                SyntheticInputAction::KeyPress { code } => (
                    None,
                    tessera_shell::component::AgentInputKind::Keyboard {
                        key_name: Some(tessera_primitives::input::evdev_key_name(code).to_owned()),
                    },
                ),
                SyntheticInputAction::PointerButton {
                    position,
                    button,
                    state,
                } => (
                    position.and_then(|_| pointer_positions.next()),
                    tessera_shell::component::AgentInputKind::PointerButton { button, state },
                ),
                SyntheticInputAction::Key { code, state } => (
                    None,
                    tessera_shell::component::AgentInputKind::Key {
                        key_name: tessera_primitives::input::evdev_key_name(code).to_owned(),
                        state,
                    },
                ),
            };
            *sequence = sequence.saturating_add(1);
            Some(tessera_shell::component::AgentActivity {
                sequence: *sequence,
                interaction_domain,
                interaction_domain_label: interaction_domain_label.to_owned(),
                window,
                position,
                kind,
                cursor_shape,
            })
        })
        .collect()
}

impl CompositorRuntime<'_> {
    /// Snapshot the physical-seat cursor state at the current logical
    /// position. Screenshot requests carry this value through to readback so
    /// later pointer motion cannot change the cursor that is saved.
    pub(super) fn capture_cursor_state(&self) -> CaptureCursorState {
        Self::capture_cursor_state_parts(
            self.input_acc.cursor,
            self.input_acc.display_size,
            self.server,
            &self.shell,
        )
    }

    pub(super) fn capture_cursor_state_parts(
        position: (f32, f32),
        display_size: (f32, f32),
        server: &tessera_wayland::Server,
        shell: &tessera_shell::Shell,
    ) -> CaptureCursorState {
        let chrome_cursor = (!server.session_locked())
            .then(|| shell.cursor_shape_at(position.0, position.1, display_size))
            .flatten();
        let compositor_cursor = server.compositor_cursor_shape();
        let owned_cursor = if server.interactive().is_some() {
            compositor_cursor
        } else {
            chrome_cursor
                .map(|shape| shape as u32)
                .or(compositor_cursor)
        };
        let hidden = owned_cursor.is_none() && server.cursor_hidden();
        CaptureCursorState {
            position,
            shape: owned_cursor.unwrap_or_else(|| server.cursor_shape().max(1)),
            hidden,
            client_surface: hidden && server.client_cursor_surface_active(),
        }
    }

    fn capture_cursor_state_at(&self, position: (f32, f32)) -> CaptureCursorState {
        Self::capture_cursor_state_parts(
            position,
            self.input_acc.display_size,
            self.server,
            &self.shell,
        )
    }

    /// Claim a compositor-owned touchpad swipe per the active gesture map
    /// (ADR-0080, ADR-0082). Returns true when the event is consumed here
    /// and must not be forwarded to client pointer-gesture objects. A swipe
    /// whose finger count has any binding is claimed for its whole duration;
    /// the axis latches once either accumulator crosses `AXIS_LOCK_PX`, and
    /// the bound action then fires one step per `STEP_PX` of travel. Which
    /// action listens on which (fingers, axis) is configuration, not code —
    /// see `tessera_desktop::gesture`.
    fn claim_swipe(&mut self, event: &tessera_primitives::input::PointerGestureEvent) -> bool {
        use tessera_desktop::gesture::GestureAction;
        use tessera_desktop::gesture::GestureAxis;
        use tessera_primitives::input::PointerGestureEvent as G;
        const AXIS_LOCK_PX: f32 = 30.0;
        const STEP_PX: f32 = 120.0;
        if self.server.session_locked() {
            // Never run gestures on a locked session; drop the state of any
            // swipe the lock interrupted so the next one starts clean.
            // `process_input` already finishes any active switcher.
            if self.swipe.take().is_some_and(|s| s.vista_origin.is_some()) {
                self.shell.vista_swipe(None);
                if self.shell.vista_active() {
                    self.shell.toggle_vista();
                }
            }
            return false;
        }
        match *event {
            G::SwipeBegin { fingers, .. } => {
                if let Some(previous) = self.swipe.take() {
                    self.finish_vista_swipe(&previous, true);
                }
                let Ok(fingers) = u8::try_from(fingers) else {
                    return false;
                };
                if !self.gesture_map.claims(fingers) {
                    return false;
                }
                self.swipe = Some(SwipeState {
                    fingers,
                    ..SwipeState::default()
                });
                true
            }
            G::SwipeUpdate { dx, dy, .. } => {
                let Some(swipe) = self.swipe.as_mut() else {
                    return false;
                };
                swipe.dx += dx;
                swipe.dy += dy;
                if swipe.axis.is_none()
                    && (swipe.dx.abs() >= AXIS_LOCK_PX || swipe.dy.abs() >= AXIS_LOCK_PX)
                {
                    swipe.axis = Some(if swipe.dx.abs() >= swipe.dy.abs() {
                        GestureAxis::Horizontal
                    } else {
                        GestureAxis::Vertical
                    });
                }
                let Some(axis) = swipe.axis else {
                    return true;
                };
                let Some(action) = self.gesture_map.lookup(swipe.fingers, axis) else {
                    // Claimed finger count with no binding on this axis:
                    // consume without acting.
                    return true;
                };
                match action {
                    GestureAction::None => {}
                    GestureAction::WorkspaceSwitch => {
                        // Swipe left = next workspace, right = previous. Fast
                        // swipes can fire several steps in one update.
                        let mut steps = 0i32;
                        while swipe.dx <= -STEP_PX {
                            steps += 1;
                            swipe.dx += STEP_PX;
                        }
                        while swipe.dx >= STEP_PX {
                            steps -= 1;
                            swipe.dx -= STEP_PX;
                        }
                        let ts = self.start.elapsed().as_millis() as u64;
                        for _ in 0..steps.unsigned_abs() {
                            let dir = if steps > 0 {
                                tessera_desktop::workspace::Switch::Next
                            } else {
                                tessera_desktop::workspace::Switch::Prev
                            };
                            apply_command_and_journal(
                                self.server,
                                &self.notif_queue,
                                &mut self.quit_requested,
                                tessera_protocol::Command::SwitchWorkspace { dir },
                                &self.ipc,
                                &self.journal,
                                ts,
                                tessera_protocol::Origin::Gesture,
                            );
                        }
                    }
                    GestureAction::WindowCycle => {
                        // Swipe up = next window, down = previous; the
                        // switcher stays open until SwipeEnd.
                        let mut steps = 0i32;
                        while swipe.dy <= -STEP_PX {
                            steps += 1;
                            swipe.dy += STEP_PX;
                        }
                        while swipe.dy >= STEP_PX {
                            steps -= 1;
                            swipe.dy -= STEP_PX;
                        }
                        if steps != 0 {
                            if !swipe.switcher && self.server.start_window_switcher() {
                                swipe.switcher = true;
                                self.shell.start_window_switcher();
                            } else if swipe.switcher && !self.server.start_window_switcher() {
                                swipe.switcher = false;
                                self.shell.finish_window_switcher();
                            }
                        }
                        let ts = self.start.elapsed().as_millis() as u64;
                        for _ in 0..steps.unsigned_abs() {
                            apply_command_and_journal(
                                self.server,
                                &self.notif_queue,
                                &mut self.quit_requested,
                                tessera_protocol::Command::Cycle { forward: steps > 0 },
                                &self.ipc,
                                &self.journal,
                                ts,
                                tessera_protocol::Origin::Gesture,
                            );
                        }
                    }
                    GestureAction::ControlCenter => {
                        // Down opens the sheet, up closes it; fires at most
                        // once per gesture so a long swipe cannot oscillate
                        // the sheet (ADR-0080).
                        if !swipe.control_center_fired && swipe.dy.abs() > STEP_PX {
                            if swipe.dy > 0.0 {
                                shell_client::present_shell_surface(
                                    &mut self.shell,
                                    self.server,
                                    tessera_wayland::ShellSurface::ControlCenter,
                                    tessera_wayland::ShellPresentMode::Open,
                                );
                            } else {
                                shell_client::close_sheets(self.server);
                            }
                            swipe.control_center_fired = true;
                            let _ = self.probes.status_refresh_tx.try_send(());
                        }
                    }
                    GestureAction::Vista => {
                        if swipe.vista_origin.is_none() {
                            let open = self.shell.vista_active();
                            if (open && swipe.dy <= 0.0) || (!open && swipe.dy >= 0.0) {
                                return true;
                            }
                            swipe.vista_origin = Some(open);
                            if !open {
                                shell_client::toggle_vista(&mut self.shell, self.server);
                            }
                        }
                        // The shell owns the in-flight reveal. Send signed
                        // travel, independent of the intended modal endpoint.
                        self.shell.vista_swipe(Some(-swipe.dy / VISTA_TRAVEL));
                    }
                }
                true
            }
            G::SwipeEnd { cancelled, .. } => {
                let Some(swipe) = self.swipe.take() else {
                    return false;
                };
                self.finish_vista_swipe(&swipe, cancelled);
                if swipe.switcher {
                    self.shell.finish_window_switcher();
                    self.server.finish_window_switcher();
                }
                true
            }
            _ => self.swipe.is_some(),
        }
    }

    fn finish_vista_swipe(&mut self, swipe: &SwipeState, cancelled: bool) {
        if let Some(origin) = swipe.vista_origin {
            self.shell.vista_swipe(None);
            if self.shell.vista_active() && !vista_swipe_destination(origin, swipe.dy, cancelled) {
                self.shell.toggle_vista();
            }
        }
    }

    fn dispatch_keybinding(&mut self, invocation: KeybindingInvocation, session_locked: bool) {
        use tessera_desktop::keybind::Action;

        let KeybindingInvocation {
            action,
            cursor,
            super_held,
        } = invocation;
        let ts = self.start.elapsed().as_millis() as u64;
        let origin = tessera_protocol::Origin::Keybinding;
        match action {
            Action::TogglePivot => shell_client::present_shell_surface(
                &mut self.shell,
                self.server,
                tessera_wayland::ShellSurface::Pivot,
                tessera_wayland::ShellPresentMode::Toggle,
            ),
            Action::ToggleVista => shell_client::toggle_vista(&mut self.shell, self.server),
            Action::ToggleNotifications => shell_client::present_shell_surface(
                &mut self.shell,
                self.server,
                tessera_wayland::ShellSurface::Notifications,
                tessera_wayland::ShellPresentMode::Toggle,
            ),
            Action::ToggleControlCenter => {
                shell_client::present_shell_surface(
                    &mut self.shell,
                    self.server,
                    tessera_wayland::ShellSurface::ControlCenter,
                    tessera_wayland::ShellPresentMode::Toggle,
                );
                // The picker's fidelity is bounded by the probe cadence: the
                // output inventory comes from the forked pass, which otherwise
                // runs every 30 s. Wireless state is reconciled every tick, so
                // without this a headset connected a second before the panel
                // opened would be missing from the list while its Wi-Fi
                // counterpart was already current. The panel may be opening,
                // and that is the one moment the user is looking at that list
                // (ADR-0215).
                let _ = self.probes.status_refresh_tx.try_send(());
            }
            Action::CloseFocused => {
                if let Some(id) = self.server.focused_toplevel_id() {
                    let cmd = tessera_protocol::Command::Close { id };
                    apply_command_and_journal(
                        self.server,
                        &self.notif_queue,
                        &mut self.quit_requested,
                        cmd,
                        &self.ipc,
                        &self.journal,
                        ts,
                        origin,
                    );
                }
            }
            Action::CycleFocus => {
                if super_held {
                    if self.server.start_window_switcher() {
                        self.shell.start_window_switcher();
                    } else if self.shell.window_switcher_active() {
                        self.shell.finish_window_switcher();
                    }
                }
                let cmd = tessera_protocol::Command::Cycle { forward: true };
                apply_command_and_journal(
                    self.server,
                    &self.notif_queue,
                    &mut self.quit_requested,
                    cmd,
                    &self.ipc,
                    &self.journal,
                    ts,
                    origin,
                );
            }
            Action::CycleFocusBack => {
                if super_held {
                    if self.server.start_window_switcher() {
                        self.shell.start_window_switcher();
                    } else if self.shell.window_switcher_active() {
                        self.shell.finish_window_switcher();
                    }
                }
                let cmd = tessera_protocol::Command::Cycle { forward: false };
                apply_command_and_journal(
                    self.server,
                    &self.notif_queue,
                    &mut self.quit_requested,
                    cmd,
                    &self.ipc,
                    &self.journal,
                    ts,
                    origin,
                );
            }
            Action::WorkspaceNext => {
                let cmd = tessera_protocol::Command::SwitchWorkspace {
                    dir: tessera_desktop::workspace::Switch::Next,
                };
                apply_command_and_journal(
                    self.server,
                    &self.notif_queue,
                    &mut self.quit_requested,
                    cmd,
                    &self.ipc,
                    &self.journal,
                    ts,
                    origin,
                );
            }
            Action::WorkspacePrev => {
                let cmd = tessera_protocol::Command::SwitchWorkspace {
                    dir: tessera_desktop::workspace::Switch::Prev,
                };
                apply_command_and_journal(
                    self.server,
                    &self.notif_queue,
                    &mut self.quit_requested,
                    cmd,
                    &self.ipc,
                    &self.journal,
                    ts,
                    origin,
                );
            }
            Action::ToggleFullscreen => {
                if let Some(id) = self.server.focused_toplevel_id() {
                    let cmd = tessera_protocol::Command::SetFullscreen {
                        id,
                        fullscreen: !self.server.toplevel_fullscreen(id),
                    };
                    apply_command_and_journal(
                        self.server,
                        &self.notif_queue,
                        &mut self.quit_requested,
                        cmd,
                        &self.ipc,
                        &self.journal,
                        ts,
                        origin,
                    );
                }
            }
            Action::ToggleAlwaysOnTop => {
                if let Some(id) = self.server.focused_toplevel_id() {
                    let cmd = tessera_protocol::Command::SetAlwaysOnTop {
                        id,
                        on_top: !self.server.toplevel_always_on_top(id),
                    };
                    apply_command_and_journal(
                        self.server,
                        &self.notif_queue,
                        &mut self.quit_requested,
                        cmd,
                        &self.ipc,
                        &self.journal,
                        ts,
                        origin,
                    );
                }
            }
            Action::ToggleSkylight => {
                self.server
                    .send_shell_command(&tessera_wayland::ShellCommand::Present {
                        surface: tessera_wayland::ShellSurface::Skylight,
                        mode: tessera_wayland::ShellPresentMode::Toggle,
                    });
                let _ = self.probes.status_refresh_tx.try_send(());
            }
            Action::Lock => self.idle_process.lock_now(),
            Action::Quit => {
                let cmd = tessera_protocol::Command::Quit;
                apply_command_and_journal(
                    self.server,
                    &self.notif_queue,
                    &mut self.quit_requested,
                    cmd,
                    &self.ipc,
                    &self.journal,
                    ts,
                    origin,
                );
            }
            Action::Screenshot => {
                // Refuse to open the selector while locked or inactive; the
                // selector itself also suppresses confirmation in those
                // states, but this avoids the modal entirely.
                if session_locked || !self.host.is_active() {
                    log::debug!("screenshot: suppressed while locked or inactive");
                    return;
                }
                if self.shell.screenshot_active() {
                    // Print toggles the selector closed again.
                    self.shell.start_screenshot();
                } else {
                    // Open through the freeze session: the next frame
                    // snapshots the whole trigger frame (chrome included)
                    // and the selector opens on top of it.
                    let cursor = self.capture_cursor_state_at(cursor);
                    self.capture.screenshot_freeze.request_open(Some(cursor));
                }
            }
            Action::ToggleAnnotation => {
                if session_locked || !self.host.is_active() {
                    return;
                }
                self.shell.toggle_annotation();
            }
            Action::ClearAnnotation => {
                if session_locked || !self.host.is_active() {
                    return;
                }
                self.shell.clear_annotation();
            }
            Action::DestroyAnnotation => {
                self.shell.destroy_annotation();
            }
        }
    }

    fn flush_physical_input_segment(
        &mut self,
        forwarded: &mut Vec<tessera_primitives::input::InputEvent>,
        forwarded_keys: &mut Vec<Option<tessera_wayland::PreparedKeyboardEvent>>,
        candidates: &mut Vec<KeybindingInvocation>,
        session_locked: bool,
    ) {
        if forwarded.is_empty() {
            debug_assert!(forwarded_keys.is_empty());
            debug_assert!(candidates.is_empty());
            return;
        }

        let actions = self
            .server
            .forward_prepared_input(forwarded, forwarded_keys, &self.keymap);
        let fallback_super_held = self
            .server
            .depressed_modifiers()
            .has(tessera_primitives::input::Mods::SUPER);
        let mut candidate_at = 0;
        for action in actions {
            let invocation = candidates[candidate_at..]
                .iter()
                .position(|candidate| candidate.action == action)
                .map(|offset| {
                    candidate_at += offset + 1;
                    candidates[candidate_at - 1]
                })
                .unwrap_or(KeybindingInvocation {
                    action,
                    cursor: self.input_acc.cursor,
                    super_held: fallback_super_held,
                });
            self.dispatch_keybinding(invocation, session_locked);
        }
        forwarded.clear();
        forwarded_keys.clear();
        candidates.clear();
    }

    fn finish_keyboard_switcher_if_released(&mut self, super_held: bool) {
        // Swipe-driven switching has no held modifier and commits on
        // SwipeEnd instead.
        if self.swipe.as_ref().is_none_or(|swipe| !swipe.switcher)
            && (self.shell.window_switcher_active() || self.server.window_switcher_active())
            && !super_held
        {
            self.shell.finish_window_switcher();
            self.server.finish_window_switcher();
        }
    }

    pub(super) fn process_input(
        &mut self,
        work: IterationWork,
    ) -> Result<FrameState, Box<dyn std::error::Error>> {
        let IterationWork {
            events,
            text,
            gestures,
            pending_synthetic_input,
        } = work;
        // Process client protocol traffic.
        self.server.dispatch();
        let session_locked = self.server.session_locked();
        if session_locked {
            self.shell.finish_window_switcher();
            self.server.cancel_window_switcher();
        }
        self.dispatch_interaction_domain_damage();
        let events::PhysicalInputOutcome {
            mut input,
            mut had_input,
            mut non_cursor_input,
            pointer_motion_only,
            pointer_before,
            shell_scroll,
            shell_scroll_pixels,
        } = self.dispatch_physical_input(events, text, gestures, session_locked);
        self.apply_pending_synthetic_input(
            pending_synthetic_input,
            session_locked,
            &mut input,
            shell_scroll,
            shell_scroll_pixels,
            &mut had_input,
            &mut non_cursor_input,
        );
        let cursor::CursorOutcome {
            cursor_hidden,
            cursor_shape,
            cursor_fast_path,
        } = self.reconcile_resize_and_cursor(
            session_locked,
            &mut had_input,
            non_cursor_input,
            pointer_motion_only,
            pointer_before,
            &mut input,
        )?;
        // Reconcile maximized and fullscreen toplevels against each output's
        // chrome-aware work area (inset by the dock's reserved edges) and
        // record the primary work area for subsequent placement.
        let work_area = self
            .work_area_reserved()
            .inset(self.server.output_logical_rect());
        self.server.reconcile_maximized_and_fullscreen(work_area);

        self.drain_queued_captures();
        Ok(FrameState {
            input,
            session_locked,
            cursor_hidden,
            cursor_shape,
            had_input,
            input_pointer_only: pointer_motion_only && !non_cursor_input,
            cursor_fast_path,
        })
    }

    /// Reclaim every non-human interaction group back to the physical human
    /// Interaction Domain (ADR-0299). Runs on the compositor main loop before
    /// any queued Actor input can dispatch, discards all outstanding
    /// observations, invalidates capture security context, and works even when
    /// the ordinary Shell process is stalled or disconnected.
    pub(super) fn reclaim_all_delegated_groups(&mut self) {
        let snapshot = self.server.interaction_domain_snapshot();
        let mutations = snapshot.reclaim_mutations();
        if mutations.is_empty() {
            return;
        }
        let action = tessera_protocol::InteractionDomainAction::Transact {
            expected_revision: Some(snapshot.revision),
            mutations,
        };
        let before_revision = snapshot.revision;
        match apply_interaction_domain_action(self.server, None, action.clone()) {
            Ok(_) => {
                self.interaction_domains.observations.discard_all();
                self.live
                    .cancel_all_actor_waiters("Interaction Domain reclaimed by physical user");
                self.capture.capture_worker.invalidate_security_context();
                if let Some(pending) = self
                    .interaction_domains
                    .pending_interaction_domain_capture
                    .take()
                {
                    refuse_capture_target(
                        &self.capture.capture_worker,
                        CaptureTarget::InteractionDomainReply {
                            context: pending.context,
                            reply: pending.reply,
                        },
                        "Interaction Domain reclaimed by physical user".into(),
                        &self.journal,
                        &self.ipc,
                    );
                }
                let updated = self.server.interaction_domain_snapshot();
                self.interaction_domains.last_interaction_domain_revision = Some(updated.revision);
                self.live.set_interaction_domains(updated.clone());
                self.shell.set_interaction_domains(updated.clone());
                journal_mutation_effect_and_broadcast(
                    &self.journal,
                    &self.ipc,
                    self.start.elapsed().as_millis() as u64,
                    tessera_protocol::Origin::Chrome,
                    tessera_protocol::JournalMutation::InteractionDomain {
                        action,
                        before_revision,
                        after_revision: updated.revision,
                    },
                    tessera_protocol::Effect::Applied,
                );
                if let Some(ipc) = &self.ipc {
                    ipc.broadcast(tessera_protocol::Event::InteractionDomainsChanged {
                        revision: updated.revision,
                    });
                }
                log::info!(
                    "physical reclaim gesture returned all delegated groups to human domain (r{})",
                    updated.revision
                );
            }
            Err(error) => {
                log::warn!("physical reclaim gesture failed: {error}");
            }
        }
    }
}

/// Whether a `take_resize()` notification requires forcing a full redraw and
/// resetting the cached cursor presentation baseline.
///
/// Mirror hotplug/unplug keeps the union desktop size unchanged (for example
/// `3072x1920` for `eDP-1` alone and for `eDP-1` + `HDMI-A-1` mirror), yet
/// switches between hardware and software cursor rendering. A pure refresh-rate
/// update (`wl_output.mode` on `NestedHost`) keeps the same physical output
/// layout and returns `false` so its damage history stays intact.
fn resize_requires_redraw_and_cursor_reset(
    size_changed: bool,
    needs_recreate: bool,
    previous_outputs: &[tessera_desktop::output::OutputInfo],
    next_outputs: &[tessera_desktop::output::OutputInfo],
) -> bool {
    if size_changed || needs_recreate {
        return true;
    }
    fn topology_key(
        outputs: &[tessera_desktop::output::OutputInfo],
    ) -> Vec<(&str, &tessera_desktop::output::OutputRole, i32, i32)> {
        outputs
            .iter()
            .filter(|output| output.kind.is_physical())
            .map(|output| {
                (
                    output.connector.as_str(),
                    &output.role,
                    output.geometry.mode.width,
                    output.geometry.mode.height,
                )
            })
            .collect()
    }
    topology_key(previous_outputs) != topology_key(next_outputs)
}

#[cfg(test)]
mod tests;
