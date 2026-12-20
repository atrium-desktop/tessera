use super::*;

/// Outcome of [`Handler::act_in_interaction_domain`] (ADR-0300, ADR-0301).
#[derive(Debug, Clone)]
pub enum ActInInteractionDomainOutcome {
    Committed(ActorActionReceipt),
    Refused {
        action_id: Option<u64>,
        refusal: tessera_protocol::ActorActionRefusal,
    },
    Uncertain {
        action_id: u64,
        applied_count: u32,
        reason: String,
    },
    Error(String),
}

/// Live compositor state the IPC serves. The main loop updates the snapshot
/// each frame; connection threads read it. `Send + Sync + 'static` so it can
/// live behind an `Arc` shared across threads.
pub trait Handler: Send + Sync {
    /// A paired connection can request a session, never supply its owner or deadline.
    fn desktop_control(
        &self,
        _connection: u64,
        _principal: &str,
        _deadline: std::time::Instant,
        _operation: tessera_protocol::DesktopAction,
    ) -> Result<tessera_protocol::DesktopReport, String> {
        Err("desktop control unavailable".into())
    }

    /// A new generation is required after every pause. Checked again immediately before sending pixels.
    fn desktop_generation(&self, _connection: u64, _principal: &str) -> Option<u64> {
        None
    }

    /// ConnectionCapabilities this server grants by policy before per-client
    /// intersection. `query` is added back unconditionally (ADR-0027).
    fn policy_caps(&self) -> ConnectionCapabilities {
        ConnectionCapabilities::QUERY
    }
    /// Snapshot of live toplevels, in z-order — the same `Window` the
    /// renderer and chrome read.
    fn windows(&self) -> Vec<tessera_desktop::window::Window>;
    /// Workspace-global snapshot of all mapped toplevels across every
    /// workspace, in z-order. Defaults to [`Handler::windows`] for hosts
    /// without multi-workspace separation.
    fn all_windows(&self) -> Vec<tessera_desktop::window::Window> {
        self.windows()
    }
    /// Snapshot of the workspace/output model. Same shape the chrome and the
    /// agent read.
    fn workspaces(&self) -> tessera_desktop::workspace::WorkspaceSnapshot;
    /// Snapshot of the live notification queue.
    fn notifications(&self) -> Vec<tessera_desktop::notify::Notification>;
    /// Snapshot of the live outputs (connector + geometry).
    fn outputs(&self) -> Vec<tessera_desktop::output::OutputInfo>;
    /// The live outputs projected into the IPC capture-addressing shape
    /// (connector, primary flag, physical desktop rectangle; version 29).
    /// The default projects [`Handler::outputs`], treating the first entry
    /// as the primary output and its scale as the desktop render scale —
    /// the convention the compositor's model already follows.
    fn enumerate_outputs(&self) -> Vec<tessera_protocol::schema::OutputInfo> {
        tessera_protocol::schema::OutputInfo::project(&self.outputs())
    }
    /// Snapshot of journal entries with `seq > since` (ADR-0033, ADR-0260).
    fn journal_since(&self, since: u64) -> tessera_protocol::journal::JournalSnapshot;
    /// Publish an external semantic event onto the unified observability bus
    /// (ADR-0260). Returns the assigned monotonic sequence number.
    fn publish_event(
        &self,
        _conn_id: u64,
        _principal: Option<&str>,
        _topic: tessera_protocol::EventTopic,
        _source: String,
        _kind: String,
        _correlation_id: Option<u64>,
        _detail: Option<serde_json::Value>,
    ) -> Result<u64, String> {
        Err("external event publishing is not supported by this server".into())
    }
    /// Complete Interaction Domain authority snapshot.
    fn interaction_domains(
        &self,
    ) -> tessera_authority::interaction_domain::InteractionDomainSnapshot {
        tessera_authority::interaction_domain::InteractionDomainModel::new().snapshot()
    }
    /// Compositor-owned persistent settings snapshot.
    fn settings(&self) -> SettingsSnapshot {
        SettingsSnapshot::default()
    }
    /// Live host and compositor-owned session status.
    fn system_status(&self) -> tessera_desktop::system::SystemStatus {
        tessera_desktop::system::SystemStatus::default()
    }
    /// Rolling compositor frame-timing telemetry snapshot.
    fn frame_stats(&self) -> tessera_protocol::FrameStatsSnapshot {
        tessera_protocol::FrameStatsSnapshot::default()
    }
    /// Arm the compositor's native Flight Recorder with a bounded fail-closed
    /// lease (ADR-0329).
    fn flight_recorder_start(
        &self,
        _facets: u32,
        _duration_ms: u32,
        _trigger: Option<tessera_telemetry::FlightTrigger>,
    ) -> Result<tessera_telemetry::FlightLease, String> {
        Err("FlightRecorderStart is unavailable".into())
    }
    /// Snapshot (and optionally stop) an active Flight Recorder lease.
    fn flight_recorder_snapshot(
        &self,
        _lease_id: u64,
        _stop: bool,
        _metadata_only: bool,
    ) -> Result<tessera_telemetry::FlightSnapshot, String> {
        Err("FlightRecorderSnapshot is unavailable".into())
    }
    /// Stop an active Flight Recorder lease and free its ring buffer.
    fn flight_recorder_stop(&self, _lease_id: u64) -> bool {
        false
    }
    /// Resolve a named scope from configuration (ADR-0034). Returns `None`
    /// if the name is unknown; an explicitly named connection is refused.
    fn resolve_scope(&self, _name: &str) -> Option<Scope> {
        None
    }
    /// Kernel-verified executable identity of the peer process behind one
    /// connection: `/proc/<pid>/exe` read at scope-resolution time — the
    /// kernel resolves every symlink, so the result is canonical — with any
    /// ` (deleted)` suffix stripped so a package upgrade mid-run does not
    /// sever a platform component's binding (ADR-0128). `None` means the
    /// peer's executable could not be determined; built-in scope claims
    /// must then fail closed. The default reads the host `/proc`; tests
    /// override it to exercise built-in-scope policy without the platform
    /// binaries. Production compositors should override it to log the
    /// failure reason: an EACCES marks a non-dumpable claimant, which
    /// operators must distinguish from an allowlist mismatch. Built-in
    /// scope claimants are platform components and must stay dumpable —
    /// clearing the flag (e.g. PR_SET_DUMPABLE=0, or an exec of a
    /// `setcap` binary, which `tessera_env::capabilities::drop_all` undoes)
    /// severs their own binding.
    fn peer_executable(&self, pid: u32) -> Option<std::path::PathBuf> {
        let link = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
        let text = link.to_str()?;
        Some(std::path::PathBuf::from(
            text.strip_suffix(" (deleted)").unwrap_or(text),
        ))
    }
    /// Whether the peer claiming the built-in scope `name` may hold it
    /// (ADR-0128): production compositors allow only the canonicalized
    /// executable paths of the platform component the scope belongs to —
    /// configured per scope or compiled in. Called at Hello, only for the
    /// built-in scope names, before the scope resolves; the lockdown
    /// exemption rides on the same check, so it can never stay name-only.
    /// `peer_exe` is `None` when the peer's executable could not be
    /// determined, which must refuse (fail closed). The default permits
    /// every peer, keeping name-only scope resolution for embedders
    /// without platform components.
    fn builtin_scope_permitted(&self, name: &str, peer_exe: Option<&std::path::Path>) -> bool {
        let _ = (name, peer_exe);
        true
    }
    /// Whether `window` is owned by the peer process behind this IPC connection.
    /// Used to evaluate `ActorCapability::FocusOwnWindow` (`Owner::SelfOwned`)
    /// without hardcoded scope-name exceptions.
    fn window_owned_by_peer(
        &self,
        _peer_pid: u32,
        _window: tessera_desktop::window::WindowId,
    ) -> bool {
        false
    }
    /// Attenuate a broker's scope when it acts on behalf of a delegated
    /// downstream application (`Principal::Delegated { broker, subject }`).
    /// Effective authority is strictly bounded to `Policy(broker) ∩ Policy(subject)`;
    /// the default fails closed to no pregranted ops.
    fn attenuate_delegated_scope(
        &self,
        broker: Scope,
        _subject: &tessera_protocol::AppIdentity,
    ) -> Scope {
        Scope {
            ops: Some(Vec::new()),
            ..broker
        }
    }
    /// Look up a previously paired agent by the credential it presents
    /// (ADR-0088). The default recognizes nothing, so every agenting
    /// connection falls through to [`Handler::pair_agent`].
    fn agent_lookup(&self, _credential: &str) -> Option<AgentIdentity> {
        None
    }
    /// Refresh an authenticated principal's live ceiling for an existing
    /// connection. `Ok(None)` lets simple embedders retain the handshake
    /// snapshot; production registries return `Err` when the principal has
    /// been forgotten and `Ok(Some(_))` otherwise.
    fn refresh_agent_identity(&self, _principal: &str) -> Result<Option<AgentIdentity>, String> {
        Ok(None)
    }
    /// Create the explicit, bounded execution context for this connection.
    /// Production implementations retain it in the authority registry; the
    /// default still returns a correctly bounded session for embedders.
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
        let policy = policy.validate().map_err(str::to_owned)?;
        Ok(tessera_authority::authority::ActorSessionSnapshot {
            id: tessera_authority::authority::ActorSessionId(conn_id),
            principal,
            connection_id: conn_id,
            state: tessera_authority::authority::ActorSessionState::Active,
            ttl_ms: policy.ttl.as_millis() as u64,
            idle_timeout_ms: policy.idle_timeout.as_millis() as u64,
            max_pending_actions: policy.max_pending_actions as u32,
            max_observations: policy.max_observations as u32,
        })
    }
    /// Refresh and authorize one live Actor session before dispatching a
    /// request. Expired, suspended, or revoked sessions fail closed.
    fn authorize_actor_session(
        &self,
        _session: tessera_authority::authority::ActorSessionId,
    ) -> Result<(), String> {
        Ok(())
    }
    /// Issue an exact, short-lived resource authority after the protocol
    /// adapter has checked the Actor's capability ceiling. When
    /// `confirm_exact_resource` is true, production implementations must
    /// obtain fresh human consent describing this exact resource.
    fn issue_resource_grant(
        &self,
        _session: tessera_authority::authority::ActorSessionId,
        _principal: Option<&str>,
        _resource: tessera_authority::authority::ActorResource,
        _ttl: std::time::Duration,
        _uses: u32,
        _confirm_exact_resource: bool,
    ) -> Result<tessera_authority::authority::ResourceGrant, String> {
        Err("dynamic resource grants are not supported by this server".into())
    }
    /// Consume one use of an exact resource authority.
    fn consume_resource_grant(
        &self,
        _session: tessera_authority::authority::ActorSessionId,
        _principal: Option<&str>,
        _id: &tessera_authority::authority::ResourceGrantId,
        _resource: &tessera_authority::authority::ActorResource,
    ) -> Result<tessera_authority::authority::ResourceGrant, String> {
        Err("dynamic resource grants are not supported by this server".into())
    }
    /// Revoke one resource authority owned by this live Actor.
    fn revoke_resource_grant(
        &self,
        _session: tessera_authority::authority::ActorSessionId,
        _principal: Option<&str>,
        _id: &tessera_authority::authority::ResourceGrantId,
    ) -> Result<(), String> {
        Err("dynamic resource grants are not supported by this server".into())
    }
    /// Interactively pair a capability-borrowing agent: ask the user to
    /// approve the declared ceiling and return the issued principal,
    /// credential, and the approved ceiling split into pregranted and
    /// runtime-gated operations. Called from a connection thread during the
    /// handshake; the implementation forwards to the compositor main loop
    /// and blocks for the answer. The default refuses pairing.
    fn pair_agent(
        &self,
        _conn_id: u64,
        _label: Option<&str>,
        _requested: &[ActorCapability],
    ) -> Result<PairedAgent, String> {
        Err("agent pairing is not supported by this server".into())
    }
    /// Whether to strip privileged capabilities from connections that
    /// neither present a built-in scope nor pair as an agent (`[agent]
    /// lockdown`, ADR-0088). The default `false` keeps the anonymous
    /// owner-tool channel working.
    fn lockdown(&self) -> bool {
        false
    }
    /// Look up the recorded runtime grant for (principal, op) (ADR-0088):
    /// `Some(true)` allows, `Some(false)` refuses without prompting again,
    /// `None` asks the user interactively through
    /// [`Handler::request_grant`].
    fn grant_for(&self, _principal: &str, _op: ActorCapability) -> Option<bool> {
        None
    }
    /// Interactively ask the user to grant `op` to the agent bound to
    /// `principal` (ADR-0088). Called from a connection thread; the
    /// implementation forwards to the compositor main loop and blocks for
    /// the answer. Returns whether the operation may proceed; durable and
    /// session decisions are recorded by the implementation.
    fn request_grant(
        &self,
        _conn_id: u64,
        _principal: &str,
        _op: ActorCapability,
    ) -> Result<bool, String> {
        Err("runtime grants are not supported by this server".into())
    }
    /// Reauthorize one Interaction Domain action whose operation family was approved by a
    /// runtime grant (ADR-0088). The operation allowlist is satisfied by the
    /// grant, so only resource allowlists and implementation-specific checks
    /// apply. Compositors should mirror [`Handler::authorize_interaction_domain_action`]'s
    /// interaction-group expansion here.
    fn authorize_interaction_domain_action_granted(
        &self,
        scope: &Scope,
        action: &InteractionDomainAction,
    ) -> Result<(), String> {
        scope
            .permits_interaction_domain_action_resources(action)
            .then_some(())
            .ok_or_else(|| "out of scope".into())
    }
    /// List paired agent principals (ADR-0088). Default: none.
    fn agent_principals(&self) -> Vec<AgentPrincipalInfo> {
        Vec::new()
    }
    /// List recorded runtime grants, optionally filtered to one principal
    /// (ADR-0088). Default: none.
    fn agent_grants(&self, _principal: Option<&str>) -> Vec<AgentGrantInfo> {
        Vec::new()
    }
    /// Rename a principal's display label (`None` clears it).
    fn rename_agent_principal(&self, _principal: &str, _label: Option<&str>) -> Result<(), String> {
        Err("agent management is not supported by this server".into())
    }
    /// Forget a principal: its credential dies and its grants are dropped.
    fn forget_agent_principal(&self, _principal: &str) -> Result<(), String> {
        Err("agent management is not supported by this server".into())
    }
    /// Replace a principal's approved ceiling.
    fn set_agent_ceiling(
        &self,
        _principal: &str,
        _pregranted: &[ActorCapability],
        _gated: &[ActorCapability],
    ) -> Result<(), String> {
        Err("agent management is not supported by this server".into())
    }
    /// Register a principal ahead of time (administrator pre-provisioning),
    /// returning the issued principal id and credential.
    fn register_agent(
        &self,
        _label: Option<&str>,
        _pregranted: &[ActorCapability],
        _gated: &[ActorCapability],
    ) -> Result<(String, String), String> {
        Err("agent management is not supported by this server".into())
    }
    /// Drop one recorded runtime grant.
    fn revoke_agent_grant(&self, _principal: &str, _op: ActorCapability) -> Result<(), String> {
        Err("agent management is not supported by this server".into())
    }
    /// Reauthorize one Interaction Domain action against live interaction-group state.
    ///
    /// The default performs the schema-level scope check. Compositors should
    /// additionally expand group-level mutations to every affected window so
    /// an allowlisted member cannot smuggle sibling windows across interaction domains.
    fn authorize_interaction_domain_action(
        &self,
        scope: &Scope,
        action: &InteractionDomainAction,
    ) -> Result<(), String> {
        scope
            .permits_interaction_domain_action(action)
            .then_some(())
            .ok_or_else(|| "out of scope".into())
    }
    /// Enforce credential-bound ownership for an Interaction Domain lifecycle action.
    ///
    /// `None` denotes a compositor-local or named built-in component. A
    /// paired subject may create new authority, but every existing non-human
    /// Interaction Domain touched by the action must be controlled by a core principal
    /// carrying that same authenticated subject id.
    fn authorize_agent_interaction_domain_action(
        &self,
        subject: Option<&str>,
        action: &InteractionDomainAction,
    ) -> Result<(), String> {
        let Some(subject) = subject else {
            return Ok(());
        };
        authorize_subject_interaction_domain_action(subject, action, &self.interaction_domains())
    }
    /// Enforce credential-bound ownership for commands that target an Interaction Domain.
    fn authorize_agent_interaction_domain_command(
        &self,
        subject: Option<&str>,
        command: &Command,
    ) -> Result<(), String> {
        let Some(subject) = subject else {
            return Ok(());
        };
        let interaction_domain = match command {
            Command::LaunchInInteractionDomain {
                interaction_domain, ..
            } => *interaction_domain,
            _ => return Ok(()),
        };
        subject_owns_interaction_domain(&self.interaction_domains(), subject, interaction_domain)
            .then_some(())
            .ok_or_else(|| "out of scope: InteractionDomain is owned by another principal".into())
    }
    /// Enforce credential-bound ownership for directed Interaction Domain capture.
    fn authorize_agent_interaction_domain_capture(
        &self,
        subject: Option<&str>,
        interaction_domain: tessera_authority::interaction_domain::InteractionDomainId,
    ) -> Result<(), String> {
        let Some(subject) = subject else {
            return Ok(());
        };
        subject_owns_interaction_domain(&self.interaction_domains(), subject, interaction_domain)
            .then_some(())
            .ok_or_else(|| "out of scope: InteractionDomain is owned by another principal".into())
    }
    /// Record a mutation rejected by the IPC capability/scope/lease layer.
    ///
    /// Production implementations persist this before returning the error
    /// response and serialize append plus subscriber broadcast with every
    /// other producer. The default keeps embedders source-compatible without
    /// an audit sink.
    fn audit_refusal(
        &self,
        _conn_id: u64,
        _subject: Option<&str>,
        _mutation: JournalMutation,
        _reason: String,
    ) {
    }
    /// Persist a privacy-minimized decision for a capability endpoint that
    /// has no richer command/action mutation. Production implementations
    /// commit the event before the corresponding response or payload.
    fn audit_capability_use(
        &self,
        _conn_id: u64,
        _subject: Option<&str>,
        _session: tessera_authority::authority::ActorSessionId,
        _capability: ActorCapability,
        _action: tessera_protocol::journal::CapabilityUseAction,
        _effect: tessera_protocol::journal::Effect,
    ) {
    }
    /// Recheck the ordering boundary before writing a queued change or cursor.
    /// Handlers supporting waits or directed captures must establish view continuity.
    fn actor_view_current(
        &self,
        _principal: Option<&tessera_authority::authority::ActorPrincipal>,
        _domain: tessera_authority::interaction_domain::InteractionDomainId,
        _cursor: &str,
    ) -> bool {
        false
    }

    /// Live lock/VT security gate checked by the writer immediately before it
    /// attaches a capture memfd.
    fn capture_security_active(&self) -> bool {
        true
    }
    /// Receive a control/session [`Command`]. Called from a connection
    /// thread; the implementation must forward to the compositor's main loop
    /// because the Wayland server state is not `Send`. Fire-and-forget: the
    /// caller acknowledges queuing, not completion. [`Command::System`] is
    /// dispatched through [`Handler::system_action`] instead.
    fn command(&self, conn_id: u64, subject: Option<&str>, cmd: Command) -> Result<(), String>;
    /// Commit one live-system action on the compositor main thread and return
    /// its authoritative apply result.
    fn system_action(
        &self,
        _conn_id: u64,
        _subject: Option<&str>,
        _action: tessera_protocol::schema::SystemAction,
    ) -> Result<(), String> {
        Err("system control unsupported".into())
    }
    /// Commit one synchronous Interaction Domain lifecycle request on the compositor main
    /// thread and return its authoritative receipt.
    fn interaction_domain_action(
        &self,
        _conn_id: u64,
        _subject: Option<&str>,
        _action: InteractionDomainAction,
    ) -> Result<InteractionDomainActionResult, String> {
        Err("interaction_domain control unsupported".into())
    }
    /// Commit one pre-authorized transaction batch on the compositor main
    /// loop and return its authoritative per-op receipt or a journal
    /// precondition conflict (version 28, ADR-0125). The IPC layer has
    /// already authorized and validated every op; the implementation applies
    /// them in order through the same chokepoint as [`Handler::command`].
    fn transact(
        &self,
        _conn_id: u64,
        _subject: Option<&str>,
        _expected_journal_seq: Option<u64>,
        _expected_interaction_domain_revision: Option<u64>,
        _ops: Vec<Command>,
    ) -> Result<tessera_protocol::schema::TransactResult, String> {
        Err("transactions unsupported".into())
    }
    /// Persist and apply one settings transaction on the compositor main
    /// thread, returning only after the authoritative state is updated.
    fn settings_action(
        &self,
        _conn_id: u64,
        _subject: Option<&str>,
        _expected_revision: Option<u64>,
        _action: SettingsAction,
    ) -> Result<SettingsReceipt, String> {
        Err("settings control unsupported".into())
    }
    /// Capture the focused output as a PNG. Called from a connection thread;
    /// the implementation forwards to the main loop and blocks briefly for
    /// the reply. The writer transfers the PNG through a sealed memfd after
    /// the small JSON response. `region` is in compositor logical pixels;
    /// `None` captures the whole output.
    fn capture_output(
        &self,
        _region: Option<tessera_primitives::Rect>,
    ) -> Result<CaptureOutputPayload, String> {
        Err("capture unsupported".into())
    }
    /// Capture one directed virtual output.
    fn capture_interaction_domain(
        &self,
        _conn_id: u64,
        _subject: Option<&str>,
        _interaction_domain: tessera_authority::interaction_domain::InteractionDomainId,
        _region: Option<tessera_primitives::Rect>,
    ) -> Result<CaptureInteractionDomainPayload, String> {
        Err("interaction_domain capture unsupported".into())
    }
    /// Capture one window's real content, rendered offscreen. Called from a
    /// connection thread; the implementation forwards to the main loop and
    /// blocks briefly for the reply. The writer transfers the PNG through a
    /// sealed memfd after the small JSON response.
    fn capture_window(
        &self,
        _conn_id: u64,
        _subject: Option<&str>,
        _window: tessera_desktop::window::WindowId,
    ) -> Result<CaptureWindowPayload, String> {
        Err("window capture unsupported".into())
    }
    /// Read compositor-owned window state without transferring pixels.
    fn observe_interaction_domain(
        &self,
        _conn_id: u64,
        _subject: Option<&str>,
        _interaction_domain: tessera_authority::interaction_domain::InteractionDomainId,
    ) -> Result<InteractionDomainObservation, String> {
        Err("InteractionDomain observation unsupported".into())
    }
    /// Revalidate and commit one observation-bound action on the compositor
    /// main loop. The implementation must consume the observation even when
    /// a precondition fails.
    fn act_in_interaction_domain(
        &self,
        _conn_id: u64,
        _subject: Option<&str>,
        _scope_name: Option<&str>,
        _scope: Scope,
        _intent: ActorActionIntent,
    ) -> ActInInteractionDomainOutcome {
        ActInInteractionDomainOutcome::Error(
            "observation-bound Interaction Domain actions unsupported".into(),
        )
    }
    /// Look up the retained disposition of a pre-reserved Actor action ID (ADR-0301).
    fn lookup_actor_action(
        &self,
        _conn_id: u64,
        _subject: Option<&str>,
        _scope_name: Option<&str>,
        _scope: Scope,
        _interaction_domain: tessera_authority::interaction_domain::InteractionDomainId,
        _key: tessera_protocol::ActorActionKey,
    ) -> Result<tessera_protocol::ActionDisposition, String> {
        Err("Actor action receipt lookup unsupported".into())
    }
    /// Wait after an opaque Actor view cursor for a scoped compositor change (ADR-0301).
    fn wait_for_interaction_domain_change(
        &self,
        _conn_id: u64,
        _subject: Option<&str>,
        _scope_name: Option<&str>,
        _scope: Scope,
        _interaction_domain: tessera_authority::interaction_domain::InteractionDomainId,
        _after_cursor: String,
        _predicate: tessera_protocol::ActorWaitPredicate,
        _timeout_ms: u64,
    ) -> Result<tessera_protocol::ActorWaitOutcome, String> {
        Err("Interaction Domain change wait unsupported".into())
    }
    /// Whether a window is still live for a pending window-capture delivery.
    /// The default consults the published window snapshot; compositors that
    /// capture occluded or background windows should answer from their full
    /// toplevel set instead.
    fn window_capture_target_exists(&self, window: tessera_desktop::window::WindowId) -> bool {
        self.windows()
            .iter()
            .any(|candidate| candidate.id == window)
    }
    /// Revoke an undelivered observation or a syntactically plausible token
    /// after an action is refused before main-loop dispatch. Implementations must verify the
    /// connection and Actor binding rather than treating the token as a
    /// globally revocable identifier.
    fn discard_observation(
        &self,
        _conn_id: u64,
        _subject: Option<&str>,
        _token: &tessera_protocol::schema::ObservationToken,
    ) {
    }
    /// Notification that an IPC connection ended. Implementations use this
    /// to revoke connection-bound Actor context such as outstanding
    /// observation leases. It is invoked for every connection after the
    /// reader exits, regardless of whether the connection owned a stream or
    /// idle inhibitor.
    fn connection_disconnected(&self, _conn_id: u64) {}
    /// Start a continuous frame stream of the focused output (ADR-0052).
    /// Called from a connection thread after capability, lease, and scope
    /// checks; the implementation forwards to the main loop and blocks
    /// briefly for the reply. Frames are pushed back through
    /// [`Server::push_stream_frame`]. `target` (version 6) selects the whole
    /// output or one window's visible region (ADR-0054); an unknown window
    /// id is an error, as is an unknown output connector on
    /// [`tessera_protocol::schema::StreamTarget::Output`] (version 29). `allow_dmabuf`
    /// (version 25) is the client's explicit
    /// zero-copy opt-in: only then may the reply announce
    /// `StreamPixelFormat::Dmabuf` and carry a slot table; any reason the
    /// transport is unavailable falls back to SHM pixels instead of failing.
    /// `cursor` (version 29) is the negotiated cursor mode, already
    /// defaulted to `Hidden` by the dispatcher.
    fn stream_output_start(
        &self,
        _conn_id: u64,
        _max_fps: Option<u32>,
        _target: tessera_protocol::schema::StreamTarget,
        _allow_dmabuf: bool,
        _cursor: tessera_protocol::schema::StreamCursorMode,
    ) -> Result<StreamInfo, String> {
        Err("streaming unsupported".into())
    }
    /// Notification that a stream was torn down — a `StreamOutputStop`
    /// request, a per-frame authorization failure in the writer, or a
    /// disconnect. Fire-and-forget; the main loop drops its stream state.
    fn stream_output_stop(&self, _stream_id: u64) {}
    /// Renegotiate a live stream in place after a target geometry change
    /// (`Event::StreamGeometryChanged`, protocol 32, ADR-0186). Rebuilds the
    /// backing dmabuf slot ring or SHM readback surface at the target's
    /// current physical dimensions while preserving `stream_id`, `sequence`,
    /// and `dropped`.
    fn stream_output_renegotiate(
        &self,
        _conn_id: u64,
        _stream_id: u64,
        _max_fps: Option<u32>,
        _allow_dmabuf: bool,
    ) -> Result<StreamInfo, String> {
        Err("stream renegotiation unsupported".into())
    }
    /// The consumer finished reading a dmabuf stream's slot (version 25);
    /// the compositor may reuse it for a later frame. Fire-and-forget, and
    /// only ever sent for a stream the releasing connection owns.
    fn stream_buffer_release(&self, _stream_id: u64, _slot: u32) {}

    /// Adjust the clock without replacing transport resources.
    fn stream_output_pace(
        &self,
        _conn_id: u64,
        _stream_id: u64,
        _max_fps: u32,
    ) -> Result<(), String> {
        Err("stream pacing is unavailable".into())
    }
    /// Notification that a connection owning one or more streams
    /// disconnected. The server has already unregistered the delivery lanes;
    /// the main loop drops its stream state.
    fn streams_disconnected(&self, _conn_id: u64) {}
    /// Create a dynamic virtual extend output (`VIRTUAL-*`, protocol 32,
    /// ADR-0186).
    fn create_virtual_output(
        &self,
        _conn_id: u64,
        _spec: tessera_desktop::output::VirtualOutputSpec,
    ) -> Result<tessera_protocol::schema::OutputInfo, String> {
        Err("virtual outputs unsupported".into())
    }
    /// Resize, rescale, or reposition a live virtual extend output
    /// (`VIRTUAL-*`, protocol 32, ADR-0186).
    fn resize_virtual_output(
        &self,
        _conn_id: u64,
        _connector: String,
        _mode: tessera_desktop::output::OutputMode,
        _scale: Option<tessera_desktop::output::Scale>,
        _logical_origin: Option<tessera_primitives::Point>,
    ) -> Result<tessera_protocol::schema::OutputInfo, String> {
        Err("virtual outputs unsupported".into())
    }
    /// Destroy a live virtual extend output (`VIRTUAL-*`, protocol 32,
    /// ADR-0186).
    fn destroy_virtual_output(&self, _conn_id: u64, _connector: String) -> Result<String, String> {
        Err("virtual outputs unsupported".into())
    }
    /// Set or clear the calling connection's global idle inhibitor
    /// (ADR-0075). Called from a connection thread after capability, lease,
    /// and scope checks; the implementation forwards to the main loop and
    /// blocks briefly for the reply, which carries the inhibitor state the
    /// connection now holds.
    fn set_idle_inhibit(&self, _conn_id: u64, _inhibit: bool) -> Result<bool, String> {
        Err("idle inhibit unsupported".into())
    }
    /// Reset compositor idle timers on behalf of a scoped idle bridge
    /// (`SimulateUserActivity`, ADR-0271).
    fn simulate_user_activity(&self, _conn_id: u64) -> Result<(), String> {
        Err("simulate user activity unsupported".into())
    }
    /// Notification that a connection holding an idle inhibitor
    /// disconnected. The server releases the inhibitor; the main loop drops
    /// its per-connection state.
    fn idle_inhibit_disconnected(&self, _conn_id: u64) {}
    /// Run one user-consent interactive pick (ADR-0054). Called from a
    /// connection thread after capability, lease, scope, and lock/VT-gate
    /// checks; the implementation forwards to the compositor main loop,
    /// which freezes the screen, opens the matching selector chrome, and
    /// answers when the user confirms or cancels. The reply may therefore
    /// block for as long as the user takes, bounded by the compositor's
    /// interaction timeout.
    fn pick_target(
        &self,
        _conn_id: u64,
        _kind: tessera_protocol::schema::PickKind,
    ) -> Result<tessera_protocol::schema::PickResult, String> {
        Err("interactive picking unsupported".into())
    }
    /// Run one user-consent application pick (the AppChooser portal's
    /// compositor side). It is gated by a live lease and an explicit scope
    /// operation, and may block until user interaction completes.
    fn pick_app(
        &self,
        _conn_id: u64,
        _choices: Vec<String>,
        _subject: Option<String>,
        _last_choice: Option<String>,
    ) -> Result<tessera_protocol::schema::AppPickResult, String> {
        Err("application picking unsupported".into())
    }
    /// Run one user-consent secret prompt (the secret vault's password
    /// unlock). The typed secret crosses this channel and the implementation
    /// must zeroize its copy once answered.
    fn prompt_secret(
        &self,
        _conn_id: u64,
        _title: String,
        _reason: Option<String>,
    ) -> Result<tessera_protocol::schema::SecretPromptResult, String> {
        Err("secret prompting unsupported".into())
    }
    /// Run one user-consent yes/no confirmation (portal consent dialogs).
    /// Uses the same lease, scope, and interaction-timeout discipline as the
    /// other compositor-owned prompts.
    fn pick_confirm(
        &self,
        _conn_id: u64,
        _title: String,
        _body: String,
        _accept_label: Option<String>,
        _remember_label: Option<String>,
    ) -> Result<tessera_protocol::schema::ConfirmPickResult, String> {
        Err("confirmation prompting unsupported".into())
    }
    /// Replace the desktop wallpaper (the Wallpaper portal). Called from a
    /// connection thread after the mutation gate; the implementation
    /// forwards to the compositor main loop and returns its authoritative
    /// decode-and-swap receipt.
    fn set_wallpaper(&self, _conn_id: u64, _path: std::path::PathBuf) -> Result<(), String> {
        Err("wallpaper setting unsupported".into())
    }
}
