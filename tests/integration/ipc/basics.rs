use super::*;

#[test]
fn handshake_reports_query_always_granted() {
    let path = scratch();
    let handler = Arc::new(TestHandler::query(sample_windows()));
    let _server = Server::start(&path, handler).expect("bind");

    // Request more than the policy grants; the server intersects and forces
    // query on, so the client learns the truth.
    let client = Client::connect_with(
        &path,
        ConnectionCapabilities {
            query: true,
            control: true,
            input: true,
            session: true,
            interaction_domain: true,
        },
    )
    .expect("connect");
    let caps = client.caps();
    assert!(caps.query, "query is always granted");
    assert!(!caps.control, "control is refused by the query-only policy");
    assert!(!caps.session, "session is refused by the query-only policy");
}

#[test]
fn server_socket_is_owner_only() {
    let path = scratch();
    let handler = Arc::new(TestHandler::query(vec![]));
    let _server = Server::start(&path, handler).expect("bind");

    let mode = std::fs::metadata(&path)
        .expect("socket metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);
}

#[test]
fn start_refuses_to_replace_a_non_socket_path() {
    let path = scratch();
    std::fs::write(&path, b"keep me").expect("seed regular file");
    let handler = Arc::new(TestHandler::query(vec![]));

    let err = Server::start(&path, handler)
        .err()
        .expect("regular path must be refused");
    assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(
        std::fs::read(&path).expect("regular file preserved"),
        b"keep me"
    );
    std::fs::remove_file(path).expect("cleanup regular file");
}

#[test]
fn second_server_cannot_steal_an_active_socket() {
    let path = scratch();
    let first = Arc::new(TestHandler::query(sample_windows()));
    let _server = Server::start(&path, first).expect("first bind");

    let second = Arc::new(TestHandler::query(vec![]));
    let err = Server::start(&path, second)
        .err()
        .expect("active socket must not be replaced");
    assert_eq!(err.kind(), std::io::ErrorKind::AddrInUse);

    let mut client = connect_owner(&path, ConnectionCapabilities::QUERY);
    assert_eq!(client.windows().expect("query first server").len(), 2);
}

#[test]
fn settings_query_and_confirmed_transaction_round_trip() {
    let path = scratch();
    let handler = Arc::new(TestHandler::permissive(sample_windows()));
    let _server = Server::start(&path, Arc::clone(&handler)).expect("bind");
    let mut client = connect_owner(
        &path,
        ConnectionCapabilities {
            query: true,
            session: true,
            ..ConnectionCapabilities::default()
        },
    );

    let before = client.settings().expect("settings snapshot");
    assert_eq!(before.revision, 7);
    let mut config = before.input.touchpad.config;
    config.natural_scroll = !config.natural_scroll;
    let config = tessera_primitives::input::InputConfig {
        touchpad: config,
        mouse: tessera_primitives::input::MouseConfig {
            scroll_speed: 2.0,
            ..before.input.mouse.config
        },
        keyboard: tessera_primitives::input::KeyboardConfig {
            repeat_rate: 40,
            ..before.input.keyboard
        },
        mappings: before.input.mappings.clone(),
    };
    let action = SettingsAction::SetInput {
        config: config.clone(),
    };
    let receipt = client
        .apply_settings(Some(before.revision), action.clone())
        .expect("confirmed apply");
    assert_eq!(receipt.revision, 8);
    assert_eq!(
        handler.settings_actions.lock().unwrap().as_slice(),
        std::slice::from_ref(&action)
    );
    assert_eq!(
        client.settings().unwrap().input.touchpad.config,
        config.touchpad
    );
    assert_eq!(client.settings().unwrap().input.mouse.config, config.mouse);
    assert_eq!(client.settings().unwrap().input.keyboard, config.keyboard);
    assert_eq!(client.settings().unwrap().input.mappings, config.mappings);

    let preferences = tessera_desktop::settings::DesktopPreferences {
        color_scheme: tessera_desktop::settings::ColorScheme::Dark,
        icon_theme: "Papirus".into(),
        ..Default::default()
    };
    let appearance_action = SettingsAction::SetDesktopPreferences {
        preferences: preferences.clone(),
    };
    let receipt = client
        .apply_settings(Some(8), appearance_action.clone())
        .expect("confirmed desktop-preferences apply");
    assert_eq!(receipt.revision, 9);
    assert_eq!(
        handler.settings_actions.lock().unwrap().as_slice(),
        &[action.clone(), appearance_action.clone()]
    );
    assert_eq!(client.settings().unwrap().preferences, preferences);

    let mut idle = tessera_desktop::power::PowerProfiles::default();
    idle.profiles[0].plugged_in = tessera_desktop::settings::IdleSettings {
        dim_after_seconds: 120,
        lock_after_seconds: 300,
        off_after_lock_seconds: 60,
        suspend_after_seconds: 900,
        ..Default::default()
    };
    let idle_action = SettingsAction::SetIdle {
        settings: idle.clone(),
    };
    let receipt = client
        .apply_settings(Some(9), idle_action.clone())
        .expect("confirmed idle-policy apply");
    assert_eq!(receipt.revision, 10);
    assert_eq!(
        handler.settings_actions.lock().unwrap().as_slice(),
        &[action, appearance_action, idle_action]
    );
    assert_eq!(client.settings().unwrap().idle, idle);
}

#[test]
fn system_status_query_and_control_round_trip() {
    let path = scratch();
    let handler = Arc::new(TestHandler::permissive(vec![]));
    let _server = Server::start(&path, Arc::clone(&handler)).expect("bind");
    let requested = ConnectionCapabilities {
        query: true,
        control: true,
        ..ConnectionCapabilities::default()
    };
    let mut client = Client::connect_scoped(&path, requested, "system").expect("connect");
    assert_eq!(
        client.scope().ops,
        Some(vec![
            ActorCapability::ObserveSystem,
            ActorCapability::ControlBacklight
        ])
    );

    let status = client.system_status().expect("system status");
    assert_eq!(status.volume, Some(42));
    assert_eq!(status.brightness, Some(73));

    let action = SystemAction::SetBrightness { level: 55 };
    client
        .apply_system_action(action.clone())
        .expect("apply system control");
    assert_eq!(*handler.system_actions.lock().unwrap(), [action]);
    assert!(handler.commands.lock().unwrap().is_empty());

    let mut denied =
        Client::connect_scoped(&path, requested, "focus-first").expect("restricted connect");
    let error = denied
        .apply_system_action(SystemAction::ToggleMute)
        .unwrap_err();
    assert!(error.to_string().contains("out of scope"), "{error}");
}

#[test]
fn system_control_returns_the_authoritative_apply_error() {
    let path = scratch();
    let handler = Arc::new(TestHandler::permissive(vec![]));
    *handler.system_result.lock().unwrap() = Err("backend refused output power".into());
    let _server = Server::start(&path, Arc::clone(&handler)).expect("bind");
    let mut client = connect_owner(
        &path,
        ConnectionCapabilities {
            query: true,
            control: true,
            ..ConnectionCapabilities::default()
        },
    );

    let error = client
        .apply_system_action(SystemAction::ToggleMute)
        .unwrap_err();
    assert!(
        error.to_string().contains("backend refused output power"),
        "{error}"
    );
    assert_eq!(
        *handler.system_actions.lock().unwrap(),
        [SystemAction::ToggleMute]
    );
}

#[test]
fn invalid_system_control_is_refused_before_dispatch() {
    let path = scratch();
    let handler = Arc::new(TestHandler::permissive(vec![]));
    let _server = Server::start(&path, Arc::clone(&handler)).expect("bind");
    let mut client = connect_owner(
        &path,
        ConnectionCapabilities {
            query: true,
            control: true,
            ..ConnectionCapabilities::default()
        },
    );

    let error = client
        .apply_system_action(SystemAction::SetVolume { level: 101 })
        .unwrap_err();
    assert!(error.to_string().contains("outside 0..=100"), "{error}");
    assert!(handler.system_actions.lock().unwrap().is_empty());
    assert!(handler.commands.lock().unwrap().is_empty());
}

#[test]
fn settings_transaction_rejects_stale_revision() {
    let path = scratch();
    let handler = Arc::new(TestHandler::permissive(vec![]));
    let _server = Server::start(&path, Arc::clone(&handler)).expect("bind");
    let mut client = connect_owner(
        &path,
        ConnectionCapabilities {
            query: true,
            session: true,
            ..ConnectionCapabilities::default()
        },
    );
    let error = client
        .apply_settings(
            Some(6),
            SettingsAction::SetInput {
                config: tessera_primitives::input::InputConfig::default(),
            },
        )
        .unwrap_err();
    assert!(error.to_string().contains("revision conflict"), "{error}");
    assert!(handler.settings_actions.lock().unwrap().is_empty());
}

#[test]
fn settings_mutation_requires_session_capability_and_is_audited() {
    let path = scratch();
    let handler = Arc::new(TestHandler::query(vec![]));
    let _server = Server::start(&path, Arc::clone(&handler)).expect("bind");
    let mut client = connect_owner(&path, ConnectionCapabilities::QUERY);
    let error = client
        .apply_settings(
            None,
            SettingsAction::SetInput {
                config: tessera_primitives::input::InputConfig::default(),
            },
        )
        .unwrap_err();
    assert!(error.to_string().contains("session capability"), "{error}");
    let refusals = handler.refusals.lock().unwrap();
    assert!(matches!(
        refusals.as_slice(),
        [(
            _,
            tessera_protocol::JournalMutation::Settings {
                before_revision: 7,
                after_revision: 7,
                ..
            },
            _
        )]
    ));
}

#[test]
fn hot_zone_edits_require_their_own_scope_and_reject_conflicting_bindings() {
    use tessera_desktop::dock::DockPosition;
    use tessera_desktop::hot_zone::{HotZoneBinding, HotZonePlace, HotZoneTarget};
    let path = scratch();
    let handler = Arc::new(TestHandler::permissive(sample_windows()));
    let _server = Server::start(&path, Arc::clone(&handler)).unwrap();
    let caps = ConnectionCapabilities {
        query: true,
        session: true,
        ..Default::default()
    };
    let binding = HotZoneBinding {
        secondary: Some(HotZoneTarget::Notifications),
        ..HotZoneBinding::new(
            HotZonePlace::edge_center(DockPosition::Right),
            HotZoneTarget::ControlCenter,
        )
    };
    let edit = SettingsAction::SetHotZones {
        bindings: Some(vec![binding]),
    };
    assert_eq!(
        tessera_protocol::settings_action_capability(&edit),
        ActorCapability::WriteSettingsHotZones
    );
    handler.scopes.lock().unwrap().insert(
        "dock-only".into(),
        Scope {
            ops: Some(vec![ActorCapability::WriteSettingsDock]),
            ..Default::default()
        },
    );
    let mut limited = Client::connect_scoped(&path, caps, "dock-only").unwrap();
    assert!(limited.apply_settings(Some(7), edit.clone()).is_err());
    let mut owner = connect_owner(&path, caps);
    assert!(
        owner
            .apply_settings(
                Some(7),
                SettingsAction::SetHotZones {
                    bindings: Some(vec![binding, binding])
                }
            )
            .is_err()
    );
    assert!(handler.settings_actions.lock().unwrap().is_empty());
    assert_eq!(owner.apply_settings(Some(7), edit).unwrap().revision, 8);
    assert_eq!(
        owner.settings().unwrap().hot_zones.bindings,
        Some(vec![binding])
    );
    assert_eq!(
        owner
            .apply_settings(Some(8), SettingsAction::SetHotZones { bindings: None })
            .unwrap()
            .revision,
        9
    );
    assert_eq!(owner.settings().unwrap().hot_zones.bindings, None);
}

#[test]
fn hot_zone_mutation_requires_protocol_39() {
    use tessera_ipc::codec::{read_msg, write_msg};
    use tessera_protocol::{Request, Response};
    let path = scratch();
    let handler = Arc::new(TestHandler::permissive(sample_windows()));
    let _server = Server::start(&path, Arc::clone(&handler)).unwrap();
    let mut stream = std::os::unix::net::UnixStream::connect(&path).unwrap();
    write_msg(
        &mut stream,
        &Request::Hello {
            version: 38,
            caps: ConnectionCapabilities {
                session: true,
                ..ConnectionCapabilities::QUERY
            },
            scope: Some(tessera_protocol::LOCAL_OWNER_ADMIN_SCOPE.into()),
            lease: None,
            agent: None,
            delegated_subject: None,
        },
    )
    .unwrap();
    assert!(matches!(
        read_msg(&mut stream).unwrap(),
        Response::Hello { .. }
    ));
    write_msg(
        &mut stream,
        &Request::Settings {
            expected_revision: Some(7),
            action: SettingsAction::SetHotZones { bindings: None },
        },
    )
    .unwrap();
    let response: Response = read_msg(&mut stream).unwrap();
    assert!(
        matches!(&response, Response::Error { message } if message.contains("protocol version 39")),
        "{response:?}"
    );
    assert!(handler.settings_actions.lock().unwrap().is_empty());
}

#[test]
fn sound_preferences_are_scoped_validated_and_revisioned() {
    use tessera_desktop::settings::{SoundConfig, SoundTheme};
    let path = scratch();
    let handler = Arc::new(TestHandler::permissive(sample_windows()));
    let _server = Server::start(&path, Arc::clone(&handler)).unwrap();
    let caps = ConnectionCapabilities {
        session: true,
        ..ConnectionCapabilities::QUERY
    };
    let settings = SoundConfig {
        volume: 23,
        theme: SoundTheme::Soft,
        workspaces: true,
        ..Default::default()
    };
    let action = SettingsAction::SetSounds { settings };
    assert_eq!(
        tessera_protocol::settings_action_capability(&action),
        ActorCapability::WriteSettingsSounds
    );
    handler.scopes.lock().unwrap().insert(
        "dock-only".into(),
        Scope {
            ops: Some(vec![ActorCapability::WriteSettingsDock]),
            ..Default::default()
        },
    );
    let mut limited = Client::connect_scoped(&path, caps, "dock-only").unwrap();
    assert!(limited.apply_settings(Some(7), action.clone()).is_err());
    let mut client = connect_owner(&path, caps);
    assert!(
        client
            .apply_settings(
                Some(7),
                SettingsAction::SetSounds {
                    settings: SoundConfig {
                        volume: 101,
                        ..settings
                    }
                }
            )
            .is_err()
    );
    assert_eq!(
        client
            .apply_settings(Some(7), action.clone())
            .unwrap()
            .revision,
        8
    );
    assert_eq!(client.settings().unwrap().sounds, settings);
    assert!(client.apply_settings(Some(7), action).is_err());
}

#[test]
fn sound_mutation_requires_protocol_44() {
    check_settings_gate(
        44,
        SettingsAction::SetSounds {
            settings: Default::default(),
        },
    );
}

#[test]
fn cast_video_mutation_requires_protocol_48() {
    check_settings_gate(
        48,
        SettingsAction::SetCastVideo {
            preferences: Default::default(),
        },
    );
}

#[test]
fn profile_mutation_and_journal_require_protocol_50() {
    check_settings_gate(
        50,
        SettingsAction::SetIdle {
            settings: Default::default(),
        },
    );
}

fn check_settings_gate(required: u32, action: SettingsAction) {
    use tessera_ipc::codec::{read_msg, write_msg};
    use tessera_protocol::{Request, Response};
    let path = scratch();
    let handler = Arc::new(TestHandler::permissive(sample_windows()));
    let server = Server::start(&path, Arc::clone(&handler)).unwrap();
    let mut stream = std::os::unix::net::UnixStream::connect(&path).unwrap();
    write_msg(
        &mut stream,
        &Request::Hello {
            version: required - 1,
            caps: ConnectionCapabilities {
                session: true,
                ..ConnectionCapabilities::QUERY
            },
            scope: Some(tessera_protocol::LOCAL_OWNER_ADMIN_SCOPE.into()),
            lease: None,
            agent: None,
            delegated_subject: None,
        },
    )
    .unwrap();
    assert!(matches!(
        read_msg(&mut stream).unwrap(),
        Response::Hello { scope,.. } if required != 44 || !scope.pregrants(ActorCapability::WriteSettingsSounds)
    ));
    write_msg(
        &mut stream,
        &Request::Settings {
            expected_revision: Some(7),
            action: action.clone(),
        },
    )
    .unwrap();
    let response: Response = read_msg(&mut stream).unwrap();
    assert!(
        matches!(&response, Response::Error { message } if message.contains(&format!("protocol version {required}"))),
        "{response:?}"
    );
    assert!(handler.settings_actions.lock().unwrap().is_empty());
    write_msg(&mut stream, &Request::GetSettings).unwrap();
    assert!(matches!(
        read_msg(&mut stream).unwrap(),
        Response::Settings { .. }
    ));
    write_msg(&mut stream, &Request::SubscribeJournal { topics: None }).unwrap();
    assert!(matches!(
        read_msg(&mut stream).unwrap(),
        Response::Subscribed
    ));
    for (seq, action) in [
        (1, action),
        (
            2,
            SettingsAction::SetDock {
                settings: Default::default(),
            },
        ),
    ] {
        server.broadcast_journal(Arc::new(tessera_protocol::JournalEntry {
            seq,
            ts_mono_ms: seq,
            ts_wall_ms: seq,
            topic: tessera_protocol::EventTopic::Settings,
            correlation_id: None,
            origin: tessera_protocol::Origin::Chrome,
            mutation: tessera_protocol::JournalMutation::Settings {
                action,
                before_revision: seq,
                after_revision: seq + 1,
            },
            effect: tessera_protocol::Effect::Applied,
        }));
    }
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(2)))
        .unwrap();
    assert!(
        matches!(read_msg(&mut stream).unwrap(),tessera_protocol::Event::Journal {entry} if entry.seq==2)
    );
}
