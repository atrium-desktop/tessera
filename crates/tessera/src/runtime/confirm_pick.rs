//! User-consent yes/no confirmation (portal consent dialogs: Account,
//! Access, DynamicLauncher).
//!
//! Modeled on the other picks (`app_pick.rs`): a `PickConfirm` IPC request
//! arrives on a connection thread, is forwarded here, and parks its reply
//! channel while the compositor opens the confirmation chrome immediately —
//! ordinary modal chrome over the live scene that captures no screen
//! content. One interactive pick at a time compositor-wide, shared with the
//! other picks: all are single modal overlays.

use super::*;

/// One control message from an IPC connection thread, applied on the main
/// loop. Mirrors [`AppPickControlRequest`].
pub(super) struct ConfirmPickControlRequest {
    pub(super) conn_id: u64,
    pub(super) action: ConfirmPickControl,
}

type ConfirmReply =
    std::sync::mpsc::Sender<Result<(tessera_shell::component::ConfirmAnswer, u64), String>>;

pub(super) enum ConfirmPickControl {
    /// Open the dialog; the reply completes when the user confirms or
    /// cancels.
    Start {
        deadline: std::time::Instant,
        title: String,
        body: String,
        accept_label: Option<String>,
        remember_label: Option<String>,
        style: tessera_shell::component::ConfirmPickStyle,
        reply: ConfirmReply,
    },
    /// The IPC handler stopped waiting (interaction timeout): close the
    /// dialog if it is still open for this connection.
    Cancel,
}

/// A confirmation waiting for user interaction, owned by the main loop.
pub(super) enum PendingConfirmPick {
    Ipc { conn_id: u64, reply: ConfirmReply },
    System(tessera_desktop::system::SystemAction),
}

impl PendingConfirmPick {
    pub(super) fn resolve(
        self,
        answer: tessera_shell::component::ConfirmAnswer,
        epoch: u64,
    ) -> Option<tessera_desktop::system::SystemAction> {
        match self {
            Self::Ipc { reply, .. } => {
                let _ = reply.send(Ok((answer, epoch)));
                None
            }
            Self::System(action) => {
                (answer == tessera_shell::component::ConfirmAnswer::Confirmed).then_some(action)
            }
        }
    }
}

impl CompositorRuntime<'_> {
    /// Apply confirmation controls from IPC connection threads. Like the
    /// other picks there is no freeze to arm: the dialog opens over the
    /// live scene as soon as the request is accepted.
    pub(super) fn drain_confirm_pick_controls(&mut self) {
        for index in 0.. {
            let Some(request) = self.ingress.confirm_pick_rx.take(index) else {
                break;
            };
            match request.action {
                ConfirmPickControl::Start {
                    deadline,
                    title,
                    body,
                    accept_label,
                    remember_label,
                    style,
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
                        self.prompts.pending_confirm_pick = Some(PendingConfirmPick::Ipc {
                            conn_id: request.conn_id,
                            reply,
                        });
                        self.shell.start_confirm_pick(
                            tessera_shell::component::ConfirmPickParams {
                                title,
                                body,
                                accept_label,
                                remember_label,
                                style,
                            },
                        );
                    }
                }
                ConfirmPickControl::Cancel => {
                    if self
                        .prompts
                        .pending_confirm_pick
                        .as_ref()
                        .is_some_and(|pick| matches!(pick, PendingConfirmPick::Ipc {conn_id, ..} if *conn_id == request.conn_id))
                    {
                        self.abandon_pending_confirm_pick("confirmation timed out");
                    }
                }
            }
        }
    }

    /// Answer the pending confirmation with an error and close its chrome,
    /// if any. Used by the timeout path, and by the session-lock path
    /// before the lock screen covers the dialog.
    pub(super) fn abandon_pending_confirm_pick(&mut self, reason: &str) {
        if let Some(PendingConfirmPick::Ipc { reply, .. }) =
            self.prompts.pending_confirm_pick.take()
        {
            let _ = reply.send(Err(reason.to_owned()));
        }
        self.shell.cancel_confirm_pick();
    }

    /// Park a destructive session action behind the system-level
    /// confirmation dialog. The chrome has exactly one answer recipient.
    fn request_system_action_confirmation(
        &mut self,
        action: tessera_desktop::system::SystemAction,
    ) {
        use tessera_desktop::system::SystemAction;
        if self.desktop_unavailable() {
            // Locked/inactive sessions never open consent chrome; the
            // request simply dies here.
            return;
        }
        let (title, body) = match action {
            SystemAction::Reboot => ("Restart?", "The session ends and the computer restarts."),
            SystemAction::Suspend => ("Suspend?", "The computer sleeps until you wake it."),
            _ => (
                "Power off?",
                "The session ends and the computer powers off.",
            ),
        };
        self.prompts.pending_confirm_pick = Some(PendingConfirmPick::System(action));
        self.shell
            .start_confirm_pick(tessera_shell::component::ConfirmPickParams {
                title: title.to_owned(),
                body: body.to_owned(),
                accept_label: None,
                remember_label: None,
                style: tessera_shell::component::ConfirmPickStyle::YesNo,
            });
    }

    /// Destructive session actions queued by chrome during the last frame,
    /// each opening the system-level confirmation dialog. Only one dialog
    /// exists at a time; later requests in the same batch drop while one
    /// is pending, matching the picks' single-modal rule. The consent
    /// dialog is exclusive chrome, so an open Control Center closes first —
    /// exactly like the battery alert taking over the band.
    pub(super) fn drain_system_confirm_requests(&mut self) {
        let requests = std::mem::take(&mut self.prompts.system_confirm_requests);
        if requests.is_empty() || self.protected_desktop() {
            return;
        }
        shell_client::close_sheets(self.server);
        if let Some(action) = requests.into_iter().next() {
            self.request_system_action_confirmation(action);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::PendingConfirmPick;
    use tessera_desktop::system::SystemAction;
    use tessera_shell::component::ConfirmAnswer;

    #[test]
    fn only_a_system_confirmation_can_release_a_power_action() {
        let (reply, rx) = std::sync::mpsc::channel();
        let ipc = PendingConfirmPick::Ipc { conn_id: 9, reply };
        assert!(ipc.resolve(ConfirmAnswer::Confirmed, 34).is_none());
        assert_eq!(rx.recv().unwrap().unwrap(), (ConfirmAnswer::Confirmed, 34));
        for answer in [
            ConfirmAnswer::AllowOnce,
            ConfirmAnswer::AllowSession,
            ConfirmAnswer::AllowAlways,
            ConfirmAnswer::Cancelled,
        ] {
            assert!(
                PendingConfirmPick::System(SystemAction::PowerOff)
                    .resolve(answer, 35)
                    .is_none()
            );
        }
        assert!(matches!(
            PendingConfirmPick::System(SystemAction::Suspend).resolve(ConfirmAnswer::Confirmed, 36),
            Some(SystemAction::Suspend)
        ));
    }
}
