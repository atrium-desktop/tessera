//! End-to-end exercise of the IPC: loopback `Server` with test `Handler`s
//! and a `Client` over a real unix socket on a process-unique temp path.
//! No Vulkan or Wayland dependency.

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tessera_desktop::window::Window;
use tessera_desktop::window::WindowId;
use tessera_ipc::Client;
use tessera_ipc::{Handler, Server};
use tessera_protocol::{
    ActorCapability, Command, ConnectionCapabilities, Event, InteractionDomainAction,
    InteractionDomainActionResult, PROTOCOL_VERSION, Scope, SettingsAction, SettingsReceipt,
    SettingsSnapshot, SystemAction, SystemStatus,
};

/// A unique throwaway socket path so parallel test processes do not collide.
fn scratch() -> PathBuf {
    crate::common::net::unique_socket_path("tessera-ipc")
}

/// Connect as a native owner tool does (the `tessera` CLI): through the
/// built-in owner-admin scope. Anonymous connections hold no observation or
/// command capability (fail-closed), so a test exercising ordinary query or
/// control traffic connects this way.
fn connect_owner(path: &std::path::Path, caps: ConnectionCapabilities) -> Client {
    Client::connect_scoped(path, caps, tessera_protocol::LOCAL_OWNER_ADMIN_SCOPE)
        .expect("owner-admin connect")
}

/// One recorded pairing invocation: connection, display label, requested set.
type PairCall = (u64, Option<String>, Vec<ActorCapability>);

/// A handler returning a fixed window snapshot and recording the commands it
/// receives. `policy` selects what it grants.
struct TestHandler {
    windows: Vec<Window>,
    policy: ConnectionCapabilities,
    commands: Mutex<Vec<Command>>,
    command_connections: Mutex<Vec<u64>>,
    reject_command_admission: std::sync::atomic::AtomicBool,
    interaction_domain_actions: Mutex<Vec<InteractionDomainAction>>,
    interaction_domain_connections: Mutex<Vec<u64>>,
    settings: Mutex<SettingsSnapshot>,
    system_status: Mutex<SystemStatus>,
    system_actions: Mutex<Vec<SystemAction>>,
    system_connections: Mutex<Vec<u64>>,
    system_result: Mutex<Result<(), String>>,
    settings_actions: Mutex<Vec<SettingsAction>>,
    settings_connections: Mutex<Vec<u64>>,
    refusals: Mutex<Vec<(u64, tessera_protocol::JournalMutation, String)>>,
    scopes: Mutex<HashMap<String, Scope>>,
    discarded_observations: Mutex<Vec<String>>,
    capture_view_interrupted: std::sync::atomic::AtomicBool,
    deny_window_capture_at_delivery: std::sync::atomic::AtomicBool,
    capture_delay_ms: AtomicU64,
    capture_security_active: std::sync::atomic::AtomicBool,
    stream_starts: AtomicU64,
    stream_stops: Mutex<Vec<u64>>,
    stream_disconnects: Mutex<Vec<u64>>,
    stream_targets: Mutex<Vec<tessera_protocol::StreamTarget>>,
    stream_cursors: Mutex<Vec<tessera_protocol::StreamCursorMode>>,
    enumerated: Vec<tessera_protocol::OutputInfo>,
    picks: Mutex<Vec<(u64, tessera_protocol::PickKind)>>,
    app_picks: Mutex<Vec<(u64, Vec<String>)>>,
    secret_prompts: Mutex<Vec<(u64, String)>>,
    confirms: Mutex<Vec<(u64, String)>>,
    wallpapers: Mutex<Vec<(u64, std::path::PathBuf)>>,
    idle_inhibits: Mutex<Vec<(u64, bool)>>,
    idle_disconnects: Mutex<Vec<u64>>,
    /// Every `audit_capability_use` call: connection, session, capability,
    /// action, effect. Refusals are duplicated into `refusals`.
    capability_uses: Mutex<
        Vec<(
            u64,
            ActorCapability,
            tessera_protocol::CapabilityUseAction,
            tessera_protocol::Effect,
        )>,
    >,
    pair_result: Mutex<Result<tessera_authority::authority::PairedAgent, String>>,
    pair_calls: Mutex<Vec<PairCall>>,
    lookup_result: Mutex<Option<tessera_authority::authority::AgentIdentity>>,
    refresh_result: Mutex<Result<Option<tessera_authority::authority::AgentIdentity>, String>>,
    lockdown_flag: std::sync::atomic::AtomicBool,
    grants: Mutex<Vec<(String, ActorCapability, bool)>>,
    grant_calls: Mutex<Vec<(u64, String, ActorCapability)>>,
    request_grant_result: Mutex<Result<bool, String>>,
    principal_infos: Mutex<Vec<tessera_protocol::AgentPrincipalInfo>>,
    grant_infos: Mutex<Vec<tessera_protocol::AgentGrantInfo>>,
    management_log: Mutex<Vec<String>>,
    register_result: Mutex<Result<(String, String), String>>,
    resource_grants: Mutex<tessera_authority::authority::ResourceGrantRegistry>,
    transact_seq: AtomicU64,
}

impl TestHandler {
    /// Query-only policy (the default): no control, no session.
    fn query(windows: Vec<Window>) -> Self {
        TestHandler {
            windows,
            policy: ConnectionCapabilities::QUERY,
            commands: Mutex::new(Vec::new()),
            command_connections: Mutex::new(Vec::new()),
            reject_command_admission: std::sync::atomic::AtomicBool::new(false),
            interaction_domain_actions: Mutex::new(Vec::new()),
            interaction_domain_connections: Mutex::new(Vec::new()),
            settings: Mutex::new(SettingsSnapshot {
                revision: 7,
                ..SettingsSnapshot::default()
            }),
            system_status: Mutex::new(SystemStatus {
                volume: Some(42),
                brightness: Some(73),
                ..SystemStatus::default()
            }),
            system_actions: Mutex::new(Vec::new()),
            system_connections: Mutex::new(Vec::new()),
            system_result: Mutex::new(Ok(())),
            settings_actions: Mutex::new(Vec::new()),
            settings_connections: Mutex::new(Vec::new()),
            refusals: Mutex::new(Vec::new()),
            scopes: Mutex::new(test_scopes()),
            discarded_observations: Mutex::new(Vec::new()),
            capture_view_interrupted: std::sync::atomic::AtomicBool::new(false),
            deny_window_capture_at_delivery: std::sync::atomic::AtomicBool::new(false),
            capture_delay_ms: AtomicU64::new(0),
            capture_security_active: std::sync::atomic::AtomicBool::new(true),
            stream_starts: AtomicU64::new(0),
            stream_stops: Mutex::new(Vec::new()),
            stream_disconnects: Mutex::new(Vec::new()),
            stream_targets: Mutex::new(Vec::new()),
            stream_cursors: Mutex::new(Vec::new()),
            enumerated: sample_outputs(),
            picks: Mutex::new(Vec::new()),
            app_picks: Mutex::new(Vec::new()),
            secret_prompts: Mutex::new(Vec::new()),
            confirms: Mutex::new(Vec::new()),
            wallpapers: Mutex::new(Vec::new()),
            idle_inhibits: Mutex::new(Vec::new()),
            idle_disconnects: Mutex::new(Vec::new()),
            capability_uses: Mutex::new(Vec::new()),
            pair_result: Mutex::new(Err("pairing not offered".into())),
            pair_calls: Mutex::new(Vec::new()),
            lookup_result: Mutex::new(None),
            refresh_result: Mutex::new(Ok(None)),
            lockdown_flag: std::sync::atomic::AtomicBool::new(false),
            grants: Mutex::new(Vec::new()),
            grant_calls: Mutex::new(Vec::new()),
            request_grant_result: Mutex::new(Err("no interactive grant".into())),
            principal_infos: Mutex::new(Vec::new()),
            grant_infos: Mutex::new(Vec::new()),
            management_log: Mutex::new(Vec::new()),
            register_result: Mutex::new(Err("no register".into())),
            resource_grants: Mutex::new(
                tessera_authority::authority::ResourceGrantRegistry::default(),
            ),
            transact_seq: AtomicU64::new(0),
        }
    }
    /// Grants control and session, so command tests can exercise them.
    fn permissive(windows: Vec<Window>) -> Self {
        TestHandler {
            windows,
            policy: ConnectionCapabilities {
                query: true,
                control: true,
                input: true,
                session: true,
                interaction_domain: true,
            },
            commands: Mutex::new(Vec::new()),
            command_connections: Mutex::new(Vec::new()),
            reject_command_admission: std::sync::atomic::AtomicBool::new(false),
            interaction_domain_actions: Mutex::new(Vec::new()),
            interaction_domain_connections: Mutex::new(Vec::new()),
            settings: Mutex::new(SettingsSnapshot {
                revision: 7,
                ..SettingsSnapshot::default()
            }),
            system_status: Mutex::new(SystemStatus {
                volume: Some(42),
                brightness: Some(73),
                ..SystemStatus::default()
            }),
            system_actions: Mutex::new(Vec::new()),
            system_connections: Mutex::new(Vec::new()),
            system_result: Mutex::new(Ok(())),
            settings_actions: Mutex::new(Vec::new()),
            settings_connections: Mutex::new(Vec::new()),
            refusals: Mutex::new(Vec::new()),
            scopes: Mutex::new(test_scopes()),
            discarded_observations: Mutex::new(Vec::new()),
            capture_view_interrupted: std::sync::atomic::AtomicBool::new(false),
            deny_window_capture_at_delivery: std::sync::atomic::AtomicBool::new(false),
            capture_delay_ms: AtomicU64::new(0),
            capture_security_active: std::sync::atomic::AtomicBool::new(true),
            stream_starts: AtomicU64::new(0),
            stream_stops: Mutex::new(Vec::new()),
            stream_disconnects: Mutex::new(Vec::new()),
            stream_targets: Mutex::new(Vec::new()),
            stream_cursors: Mutex::new(Vec::new()),
            enumerated: sample_outputs(),
            picks: Mutex::new(Vec::new()),
            app_picks: Mutex::new(Vec::new()),
            secret_prompts: Mutex::new(Vec::new()),
            confirms: Mutex::new(Vec::new()),
            wallpapers: Mutex::new(Vec::new()),
            idle_inhibits: Mutex::new(Vec::new()),
            idle_disconnects: Mutex::new(Vec::new()),
            capability_uses: Mutex::new(Vec::new()),
            pair_result: Mutex::new(Err("pairing not offered".into())),
            pair_calls: Mutex::new(Vec::new()),
            lookup_result: Mutex::new(None),
            refresh_result: Mutex::new(Ok(None)),
            lockdown_flag: std::sync::atomic::AtomicBool::new(false),
            grants: Mutex::new(Vec::new()),
            grant_calls: Mutex::new(Vec::new()),
            request_grant_result: Mutex::new(Err("no interactive grant".into())),
            principal_infos: Mutex::new(Vec::new()),
            grant_infos: Mutex::new(Vec::new()),
            management_log: Mutex::new(Vec::new()),
            register_result: Mutex::new(Err("no register".into())),
            resource_grants: Mutex::new(
                tessera_authority::authority::ResourceGrantRegistry::default(),
            ),
            transact_seq: AtomicU64::new(0),
        }
    }
}

impl Handler for TestHandler {
    fn policy_caps(&self) -> ConnectionCapabilities {
        self.policy
    }
    fn issue_resource_grant(
        &self,
        session: tessera_authority::authority::ActorSessionId,
        principal: Option<&str>,
        resource: tessera_authority::authority::ActorResource,
        ttl: Duration,
        uses: u32,
        _confirm_exact_resource: bool,
    ) -> Result<tessera_authority::authority::ResourceGrant, String> {
        let principal = principal
            .map(tessera_authority::authority::ActorPrincipal::new)
            .transpose()
            .map_err(str::to_owned)?;
        self.resource_grants.lock().unwrap().issue(
            session,
            principal,
            resource.required_capability(),
            resource,
            ttl,
            uses,
        )
    }
    fn consume_resource_grant(
        &self,
        session: tessera_authority::authority::ActorSessionId,
        principal: Option<&str>,
        id: &tessera_authority::authority::ResourceGrantId,
        resource: &tessera_authority::authority::ActorResource,
    ) -> Result<tessera_authority::authority::ResourceGrant, String> {
        let principal = principal
            .map(tessera_authority::authority::ActorPrincipal::new)
            .transpose()
            .map_err(str::to_owned)?;
        self.resource_grants
            .lock()
            .unwrap()
            .consume(session, principal.as_ref(), id, resource)
    }
    fn windows(&self) -> Vec<Window> {
        self.windows.clone()
    }
    fn workspaces(&self) -> tessera_desktop::workspace::WorkspaceSnapshot {
        // A minimal snapshot: one output, one empty workspace. Sufficient for
        // the IPC plumbing tests; the model itself is exercised in tessera-desktop.
        use tessera_desktop::workspace::OutputSnapshot;
        use tessera_desktop::workspace::WorkspaceEntry;
        use tessera_desktop::workspace::WorkspaceId;
        tessera_desktop::workspace::WorkspaceSnapshot {
            outputs: vec![OutputSnapshot {
                id: tessera_desktop::workspace::OutputId(0),
                connector: "test".into(),
                current: Some(WorkspaceId(0)),
                workspaces: vec![WorkspaceEntry {
                    id: WorkspaceId(0),
                    label: None,
                    tiled: false,
                    toplevels: self.windows.iter().map(|w| w.id).collect(),
                }],
            }],
        }
    }
    fn notifications(&self) -> Vec<tessera_desktop::notify::Notification> {
        Vec::new()
    }
    fn outputs(&self) -> Vec<tessera_desktop::output::OutputInfo> {
        Vec::new()
    }
    fn enumerate_outputs(&self) -> Vec<tessera_protocol::OutputInfo> {
        self.enumerated.clone()
    }
    fn journal_since(&self, _since: u64) -> tessera_protocol::JournalSnapshot {
        tessera_protocol::JournalSnapshot {
            entries: vec![],
            oldest_seq: 1,
            latest_seq: 0,
        }
    }
    fn command(&self, conn_id: u64, _subject: Option<&str>, cmd: Command) -> Result<(), String> {
        if self.reject_command_admission.load(Ordering::Relaxed) {
            return Err("compositor request queue is full".into());
        }
        self.command_connections.lock().unwrap().push(conn_id);
        self.commands.lock().unwrap().push(cmd);
        Ok(())
    }
    fn transact(
        &self,
        conn_id: u64,
        subject: Option<&str>,
        expected_journal_seq: Option<u64>,
        expected_interaction_domain_revision: Option<u64>,
        ops: Vec<Command>,
    ) -> Result<tessera_protocol::TransactResult, String> {
        let before_seq = self.transact_seq.load(Ordering::SeqCst);
        if let Some(expected) = expected_journal_seq
            && expected != before_seq
        {
            return Ok(tessera_protocol::TransactResult::PreconditionConflict {
                precondition: tessera_protocol::TransactPrecondition::JournalSeq,
                expected,
                actual: before_seq,
            });
        }
        let revision = self.interaction_domains().revision;
        if let Some(expected) = expected_interaction_domain_revision
            && expected != revision
        {
            return Ok(tessera_protocol::TransactResult::PreconditionConflict {
                precondition: tessera_protocol::TransactPrecondition::InteractionDomainRevision,
                expected,
                actual: revision,
            });
        }
        let mut after_seq = before_seq;
        let mut results = Vec::with_capacity(ops.len());
        for cmd in ops {
            self.command(conn_id, subject, cmd)?;
            after_seq += 1;
            results.push(tessera_protocol::TransactOpResult {
                seq: after_seq,
                effect: tessera_protocol::Effect::Applied,
            });
        }
        self.transact_seq.store(after_seq, Ordering::SeqCst);
        Ok(tessera_protocol::TransactResult::Committed {
            receipt: tessera_protocol::TransactReceipt {
                before_seq,
                after_seq,
                results,
            },
        })
    }
    fn interaction_domains(
        &self,
    ) -> tessera_authority::interaction_domain::InteractionDomainSnapshot {
        let mut model = tessera_authority::interaction_domain::InteractionDomainModel::new();
        model.create_agent_interaction_domain(
            "test",
            tessera_authority::interaction_domain::SeatCapabilities::POINTER_KEYBOARD,
        );
        let mut snapshot = model.snapshot();
        snapshot.revision = 4;
        snapshot
    }
    fn settings(&self) -> SettingsSnapshot {
        self.settings.lock().unwrap().clone()
    }
    fn system_status(&self) -> SystemStatus {
        self.system_status.lock().unwrap().clone()
    }
    fn system_action(
        &self,
        conn_id: u64,
        _subject: Option<&str>,
        action: SystemAction,
    ) -> Result<(), String> {
        self.system_connections.lock().unwrap().push(conn_id);
        self.system_actions.lock().unwrap().push(action);
        self.system_result.lock().unwrap().clone()
    }
    fn settings_action(
        &self,
        conn_id: u64,
        _subject: Option<&str>,
        expected_revision: Option<u64>,
        action: SettingsAction,
    ) -> Result<SettingsReceipt, String> {
        let mut snapshot = self.settings.lock().unwrap();
        if expected_revision.is_some_and(|expected| expected != snapshot.revision) {
            return Err(format!(
                "settings revision conflict: expected {}, actual {}",
                expected_revision.unwrap(),
                snapshot.revision
            ));
        }
        self.settings_connections.lock().unwrap().push(conn_id);
        self.settings_actions.lock().unwrap().push(action.clone());
        match action {
            SettingsAction::SetInput { config } => {
                snapshot.input = tessera_primitives::input::InputStatus {
                    configurable: true,
                    touchpad: tessera_primitives::input::TouchpadStatus {
                        config: config.touchpad,
                        ..Default::default()
                    },
                    mouse: tessera_primitives::input::MouseStatus {
                        config: config.mouse,
                        ..Default::default()
                    },
                    keyboard: config.keyboard,
                    mappings: config.mappings,
                }
            }
            SettingsAction::SetCastVideo { preferences } => snapshot.cast = preferences,
            SettingsAction::SetDisplay { .. } => {}
            SettingsAction::ConfirmDisplay => {}
            SettingsAction::SetDisplayTopology { topology } => {
                snapshot.display.topology = topology;
            }
            SettingsAction::SetDesktopPreferences { preferences } => {
                snapshot.preferences = preferences;
            }
            SettingsAction::SetIdle { settings } => snapshot.idle = settings,
            SettingsAction::SetHotZones { bindings } => snapshot.hot_zones.bindings = bindings,
            SettingsAction::SetSounds { settings } => snapshot.sounds = settings,
            SettingsAction::SetDock { settings } => snapshot.dock = settings,
            SettingsAction::SetWallpaper { settings } => snapshot.wallpaper = settings,
        }
        snapshot.revision += 1;
        Ok(SettingsReceipt {
            revision: snapshot.revision,
        })
    }
    fn interaction_domain_action(
        &self,
        conn_id: u64,
        _subject: Option<&str>,
        action: InteractionDomainAction,
    ) -> Result<InteractionDomainActionResult, String> {
        self.interaction_domain_connections
            .lock()
            .unwrap()
            .push(conn_id);
        self.interaction_domain_actions
            .lock()
            .unwrap()
            .push(action.clone());
        match action {
            InteractionDomainAction::Create { .. } => Ok(InteractionDomainActionResult::Created {
                bundle: tessera_authority::interaction_domain::InteractionDomainBundle {
                    principal: tessera_authority::interaction_domain::InteractionPrincipalId(2),
                    interaction_domain: tessera_authority::interaction_domain::InteractionDomainId(
                        2,
                    ),
                    seat: tessera_authority::interaction_domain::SeatId(2),
                    revision: 2,
                },
            }),
            InteractionDomainAction::Transact { .. } => {
                Ok(InteractionDomainActionResult::TransactionCommitted {
                    receipt:
                        tessera_authority::interaction_domain::InteractionDomainTransactionReceipt {
                            before_revision: 1,
                            after_revision: 2,
                            results: Vec::new(),
                        },
                })
            }
            InteractionDomainAction::Revoke {
                interaction_domain,
                fallback,
                ..
            } => Ok(InteractionDomainActionResult::Revoked {
                receipt: tessera_authority::interaction_domain::InteractionDomainRevocation {
                    interaction_domain,
                    fallback,
                    transferred_groups: Vec::new(),
                    revision: 3,
                },
            }),
        }
    }
    fn capture_output(
        &self,
        _region: Option<tessera_primitives::Rect>,
    ) -> Result<tessera_ipc::CaptureOutputPayload, String> {
        std::thread::sleep(std::time::Duration::from_millis(
            self.capture_delay_ms.load(Ordering::Relaxed),
        ));
        Ok(tessera_ipc::CaptureOutputPayload {
            width: 2,
            height: 1,
            png: vec![1u8, 2, 3, 4, 5],
        })
    }
    fn resolve_scope(&self, name: &str) -> Option<Scope> {
        self.scopes.lock().unwrap().get(name).cloned()
    }
    fn agent_lookup(
        &self,
        _credential: &str,
    ) -> Option<tessera_authority::authority::AgentIdentity> {
        self.lookup_result.lock().unwrap().clone()
    }
    fn refresh_agent_identity(
        &self,
        _principal: &str,
    ) -> Result<Option<tessera_authority::authority::AgentIdentity>, String> {
        self.refresh_result.lock().unwrap().clone()
    }
    fn pair_agent(
        &self,
        conn_id: u64,
        label: Option<&str>,
        requested: &[ActorCapability],
    ) -> Result<tessera_authority::authority::PairedAgent, String> {
        self.pair_calls.lock().unwrap().push((
            conn_id,
            label.map(str::to_owned),
            requested.to_vec(),
        ));
        self.pair_result.lock().unwrap().clone()
    }
    fn lockdown(&self) -> bool {
        self.lockdown_flag.load(Ordering::Relaxed)
    }
    fn grant_for(&self, principal: &str, op: ActorCapability) -> Option<bool> {
        self.grants
            .lock()
            .unwrap()
            .iter()
            .find(|(p, o, _)| p == principal && *o == op)
            .map(|(_, _, decision)| *decision)
    }
    fn request_grant(
        &self,
        conn_id: u64,
        principal: &str,
        op: ActorCapability,
    ) -> Result<bool, String> {
        self.grant_calls
            .lock()
            .unwrap()
            .push((conn_id, principal.to_owned(), op));
        self.request_grant_result.lock().unwrap().clone()
    }
    fn agent_principals(&self) -> Vec<tessera_protocol::AgentPrincipalInfo> {
        self.principal_infos.lock().unwrap().clone()
    }
    fn agent_grants(&self, principal: Option<&str>) -> Vec<tessera_protocol::AgentGrantInfo> {
        self.grant_infos
            .lock()
            .unwrap()
            .iter()
            .filter(|grant| principal.is_none_or(|p| grant.principal == p))
            .cloned()
            .collect()
    }
    fn rename_agent_principal(&self, principal: &str, label: Option<&str>) -> Result<(), String> {
        self.management_log
            .lock()
            .unwrap()
            .push(format!("rename:{principal}:{label:?}"));
        Ok(())
    }
    fn forget_agent_principal(&self, principal: &str) -> Result<(), String> {
        self.management_log
            .lock()
            .unwrap()
            .push(format!("forget:{principal}"));
        Ok(())
    }
    fn set_agent_ceiling(
        &self,
        principal: &str,
        pregranted: &[ActorCapability],
        gated: &[ActorCapability],
    ) -> Result<(), String> {
        self.management_log.lock().unwrap().push(format!(
            "ceiling:{principal}:{}+{}",
            pregranted.len(),
            gated.len()
        ));
        Ok(())
    }
    fn register_agent(
        &self,
        label: Option<&str>,
        pregranted: &[ActorCapability],
        gated: &[ActorCapability],
    ) -> Result<(String, String), String> {
        self.management_log.lock().unwrap().push(format!(
            "register:{label:?}:{}+{}",
            pregranted.len(),
            gated.len()
        ));
        self.register_result.lock().unwrap().clone()
    }
    fn revoke_agent_grant(&self, principal: &str, op: ActorCapability) -> Result<(), String> {
        self.management_log
            .lock()
            .unwrap()
            .push(format!("revoke:{principal}:{op:?}"));
        Ok(())
    }
    fn audit_refusal(
        &self,
        conn_id: u64,
        _subject: Option<&str>,
        mutation: tessera_protocol::JournalMutation,
        reason: String,
    ) {
        self.refusals
            .lock()
            .unwrap()
            .push((conn_id, mutation, reason));
    }
    fn audit_capability_use(
        &self,
        conn_id: u64,
        _subject: Option<&str>,
        session: tessera_authority::authority::ActorSessionId,
        capability: ActorCapability,
        action: tessera_protocol::CapabilityUseAction,
        effect: tessera_protocol::Effect,
    ) {
        self.capability_uses
            .lock()
            .unwrap()
            .push((conn_id, capability, action, effect.clone()));
        if let tessera_protocol::Effect::Refused { reason } = effect {
            self.refusals.lock().unwrap().push((
                conn_id,
                tessera_protocol::JournalMutation::CapabilityUse {
                    session,
                    principal: None,
                    capability,
                    action,
                },
                reason,
            ));
        }
    }
    fn capture_security_active(&self) -> bool {
        self.capture_security_active.load(Ordering::Acquire)
    }
    fn stream_output_pace(
        &self,
        _conn_id: u64,
        _stream_id: u64,
        _max_fps: u32,
    ) -> Result<(), String> {
        Ok(())
    }

    fn stream_output_start(
        &self,
        _conn_id: u64,
        _max_fps: Option<u32>,
        target: tessera_protocol::StreamTarget,
        _allow_dmabuf: bool,
        cursor: tessera_protocol::StreamCursorMode,
    ) -> Result<tessera_primitives::stream::StreamInfo, String> {
        self.stream_targets.lock().unwrap().push(target);
        self.stream_cursors.lock().unwrap().push(cursor);
        let stream_id = self.stream_starts.fetch_add(1, Ordering::AcqRel) + 1;
        Ok(tessera_primitives::stream::StreamInfo {
            stream_id,
            width: 2,
            height: 2,
            format: tessera_protocol::StreamPixelFormat::Bgra8,
            slots: None,
        })
    }
    fn stream_output_stop(&self, stream_id: u64) {
        self.stream_stops.lock().unwrap().push(stream_id);
    }
    fn stream_output_renegotiate(
        &self,
        _conn_id: u64,
        stream_id: u64,
        _max_fps: Option<u32>,
        _allow_dmabuf: bool,
    ) -> Result<tessera_primitives::stream::StreamInfo, String> {
        Ok(tessera_primitives::stream::StreamInfo {
            stream_id,
            width: 2560,
            height: 1440,
            format: tessera_protocol::StreamPixelFormat::Bgra8,
            slots: None,
        })
    }
    fn create_virtual_output(
        &self,
        _conn_id: u64,
        spec: tessera_desktop::output::VirtualOutputSpec,
    ) -> Result<tessera_protocol::OutputInfo, String> {
        let connector = spec.connector.unwrap_or_else(|| "VIRTUAL-1".into());
        Ok(tessera_protocol::OutputInfo {
            connector,
            primary: false,
            rect: tessera_primitives::Rect::new(1920, 0, spec.mode.width, spec.mode.height),
            kind: tessera_protocol::OutputKind::Virtual,
            geometry: Some(tessera_desktop::output::OutputGeometry {
                mode: spec.mode,
                scale: spec.scale,
                transform: tessera_primitives::Transform::Normal,
                logical_origin: spec
                    .logical_origin
                    .unwrap_or(tessera_primitives::Point { x: 1920, y: 0 }),
                logical_size_override: None,
            }),
            available_modes: Some(vec![spec.mode]),
            role: tessera_desktop::output::OutputRole::Extend,
            role_source: tessera_desktop::output::OutputRoleSource::Auto,
            vrr: tessera_protocol::OutputVrrStatus::default(),
            scanout_device: Default::default(),
        })
    }
    fn resize_virtual_output(
        &self,
        _conn_id: u64,
        connector: String,
        mode: tessera_desktop::output::OutputMode,
        scale: Option<tessera_desktop::output::Scale>,
        logical_origin: Option<tessera_primitives::Point>,
    ) -> Result<tessera_protocol::OutputInfo, String> {
        Ok(tessera_protocol::OutputInfo {
            connector,
            primary: false,
            rect: tessera_primitives::Rect::new(1920, 0, mode.width, mode.height),
            kind: tessera_protocol::OutputKind::Virtual,
            geometry: Some(tessera_desktop::output::OutputGeometry {
                mode,
                scale: scale.unwrap_or(tessera_desktop::output::Scale::IDENTITY),
                transform: tessera_primitives::Transform::Normal,
                logical_origin: logical_origin
                    .unwrap_or(tessera_primitives::Point { x: 1920, y: 0 }),
                logical_size_override: None,
            }),
            available_modes: Some(vec![mode]),
            role: tessera_desktop::output::OutputRole::Extend,
            role_source: tessera_desktop::output::OutputRoleSource::Auto,
            vrr: tessera_protocol::OutputVrrStatus::default(),
            scanout_device: Default::default(),
        })
    }
    fn destroy_virtual_output(&self, _conn_id: u64, connector: String) -> Result<String, String> {
        Ok(connector)
    }
    fn streams_disconnected(&self, conn_id: u64) {
        self.stream_disconnects.lock().unwrap().push(conn_id);
    }
    fn set_idle_inhibit(&self, conn_id: u64, inhibit: bool) -> Result<bool, String> {
        self.idle_inhibits.lock().unwrap().push((conn_id, inhibit));
        Ok(inhibit)
    }
    fn idle_inhibit_disconnected(&self, conn_id: u64) {
        self.idle_disconnects.lock().unwrap().push(conn_id);
    }
    fn pick_target(
        &self,
        conn_id: u64,
        kind: tessera_protocol::PickKind,
    ) -> Result<tessera_protocol::PickResult, String> {
        self.picks.lock().unwrap().push((conn_id, kind));
        Ok(tessera_protocol::PickResult::Region {
            rect: tessera_primitives::Rect::new(1, 2, 30, 40),
        })
    }
    fn pick_app(
        &self,
        conn_id: u64,
        choices: Vec<String>,
        _subject: Option<String>,
        _last_choice: Option<String>,
    ) -> Result<tessera_protocol::AppPickResult, String> {
        self.app_picks.lock().unwrap().push((conn_id, choices));
        Ok(tessera_protocol::AppPickResult::App {
            id: "org.example.Chosen.desktop".to_string(),
        })
    }
    fn prompt_secret(
        &self,
        conn_id: u64,
        title: String,
        _reason: Option<String>,
    ) -> Result<tessera_protocol::SecretPromptResult, String> {
        self.secret_prompts.lock().unwrap().push((conn_id, title));
        Ok(tessera_protocol::SecretPromptResult::Secret {
            value: "hunter2".to_string(),
        })
    }
    fn pick_confirm(
        &self,
        conn_id: u64,
        title: String,
        _body: String,
        _accept_label: Option<String>,
        _remember_label: Option<String>,
    ) -> Result<tessera_protocol::ConfirmPickResult, String> {
        self.confirms.lock().unwrap().push((conn_id, title));
        Ok(tessera_protocol::ConfirmPickResult::Confirmed)
    }
    fn set_wallpaper(&self, conn_id: u64, path: std::path::PathBuf) -> Result<(), String> {
        self.wallpapers.lock().unwrap().push((conn_id, path));
        Ok(())
    }
    fn actor_view_current(
        &self,
        _principal: Option<&tessera_authority::authority::ActorPrincipal>,
        _domain: tessera_authority::interaction_domain::InteractionDomainId,
        cursor: &str,
    ) -> bool {
        matches!(cursor, "view-a" | "view-b")
            && !self.capture_view_interrupted.load(Ordering::Relaxed)
    }

    fn capture_interaction_domain(
        &self,
        _conn_id: u64,
        _subject: Option<&str>,
        interaction_domain: tessera_authority::interaction_domain::InteractionDomainId,
        region: Option<tessera_primitives::Rect>,
    ) -> Result<tessera_ipc::CaptureInteractionDomainPayload, String> {
        std::thread::sleep(std::time::Duration::from_millis(
            self.capture_delay_ms.load(Ordering::Relaxed),
        ));
        Ok(tessera_ipc::CaptureInteractionDomainPayload {
            capture: tessera_protocol::InteractionDomainCapture {
                interaction_domain,
                width: 2,
                height: 1,
                scale_milli: 1250,
                region: region.unwrap_or_else(|| tessera_primitives::Rect::new(0, 0, 2, 1)),
                placements: vec![
                    tessera_authority::interaction_domain::InteractionDomainWindowPlacement {
                        window: WindowId(1),
                        output_rect: tessera_primitives::Rect::new(0, 0, 2, 1),
                        surface_size: tessera_primitives::Size { w: 20, h: 10 },
                    },
                ],
                observation: tessera_protocol::InteractionDomainObservation {
                    token: tessera_protocol::ObservationToken("a".repeat(64)),
                    ttl_ms: 15_000,
                    action_id: 11,
                    compositor_lifetime: TEST_COMPOSITOR_LIFETIME,
                    view_cursor: "view-a".into(),
                    snapshot: tessera_protocol::ObservationSnapshot {
                        interaction_domain,
                        authority_revision: 4,
                        windows: Vec::new(),
                    },
                },
                png_bytes: 3,
                revision: 4,
            },
            png: vec![9u8, 8, 7],
        })
    }
    fn capture_window(
        &self,
        _conn_id: u64,
        subject: Option<&str>,
        window: WindowId,
    ) -> Result<tessera_ipc::CaptureWindowPayload, String> {
        std::thread::sleep(std::time::Duration::from_millis(
            self.capture_delay_ms.load(Ordering::Relaxed),
        ));
        if self.deny_window_capture_at_delivery.load(Ordering::Relaxed) {
            self.grants.lock().unwrap().push((
                subject.unwrap().into(),
                ActorCapability::CaptureWindow,
                false,
            ));
        }
        Ok(tessera_ipc::CaptureWindowPayload {
            capture: tessera_protocol::WindowCapture {
                window,
                width: 2,
                height: 1,
                scale_milli: 1000,
                rect: tessera_primitives::Rect::new(0, 0, 2, 1),
                png_bytes: 3,
            },
            png: vec![6u8, 5, 4],
        })
    }
    fn discard_observation(
        &self,
        _conn_id: u64,
        _subject: Option<&str>,
        token: &tessera_protocol::ObservationToken,
    ) {
        self.discarded_observations
            .lock()
            .unwrap()
            .push(token.0.clone());
    }

    fn observe_interaction_domain(
        &self,
        _conn_id: u64,
        _subject: Option<&str>,
        interaction_domain: tessera_authority::interaction_domain::InteractionDomainId,
    ) -> Result<tessera_protocol::InteractionDomainObservation, String> {
        Ok(tessera_protocol::InteractionDomainObservation {
            token: tessera_protocol::ObservationToken("b".repeat(64)),
            ttl_ms: 15_000,
            action_id: 12,
            compositor_lifetime: TEST_COMPOSITOR_LIFETIME,
            view_cursor: "view-b".into(),
            snapshot: tessera_protocol::ObservationSnapshot {
                interaction_domain,
                authority_revision: 4,
                windows: vec![tessera_protocol::ObservedWindow {
                    id: WindowId(1),
                    app_id: Some("org.example.first".into()),
                    title: Some("first".into()),
                    bounds: tessera_primitives::Rect::new(0, 0, 20, 10),
                    local_size: tessera_primitives::Size { w: 20, h: 10 },
                    visible: true,
                    focused: true,
                    enabled: true,
                    minimized: false,
                    read_only: false,
                    revision: 9,
                }],
            },
        })
    }
    fn act_in_interaction_domain(
        &self,
        _conn_id: u64,
        _subject: Option<&str>,
        _scope_name: Option<&str>,
        _scope: Scope,
        intent: tessera_protocol::ActorActionIntent,
    ) -> tessera_ipc::ActInInteractionDomainOutcome {
        if intent.observation != tessera_protocol::ObservationToken("b".repeat(64)) {
            return tessera_ipc::ActInInteractionDomainOutcome::Refused {
                action_id: None,
                refusal: tessera_protocol::ActorActionRefusal::UnknownOrConsumedObservation,
            };
        }
        // The receipt is keyed by the action id the observation reserved.
        tessera_ipc::ActInInteractionDomainOutcome::Committed(
            tessera_protocol::ActorActionReceipt {
                action_id: 12,
                compositor_lifetime: TEST_COMPOSITOR_LIFETIME,
                interaction_domain: intent.interaction_domain,
                target_window: intent.target_window,
                authority_revision: 4,
                actions_applied: intent.actions.len() as u32,
                committed_mono_ms: 99,
                view_cursor: "view-b-1".into(),
            },
        )
    }
}

/// Compositor lifetime the fake handler reports in observations and receipts.
const TEST_COMPOSITOR_LIFETIME: u64 = 0x7e55_e7a0;

fn test_scopes() -> HashMap<String, Scope> {
    HashMap::from([
        // The built-in scopes resolve to the compositor's own definitions.
        (
            tessera_protocol::LOCAL_AGENT_ADMIN_SCOPE.into(),
            Scope::agent_admin(),
        ),
        (
            tessera_protocol::LOCAL_OWNER_ADMIN_SCOPE.into(),
            Scope::owner_admin(),
        ),
        (
            tessera_protocol::LOCAL_INTERACTION_DOMAIN_ADMIN_SCOPE.into(),
            Scope::interaction_domain_admin(),
        ),
        (
            "window-control".into(),
            Scope {
                ops: Some(vec![
                    ActorCapability::Focus,
                    ActorCapability::Close,
                    ActorCapability::Cycle,
                ]),
                ..Scope::default()
            },
        ),
        (
            "focus-first".into(),
            Scope {
                windows: Some(vec![WindowId(1)]),
                ops: Some(vec![
                    ActorCapability::ObserveWindows,
                    ActorCapability::Focus,
                ]),
                ..Scope::default()
            },
        ),
        (
            "input-first".into(),
            Scope {
                windows: Some(vec![WindowId(1)]),
                ops: Some(vec![ActorCapability::InjectInput]),
                ..Scope::default()
            },
        ),
        (
            "capture".into(),
            Scope {
                ops: Some(vec![ActorCapability::CaptureOutput]),
                ..Scope::default()
            },
        ),
        (
            "capture-window".into(),
            Scope {
                windows: Some(vec![WindowId(1)]),
                ops: Some(vec![ActorCapability::CaptureWindow]),
                ..Scope::default()
            },
        ),
        (
            "stream".into(),
            Scope {
                ops: Some(vec![ActorCapability::StreamOutput]),
                ..Scope::default()
            },
        ),
        (
            "stream-first".into(),
            Scope {
                windows: Some(vec![WindowId(1)]),
                ops: Some(vec![ActorCapability::StreamOutput]),
                ..Scope::default()
            },
        ),
        (
            "file-resource".into(),
            Scope {
                ops: Some(vec![ActorCapability::ReadFile]),
                ..Scope::default()
            },
        ),
        (
            "idle".into(),
            Scope {
                ops: Some(vec![ActorCapability::IdleInhibit]),
                ..Scope::default()
            },
        ),
        (
            "system".into(),
            Scope {
                ops: Some(vec![
                    ActorCapability::ObserveSystem,
                    ActorCapability::ControlBacklight,
                ]),
                ..Scope::default()
            },
        ),
        (
            "pick".into(),
            Scope {
                ops: Some(vec![ActorCapability::PickTarget]),
                ..Scope::default()
            },
        ),
        (
            "app-pick".into(),
            Scope {
                ops: Some(vec![ActorCapability::PickApp]),
                ..Scope::default()
            },
        ),
        (
            "secret-prompt".into(),
            Scope {
                ops: Some(vec![ActorCapability::PromptSecret]),
                ..Scope::default()
            },
        ),
        (
            "confirm".into(),
            Scope {
                ops: Some(vec![ActorCapability::PickConfirm]),
                ..Scope::default()
            },
        ),
        (
            "wallpaper".into(),
            Scope {
                ops: Some(vec![ActorCapability::SetWallpaper]),
                ..Scope::default()
            },
        ),
        (
            "interaction_domain".into(),
            Scope {
                interaction_domains: Some(vec![
                    tessera_authority::interaction_domain::HUMAN_INTERACTION_DOMAIN,
                    tessera_authority::interaction_domain::InteractionDomainId(2),
                ]),
                ops: Some(vec![
                    ActorCapability::ObserveInteractionDomains,
                    ActorCapability::CreateInteractionDomain,
                    ActorCapability::TransactInteractionDomain,
                    ActorCapability::RevokeInteractionDomain,
                    ActorCapability::CaptureInteractionDomain,
                    ActorCapability::ObserveInteractionDomain,
                    ActorCapability::InjectInteractionDomainInput,
                ]),
                ..Scope::default()
            },
        ),
    ])
}

fn sample_windows() -> Vec<Window> {
    let mut a = Window::new(WindowId(1));
    a.title = Some("first".into());
    a.app_id = Some("org.example.first".into());
    a.state.activated = true;
    let mut b = Window::new(WindowId(2));
    b.title = Some("second".into());
    b.state.maximized = true;
    vec![a, b]
}

/// Two fixed outputs for the `EnumerateOutputs`/`GetOutputs` tests. The
/// rich fields are populated so the lean-reply stripping is observable.
fn sample_outputs() -> Vec<tessera_protocol::OutputInfo> {
    vec![
        tessera_protocol::OutputInfo {
            connector: "HDMI-A-1".into(),
            primary: true,
            rect: tessera_primitives::Rect::new(0, 0, 1920, 1080),
            kind: tessera_desktop::output::OutputKind::External,
            geometry: Some(tessera_desktop::output::OutputGeometry {
                mode: tessera_desktop::output::OutputMode {
                    width: 1920,
                    height: 1080,
                    refresh_mhz: 60_000,
                },
                logical_size_override: None,
                ..tessera_desktop::output::OutputGeometry::default()
            }),
            available_modes: Some(vec![tessera_desktop::output::OutputMode {
                width: 1920,
                height: 1080,
                refresh_mhz: 60_000,
            }]),
            role: tessera_desktop::output::OutputRole::Extend,
            role_source: tessera_desktop::output::OutputRoleSource::Auto,
            vrr: tessera_protocol::OutputVrrStatus::default(),
            scanout_device: Default::default(),
        },
        tessera_protocol::OutputInfo {
            connector: "DP-1".into(),
            primary: false,
            rect: tessera_primitives::Rect::new(1920, 0, 2560, 1440),
            kind: tessera_desktop::output::OutputKind::External,
            geometry: Some(tessera_desktop::output::OutputGeometry {
                mode: tessera_desktop::output::OutputMode {
                    width: 2560,
                    height: 1440,
                    refresh_mhz: 60_000,
                },
                logical_size_override: None,
                ..tessera_desktop::output::OutputGeometry::default()
            }),
            available_modes: Some(vec![tessera_desktop::output::OutputMode {
                width: 2560,
                height: 1440,
                refresh_mhz: 60_000,
            }]),
            role: tessera_desktop::output::OutputRole::Extend,
            role_source: tessera_desktop::output::OutputRoleSource::Auto,
            vrr: tessera_protocol::OutputVrrStatus::default(),
            scanout_device: Default::default(),
        },
    ]
}

#[path = "ipc/agent.rs"]
mod agent;
#[path = "ipc/authority.rs"]
mod authority;
#[path = "ipc/basics.rs"]
mod basics;
#[path = "ipc/portal.rs"]
mod portal;
#[path = "ipc/primitives.rs"]
mod primitives;
#[path = "ipc/protocol.rs"]
mod protocol;
