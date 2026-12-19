use super::*;

impl CompositorRuntime<'_> {
    pub(super) fn apply_pending_synthetic_input(
        &mut self,
        pending_synthetic_input: Vec<(tessera_protocol::Command, u64, tessera_protocol::Origin)>,
        session_locked: bool,
        input: &mut tessera_shell::component::Input,
        shell_scroll: (f32, f32),
        shell_scroll_pixels: (f32, f32),
        had_input: &mut bool,
        non_cursor_input: &mut bool,
    ) {
        let mut had_input_local = *had_input;
        let mut non_cursor_input_local = *non_cursor_input;
        // Apply scoped synthetic actions only after physical input has updated
        // xkb modifier state. The target-local batch was authorized on the IPC
        // thread; this main-loop pass validates live geometry, z-order, and
        // shell occlusion before sending any event.
        had_input_local |= !pending_synthetic_input.is_empty();
        non_cursor_input_local |= !pending_synthetic_input.is_empty();
        for (cmd, ts, origin) in pending_synthetic_input {
            let effect = match &cmd {
                tessera_protocol::Command::InjectInput { id, actions } => {
                    let prepared = self.server.prepare_synthetic_input(*id, actions);
                    if let Some(events) = prepared {
                        let has_key = events.iter().any(|event| {
                            matches!(event, tessera_primitives::input::InputEvent::Key { .. })
                        });
                        let blocked_by_chrome = (has_key && self.shell.captures_keyboard())
                            || events.iter().any(|event| {
                                matches!(
                                    *event,
                                    tessera_primitives::input::InputEvent::PointerMotion { x, y, .. }
                                        if self.shell.captures_pointer_at(
                                            x,
                                            y,
                                            self.input_acc.display_size
                                        )
                                )
                            });
                        if blocked_by_chrome {
                            tessera_protocol::Effect::Refused {
                                reason: "target is covered by compositor chrome".into(),
                            }
                        } else {
                            // Synthetic input addresses exactly the granted
                            // window (ADR-0103); the ADR-0148 modal redirect
                            // is user-activation only and must never deliver
                            // an agent's keystrokes to another client's
                            // prompter.
                            self.server.focus_surface_exact_for_synthetic_input(*id);
                            let no_bindings = tessera_desktop::keybind::Keymap::default();
                            let actions = self.server.forward_input(&events, &no_bindings);
                            debug_assert!(actions.is_empty());
                            if events.iter().any(|event| {
                                matches!(
                                    event,
                                    tessera_primitives::input::InputEvent::PointerMotion { .. }
                                )
                            }) {
                                self.synthetic_pointer_active = true;
                                self.chrome_pointer_captured = false;
                            }
                            tessera_protocol::Effect::Applied
                        }
                    } else {
                        tessera_protocol::Effect::Refused {
                            reason: "invalid, hidden, stale, or occluded target".into(),
                        }
                    }
                }
                tessera_protocol::Command::InjectOutputInput { connector, actions } => {
                    let prepared = self
                        .server
                        .prepare_output_synthetic_input(connector, actions);
                    if let Some(events) = prepared {
                        let has_key = events.iter().any(|event| {
                            matches!(event, tessera_primitives::input::InputEvent::Key { .. })
                        });
                        let blocked_by_chrome = (has_key && self.shell.captures_keyboard())
                            || events.iter().any(|event| {
                                matches!(
                                    *event,
                                    tessera_primitives::input::InputEvent::PointerMotion { x, y, .. }
                                        if self.shell.captures_pointer_at(
                                            x,
                                            y,
                                            self.input_acc.display_size
                                        )
                                )
                            });
                        if blocked_by_chrome {
                            tessera_protocol::Effect::Refused {
                                reason: "target is covered by compositor chrome".into(),
                            }
                        } else {
                            let no_bindings = tessera_desktop::keybind::Keymap::default();
                            let actions = self.server.forward_input(&events, &no_bindings);
                            debug_assert!(actions.is_empty());
                            if let Some((x, y)) = events.iter().rev().find_map(|event| match *event
                            {
                                tessera_primitives::input::InputEvent::PointerMotion {
                                    x,
                                    y,
                                    ..
                                } => Some((x, y)),
                                _ => None,
                            }) {
                                self.input_acc.cursor = (x, y);
                                self.synthetic_pointer_active = true;
                                self.chrome_pointer_captured = false;
                            }
                            tessera_protocol::Effect::Applied
                        }
                    } else {
                        tessera_protocol::Effect::Refused {
                            reason: "invalid, out-of-bounds, or locked output target".into(),
                        }
                    }
                }
                _ => tessera_protocol::Effect::Refused {
                    reason: "unsupported synthetic input command".into(),
                },
            };
            journal_effect_and_broadcast(&self.journal, &self.ipc, ts, origin, cmd, effect);
        }
        if session_locked {
            // Keep compositor chrome inert while it is hidden beneath the
            // secure frame. Physical events have already reached the lock
            // client through the server path above.
            *input = tessera_shell::component::Input::default();
            input.set_display_size(self.input_acc.display_size.0, self.input_acc.display_size.1);
            input.set_cursor(-1.0, -1.0);
        } else {
            input.set_scroll(shell_scroll.0, shell_scroll.1);
            input.set_scroll_pixels(shell_scroll_pixels.0, shell_scroll_pixels.1);
        }
        *had_input = had_input_local;
        *non_cursor_input = non_cursor_input_local;
    }
}
