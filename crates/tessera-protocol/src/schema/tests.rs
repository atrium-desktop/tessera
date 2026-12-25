use super::*;

#[test]
fn request_getwindows_serializes_as_tagged_unit() {
    let json = serde_json::to_string(&Request::GetWindows).unwrap();
    assert_eq!(json, r#"{"type":"GetWindows"}"#);
    let all_json = serde_json::to_string(&Request::GetAllWindows).unwrap();
    assert_eq!(all_json, r#"{"type":"GetAllWindows"}"#);
    let back: Request = serde_json::from_str(&all_json).unwrap();
    assert_eq!(back, Request::GetAllWindows);
}

#[test]
fn hello_round_trips() {
    let req = Request::Hello {
        version: PROTOCOL_VERSION,
        caps: ConnectionCapabilities {
            query: true,
            control: false,
            input: false,
            session: true,
            interaction_domain: false,
        },
        scope: None,
        lease: Some(LeaseRequest::default()),
        agent: None,
        delegated_subject: None,
    };
    let json = serde_json::to_string(&req).unwrap();
    let back: Request = serde_json::from_str(&json).unwrap();
    assert_eq!(back, req);
}

#[test]
fn hello_with_agent_declaration_round_trips() {
    let req = Request::Hello {
        version: PROTOCOL_VERSION,
        caps: ConnectionCapabilities::QUERY,
        scope: None,
        lease: None,
        agent: Some(AgentHello {
            label: Some("Codex".into()),
            requested: vec![
                ActorCapability::Focus,
                ActorCapability::CaptureInteractionDomain,
            ],
            credential: Some("cred".into()),
        }),
        delegated_subject: None,
    };
    let json = serde_json::to_string(&req).unwrap();
    let back: Request = serde_json::from_str(&json).unwrap();
    assert_eq!(back, req);
}

#[test]
fn exact_resource_grant_requests_round_trip_without_ambient_fields() {
    let resource = ActorResource::NetworkOrigin {
        scheme: "https".into(),
        host: "amazon.com".into(),
        port: None,
    };
    for request in [
        Request::RequestResourceGrant {
            resource: resource.clone(),
            ttl_ms: 30_000,
            uses: 1,
        },
        Request::ConsumeResourceGrant {
            id: ResourceGrantId("opaque-handle".into()),
            resource,
        },
        Request::RevokeResourceGrant {
            id: ResourceGrantId("opaque-handle".into()),
        },
    ] {
        let encoded = serde_json::to_string(&request).unwrap();
        assert_eq!(serde_json::from_str::<Request>(&encoded).unwrap(), request);
    }
}

#[test]
fn response_hello_carries_pairing_outcome_only_when_present() {
    let bare = Response::Hello {
        version: PROTOCOL_VERSION,
        caps: ConnectionCapabilities::QUERY,
        scope: Scope::unscoped(),
        lease: None,
        session: None,
        agent: None,
    };
    assert!(
        serde_json::to_value(&bare).unwrap().get("agent").is_none(),
        "absent pairing stays off the wire"
    );
    let paired = Response::Hello {
        version: PROTOCOL_VERSION,
        caps: ConnectionCapabilities::QUERY,
        scope: Scope::unscoped(),
        lease: None,
        session: None,
        agent: Some(AgentIssued {
            principal: "prin_1".into(),
            credential: Some("cred".into()),
        }),
    };
    let json = serde_json::to_string(&paired).unwrap();
    let back: Response = serde_json::from_str(&json).unwrap();
    assert_eq!(
        serde_json::to_value(back).unwrap(),
        serde_json::to_value(&paired).unwrap(),
        "pairing outcome round-trips"
    );
}

#[test]
fn sensitive_response_copies_are_zeroized_explicitly() {
    let mut hello = Response::Hello {
        version: PROTOCOL_VERSION,
        caps: ConnectionCapabilities::QUERY,
        scope: Scope::unscoped(),
        lease: None,
        session: None,
        agent: Some(AgentIssued {
            principal: "prin_1".into(),
            credential: Some("credential-secret".into()),
        }),
    };
    hello.zeroize_sensitive();
    let Response::Hello {
        agent: Some(AgentIssued { credential, .. }),
        ..
    } = &hello
    else {
        panic!("expected paired hello")
    };
    assert_eq!(credential.as_deref(), Some(""));

    let mut registered = Response::AgentRegistered {
        principal: "prin_2".into(),
        credential: "registered-secret".into(),
    };
    registered.zeroize_sensitive();
    let Response::AgentRegistered { credential, .. } = registered else {
        panic!("expected registered agent")
    };
    assert!(credential.is_empty());

    let mut secret = SecretPromptResult::Secret {
        value: "typed-secret".into(),
    };
    secret.zeroize();
    assert_eq!(
        secret,
        SecretPromptResult::Secret {
            value: String::new()
        }
    );

    let response_debug = format!(
        "{:?}",
        Response::SecretPrompted {
            result: SecretPromptResult::Secret {
                value: "never-log-me".into()
            }
        }
    );
    assert_eq!(response_debug, "SecretPrompted");
    assert!(!response_debug.contains("never-log-me"));
    let hello_debug = format!(
        "{:?}",
        AgentHello {
            label: Some("Agent".into()),
            requested: Vec::new(),
            credential: Some("never-log-this-credential".into()),
        }
    );
    assert!(hello_debug.contains("[REDACTED]"));
    assert!(!hello_debug.contains("never-log-this-credential"));
}

#[test]
fn caps_intersect_and_force_query() {
    let client = ConnectionCapabilities {
        query: true,
        control: true,
        input: true,
        session: true,
        interaction_domain: true,
    };
    let policy = ConnectionCapabilities::QUERY; // query only
    let granted = policy.intersect(client).with_query_always();
    assert!(granted.query);
    assert!(!granted.control);
    assert!(!granted.input);
    assert!(!granted.session);
}

#[test]
fn capabilities_from_older_v2_peer_default_input_off() {
    let caps: ConnectionCapabilities =
        serde_json::from_str(r#"{"query":true,"control":true,"session":false}"#).unwrap();
    assert!(caps.query);
    assert!(caps.control);
    assert!(!caps.input);
}

#[test]
fn windows_response_round_trips_with_a_window() {
    let mut w = Window::new(WindowId(42));
    w.title = Some("demo".into());
    w.app_id = Some("org.example.app".into());
    w.state.activated = true;
    let resp = Response::Windows { windows: vec![w] };
    let json = serde_json::to_string(&resp).unwrap();
    let back: Response = serde_json::from_str(&json).unwrap();
    match back {
        Response::Windows { windows } => {
            assert_eq!(windows.len(), 1);
            assert_eq!(windows[0].id, WindowId(42));
            assert_eq!(windows[0].title.as_deref(), Some("demo"));
            assert!(windows[0].state.activated);
        }
        _ => panic!("expected Windows"),
    }
}

#[test]
fn command_round_trips_and_tags() {
    let cmd = Command::Close { id: WindowId(7) };
    let json = serde_json::to_string(&cmd).unwrap();
    assert!(json.contains(r#""type":"Close""#), "{json}");
    assert!(json.contains(r#""id":7"#), "{json}");
    let back: Command = serde_json::from_str(&json).unwrap();
    assert_eq!(back, cmd);
}

#[test]
fn minimize_command_round_trips_and_is_window_scoped() {
    let cmd = Command::Minimize { id: WindowId(9) };
    let json = serde_json::to_string(&cmd).unwrap();
    assert_eq!(json, r#"{"type":"Minimize","id":9}"#);
    assert_eq!(serde_json::from_str::<Command>(&json).unwrap(), cmd);

    let scope = Scope {
        windows: Some(vec![WindowId(9)]),
        ops: Some(vec![ActorCapability::Minimize]),
        ..Scope::default()
    };
    assert!(scope.permits(&cmd));
    assert!(!scope.permits(&Command::Minimize { id: WindowId(10) }));
}

#[test]
fn geometry_command_is_control_scoped_and_validated() {
    let cmd = Command::SetWindowGeometry {
        id: WindowId(9),
        rect: Rect::new(10, 20, 800, 600),
    };
    let json = serde_json::to_string(&cmd).unwrap();
    assert_eq!(serde_json::from_str::<Command>(&json).unwrap(), cmd);
    assert!(cmd.required_cap().control);
    assert!(cmd.validate().is_ok());
    assert!(
        Command::SetWindowGeometry {
            id: WindowId(9),
            rect: Rect::new(0, 0, 0, 600),
        }
        .validate()
        .is_err()
    );

    let scope = Scope {
        windows: Some(vec![WindowId(9)]),
        ops: Some(vec![ActorCapability::SetWindowGeometry]),
        ..Scope::default()
    };
    assert!(scope.permits(&cmd));
}

#[test]
fn synthetic_input_is_separately_capability_and_window_scoped() {
    let cmd = Command::InjectInput {
        id: WindowId(9),
        actions: vec![SyntheticInputAction::Click {
            position: tessera_primitives::Point { x: 20, y: 30 },
            button: 0x110,
        }],
    };
    let json = serde_json::to_string(&cmd).unwrap();
    assert_eq!(serde_json::from_str::<Command>(&json).unwrap(), cmd);
    let cap = cmd.required_cap();
    assert!(cap.input);
    assert!(!cap.control);
    assert!(cmd.validate().is_ok());

    let scope = Scope {
        windows: Some(vec![WindowId(9)]),
        ops: Some(vec![ActorCapability::InjectInput]),
        ..Scope::default()
    };
    assert!(scope.permits(&cmd));
    assert!(!scope.permits(&Command::InjectInput {
        id: WindowId(10),
        actions: vec![SyntheticInputAction::KeyPress { code: 30 }],
    }));
    assert!(
        Command::InjectInput {
            id: WindowId(9),
            actions: vec![],
        }
        .validate()
        .is_err()
    );
}

#[test]
fn required_cap_separates_control_and_session() {
    assert!(
        Command::Focus {
            id: WindowId(1),
            reveal: true
        }
        .required_cap()
        .control
    );
    assert!(Command::Cycle { forward: true }.required_cap().control);
    assert!(Command::Quit.required_cap().session);
    assert!(!Command::Quit.required_cap().control);
    assert!(
        Command::InjectInput {
            id: WindowId(1),
            actions: vec![SyntheticInputAction::KeyPress { code: 30 }],
        }
        .required_cap()
        .input
    );
}

#[test]
fn unguarded_interaction_domain_input_is_not_part_of_the_protocol() {
    let legacy =
        r#"{"type":"InjectInteractionDomainInput","interaction_domain":2,"id":9,"actions":[]}"#;
    assert!(serde_json::from_str::<Command>(legacy).is_err());
}

#[test]
fn event_serializes_as_tagged_unit() {
    let json = serde_json::to_string(&Event::WindowsChanged).unwrap();
    assert_eq!(json, r#"{"type":"WindowsChanged"}"#);
    let back: Event = serde_json::from_str(&json).unwrap();
    assert_eq!(back, Event::WindowsChanged);
}

#[test]
fn space_use_event_preserves_maximized_and_fullscreen() {
    let maximized = Event::SpaceUseChanged {
        state: SpaceUse::Maximized,
    };
    let fullscreen = Event::SpaceUseChanged {
        state: SpaceUse::Fullscreen,
    };
    let maximized_json = serde_json::to_string(&maximized).unwrap();
    let fullscreen_json = serde_json::to_string(&fullscreen).unwrap();
    assert!(maximized_json.contains(r#""state":"maximized""#));
    assert!(fullscreen_json.contains(r#""state":"fullscreen""#));
    assert_ne!(maximized_json, fullscreen_json);
    assert_eq!(
        serde_json::from_str::<Event>(&fullscreen_json).unwrap(),
        fullscreen
    );
}

#[test]
fn set_maximized_command_round_trips_and_uses_atomic_state_authority() {
    let command = Command::SetMaximized {
        id: WindowId(42),
        maximized: true,
    };
    let json = serde_json::to_string(&command).unwrap();
    assert_eq!(serde_json::from_str::<Command>(&json).unwrap(), command);
    assert_eq!(command.op_class(), ActorCapability::SetWindowMaximized);
    assert!(command.required_cap().control);
}

#[test]
fn set_fullscreen_command_round_trips_and_uses_atomic_state_authority() {
    let command = Command::SetFullscreen {
        id: WindowId(42),
        fullscreen: true,
    };
    let json = serde_json::to_string(&command).unwrap();
    assert!(json.contains(r#""type":"SetFullscreen""#), "{json}");
    assert_eq!(serde_json::from_str::<Command>(&json).unwrap(), command);
    assert_eq!(command.op_class(), ActorCapability::SetWindowFullscreen);
    assert!(command.required_cap().control);
    // The TransactOp mirror maps back to the same command in both
    // directions, so a batch op can never drift from its command.
    let op = TransactOp::from_command(&command).expect("fullscreen op");
    assert_eq!(op.command(), command);
    let scope = Scope {
        windows: Some(vec![WindowId(42)]),
        ops: Some(vec![ActorCapability::SetWindowFullscreen]),
        ..Scope::default()
    };
    assert!(scope.permits(&command));
    assert!(!scope.permits(&Command::SetFullscreen {
        id: WindowId(43),
        fullscreen: true,
    }));
}

#[test]
fn switch_workspace_command_round_trips() {
    // A nested internally-tagged enum (Command variant carrying `Switch`).
    let cmd = Command::SwitchWorkspace { dir: Switch::Next };
    let json = serde_json::to_string(&cmd).unwrap();
    assert!(json.contains(r#""type":"SwitchWorkspace""#), "{json}");
    assert!(json.contains(r#""dir":{"type":"Next"}"#), "{json}");
    let back: Command = serde_json::from_str(&json).unwrap();
    assert_eq!(back, cmd);
}

#[test]
fn system_control_command_has_a_stable_tagged_shape() {
    let cmd = Command::System {
        action: SystemAction::SetVolume { level: 55 },
    };
    let json = serde_json::to_string(&cmd).unwrap();
    assert_eq!(
        json,
        r#"{"type":"System","action":{"type":"SetVolume","level":55}}"#
    );
    assert_eq!(serde_json::from_str::<Command>(&json).unwrap(), cmd);
    assert_eq!(cmd.op_class(), ActorCapability::ControlAudioOutput);
    assert!(cmd.required_cap().control);
    assert!(cmd.validate().is_ok());
}

#[test]
fn output_power_command_has_a_stable_tagged_shape() {
    let cmd = Command::System {
        action: SystemAction::SetOutputPower { powered: false },
    };
    let json = serde_json::to_string(&cmd).unwrap();
    assert_eq!(
        json,
        r#"{"type":"System","action":{"type":"SetOutputPower","powered":false}}"#
    );
    assert_eq!(serde_json::from_str::<Command>(&json).unwrap(), cmd);
    assert!(cmd.required_cap().control);
}

#[test]
fn power_profile_command_round_trips() {
    let cmd = Command::System {
        action: SystemAction::SetPowerProfile {
            name: "work".into(),
        },
    };
    let json = serde_json::to_string(&cmd).unwrap();
    assert_eq!(
        json,
        r#"{"type":"System","action":{"type":"SetPowerProfile","name":"work"}}"#
    );
    assert_eq!(serde_json::from_str::<Command>(&json).unwrap(), cmd);
    assert_eq!(cmd.op_class(), ActorCapability::ControlPowerMode);
    assert!(cmd.required_cap().control);
    assert!(cmd.validate().is_ok());
}

#[test]
fn system_status_carries_the_resolved_profile() {
    let mut status = SystemStatus::default();
    status.power_profile.name = "work".into();
    let json = serde_json::to_string(&status).unwrap();
    assert_eq!(serde_json::from_str::<SystemStatus>(&json).unwrap(), status);
}

#[test]
fn system_status_carries_the_keyboard_backlight_step_count_additively() {
    // Additive field (ADR-0168 amendment, ADR-0140 precedent): a peer that
    // predates it deserializes the same status without the key, so no protocol
    // bump is required.
    let status = SystemStatus {
        kbd_brightness: Some(66),
        kbd_brightness_levels: Some(4),
        ..SystemStatus::default()
    };
    let json = serde_json::to_string(&status).unwrap();
    assert!(json.contains(r#""kbd_brightness_levels":4"#), "{json}");
    let legacy_json = json.replace(r#","kbd_brightness_levels":4"#, "");
    let parsed: SystemStatus = serde_json::from_str(&legacy_json).unwrap();
    assert_eq!(parsed.kbd_brightness_levels, None);
    assert_eq!(parsed.kbd_brightness, Some(66));
    assert_eq!(
        serde_json::from_str::<SystemStatus>(&json)
            .unwrap()
            .kbd_brightness_levels,
        Some(4)
    );
}

#[test]
fn system_status_carries_bluetooth_devices_additively() {
    // Additive fields (ADR-0175, ADR-0140 precedent): a peer that predates the
    // Bluetooth subsystem deserializes the same status without the keys, so no
    // protocol bump is required. The device list is the interesting case — it
    // nests `BluetoothDevice` records, so each of its own later fields must
    // also default rather than fail the whole list.
    let status = SystemStatus {
        bluetooth_enabled: Some(true),
        bluetooth_state: tessera_desktop::system::BluetoothLinkState::Connected,
        bluetooth_devices: vec![tessera_desktop::system::BluetoothDevice {
            address: "AC:12:34:56:78:9A".to_string(),
            name: "Sony WH-1000XM5".to_string(),
            kind: tessera_desktop::system::BluetoothKind::Audio,
            connected: true,
            paired: true,
            trusted: true,
        }],
        ..SystemStatus::default()
    };
    let json = serde_json::to_string(&status).unwrap();
    assert!(json.contains(r#""bluetooth_state":"Connected""#), "{json}");
    assert!(json.contains(r#""bluetooth_devices":[{"#), "{json}");
    assert!(json.contains(r#""address":"AC:12:34:56:78:9A""#), "{json}");

    // A legacy peer drops the three new keys and still parses, landing on the
    // honest "no Bluetooth service" default rather than an error.
    let legacy_json = json
        .replace(r#","bluetooth_state":"Connected""#, "")
        .replace(
            r#","bluetooth_devices":[{"address":"AC:12:34:56:78:9A","name":"Sony WH-1000XM5","kind":"Audio","connected":true,"paired":true,"trusted":true}]"#,
            "",
        );
    let parsed: SystemStatus = serde_json::from_str(&legacy_json).unwrap();
    assert_eq!(
        parsed.bluetooth_state,
        tessera_desktop::system::BluetoothLinkState::Disabled
    );
    assert!(parsed.bluetooth_devices.is_empty());

    // The full round-trip preserves the device record.
    let round = serde_json::from_str::<SystemStatus>(&json).unwrap();
    assert_eq!(
        round.bluetooth_state,
        tessera_desktop::system::BluetoothLinkState::Connected
    );
    assert_eq!(round.bluetooth_devices, status.bluetooth_devices);
}

#[test]
fn system_status_carries_audio_outputs_additively() {
    // Additive field (ADR-0215, ADR-0140 precedent): a peer that predates the
    // audio-output inventory deserializes the same status without the key, so
    // no protocol bump is required. An empty list is also what a host with no
    // sound server reports, which presentation reads as "nothing to choose".
    let status = SystemStatus {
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
        ..SystemStatus::default()
    };
    let json = serde_json::to_string(&status).unwrap();
    assert!(json.contains(r#""audio_outputs":[{"#), "{json}");
    assert!(json.contains(r#""name":"bluez_output.AA.1""#), "{json}");
    assert!(json.contains(r#""kind":"Bluetooth""#), "{json}");
    assert!(json.contains(r#""is_default":true"#), "{json}");

    let legacy_json = json.replace(
        &format!(
            r#","audio_outputs":{}"#,
            serde_json::to_string(&status.audio_outputs).unwrap()
        ),
        "",
    );
    assert!(!legacy_json.contains("audio_outputs"), "{legacy_json}");
    let parsed: SystemStatus = serde_json::from_str(&legacy_json).unwrap();
    assert!(parsed.audio_outputs.is_empty());

    let round = serde_json::from_str::<SystemStatus>(&json).unwrap();
    assert_eq!(round.audio_outputs, status.audio_outputs);
}

#[test]
fn system_status_carries_audio_inputs_additively() {
    // The capture half of the audio inventory is additive in exactly the same
    // way the playback half is (ADR-0216, ADR-0140 precedent): a peer that
    // predates it deserializes the same status without the keys, so no protocol
    // bump is required. An empty list is also what a host with no sound server
    // reports, and `microphone_active` defaults to `false` — "nothing is
    // recording" is the honest reading when the field is absent, because a
    // missing field cannot be evidence of capture.
    let status = SystemStatus {
        audio_inputs: vec![tessera_desktop::system::AudioInput {
            name: "alsa_input.pci-mic".into(),
            description: "Digital Microphone".into(),
            kind: tessera_desktop::system::AudioInputKind::BuiltIn,
            is_default: true,
        }],
        microphone_volume: Some(72),
        microphone_muted: true,
        microphone_active: true,
        ..SystemStatus::default()
    };
    let json = serde_json::to_string(&status).unwrap();
    assert!(json.contains(r#""audio_inputs":[{"#), "{json}");
    assert!(json.contains(r#""name":"alsa_input.pci-mic""#), "{json}");
    assert!(json.contains(r#""kind":"BuiltIn""#), "{json}");
    assert!(json.contains(r#""microphone_volume":72"#), "{json}");
    assert!(json.contains(r#""microphone_muted":true"#), "{json}");
    assert!(json.contains(r#""microphone_active":true"#), "{json}");

    let legacy_json = json
        .replace(
            &format!(
                r#","audio_inputs":{}"#,
                serde_json::to_string(&status.audio_inputs).unwrap()
            ),
            "",
        )
        .replace(r#","microphone_volume":72"#, "")
        .replace(r#","microphone_muted":true"#, "")
        .replace(r#","microphone_active":true"#, "");
    let parsed: SystemStatus = serde_json::from_str(&legacy_json).unwrap();
    assert!(parsed.audio_inputs.is_empty());
    assert_eq!(parsed.microphone_volume, None);
    assert!(!parsed.microphone_muted);
    assert!(
        !parsed.microphone_active,
        "absent is not evidence of capture"
    );

    let round = serde_json::from_str::<SystemStatus>(&json).unwrap();
    assert_eq!(round.audio_inputs, status.audio_inputs);
    assert_eq!(round.microphone_volume, Some(72));
    assert!(round.microphone_muted && round.microphone_active);
}

#[test]
fn microphone_commands_round_trip_and_validate_bounds() {
    // The microphone intents are name- and range-addressed exactly like the
    // playback ones, and are held to the same bounds at the transport
    // (ADR-0216).
    let set_input = Command::System {
        action: SystemAction::SetAudioInput {
            name: "alsa_input.pci-mic".into(),
        },
    };
    let json = serde_json::to_string(&set_input).unwrap();
    assert!(
        json.contains(
            r#"{"type":"System","action":{"type":"SetAudioInput","name":"alsa_input.pci-mic"}}"#
        ),
        "{json}"
    );
    assert_eq!(serde_json::from_str::<Command>(&json).unwrap(), set_input);
    assert_eq!(set_input.op_class(), ActorCapability::ControlAudioInput);
    assert!(set_input.validate().is_ok());

    let mute = Command::System {
        action: SystemAction::ToggleMicrophoneMute,
    };
    let json = serde_json::to_string(&mute).unwrap();
    assert!(json.contains(r#""type":"ToggleMicrophoneMute""#), "{json}");
    assert_eq!(serde_json::from_str::<Command>(&json).unwrap(), mute);
    assert!(mute.validate().is_ok());

    let empty = Command::System {
        action: SystemAction::SetAudioInput { name: "  ".into() },
    };
    assert!(empty.validate().is_err());
    let too_long = Command::System {
        action: SystemAction::SetAudioInput {
            name: "x".repeat(tessera_desktop::system::MAX_AUDIO_INPUT_NAME + 1),
        },
    };
    assert!(too_long.validate().is_err());
    let out_of_range = Command::System {
        action: SystemAction::SetMicrophoneVolume { level: 101 },
    };
    assert!(out_of_range.validate().is_err());
    assert!(
        Command::System {
            action: SystemAction::SetMicrophoneVolume { level: 100 },
        }
        .validate()
        .is_ok()
    );
}

#[test]
fn set_audio_output_command_round_trips() {
    // The intent names the server's node name, not a node number: numbers are
    // reassigned when the sound server restarts, so a wire value carrying one
    // would silently route to a different device after a restart (ADR-0215).
    let cmd = Command::System {
        action: SystemAction::SetAudioOutput {
            name: "alsa_output.pci-speaker".into(),
        },
    };
    let json = serde_json::to_string(&cmd).unwrap();
    assert!(
        json.contains(r#"{"type":"System","action":{"type":"SetAudioOutput","name":"alsa_output.pci-speaker"}}"#),
        "{json}"
    );
    assert_eq!(serde_json::from_str::<Command>(&json).unwrap(), cmd);
    assert_eq!(cmd.op_class(), ActorCapability::ControlAudioOutput);
    assert!(cmd.required_cap().control);
    assert!(cmd.validate().is_ok());

    // An empty name is refused at the transport, like every other
    // string-addressed system intent.
    let empty = Command::System {
        action: SystemAction::SetAudioOutput { name: "  ".into() },
    };
    assert!(empty.validate().is_err());
    let too_long = Command::System {
        action: SystemAction::SetAudioOutput {
            name: "x".repeat(tessera_desktop::system::MAX_AUDIO_OUTPUT_NAME + 1),
        },
    };
    assert!(too_long.validate().is_err());
}

#[test]
fn set_audio_profile_command_round_trips() {
    let cmd = Command::System {
        action: SystemAction::SetAudioProfile {
            device: "bluez_card.C8_24_78_B8_93_EC".into(),
            profile: "a2dp-sink".into(),
        },
    };
    let json = serde_json::to_string(&cmd).unwrap();
    assert!(
        json.contains(
            r#"{"type":"System","action":{"type":"SetAudioProfile","device":"bluez_card.C8_24_78_B8_93_EC","profile":"a2dp-sink"}}"#
        ),
        "{json}"
    );
    assert_eq!(serde_json::from_str::<Command>(&json).unwrap(), cmd);
    assert_eq!(cmd.op_class(), ActorCapability::ControlAudioOutput);
    assert!(cmd.required_cap().control);
    assert!(cmd.validate().is_ok());

    for invalid in [
        SystemAction::SetAudioProfile {
            device: "  ".into(),
            profile: "a2dp-sink".into(),
        },
        SystemAction::SetAudioProfile {
            device: "bluez_card.x".into(),
            profile: " ".into(),
        },
        SystemAction::SetAudioProfile {
            device: "x".repeat(tessera_desktop::system::MAX_AUDIO_OUTPUT_NAME + 1),
            profile: "a2dp-sink".into(),
        },
        SystemAction::SetAudioProfile {
            device: "bluez_card.x".into(),
            profile: "x".repeat(tessera_desktop::system::MAX_AUDIO_PROFILE_NAME + 1),
        },
    ] {
        assert!(Command::System { action: invalid }.validate().is_err());
    }
}

#[test]
fn system_status_carries_audio_devices_additively() {
    let status = tessera_desktop::system::SystemStatus {
        audio_devices: vec![tessera_desktop::system::AudioDevice {
            name: "bluez_card.C8_24_78_B8_93_EC".into(),
            description: "EDIFIER W830NB".into(),
            kind: tessera_desktop::system::AudioOutputKind::Bluetooth,
            profiles: vec![
                tessera_desktop::system::AudioProfile {
                    name: "a2dp-sink".into(),
                    description: "High Fidelity Playback (A2DP Sink, codec SBC)".into(),
                    is_active: true,
                },
                tessera_desktop::system::AudioProfile {
                    name: "headset-head-unit".into(),
                    description: "Headset Head Unit (HSP/HFP, codec MSBC)".into(),
                    is_active: false,
                },
            ],
        }],
        ..tessera_desktop::system::SystemStatus::default()
    };
    let json = serde_json::to_string(&status).unwrap();
    assert!(json.contains(r#""audio_devices":[{"#), "{json}");
    let legacy_json = json.replace(
        &format!(
            r#","audio_devices":{}"#,
            serde_json::to_string(&status.audio_devices).unwrap()
        ),
        "",
    );
    assert!(!legacy_json.contains("audio_devices"), "{legacy_json}");
    let parsed: tessera_desktop::system::SystemStatus = serde_json::from_str(&legacy_json).unwrap();
    assert!(parsed.audio_devices.is_empty());
    let round: tessera_desktop::system::SystemStatus = serde_json::from_str(&json).unwrap();
    assert_eq!(round.audio_devices, status.audio_devices);
}

#[test]
fn move_to_workspace_command_round_trips() {
    let cmd = Command::MoveToWorkspace {
        window: WindowId(42),
        workspace: WorkspaceId(3),
    };
    let json = serde_json::to_string(&cmd).unwrap();
    assert!(json.contains(r#""type":"MoveToWorkspace""#), "{json}");
    assert!(
        json.contains(r#""window":42"#) && json.contains(r#""workspace":3"#),
        "{json}"
    );
    assert_eq!(serde_json::from_str::<Command>(&json).unwrap(), cmd);
    assert!(cmd.required_cap().control);
}

#[test]
fn dismiss_notification_command_round_trips() {
    let cmd = Command::DismissNotification { id: 7 };
    let json = serde_json::to_string(&cmd).unwrap();
    assert_eq!(json, r#"{"type":"DismissNotification","id":7}"#);
    assert_eq!(serde_json::from_str::<Command>(&json).unwrap(), cmd);
    assert!(cmd.required_cap().control);
}

#[test]
fn unscoped_scope_fails_closed() {
    let s = Scope::unscoped();
    assert!(!s.permits(&Command::Focus {
        id: WindowId(1),
        reveal: true
    }));
    assert!(!s.permits(&Command::Close { id: WindowId(99) }));
    assert!(!s.permits(&Command::Quit));
    assert!(!s.permits(&Command::InjectInput {
        id: WindowId(1),
        actions: vec![SyntheticInputAction::KeyPress { code: 30 }],
    }));
}

#[test]
fn scoped_ops_reject_unlisted_commands() {
    let s = Scope {
        ops: Some(vec![ActorCapability::Focus]),
        ..Scope::default()
    };
    assert!(s.permits(&Command::Focus {
        id: WindowId(1),
        reveal: true
    }));
    assert!(!s.permits(&Command::Close { id: WindowId(1) }));
}

#[test]
fn scope_ask_ops_serialize_only_when_present() {
    let with_ask = Scope {
        ask_ops: Some(vec![ActorCapability::Close]),
        ..Scope::default()
    };
    let json = serde_json::to_value(&with_ask).unwrap();
    assert_eq!(json["ask_ops"], serde_json::json!([{ "type": "Close" }]));
    assert_eq!(
        serde_json::from_value::<Scope>(json).unwrap(),
        with_ask,
        "ask_ops round-trips"
    );
    assert!(
        serde_json::to_value(Scope::default())
            .unwrap()
            .get("ask_ops")
            .is_none(),
        "absent ask_ops stays off the wire"
    );
}

#[test]
fn ask_ops_make_unlisted_commands_requestable_not_permitted() {
    let s = Scope {
        ops: Some(vec![ActorCapability::Focus]),
        ask_ops: Some(vec![ActorCapability::Close]),
        ..Scope::default()
    };
    let close = Command::Close { id: WindowId(1) };
    assert!(!s.permits(&close), "an ask entry never pre-grants");
    assert_eq!(
        s.decide_command(&close),
        AuthorizationDecision::Ask(ActorCapability::Close)
    );
    assert_eq!(
        s.decide_command(&Command::Focus {
            id: WindowId(1),
            reveal: true
        }),
        AuthorizationDecision::Permit
    );
    assert_eq!(
        s.decide_command(&Command::Minimize { id: WindowId(1) }),
        AuthorizationDecision::Deny,
        "neither ops nor ask_ops names Minimize"
    );
}

#[test]
fn ask_decision_still_enforces_resource_allowlists() {
    let s = Scope {
        windows: Some(vec![WindowId(1)]),
        ops: Some(vec![ActorCapability::Focus]),
        ask_ops: Some(vec![ActorCapability::Close]),
        ..Scope::default()
    };
    assert_eq!(
        s.decide_command(&Command::Close { id: WindowId(1) }),
        AuthorizationDecision::Ask(ActorCapability::Close)
    );
    assert_eq!(
        s.decide_command(&Command::Close { id: WindowId(9) }),
        AuthorizationDecision::Deny,
        "a window outside the allowlist is outside the ask ceiling"
    );
}

#[test]
fn unscoped_scope_never_asks() {
    let s = Scope::unscoped();
    assert!(!s.asks(ActorCapability::Close));
    assert_eq!(
        s.decide_interaction_domain_input(InteractionDomainId(2)),
        AuthorizationDecision::Deny
    );
    assert_eq!(
        s.decide_interaction_domain_capture(InteractionDomainId(2)),
        AuthorizationDecision::Deny
    );
}

#[test]
fn workspace_state_authority_is_narrow_for_both_grant_paths() {
    use tessera_authority::interaction_domain::{
        InteractionDomainState, InteractionGroupId, VirtualOutput,
    };
    let domain = InteractionDomainId(2);
    let op = ActorCapability::SetInteractionDomainState;
    let state = |interaction_domain| InteractionDomainMutation::SetState {
        interaction_domain,
        state: InteractionDomainState::Paused,
    };
    let transaction = |mutations| InteractionDomainAction::Transact {
        expected_revision: Some(3),
        mutations,
    };
    for ask in [true, false] {
        let scope = Scope {
            interaction_domains: Some(vec![domain]),
            ops: (!ask).then_some(vec![op]),
            ask_ops: ask.then_some(vec![op]),
            ..Scope::default()
        };
        let decide = |mutations| scope.decide_interaction_domain_action(&transaction(mutations));
        assert_eq!(
            decide(vec![state(domain)]),
            if ask {
                AuthorizationDecision::Ask(op)
            } else {
                AuthorizationDecision::Permit
            }
        );
        assert_eq!(decide(vec![]), AuthorizationDecision::Deny);
        for mutation in [
            state(InteractionDomainId(3)),
            InteractionDomainMutation::TransferWindow {
                window: WindowId(1),
                target: domain,
                retain_source_as_observer: false,
                expected_members: Some([WindowId(1)].into()),
            },
            InteractionDomainMutation::SetObserver {
                group: InteractionGroupId(1),
                interaction_domain: domain,
                observe: true,
            },
            InteractionDomainMutation::ConfigureOutput {
                interaction_domain: domain,
                output: VirtualOutput {
                    width: 800,
                    height: 600,
                    scale_milli: 1000,
                    refresh_mhz: 60000,
                },
            },
        ] {
            assert_eq!(
                decide(vec![state(domain), mutation.clone()]),
                AuthorizationDecision::Deny
            );
            assert_eq!(
                decide(vec![mutation, state(domain)]),
                AuthorizationDecision::Deny
            );
        }
    }
}

#[test]
fn interaction_domain_action_and_capture_have_ask_decisions() {
    let s = Scope {
        ask_ops: Some(vec![
            ActorCapability::TransactInteractionDomain,
            ActorCapability::CaptureInteractionDomain,
        ]),
        ..Scope::default()
    };
    let transact = InteractionDomainAction::Transact {
        expected_revision: None,
        mutations: vec![InteractionDomainMutation::SetState {
            interaction_domain: InteractionDomainId(2),
            state: tessera_authority::interaction_domain::InteractionDomainState::Paused,
        }],
    };
    assert!(!s.permits_interaction_domain_action(&transact));
    assert_eq!(
        s.decide_interaction_domain_action(&transact),
        AuthorizationDecision::Ask(ActorCapability::TransactInteractionDomain)
    );
    assert_eq!(
        s.decide_interaction_domain_capture(InteractionDomainId(2)),
        AuthorizationDecision::Ask(ActorCapability::CaptureInteractionDomain)
    );
    let create = InteractionDomainAction::Create {
        label: "agent".into(),
        capabilities: SeatCapabilities::POINTER_KEYBOARD,
        output: None,
    };
    assert_eq!(
        s.decide_interaction_domain_action(&create),
        AuthorizationDecision::Deny,
        "CreateInteractionDomain is in neither ops nor ask_ops"
    );
}

#[test]
fn scoped_windows_enforce_allowlist() {
    let s = Scope {
        windows: Some(vec![WindowId(1), WindowId(2)]),
        ops: Some(vec![ActorCapability::Focus]),
        ..Scope::default()
    };
    assert!(s.permits(&Command::Focus {
        id: WindowId(1),
        reveal: true
    }));
    assert!(s.permits(&Command::Focus {
        id: WindowId(2),
        reveal: true
    }));
    assert!(!s.permits(&Command::Focus {
        id: WindowId(3),
        reveal: true
    }));
}

#[test]
fn session_commands_require_explicit_quit_session_capability() {
    let empty = Scope {
        ops: Some(vec![]),
        ..Scope::default()
    };
    assert!(
        !empty.permits(&Command::Quit),
        "Quit must require ActorCapability::QuitSession"
    );
    let quit_scope = Scope {
        ops: Some(vec![ActorCapability::QuitSession]),
        ..Scope::default()
    };
    assert!(quit_scope.permits(&Command::Quit));
}

#[test]
fn move_to_workspace_checks_both_window_and_workspace() {
    let s = Scope {
        windows: Some(vec![WindowId(1)]),
        workspaces: Some(vec![WorkspaceId(2)]),
        ops: Some(vec![ActorCapability::MoveToWorkspace]),
        ..Scope::default()
    };
    assert!(s.permits(&Command::MoveToWorkspace {
        window: WindowId(1),
        workspace: WorkspaceId(2)
    }));
    assert!(!s.permits(&Command::MoveToWorkspace {
        window: WindowId(1),
        workspace: WorkspaceId(3)
    }));
    assert!(!s.permits(&Command::MoveToWorkspace {
        window: WindowId(9),
        workspace: WorkspaceId(2)
    }));
}

#[test]
fn orthogonal_device_and_settings_capabilities_do_not_bleed() {
    let audio_out = Command::System {
        action: SystemAction::SetVolume { level: 50 },
    };
    let mic_mute = Command::System {
        action: SystemAction::ToggleMicrophoneMute,
    };
    let host_power = Command::System {
        action: SystemAction::Suspend,
    };
    assert_eq!(audio_out.op_class(), ActorCapability::ControlAudioOutput);
    assert_eq!(mic_mute.op_class(), ActorCapability::ControlAudioInput);
    assert_eq!(host_power.op_class(), ActorCapability::ControlHostPower);

    let audio_scope = Scope {
        ops: Some(vec![ActorCapability::ControlAudioOutput]),
        ..Scope::default()
    };
    assert!(audio_scope.permits(&audio_out));
    assert!(!audio_scope.permits(&mic_mute));
    assert!(!audio_scope.permits(&host_power));
    assert!(!audio_scope.permits(&Command::Quit));

    // Unscoped default Scope::unscoped() must fail closed (no ambient ops).
    assert!(!Scope::unscoped().permits(&audio_out));
    assert!(!Scope::unscoped().permits(&Command::Quit));
}

#[test]
fn command_validation_bounds_private_text_and_exact_paths() {
    let valid_notification = Command::Notify {
        summary: "Ready".into(),
        body: "done".into(),
        app_id: Some("org.example.App".into()),
        external_id: None,
    };
    assert!(valid_notification.validate().is_ok());
    assert!(
        Command::Notify {
            summary: "x".repeat(1_025),
            body: String::new(),
            app_id: None,
            external_id: None,
        }
        .validate()
        .is_err()
    );
    assert!(
        Command::Notify {
            summary: "bad\0summary".into(),
            body: String::new(),
            app_id: None,
            external_id: None,
        }
        .validate()
        .is_err()
    );

    for desktop_id in ["", ".", "..", "../app.desktop", "bad\\app.desktop"] {
        assert!(
            Command::LaunchInInteractionDomain {
                background_workspace: false,
                interaction_domain: InteractionDomainId(2),
                desktop_id: desktop_id.into(),
            }
            .validate()
            .is_err(),
            "accepted malformed desktop id {desktop_id}"
        );
    }
    assert!(
        Command::LaunchInInteractionDomain {
            background_workspace: false,
            interaction_domain: InteractionDomainId(2),
            desktop_id: "org.example.App.desktop".into(),
        }
        .validate()
        .is_ok()
    );
}

#[test]
fn launch_app_command_round_trips_with_and_without_placement() {
    let commands = [
        Command::LaunchApp {
            desktop_id: "org.example.App.desktop".into(),
            placement: None,
        },
        Command::LaunchApp {
            desktop_id: "org.example.App.desktop".into(),
            placement: Some(LaunchPlacement::Workspace { id: WorkspaceId(3) }),
        },
        Command::LaunchApp {
            desktop_id: "org.example.App.desktop".into(),
            placement: Some(LaunchPlacement::FreshWorkspace {
                label: Some("research".into()),
            }),
        },
    ];
    for cmd in &commands {
        let json = serde_json::to_string(cmd).unwrap();
        assert_eq!(&serde_json::from_str::<Command>(&json).unwrap(), cmd);
        assert!(cmd.required_cap().control);
    }
    // `placement` is additive: it stays off the wire when absent.
    let json = serde_json::to_string(&commands[0]).unwrap();
    assert_eq!(
        json,
        r#"{"type":"LaunchApp","desktop_id":"org.example.App.desktop"}"#
    );
    assert_eq!(serde_json::from_str::<Command>(&json).unwrap(), commands[0]);
}

#[test]
fn focus_reveal_defaults_to_true_for_older_peers() {
    let legacy: Command = serde_json::from_str(r#"{"type":"Focus","id":5}"#).unwrap();
    assert_eq!(
        legacy,
        Command::Focus {
            id: WindowId(5),
            reveal: true
        }
    );
    let explicit: Command =
        serde_json::from_str(r#"{"type":"Focus","id":5,"reveal":false}"#).unwrap();
    assert_eq!(
        explicit,
        Command::Focus {
            id: WindowId(5),
            reveal: false
        }
    );
}

#[test]
fn launch_app_validation_bounds_desktop_id_and_workspace_label() {
    for desktop_id in ["", ".", "..", "../app.desktop", "bad\\app.desktop"] {
        assert!(
            Command::LaunchApp {
                desktop_id: desktop_id.into(),
                placement: None,
            }
            .validate()
            .is_err(),
            "accepted malformed desktop id {desktop_id}"
        );
    }
    assert!(
        Command::LaunchApp {
            desktop_id: "a".repeat(513),
            placement: None,
        }
        .validate()
        .is_err(),
        "accepted oversized desktop id"
    );
    assert!(
        Command::LaunchApp {
            desktop_id: "org.example.App.desktop".into(),
            placement: None,
        }
        .validate()
        .is_ok()
    );

    for label in ["  ".to_string(), "x".repeat(200)] {
        assert!(
            Command::LaunchApp {
                desktop_id: "org.example.App.desktop".into(),
                placement: Some(LaunchPlacement::FreshWorkspace {
                    label: Some(label.clone()),
                }),
            }
            .validate()
            .is_err(),
            "accepted invalid workspace label {label:?}"
        );
    }
    assert!(
        Command::LaunchApp {
            desktop_id: "org.example.App.desktop".into(),
            placement: Some(LaunchPlacement::FreshWorkspace {
                label: Some("research".into()),
            }),
        }
        .validate()
        .is_ok()
    );
}

#[test]
fn launch_app_scoped_to_named_workspace_only() {
    let launch = |workspace| Command::LaunchApp {
        desktop_id: "org.example.App.desktop".into(),
        placement: Some(LaunchPlacement::Workspace { id: workspace }),
    };
    assert_eq!(
        launch(WorkspaceId(2)).op_class(),
        ActorCapability::LaunchApp
    );
    let s = Scope {
        workspaces: Some(vec![WorkspaceId(2)]),
        ops: Some(vec![ActorCapability::LaunchApp]),
        ..Scope::default()
    };
    assert!(s.permits(&launch(WorkspaceId(2))));
    assert!(!s.permits(&launch(WorkspaceId(3))));
    // No placement or a fresh workspace names no existing workspace, so the
    // workspace allowlist does not apply.
    assert!(s.permits(&Command::LaunchApp {
        desktop_id: "org.example.App.desktop".into(),
        placement: None,
    }));
    assert!(s.permits(&Command::LaunchApp {
        desktop_id: "org.example.App.desktop".into(),
        placement: Some(LaunchPlacement::FreshWorkspace { label: None }),
    }));
}

#[test]
fn capture_output_request_round_trips_with_optional_region() {
    let req = Request::CaptureOutput {
        region: Some(Rect::new(10, 20, 100, 80)),
    };
    let json = serde_json::to_string(&req).unwrap();
    assert!(json.contains("\"region\""), "{json}");
    let back: Request = serde_json::from_str(&json).unwrap();
    assert_eq!(back, req);

    let default: Request = serde_json::from_str(r#"{"type":"CaptureOutput"}"#).unwrap();
    assert_eq!(default, Request::CaptureOutput { region: None });
}

#[test]
fn interaction_domain_capture_response_round_trips_correlated_layout_metadata() {
    let capture = InteractionDomainCapture {
        interaction_domain: InteractionDomainId(7),
        width: 500,
        height: 250,
        scale_milli: 1250,
        region: Rect::new(100, 50, 400, 200),
        placements: vec![InteractionDomainWindowPlacement {
            window: WindowId(42),
            output_rect: Rect::new(120, 70, 300, 150),
            surface_size: tessera_primitives::Size { w: 900, h: 450 },
        }],
        observation: InteractionDomainObservation {
            token: ObservationToken("a".repeat(64)),
            ttl_ms: 15_000,
            action_id: 1,
            compositor_lifetime: 99,
            view_cursor: "v1:99:7:_local:0".into(),
            snapshot: ObservationSnapshot {
                interaction_domain: InteractionDomainId(7),
                authority_revision: 19,
                windows: Vec::new(),
            },
        },
        png_bytes: 3,
        revision: 19,
    };
    let json = serde_json::to_string(&Response::CaptureInteractionDomain { capture })
        .expect("serialize capture");
    let decoded: Response = serde_json::from_str(&json).expect("deserialize capture");
    let Response::CaptureInteractionDomain { capture } = decoded else {
        panic!("expected InteractionDomain capture response");
    };
    assert_eq!(capture.interaction_domain, InteractionDomainId(7));
    assert_eq!(capture.region, Rect::new(100, 50, 400, 200));
    assert_eq!(capture.placements[0].window, WindowId(42));
    assert_eq!(
        capture.placements[0].surface_size,
        tessera_primitives::Size { w: 900, h: 450 }
    );
    assert_eq!(capture.revision, 19);
}

#[test]
fn capture_window_request_round_trips() {
    let req = Request::CaptureWindow {
        window: WindowId(9),
    };
    let json = serde_json::to_string(&req).unwrap();
    assert!(json.contains(r#""type":"CaptureWindow""#), "{json}");
    let back: Request = serde_json::from_str(&json).unwrap();
    assert_eq!(back, req);
}

#[test]
fn window_capture_response_round_trips_geometry_metadata() {
    let capture = WindowCapture {
        window: WindowId(9),
        width: 640,
        height: 400,
        scale_milli: 1000,
        rect: Rect::new(30, 40, 640, 400),
        png_bytes: 5,
    };
    let json =
        serde_json::to_string(&Response::CaptureWindow { capture }).expect("serialize capture");
    let decoded: Response = serde_json::from_str(&json).expect("deserialize capture");
    let Response::CaptureWindow { capture } = decoded else {
        panic!("expected window capture response");
    };
    assert_eq!(capture.window, WindowId(9));
    assert_eq!(capture.rect, Rect::new(30, 40, 640, 400));
    assert_eq!(capture.scale_milli, 1000);
    assert_eq!(capture.png_bytes, 5);
}

#[test]
fn hello_with_scope_name_round_trips() {
    let req = Request::Hello {
        version: PROTOCOL_VERSION,
        caps: ConnectionCapabilities::QUERY,
        scope: Some("browser-helper".into()),
        lease: None,
        agent: None,
        delegated_subject: None,
    };
    let json = serde_json::to_string(&req).unwrap();
    let back: Request = serde_json::from_str(&json).unwrap();
    assert_eq!(back, req);
}

#[test]
fn stream_output_start_round_trips_with_optional_max_fps() {
    let with_fps = Request::StreamOutputStart {
        max_fps: Some(60),
        target: StreamTarget::Output { output: None },
        dmabuf: None,
        cursor: None,
    };
    let json = serde_json::to_string(&with_fps).unwrap();
    assert!(json.contains(r#""type":"StreamOutputStart""#), "{json}");
    assert!(json.contains(r#""max_fps":60"#), "{json}");
    assert!(
        !json.contains("target"),
        "default target is skipped: {json}"
    );
    assert!(
        !json.contains("dmabuf"),
        "dmabuf opt-in is skipped when unset: {json}"
    );
    assert!(
        !json.contains("cursor"),
        "cursor mode is skipped when unset: {json}"
    );
    assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), with_fps);

    let default: Request = serde_json::from_str(r#"{"type":"StreamOutputStart"}"#).unwrap();
    assert_eq!(
        default,
        Request::StreamOutputStart {
            max_fps: None,
            target: StreamTarget::Output { output: None },
            dmabuf: None,
            cursor: None,
        }
    );
}

#[test]
fn stream_target_output_selector_is_backward_compatible() {
    // The version-28 wire shape round-trips exactly: no selector, no field.
    let target = StreamTarget::Output { output: None };
    let json = serde_json::to_string(&target).unwrap();
    assert_eq!(json, r#"{"type":"Output"}"#);
    assert_eq!(serde_json::from_str::<StreamTarget>(&json).unwrap(), target);
    assert!(target.is_output());
    assert_eq!(StreamTarget::default(), target);

    // A connector selector (version 29) adds one field.
    let selected = StreamTarget::Output {
        output: Some("HDMI-A-1".into()),
    };
    let json = serde_json::to_string(&selected).unwrap();
    assert_eq!(json, r#"{"type":"Output","output":"HDMI-A-1"}"#);
    assert_eq!(
        serde_json::from_str::<StreamTarget>(&json).unwrap(),
        selected
    );
    assert!(!selected.is_output());

    // A start request carrying the selector serializes the target; the
    // serde-skip rule only fires for the selector-less default.
    let req = Request::StreamOutputStart {
        max_fps: None,
        target: selected,
        dmabuf: None,
        cursor: None,
    };
    let json = serde_json::to_string(&req).unwrap();
    assert!(
        json.contains(r#""target":{"type":"Output","output":"HDMI-A-1"}"#),
        "{json}"
    );
    assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), req);
}

#[test]
fn stream_output_start_cursor_mode_round_trips() {
    let embedded = Request::StreamOutputStart {
        max_fps: None,
        target: StreamTarget::Output { output: None },
        dmabuf: None,
        cursor: Some(StreamCursorMode::Embedded),
    };
    let json = serde_json::to_string(&embedded).unwrap();
    assert!(json.contains(r#""cursor":"embedded"#), "{json}");
    assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), embedded);

    let hidden = Request::StreamOutputStart {
        max_fps: None,
        target: StreamTarget::Output { output: None },
        dmabuf: None,
        cursor: Some(StreamCursorMode::Hidden),
    };
    let json = serde_json::to_string(&hidden).unwrap();
    assert!(json.contains(r#""cursor":"hidden"#), "{json}");
    assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), hidden);

    // Absent means the default (Hidden) once the dispatcher resolves it.
    assert_eq!(StreamCursorMode::default(), StreamCursorMode::Hidden);
}

#[test]
fn stream_output_start_dmabuf_opt_in_round_trips() {
    let req = Request::StreamOutputStart {
        max_fps: None,
        target: StreamTarget::Output { output: None },
        dmabuf: Some(true),
        cursor: None,
    };
    let json = serde_json::to_string(&req).unwrap();
    assert!(json.contains(r#""dmabuf":true"#), "{json}");
    assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), req);
}

#[test]
fn stream_output_start_round_trips_a_window_target() {
    let req = Request::StreamOutputStart {
        max_fps: None,
        target: StreamTarget::Window {
            window: WindowId(7),
        },
        dmabuf: None,
        cursor: None,
    };
    let json = serde_json::to_string(&req).unwrap();
    assert!(
        json.contains(r#""target":{"type":"Window","window":7}"#),
        "{json}"
    );
    assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), req);
}

#[test]
fn pick_target_round_trips_all_kinds_and_results() {
    for kind in [
        PickKind::Region,
        PickKind::Pixel,
        PickKind::Window,
        PickKind::Output,
        PickKind::Workspace,
    ] {
        let req = Request::PickTarget { kind };
        let json = serde_json::to_string(&req).unwrap();
        assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), req);
    }
    for result in [
        PickResult::Region {
            rect: Rect::new(10, 20, 300, 200),
        },
        PickResult::Pixel {
            point: tessera_primitives::Point { x: 4, y: 8 },
            rgb: [255, 128, 0],
        },
        PickResult::Window { id: WindowId(3) },
        PickResult::Workspace { id: WorkspaceId(2) },
        PickResult::Output { connector: None },
        PickResult::Output {
            connector: Some("HDMI-A-1".into()),
        },
        PickResult::Cancelled,
    ] {
        let resp = Response::Picked {
            result: result.clone(),
        };
        let json = serde_json::to_string(&resp).unwrap();
        match serde_json::from_str::<Response>(&json).unwrap() {
            Response::Picked { result: back } => assert_eq!(back, result),
            other => panic!("expected Picked, got {other:?}"),
        }
    }
}

#[test]
fn pick_kind_output_serializes_as_a_bare_tag() {
    // Literal golden fixture (version 29, ADR-0128): the output pick kind
    // is one tagged unit, exactly like the other kinds.
    let req = Request::PickTarget {
        kind: PickKind::Output,
    };
    let json = serde_json::to_string(&req).unwrap();
    assert_eq!(json, r#"{"type":"PickTarget","kind":{"type":"Output"}}"#);
    assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), req);

    let ws_stream = Request::StreamOutputStart {
        max_fps: Some(60),
        target: StreamTarget::Workspace {
            workspace: WorkspaceId(4),
        },
        dmabuf: Some(true),
        cursor: Some(StreamCursorMode::Embedded),
    };
    let ws_json = serde_json::to_string(&ws_stream).unwrap();
    assert!(
        ws_json.contains(r#""target":{"type":"Workspace","workspace":4}"#),
        "{ws_json}"
    );
    assert_eq!(
        serde_json::from_str::<Request>(&ws_json).unwrap(),
        ws_stream
    );
}

#[test]
fn pick_result_output_omits_the_connector_for_the_legacy_shape() {
    // Golden fixture both directions: the window-mode whole-output answer
    // keeps the pre-29 bare shape, and that shape still deserializes with
    // no connector (ADR-0128).
    let resp = Response::Picked {
        result: PickResult::Output { connector: None },
    };
    let json = serde_json::to_string(&resp).unwrap();
    assert_eq!(json, r#"{"type":"Picked","result":{"type":"Output"}}"#);
    match serde_json::from_str::<Response>(&json).unwrap() {
        Response::Picked { result } => {
            assert_eq!(result, PickResult::Output { connector: None })
        }
        other => panic!("expected Picked, got {other:?}"),
    }
}

#[test]
fn pick_result_output_carries_the_picked_connector_when_present() {
    let resp = Response::Picked {
        result: PickResult::Output {
            connector: Some("DP-1".into()),
        },
    };
    let json = serde_json::to_string(&resp).unwrap();
    assert_eq!(
        json,
        r#"{"type":"Picked","result":{"type":"Output","connector":"DP-1"}}"#
    );
    match serde_json::from_str::<Response>(&json).unwrap() {
        Response::Picked { result } => assert_eq!(
            result,
            PickResult::Output {
                connector: Some("DP-1".into()),
            }
        ),
        other => panic!("expected Picked, got {other:?}"),
    }
}

#[test]
fn stream_output_stop_round_trips() {
    let req = Request::StreamOutputStop { stream_id: 9 };
    let json = serde_json::to_string(&req).unwrap();
    assert_eq!(json, r#"{"type":"StreamOutputStop","stream_id":9}"#);
    assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), req);
}

#[test]
fn set_idle_inhibit_round_trips() {
    let req = Request::SetIdleInhibit { inhibit: true };
    let json = serde_json::to_string(&req).unwrap();
    assert_eq!(json, r#"{"type":"SetIdleInhibit","inhibit":true}"#);
    assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), req);

    let resp = Response::IdleInhibitSet { inhibited: false };
    let json = serde_json::to_string(&resp).unwrap();
    assert_eq!(json, r#"{"type":"IdleInhibitSet","inhibited":false}"#);
    match serde_json::from_str::<Response>(&json).unwrap() {
        Response::IdleInhibitSet { inhibited } => assert!(!inhibited),
        other => panic!("expected IdleInhibitSet, got {other:?}"),
    }
}

#[test]
fn v36_vrr_output_projection_and_simulate_user_activity_round_trip() {
    const { assert!(PROTOCOL_VERSION >= 36) };

    let req = Request::SimulateUserActivity;
    let json = serde_json::to_string(&req).unwrap();
    assert_eq!(json, r#"{"type":"SimulateUserActivity"}"#);
    assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), req);

    let resp = Response::UserActivitySimulated;
    let json = serde_json::to_string(&resp).unwrap();
    assert_eq!(json, r#"{"type":"UserActivitySimulated"}"#);
    assert!(matches!(
        serde_json::from_str::<Response>(&json).unwrap(),
        Response::UserActivitySimulated
    ));

    let capable_output = tessera_desktop::output::OutputInfo {
        connector: "DP-1".into(),
        geometry: tessera_desktop::output::OutputGeometry::default(),
        kind: OutputKind::External,
        available_modes: Vec::new(),
        color_caps: tessera_primitives::edid::EdidColorCapabilities::default(),
        role: OutputRole::Extend,
        role_source: tessera_desktop::output::OutputRoleSource::Auto,
        vrr: tessera_desktop::output::OutputVrr { capable: true },
        scanout_device: Default::default(),
    };
    let engaged = std::collections::BTreeMap::from([("DP-1".to_owned(), true)]);
    let projected = OutputInfo::project_with_vrr(&[capable_output], &engaged);
    assert_eq!(
        projected[0].vrr,
        OutputVrrStatus {
            capable: true,
            engaged: true,
        }
    );
    let json = serde_json::to_string(&projected[0]).unwrap();
    assert!(
        json.contains(r#""vrr":{"capable":true,"engaged":true}"#),
        "{json}"
    );
    let decoded: OutputInfo = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded.vrr, projected[0].vrr);
}

#[test]
fn stream_output_started_response_round_trips() {
    let resp = Response::StreamOutputStarted {
        stream_id: 3,
        width: 1920,
        height: 1080,
        format: StreamPixelFormat::Bgra8,
        slots: None,
        slot_stride: None,
        slot_bytes: None,
    };
    let json = serde_json::to_string(&resp).unwrap();
    assert!(json.contains(r#""format":{"type":"Bgra8"}"#), "{json}");
    let back: Response = serde_json::from_str(&json).unwrap();
    match back {
        Response::StreamOutputStarted {
            stream_id,
            width,
            height,
            format,
            ..
        } => {
            assert_eq!((stream_id, width, height), (3, 1920, 1080));
            assert_eq!(format, StreamPixelFormat::Bgra8);
        }
        other => panic!("expected StreamOutputStarted, got {other:?}"),
    }
}

#[test]
fn dmabuf_stream_output_started_carries_the_slot_table_shape() {
    let resp = Response::StreamOutputStarted {
        stream_id: 3,
        width: 1920,
        height: 1080,
        format: StreamPixelFormat::Dmabuf {
            drm_format: 0x3432_5258,
            modifier: 0,
        },
        slots: Some(3),
        slot_stride: Some(7680),
        slot_bytes: Some(8_294_400),
    };
    let json = serde_json::to_string(&resp).unwrap();
    let value: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(
        value,
        serde_json::json!({
            "type": "StreamOutputStarted",
            "stream_id": 3,
            "width": 1920,
            "height": 1080,
            "format": {"type": "Dmabuf", "drm_format": 875713112, "modifier": 0},
            "slots": 3,
            "slot_stride": 7680,
            "slot_bytes": 8294400
        })
    );
    match serde_json::from_str::<Response>(&json).unwrap() {
        Response::StreamOutputStarted {
            stream_id,
            width,
            height,
            format,
            slots,
            slot_stride,
            slot_bytes,
        } => {
            assert_eq!((stream_id, width, height), (3, 1920, 1080));
            assert_eq!(
                format,
                StreamPixelFormat::Dmabuf {
                    drm_format: 0x3432_5258,
                    modifier: 0,
                }
            );
            assert_eq!(slots, Some(3));
            assert_eq!(slot_stride, Some(7680));
            assert_eq!(slot_bytes, Some(8_294_400));
        }
        other => panic!("expected StreamOutputStarted, got {other:?}"),
    }
    // SHM replies omit the slot fields entirely.
    let shm = Response::StreamOutputStarted {
        stream_id: 3,
        width: 1920,
        height: 1080,
        format: StreamPixelFormat::Bgra8,
        slots: None,
        slot_stride: None,
        slot_bytes: None,
    };
    let json = serde_json::to_string(&shm).unwrap();
    assert!(!json.contains("slots"), "{json}");
    assert!(!json.contains("slot_stride"), "{json}");
    assert!(!json.contains("slot_bytes"), "{json}");
    match serde_json::from_str::<Response>(&json).unwrap() {
        Response::StreamOutputStarted {
            slots,
            slot_stride,
            slot_bytes,
            ..
        } => assert_eq!((slots, slot_stride, slot_bytes), (None, None, None)),
        other => panic!("expected StreamOutputStarted, got {other:?}"),
    }
}

#[test]
fn stream_frame_event_round_trips_with_metadata() {
    let event = Event::StreamFrame {
        stream_id: 1,
        sequence: 42,
        width: 640,
        height: 480,
        stride: 2560,
        format: StreamPixelFormat::Bgra8,
        damage: vec![Rect::new(0, 0, 640, 480)],
        dropped: 7,
        byte_len: 640 * 480 * 4,
        slot: None,
    };
    let json = serde_json::to_string(&event).unwrap();
    assert!(json.contains(r#""sequence":42"#), "{json}");
    assert!(json.contains(r#""dropped":7"#), "{json}");
    assert_eq!(serde_json::from_str::<Event>(&json).unwrap(), event);
    assert!(!json.contains(r#""slot""#), "{json}");
}

#[test]
fn dmabuf_stream_frame_references_a_slot_without_a_blob() {
    let event = Event::StreamFrame {
        stream_id: 1,
        sequence: 42,
        width: 640,
        height: 480,
        stride: 2560,
        format: StreamPixelFormat::Dmabuf {
            drm_format: 0x3432_5258,
            modifier: 0,
        },
        damage: vec![Rect::new(0, 0, 640, 480)],
        dropped: 0,
        byte_len: 640 * 480 * 4,
        slot: Some(2),
    };
    let json = serde_json::to_string(&event).unwrap();
    let value: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(value["slot"], serde_json::json!(2));
    assert_eq!(
        value["format"],
        serde_json::json!({"type": "Dmabuf", "drm_format": 875713112, "modifier": 0})
    );
    assert_eq!(serde_json::from_str::<Event>(&json).unwrap(), event);
}

#[test]
fn stream_buffer_release_round_trips() {
    let request = Request::StreamBufferRelease {
        stream_id: 7,
        slot: 1,
    };
    let json = serde_json::to_string(&request).unwrap();
    assert_eq!(
        json,
        r#"{"type":"StreamBufferRelease","stream_id":7,"slot":1}"#
    );
    assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), request);
    let response = Response::StreamBufferReleased {
        stream_id: 7,
        slot: 1,
    };
    let json = serde_json::to_string(&response).unwrap();
    assert_eq!(
        json,
        r#"{"type":"StreamBufferReleased","stream_id":7,"slot":1}"#
    );
    match serde_json::from_str::<Response>(&json).unwrap() {
        Response::StreamBufferReleased { stream_id, slot } => {
            assert_eq!((stream_id, slot), (7, 1));
        }
        other => panic!("expected StreamBufferReleased, got {other:?}"),
    }
}

#[test]
fn stream_ended_event_round_trips() {
    let event = Event::StreamEnded {
        stream_id: 5,
        reason: "scope revoked".into(),
    };
    let json = serde_json::to_string(&event).unwrap();
    assert_eq!(serde_json::from_str::<Event>(&json).unwrap(), event);
}

#[test]
fn stream_geometry_changed_event_matches_the_wire_fixture() {
    let event = Event::StreamGeometryChanged {
        stream_id: 3,
        width: 2560,
        height: 1440,
    };
    let json = serde_json::to_string(&event).unwrap();
    assert_eq!(
        json,
        r#"{"type":"StreamGeometryChanged","stream_id":3,"width":2560,"height":1440}"#
    );
    assert_eq!(serde_json::from_str::<Event>(&json).unwrap(), event);
}

#[test]
fn enumerate_outputs_request_and_reply_match_the_wire_fixture() {
    let req = Request::EnumerateOutputs;
    let json = serde_json::to_string(&req).unwrap();
    assert_eq!(json, r#"{"type":"EnumerateOutputs"}"#);
    assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), req);

    // The EnumerateOutputs reply carries connector/primary/rect/role.
    let lean = Response::Outputs {
        outputs: vec![OutputInfo {
            connector: "HDMI-A-1".into(),
            primary: true,
            rect: Rect::new(0, 0, 1920, 1080),
            kind: OutputKind::External,
            geometry: None,
            available_modes: None,
            role: tessera_desktop::output::OutputRole::Extend,
            role_source: tessera_desktop::output::OutputRoleSource::Auto,
            vrr: OutputVrrStatus::default(),
            scanout_device: Default::default(),
        }],
    };
    let json = serde_json::to_string(&lean).unwrap();
    assert_eq!(
        json,
        r#"{"type":"Outputs","outputs":[{"connector":"HDMI-A-1","primary":true,"rect":{"origin":{"x":0,"y":0},"size":{"w":1920,"h":1080}},"role":{"mode":"extend"},"role_source":"auto"}]}"#
    );
    let Response::Outputs { outputs } = serde_json::from_str::<Response>(&json).unwrap() else {
        panic!("expected Outputs");
    };
    assert_eq!(
        outputs,
        vec![OutputInfo {
            connector: "HDMI-A-1".into(),
            primary: true,
            rect: Rect::new(0, 0, 1920, 1080),
            kind: OutputKind::External,
            geometry: None,
            available_modes: None,
            role: tessera_desktop::output::OutputRole::Extend,
            role_source: tessera_desktop::output::OutputRoleSource::Auto,
            vrr: OutputVrrStatus::default(),
            scanout_device: Default::default(),
        }]
    );

    // The GetOutputs form adds the rich fields; a pre-29 reply (no
    // `primary`/`rect`) still decodes, with the additive fields defaulted.
    let rich = Response::Outputs {
        outputs: vec![OutputInfo {
            connector: "HDMI-A-1".into(),
            primary: true,
            rect: Rect::new(0, 0, 1920, 1080),
            kind: OutputKind::External,
            geometry: Some(tessera_desktop::output::OutputGeometry::default()),
            available_modes: Some(vec![tessera_desktop::output::OutputMode {
                width: 1920,
                height: 1080,
                refresh_mhz: 60_000,
            }]),
            role: tessera_desktop::output::OutputRole::Extend,
            role_source: tessera_desktop::output::OutputRoleSource::Auto,
            vrr: OutputVrrStatus::default(),
            scanout_device: Default::default(),
        }],
    };
    let json = serde_json::to_string(&rich).unwrap();
    assert!(json.contains(r#""geometry""#), "{json}");
    assert!(json.contains(r#""available_modes""#), "{json}");
    let Response::Outputs { outputs } = serde_json::from_str::<Response>(&json).unwrap() else {
        panic!("expected Outputs");
    };
    assert_eq!(outputs.len(), 1);
    assert!(outputs[0].primary);
    assert!(outputs[0].geometry.is_some());
    assert_eq!(outputs[0].available_modes.as_ref().unwrap().len(), 1);
    let legacy: Response = serde_json::from_str(
        r#"{"type":"Outputs","outputs":[{"connector":"HDMI-A-1","geometry":{"mode":{"width":1920,"height":1080,"refresh_mhz":60000},"scale":1.0,"transform":"Normal","logical_origin":{"x":0,"y":0}},"available_modes":[]}]}"#,
    )
    .unwrap();
    let Response::Outputs { outputs } = legacy else {
        panic!("expected Outputs");
    };
    assert_eq!(outputs.len(), 1);
    assert!(!outputs[0].primary);
    assert_eq!(outputs[0].rect, Rect::default());
    assert!(outputs[0].geometry.is_some());
}

#[test]
fn output_info_project_marks_primary_and_scales_rectangles() {
    let infos = vec![
        tessera_desktop::output::OutputInfo {
            connector: "HDMI-A-1".into(),
            geometry: tessera_desktop::output::OutputGeometry {
                mode: tessera_desktop::output::OutputMode {
                    width: 1920,
                    height: 1080,
                    refresh_mhz: 60_000,
                },
                scale: tessera_desktop::output::Scale(2.0),
                transform: tessera_primitives::Transform::Normal,
                logical_origin: tessera_primitives::Point { x: 0, y: 0 },
                logical_size_override: None,
            },
            kind: tessera_desktop::output::OutputKind::External,
            available_modes: Vec::new(),
            color_caps: tessera_primitives::edid::EdidColorCapabilities::default(),
            role: tessera_desktop::output::OutputRole::Extend,
            role_source: tessera_desktop::output::OutputRoleSource::Auto,
            vrr: Default::default(),
            scanout_device: Default::default(),
        },
        tessera_desktop::output::OutputInfo {
            connector: "DP-1".into(),
            geometry: tessera_desktop::output::OutputGeometry {
                mode: tessera_desktop::output::OutputMode {
                    width: 2560,
                    height: 1440,
                    refresh_mhz: 60_000,
                },
                scale: tessera_desktop::output::Scale(2.0),
                transform: tessera_primitives::Transform::Normal,
                logical_origin: tessera_primitives::Point { x: 960, y: 0 },
                logical_size_override: None,
            },
            kind: tessera_desktop::output::OutputKind::External,
            available_modes: Vec::new(),
            color_caps: tessera_primitives::edid::EdidColorCapabilities::default(),
            role: tessera_desktop::output::OutputRole::Extend,
            role_source: tessera_desktop::output::OutputRoleSource::Auto,
            vrr: Default::default(),
            scanout_device: Default::default(),
        },
    ];
    let projected = OutputInfo::project(&infos);
    // Sorted by connector: DP-1 first; primary stays the first model entry.
    assert_eq!(projected[0].connector, "DP-1");
    assert!(!projected[0].primary);
    assert_eq!(projected[1].connector, "HDMI-A-1");
    assert!(projected[1].primary);
    // Render scale 2 (the primary's): logical 1280x720@960 -> 2560x1440@1920.
    assert_eq!(projected[0].rect, Rect::new(1920, 0, 2560, 1440));
    assert_eq!(projected[1].rect, Rect::new(0, 0, 1920, 1080));
    assert!(projected.iter().all(|output| output.geometry.is_some()));
}

#[test]
fn output_info_projects_a_mirror_at_its_source_rectangle() {
    let geometry = |origin: tessera_primitives::Point, size_override| {
        tessera_desktop::output::OutputGeometry {
            mode: tessera_desktop::output::OutputMode {
                width: 1920,
                height: 1080,
                refresh_mhz: 60_000,
            },
            scale: tessera_desktop::output::Scale(1.0),
            transform: tessera_primitives::Transform::Normal,
            logical_origin: origin,
            logical_size_override: size_override,
        }
    };
    let infos = vec![
        tessera_desktop::output::OutputInfo {
            connector: "eDP-1".into(),
            geometry: geometry(tessera_primitives::Point { x: 0, y: 0 }, None),
            kind: tessera_desktop::output::OutputKind::Internal,
            available_modes: Vec::new(),
            color_caps: tessera_primitives::edid::EdidColorCapabilities::default(),
            role: tessera_desktop::output::OutputRole::Extend,
            role_source: tessera_desktop::output::OutputRoleSource::Auto,
            vrr: Default::default(),
            scanout_device: Default::default(),
        },
        tessera_desktop::output::OutputInfo {
            connector: "HDMI-A-1".into(),
            geometry: geometry(
                tessera_primitives::Point { x: 0, y: 0 },
                Some(tessera_primitives::Size { w: 1920, h: 1080 }),
            ),
            kind: tessera_desktop::output::OutputKind::External,
            available_modes: Vec::new(),
            color_caps: tessera_primitives::edid::EdidColorCapabilities::default(),
            role: tessera_desktop::output::OutputRole::Mirror {
                source: "eDP-1".into(),
            },
            role_source: tessera_desktop::output::OutputRoleSource::Auto,
            vrr: Default::default(),
            scanout_device: Default::default(),
        },
    ];
    let projected = OutputInfo::project(&infos);
    let mirror = projected
        .iter()
        .find(|output| output.connector == "HDMI-A-1")
        .unwrap();
    assert_eq!(
        mirror.role,
        tessera_desktop::output::OutputRole::Mirror {
            source: "eDP-1".into()
        }
    );
    assert_eq!(mirror.rect, Rect::new(0, 0, 1920, 1080));
}

#[test]
fn transact_op_command_round_trip_and_op_class() {
    let ops = vec![
        TransactOp::Focus {
            id: WindowId(3),
            reveal: false,
        },
        TransactOp::Minimize { id: WindowId(3) },
        TransactOp::SetMaximized {
            id: WindowId(3),
            maximized: true,
        },
        TransactOp::SetAlwaysOnTop {
            id: WindowId(3),
            on_top: true,
        },
        TransactOp::Close { id: WindowId(3) },
        TransactOp::SetWindowGeometry {
            id: WindowId(3),
            rect: Rect::new(1, 2, 30, 40),
        },
        TransactOp::SwitchWorkspace {
            dir: tessera_desktop::workspace::Switch::Next,
        },
        TransactOp::SwitchWorkspaceTo { id: WorkspaceId(4) },
        TransactOp::MoveToWorkspace {
            window: WindowId(3),
            workspace: WorkspaceId(4),
        },
        TransactOp::Notify {
            summary: "s".into(),
            body: "b".into(),
            app_id: Some("a".into()),
            external_id: Some("e".into()),
        },
        TransactOp::DismissNotification { id: 9 },
    ];
    for op in ops {
        let command = op.command();
        assert_eq!(TransactOp::from_command(&command).as_ref(), Some(&op));
        // Capability class must stay identical between an op and the
        // command it mirrors, or the batch preflight could drift.
        assert_eq!(command.op_class(), op.command().op_class());
        command.validate().expect("fixture ops are valid");
    }
}

#[test]
fn transact_op_outside_vocabulary_has_no_mapping() {
    assert!(TransactOp::from_command(&Command::ToggleVista).is_none());
    assert!(TransactOp::from_command(&Command::Quit).is_none());
    assert!(
        TransactOp::from_command(&Command::LaunchApp {
            desktop_id: "x".into(),
            placement: None,
        })
        .is_none()
    );
    assert!(
        TransactOp::from_command(&Command::InjectInput {
            id: WindowId(1),
            actions: vec![],
        })
        .is_none()
    );
}

#[test]
fn transact_focus_defaults_reveal_for_older_peers() {
    let op: TransactOp = serde_json::from_str(r#"{"type":"Focus","id":7}"#).unwrap();
    assert_eq!(
        op,
        TransactOp::Focus {
            id: WindowId(7),
            reveal: true
        }
    );
}

#[test]
fn transact_request_and_result_round_trip() {
    let request = Request::Transact {
        expected_journal_seq: Some(11),
        expected_interaction_domain_revision: Some(4),
        ops: vec![TransactOp::DismissNotification { id: 9 }],
    };
    let json = serde_json::to_string(&request).unwrap();
    assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), request);

    for result in [
        TransactResult::PreconditionConflict {
            precondition: TransactPrecondition::JournalSeq,
            expected: 11,
            actual: 12,
        },
        TransactResult::Committed {
            receipt: TransactReceipt {
                before_seq: 10,
                after_seq: 11,
                results: vec![TransactOpResult {
                    seq: 11,
                    effect: crate::journal::Effect::Applied,
                }],
            },
        },
    ] {
        let json = serde_json::to_string(&Response::Transact {
            result: result.clone(),
        })
        .unwrap();
        match serde_json::from_str::<Response>(&json).unwrap() {
            Response::Transact { result: decoded } => assert_eq!(decoded, result),
            other => panic!("expected Transact, got {other:?}"),
        }
    }
}

#[test]
fn virtual_output_and_renegotiate_requests_round_trip_and_project_kind() {
    let spec = VirtualOutputSpec {
        connector: Some("VIRTUAL-1".into()),
        mode: tessera_desktop::output::OutputMode {
            width: 1920,
            height: 1080,
            refresh_mhz: 60_000,
        },
        scale: tessera_desktop::output::Scale::IDENTITY,
        logical_origin: Some(tessera_primitives::Point { x: 1536, y: 0 }),
        persistent: false,
    };
    for req in [
        Request::CreateVirtualOutput { spec },
        Request::ResizeVirtualOutput {
            connector: "VIRTUAL-1".into(),
            mode: tessera_desktop::output::OutputMode {
                width: 2560,
                height: 1440,
                refresh_mhz: 60_000,
            },
            scale: Some(tessera_desktop::output::Scale(2.0)),
            logical_origin: None,
        },
        Request::DestroyVirtualOutput {
            connector: "VIRTUAL-1".into(),
        },
        Request::StreamOutputRenegotiate {
            stream_id: 7,
            max_fps: Some(60),
            dmabuf: Some(true),
        },
    ] {
        let json = serde_json::to_string(&req).unwrap();
        let back: Request = serde_json::from_str(&json).unwrap();
        assert_eq!(back, req);
    }

    // Virtual output projection preserves native physical mode size even when
    // the primary physical output renders at scale 2.0.
    let infos = vec![
        tessera_desktop::output::OutputInfo {
            connector: "eDP-1".into(),
            geometry: tessera_desktop::output::OutputGeometry {
                mode: tessera_desktop::output::OutputMode {
                    width: 3072,
                    height: 1920,
                    refresh_mhz: 120_000,
                },
                scale: tessera_desktop::output::Scale(2.0),
                transform: tessera_primitives::Transform::Normal,
                logical_origin: tessera_primitives::Point { x: 0, y: 0 },
                logical_size_override: None,
            },
            kind: OutputKind::Internal,
            available_modes: Vec::new(),
            color_caps: tessera_primitives::edid::EdidColorCapabilities::default(),
            role: tessera_desktop::output::OutputRole::Extend,
            role_source: tessera_desktop::output::OutputRoleSource::Auto,
            vrr: Default::default(),
            scanout_device: Default::default(),
        },
        tessera_desktop::output::OutputInfo {
            connector: "VIRTUAL-1".into(),
            geometry: tessera_desktop::output::OutputGeometry {
                mode: tessera_desktop::output::OutputMode {
                    width: 1920,
                    height: 1080,
                    refresh_mhz: 60_000,
                },
                scale: tessera_desktop::output::Scale(1.0),
                transform: tessera_primitives::Transform::Normal,
                logical_origin: tessera_primitives::Point { x: 1536, y: 0 },
                logical_size_override: None,
            },
            kind: OutputKind::Virtual,
            available_modes: Vec::new(),
            color_caps: tessera_primitives::edid::EdidColorCapabilities::default(),
            role: tessera_desktop::output::OutputRole::Extend,
            role_source: tessera_desktop::output::OutputRoleSource::Auto,
            vrr: Default::default(),
            scanout_device: Default::default(),
        },
    ];
    let projected = OutputInfo::project(&infos);
    let virt = projected
        .iter()
        .find(|output| output.connector == "VIRTUAL-1")
        .unwrap();
    assert_eq!(virt.kind, OutputKind::Virtual);
    assert!(!virt.primary);
    assert_eq!(
        virt.rect.size,
        tessera_primitives::Size { w: 1920, h: 1080 }
    );

    let cmd = Command::InjectOutputInput {
        connector: "VIRTUAL-1".into(),
        actions: vec![SyntheticInputAction::Click {
            position: tessera_primitives::Point { x: 100, y: 200 },
            button: 0x110,
        }],
    };
    assert_eq!(cmd.validate(), Ok(()));
    assert_eq!(cmd.op_class(), ActorCapability::InjectInput);
    assert!(cmd.required_cap().input);

    let scope = Scope {
        ops: Some(vec![ActorCapability::ManageVirtualOutput]),
        ..Scope::default()
    };
    for allowed in ["VIRTUAL-1", "VIRTUAL-headless", "nested"] {
        assert!(
            scope.permits(&Command::InjectOutputInput {
                connector: allowed.into(),
                actions: vec![SyntheticInputAction::KeyPress { code: 30 }],
            }),
            "expected ManageVirtualOutput to allow {allowed}"
        );
    }
    for denied in ["eDP-1", "DP-1", "HDMI-A-1"] {
        assert!(
            !scope.permits(&Command::InjectOutputInput {
                connector: denied.into(),
                actions: vec![SyntheticInputAction::KeyPress { code: 30 }],
            }),
            "ManageVirtualOutput must never permit physical connector {denied}"
        );
    }
}

#[test]
fn the_audio_capture_verbs_carry_a_protocol_bump() {
    // The dark corner of "additive with `serde(default)`". That promise covers
    // *status fields*, and only in the direction of a newer server answering an
    // older client: an old peer deserializes the snapshot without the keys and
    // reads "not capturing", which is correct.
    //
    // A new **variant of a tagged `SystemAction` enum** is the other direction,
    // and no decoder default can save it — a server built before the variant
    // cannot deserialize the request at all, and the failure surfaces as a
    // transport deserialization error rather than a refusal. Bumping
    // `PROTOCOL_VERSION` is what converts that into an honest handshake
    // rejection for a client that believed it could use the new verbs.
    //
    // ADR-0215 (`SetAudioOutput`) landed inside version 32 without a bump, and
    // an installed client of that build has the same latent problem. This pins
    // that the capture half does not repeat it.
    // A compile-time check, not a runtime assertion: this is a statement about
    // the constant, so a lowered version fails the build rather than a test.
    const { assert!(PROTOCOL_VERSION >= 33) };
    // The three verbs are exactly the ones that need the bump: a snapshot-only
    // addition would not.
    for action in [
        SystemAction::SetAudioInput {
            name: "alsa_input.mic".into(),
        },
        SystemAction::SetMicrophoneVolume { level: 40 },
        SystemAction::ToggleMicrophoneMute,
    ] {
        let json = serde_json::to_string(&action).unwrap();
        assert_eq!(
            serde_json::from_str::<SystemAction>(&json).unwrap(),
            action,
            "the current schema round-trips {json}"
        );
    }
}

#[test]
fn unified_event_bus_v35_requests_and_responses_round_trip() {
    const { assert!(PROTOCOL_VERSION >= 35) };

    let requests = [
        Request::GetJournal {
            since: 12,
            topics: Some(vec![
                crate::journal::EventTopic::Mcp,
                crate::journal::EventTopic::Window,
            ]),
        },
        Request::SubscribeJournal {
            topics: Some(vec![crate::journal::EventTopic::Authority]),
        },
        Request::PublishEvent {
            topic: crate::journal::EventTopic::Mcp,
            source: "tessera-mcp".into(),
            kind: "tool.invoked".into(),
            correlation_id: Some(9001),
            detail: Some(serde_json::json!({"tool": "focus_window"})),
        },
    ];
    for request in requests {
        let json = serde_json::to_string(&request).unwrap();
        let decoded: Request = serde_json::from_str(&json).unwrap();
        assert_eq!(
            serde_json::to_value(&decoded).unwrap(),
            serde_json::to_value(&request).unwrap()
        );
    }

    // Legacy wire clients omitting `topics` still decode cleanly with `None`.
    let legacy_get: Request = serde_json::from_str(r#"{"type":"GetJournal","since":5}"#).unwrap();
    assert!(matches!(
        legacy_get,
        Request::GetJournal {
            since: 5,
            topics: None
        }
    ));
    let legacy_sub: Request = serde_json::from_str(r#"{"type":"SubscribeJournal"}"#).unwrap();
    assert!(matches!(
        legacy_sub,
        Request::SubscribeJournal { topics: None }
    ));

    let reply = Response::EventPublished { seq: 42 };
    let json = serde_json::to_string(&reply).unwrap();
    let decoded: Response = serde_json::from_str(&json).unwrap();
    assert!(matches!(decoded, Response::EventPublished { seq: 42 }));
}

#[test]
fn frame_stats_request_and_response_roundtrip() {
    let req_json = serde_json::to_string(&Request::GetFrameStats).unwrap();
    let req: Request = serde_json::from_str(&req_json).unwrap();
    assert!(matches!(req, Request::GetFrameStats));

    let snapshot = FrameStatsSnapshot {
        compositor_pid: 4242,
        total_frames: 500,
        window_frames: 256,
        refresh_budget_us: 8_333,
        watchdog_budget_us: 100_000,
        budget_miss_frames: 12,
        stall_frames: 2,
        retry_frames: 4,
        max_retry_streak: 1,
        last_path: "overlay".into(),
        plane_inventory: [(
            "eDP-1".into(),
            PlaneInventory {
                auxiliary: 2,
                nv12: 1,
                ..Default::default()
            },
        )]
        .into_iter()
        .collect(),
        plane_rejections: PlaneRejectionStats {
            direct_current_block: Some("color-mismatch".into()),
            direct: [("color-mismatch".into(), 12)].into_iter().collect(),
            overlay: [("no-overlay-plane".into(), 5)].into_iter().collect(),
            underlay: [("not-video-active".into(), 3)].into_iter().collect(),
        },
        path_counts_total: FramePathCounts {
            composited: 100,
            direct_scanout: 300,
            overlay: 50,
            underlay: 40,
            cursor_only: 10,
            other: 0,
        },
        path_counts_window: FramePathCounts {
            composited: 56,
            direct_scanout: 150,
            overlay: 30,
            underlay: 15,
            cursor_only: 5,
            other: 0,
        },
        damage_px_window: 125,
        repaint_px_window: 250,
        target_px_window: 1000,
        avg_us: 2_400,
        p50_us: 2_100,
        p95_us: 6_200,
        p99_us: 14_500,
        max_us: 180_000,
        stage_avg: FrameStageStats {
            cursor_us: 50,
            shell_us: 400,
            acquire_us: 150,
            render_us: 1_100,
            submit_us: 300,
            commit_us: 350,
            sync_wait_us: 0,
            dispatch_to_render_us: 800,
        },
        stage_max: FrameStageStats {
            cursor_us: 300,
            shell_us: 2_000,
            acquire_us: 1_500,
            render_us: 4_000,
            submit_us: 2_500,
            commit_us: 170_000,
            sync_wait_us: 5_000,
            dispatch_to_render_us: 1_200,
        },
        output_flips: vec![OutputFlipSample {
            connector: "DP-1".into(),
            crtc: 42,
            sequence: 5,
            commit_to_flip_us: Some(2_000),
            interval_us: Some(8_333),
            flip_mono_us: Some(150_000),
            last_vblank_gap: Some(OutputVblankGap {
                sequence: 3,
                vblanks: 2,
                interval_us: 16_667,
                flip_mono_us: Some(133_334),
            }),
            commit_to_flip: Default::default(),
            intervals: Default::default(),
        }],
        recent_slow_frames: vec![SlowFrameEntry {
            since_start_ms: 42_000,
            budget_us: 100_000,
            total_us: 180_000,
            interval_us: 8_333,
            path: "composited".into(),
            flags: "damage_full".into(),
            stages: FrameStageStats {
                commit_us: 170_000,
                ..Default::default()
            },
        }],
    };
    let resp = Response::FrameStats {
        snapshot: snapshot.clone(),
    };
    let resp_json = serde_json::to_string(&resp).unwrap();
    let decoded: Response = serde_json::from_str(&resp_json).unwrap();
    match decoded {
        Response::FrameStats { snapshot: out } => assert_eq!(out, snapshot),
        other => panic!("expected FrameStats response, got {other:?}"),
    }
}

#[test]
fn paired_handoff_requires_the_preview_even_over_native_ipc() {
    let transfer = |expected_revision, expected_members| InteractionDomainAction::Transact {
        expected_revision,
        mutations: vec![InteractionDomainMutation::TransferWindow {
            window: WindowId(7),
            target: InteractionDomainId(2),
            retain_source_as_observer: true,
            expected_members,
        }],
    };
    let members = Some([WindowId(7), WindowId(9)].into());
    let reviewed = transfer(Some(12), members.clone());
    assert!(reviewed.validate_agent_transfer(PROTOCOL_VERSION).is_ok());
    assert!(
        reviewed
            .validate_agent_transfer(COMPUTER_USE_MIN_PROTOCOL_VERSION - 1)
            .is_err()
    );
    for invalid in [
        transfer(None, members),
        transfer(Some(12), None),
        transfer(Some(12), Some([WindowId(9)].into())),
    ] {
        assert!(invalid.validate_agent_transfer(PROTOCOL_VERSION).is_err());
    }
}

#[test]
fn flight_recorder_messages_roundtrip() {
    const { assert!(PROTOCOL_VERSION >= 47) };

    let start = Request::FlightRecorderStart {
        facets: tessera_telemetry::Facet::PACING | tessera_telemetry::Facet::SCANOUT,
        duration_ms: 10_000,
        trigger: Some(tessera_telemetry::FlightTrigger::AnyStutter),
    };
    let decoded: Request = serde_json::from_str(&serde_json::to_string(&start).unwrap()).unwrap();
    assert_eq!(
        serde_json::to_value(&decoded).unwrap(),
        serde_json::to_value(&start).unwrap()
    );

    // `metadata_only` defaults to false when omitted by older peers.
    let snap_req: Request =
        serde_json::from_str(r#"{"type":"FlightRecorderSnapshot","lease_id":7,"stop":true}"#)
            .unwrap();
    match snap_req {
        Request::FlightRecorderSnapshot {
            lease_id: 7,
            stop: true,
            metadata_only: false,
        } => {}
        other => panic!("unexpected snapshot request: {other:?}"),
    }

    let lease_resp = Response::FlightRecorderLease {
        lease: tessera_telemetry::FlightLease {
            lease_id: 7,
            facets: tessera_telemetry::Facet::ALL,
            duration_ms: 10_000,
        },
    };
    let decoded_resp: Response =
        serde_json::from_str(&serde_json::to_string(&lease_resp).unwrap()).unwrap();
    assert_eq!(
        serde_json::to_value(&decoded_resp).unwrap(),
        serde_json::to_value(&lease_resp).unwrap()
    );
}
