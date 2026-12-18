//! User-consent interactive picking (ADR-0054).
//!
//! A `PickTarget` IPC request arrives on a connection thread, is forwarded
//! here like the stream/idle controls, and parks its reply channel while the
//! compositor freezes the screen and opens the matching selector chrome
//! (reusing the Print-key component). The user's confirm/cancel drains back
//! through the shell events and answers the parked request. One pick at a
//! time compositor-wide: the chrome is a single modal overlay.

use super::*;

/// Bounds the IPC handler's wait for a user pick. On expiry the handler
/// sends [`PickControl::Cancel`] so the picker chrome never lingers.
pub(super) const PICK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(300);

/// One control message from an IPC connection thread, applied on the main
/// loop. Mirrors the stream/idle-control request pattern.
pub(super) struct PickControlRequest {
    pub(super) conn_id: u64,
    pub(super) action: PickControl,
}

pub(super) enum PickControl {
    /// Open the picker for `kind`; the reply completes when the user
    /// confirms or cancels.
    Start {
        deadline: std::time::Instant,
        kind: tessera_protocol::PickKind,
        reply: std::sync::mpsc::Sender<Result<tessera_protocol::PickResult, String>>,
    },
    /// The IPC handler stopped waiting (interaction timeout): close the
    /// picker chrome if it is still open for this connection.
    Cancel,
}

/// A pick waiting for user interaction, owned by the main loop.
pub(super) struct PendingPick {
    pub(super) conn_id: u64,
    pub(super) kind: tessera_protocol::PickKind,
    pub(super) reply: std::sync::mpsc::Sender<Result<tessera_protocol::PickResult, String>>,
}

/// Map a frozen-frame IPC pick kind (`Region` or `Pixel`) onto the screenshot
/// selector's interaction mode.
pub(super) fn screenshot_picker_mode(
    kind: tessera_protocol::PickKind,
) -> Option<tessera_shell::component::PickerMode> {
    match kind {
        tessera_protocol::PickKind::Region => Some(tessera_shell::component::PickerMode::Region),
        tessera_protocol::PickKind::Pixel => Some(tessera_shell::component::PickerMode::Pixel),
        tessera_protocol::PickKind::Window
        | tessera_protocol::PickKind::Output
        | tessera_protocol::PickKind::Workspace => None,
    }
}

/// Map a live ScreenCast IPC pick kind (`Window`, `Output`, or `Workspace`)
/// onto Vista's live three-tier picking mode (no screen freeze).
pub(super) fn vista_pick_mode(
    kind: tessera_protocol::PickKind,
) -> Option<tessera_shell::component::VistaPickMode> {
    match kind {
        tessera_protocol::PickKind::Window => Some(tessera_shell::component::VistaPickMode::Window),
        tessera_protocol::PickKind::Output => Some(tessera_shell::component::VistaPickMode::Output),
        tessera_protocol::PickKind::Workspace => {
            Some(tessera_shell::component::VistaPickMode::Workspace)
        }
        tessera_protocol::PickKind::Region | tessera_protocol::PickKind::Pixel => None,
    }
}

impl CompositorRuntime<'_> {
    /// Apply pick controls from IPC connection threads. Frozen pixel picks
    /// (`Region`, `Pixel`) arm the freeze snapshot and open `ScreenshotSelector`
    /// once captured. ScreenCast target picks (`Window`, `Output`, `Workspace`)
    /// open live Vista immediately with zero screen freeze.
    pub(super) fn drain_pick_controls(&mut self) {
        for index in 0.. {
            let Some(request) = self.ingress.pick_rx.take(index) else {
                break;
            };
            match request.action {
                PickControl::Start {
                    deadline,
                    kind,
                    reply,
                } => {
                    if std::time::Instant::now() >= deadline {
                        let _ = reply.send(Err("prompt expired before it opened".to_owned()));
                        continue;
                    }
                    if self.protected_desktop() {
                        let _ =
                            reply.send(Err("another interactive pick is in progress".to_owned()));
                    } else if self.desktop_unavailable() {
                        let _ = reply.send(Err("session is locked or inactive".to_owned()));
                    } else {
                        self.prompts.pending_pick = Some(PendingPick {
                            conn_id: request.conn_id,
                            kind,
                            reply,
                        });
                        if let Some(mode) = vista_pick_mode(kind) {
                            self.shell.start_vista_pick(mode);
                            self.damage.mark_chrome_dirty();
                        } else {
                            self.prompts.pending_pick_open = Some(kind);
                            // Portal pixel/region pickers retain their cursor-free
                            // frozen capture contract.
                            self.capture.screenshot_freeze.request_open(None);
                        }
                    }
                }
                PickControl::Cancel => {
                    if self
                        .prompts
                        .pending_pick
                        .as_ref()
                        .is_some_and(|pick| pick.conn_id == request.conn_id)
                    {
                        self.abandon_pending_pick("interactive pick timed out");
                    }
                }
            }
        }
    }

    /// Answer the pending pick with an error and close its chrome, if any.
    /// Used by the timeout path, and by the session-lock path before the
    /// lock screen covers the picker.
    pub(super) fn abandon_pending_pick(&mut self, reason: &str) {
        if let Some(pick) = self.prompts.pending_pick.take() {
            let _ = pick.reply.send(Err(reason.to_owned()));
        }
        self.prompts.pending_pick_open = None;
        if self.capture.screenshot_freeze.armed {
            self.capture.screenshot_freeze.disarm();
            self.shell.set_screenshot_freeze(false);
            self.damage.force_full_redraw = true;
            self.invalidate_all_surface_damage();
        }
        self.shell.cancel_pick();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pick_kinds_route_to_screenshot_or_vista() {
        assert_eq!(
            screenshot_picker_mode(tessera_protocol::PickKind::Region),
            Some(tessera_shell::component::PickerMode::Region)
        );
        assert_eq!(
            screenshot_picker_mode(tessera_protocol::PickKind::Pixel),
            Some(tessera_shell::component::PickerMode::Pixel)
        );
        assert_eq!(
            vista_pick_mode(tessera_protocol::PickKind::Window),
            Some(tessera_shell::component::VistaPickMode::Window)
        );
        assert_eq!(
            vista_pick_mode(tessera_protocol::PickKind::Output),
            Some(tessera_shell::component::VistaPickMode::Output)
        );
        assert_eq!(
            vista_pick_mode(tessera_protocol::PickKind::Workspace),
            Some(tessera_shell::component::VistaPickMode::Workspace)
        );
    }
}
