use super::*;

/// Shared live window snapshot for the IPC (ADR-0027). The main loop writes
/// the same `Vec<Window>` it hands the shell; connection threads read it.
/// `query`-capability commands never mutate, so the lock is an `RwLock` and
/// reads from several connections do not block each other. `control`/
/// `session` commands arrive through [`tessera_ipc::Handler::command`] and are forwarded
/// to the main loop via the channel the binary owns — the Wayland server
/// state is not `Send`, so connection threads must not touch it directly.
pub(super) struct LiveChannels {
    pub(super) commands: FrameSender<IpcCommandRequest>,
    pub(super) transacts: FrameSender<TransactRequest>,
    pub(super) system_controls: FrameSender<SystemControlRequest>,
    pub(super) capture: FrameSender<CaptureRequest>,
    pub(super) interaction_domain_controls: FrameSender<InteractionDomainControlRequest>,
    pub(super) settings_controls: FrameSender<SettingsControlRequest>,
    pub(super) wallpaper_controls: FrameSender<WallpaperControlRequest>,
    pub(super) interaction_domain_capture: FrameSender<InteractionDomainCaptureRequest>,
    pub(super) window_capture: FrameSender<WindowCaptureRequest>,
    pub(super) interaction_domain_observe: FrameSender<InteractionDomainObserveRequest>,
    pub(super) desktop_requests: FrameSender<DesktopRequest>,
    pub(super) actor_actions: FrameSender<InteractionDomainActorActionRequest>,
    pub(super) observation_discards: FrameSender<ObservationDiscardRequest>,
    pub(super) actor_disconnects: std::sync::mpsc::Sender<u64>,
    pub(super) stream_controls: FrameSender<StreamControlRequest>,
    pub(super) idle_controls: FrameSender<IdleControlRequest>,
    pub(super) pick_controls: FrameSender<PickControlRequest>,
    pub(super) app_pick_controls: FrameSender<AppPickControlRequest>,
    pub(super) secret_prompt_controls: FrameSender<SecretPromptControlRequest>,
    pub(super) confirm_pick_controls: FrameSender<ConfirmPickControlRequest>,
    pub(super) capability_pick_controls: FrameSender<CapabilityPickControlRequest>,
}

const MAX_ACTOR_WAITERS_TOTAL: usize = 64;
const MAX_ACTOR_WAITERS_PER_ACTOR: usize = 8;
const MAX_ACTOR_WAIT_TIMEOUT_MS: u64 = 30_000;

struct PendingActorWaiter {
    id: u64,
    conn_id: u64,
    principal: Option<tessera_authority::authority::ActorPrincipal>,
    interaction_domain: tessera_authority::interaction_domain::InteractionDomainId,
    scope: tessera_protocol::Scope,
    predicate: tessera_protocol::ActorWaitPredicate,
    reply: std::sync::mpsc::Sender<tessera_protocol::ActorWaitOutcome>,
}

struct ActorControlPlane {
    next_waiter_id: u64,
    dispositions: tessera_authority::authority::ActionDispositionRegistry,
    change_log: tessera_authority::authority::ActorChangeLog,
    waiters: Vec<PendingActorWaiter>,
}

impl ActorControlPlane {
    /// Break cursor continuity and wake registered waiters under the same
    /// lock as registration. None denotes a session-wide interruption.
    fn interrupt(
        &mut self,
        domain: Option<tessera_authority::interaction_domain::InteractionDomainId>,
        reason: &str,
    ) -> usize {
        match domain {
            Some(id) => self.change_log.invalidate_domain(id),
            None => self.change_log.invalidate_all(),
        }
        let before = self.waiters.len();
        self.waiters.retain(|waiter| {
            if domain.is_some_and(|id| id != waiter.interaction_domain) {
                return true;
            }
            let _ = waiter
                .reply
                .send(tessera_protocol::ActorWaitOutcome::Cancelled {
                    reason: reason.to_owned(),
                });
            false
        });
        before - self.waiters.len()
    }

    fn new(compositor_lifetime: u64) -> Self {
        Self {
            next_waiter_id: 0,
            dispositions: tessera_authority::authority::ActionDispositionRegistry::new(
                compositor_lifetime,
            ),
            change_log: tessera_authority::authority::ActorChangeLog::new(compositor_lifetime),
            waiters: Vec::new(),
        }
    }
}

pub(super) struct LiveState {
    windows: std::sync::RwLock<Vec<tessera_desktop::window::Window>>,
    /// Workspace-global toplevel set (background, minimized, and
    /// foreign-workspace windows included). Window-capture delivery rechecks
    /// against this set: a capturable window stays capturable while it lives,
    /// regardless of presentation.
    all_windows: std::sync::RwLock<Vec<tessera_desktop::window::Window>>,
    workspaces: std::sync::RwLock<tessera_desktop::workspace::WorkspaceSnapshot>,
    outputs: std::sync::RwLock<Vec<tessera_desktop::output::OutputInfo>>,
    /// Per-connector runtime VRR engagement state (ADR-0272).
    output_vrr: std::sync::RwLock<std::collections::BTreeMap<String, bool>>,
    interaction_domains:
        std::sync::RwLock<tessera_authority::interaction_domain::InteractionDomainSnapshot>,
    settings: std::sync::RwLock<tessera_protocol::SettingsSnapshot>,
    system_status: std::sync::RwLock<tessera_protocol::SystemStatus>,
    frame_stats: std::sync::RwLock<tessera_protocol::FrameStatsSnapshot>,
    retry_frames: std::sync::atomic::AtomicU64,
    max_retry_streak: std::sync::atomic::AtomicU32,
    notifications: std::sync::Arc<std::sync::Mutex<tessera_desktop::notify::NotificationQueue>>,
    journal:
        std::sync::Arc<std::sync::Mutex<tessera_audit::AuditLog<tessera_audit::journal::Entry>>>,
    commands: FrameSender<IpcCommandRequest>,
    transacts: FrameSender<TransactRequest>,
    system_controls: FrameSender<SystemControlRequest>,
    capture: FrameSender<CaptureRequest>,
    interaction_domain_controls: FrameSender<InteractionDomainControlRequest>,
    settings_controls: FrameSender<SettingsControlRequest>,
    wallpaper_controls: FrameSender<WallpaperControlRequest>,
    interaction_domain_capture: FrameSender<InteractionDomainCaptureRequest>,
    captures_in_flight: std::sync::atomic::AtomicUsize,
    window_capture: FrameSender<WindowCaptureRequest>,
    interaction_domain_observe: FrameSender<InteractionDomainObserveRequest>,
    desktop_requests: FrameSender<DesktopRequest>,
    pub(super) desktop_lease: std::sync::Mutex<tessera_authority::authority::DesktopLease>,
    actor_actions: FrameSender<InteractionDomainActorActionRequest>,
    observation_discards: FrameSender<ObservationDiscardRequest>,
    actor_disconnects: std::sync::mpsc::Sender<u64>,
    stream_controls: FrameSender<StreamControlRequest>,
    idle_controls: FrameSender<IdleControlRequest>,
    pick_controls: FrameSender<PickControlRequest>,
    app_pick_controls: FrameSender<AppPickControlRequest>,
    secret_prompt_controls: FrameSender<SecretPromptControlRequest>,
    confirm_pick_controls: FrameSender<ConfirmPickControlRequest>,
    capability_pick_controls: FrameSender<CapabilityPickControlRequest>,
    journal_broadcaster: tessera_ipc::JournalBroadcaster,
    capture_delivery_gate: std::sync::Arc<std::sync::atomic::AtomicBool>,
    scopes: std::sync::RwLock<std::collections::HashMap<String, tessera_protocol::Scope>>,
    /// The `[ipc.scope_executables]` config overlay (ADR-0128): per-scope
    /// executable allowlists replacing the compiled-in defaults. Resolution
    /// reads the current map, so a live config reload takes effect at the
    /// next connection handshake.
    scope_executables:
        std::sync::RwLock<std::collections::HashMap<String, Vec<std::path::PathBuf>>>,
    /// Kernel-verified owning PID for every live mapped toplevel, used to
    /// evaluate `ActorCapability::FocusOwnWindow` (`Owner::SelfOwned`) without
    /// hardcoded `app_id` exceptions. Never serialized to IPC clients.
    window_owner_pids:
        std::sync::RwLock<std::collections::HashMap<tessera_desktop::window::WindowId, u32>>,
    /// Unified Policy Decision Point for delegated broker attenuation
    /// (`Principal::Delegated { broker, subject }`).
    policy_engine: std::sync::RwLock<tessera_authority::authority::PolicyEngine>,
    /// Pairing registry for capability-borrowing agents (ADR-0088).
    agent_auth: std::sync::RwLock<PrincipalRegistry>,
    /// Runtime-grant decisions for paired agents (ADR-0088).
    grants: std::sync::RwLock<GrantStore>,
    /// Live execution contexts. Unlike paired principals these die on EOF,
    /// idle expiry, or explicit principal revocation.
    actor_sessions: std::sync::Mutex<tessera_authority::authority::ActorSessionRegistry>,
    /// Exact, session-bound filesystem/network/secret/payment authorities.
    resource_grants: std::sync::Mutex<tessera_authority::authority::ResourceGrantRegistry>,
    /// Transient receipt dispositions, scoped change log, and bounded wait queue (ADR-0301).
    actor_control_plane: std::sync::Mutex<ActorControlPlane>,
    audit_start: std::time::Instant,
    /// `[agent] lockdown`: strip privileged capabilities from connections
    /// that neither present a built-in scope nor pair as an agent.
    lockdown: bool,
}

fn actor_action_scope_still_authorized(
    before: tessera_protocol::AuthorizationDecision,
    now: tessera_protocol::AuthorizationDecision,
    recorded: Option<bool>,
) -> bool {
    use tessera_protocol::AuthorizationDecision;
    match (before, now) {
        (
            AuthorizationDecision::Permit | AuthorizationDecision::Ask(_),
            AuthorizationDecision::Permit,
        ) => true,
        (AuthorizationDecision::Ask(before), AuthorizationDecision::Ask(now)) if before == now => {
            recorded != Some(false)
        }
        (AuthorizationDecision::Permit, AuthorizationDecision::Ask(_)) => recorded == Some(true),
        _ => false,
    }
}

fn resource_confirmation(
    resource: &tessera_authority::authority::ActorResource,
) -> (String, String, Option<String>) {
    use tessera_authority::authority::{ActorResource, FilesystemAccess};
    match resource {
        ActorResource::FilesystemPath { path, access } => {
            let operation = match access {
                FilesystemAccess::Read => "read",
                FilesystemAccess::Write => "write",
            };
            (
                "Allow file access?".into(),
                format!("Allow this Actor to {operation} the exact path {path:?}?"),
                Some("Allow once".into()),
            )
        }
        ActorResource::NetworkOrigin { scheme, host, port } => {
            let origin = port.map_or_else(
                || format!("{scheme}://{host}"),
                |port| format!("{scheme}://{host}:{port}"),
            );
            (
                "Allow network access?".into(),
                format!("Allow this Actor to access the exact origin {origin}?"),
                Some("Allow".into()),
            )
        }
        ActorResource::SecretPrompt { purpose } => (
            "Allow secret request?".into(),
            format!("Allow this Actor to request a secret for {purpose:?}?"),
            Some("Continue".into()),
        ),
        ActorResource::PaymentRequest {
            payee,
            currency,
            maximum_minor_units,
        } => (
            "Confirm payment authority".into(),
            format!(
                "Authorize a payment to {payee:?} up to {maximum_minor_units} minor units in {currency}?"
            ),
            Some("Authorize payment".into()),
        ),
    }
}

impl LiveState {
    fn confirm_answer_with_style(
        &self,
        conn_id: u64,
        title: String,
        body: String,
        accept_label: Option<String>,
        remember_label: Option<String>,
        style: tessera_shell::component::ConfirmPickStyle,
    ) -> Result<(tessera_shell::component::ConfirmAnswer, u64), String> {
        let deadline = std::time::Instant::now() + PICK_TIMEOUT;
        let (reply_tx, reply_rx) = std::sync::mpsc::channel();
        self.confirm_pick_controls
            .submit(ConfirmPickControlRequest {
                conn_id,
                action: ConfirmPickControl::Start {
                    deadline,
                    title,
                    body,
                    accept_label,
                    remember_label,
                    style,
                    reply: reply_tx,
                },
            })?;
        // The reply parks until the user confirms or cancels, exactly like
        // the other picks; the timeout bounds an abandoned dialog and
        // cancels the chrome so the panel never lingers for a dead
        // requester.
        match reply_rx.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())) {
            Ok(Ok(answer)) => Ok(answer),
            Ok(Err(message)) => Err(message),
            Err(_) => {
                self.confirm_pick_controls
                    .deliver_cleanup(ConfirmPickControlRequest {
                        conn_id,
                        action: ConfirmPickControl::Cancel,
                    });
                Err("confirmation timed out".to_owned())
            }
        }
    }

    fn confirm_with_style(
        &self,
        conn_id: u64,
        title: String,
        body: String,
        accept_label: Option<String>,
        style: tessera_shell::component::ConfirmPickStyle,
    ) -> Result<Option<u64>, String> {
        match self.confirm_answer_with_style(conn_id, title, body, accept_label, None, style)? {
            (tessera_shell::component::ConfirmAnswer::Confirmed, epoch) => Ok(Some(epoch)),
            _ => Ok(None),
        }
    }

    pub(super) fn new(
        channels: LiveChannels,
        compositor_lifetime: u64,
        capture_delivery_gate: std::sync::Arc<std::sync::atomic::AtomicBool>,
        notifications: std::sync::Arc<std::sync::Mutex<tessera_desktop::notify::NotificationQueue>>,
        journal: std::sync::Arc<
            std::sync::Mutex<tessera_audit::AuditLog<tessera_audit::journal::Entry>>,
        >,
        scopes: std::collections::HashMap<String, tessera_protocol::Scope>,
        agent_auth: PrincipalRegistry,
        grants: GrantStore,
        lockdown: bool,
        audit_start: std::time::Instant,
        journal_broadcaster: tessera_ipc::JournalBroadcaster,
    ) -> LiveState {
        LiveState {
            windows: std::sync::RwLock::new(Vec::new()),
            all_windows: std::sync::RwLock::new(Vec::new()),
            window_owner_pids: std::sync::RwLock::new(std::collections::HashMap::new()),
            policy_engine: std::sync::RwLock::new(
                tessera_authority::authority::PolicyEngine::default(),
            ),
            workspaces: std::sync::RwLock::new(
                tessera_desktop::workspace::WorkspaceModel::new().snapshot(),
            ),
            outputs: std::sync::RwLock::new(Vec::new()),
            output_vrr: std::sync::RwLock::new(std::collections::BTreeMap::new()),
            interaction_domains: std::sync::RwLock::new(
                tessera_authority::interaction_domain::InteractionDomainModel::new().snapshot(),
            ),
            settings: std::sync::RwLock::new(tessera_protocol::SettingsSnapshot::default()),
            system_status: std::sync::RwLock::new(tessera_protocol::SystemStatus::default()),
            frame_stats: std::sync::RwLock::new(tessera_protocol::FrameStatsSnapshot {
                compositor_pid: std::process::id(),
                ..Default::default()
            }),
            retry_frames: std::sync::atomic::AtomicU64::new(0),
            max_retry_streak: std::sync::atomic::AtomicU32::new(0),
            notifications,
            journal,
            commands: channels.commands,
            transacts: channels.transacts,
            system_controls: channels.system_controls,
            capture: channels.capture,
            interaction_domain_controls: channels.interaction_domain_controls,
            settings_controls: channels.settings_controls,
            wallpaper_controls: channels.wallpaper_controls,
            interaction_domain_capture: channels.interaction_domain_capture,
            captures_in_flight: std::sync::atomic::AtomicUsize::new(0),
            window_capture: channels.window_capture,
            interaction_domain_observe: channels.interaction_domain_observe,
            desktop_requests: channels.desktop_requests,
            desktop_lease: Default::default(),
            actor_actions: channels.actor_actions,
            observation_discards: channels.observation_discards,
            actor_disconnects: channels.actor_disconnects,
            stream_controls: channels.stream_controls,
            idle_controls: channels.idle_controls,
            pick_controls: channels.pick_controls,
            app_pick_controls: channels.app_pick_controls,
            secret_prompt_controls: channels.secret_prompt_controls,
            confirm_pick_controls: channels.confirm_pick_controls,
            capability_pick_controls: channels.capability_pick_controls,
            journal_broadcaster,
            capture_delivery_gate,
            scopes: std::sync::RwLock::new(scopes),
            scope_executables: std::sync::RwLock::new(std::collections::HashMap::new()),
            agent_auth: std::sync::RwLock::new(agent_auth),
            grants: std::sync::RwLock::new(grants),
            actor_sessions: std::sync::Mutex::new(
                tessera_authority::authority::ActorSessionRegistry::default(),
            ),
            resource_grants: std::sync::Mutex::new(
                tessera_authority::authority::ResourceGrantRegistry::default(),
            ),
            actor_control_plane: std::sync::Mutex::new(ActorControlPlane::new(compositor_lifetime)),
            audit_start,
            lockdown,
        }
    }

    pub(super) fn actor_view_cursor(
        &self,
        principal: Option<&tessera_authority::authority::ActorPrincipal>,
        domain: tessera_authority::interaction_domain::InteractionDomainId,
    ) -> String {
        self.actor_control_plane
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .change_log
            .current_cursor(principal, domain)
    }

    pub(super) fn mark_actor_action_pending(
        &self,
        action_id: u64,
        principal: Option<tessera_authority::authority::ActorPrincipal>,
        domain: tessera_authority::interaction_domain::InteractionDomainId,
        target_window: tessera_primitives::WindowId,
    ) -> Result<(), tessera_protocol::ActorActionRefusal> {
        self.actor_control_plane
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .dispositions
            .mark_pending(action_id, principal, domain, target_window)
    }

    pub(super) fn record_actor_action_refused(
        &self,
        action_id: u64,
        principal: Option<tessera_authority::authority::ActorPrincipal>,
        domain: tessera_authority::interaction_domain::InteractionDomainId,
        target_window: Option<tessera_primitives::WindowId>,
        refusal: tessera_protocol::ActorActionRefusal,
    ) {
        self.actor_control_plane
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .dispositions
            .record_refused(action_id, principal, domain, target_window, refusal);
    }

    pub(super) fn record_actor_action_dispatched(
        &self,
        receipt: tessera_protocol::ActorActionReceipt,
    ) {
        self.actor_control_plane
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .dispositions
            .record_dispatched(receipt);
    }

    pub(super) fn record_actor_action_uncertain(
        &self,
        action_id: u64,
        applied_count: u32,
        reason: String,
    ) {
        self.actor_control_plane
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .dispositions
            .record_uncertain(action_id, applied_count, reason);
    }

    /// Record a compositor-ordered change fact and wake any matching waiters under
    /// the same lock (ADR-0301).
    pub(super) fn record_actor_change(
        &self,
        domain: tessera_authority::interaction_domain::InteractionDomainId,
        fact: tessera_protocol::ActorChangeFact,
    ) {
        let mut plane = self
            .actor_control_plane
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        plane.change_log.record(domain, fact.clone());
        let mut remaining = Vec::with_capacity(plane.waiters.len());
        for waiter in std::mem::take(&mut plane.waiters) {
            if waiter.interaction_domain == domain
                && tessera_authority::authority::fact_matches_predicate(
                    &fact,
                    &waiter.predicate,
                    &|w| waiter.scope.permits_window(w),
                )
            {
                let cursor = plane
                    .change_log
                    .current_cursor(waiter.principal.as_ref(), domain);
                let _ = waiter
                    .reply
                    .send(tessera_protocol::ActorWaitOutcome::Matched {
                        fact: fact.clone(),
                        view_cursor: cursor,
                    });
            } else {
                remaining.push(waiter);
            }
        }
        plane.waiters = remaining;
    }

    pub(super) fn cancel_actor_waiters_for_domain(
        &self,
        domain: tessera_authority::interaction_domain::InteractionDomainId,
        reason: &str,
    ) {
        let cancelled = self
            .actor_control_plane
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .interrupt(Some(domain), reason);
        log::trace!(target: "tessera::computer_use",
            "interrupt_domain time_ns={} waiters={cancelled}", tessera_wayland::monotonic_ns());
    }

    fn cancel_actor_waiters_for_subject(&self, subject: &str, reason: &str) {
        let snapshot = self
            .interaction_domains
            .read()
            .unwrap_or_else(|e| e.into_inner());
        for domain in &snapshot.interaction_domains {
            if snapshot
                .principals
                .iter()
                .any(|p| p.id == domain.controller && p.subject.as_deref() == Some(subject))
            {
                self.cancel_actor_waiters_for_domain(domain.id, reason);
            }
        }
    }

    pub(super) fn cancel_all_actor_waiters(&self, reason: &str) {
        let cancelled = self
            .actor_control_plane
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .interrupt(None, reason);
        log::trace!(target: "tessera::computer_use",
            "interrupt_all time_ns={} waiters={cancelled}", tessera_wayland::monotonic_ns());
    }

    fn cancel_actor_waiters_for_connection(&self, conn_id: u64, reason: &str) {
        let mut plane = self
            .actor_control_plane
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut remaining = Vec::with_capacity(plane.waiters.len());
        for waiter in std::mem::take(&mut plane.waiters) {
            if waiter.conn_id == conn_id {
                let _ = waiter
                    .reply
                    .send(tessera_protocol::ActorWaitOutcome::Cancelled {
                        reason: reason.to_owned(),
                    });
            } else {
                remaining.push(waiter);
            }
        }
        plane.waiters = remaining;
    }

    // Separate, independently scoped desktop-management clients retain their
    // own grants. A principal paired for takeover must also hold the live lease.
    fn command_generation(
        &self,
        conn_id: u64,
        subject: Option<&str>,
        commands: &[tessera_protocol::Command],
    ) -> Result<Option<u64>, String> {
        use tessera_protocol::Command;
        let Some(principal) = subject else {
            return Ok(None);
        };
        if commands.iter().all(|c| {
            matches!(
                c,
                Command::Notify { .. }
                    | Command::DismissNotification { .. }
                    | Command::LaunchInInteractionDomain { .. }
            )
        }) {
            return Ok(None);
        }
        let identity = self
            .agent_auth
            .read()
            .map_err(|_| "agent registry unavailable")?
            .identity_for_principal(principal)
            .ok_or("agent identity revoked")?;
        // A prompt can outlive a ceiling change. Recheck the live principal
        // before treating a former takeover client as an independent one.
        if commands.iter().any(|command| {
            let op = command.op_class();
            !independent_of_desktop(&op)
                && !identity.gated.contains(&op)
                && !identity.pregranted.contains(&op)
                && !(matches!(command, Command::Focus { .. })
                    && identity
                        .pregranted
                        .contains(&tessera_protocol::ActorCapability::FocusOwnWindow))
        }) {
            return Err("desktop operation revoked".into());
        }
        if !identity
            .gated
            .contains(&tessera_protocol::ActorCapability::ControlDesktop)
        {
            return Ok(None);
        }
        tessera_ipc::Handler::desktop_generation(self, conn_id, principal)
            .map(Some)
            .ok_or_else(|| "desktop control requires fresh approval".into())
    }

    pub(super) fn command_generation_valid(&self, generation: Option<u64>) -> bool {
        generation.is_none_or(|epoch| {
            self.desktop_lease
                .lock()
                .is_ok_and(|lease| lease.generation(std::time::Instant::now()) == Some(epoch))
        })
    }

    fn confirm_desktop_operation(
        &self,
        conn_id: u64,
        principal: &str,
        op: tessera_protocol::ActorCapability,
    ) -> Result<bool, String> {
        let (actor, _) = self.actor_binding(conn_id, Some(principal))?;
        let (generation, deadline) = {
            let lease = self
                .desktop_lease
                .lock()
                .map_err(|_| "desktop unavailable")?;
            let now = std::time::Instant::now();
            if lease.owner(now) != Some(&actor) {
                return Err("desktop control requires fresh approval".into());
            }
            (
                lease.generation(now).ok_or("desktop control paused")?,
                now + lease.remaining(now),
            )
        };
        let body = format!(
            "Agent {principal}\n{}\nAllow this once and resume screen access\nand control until the original deadline.\nMove or type to pause. Esc ends control.",
            op.label()
        );
        let answer = self.confirm_with_style(
            conn_id,
            "Resume desktop control?".into(),
            body,
            Some("Allow once".into()),
            tessera_shell::component::ConfirmPickStyle::Desktop,
        )?;
        let Some(epoch) = answer else {
            return Ok(false);
        };
        let (reply, receipt) =
            mutation_receipt(deadline.min(std::time::Instant::now() + FRAME_REQUEST_TIMEOUT));
        self.desktop_requests.submit(DesktopRequest {
            actor,
            lease_deadline: deadline,
            operation: tessera_protocol::DesktopAction::Start,
            consent: Some(DesktopConsent {
                epoch,
                resume_from: Some(generation),
            }),
            reply,
        })?;
        receipt.wait("desktop operation confirmation")?;
        self.auth_event(
            Some(conn_id),
            principal,
            tessera_protocol::AgentAuthAction::Granted {
                op,
                persistence: tessera_protocol::GrantPersistence::Once,
            },
        );
        Ok(true)
    }

    fn cancel_desktop_lease(&self, principal: &str) {
        let mut lease = self.desktop_lease.lock().unwrap_or_else(|e| e.into_inner());
        if lease
            .owner(std::time::Instant::now())
            .is_some_and(|a| a.principal.as_deref() == Some(principal))
        {
            lease.end();
        }
    }

    pub(super) fn desktop_authorized(&self, actor: &ActorBinding) -> bool {
        let Some(principal) = actor.principal.as_deref() else {
            return false;
        };
        let op = tessera_protocol::ActorCapability::ControlDesktop;
        self.agent_auth.try_read().is_ok_and(|r| {
            r.identity_for_principal(principal)
                .is_some_and(|identity| identity.gated.contains(&op))
        }) && self
            .grants
            .try_read()
            .is_ok_and(|g| g.decision_for(principal, op) != Some(false))
    }

    fn actor_binding(
        &self,
        connection_id: u64,
        subject: Option<&str>,
    ) -> Result<
        (
            ActorBinding,
            tessera_authority::authority::ActorSessionSnapshot,
        ),
        String,
    > {
        let principal = subject
            .map(tessera_authority::authority::ActorPrincipal::new)
            .transpose()
            .map_err(str::to_owned)?;
        let snapshot = self
            .actor_sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .authorize_connection(connection_id)?;
        if snapshot.principal.as_ref() != principal.as_ref() {
            return Err("Actor principal does not match the live session".into());
        }
        Ok((
            ActorBinding {
                session: snapshot.id,
                connection_id,
                principal,
            },
            snapshot,
        ))
    }

    /// Re-resolve an Actor's capability ceiling at the main-loop commit
    /// boundary. The IPC thread already obtained any one-shot interactive
    /// grant; this check detects principal removal, explicit denial, named
    /// scope changes, and resource narrowing without prompting a second time.
    pub(super) fn revalidate_actor_session(&self, actor: &ActorBinding) -> Result<(), String> {
        let mut sessions = self
            .actor_sessions
            .try_lock()
            .map_err(|_| "could not verify the live Actor session".to_owned())?;
        let snapshot = sessions.authorize(actor.session)?;
        if snapshot.connection_id == actor.connection_id && snapshot.principal == actor.principal {
            Ok(())
        } else {
            Err("Actor session no longer matches the queued request".into())
        }
    }

    pub(super) fn revalidate_actor_action_scope(
        &self,
        scope_name: Option<&str>,
        actor: &ActorBinding,
        authorized_scope: &tessera_protocol::Scope,
        interaction_domain: tessera_authority::interaction_domain::InteractionDomainId,
    ) -> Result<tessera_protocol::Scope, String> {
        self.revalidate_actor_session(actor)?;
        let current = if let Some(name) = scope_name {
            self.scopes
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .get(name)
                .cloned()
                .ok_or_else(|| "Actor scope was revoked before action commit".to_owned())?
        } else if let Some(subject) = actor.principal.as_deref() {
            let identity = self
                .agent_auth
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .identity_for_principal(subject)
                .ok_or_else(|| "Actor principal was forgotten before action commit".to_owned())?;
            tessera_protocol::Scope {
                ops: Some(identity.pregranted),
                ask_ops: Some(identity.gated),
                ..tessera_protocol::Scope::default()
            }
        } else {
            authorized_scope.clone()
        };

        let before = authorized_scope.decide_interaction_domain_input(interaction_domain);
        let now = current.decide_interaction_domain_input(interaction_domain);
        let recorded = actor.principal.as_deref().and_then(|subject| {
            self.grants
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .decision_for(
                    subject,
                    tessera_protocol::ActorCapability::InjectInteractionDomainInput,
                )
        });
        let permitted = actor_action_scope_still_authorized(before, now, recorded);
        permitted.then_some(current).ok_or_else(|| {
            "Actor capability or InteractionDomain scope changed before action commit".into()
        })
    }

    /// Append one positive authorization lifecycle event onto the in-memory
    /// observability bus before the request reports success. Append and
    /// broadcast stay under one lock so concurrent producers cannot publish
    /// sequence numbers out of order (ADR-0260).
    fn audit_event(
        &self,
        origin: tessera_protocol::Origin,
        mutation: tessera_protocol::JournalMutation,
    ) {
        self.record_and_broadcast(origin, mutation, tessera_protocol::Effect::Applied);
    }

    fn record_and_broadcast(
        &self,
        origin: tessera_protocol::Origin,
        mutation: tessera_protocol::JournalMutation,
        effect: tessera_protocol::Effect,
    ) {
        self.record_and_broadcast_correlated(origin, mutation, effect, None);
    }

    fn record_and_broadcast_correlated(
        &self,
        origin: tessera_protocol::Origin,
        mutation: tessera_protocol::JournalMutation,
        effect: tessera_protocol::Effect,
        correlation_id: Option<u64>,
    ) -> u64 {
        let effect = mutation.privacy_minimize_effect(effect);
        let mut journal = self.journal.lock().unwrap_or_else(|e| e.into_inner());
        let entry = journal.append_correlated(
            self.audit_start.elapsed().as_millis() as u64,
            tessera_audit::now_wall_ms(),
            correlation_id,
            origin,
            mutation,
            effect,
        );
        let seq = entry.seq;
        self.journal_broadcaster
            .broadcast(std::sync::Arc::new(entry.into()));
        seq
    }

    fn auth_event(
        &self,
        conn_id: Option<u64>,
        principal: &str,
        action: tessera_protocol::AgentAuthAction,
    ) {
        let origin = conn_id
            .map(|conn_id| tessera_protocol::Origin::ipc(conn_id, Some(principal)))
            .unwrap_or(tessera_protocol::Origin::Internal);
        self.audit_event(
            origin,
            tessera_protocol::JournalMutation::AgentAuth {
                principal: principal.to_owned(),
                action,
            },
        );
    }

    fn resource_grant_event(
        &self,
        origin: tessera_protocol::Origin,
        grant: &tessera_authority::authority::ResourceGrant,
        action: tessera_protocol::ResourceGrantAuditAction,
    ) {
        self.audit_event(
            origin,
            tessera_protocol::JournalMutation::ResourceGrant {
                session: grant.session,
                principal: grant.principal.clone(),
                capability: grant.capability,
                resource_kind: (&grant.resource).into(),
                action,
            },
        );
    }

    fn terminate_actor_session(
        &self,
        snapshot: tessera_authority::authority::ActorSessionSnapshot,
        action: tessera_protocol::ActorSessionAuditAction,
        origin: tessera_protocol::Origin,
    ) {
        let revoked_grants = self
            .resource_grants
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .revoke_session(snapshot.id);
        self.cancel_actor_waiters_for_connection(snapshot.connection_id, "Actor session ended");
        self.desktop_lease
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .disconnect(snapshot.connection_id);
        let _ = self.actor_disconnects.send(snapshot.connection_id);
        self.audit_event(
            origin.clone(),
            tessera_protocol::JournalMutation::ActorSession {
                session: snapshot.id,
                principal: snapshot.principal,
                action,
            },
        );
        for grant in revoked_grants {
            self.resource_grant_event(
                origin.clone(),
                &grant,
                tessera_protocol::ResourceGrantAuditAction::Revoked,
            );
        }
    }

    /// Timer-driven cleanup for Actors that make no further request after
    /// reaching their TTL or idle deadline.
    pub(super) fn expire_due_actor_sessions(&self) {
        self.expire_due_resource_grants();
        let expired = self
            .actor_sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .expire_due();
        for snapshot in expired {
            self.terminate_actor_session(
                snapshot,
                tessera_protocol::ActorSessionAuditAction::Expired,
                tessera_protocol::Origin::Internal,
            );
        }
    }

    fn expire_due_resource_grants(&self) {
        let expired = self
            .resource_grants
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .expire_due();
        for grant in expired {
            self.resource_grant_event(
                tessera_protocol::Origin::Internal,
                &grant,
                tessera_protocol::ResourceGrantAuditAction::Expired,
            );
        }
    }

    pub(super) fn set_windows(&self, windows: Vec<tessera_desktop::window::Window>) {
        *self.windows.write().unwrap_or_else(|e| e.into_inner()) = windows;
    }

    pub(super) fn set_all_windows(&self, windows: Vec<tessera_desktop::window::Window>) {
        *self.all_windows.write().unwrap_or_else(|e| e.into_inner()) = windows;
    }

    pub(super) fn set_window_owner_pids(
        &self,
        pids: std::collections::HashMap<tessera_desktop::window::WindowId, u32>,
    ) {
        *self
            .window_owner_pids
            .write()
            .unwrap_or_else(|e| e.into_inner()) = pids;
    }

    pub(super) fn set_workspaces(&self, snapshot: tessera_desktop::workspace::WorkspaceSnapshot) {
        *self.workspaces.write().unwrap_or_else(|e| e.into_inner()) = snapshot;
    }

    pub(super) fn set_outputs(&self, outputs: Vec<tessera_desktop::output::OutputInfo>) {
        *self.outputs.write().unwrap_or_else(|e| e.into_inner()) = outputs;
    }

    pub(super) fn set_output_vrr(&self, vrr: std::collections::BTreeMap<String, bool>) {
        *self.output_vrr.write().unwrap_or_else(|e| e.into_inner()) = vrr;
    }

    pub(super) fn set_interaction_domains(
        &self,
        snapshot: tessera_authority::interaction_domain::InteractionDomainSnapshot,
    ) {
        let previous = {
            let mut guard = self
                .interaction_domains
                .write()
                .unwrap_or_else(|e| e.into_inner());
            std::mem::replace(&mut *guard, snapshot.clone())
        };
        if previous.revision == snapshot.revision {
            return;
        }
        // ADR-0301: Record scoped ToplevelJoinedGroup and WindowClosed facts
        // and cancel waiters for paused/revoked domains at the authority boundary.
        let mut all_new_windows = std::collections::BTreeSet::new();
        for new_group in &snapshot.interaction_groups {
            let prev_windows = previous
                .interaction_groups
                .iter()
                .find(|g| g.id == new_group.id)
                .map(|g| &g.windows);
            for &window in &new_group.windows {
                all_new_windows.insert(window);
                if prev_windows.is_none_or(|prev| !prev.contains(&window)) {
                    let fact = tessera_protocol::ActorChangeFact::ToplevelJoinedGroup {
                        group: new_group.id,
                        window,
                    };
                    self.record_actor_change(new_group.control_interaction_domain, fact.clone());
                    for &observer in &new_group.observer_interaction_domains {
                        self.record_actor_change(observer, fact.clone());
                    }
                }
            }
        }
        for prev_group in &previous.interaction_groups {
            for &window in &prev_group.windows {
                if !all_new_windows.contains(&window) {
                    let fact = tessera_protocol::ActorChangeFact::WindowClosed { window };
                    self.record_actor_change(prev_group.control_interaction_domain, fact.clone());
                    for &observer in &prev_group.observer_interaction_domains {
                        self.record_actor_change(observer, fact.clone());
                    }
                }
            }
        }
        for previous_group in &previous.interaction_groups {
            if let Some(group) = snapshot
                .interaction_groups
                .iter()
                .find(|g| g.id == previous_group.id)
            {
                if group.control_interaction_domain != previous_group.control_interaction_domain {
                    self.cancel_actor_waiters_for_domain(
                        previous_group.control_interaction_domain,
                        "group handed off",
                    );
                }
                for observer in previous_group
                    .observer_interaction_domains
                    .difference(&group.observer_interaction_domains)
                {
                    self.cancel_actor_waiters_for_domain(*observer, "group observation ended");
                }
            }
        }
        for domain in &snapshot.interaction_domains {
            if previous
                .interaction_domains
                .iter()
                .any(|old| old.id == domain.id && old.state == domain.state)
            {
                continue;
            }
            if matches!(
                domain.state,
                tessera_authority::interaction_domain::InteractionDomainState::Paused
                    | tessera_authority::interaction_domain::InteractionDomainState::Revoked
            ) {
                self.cancel_actor_waiters_for_domain(
                    domain.id,
                    "interaction domain paused or revoked",
                );
            }
        }
    }

    pub(super) fn set_settings(&self, snapshot: tessera_protocol::SettingsSnapshot) {
        *self.settings.write().unwrap_or_else(|e| e.into_inner()) = snapshot;
    }

    /// Replace the `[ipc.scope_executables]` overlay (ADR-0128) on startup
    /// and after each live config reload.
    pub(super) fn set_scope_executables(
        &self,
        overlay: std::collections::HashMap<String, Vec<std::path::PathBuf>>,
    ) {
        *self
            .scope_executables
            .write()
            .unwrap_or_else(|e| e.into_inner()) = overlay;
    }

    pub(super) fn set_system_status(&self, snapshot: tessera_protocol::SystemStatus) {
        *self
            .system_status
            .write()
            .unwrap_or_else(|e| e.into_inner()) = snapshot;
    }

    /// Best-effort non-blocking publication of rolling frame telemetry so the
    /// realtime frame thread never contends with an IPC reader.
    pub(super) fn record_retry(&self, streak: u32) {
        self.retry_frames
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.max_retry_streak
            .fetch_max(streak, std::sync::atomic::Ordering::Relaxed);
    }

    pub(super) fn try_set_frame_stats(&self, snapshot: tessera_protocol::FrameStatsSnapshot) {
        if let Ok(mut guard) = self.frame_stats.try_write() {
            *guard = snapshot;
        }
    }
}

impl tessera_ipc::Handler for LiveState {
    /// The socket lives in `$XDG_RUNTIME_DIR` (user-only), so every local
    /// client is the user; grant all capabilities. The capability boundary
    /// becomes load-bearing for the M10 agent phase, where a scope narrows it.
    fn policy_caps(&self) -> tessera_protocol::ConnectionCapabilities {
        tessera_protocol::ConnectionCapabilities {
            query: true,
            control: true,
            input: true,
            session: true,
            interaction_domain: true,
        }
    }

    fn windows(&self) -> Vec<tessera_desktop::window::Window> {
        self.windows
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn all_windows(&self) -> Vec<tessera_desktop::window::Window> {
        self.all_windows
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn workspaces(&self) -> tessera_desktop::workspace::WorkspaceSnapshot {
        self.workspaces
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn notifications(&self) -> Vec<tessera_desktop::notify::Notification> {
        self.notifications
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .snapshot()
    }

    fn outputs(&self) -> Vec<tessera_desktop::output::OutputInfo> {
        self.outputs
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn enumerate_outputs(&self) -> Vec<tessera_protocol::schema::OutputInfo> {
        let outputs = self.outputs();
        let vrr = self
            .output_vrr
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        tessera_protocol::schema::OutputInfo::project_with_vrr(&outputs, &vrr)
    }

    fn journal_since(&self, since: u64) -> tessera_protocol::JournalSnapshot {
        self.journal
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .since(since)
            .into()
    }

    fn publish_event(
        &self,
        conn_id: u64,
        principal: Option<&str>,
        topic: tessera_protocol::EventTopic,
        source: String,
        kind: String,
        correlation_id: Option<u64>,
        detail: Option<serde_json::Value>,
    ) -> Result<u64, String> {
        let origin = tessera_protocol::Origin::ipc(conn_id, principal);
        let seq = self.record_and_broadcast_correlated(
            origin,
            tessera_protocol::JournalMutation::External {
                topic,
                source,
                kind,
                detail,
            },
            tessera_protocol::Effect::Applied,
            correlation_id,
        );
        Ok(seq)
    }

    fn interaction_domains(
        &self,
    ) -> tessera_authority::interaction_domain::InteractionDomainSnapshot {
        self.interaction_domains
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn settings(&self) -> tessera_protocol::SettingsSnapshot {
        self.settings
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn system_status(&self) -> tessera_protocol::SystemStatus {
        self.system_status
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn frame_stats(&self) -> tessera_protocol::FrameStatsSnapshot {
        let mut snap = self
            .frame_stats
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        snap.retry_frames = self.retry_frames.load(std::sync::atomic::Ordering::Relaxed);
        snap.max_retry_streak = self
            .max_retry_streak
            .load(std::sync::atomic::Ordering::Relaxed);
        snap
    }

    fn flight_recorder_start(
        &self,
        facets: u32,
        duration_ms: u32,
        trigger: Option<tessera_telemetry::FlightTrigger>,
    ) -> Result<tessera_telemetry::FlightLease, String> {
        let now_us = tessera_wayland::monotonic_ns() / 1_000;
        tessera_telemetry::start_lease(facets, duration_ms, trigger, now_us)
            .ok_or_else(|| "at least one valid telemetry facet must be requested".into())
    }

    fn flight_recorder_snapshot(
        &self,
        lease_id: u64,
        stop: bool,
        metadata_only: bool,
    ) -> Result<tessera_telemetry::FlightSnapshot, String> {
        let now_us = tessera_wayland::monotonic_ns() / 1_000;
        tessera_telemetry::snapshot_lease(lease_id, stop, metadata_only, now_us)
            .ok_or_else(|| format!("no active flight recorder lease matching id {lease_id}"))
    }

    fn flight_recorder_stop(&self, lease_id: u64) -> bool {
        tessera_telemetry::stop_lease(lease_id)
    }

    fn authorize_interaction_domain_action(
        &self,
        scope: &tessera_protocol::Scope,
        action: &tessera_protocol::InteractionDomainAction,
    ) -> Result<(), String> {
        let snapshot = self
            .interaction_domains
            .read()
            .unwrap_or_else(|e| e.into_inner());
        authorize_interaction_domain_action_against_snapshot(scope, action, &snapshot)
    }

    fn audit_refusal(
        &self,
        conn_id: u64,
        subject: Option<&str>,
        mutation: tessera_protocol::JournalMutation,
        reason: String,
    ) {
        self.record_and_broadcast(
            tessera_protocol::Origin::ipc(conn_id, subject),
            mutation,
            tessera_protocol::Effect::Refused { reason },
        );
    }

    fn audit_capability_use(
        &self,
        conn_id: u64,
        subject: Option<&str>,
        session: tessera_authority::authority::ActorSessionId,
        capability: tessera_protocol::ActorCapability,
        action: tessera_protocol::CapabilityUseAction,
        effect: tessera_protocol::Effect,
    ) {
        self.record_and_broadcast(
            tessera_protocol::Origin::ipc(conn_id, subject),
            tessera_protocol::JournalMutation::CapabilityUse {
                session,
                principal: subject.and_then(|value| {
                    tessera_authority::authority::ActorPrincipal::new(value).ok()
                }),
                capability,
                action,
            },
            effect,
        );
    }

    fn actor_view_current(
        &self,
        principal: Option<&tessera_authority::authority::ActorPrincipal>,
        domain: tessera_authority::interaction_domain::InteractionDomainId,
        cursor: &str,
    ) -> bool {
        self.interaction_domains
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .interaction_domains
            .iter()
            .any(|d| {
                d.id == domain
                    && d.state
                        == tessera_authority::interaction_domain::InteractionDomainState::Active
            })
            && self
                .actor_control_plane
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .change_log
                .validate_cursor(principal, domain, cursor)
                .is_ok()
    }

    fn capture_security_active(&self) -> bool {
        self.capture_delivery_gate
            .load(std::sync::atomic::Ordering::Acquire)
    }

    fn command(
        &self,
        conn_id: u64,
        subject: Option<&str>,
        cmd: tessera_protocol::Command,
    ) -> Result<(), String> {
        self.commands.submit(IpcCommandRequest {
            desktop_generation: self.command_generation(
                conn_id,
                subject,
                std::slice::from_ref(&cmd),
            )?,
            origin: tessera_protocol::Origin::ipc(conn_id, subject),
            command: cmd,
        })
    }

    fn transact(
        &self,
        conn_id: u64,
        subject: Option<&str>,
        expected_journal_seq: Option<u64>,
        expected_interaction_domain_revision: Option<u64>,
        ops: Vec<tessera_protocol::Command>,
    ) -> Result<tessera_protocol::TransactResult, String> {
        let deadline = std::time::Instant::now() + FRAME_REQUEST_TIMEOUT;
        let (reply, receipt) = mutation_receipt(deadline);
        self.transacts.submit(TransactRequest {
            desktop_generation: self.command_generation(conn_id, subject, &ops)?,
            origin: tessera_protocol::Origin::ipc(conn_id, subject),
            expected_journal_seq,
            expected_interaction_domain_revision,
            ops,
            reply,
        })?;
        receipt.wait("transaction")
    }

    fn system_action(
        &self,
        conn_id: u64,
        subject: Option<&str>,
        action: tessera_protocol::SystemAction,
    ) -> Result<(), String> {
        let deadline = std::time::Instant::now() + FRAME_REQUEST_TIMEOUT;
        let (reply, receipt) = mutation_receipt(deadline);
        self.system_controls.submit(SystemControlRequest {
            origin: tessera_protocol::Origin::ipc(conn_id, subject),
            action,
            reply,
        })?;
        receipt.wait("system control")
    }

    fn resolve_scope(&self, name: &str) -> Option<tessera_protocol::Scope> {
        self.scopes
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(name)
            .cloned()
    }

    fn peer_executable(&self, pid: u32) -> Option<std::path::PathBuf> {
        // Same resolution as the trait default, but with the failure reason
        // kept: an EACCES here means the claimant is non-dumpable (its
        // /proc/<pid>/exe is unreadable even to us), which is exactly the
        // case an operator must distinguish from a mismatched allowlist.
        // The scope claim fails closed either way.
        match std::fs::read_link(format!("/proc/{pid}/exe")) {
            Ok(link) => {
                let text = link.to_str()?;
                Some(std::path::PathBuf::from(
                    text.strip_suffix(" (deleted)").unwrap_or(text),
                ))
            }
            Err(error) => {
                log::warn!("ipc: cannot resolve the peer executable of pid {pid}: {error}");
                None
            }
        }
    }

    fn builtin_scope_permitted(&self, name: &str, peer_exe: Option<&std::path::Path>) -> bool {
        let permitted = peer_exe.is_some_and(|peer_exe| {
            // A configured `[ipc.scope_executables]` entry replaces the
            // compiled-in defaults for its scope (ADR-0128).
            let allowlist = self
                .scope_executables
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .get(name)
                .cloned()
                .or_else(|| builtin_scope_executables(name));
            allowlist.is_some_and(|allowlist| scope_exe_permitted(&allowlist, peer_exe))
        });
        if !permitted {
            // The journal carries the matching ScopeClaim refusal; the log
            // line keeps the diagnostic (which executable tried) local.
            log::warn!(
                "ipc: built-in scope '{name}' claim refused for peer executable {peer_exe:?}"
            );
        }
        permitted
    }

    fn window_owned_by_peer(
        &self,
        peer_pid: u32,
        window: tessera_desktop::window::WindowId,
    ) -> bool {
        self.window_owner_pids
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&window)
            .copied()
            == Some(peer_pid)
    }

    fn attenuate_delegated_scope(
        &self,
        broker: tessera_protocol::Scope,
        subject: &tessera_protocol::AppIdentity,
    ) -> tessera_protocol::Scope {
        let engine = self.policy_engine.read().unwrap_or_else(|e| e.into_inner());
        let subject_principal = tessera_authority::authority::Principal::App {
            identity: subject.clone(),
        };
        let ctx = tessera_authority::authority::AuthorizationContext {
            locked: !self
                .capture_delivery_gate
                .load(std::sync::atomic::Ordering::Acquire),
            vt_active: true,
            ..tessera_authority::authority::AuthorizationContext::default()
        };
        let mut attenuated_ops = Vec::new();
        let mut attenuated_ask_ops = Vec::new();
        if let Some(broker_ops) = broker.ops {
            for cap in broker_ops {
                if let Some((action, resource)) = cap.to_action_resource() {
                    match engine.authorize(&subject_principal, action, &resource, &ctx) {
                        tessera_authority::authority::PolicyDecision::Permit { .. } => {
                            attenuated_ops.push(cap);
                        }
                        tessera_authority::authority::PolicyDecision::Ask { .. } => {
                            attenuated_ask_ops.push(cap);
                        }
                        tessera_authority::authority::PolicyDecision::Deny { .. } => {}
                    }
                }
            }
        }
        if let Some(broker_ask) = broker.ask_ops {
            for cap in broker_ask {
                if attenuated_ask_ops.contains(&cap) || attenuated_ops.contains(&cap) {
                    continue;
                }
                if let Some((action, resource)) = cap.to_action_resource() {
                    match engine.authorize(&subject_principal, action, &resource, &ctx) {
                        tessera_authority::authority::PolicyDecision::Permit { .. }
                        | tessera_authority::authority::PolicyDecision::Ask { .. } => {
                            attenuated_ask_ops.push(cap);
                        }
                        tessera_authority::authority::PolicyDecision::Deny { .. } => {}
                    }
                }
            }
        }
        tessera_protocol::Scope {
            ops: Some(attenuated_ops),
            ask_ops: (!attenuated_ask_ops.is_empty()).then_some(attenuated_ask_ops),
            ..broker
        }
    }

    fn agent_lookup(
        &self,
        credential: &str,
    ) -> Option<tessera_authority::authority::AgentIdentity> {
        self.agent_auth
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .lookup(credential)
    }

    fn refresh_agent_identity(
        &self,
        principal: &str,
    ) -> Result<Option<tessera_authority::authority::AgentIdentity>, String> {
        self.agent_auth
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .identity_for_principal(principal)
            .map(Some)
            .ok_or_else(|| "agent principal was forgotten".into())
    }

    fn start_actor_session(
        &self,
        conn_id: u64,
        principal: Option<&str>,
        policy: tessera_authority::authority::ActorSessionPolicy,
    ) -> Result<tessera_authority::authority::ActorSessionSnapshot, String> {
        let principal = principal
            .map(tessera_authority::authority::ActorPrincipal::new)
            .transpose()
            .map_err(str::to_owned)?;
        let snapshot = self
            .actor_sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .start(conn_id, principal, policy)?;
        self.audit_event(
            tessera_protocol::Origin::ipc(
                conn_id,
                snapshot
                    .principal
                    .as_ref()
                    .map(|principal| principal.as_ref()),
            ),
            tessera_protocol::JournalMutation::ActorSession {
                session: snapshot.id,
                principal: snapshot.principal.clone(),
                action: tessera_protocol::ActorSessionAuditAction::Started,
            },
        );
        Ok(snapshot)
    }

    fn authorize_actor_session(
        &self,
        session: tessera_authority::authority::ActorSessionId,
    ) -> Result<(), String> {
        let result = self
            .actor_sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .authorize(session)
            .map(|_| ());
        if result.is_err() {
            self.expire_due_actor_sessions();
        }
        result
    }

    fn issue_resource_grant(
        &self,
        session: tessera_authority::authority::ActorSessionId,
        principal: Option<&str>,
        resource: tessera_authority::authority::ActorResource,
        ttl: std::time::Duration,
        uses: u32,
        confirm_exact_resource: bool,
    ) -> Result<tessera_authority::authority::ResourceGrant, String> {
        self.expire_due_resource_grants();
        resource.validate().map_err(str::to_owned)?;
        let principal = principal
            .map(tessera_authority::authority::ActorPrincipal::new)
            .transpose()
            .map_err(str::to_owned)?;
        let session_snapshot = self
            .actor_sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .authorize(session)?;
        if session_snapshot.principal.as_ref() != principal.as_ref() {
            return Err("resource grant Actor binding does not match the live session".into());
        }
        let conn_id = session_snapshot.connection_id;
        if confirm_exact_resource {
            let (title, body, accept_label) = resource_confirmation(&resource);
            if self.pick_confirm(conn_id, title, body, accept_label, None)?
                != tessera_protocol::ConfirmPickResult::Confirmed
            {
                return Err("resource grant was not confirmed".into());
            }
        }
        let grant = self
            .resource_grants
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .issue(
                session,
                principal,
                resource.required_capability(),
                resource,
                ttl,
                uses,
            )?;
        self.resource_grant_event(
            tessera_protocol::Origin::ipc(
                conn_id,
                grant.principal.as_ref().map(|principal| principal.as_ref()),
            ),
            &grant,
            tessera_protocol::ResourceGrantAuditAction::Issued,
        );
        Ok(grant)
    }

    fn consume_resource_grant(
        &self,
        session: tessera_authority::authority::ActorSessionId,
        principal: Option<&str>,
        id: &tessera_authority::authority::ResourceGrantId,
        resource: &tessera_authority::authority::ActorResource,
    ) -> Result<tessera_authority::authority::ResourceGrant, String> {
        self.expire_due_resource_grants();
        let session_snapshot = self
            .actor_sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .authorize(session)?;
        let principal = principal
            .map(tessera_authority::authority::ActorPrincipal::new)
            .transpose()
            .map_err(str::to_owned)?;
        if session_snapshot.principal.as_ref() != principal.as_ref() {
            return Err("resource grant Actor binding does not match the live session".into());
        }
        let grant = self
            .resource_grants
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .consume(session, principal.as_ref(), id, resource)?;
        self.resource_grant_event(
            tessera_protocol::Origin::ipc(
                session_snapshot.connection_id,
                grant.principal.as_ref().map(|principal| principal.as_ref()),
            ),
            &grant,
            tessera_protocol::ResourceGrantAuditAction::Consumed,
        );
        Ok(grant)
    }

    fn revoke_resource_grant(
        &self,
        session: tessera_authority::authority::ActorSessionId,
        principal: Option<&str>,
        id: &tessera_authority::authority::ResourceGrantId,
    ) -> Result<(), String> {
        let session_snapshot = self
            .actor_sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .authorize(session)?;
        let principal = principal
            .map(tessera_authority::authority::ActorPrincipal::new)
            .transpose()
            .map_err(str::to_owned)?;
        if session_snapshot.principal.as_ref() != principal.as_ref() {
            return Err("resource grant Actor binding does not match the live session".into());
        }
        let grant = self
            .resource_grants
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .revoke(session, principal.as_ref(), id)?;
        self.resource_grant_event(
            tessera_protocol::Origin::ipc(
                session_snapshot.connection_id,
                grant.principal.as_ref().map(|principal| principal.as_ref()),
            ),
            &grant,
            tessera_protocol::ResourceGrantAuditAction::Revoked,
        );
        Ok(())
    }

    fn lockdown(&self) -> bool {
        self.lockdown
    }

    fn pair_agent(
        &self,
        conn_id: u64,
        label: Option<&str>,
        requested: &[tessera_protocol::ActorCapability],
    ) -> Result<tessera_authority::authority::PairedAgent, String> {
        {
            let auth = self.agent_auth.read().unwrap_or_else(|e| e.into_inner());
            if auth.is_denied(label) {
                return Err("agent pairing was denied earlier in this session".into());
            }
        }
        let collision = label
            .map(|label| {
                self.agent_auth
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .label_collision(label)
            })
            .unwrap_or(false);
        let title = format!(
            "{} wants to borrow desktop capabilities",
            label.unwrap_or("An agent")
        );
        let warning = collision
            .then(|| "A different installation already registered under this name.".to_owned());
        let families = capability_families(requested)
            .into_iter()
            .map(|family| tessera_shell::component::CapabilityFamily {
                key: family.key.to_owned(),
                label: family.label.to_owned(),
                members: family
                    .members
                    .into_iter()
                    .map(|member| tessera_shell::component::CapabilityGroup {
                        key: member.key.to_owned(),
                        label: member.label.to_owned(),
                        gated: member.gated,
                        enabled: true,
                    })
                    .collect(),
            })
            .collect();
        let deadline = std::time::Instant::now() + PICK_TIMEOUT;
        let (reply_tx, reply_rx) = std::sync::mpsc::channel();
        self.capability_pick_controls
            .submit(CapabilityPickControlRequest {
                conn_id,
                action: CapabilityPickControl::Start {
                    deadline,
                    params: tessera_shell::component::CapabilityPickParams {
                        title,
                        warning,
                        families,
                    },
                    reply: reply_tx,
                },
            })?;
        // The pairing prompt parks like the picks; the timeout closes the
        // chrome so it never lingers for a dead requester.
        match reply_rx.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())) {
            Ok(Ok(tessera_shell::component::CapabilityPickResult {
                approved: Some(keys),
            })) => {
                let ops: Vec<tessera_protocol::ActorCapability> = keys
                    .iter()
                    .filter_map(|key| tessera_protocol::ActorCapability::from_name(key))
                    .collect();
                let paired = self
                    .agent_auth
                    .write()
                    .unwrap_or_else(|e| e.into_inner())
                    .issue_reviewed(label, requested, ops)?;
                self.auth_event(
                    Some(conn_id),
                    &paired.principal,
                    tessera_protocol::AgentAuthAction::Paired,
                );
                Ok(paired)
            }
            Ok(Ok(tessera_shell::component::CapabilityPickResult { approved: None })) => {
                self.agent_auth
                    .write()
                    .unwrap_or_else(|e| e.into_inner())
                    .deny(label);
                Err("pairing denied by the user".into())
            }
            Ok(Err(message)) => Err(message),
            Err(_) => {
                self.capability_pick_controls
                    .deliver_cleanup(CapabilityPickControlRequest {
                        conn_id,
                        action: CapabilityPickControl::Cancel,
                    });
                Err("pairing timed out".into())
            }
        }
    }

    fn grant_for(&self, principal: &str, op: tessera_protocol::ActorCapability) -> Option<bool> {
        self.grants
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .decision_for(principal, op)
    }

    fn request_grant(
        &self,
        conn_id: u64,
        principal: &str,
        op: tessera_protocol::ActorCapability,
    ) -> Result<bool, String> {
        let (label, takeover) = {
            let registry = self.agent_auth.read().map_err(|_| "registry unavailable")?;
            let record = registry
                .principals()
                .iter()
                .find(|record| record.id == principal);
            (
                record.and_then(|r| r.label.clone()),
                record.is_some_and(|r| {
                    r.gated
                        .contains(&tessera_protocol::ActorCapability::ControlDesktop)
                }),
            )
        };
        if takeover && !independent_of_desktop(&op) {
            return self.confirm_desktop_operation(conn_id, principal, op);
        }
        let title = format!(
            "Allow {} to borrow a sensitive capability?",
            label.as_deref().unwrap_or(principal)
        );
        let body = format!(
            "{}\n\nAllow once: just this time.\nThis session: until you log out.\nAlways: \
             remembered across sessions.\nDeny: refused for this session.",
            op.label()
        );
        let deadline = std::time::Instant::now() + PICK_TIMEOUT;
        let (reply_tx, reply_rx) = std::sync::mpsc::channel();
        self.confirm_pick_controls
            .submit(ConfirmPickControlRequest {
                conn_id,
                action: ConfirmPickControl::Start {
                    deadline,
                    title,
                    body,
                    accept_label: None,
                    remember_label: None,
                    style: tessera_shell::component::ConfirmPickStyle::Grant,
                    reply: reply_tx,
                },
            })?;
        // The grant prompt parks like the picks; the timeout closes the
        // chrome so it never lingers for a dead requester.
        match reply_rx.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())) {
            Ok(Ok((tessera_shell::component::ConfirmAnswer::AllowOnce, _))) => {
                self.auth_event(
                    Some(conn_id),
                    principal,
                    tessera_protocol::AgentAuthAction::Granted {
                        op,
                        persistence: tessera_protocol::GrantPersistence::Once,
                    },
                );
                Ok(true)
            }
            Ok(Ok((tessera_shell::component::ConfirmAnswer::AllowSession, _))) => {
                self.grants
                    .write()
                    .unwrap_or_else(|e| e.into_inner())
                    .record(principal, op, true, true)?;
                self.auth_event(
                    Some(conn_id),
                    principal,
                    tessera_protocol::AgentAuthAction::Granted {
                        op,
                        persistence: tessera_protocol::GrantPersistence::Session,
                    },
                );
                Ok(true)
            }
            Ok(Ok((tessera_shell::component::ConfirmAnswer::AllowAlways, _))) => {
                self.grants
                    .write()
                    .unwrap_or_else(|e| e.into_inner())
                    .record(principal, op, true, false)?;
                self.auth_event(
                    Some(conn_id),
                    principal,
                    tessera_protocol::AgentAuthAction::Granted {
                        op,
                        persistence: tessera_protocol::GrantPersistence::Always,
                    },
                );
                Ok(true)
            }
            Ok(Ok(_)) => {
                self.grants
                    .write()
                    .unwrap_or_else(|e| e.into_inner())
                    .record(principal, op, false, true)?;
                self.auth_event(
                    Some(conn_id),
                    principal,
                    tessera_protocol::AgentAuthAction::Granted {
                        op,
                        persistence: tessera_protocol::GrantPersistence::DeniedSession,
                    },
                );
                Ok(false)
            }
            Ok(Err(message)) => Err(message),
            Err(_) => {
                self.confirm_pick_controls
                    .deliver_cleanup(ConfirmPickControlRequest {
                        conn_id,
                        action: ConfirmPickControl::Cancel,
                    });
                Err("grant request timed out".into())
            }
        }
    }

    fn authorize_interaction_domain_action_granted(
        &self,
        scope: &tessera_protocol::Scope,
        action: &tessera_protocol::InteractionDomainAction,
    ) -> Result<(), String> {
        let snapshot = self
            .interaction_domains
            .read()
            .unwrap_or_else(|e| e.into_inner());
        authorize_interaction_domain_action_granted_against_snapshot(scope, action, &snapshot)
    }

    fn agent_principals(&self) -> Vec<tessera_protocol::AgentPrincipalInfo> {
        self.agent_auth
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .principals()
            .iter()
            .map(|record| tessera_protocol::AgentPrincipalInfo {
                principal: record.id.clone(),
                label: record.label.clone(),
                pregranted: record.pregranted.clone(),
                gated: record.gated.clone(),
                created_at: record.created_at,
            })
            .collect()
    }

    fn agent_grants(&self, principal: Option<&str>) -> Vec<tessera_protocol::AgentGrantInfo> {
        self.grants
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .list(principal)
    }

    fn rename_agent_principal(&self, principal: &str, label: Option<&str>) -> Result<(), String> {
        self.agent_auth
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .rename(principal, label)?;
        self.auth_event(None, principal, tessera_protocol::AgentAuthAction::Renamed);
        Ok(())
    }

    fn forget_agent_principal(&self, principal: &str) -> Result<(), String> {
        self.agent_auth
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .forget(principal)?;
        self.grants
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .forget_principal(principal);
        self.cancel_actor_waiters_for_subject(principal, "principal forgotten");
        let principal =
            tessera_authority::authority::ActorPrincipal::new(principal).map_err(str::to_owned)?;
        let revoked = self
            .actor_sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .revoke_principal(&principal);
        for snapshot in revoked {
            self.terminate_actor_session(
                snapshot,
                tessera_protocol::ActorSessionAuditAction::PrincipalRevoked,
                tessera_protocol::Origin::Internal,
            );
        }
        // Defensive cleanup for records from an older runtime that may not
        // have had a retained live-session entry. Current grants are always
        // session-bound, so this is normally empty.
        for grant in self
            .resource_grants
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .revoke_principal(&principal)
        {
            self.resource_grant_event(
                tessera_protocol::Origin::Internal,
                &grant,
                tessera_protocol::ResourceGrantAuditAction::Revoked,
            );
        }
        self.auth_event(
            None,
            principal.as_ref(),
            tessera_protocol::AgentAuthAction::Forgotten,
        );
        Ok(())
    }

    fn set_agent_ceiling(
        &self,
        principal: &str,
        pregranted: &[tessera_protocol::ActorCapability],
        gated: &[tessera_protocol::ActorCapability],
    ) -> Result<(), String> {
        self.agent_auth
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .set_ceiling(principal, pregranted.to_vec(), gated.to_vec())?;
        self.cancel_desktop_lease(principal);
        self.cancel_actor_waiters_for_subject(principal, "agent ceiling changed");
        self.auth_event(
            None,
            principal,
            tessera_protocol::AgentAuthAction::CeilingChanged,
        );
        Ok(())
    }

    fn register_agent(
        &self,
        label: Option<&str>,
        pregranted: &[tessera_protocol::ActorCapability],
        gated: &[tessera_protocol::ActorCapability],
    ) -> Result<(String, String), String> {
        let (principal, credential) = self
            .agent_auth
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .register(label, pregranted.to_vec(), gated.to_vec())?;
        self.auth_event(None, &principal, tessera_protocol::AgentAuthAction::Paired);
        Ok((principal, credential))
    }

    fn revoke_agent_grant(
        &self,
        principal: &str,
        op: tessera_protocol::ActorCapability,
    ) -> Result<(), String> {
        self.grants
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .revoke(principal, op)?;
        if op == tessera_protocol::ActorCapability::ControlDesktop || !independent_of_desktop(&op) {
            self.cancel_desktop_lease(principal);
        }
        self.cancel_actor_waiters_for_subject(principal, "agent grant revoked");
        self.auth_event(
            None,
            principal,
            tessera_protocol::AgentAuthAction::GrantRevoked { op },
        );
        Ok(())
    }

    fn desktop_generation(&self, connection: u64, principal: &str) -> Option<u64> {
        let now = std::time::Instant::now();
        let lease = self.desktop_lease.lock().ok()?;
        let actor = lease.owner(now)?;
        if actor.connection_id != connection || actor.principal.as_deref() != Some(principal) {
            return None;
        }
        lease.generation(now)
    }

    fn desktop_control(
        &self,
        connection: u64,
        principal: &str,
        lease_deadline: std::time::Instant,
        operation: tessera_protocol::DesktopAction,
    ) -> Result<tessera_protocol::DesktopReport, String> {
        let (actor, _) = self.actor_binding(connection, Some(principal))?;
        let consent = if matches!(operation, tessera_protocol::DesktopAction::Start) {
            if !self.desktop_authorized(&actor) {
                return Err("desktop control ceiling revoked".into());
            }
            if !self
                .desktop_lease
                .lock()
                .map_err(|_| "desktop control unavailable")?
                .can_start(&actor, std::time::Instant::now())
            {
                return Err("desktop control already reserved".into());
            }
            let label = self
                .agent_auth
                .read()
                .map_err(|_| "registry unavailable")?
                .principals()
                .iter()
                .find(|entry| entry.id == principal)
                .and_then(|entry| entry.label.clone())
                .unwrap_or_else(|| principal.into());
            let label: String = label.chars().filter(|c| !c.is_control()).take(32).collect();
            let body = format!(
                "Agent {label}\nID {principal}\n\
                Can see your screen, operate apps and switch\n\
                workspaces for up to 5 minutes.\n\
                Move or type to pause. Esc ends control."
            );
            let result = self.confirm_with_style(
                connection,
                "Allow desktop control?".into(),
                body,
                Some("Allow".into()),
                tessera_shell::component::ConfirmPickStyle::Desktop,
            )?;
            Some(DesktopConsent {
                epoch: result.ok_or("desktop control declined")?,
                resume_from: None,
            })
        } else {
            None
        };
        let (reply, receipt) =
            mutation_receipt(lease_deadline.min(std::time::Instant::now() + FRAME_REQUEST_TIMEOUT));
        self.desktop_requests.submit(DesktopRequest {
            actor,
            lease_deadline,
            operation,
            consent,
            reply,
        })?;
        receipt.wait("desktop control")
    }

    fn capture_output(
        &self,
        region: Option<tessera_primitives::Rect>,
    ) -> Result<tessera_ipc::CaptureOutputPayload, String> {
        let deadline = std::time::Instant::now() + FRAME_REQUEST_TIMEOUT;
        let (reply_tx, reply_rx) = std::sync::mpsc::channel();
        self.capture.submit(CaptureRequest {
            deadline,
            reply: reply_tx,
            region,
        })?;
        // The main loop answers after the next frame; two seconds is far
        // beyond any frame budget and bounds a wedged-GPU stall.
        reply_rx
            .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
            .map_err(|_| "capture timed out".to_owned())?
    }

    fn interaction_domain_action(
        &self,
        conn_id: u64,
        subject: Option<&str>,
        action: tessera_protocol::InteractionDomainAction,
    ) -> Result<tessera_protocol::InteractionDomainActionResult, String> {
        let deadline = std::time::Instant::now() + FRAME_REQUEST_TIMEOUT;
        let (reply, receipt) = mutation_receipt(deadline);
        self.interaction_domain_controls
            .submit(InteractionDomainControlRequest {
                origin: tessera_protocol::Origin::ipc(conn_id, subject),
                subject: subject.map(str::to_owned),
                action,
                reply,
            })?;
        receipt.wait("Interaction Domain operation")
    }

    fn settings_action(
        &self,
        conn_id: u64,
        subject: Option<&str>,
        expected_revision: Option<u64>,
        action: tessera_protocol::SettingsAction,
    ) -> Result<tessera_protocol::SettingsReceipt, String> {
        let deadline = std::time::Instant::now() + FRAME_REQUEST_TIMEOUT;
        let (reply, receipt) = mutation_receipt(deadline);
        self.settings_controls.submit(SettingsControlRequest {
            origin: tessera_protocol::Origin::ipc(conn_id, subject),
            expected_revision,
            action,
            reply,
        })?;
        receipt.wait("settings operation")
    }

    fn set_wallpaper(&self, _conn_id: u64, path: std::path::PathBuf) -> Result<(), String> {
        if wallpaper_loader::is_glb(&path) {
            return Err("glTF wallpapers require configured 3D mode".into());
        }
        let deadline = std::time::Instant::now() + WALLPAPER_REQUEST_TIMEOUT;
        let (reply, receipt) = mutation_receipt(deadline);
        self.wallpaper_controls
            .submit(WallpaperControlRequest { path, reply })?;
        receipt.wait("wallpaper operation")
    }

    fn capture_interaction_domain(
        &self,
        conn_id: u64,
        subject: Option<&str>,
        interaction_domain: tessera_authority::interaction_domain::InteractionDomainId,
        region: Option<tessera_primitives::Rect>,
    ) -> Result<tessera_ipc::CaptureInteractionDomainPayload, String> {
        let deadline = std::time::Instant::now() + FRAME_REQUEST_TIMEOUT;
        let (reply_tx, reply_rx) = std::sync::mpsc::channel();
        let (actor, session) = self.actor_binding(conn_id, subject)?;
        let in_flight = self
            .captures_in_flight
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            + 1;
        let result = self
            .interaction_domain_capture
            .submit(InteractionDomainCaptureRequest {
                deadline,
                actor,
                max_observations: session.max_observations as usize,
                interaction_domain,
                reply: reply_tx,
                region,
            })
            .and_then(|()| {
                reply_rx
                    .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                    .map_err(|_| "interaction_domain capture timed out".to_owned())?
            });
        self.captures_in_flight
            .fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
        log::trace!(target: "tessera::computer_use",
            "capture finish_ns={} in_flight={in_flight} ok={} elapsed_us={}",
            tessera_wayland::monotonic_ns(), result.is_ok(),
            (deadline - FRAME_REQUEST_TIMEOUT).elapsed().as_micros());
        result
    }

    fn capture_window(
        &self,
        _conn_id: u64,
        _subject: Option<&str>,
        window: tessera_desktop::window::WindowId,
    ) -> Result<tessera_ipc::CaptureWindowPayload, String> {
        let deadline = std::time::Instant::now() + FRAME_REQUEST_TIMEOUT;
        let (reply_tx, reply_rx) = std::sync::mpsc::channel();
        self.window_capture.submit(WindowCaptureRequest {
            deadline,
            window,
            reply: reply_tx,
        })?;
        reply_rx
            .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
            .map_err(|_| "window capture timed out".to_owned())?
    }

    fn window_capture_target_exists(&self, window: tessera_desktop::window::WindowId) -> bool {
        self.all_windows
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|candidate| candidate.id == window)
    }

    fn observe_interaction_domain(
        &self,
        conn_id: u64,
        subject: Option<&str>,
        interaction_domain: tessera_authority::interaction_domain::InteractionDomainId,
    ) -> Result<tessera_protocol::InteractionDomainObservation, String> {
        let deadline = std::time::Instant::now() + FRAME_REQUEST_TIMEOUT;
        let (reply_tx, reply_rx) = std::sync::mpsc::channel();
        let (actor, session) = self.actor_binding(conn_id, subject)?;
        self.interaction_domain_observe
            .submit(InteractionDomainObserveRequest {
                deadline,
                actor,
                max_observations: session.max_observations as usize,
                interaction_domain,
                reply: reply_tx,
            })?;
        reply_rx
            .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
            .map_err(|_| "InteractionDomain observation timed out".to_owned())?
    }

    fn act_in_interaction_domain(
        &self,
        conn_id: u64,
        subject: Option<&str>,
        scope_name: Option<&str>,
        scope: tessera_protocol::Scope,
        intent: tessera_protocol::ActorActionIntent,
    ) -> tessera_ipc::ActInInteractionDomainOutcome {
        let (actor, _) = match self.actor_binding(conn_id, subject) {
            Ok(binding) => binding,
            Err(error) => return tessera_ipc::ActInInteractionDomainOutcome::Error(error),
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(7);
        let (reply, receipt) = mutation_receipt(deadline);
        if let Err(error) = self
            .actor_actions
            .submit(InteractionDomainActorActionRequest {
                actor,
                scope_name: scope_name.map(str::to_owned),
                scope,
                origin: tessera_protocol::Origin::ipc(conn_id, subject),
                intent,
                reply,
            })
        {
            return tessera_ipc::ActInInteractionDomainOutcome::Error(error);
        }
        match receipt.wait("Actor action") {
            Ok(outcome) => outcome,
            Err(error) => tessera_ipc::ActInInteractionDomainOutcome::Error(error),
        }
    }

    fn lookup_actor_action(
        &self,
        conn_id: u64,
        subject: Option<&str>,
        _scope_name: Option<&str>,
        scope: tessera_protocol::Scope,
        interaction_domain: tessera_authority::interaction_domain::InteractionDomainId,
        key: tessera_protocol::ActorActionKey,
    ) -> Result<tessera_protocol::ActionDisposition, String> {
        let (actor, _) = self.actor_binding(conn_id, subject)?;
        let plane = self
            .actor_control_plane
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        plane
            .dispositions
            .lookup(
                actor.principal.as_ref(),
                interaction_domain,
                key,
                |d| scope.permits_interaction_domain(d),
                |w| scope.permits_window(w),
            )
            .map_err(str::to_owned)
    }

    fn wait_for_interaction_domain_change(
        &self,
        conn_id: u64,
        subject: Option<&str>,
        _scope_name: Option<&str>,
        scope: tessera_protocol::Scope,
        interaction_domain: tessera_authority::interaction_domain::InteractionDomainId,
        after_cursor: String,
        predicate: tessera_protocol::ActorWaitPredicate,
        timeout_ms: u64,
    ) -> Result<tessera_protocol::ActorWaitOutcome, String> {
        let (actor, _) = self.actor_binding(conn_id, subject)?;
        let bounded_timeout =
            std::time::Duration::from_millis(timeout_ms.min(MAX_ACTOR_WAIT_TIMEOUT_MS));
        let (tx, rx) = std::sync::mpsc::channel();
        let waiter_id = {
            let mut plane = self
                .actor_control_plane
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            // ADR-0301: Serialize retained-change check and waiter registration
            // under the same boundary so immediate commits are never missed.
            match plane.change_log.check_retained(
                actor.principal.as_ref(),
                interaction_domain,
                &after_cursor,
                &predicate,
                |w| scope.permits_window(w),
            ) {
                Ok(Some((fact, view_cursor))) => {
                    return Ok(tessera_protocol::ActorWaitOutcome::Matched { fact, view_cursor });
                }
                Err(reason) => {
                    return Ok(tessera_protocol::ActorWaitOutcome::Gap { reason });
                }
                Ok(None) => {}
            }
            if bounded_timeout.is_zero() {
                let view_cursor = plane
                    .change_log
                    .current_cursor(actor.principal.as_ref(), interaction_domain);
                return Ok(tessera_protocol::ActorWaitOutcome::Timeout { view_cursor });
            }
            if plane.waiters.len() >= MAX_ACTOR_WAITERS_TOTAL {
                return Err("global Actor waiter budget exhausted".into());
            }
            let actor_count = plane
                .waiters
                .iter()
                .filter(|w| w.principal == actor.principal)
                .count();
            if actor_count >= MAX_ACTOR_WAITERS_PER_ACTOR {
                return Err("per-Actor waiter budget exhausted".into());
            }
            plane.next_waiter_id = plane.next_waiter_id.wrapping_add(1);
            let id = plane.next_waiter_id;
            plane.waiters.push(PendingActorWaiter {
                id,
                conn_id,
                principal: actor.principal.clone(),
                interaction_domain,
                scope,
                predicate,
                reply: tx,
            });
            id
        };
        match rx.recv_timeout(bounded_timeout) {
            Ok(outcome) => Ok(outcome),
            Err(_) => {
                let mut plane = self
                    .actor_control_plane
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                // Dispatch or cancellation may have won the race between
                // recv_timeout and reacquiring the ordering lock.
                if let Ok(outcome) = rx.try_recv() {
                    return Ok(outcome);
                }
                plane.waiters.retain(|w| w.id != waiter_id);
                let view_cursor = plane
                    .change_log
                    .current_cursor(actor.principal.as_ref(), interaction_domain);
                Ok(tessera_protocol::ActorWaitOutcome::Timeout { view_cursor })
            }
        }
    }

    fn connection_disconnected(&self, conn_id: u64) {
        self.confirm_pick_controls
            .deliver_cleanup(ConfirmPickControlRequest {
                conn_id,
                action: ConfirmPickControl::Cancel,
            });
        self.pick_controls.deliver_cleanup(PickControlRequest {
            conn_id,
            action: PickControl::Cancel,
        });
        self.app_pick_controls
            .deliver_cleanup(AppPickControlRequest {
                conn_id,
                action: AppPickControl::Cancel,
            });
        self.secret_prompt_controls
            .deliver_cleanup(SecretPromptControlRequest {
                conn_id,
                action: SecretPromptControl::Cancel,
            });
        self.capability_pick_controls
            .deliver_cleanup(CapabilityPickControlRequest {
                conn_id,
                action: CapabilityPickControl::Cancel,
            });
        let revoked = self
            .actor_sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .revoke_connection(conn_id);
        for snapshot in revoked {
            let origin = tessera_protocol::Origin::ipc(
                conn_id,
                snapshot
                    .principal
                    .as_ref()
                    .map(|principal| principal.as_ref()),
            );
            self.terminate_actor_session(
                snapshot,
                tessera_protocol::ActorSessionAuditAction::Disconnected,
                origin,
            );
        }
        self.cancel_actor_waiters_for_connection(conn_id, "client disconnected");
        self.stream_controls.deliver_cleanup(StreamControlRequest {
            conn_id,
            action: StreamControl::Disconnect,
        });
    }

    fn discard_observation(
        &self,
        conn_id: u64,
        subject: Option<&str>,
        token: &tessera_protocol::ObservationToken,
    ) {
        if let Ok((actor, _)) = self.actor_binding(conn_id, subject) {
            self.observation_discards
                .deliver_cleanup(ObservationDiscardRequest {
                    actor,
                    token: token.clone(),
                });
        }
    }

    fn stream_output_start(
        &self,
        conn_id: u64,
        max_fps: Option<u32>,
        target: tessera_protocol::StreamTarget,
        allow_dmabuf: bool,
        cursor: tessera_protocol::StreamCursorMode,
    ) -> Result<tessera_primitives::stream::StreamInfo, String> {
        let deadline = std::time::Instant::now() + FRAME_REQUEST_TIMEOUT;
        let (reply, receipt) = mutation_receipt(deadline);
        self.stream_controls.submit(StreamControlRequest {
            conn_id,
            action: StreamControl::Start {
                max_fps,
                target,
                allow_dmabuf,
                cursor,
                reply,
            },
        })?;
        receipt.wait("stream start")
    }

    fn stream_output_pace(&self, conn_id: u64, stream_id: u64, max_fps: u32) -> Result<(), String> {
        let (reply, receipt) = mutation_receipt(std::time::Instant::now() + FRAME_REQUEST_TIMEOUT);
        self.stream_controls.submit(StreamControlRequest {
            conn_id,
            action: StreamControl::Pace {
                stream_id,
                max_fps,
                reply,
            },
        })?;
        receipt.wait("stream pacing")
    }

    fn stream_output_renegotiate(
        &self,
        conn_id: u64,
        stream_id: u64,
        max_fps: Option<u32>,
        allow_dmabuf: bool,
    ) -> Result<tessera_primitives::stream::StreamInfo, String> {
        let deadline = std::time::Instant::now() + FRAME_REQUEST_TIMEOUT;
        let (reply, receipt) = mutation_receipt(deadline);
        self.stream_controls.submit(StreamControlRequest {
            conn_id,
            action: StreamControl::Renegotiate {
                stream_id,
                max_fps,
                allow_dmabuf,
                reply,
            },
        })?;
        receipt.wait("stream renegotiation")
    }

    fn create_virtual_output(
        &self,
        conn_id: u64,
        spec: tessera_desktop::output::VirtualOutputSpec,
    ) -> Result<tessera_protocol::OutputInfo, String> {
        let deadline = std::time::Instant::now() + FRAME_REQUEST_TIMEOUT;
        let (reply, receipt) = mutation_receipt(deadline);
        self.stream_controls.submit(StreamControlRequest {
            conn_id,
            action: StreamControl::CreateVirtualOutput { spec, reply },
        })?;
        receipt.wait("create virtual output")
    }

    fn resize_virtual_output(
        &self,
        conn_id: u64,
        connector: String,
        mode: tessera_desktop::output::OutputMode,
        scale: Option<tessera_desktop::output::Scale>,
        logical_origin: Option<tessera_primitives::Point>,
    ) -> Result<tessera_protocol::OutputInfo, String> {
        let deadline = std::time::Instant::now() + FRAME_REQUEST_TIMEOUT;
        let (reply, receipt) = mutation_receipt(deadline);
        self.stream_controls.submit(StreamControlRequest {
            conn_id,
            action: StreamControl::ResizeVirtualOutput {
                connector,
                mode,
                scale,
                logical_origin,
                reply,
            },
        })?;
        receipt.wait("resize virtual output")
    }

    fn destroy_virtual_output(&self, conn_id: u64, connector: String) -> Result<String, String> {
        let deadline = std::time::Instant::now() + FRAME_REQUEST_TIMEOUT;
        let (reply, receipt) = mutation_receipt(deadline);
        self.stream_controls.submit(StreamControlRequest {
            conn_id,
            action: StreamControl::DestroyVirtualOutput { connector, reply },
        })?;
        receipt.wait("destroy virtual output")
    }

    fn stream_output_stop(&self, stream_id: u64) {
        self.stream_controls.deliver_cleanup(StreamControlRequest {
            conn_id: 0,
            action: StreamControl::Stop { stream_id },
        });
    }

    fn stream_buffer_release(&self, stream_id: u64, slot: u32) {
        self.stream_controls.deliver_cleanup(StreamControlRequest {
            conn_id: 0,
            action: StreamControl::ReleaseSlot { stream_id, slot },
        });
    }

    fn streams_disconnected(&self, conn_id: u64) {
        self.cancel_actor_waiters_for_connection(conn_id, "client disconnected");
        self.stream_controls.deliver_cleanup(StreamControlRequest {
            conn_id,
            action: StreamControl::Disconnect,
        });
    }

    fn set_idle_inhibit(&self, conn_id: u64, inhibit: bool) -> Result<bool, String> {
        let (reply, receipt) = mutation_receipt(std::time::Instant::now() + FRAME_REQUEST_TIMEOUT);
        self.idle_controls.submit(IdleControlRequest {
            conn_id,
            action: IdleControl::Set { inhibit, reply },
        })?;
        receipt.wait("idle inhibit")
    }

    fn simulate_user_activity(&self, conn_id: u64) -> Result<(), String> {
        let (reply, receipt) = mutation_receipt(std::time::Instant::now() + FRAME_REQUEST_TIMEOUT);
        self.idle_controls.submit(IdleControlRequest {
            conn_id,
            action: IdleControl::SimulateUserActivity { reply },
        })?;
        receipt.wait("simulate user activity")
    }

    fn idle_inhibit_disconnected(&self, conn_id: u64) {
        self.idle_controls.deliver_cleanup(IdleControlRequest {
            conn_id,
            action: IdleControl::Disconnect,
        });
    }

    fn pick_target(
        &self,
        conn_id: u64,
        kind: tessera_protocol::PickKind,
    ) -> Result<tessera_protocol::PickResult, String> {
        let deadline = std::time::Instant::now() + PICK_TIMEOUT;
        let (reply_tx, reply_rx) = std::sync::mpsc::channel();
        self.pick_controls.submit(PickControlRequest {
            conn_id,
            action: PickControl::Start {
                deadline,
                kind,
                reply: reply_tx,
            },
        })?;
        // The reply parks until the user confirms or cancels. The timeout
        // bounds an abandoned picker; expiring also cancels the chrome so
        // the overlay never lingers for a dead requester (ADR-0054).
        match reply_rx.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())) {
            Ok(result) => result,
            Err(_) => {
                self.pick_controls.deliver_cleanup(PickControlRequest {
                    conn_id,
                    action: PickControl::Cancel,
                });
                Err("interactive pick timed out".to_owned())
            }
        }
    }

    fn pick_confirm(
        &self,
        conn_id: u64,
        title: String,
        body: String,
        accept_label: Option<String>,
        remember_label: Option<String>,
    ) -> Result<tessera_protocol::ConfirmPickResult, String> {
        let (answer, _) = self.confirm_answer_with_style(
            conn_id,
            title,
            body,
            accept_label,
            remember_label,
            tessera_shell::component::ConfirmPickStyle::YesNo,
        )?;
        Ok(match answer {
            tessera_shell::component::ConfirmAnswer::Confirmed => {
                tessera_protocol::ConfirmPickResult::Confirmed
            }
            tessera_shell::component::ConfirmAnswer::ConfirmedAndRemember => {
                tessera_protocol::ConfirmPickResult::ConfirmedAndRemember
            }
            _ => tessera_protocol::ConfirmPickResult::Cancelled,
        })
    }

    fn prompt_secret(
        &self,
        conn_id: u64,
        title: String,
        reason: Option<String>,
    ) -> Result<tessera_protocol::SecretPromptResult, String> {
        let deadline = std::time::Instant::now() + PICK_TIMEOUT;
        let (reply_tx, reply_rx) = std::sync::mpsc::channel();
        self.secret_prompt_controls
            .submit(SecretPromptControlRequest {
                conn_id,
                action: SecretPromptControl::Start {
                    deadline,
                    title,
                    reason,
                    reply: reply_tx,
                },
            })?;
        // The reply parks until the user confirms or cancels, exactly like
        // the other picks; the timeout bounds an abandoned prompt and
        // cancels the chrome so the panel never lingers for a dead
        // requester.
        match reply_rx.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())) {
            Ok(result) => result,
            Err(_) => {
                self.secret_prompt_controls
                    .deliver_cleanup(SecretPromptControlRequest {
                        conn_id,
                        action: SecretPromptControl::Cancel,
                    });
                Err("secret prompt timed out".to_owned())
            }
        }
    }

    fn pick_app(
        &self,
        conn_id: u64,
        choices: Vec<String>,
        subject: Option<String>,
        last_choice: Option<String>,
    ) -> Result<tessera_protocol::AppPickResult, String> {
        let deadline = std::time::Instant::now() + PICK_TIMEOUT;
        let (reply_tx, reply_rx) = std::sync::mpsc::channel();
        self.app_pick_controls.submit(AppPickControlRequest {
            conn_id,
            action: AppPickControl::Start {
                deadline,
                choices,
                subject,
                last_choice,
                reply: reply_tx,
            },
        })?;
        // The reply parks until the user confirms or cancels. The timeout
        // bounds an abandoned picker and cancels the chrome so the panel
        // never lingers for a dead requester.
        match reply_rx.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())) {
            Ok(result) => result,
            Err(_) => {
                self.app_pick_controls
                    .deliver_cleanup(AppPickControlRequest {
                        conn_id,
                        action: AppPickControl::Cancel,
                    });
                Err("app pick timed out".to_owned())
            }
        }
    }
}

#[cfg(test)]
mod actor_action_scope_tests {
    use super::*;
    use tessera_protocol::{ActorCapability, AuthorizationDecision};

    #[test]
    fn scoped_and_session_interruptions_wake_only_affected_waiters_and_break_cursors() {
        use tessera_authority::interaction_domain::InteractionDomainId;
        use tessera_protocol::{ActorWaitOutcome, ActorWaitPredicate};

        let mut plane = ActorControlPlane::new(1);
        let [a, b] = [InteractionDomainId(2), InteractionDomainId(3)];
        let [first, second] = [a, b].map(|domain| {
            let (reply, rx) = std::sync::mpsc::channel();
            plane.waiters.push(PendingActorWaiter {
                id: domain.0,
                conn_id: 1,
                principal: None,
                interaction_domain: domain,
                scope: Default::default(),
                predicate: ActorWaitPredicate::WindowClosed {
                    window: tessera_primitives::WindowId(1),
                },
                reply,
            });
            (plane.change_log.current_cursor(None, domain), rx)
        });
        assert_eq!(plane.interrupt(Some(a), "reclaimed"), 1);
        assert!(
            matches!(first.1.try_recv(), Ok(ActorWaitOutcome::Cancelled { reason }) if reason == "reclaimed")
        );
        assert!(plane.change_log.validate_cursor(None, a, &first.0).is_err());
        assert!(matches!(
            second.1.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Empty)
        ));
        assert!(plane.change_log.validate_cursor(None, b, &second.0).is_ok());

        assert_eq!(plane.interrupt(None, "inactive"), 1);
        assert!(
            matches!(second.1.try_recv(), Ok(ActorWaitOutcome::Cancelled { reason }) if reason == "inactive")
        );
        assert!(
            plane
                .change_log
                .validate_cursor(None, b, &second.0)
                .is_err()
        );
        assert_eq!(plane.interrupt(None, "inactive"), 0);
        assert!(plane.waiters.is_empty());
    }

    #[test]
    fn commit_revalidation_fails_closed_on_ceiling_changes() {
        let permit = AuthorizationDecision::Permit;
        let ask = AuthorizationDecision::Ask(ActorCapability::InjectInteractionDomainInput);
        let deny = AuthorizationDecision::Deny;

        assert!(actor_action_scope_still_authorized(permit, permit, None));
        assert!(actor_action_scope_still_authorized(ask, ask, None));
        assert!(actor_action_scope_still_authorized(ask, permit, None));
        assert!(!actor_action_scope_still_authorized(ask, ask, Some(false)));
        assert!(!actor_action_scope_still_authorized(permit, ask, None));
        assert!(actor_action_scope_still_authorized(permit, ask, Some(true)));
        assert!(!actor_action_scope_still_authorized(
            permit,
            deny,
            Some(true)
        ));
    }
}
