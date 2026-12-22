//! End-to-end exercise of native `tessera` commands against a loopback IPC server. Each
//! test starts a server with a fixed handler, invokes `tessera_control::run` with a
//! command, and asserts on the output or the recorded command.

use std::sync::{Arc, Mutex};

use tessera_desktop::window::Window;
use tessera_desktop::window::WindowId;
use tessera_desktop::window::WindowState;
use tessera_desktop::workspace::OutputSnapshot;
use tessera_desktop::workspace::WorkspaceEntry;
use tessera_desktop::workspace::WorkspaceId;
use tessera_desktop::workspace::WorkspaceSnapshot;
use tessera_ipc::{Handler, Server};
use tessera_protocol::{Command, InteractionDomainAction, InteractionDomainActionResult};

/// A unique temp socket path.
fn scratch() -> std::path::PathBuf {
    crate::common::net::unique_socket_path("tessera-command")
}

/// A handler returning a fixed window/workspace set and recording commands.
struct CtlHandler {
    commands: Mutex<Vec<Command>>,
    interaction_domain_actions: Mutex<Vec<InteractionDomainAction>>,
    management_log: Mutex<Vec<String>>,
}

impl CtlHandler {
    fn new() -> Self {
        CtlHandler {
            commands: Mutex::new(Vec::new()),
            interaction_domain_actions: Mutex::new(Vec::new()),
            management_log: Mutex::new(Vec::new()),
        }
    }
}

impl Handler for CtlHandler {
    fn policy_caps(&self) -> tessera_protocol::ConnectionCapabilities {
        // Grant everything so the control/session commands run.
        tessera_protocol::ConnectionCapabilities {
            query: true,
            control: true,
            input: false,
            session: true,
            interaction_domain: true,
        }
    }
    fn windows(&self) -> Vec<Window> {
        let mut w = Window::new(WindowId(1));
        w.title = Some("foot".into());
        w.app_id = Some("foot".into());
        w.state = WindowState {
            activated: true,
            ..Default::default()
        };
        vec![w]
    }
    fn workspaces(&self) -> WorkspaceSnapshot {
        WorkspaceSnapshot {
            outputs: vec![OutputSnapshot {
                id: tessera_desktop::workspace::OutputId(0),
                connector: "nested".into(),
                current: Some(WorkspaceId(0)),
                workspaces: vec![WorkspaceEntry {
                    id: WorkspaceId(0),
                    label: None,
                    tiled: false,
                    toplevels: vec![WindowId(1)],
                }],
            }],
        }
    }
    fn notifications(&self) -> Vec<tessera_desktop::notify::Notification> {
        vec![tessera_desktop::notify::Notification {
            id: 7,
            summary: "Build complete".into(),
            body: "All checks passed".into(),
            app_id: Some("ci".into()),
            external_id: None,
            at_ms: 10,
        }]
    }
    fn system_status(&self) -> tessera_protocol::SystemStatus {
        tessera_protocol::SystemStatus {
            volume: Some(42),
            muted: true,
            audio_outputs: vec![
                tessera_desktop::system::AudioOutput {
                    name: "alsa_output.pci-speaker".into(),
                    description: "Built-in Speaker".into(),
                    kind: tessera_desktop::system::AudioOutputKind::Speaker,
                    is_default: true,
                },
                tessera_desktop::system::AudioOutput {
                    name: "bluez_output.AA.1".into(),
                    description: "EDIFIER W830NB".into(),
                    kind: tessera_desktop::system::AudioOutputKind::Bluetooth,
                    is_default: false,
                },
            ],
            audio_inputs: vec![
                tessera_desktop::system::AudioInput {
                    name: "alsa_input.pci-mic".into(),
                    description: "Digital Microphone".into(),
                    kind: tessera_desktop::system::AudioInputKind::BuiltIn,
                    is_default: true,
                },
                tessera_desktop::system::AudioInput {
                    name: "bluez_input.AA.1".into(),
                    description: "WH-1000XM5".into(),
                    kind: tessera_desktop::system::AudioInputKind::Bluetooth,
                    is_default: false,
                },
            ],
            microphone_volume: Some(72),
            microphone_muted: true,
            microphone_active: false,
            network: tessera_desktop::system::NetworkState::Wifi,
            battery: Some(tessera_desktop::system::BatteryStatus {
                percent: 81,
                charging: true,
                time: tessera_desktop::system::BatteryTime::Minutes(135),
            }),
            wifi_enabled: Some(true),
            bluetooth_enabled: Some(false),
            brightness: Some(73),
            do_not_disturb: true,
            ..tessera_protocol::SystemStatus::default()
        }
    }
    fn outputs(&self) -> Vec<tessera_desktop::output::OutputInfo> {
        vec![
            tessera_desktop::output::OutputInfo {
                connector: "nested".into(),
                geometry: tessera_desktop::output::OutputGeometry {
                    mode: tessera_desktop::output::OutputMode {
                        width: 1280,
                        height: 720,
                        refresh_mhz: 60000,
                    },
                    scale: tessera_desktop::output::Scale::IDENTITY,
                    transform: tessera_primitives::Transform::Normal,
                    logical_origin: tessera_primitives::Point::default(),
                    logical_size_override: None,
                },
                kind: tessera_desktop::output::OutputKind::External,
                available_modes: vec![
                    tessera_desktop::output::OutputMode {
                        width: 1280,
                        height: 720,
                        refresh_mhz: 60000,
                    },
                    tessera_desktop::output::OutputMode {
                        width: 1920,
                        height: 1080,
                        refresh_mhz: 60000,
                    },
                ],
                color_caps: tessera_primitives::edid::EdidColorCapabilities::default(),
                role: tessera_desktop::output::OutputRole::Extend,
                role_source: tessera_desktop::output::OutputRoleSource::Auto,
                scanout_device: Default::default(),
                vrr: Default::default(),
            },
            // A live virtual extend display (ADR-0188) so the list surface's
            // class marker is exercised.
            tessera_desktop::output::OutputInfo {
                connector: "VIRTUAL-1".into(),
                geometry: tessera_desktop::output::OutputGeometry {
                    mode: tessera_desktop::output::OutputMode {
                        width: 1920,
                        height: 1080,
                        refresh_mhz: 60000,
                    },
                    scale: tessera_desktop::output::Scale::IDENTITY,
                    transform: tessera_primitives::Transform::Normal,
                    logical_origin: tessera_primitives::Point { x: 1280, y: 0 },
                    logical_size_override: None,
                },
                kind: tessera_desktop::output::OutputKind::Virtual,
                available_modes: vec![tessera_desktop::output::OutputMode {
                    width: 1920,
                    height: 1080,
                    refresh_mhz: 60000,
                }],
                color_caps: tessera_primitives::edid::EdidColorCapabilities::default(),
                role: tessera_desktop::output::OutputRole::Extend,
                role_source: tessera_desktop::output::OutputRoleSource::Auto,
                scanout_device: Default::default(),
                vrr: Default::default(),
            },
        ]
    }
    fn command(&self, _conn_id: u64, _subject: Option<&str>, cmd: Command) -> Result<(), String> {
        self.commands.lock().unwrap().push(cmd);
        Ok(())
    }
    fn system_action(
        &self,
        _conn_id: u64,
        _subject: Option<&str>,
        action: tessera_protocol::SystemAction,
    ) -> Result<(), String> {
        self.commands
            .lock()
            .unwrap()
            .push(Command::System { action });
        Ok(())
    }
    fn journal_since(&self, _since: u64) -> tessera_protocol::JournalSnapshot {
        tessera_protocol::JournalSnapshot {
            entries: vec![tessera_protocol::JournalEntry {
                seq: 3,
                ts_mono_ms: 42,
                ts_wall_ms: 1_700_000_000_042,
                topic: tessera_protocol::EventTopic::Window,
                correlation_id: None,
                origin: tessera_protocol::Origin::Chrome,
                mutation: tessera_protocol::JournalMutation::Command {
                    cmd: tessera_protocol::AuditedCommand::Focus { id: WindowId(1) },
                },
                effect: tessera_protocol::Effect::Applied,
            }],
            oldest_seq: 1,
            latest_seq: 3,
        }
    }

    fn resolve_scope(&self, name: &str) -> Option<tessera_protocol::Scope> {
        if name == tessera_protocol::LOCAL_OWNER_ADMIN_SCOPE {
            return Some(tessera_protocol::Scope::owner_admin());
        }
        if name == tessera_protocol::LOCAL_AGENT_ADMIN_SCOPE {
            return Some(tessera_protocol::Scope::agent_admin());
        }
        (name == tessera_protocol::LOCAL_INTERACTION_DOMAIN_ADMIN_SCOPE)
            .then(tessera_protocol::Scope::interaction_domain_admin)
    }

    fn interaction_domains(
        &self,
    ) -> tessera_authority::interaction_domain::InteractionDomainSnapshot {
        let mut model = tessera_authority::interaction_domain::InteractionDomainModel::new();
        model.create_agent_interaction_domain(
            "Test Agent",
            tessera_authority::interaction_domain::SeatCapabilities::POINTER_KEYBOARD,
        );
        model.snapshot()
    }

    fn interaction_domain_action(
        &self,
        _conn_id: u64,
        _subject: Option<&str>,
        action: InteractionDomainAction,
    ) -> Result<InteractionDomainActionResult, String> {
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
            InteractionDomainAction::Transact {
                expected_revision,
                mutations,
            } => Ok(InteractionDomainActionResult::TransactionCommitted {
                receipt:
                    tessera_authority::interaction_domain::InteractionDomainTransactionReceipt {
                        before_revision: expected_revision.unwrap_or(2),
                        after_revision: expected_revision.unwrap_or(2) + mutations.len() as u64,
                        results: Vec::new(),
                    },
            }),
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

    fn actor_view_current(
        &self,
        _principal: Option<&tessera_authority::authority::ActorPrincipal>,
        _domain: tessera_authority::interaction_domain::InteractionDomainId,
        cursor: &str,
    ) -> bool {
        cursor == "view-0"
    }

    fn capture_interaction_domain(
        &self,
        _conn_id: u64,
        _subject: Option<&str>,
        interaction_domain: tessera_authority::interaction_domain::InteractionDomainId,
        region: Option<tessera_primitives::Rect>,
    ) -> Result<tessera_ipc::CaptureInteractionDomainPayload, String> {
        Ok(tessera_ipc::CaptureInteractionDomainPayload {
            capture: tessera_protocol::InteractionDomainCapture {
                interaction_domain,
                width: 2,
                height: 1,
                scale_milli: 1000,
                region: region.unwrap_or_else(|| tessera_primitives::Rect::new(0, 0, 2, 1)),
                placements: vec![
                    tessera_authority::interaction_domain::InteractionDomainWindowPlacement {
                        window: WindowId(1),
                        output_rect: tessera_primitives::Rect::new(0, 0, 2, 1),
                        surface_size: tessera_primitives::Size { w: 2, h: 1 },
                    },
                ],
                observation: tessera_protocol::InteractionDomainObservation {
                    token: tessera_protocol::ObservationToken("0".repeat(64)),
                    ttl_ms: 15_000,
                    action_id: 1,
                    compositor_lifetime: 1,
                    view_cursor: "view-0".into(),
                    snapshot: tessera_protocol::ObservationSnapshot {
                        interaction_domain,
                        authority_revision: 2,
                        windows: Vec::new(),
                    },
                },
                png_bytes: 3,
                revision: 2,
            },
            png: b"png".to_vec(),
        })
    }

    fn agent_principals(&self) -> Vec<tessera_protocol::AgentPrincipalInfo> {
        vec![tessera_protocol::AgentPrincipalInfo {
            principal: "prin_1".into(),
            label: Some("Codex".into()),
            pregranted: vec![tessera_protocol::ActorCapability::Focus],
            gated: vec![tessera_protocol::ActorCapability::Close],
            created_at: 1,
        }]
    }

    fn agent_grants(&self, principal: Option<&str>) -> Vec<tessera_protocol::AgentGrantInfo> {
        vec![tessera_protocol::AgentGrantInfo {
            principal: "prin_1".into(),
            op: tessera_protocol::ActorCapability::Close,
            decision: tessera_protocol::AgentGrantDecision::Allow,
            granted_at: 2,
        }]
        .into_iter()
        .filter(|grant| principal.is_none_or(|p| grant.principal == p))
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
        pregranted: &[tessera_protocol::ActorCapability],
        gated: &[tessera_protocol::ActorCapability],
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
        _pregranted: &[tessera_protocol::ActorCapability],
        _gated: &[tessera_protocol::ActorCapability],
    ) -> Result<(String, String), String> {
        self.management_log
            .lock()
            .unwrap()
            .push(format!("register:{label:?}"));
        Ok(("prin_9".into(), "cred_9".into()))
    }

    fn revoke_agent_grant(
        &self,
        principal: &str,
        op: tessera_protocol::ActorCapability,
    ) -> Result<(), String> {
        self.management_log
            .lock()
            .unwrap()
            .push(format!("revoke:{principal}:{op:?}"));
        Ok(())
    }
}

#[test]
fn window_domain_lists_the_fixed_window() {
    let path = scratch();
    let _s = Server::start(&path, Arc::new(CtlHandler::new())).unwrap();
    let out = tessera_control::run(&path, &["window".into()]).unwrap();
    assert!(out.contains("foot"), "{out}");
    assert!(out.contains("(foot)"), "{out}");
}

#[test]
fn json_flag_emits_parseable_json_for_window_domain() {
    let path = scratch();
    let _s = Server::start(&path, Arc::new(CtlHandler::new())).unwrap();
    let out = tessera_control::run(&path, &["window".into(), "--json".into()]).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&out).expect("valid JSON");
    let arr = parsed.as_array().expect("a JSON array");
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["app_id"], "foot");
    assert_eq!(arr[0]["state"]["activated"], true);
}

#[test]
fn json_flag_emits_parseable_json_for_display_domain() {
    let path = scratch();
    let _s = Server::start(&path, Arc::new(CtlHandler::new())).unwrap();
    let out = tessera_control::run(&path, &["display".into(), "--json".into()]).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&out).expect("valid JSON");
    let arr = parsed.as_array().expect("a JSON array");
    assert_eq!(arr.len(), 2);

    // The external output omits `kind` (the serde default), so a pre-32 peer's
    // shape is unchanged; the virtual extend display carries it (ADR-0186).
    let nested = arr
        .iter()
        .find(|output| output["connector"] == "nested")
        .expect("nested display");
    assert!(nested.get("kind").is_none(), "{nested}");
    assert_eq!(nested["geometry"]["mode"]["width"], 1280);

    let virtual_display = arr
        .iter()
        .find(|output| output["connector"] == "VIRTUAL-1")
        .expect("virtual display");
    assert_eq!(virtual_display["kind"], "virtual");
    assert_eq!(virtual_display["available_modes"][0]["width"], 1920);
}

#[test]
fn workspace_domain_shows_display_and_workspace() {
    let path = scratch();
    let _s = Server::start(&path, Arc::new(CtlHandler::new())).unwrap();
    let out = tessera_control::run(&path, &["workspace".into()]).unwrap();
    assert!(out.contains("nested"), "{out}");
    assert!(out.contains("1 window"), "{out}");
}

#[test]
fn display_domain_lists_advertised_modes_and_marks_current() {
    let path = scratch();
    let _s = Server::start(&path, Arc::new(CtlHandler::new())).unwrap();
    let out = tessera_control::run(&path, &["display".into()]).unwrap();
    assert!(out.contains("nested [auto] 1280x720@60.000Hz"), "{out}");
    assert!(out.contains("1280x720@60.000Hz (current)"), "{out}");
    assert!(out.contains("1920x1080@60.000Hz"), "{out}");
    // A virtual extend display is distinguishable from a physical connector,
    // and an external one stays unmarked (ADR-0188).
    assert!(
        out.contains("VIRTUAL-1 [virtual] 1920x1080@60.000Hz"),
        "{out}"
    );
    assert!(!out.contains("nested [external]"), "{out}");
}

#[test]
fn notification_domain_lists_active_notifications() {
    let path = scratch();
    let _s = Server::start(&path, Arc::new(CtlHandler::new())).unwrap();
    let out = tessera_control::run(&path, &["notification".into()]).unwrap();
    assert!(out.contains("Build complete"), "{out}");
    assert!(out.contains("All checks passed"), "{out}");
}

#[test]
fn system_status_command_formats_human_and_json_snapshots() {
    let path = scratch();
    let _s = Server::start(&path, Arc::new(CtlHandler::new())).unwrap();
    let out = tessera_control::run(&path, &["system".into()]).unwrap();
    assert!(out.contains("audio: 42% (muted)"), "{out}");
    assert!(out.contains("wifi: on; bluetooth: off"), "{out}");
    assert!(
        out.contains("battery: 81% charging (2h15m to full)"),
        "{out}"
    );
    assert!(out.contains("do not disturb: on"), "{out}");
    // The output inventory lists every routeable device, naming the stable
    // node name that `audio-output` accepts and marking the live default.
    assert!(
        out.contains("* alsa_output.pci-speaker — Built-in Speaker"),
        "{out}"
    );
    assert!(out.contains("bluez_output.AA.1 — EDIFIER W830NB"), "{out}");
    // The microphone line reports three independent facts a script can act on:
    // the capture level, the server's mute, and whether anything is capturing
    // (ADR-0216). "idle" is an observation, so it is stated rather than implied.
    assert!(out.contains("microphone: 72% (muted; idle)"), "{out}");
    // The input inventory names the stable node name that `audio-input` accepts.
    assert!(
        out.contains("* alsa_input.pci-mic — Digital Microphone"),
        "{out}"
    );
    assert!(out.contains("bluez_input.AA.1 — WH-1000XM5"), "{out}");

    let json = tessera_control::run(&path, &["--json".into(), "system".into()]).unwrap();
    let value: serde_json::Value = serde_json::from_str(&json).expect("system status JSON");
    assert_eq!(value["volume"], 42);
    assert_eq!(value["brightness"], 73);
    assert_eq!(value["network"], "Wifi");
    assert_eq!(value["microphone_volume"], 72);
    assert_eq!(value["microphone_muted"], true);
    assert_eq!(value["microphone_active"], false);
    assert_eq!(value["audio_inputs"][0]["name"], "alsa_input.pci-mic");
}

#[test]
fn system_control_commands_send_typed_actions() {
    let path = scratch();
    let handler = Arc::new(CtlHandler::new());
    let _s = Server::start(&path, Arc::clone(&handler)).unwrap();
    let receipt = tessera_control::run(
        &path,
        &[
            "--json".into(),
            "system".into(),
            "volume".into(),
            "55".into(),
        ],
    )
    .unwrap();
    let receipt: serde_json::Value = serde_json::from_str(&receipt).unwrap();
    assert_eq!(receipt["ok"], true);
    tessera_control::run(&path, &["system".into(), "step-volume".into(), "-2".into()]).unwrap();
    tessera_control::run(&path, &["system".into(), "wifi".into(), "off".into()]).unwrap();
    tessera_control::run(
        &path,
        &["system".into(), "power-profile".into(), "work".into()],
    )
    .unwrap();
    // Outputs are addressed by name, never by the number `tessera system
    // status` also prints: a node number is reassigned across sound-server
    // restarts, so a script holding one would route to the wrong device.
    tessera_control::run(
        &path,
        &[
            "system".into(),
            "audio-output".into(),
            "alsa_output.pci-speaker".into(),
        ],
    )
    .unwrap();
    assert_eq!(
        handler.commands.lock().unwrap().as_slice(),
        &[
            Command::System {
                action: tessera_protocol::SystemAction::SetVolume { level: 55 },
            },
            Command::System {
                action: tessera_protocol::SystemAction::StepVolume { delta: -2 },
            },
            Command::System {
                action: tessera_protocol::SystemAction::SetWifi { enabled: false },
            },
            Command::System {
                action: tessera_protocol::SystemAction::SetPowerProfile {
                    name: "work".into(),
                },
            },
            Command::System {
                action: tessera_protocol::SystemAction::SetAudioOutput {
                    name: "alsa_output.pci-speaker".into(),
                },
            },
        ]
    );
}

#[test]
fn system_control_cli_rejects_out_of_range_levels() {
    let error = tessera_control::run(
        std::path::Path::new(""),
        &["system".into(), "brightness".into(), "0".into()],
    )
    .unwrap_err();
    assert_eq!(error.exit_code(), 2);
    assert!(error.to_string().contains("1..=100"), "{error}");
}

#[test]
fn system_audio_output_requires_a_name() {
    // The name is the whole identity of the request; an empty or missing
    // argument must be a usage error at the CLI, never a `SetAudioOutput` that
    // reaches the compositor and is refused there (ADR-0215).
    let error = tessera_control::run(
        std::path::Path::new(""),
        &["system".into(), "audio-output".into()],
    )
    .unwrap_err();
    assert_eq!(error.exit_code(), 2);
}

#[test]
fn system_microphone_commands_send_typed_actions() {
    let path = scratch();
    let handler = Arc::new(CtlHandler::new());
    let _s = Server::start(&path, Arc::clone(&handler)).unwrap();
    for args in [
        vec!["system", "mic-mute"],
        vec!["system", "mic-volume", "30"],
        vec!["system", "audio-input", "alsa_input.pci-mic"],
    ] {
        tessera_control::run(
            &path,
            &args.iter().map(|a| a.to_string()).collect::<Vec<_>>(),
        )
        .unwrap();
    }
    assert_eq!(
        handler.commands.lock().unwrap().as_slice(),
        &[
            Command::System {
                action: tessera_protocol::SystemAction::ToggleMicrophoneMute,
            },
            Command::System {
                action: tessera_protocol::SystemAction::SetMicrophoneVolume { level: 30 },
            },
            Command::System {
                action: tessera_protocol::SystemAction::SetAudioInput {
                    name: "alsa_input.pci-mic".into(),
                },
            },
        ]
    );
}

#[test]
fn system_audio_input_requires_a_name() {
    // Same rule as `audio-output`: the name is the whole identity of the
    // request, so a missing argument is a usage error at the CLI, never a
    // `SetAudioInput` that reaches the compositor and is refused there
    // (ADR-0216).
    let error = tessera_control::run(
        std::path::Path::new(""),
        &["system".into(), "audio-input".into()],
    )
    .unwrap_err();
    assert_eq!(error.exit_code(), 2);
}

#[test]
fn journal_command_lists_entries() {
    let path = scratch();
    let _s = Server::start(&path, Arc::new(CtlHandler::new())).unwrap();
    let out = tessera_control::run(
        &path,
        &[
            "journal".into(),
            "list".into(),
            "--since".into(),
            "2".into(),
        ],
    )
    .unwrap();
    assert!(out.contains("#3"), "{out}");
    assert!(out.contains("Focus"), "{out}");
}

#[test]
fn interaction_domain_domain_uses_admin_scope_and_lists_agent_interaction_domain() {
    let path = scratch();
    let _s = Server::start(&path, Arc::new(CtlHandler::new())).unwrap();
    let out = tessera_control::run(&path, &["interaction-domain".into(), "list".into()]).unwrap();
    assert!(out.contains("Test Agent"), "{out}");
    assert!(out.contains("agent-2"), "{out}");
}

#[test]
fn interaction_domain_create_and_transfer_use_optimistic_actions() {
    let path = scratch();
    let handler = Arc::new(CtlHandler::new());
    let _s = Server::start(&path, Arc::clone(&handler)).unwrap();
    let created = tessera_control::run(
        &path,
        &[
            "interaction-domain".into(),
            "create".into(),
            "Builder".into(),
        ],
    )
    .unwrap();
    assert!(
        created.contains("created Interaction Domain 2"),
        "{created}"
    );
    let transferred = tessera_control::run(
        &path,
        &[
            "interaction-domain".into(),
            "transfer".into(),
            "1".into(),
            "2".into(),
        ],
    )
    .unwrap();
    assert!(transferred.contains("committed"), "{transferred}");
    let actions = handler.interaction_domain_actions.lock().unwrap();
    assert!(matches!(
        &actions[0],
        InteractionDomainAction::Create { label, .. } if label == "Builder"
    ));
    assert!(matches!(
        &actions[1],
        InteractionDomainAction::Transact {
            expected_revision: Some(2),
            mutations,
        } if matches!(
            mutations.as_slice(),
            [tessera_authority::interaction_domain::InteractionDomainMutation::TransferWindow {
                window: WindowId(1),
                target: tessera_authority::interaction_domain::InteractionDomainId(2),
                retain_source_as_observer: true,
                expected_members: None,
            }]
        )
    ));
}

#[test]
fn interaction_domain_capture_is_committed_atomically_to_requested_path() {
    let path = scratch();
    let _s = Server::start(&path, Arc::new(CtlHandler::new())).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let capture = dir.path().join("interaction_domain.png");
    let out = tessera_control::run(
        &path,
        &[
            "interaction-domain".into(),
            "capture".into(),
            "2".into(),
            capture.to_string_lossy().into_owned(),
        ],
    )
    .unwrap();
    assert!(out.contains("2x1"), "{out}");
    assert_eq!(std::fs::read(capture).unwrap(), b"png");
}

#[test]
fn interaction_domain_capture_json_exposes_pixel_to_input_mapping() {
    let path = scratch();
    let _s = Server::start(&path, Arc::new(CtlHandler::new())).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let capture = dir.path().join("interaction_domain.png");
    let out = tessera_control::run(
        &path,
        &[
            "--json".into(),
            "interaction-domain".into(),
            "capture".into(),
            "2".into(),
            "--region=0,0,2,1".into(),
            capture.to_string_lossy().into_owned(),
        ],
    )
    .unwrap();
    let json: serde_json::Value = serde_json::from_str(&out).expect("capture metadata JSON");
    assert_eq!(json["scale_milli"], 1000);
    assert_eq!(json["region"]["size"]["w"], 2);
    assert_eq!(json["placements"][0]["window"], 1);
    assert_eq!(json["placements"][0]["surface_size"]["h"], 1);
    assert_eq!(std::fs::read(capture).unwrap(), b"png");
}

#[test]
fn window_focus_sends_focus() {
    let path = scratch();
    let h = Arc::new(CtlHandler::new());
    let _s = Server::start(&path, Arc::clone(&h)).unwrap();
    let out = tessera_control::run(&path, &["window".into(), "focus".into(), "1".into()]).unwrap();
    assert!(out.contains("focused 1"), "{out}");
    assert!(
        h.commands.lock().unwrap().iter().any(|c| matches!(
            c,
            Command::Focus {
                id: WindowId(1),
                ..
            }
        )),
        "{:?}",
        h.commands
    );
}

#[test]
fn window_minimize_sends_minimize() {
    let path = scratch();
    let h = Arc::new(CtlHandler::new());
    let _s = Server::start(&path, Arc::clone(&h)).unwrap();
    let out =
        tessera_control::run(&path, &["window".into(), "minimize".into(), "1".into()]).unwrap();
    assert!(out.contains("minimized 1"), "{out}");
    assert!(
        h.commands
            .lock()
            .unwrap()
            .contains(&Command::Minimize { id: WindowId(1) })
    );
}

#[test]
fn window_geometry_sends_logical_rectangle() {
    let path = scratch();
    let h = Arc::new(CtlHandler::new());
    let _s = Server::start(&path, Arc::clone(&h)).unwrap();
    let out = tessera_control::run(
        &path,
        &[
            "window".into(),
            "geometry".into(),
            "1".into(),
            "-20".into(),
            "30".into(),
            "800".into(),
            "600".into(),
        ],
    )
    .unwrap();
    assert!(out.contains("-20,30 800x600"), "{out}");
    assert!(
        h.commands
            .lock()
            .unwrap()
            .contains(&Command::SetWindowGeometry {
                id: WindowId(1),
                rect: tessera_primitives::Rect::new(-20, 30, 800, 600),
            })
    );
}

#[test]
fn workspace_switch_relative_sends_workspace_switch() {
    let path = scratch();
    let h = Arc::new(CtlHandler::new());
    let _s = Server::start(&path, Arc::clone(&h)).unwrap();
    tessera_control::run(&path, &["workspace".into(), "switch".into(), "next".into()]).unwrap();
    assert!(
        h.commands
            .lock()
            .unwrap()
            .iter()
            .any(|c| matches!(c, Command::SwitchWorkspace { .. })),
    );
}

#[test]
fn workspace_switch_id_sends_direct_workspace_switch() {
    let path = scratch();
    let h = Arc::new(CtlHandler::new());
    let _s = Server::start(&path, Arc::clone(&h)).unwrap();
    let out =
        tessera_control::run(&path, &["workspace".into(), "switch".into(), "9".into()]).unwrap();
    assert!(out.contains("workspace 9"), "{out}");
    assert!(h.commands.lock().unwrap().iter().any(|c| matches!(
        c,
        Command::SwitchWorkspaceTo { id } if id.0 == 9
    )));
}

#[test]
fn bare_and_explicit_run_invocations_select_the_compositor() {
    let bare = tessera_control::Cli::try_parse_from(["tessera"]).unwrap();
    assert!(bare.runs_compositor());

    let explicit = tessera_control::Cli::try_parse_from(["tessera", "run"]).unwrap();
    assert!(explicit.runs_compositor());

    let display = tessera_control::Cli::try_parse_from(["tessera", "display"]).unwrap();
    assert!(!display.runs_compositor());
}

#[test]
fn notification_send_sends_notify_with_body() {
    let path = scratch();
    let h = Arc::new(CtlHandler::new());
    let _s = Server::start(&path, Arc::clone(&h)).unwrap();
    tessera_control::run(
        &path,
        &[
            "notification".into(),
            "send".into(),
            "Hello".into(),
            "world".into(),
        ],
    )
    .unwrap();
    assert!(
        h.commands.lock().unwrap().iter().any(|c| matches!(
            c,
            Command::Notify { summary, body, .. } if summary == "Hello" && body == "world"
        )),
        "{:?}",
        h.commands
    );
}

#[test]
fn notification_dismiss_sends_dismiss_notification() {
    let path = scratch();
    let h = Arc::new(CtlHandler::new());
    let _s = Server::start(&path, Arc::clone(&h)).unwrap();
    let out = tessera_control::run(
        &path,
        &["notification".into(), "dismiss".into(), "7".into()],
    )
    .unwrap();
    assert!(out.contains("dismissed 7"), "{out}");
    assert!(
        h.commands
            .lock()
            .unwrap()
            .iter()
            .any(|c| matches!(c, Command::DismissNotification { id: 7 })),
        "{:?}",
        h.commands
    );
}

#[test]
fn workspace_move_window_sends_move_to_workspace() {
    let path = scratch();
    let h = Arc::new(CtlHandler::new());
    let _s = Server::start(&path, Arc::clone(&h)).unwrap();
    let out = tessera_control::run(
        &path,
        &[
            "workspace".into(),
            "move-window".into(),
            "42".into(),
            "3".into(),
        ],
    )
    .unwrap();
    assert!(out.contains("moved window 42 to workspace 3"), "{out}");
    assert!(
        h.commands.lock().unwrap().iter().any(|c| matches!(
            c,
            Command::MoveToWorkspace { window: WindowId(42), workspace } if workspace.0 == 3
        )),
        "{:?}",
        h.commands
    );
}

#[test]
fn unknown_command_errors_with_usage() {
    let path = scratch();
    let _s = Server::start(&path, Arc::new(CtlHandler::new())).unwrap();
    let err = tessera_control::run(&path, &["bogus".into()]).unwrap_err();
    let rendered = err.to_string();
    assert!(
        rendered.contains("unrecognized subcommand 'bogus'"),
        "{rendered}"
    );
    assert!(rendered.contains("Usage:"), "{rendered}");
    assert_eq!(err.exit_code(), 2);
}

#[test]
fn help_command_returns_usage() {
    let path = scratch();
    let _s = Server::start(&path, Arc::new(CtlHandler::new())).unwrap();
    let out = tessera_control::run(&path, &["help".into()]).unwrap();
    assert!(out.contains("Commands:"), "{out}");
}

#[test]
fn permissions_list_renders_principals_and_grants() {
    let path = scratch();
    let _s = Server::start(&path, Arc::new(CtlHandler::new())).unwrap();
    let out = tessera_control::run(&path, &["permissions".into(), "list".into()]).unwrap();
    assert!(out.contains("Codex (prin_1)"), "{out}");
    assert!(out.contains("ceiling: Focus (gated: Close)"), "{out}");
    assert!(out.contains("Close: Allow"), "{out}");
}

#[test]
fn permissions_list_json_emits_parseable_json() {
    let path = scratch();
    let _s = Server::start(&path, Arc::new(CtlHandler::new())).unwrap();
    let out = tessera_control::run(
        &path,
        &["permissions".into(), "list".into(), "--json".into()],
    )
    .unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&out).expect("valid JSON");
    assert_eq!(parsed["principals"][0]["principal"], "prin_1");
    assert_eq!(parsed["principals"][0]["label"], "Codex");
    assert_eq!(parsed["grants"][0]["op"]["type"], "Close");
    assert_eq!(parsed["grants"][0]["decision"]["type"], "Allow");
}

#[test]
fn permissions_revoke_parses_op_names_and_confirms() {
    let path = scratch();
    let handler = Arc::new(CtlHandler::new());
    let _s = Server::start(&path, Arc::clone(&handler)).unwrap();
    let out = tessera_control::run(
        &path,
        &[
            "permissions".into(),
            "revoke".into(),
            "prin_1".into(),
            "capture_interaction_domain".into(),
        ],
    )
    .unwrap();
    assert!(
        out.contains("revoked the CaptureInteractionDomain grant for prin_1"),
        "{out}"
    );
    assert_eq!(
        handler.management_log.lock().unwrap().as_slice(),
        &["revoke:prin_1:CaptureInteractionDomain".to_string()][..]
    );
}

#[test]
fn permissions_revoke_rejects_unknown_op_names() {
    let path = scratch();
    let _s = Server::start(&path, Arc::new(CtlHandler::new())).unwrap();
    let error = tessera_control::run(
        &path,
        &[
            "permissions".into(),
            "revoke".into(),
            "prin_1".into(),
            "NotARealOperation".into(),
        ],
    )
    .expect_err("unknown op is a usage error");
    assert!(matches!(error, tessera_control::CliError::Usage(_)));
}

#[test]
fn permissions_forget_rename_and_ceiling_confirm() {
    let path = scratch();
    let handler = Arc::new(CtlHandler::new());
    let _s = Server::start(&path, Arc::clone(&handler)).unwrap();

    let out = tessera_control::run(
        &path,
        &[
            "permissions".into(),
            "rename".into(),
            "prin_1".into(),
            "OpenCode".into(),
        ],
    )
    .unwrap();
    assert!(out.contains("renamed prin_1 to 'OpenCode'"), "{out}");

    let out = tessera_control::run(
        &path,
        &["permissions".into(), "forget".into(), "prin_2".into()],
    )
    .unwrap();
    assert!(out.contains("forgot principal prin_2"), "{out}");

    let out = tessera_control::run(
        &path,
        &[
            "permissions".into(),
            "set-ceiling".into(),
            "prin_1".into(),
            "--pregrant".into(),
            "Focus,Notify".into(),
            "--gated".into(),
            "Close".into(),
        ],
    )
    .unwrap();
    assert!(out.contains("replaced the ceiling of prin_1"), "{out}");

    let log = handler.management_log.lock().unwrap();
    assert_eq!(
        log.as_slice(),
        &[
            "rename:prin_1:Some(\"OpenCode\")".to_string(),
            "forget:prin_2".to_string(),
            "ceiling:prin_1:2+1".to_string(),
        ][..]
    );
}

#[test]
fn permissions_register_prints_the_issued_credential() {
    let path = scratch();
    let _s = Server::start(&path, Arc::new(CtlHandler::new())).unwrap();
    let out = tessera_control::run(
        &path,
        &[
            "permissions".into(),
            "register".into(),
            "Fleet".into(),
            "--pregrant".into(),
            "Focus".into(),
        ],
    )
    .unwrap();
    assert!(out.contains("registered prin_9"), "{out}");
    assert!(out.contains("credential: cred_9"), "{out}");
}

#[test]
fn global_options_preserve_the_command_and_require_socket_values() {
    use tessera_control::{Cli, Command as NativeCommand, ParseErrorKind};
    let cli = Cli::try_parse_from([
        "tessera",
        "--socket",
        "one",
        "calc",
        "2+3",
        "--socket=two",
        "-j",
    ])
    .unwrap();
    assert!(cli.json);
    assert_eq!(cli.socket.as_deref(), Some(std::path::Path::new("two")));
    assert!(matches!(cli.command, Some(NativeCommand::Calc { expression }) if expression == "2+3"));
    assert_eq!(
        Cli::try_parse_from(["tessera", "--socket"])
            .unwrap_err()
            .kind,
        ParseErrorKind::Usage
    );
    let output = tessera_control::run(std::path::Path::new(""), &["--version".into()]).unwrap();
    assert!(output.starts_with("tessera "));
}

#[test]
fn config_validate_is_local_and_reports_the_schema() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("config.toml");
    std::fs::write(&path, "schema_version = 2\n").unwrap();
    let out = tessera_control::run(
        std::path::Path::new(""),
        &[
            "config".into(),
            "validate".into(),
            path.display().to_string(),
        ],
    )
    .unwrap();
    assert!(out.contains("configuration valid"), "{out}");
    assert!(out.contains("schema 2"), "{out}");
}

#[test]
fn config_validate_rejects_missing_and_malformed_theme_files() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let theme = dir.path().join("themes/pine.toml");
    std::fs::create_dir(dir.path().join("themes")).unwrap();
    std::fs::write(&path, "schema_version = 2\n[appearance]\ntheme = 'pine'").unwrap();
    let validate = || {
        tessera_control::run(
            std::path::Path::new(""),
            &[
                "config".into(),
                "validate".into(),
                path.display().to_string(),
            ],
        )
    };
    for contents in [None, Some("schema_version = 99")] {
        if let Some(contents) = contents {
            std::fs::write(&theme, contents).unwrap();
        }
        let error = validate().unwrap_err().to_string();
        assert!(
            error.contains("appearance.theme") && error.contains("pine.toml"),
            "{error}"
        );
    }
    std::fs::write(
        &theme,
        include_str!("../../../crates/tessera-theme/themes/forest.toml"),
    )
    .unwrap();
    assert!(validate().is_ok());
}

#[test]
fn config_migrate_is_explicit_and_reports_the_backup() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("config.toml");
    std::fs::write(
        &path,
        "schema_version = 1 # retained\n[ui]\nreduced_motion = true\n",
    )
    .unwrap();
    let out = tessera_control::run(
        std::path::Path::new(""),
        &[
            "config".into(),
            "migrate".into(),
            path.display().to_string(),
        ],
    )
    .unwrap();
    assert!(out.contains("from schema 1 to 2"), "{out}");
    assert!(out.contains("schema-v1.bak"), "{out}");
    let migrated = std::fs::read_to_string(&path).unwrap();
    assert!(migrated.contains("schema_version = 2 # retained"));
    tessera_config::Config::parse(&migrated).unwrap();
}

#[test]
fn config_migrate_strips_removed_dock_autohide_keys_from_v2_file() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("config.toml");
    std::fs::write(
        &path,
        "schema_version = 2\n[dock]\npinned = [\"foot.desktop\"]\nautohide = true\nautohide_timeout = 0.8\nautohide_dwell = 0.2\n",
    )
    .unwrap();
    let out = tessera_control::run(
        std::path::Path::new(""),
        &[
            "config".into(),
            "migrate".into(),
            path.display().to_string(),
        ],
    )
    .unwrap();
    assert!(out.contains("(schema 2)"), "{out}");
    assert!(out.contains("schema-v2.bak"), "{out}");
    let migrated = std::fs::read_to_string(&path).unwrap();
    assert!(!migrated.contains("autohide"));
    assert!(migrated.contains("pinned = [\"foot.desktop\"]"));
    tessera_config::Config::parse(&migrated).unwrap();
}

#[test]
fn live_doctor_and_frame_stats_still_query_the_session() {
    let path = scratch();
    let _server = Server::start(&path, Arc::new(CtlHandler::new())).unwrap();
    for args in [
        vec!["--json".into(), "doctor".into()],
        vec!["--json".into(), "system".into(), "frame-stats".into()],
    ] {
        let output = tessera_control::run(&path, &args).unwrap();
        let report: serde_json::Value = serde_json::from_str(&output).unwrap();
        assert!(report["frame"].is_object());
        assert!(report["host"]["pressure"].is_object());
        assert!(report["host"]["pressure"]["swap_in_pages_per_s"].is_null());
    }
}
