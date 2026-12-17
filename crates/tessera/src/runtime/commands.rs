use super::*;

/// Direct swapchain composition. A model wallpaper inserts one depth-tested
/// pass between the 2D background and client canvas draws.
#[derive(Clone, Copy)]
pub(super) struct RenderGeometry {
    pub(super) logical_size: (u32, u32),
    pub(super) scale: f32,
}

/// How an active hardware overlay or underlay modifies Primary composition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OffloadedSceneLayer {
    /// Topmost opaque window excluded from Primary (outer shadow stays, ADR-0269).
    OverlayWindow(tessera_desktop::window::WindowId),
    /// Subsurface cleared to transparent `(0, 0, 0, 0)` at its z-order so the
    /// underlay plane beneath Primary shows through (ADR-0277).
    UnderlayHole(usize),
}

impl OffloadedSceneLayer {
    pub(super) fn from_placement(
        placement: &tessera_composite::presentation::AuxPlanePlacement,
    ) -> Self {
        match placement.role {
            tessera_composite::presentation::AuxPlaneRole::BelowPrimary => {
                Self::UnderlayHole(placement.surface_id)
            }
            tessera_composite::presentation::AuxPlaneRole::AbovePrimary => {
                Self::OverlayWindow(placement.window)
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_direct_desktop_scene(
    canvas: &optics_gfx::CanvasCommands<'_>,
    device: &optics_gfx::Device,
    renderer: &mut tessera_composite::Renderer,
    server: &tessera_wayland::Server,
    wallpaper: Option<&wallpaper::Wallpaper>,
    windows: &[tessera_desktop::window::Window],
    all_windows: &[tessera_desktop::window::Window],
    geometry: RenderGeometry,
    overview: bool,
    overview_progress: f32,
    overview_layout: Option<&tessera_shell::layout::overview::OverviewLayout>,
    window_switcher: Option<&tessera_shell::component::WindowSwitcherPresentation>,
    scheme: tessera_desktop::settings::ColorScheme,
    shadow_style: tessera_desktop::window::WindowShadowStyle,
    offloaded_layer: Option<OffloadedSceneLayer>,
    precomputed: Option<&PreparedDesktopFrames<'_>>,
) -> Result<(), optics_gfx::Error> {
    let RenderGeometry {
        logical_size,
        scale,
    } = geometry;
    if overview {
        draw_overview_scene(
            canvas,
            device,
            renderer,
            server,
            wallpaper,
            windows,
            all_windows,
            logical_size,
            scale,
            scheme,
            overview_progress,
            overview_layout,
        );
    } else {
        draw_client_scene(
            canvas,
            device,
            renderer,
            server,
            windows,
            scale,
            window_switcher.is_some(),
            shadow_style,
            offloaded_layer,
            precomputed,
        );
        if let Some(presentation) = window_switcher {
            draw_window_switcher_scrim(canvas, logical_size, scale, presentation, scheme);
        }
    }
    Ok(())
}

pub(super) fn physical_window_target(
    cmd: &tessera_protocol::Command,
) -> Option<tessera_desktop::window::WindowId> {
    use tessera_protocol::Command;
    match cmd {
        Command::Focus { id, .. }
        | Command::Minimize { id }
        | Command::SetMaximized { id, .. }
        | Command::SetFullscreen { id, .. }
        | Command::SetAlwaysOnTop { id, .. }
        | Command::Close { id }
        | Command::Move { id }
        | Command::SetWindowGeometry { id, .. } => Some(*id),
        Command::MoveToWorkspace { window, .. } => Some(*window),
        _ => None,
    }
}

/// Dispatch an [`tessera_protocol::Command`] to the server and side-effect targets. Extracted
/// from the three mutation sources (IPC, keybindings, chrome) so both the
/// physical-seat authority check and journal chokepoint (ADR-0033) are shared.
pub(super) fn apply_command(
    server: &mut tessera_wayland::Server,
    notif_queue: &std::sync::Arc<std::sync::Mutex<tessera_desktop::notify::NotificationQueue>>,
    quit: &mut bool,
    cmd: &tessera_protocol::Command,
    ipc: &Option<tessera_ipc::Server>,
    ts_mono_ms: u64,
) -> Result<(), String> {
    if physical_window_target(cmd).is_some_and(|window| !server.human_controls_window(window)) {
        return Err("physical seat has observation-only authority for this window".into());
    }

    use tessera_protocol::Command;
    match cmd {
        Command::Focus { id, reveal } => server.focus_surface_by_id_reveal(*id, *reveal),
        Command::Minimize { id } => server.minimize_toplevel(*id),
        Command::SetMaximized { id, maximized } => {
            server.set_toplevel_maximized(*id, *maximized);
        }
        Command::SetFullscreen { id, fullscreen } => {
            server.set_toplevel_fullscreen(*id, *fullscreen);
        }
        Command::SetAlwaysOnTop { id, on_top } => {
            server.set_toplevel_always_on_top(*id, *on_top);
        }
        Command::Close { id } => server.close_toplevel(*id),
        Command::Move { id } => server.start_interactive_move(*id),
        Command::SetWindowGeometry { id, rect } => {
            server.set_window_geometry(*id, *rect);
        }
        Command::InjectInput { .. } | Command::InjectOutputInput { .. } => {
            // Synthetic input needs shell-occlusion validation and is handled
            // beside the physical-input router in the main loop.
            debug_assert!(false, "InjectInput reached the generic command path");
        }
        Command::LaunchInInteractionDomain { .. } => {
            debug_assert!(
                false,
                "LaunchInInteractionDomain reached the generic command path"
            );
        }
        Command::LaunchApp { .. } => {
            // Application launches go through the launcher and are handled
            // beside the IPC command drain in the main loop.
            debug_assert!(false, "LaunchApp reached the generic command path");
        }
        Command::ToggleOverview => {
            // The overview is shell-owned; toggled beside the IPC drain.
            debug_assert!(false, "ToggleOverview reached the generic command path");
        }
        Command::System { .. } => {
            // Live system controls need the normalized status snapshot and are
            // handled beside the IPC/chrome drains.
            debug_assert!(false, "System reached the generic command path");
        }
        Command::Cycle { forward } => server.cycle_focus(*forward),
        Command::SwitchWorkspace { dir } => server.switch_workspace(*dir),
        Command::SwitchWorkspaceTo { id } => server.switch_workspace_to(*id),
        Command::MoveToWorkspace { window, workspace } => {
            server.move_to_workspace(*window, *workspace)
        }
        Command::Notify {
            summary,
            body,
            app_id,
            external_id,
        } => {
            let n = notif_queue
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push_external(
                    summary.clone(),
                    body.clone(),
                    app_id.clone(),
                    external_id.clone(),
                    ts_mono_ms,
                );
            if let Some(s) = ipc.as_ref() {
                s.broadcast(tessera_protocol::Event::Notified { notification: n });
            }
        }
        Command::DismissNotification { id } => {
            notif_queue
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .dismiss(*id);
        }
        Command::Quit => *quit = true,
    }
    Ok(())
}

pub(super) fn apply_interaction_domain_action(
    server: &mut tessera_wayland::Server,
    subject: Option<String>,
    action: tessera_protocol::InteractionDomainAction,
) -> Result<tessera_protocol::InteractionDomainActionResult, String> {
    match action {
        tessera_protocol::InteractionDomainAction::Create {
            label,
            capabilities,
            output,
        } => {
            let bundle = server
                .create_agent_interaction_domain_for_subject(label, capabilities, subject)
                .map_err(|error| error.to_string())?;
            if let Some(output) = output
                && let Err(error) =
                    server.configure_interaction_domain_output(bundle.interaction_domain, output)
            {
                let _ = server.revoke_interaction_domain(
                    bundle.interaction_domain,
                    tessera_authority::interaction_domain::HUMAN_INTERACTION_DOMAIN,
                );
                return Err(error.to_string());
            }
            Ok(tessera_protocol::InteractionDomainActionResult::Created { bundle })
        }
        tessera_protocol::InteractionDomainAction::Transact {
            expected_revision,
            mutations,
        } => server
            .transact_interaction_domains(expected_revision, &mutations)
            .map(
                |receipt| tessera_protocol::InteractionDomainActionResult::TransactionCommitted {
                    receipt,
                },
            )
            .map_err(|error| error.to_string()),
        tessera_protocol::InteractionDomainAction::Revoke {
            interaction_domain,
            fallback,
            expected_revision,
        } => {
            let actual = server.interaction_domain_revision();
            if expected_revision.is_some_and(|expected| expected != actual) {
                return Err(format!(
                    "InteractionDomain revision conflict: expected {}, actual {actual}",
                    expected_revision.unwrap()
                ));
            }
            server
                .revoke_interaction_domain(interaction_domain, fallback)
                .map(|receipt| tessera_protocol::InteractionDomainActionResult::Revoked { receipt })
                .map_err(|error| error.to_string())
        }
    }
}

pub(super) fn interaction_domain_intent_to_action(
    intent: tessera_shell::component::InteractionDomainIntent,
) -> tessera_protocol::InteractionDomainAction {
    match intent {
        tessera_shell::component::InteractionDomainIntent::TransferWindow {
            window,
            target,
            retain_source_as_observer,
            expected_revision,
        } => tessera_protocol::InteractionDomainAction::Transact {
            expected_revision: Some(expected_revision),
            mutations: vec![
                tessera_authority::interaction_domain::InteractionDomainMutation::TransferWindow {
                    window,
                    target,
                    retain_source_as_observer,
                    expected_members: None,
                },
            ],
        },
    }
}

pub(super) fn interaction_domain_action_invalidates_capture(
    action: &tessera_protocol::InteractionDomainAction,
) -> std::collections::BTreeSet<tessera_authority::interaction_domain::InteractionDomainId> {
    match action {
        tessera_protocol::InteractionDomainAction::Create { .. } => {
            std::collections::BTreeSet::new()
        }
        tessera_protocol::InteractionDomainAction::Revoke {
            interaction_domain, ..
        } => std::collections::BTreeSet::from([*interaction_domain]),
        tessera_protocol::InteractionDomainAction::Transact { mutations, .. } => mutations
            .iter()
            .filter_map(|mutation| {
                match mutation {
                tessera_authority::interaction_domain::InteractionDomainMutation::SetState {
                    interaction_domain,
                    state:
                        tessera_authority::interaction_domain::InteractionDomainState::Paused
                        | tessera_authority::interaction_domain::InteractionDomainState::Revoked,
                } => Some(*interaction_domain),
                tessera_authority::interaction_domain::InteractionDomainMutation::TransferWindow {
                    target,
                    ..
                } => Some(*target),
                _ => None,
            }
            })
            .collect(),
    }
}

pub(super) fn interaction_domains_explicitly_stopped(
    action: &tessera_protocol::InteractionDomainAction,
) -> std::collections::BTreeSet<tessera_authority::interaction_domain::InteractionDomainId> {
    match action {
        tessera_protocol::InteractionDomainAction::Revoke {
            interaction_domain, ..
        } => std::collections::BTreeSet::from([*interaction_domain]),
        tessera_protocol::InteractionDomainAction::Transact { mutations, .. } => mutations
            .iter()
            .filter_map(|mutation| match mutation {
                tessera_authority::interaction_domain::InteractionDomainMutation::SetState {
                    interaction_domain,
                    state: tessera_authority::interaction_domain::InteractionDomainState::Paused,
                } => Some(*interaction_domain),
                _ => None,
            })
            .collect(),
        tessera_protocol::InteractionDomainAction::Create { .. } => {
            std::collections::BTreeSet::new()
        }
    }
}

/// Record a mutation in the journal and push it to journal subscribers
/// (ADR-0033).
pub(super) fn journal_and_broadcast(
    journal: &std::sync::Arc<
        std::sync::Mutex<tessera_audit::AuditLog<tessera_audit::journal::Entry>>,
    >,
    ipc: &Option<tessera_ipc::Server>,
    ts_mono_ms: u64,
    origin: tessera_protocol::Origin,
    cmd: tessera_protocol::Command,
) {
    journal_effect_and_broadcast(
        journal,
        ipc,
        ts_mono_ms,
        origin,
        cmd,
        tessera_protocol::Effect::Applied,
    );
}

pub(super) fn journal_effect_and_broadcast(
    journal: &std::sync::Arc<
        std::sync::Mutex<tessera_audit::AuditLog<tessera_audit::journal::Entry>>,
    >,
    ipc: &Option<tessera_ipc::Server>,
    ts_mono_ms: u64,
    origin: tessera_protocol::Origin,
    cmd: tessera_protocol::Command,
    effect: tessera_protocol::Effect,
) -> tessera_protocol::JournalEntry {
    journal_mutation_effect_and_broadcast(
        journal,
        ipc,
        ts_mono_ms,
        origin,
        tessera_protocol::JournalMutation::Command {
            cmd: tessera_protocol::AuditedCommand::from(&cmd),
        },
        effect,
    )
}

pub(super) fn journal_mutation_effect_and_broadcast(
    journal: &std::sync::Arc<
        std::sync::Mutex<tessera_audit::AuditLog<tessera_audit::journal::Entry>>,
    >,
    ipc: &Option<tessera_ipc::Server>,
    ts_mono_ms: u64,
    origin: tessera_protocol::Origin,
    mutation: tessera_protocol::JournalMutation,
    effect: tessera_protocol::Effect,
) -> tessera_protocol::JournalEntry {
    let effect = mutation.privacy_minimize_effect(effect);
    let mut journal = journal.lock().unwrap_or_else(|e| e.into_inner());
    let entry =
        tessera_protocol::JournalEntry::from(journal.append(ts_mono_ms, origin, mutation, effect));
    if let Some(s) = ipc.as_ref() {
        s.broadcast_journal(std::sync::Arc::new(entry.clone()));
    }
    entry
}

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_command_and_journal(
    server: &mut tessera_wayland::Server,
    notifications: &std::sync::Arc<std::sync::Mutex<tessera_desktop::notify::NotificationQueue>>,
    quit: &mut bool,
    command: tessera_protocol::Command,
    ipc: &Option<tessera_ipc::Server>,
    journal: &std::sync::Arc<
        std::sync::Mutex<tessera_audit::AuditLog<tessera_audit::journal::Entry>>,
    >,
    ts_mono_ms: u64,
    origin: tessera_protocol::Origin,
) {
    let effect = match apply_command(server, notifications, quit, &command, ipc, ts_mono_ms) {
        Ok(()) => tessera_protocol::Effect::Applied,
        Err(reason) => tessera_protocol::Effect::Refused { reason },
    };
    journal_effect_and_broadcast(journal, ipc, ts_mono_ms, origin, command, effect);
}

/// Apply one command and return its journal sequence number and recorded
/// effect — the per-op receipt currency of a Transact batch (ADR-0125).
#[allow(clippy::too_many_arguments)]
pub(super) fn apply_command_journaled(
    server: &mut tessera_wayland::Server,
    notifications: &std::sync::Arc<std::sync::Mutex<tessera_desktop::notify::NotificationQueue>>,
    quit: &mut bool,
    command: tessera_protocol::Command,
    ipc: &Option<tessera_ipc::Server>,
    journal: &std::sync::Arc<
        std::sync::Mutex<tessera_audit::AuditLog<tessera_audit::journal::Entry>>,
    >,
    ts_mono_ms: u64,
    origin: tessera_protocol::Origin,
) -> (u64, tessera_protocol::Effect) {
    let effect = match apply_command(server, notifications, quit, &command, ipc, ts_mono_ms) {
        Ok(()) => tessera_protocol::Effect::Applied,
        Err(reason) => tessera_protocol::Effect::Refused { reason },
    };
    let entry = journal_effect_and_broadcast(journal, ipc, ts_mono_ms, origin, command, effect);
    (entry.seq, entry.effect)
}

/// Commit one pre-authorized Transact batch at this commit boundary
/// (ADR-0125): every specified precondition currency is checked first —
/// a conflict applies nothing and journals nothing — then ops apply in
/// order through the same chokepoint as `Do`, each returning its journal
/// sequence number and effect as the receipt.
#[allow(clippy::too_many_arguments)]
pub(super) fn apply_transact_batch(
    server: &mut tessera_wayland::Server,
    notifications: &std::sync::Arc<std::sync::Mutex<tessera_desktop::notify::NotificationQueue>>,
    quit: &mut bool,
    ipc: &Option<tessera_ipc::Server>,
    journal: &std::sync::Arc<
        std::sync::Mutex<tessera_audit::AuditLog<tessera_audit::journal::Entry>>,
    >,
    ts_mono_ms: u64,
    origin: tessera_protocol::Origin,
    expected_journal_seq: Option<u64>,
    expected_interaction_domain_revision: Option<u64>,
    ops: Vec<tessera_protocol::Command>,
) -> Result<tessera_protocol::TransactResult, String> {
    if server.session_locked() {
        return Err("session is locked".into());
    }
    let before_seq = journal
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .latest_seq();
    if let Some(expected) = expected_journal_seq
        && expected != before_seq
    {
        return Ok(tessera_protocol::TransactResult::PreconditionConflict {
            precondition: tessera_protocol::TransactPrecondition::JournalSeq,
            expected,
            actual: before_seq,
        });
    }
    if let Some(expected) = expected_interaction_domain_revision {
        let actual = server.interaction_domain_revision();
        if expected != actual {
            return Ok(tessera_protocol::TransactResult::PreconditionConflict {
                precondition: tessera_protocol::TransactPrecondition::InteractionDomainRevision,
                expected,
                actual,
            });
        }
    }
    let mut after_seq = before_seq;
    let mut results = Vec::with_capacity(ops.len());
    for cmd in ops {
        let (seq, effect) = apply_command_journaled(
            server,
            notifications,
            quit,
            cmd,
            ipc,
            journal,
            ts_mono_ms,
            origin.clone(),
        );
        after_seq = seq;
        results.push(tessera_protocol::TransactOpResult { seq, effect });
    }
    Ok(tessera_protocol::TransactResult::Committed {
        receipt: tessera_protocol::TransactReceipt {
            before_seq,
            after_seq,
            results,
        },
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_chrome_window_command(
    server: &mut tessera_wayland::Server,
    notifications: &std::sync::Arc<std::sync::Mutex<tessera_desktop::notify::NotificationQueue>>,
    quit: &mut bool,
    command: tessera_protocol::Command,
    ipc: &Option<tessera_ipc::Server>,
    journal: &std::sync::Arc<
        std::sync::Mutex<tessera_audit::AuditLog<tessera_audit::journal::Entry>>,
    >,
    ts_mono_ms: u64,
) {
    debug_assert!(physical_window_target(&command).is_some());
    apply_command_and_journal(
        server,
        notifications,
        quit,
        command,
        ipc,
        journal,
        ts_mono_ms,
        tessera_protocol::Origin::Chrome,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        server: tessera_wayland::Server,
        notifications: std::sync::Arc<std::sync::Mutex<tessera_desktop::notify::NotificationQueue>>,
        journal: std::sync::Arc<
            std::sync::Mutex<tessera_audit::AuditLog<tessera_audit::journal::Entry>>,
        >,
        quit: bool,
    }

    impl Fixture {
        fn new() -> Self {
            Self {
                server: tessera_wayland::Server::new_without_listener().expect("Wayland display"),
                notifications: std::sync::Arc::new(std::sync::Mutex::new(
                    tessera_desktop::notify::NotificationQueue::new(60_000),
                )),
                journal: std::sync::Arc::new(std::sync::Mutex::new(tessera_audit::AuditLog::<
                    tessera_audit::journal::Entry,
                >::default_capacity(
                ))),
                quit: false,
            }
        }

        fn transact(
            &mut self,
            expected_journal_seq: Option<u64>,
            expected_interaction_domain_revision: Option<u64>,
            ops: Vec<tessera_protocol::Command>,
        ) -> Result<tessera_protocol::TransactResult, String> {
            apply_transact_batch(
                &mut self.server,
                &self.notifications,
                &mut self.quit,
                &None,
                &self.journal,
                1,
                tessera_protocol::Origin::Ipc { conn_id: 1 },
                expected_journal_seq,
                expected_interaction_domain_revision,
                ops,
            )
        }
    }

    #[test]
    fn transact_batch_commits_in_order_with_per_op_receipts() {
        let mut fixture = Fixture::new();
        let result = fixture
            .transact(
                None,
                None,
                vec![
                    tessera_protocol::Command::Notify {
                        summary: "s1".into(),
                        body: "b1".into(),
                        app_id: None,
                        external_id: None,
                    },
                    tessera_protocol::Command::Notify {
                        summary: "s2".into(),
                        body: "b2".into(),
                        app_id: None,
                        external_id: None,
                    },
                ],
            )
            .expect("batch");
        let tessera_protocol::TransactResult::Committed { receipt } = result else {
            panic!("expected commit, got {result:?}");
        };
        assert_eq!((receipt.before_seq, receipt.after_seq), (0, 2));
        assert_eq!(
            receipt
                .results
                .iter()
                .map(|result| (result.seq, &result.effect))
                .collect::<Vec<_>>(),
            vec![
                (1, &tessera_protocol::Effect::Applied),
                (2, &tessera_protocol::Effect::Applied)
            ]
        );
        assert_eq!(
            fixture
                .notifications
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .len(),
            2,
            "both ops applied"
        );
        assert_eq!(
            fixture
                .journal
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .latest_seq(),
            2
        );
    }

    #[test]
    fn transact_batch_precondition_conflicts_apply_nothing() {
        let mut fixture = Fixture::new();
        let result = fixture
            .transact(
                None,
                None,
                vec![tessera_protocol::Command::Notify {
                    summary: "n1".into(),
                    body: "b1".into(),
                    app_id: None,
                    external_id: None,
                }],
            )
            .expect("first batch");
        let tessera_protocol::TransactResult::Committed { receipt } = result else {
            panic!("expected commit, got {result:?}");
        };
        assert_eq!(receipt.after_seq, 1);

        let result = fixture
            .transact(
                Some(0),
                None,
                vec![tessera_protocol::Command::Notify {
                    summary: "n2".into(),
                    body: "b2".into(),
                    app_id: None,
                    external_id: None,
                }],
            )
            .expect("conflicting batch");
        assert_eq!(
            result,
            tessera_protocol::TransactResult::PreconditionConflict {
                precondition: tessera_protocol::TransactPrecondition::JournalSeq,
                expected: 0,
                actual: 1,
            }
        );
        assert_eq!(
            fixture
                .notifications
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .len(),
            1,
            "a conflicting batch applies nothing further"
        );
        assert_eq!(
            fixture
                .journal
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .latest_seq(),
            1,
            "a conflict journals nothing"
        );

        let revision = fixture.server.interaction_domain_revision();
        let result = fixture
            .transact(
                None,
                Some(revision + 1),
                vec![tessera_protocol::Command::Notify {
                    summary: "n3".into(),
                    body: "b3".into(),
                    app_id: None,
                    external_id: None,
                }],
            )
            .expect("revision-conflicting batch");
        assert_eq!(
            result,
            tessera_protocol::TransactResult::PreconditionConflict {
                precondition: tessera_protocol::TransactPrecondition::InteractionDomainRevision,
                expected: revision + 1,
                actual: revision,
            }
        );

        let result = fixture
            .transact(
                Some(1),
                Some(revision),
                vec![tessera_protocol::Command::Notify {
                    summary: "n4".into(),
                    body: "b4".into(),
                    app_id: None,
                    external_id: None,
                }],
            )
            .expect("batch at the fresh cursors");
        assert!(
            matches!(result, tessera_protocol::TransactResult::Committed { .. }),
            "the batch commits when every precondition holds: {result:?}"
        );
        assert_eq!(
            fixture
                .notifications
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .len(),
            2,
            "the fresh batch applied"
        );
    }

    #[test]
    fn transact_batch_reports_per_op_refusals_and_continues() {
        let mut fixture = Fixture::new();
        let result = fixture
            .transact(
                None,
                None,
                vec![
                    tessera_protocol::Command::Notify {
                        summary: "s1".into(),
                        body: "b1".into(),
                        app_id: None,
                        external_id: None,
                    },
                    // The window does not exist: the physical-seat authority
                    // check refuses this op while the batch continues.
                    tessera_protocol::Command::Focus {
                        id: tessera_desktop::window::WindowId(99),
                        reveal: true,
                    },
                    tessera_protocol::Command::Notify {
                        summary: "s2".into(),
                        body: "b2".into(),
                        app_id: None,
                        external_id: None,
                    },
                ],
            )
            .expect("batch");
        let tessera_protocol::TransactResult::Committed { receipt } = result else {
            panic!("expected commit, got {result:?}");
        };
        assert_eq!(receipt.results.len(), 3);
        assert!(matches!(
            receipt.results[0].effect,
            tessera_protocol::Effect::Applied
        ));
        assert!(matches!(
            receipt.results[1].effect,
            tessera_protocol::Effect::Refused { .. }
        ));
        assert!(matches!(
            receipt.results[2].effect,
            tessera_protocol::Effect::Applied
        ));
        assert_eq!(
            receipt
                .results
                .iter()
                .map(|result| result.seq)
                .collect::<Vec<_>>(),
            vec![1, 2, 3],
            "every op is journaled in order"
        );
    }
}
