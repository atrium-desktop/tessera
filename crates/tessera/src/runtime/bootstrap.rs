use super::*;

pub(super) struct ShellBootstrap {
    pub(super) shell: tessera_shell::Shell,
    pub(super) keymap: tessera_desktop::keybind::Keymap,
    pub(super) gesture_map: tessera_desktop::gesture::GestureMap,
    pub(super) preview_sandbox: Option<PreviewSandbox>,
    pub(super) clear: u32,
    pub(super) input_acc: InputAccumulator,
    pub(super) frame_count: u64,
    pub(super) start: std::time::Instant,
    pub(super) is_preview: bool,
    pub(super) keyboard_capture: tessera_primitives::input::KeyboardCaptureState,
    pub(super) pending_interaction_domain_capture: Option<PendingInteractionDomainCapture>,
    pub(super) pending_window_capture: Option<PendingWindowCapture>,
    pub(super) interaction_domain_processes: InteractionDomainProcesses,
    pub(super) interaction_domain_render_targets: std::collections::BTreeMap<
        tessera_authority::interaction_domain::InteractionDomainId,
        InteractionDomainRenderTarget,
    >,
    pub(super) interaction_domain_damage_sequence: u64,
}

pub(super) fn init_shell_and_chrome(
    device: &optics_gfx::Device,
    host: &mut Host,
    server: &mut tessera_wayland::Server,
    config: Option<&tessera_config::Config>,
    desktop_preferences: &tessera_desktop::settings::DesktopPreferences,
    launcher_apps: &[tessera_desktop::app::Entry],
    icon_cache: &IconCache,
) -> Result<ShellBootstrap, Box<dyn std::error::Error>> {
    // Compositor chrome, bound to the same device. The core host ships with
    // no chrome of its own; compose it from the components the binary wants.
    let mut shell = unsafe { tessera_shell::Shell::new(device.as_raw() as *mut _) }?;
    // Per-window chrome is intentionally absent: decoration ownership lives
    // in the Wayland server, and borderless windows are managed through the
    // Dock, gestures, tiling, and key bindings.
    // Read-only physical mirrors get one compositor-owned guard responsible
    // for their disabled presentation and pointer ownership. The independent
    // Interaction Domain seat remains the actual input-authority boundary in the server.
    shell.add(Box::new(tessera_shell::ControlledWindowGuard::new()));
    // Agent input feedback is compositor-owned and non-interactive. Register
    // it above the mirror guard so activity remains legible, but below
    // notifications and modal trusted chrome. Directed Interaction Domain capture
    // renders client surfaces directly and therefore never includes this layer.
    shell.add(Box::new(tessera_shell::AgentFeedback::new(device)));
    // Notification toasts, transient system readings and the Skylight HUD are
    // presented by the supervised shell client (ADR-0297); the compositor
    // raises readings through `ShellCommand`.
    // Pivot (ADR-0151) runs in the shell client (ADR-0297); key bindings and
    // hot zones address it with `ShellCommand::Present`.
    // The vista (M9): a modal window/workspace picker over the same live
    // scene; registered with the modal chrome so it covers ordinary overlays.
    shell.add(Box::new(tessera_shell::Vista::new()));
    // The Control Center and its SNI tray host run in the shell client
    // (ADR-0297); the compositor addresses it with `ShellCommand::Present`.
    // Interactive screenshot region selector, triggered by the Print key.
    shell.add(Box::new(tessera_shell::ScreenshotSelector::new()));
    // User-consent application picker (the AppChooser portal's compositor
    // side), opened by PickApp IPC requests.
    shell.add(Box::new(tessera_shell::AppPicker::new()));
    // Masked secret prompt (the secret vault's password unlock), opened by
    // PromptSecret IPC requests.
    shell.add(Box::new(tessera_shell::SecretPrompt::new()));
    // Yes/no confirmation dialog (portal consent flows), opened by
    // PickConfirm IPC requests.
    shell.add(Box::new(tessera_shell::ConfirmPrompt::new()));
    // Capability-borrowing checklist (ADR-0088 agent pairing), opened by
    // PairAgent IPC requests.
    shell.add(Box::new(tessera_shell::CapabilityPrompt::new()));
    // The low-battery barrier is presented by the shell client; the
    // compositor raises it with `ShellCommand::BatteryAlert` (ADR-0297).
    // The dock is registered after the config is loaded below, so the pushed
    // catalog already carries the resolved `[dock]` pinned list.
    let mut input_acc = InputAccumulator::default();
    // Seed the chrome's logical extent so widgets can lay out before the first
    // resize arrives. The server's output geometry (backend + overrides) is
    // authoritative; the host size is the nested fallback.
    {
        let logical = server
            .output_infos()
            .first()
            .map(|o| o.geometry.logical_size());
        let (w, h) = logical
            .map(|s| (s.w as f32, s.h as f32))
            .unwrap_or_else(|| {
                let sz = host.size();
                (sz.w as f32, sz.h as f32)
            });
        input_acc.display_size = (w, h);
    }

    // Compositing of client surfaces.
    let interaction_domain_processes = InteractionDomainProcesses::default();
    let interaction_domain_render_targets: std::collections::BTreeMap<
        tessera_authority::interaction_domain::InteractionDomainId,
        InteractionDomainRenderTarget,
    > = std::collections::BTreeMap::new();
    let pending_interaction_domain_capture: Option<PendingInteractionDomainCapture> = None;
    let pending_window_capture: Option<PendingWindowCapture> = None;
    let interaction_domain_damage_sequence = 0u64;
    let start = std::time::Instant::now();

    let clear = clear_color(desktop_preferences.color_scheme);
    let frame_count: u64 = 0;

    // A compositor overlay changes the owner of new key presses, not the
    // Wayland keyboard focus. Preserve that owner until the matching release
    // so opening or closing chrome cannot split one physical key sequence.
    let keyboard_capture = tessera_primitives::input::KeyboardCaptureState::default();

    // Global key bindings: built-in defaults overridden by the config file's
    // `[[keybind]]` entries. `forward_input` consumes a matched key before
    // delivering it to the focused client.
    let keymap = build_keymap(config);
    log::info!("keybinds: {} active", keymap.len());
    // Touchpad swipe bindings, same layering: `[[gesture]]` entries over the
    // built-in defaults (ADR-0082). Rebuilt alongside the keymap on reload.
    let gesture_map = build_gesture_map(config);
    // Seed the window rules from the loaded config (ADR-0026). Re-applied on
    // each reload above.
    server.set_window_rules(
        config
            .as_ref()
            .map(|c| c.window_rules.clone())
            .unwrap_or_default(),
    );
    // Seed the tiling layout params (ADR-0024) and the focused output's
    // geometry (ADR-0028) from the config and the initial host size.
    if let Some(c) = config {
        server.set_remember_window_positions(c.layout.remember_window_positions);
        server.set_decoration_policy(c.ui.window_decorations);
        server.set_output_policies(c.output_policies());
        server.set_display_topology(c.display_topology());
        server.set_minimize_animation(c.dock.minimize_animation);
        server.set_keyboard_repeat(c.input.keyboard);
        server.set_keyboard_accessibility(c.accessibility.keyboard);
    }
    shell.set_reduced_motion(desktop_preferences.reduced_motion);
    server.set_reduced_motion(desktop_preferences.reduced_motion);
    server.set_keyboard_accessibility(desktop_preferences.accessibility.keyboard);
    apply_appearance(&mut shell, desktop_preferences, config);
    // The dock: a persistent strip of pinned `.desktop` app icons (ADR-0022).
    // Resolve the pinned entries from the config's `[dock] pinned` list.
    // Automatic selection remains an explicit opt-in; an unconfigured session
    // starts with only the Applications tile. Push the catalog (entries + pins
    // + the borrowed icon cache, which outlives the shell) before registering
    // the dock: `Shell::add` seeds new components with the current catalog.
    // The dock stays last so it stacks above the other chrome.
    let is_preview = std::env::var_os("TESSERA_PREVIEW").is_some();
    let preview_sandbox = if is_preview {
        let path = std::env::temp_dir().join(format!("tessera-preview-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&path);
        Some(state::PreviewSandbox(path))
    } else {
        None
    };
    // Compositor chrome reads the catalog for application icons (the app
    // picker, the window switcher); the Dock and its pins live in the shell
    // process (ADR-0297).
    shell.set_app_catalog(tessera_shell::component::AppCatalog {
        apps: launcher_apps.to_vec(),
        pinned: Vec::new(),
        icons: icon_cache.as_icon_set(),
        position: tessera_desktop::dock::DockPosition::default(),
    });
    // Adaptive perimeter Hot Zones (ADR-0254): owns edge/corner
    // proximity reveal and Hover/Click summoning for mounted chrome surfaces.
    // Until the shell reports its dock edge, the configured edge places the
    // dock's hot zone.
    let hot_zone_policy = shell_client::hot_zone_policy(config, None);
    shell.set_hot_zones(hot_zone_policy.clone());
    shell.add(Box::new(tessera_shell::HotZones::new(hot_zone_policy)));
    // Interactive screen annotation glass (`ChromeLayer::Annotation`, ADR-0316):
    // lives above desktop chrome and supports live drawing + click-through pinning.
    shell.add(Box::new(tessera_shell::ScreenAnnotation::new()));
    // The held-Super switcher occupies `ChromeLayer::Exclusive` so its
    // selection chrome stacks above the Dock while the renderer supplies live
    // window previews below (ADR-0314).
    shell.add(Box::new(tessera_shell::WindowSwitcher::new()));
    // The privacy indicator occupies `ChromeLayer::Privacy` so it stacks above
    // every other compositor chrome, the switcher and modal prompts included
    // (ADR-0313, ADR-0314).
    shell.add(Box::new(tessera_shell::PrivacyIndicator::new()));
    // Every transient component is idle at startup. One that already claims
    // visible pixels would veto direct scanout until it changes state, which
    // may mean the whole session. Warn once now rather than leave the cost
    // to be found from GPU load.
    let idle_violations = shell.idle_composition_violations();
    if !idle_violations.is_empty() {
        log::warn!(
            "chrome claims visible pixels while idle and will block direct scanout: {}",
            idle_violations.join(", ")
        );
    }

    if let Ok(preview) = std::env::var("TESSERA_PREVIEW") {
        match preview.trim().to_ascii_lowercase().as_str() {
            "vista" => shell.toggle_vista(),
            "switcher" => shell.start_window_switcher(),
            _ => {}
        }
    }

    Ok(ShellBootstrap {
        shell,
        keymap,
        gesture_map,
        preview_sandbox,
        clear,
        input_acc,
        frame_count,
        start,
        is_preview,
        keyboard_capture,
        pending_interaction_domain_capture,
        pending_window_capture,
        interaction_domain_processes,
        interaction_domain_render_targets,
        interaction_domain_damage_sequence,
    })
}

pub(super) struct ProbesBootstrap {
    pub(super) probes: HostProbes,
    pub(super) config_worker: ConfigWorker,
    pub(super) quit_requested: bool,
}

pub(super) struct HostServiceArgs<'a> {
    pub(super) server: &'a tessera_wayland::Server,
    pub(super) host: &'a Host,
    pub(super) config: Option<&'a tessera_config::Config>,
    pub(super) config_source: Option<ConfigSource>,
    pub(super) desktop_preferences: &'a tessera_desktop::settings::DesktopPreferences,
    pub(super) notif_queue:
        &'a std::sync::Arc<std::sync::Mutex<tessera_desktop::notify::NotificationQueue>>,
    pub(super) capture_worker: &'a CaptureWorker,
    pub(super) is_preview: bool,
    pub(super) input_status: tessera_primitives::input::InputStatus,
}

pub(super) fn init_host_services(
    args: HostServiceArgs<'_>,
    shell: &mut tessera_shell::Shell,
) -> Result<ProbesBootstrap, Box<dyn std::error::Error>> {
    let HostServiceArgs {
        server,
        host,
        config,
        config_source,
        desktop_preferences,
        notif_queue,
        capture_worker,
        is_preview,
        input_status,
    } = args;
    // One normalized status snapshot feeds compositor chrome and IPC. Host
    // probes run on a helper thread so the compositor never blocks a frame;
    // the main loop applies the latest snapshot it finds on the channel,
    // combined with real-time events from the network service (ADR-0242).
    //
    // The poll is split into two cadences. The cheap poll reads only `/sys`
    // (battery, brightness, charging, network link) every few seconds to keep
    // the HUD fresh. Audio probes (`wpctl get-volume`) run on a longer interval
    // or on user action, while Wi-Fi radio and AP states stream from
    // `crate::network`.
    const SYSTEM_STATUS_INTERVAL: std::time::Duration = std::time::Duration::from_secs(3);
    const FORKED_STATUS_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);
    let host_system: std::sync::Arc<dyn crate::host_system::HostSystem> = if is_preview {
        log::info!("host system: running preview session; using mock backend");
        std::sync::Arc::new(crate::host_system::MockHostSystem::new())
    } else {
        std::sync::Arc::new(crate::host_system::LiveHostSystem::new())
    };
    let host_actions = HostActions::spawn(host_system.clone(), capture_worker.wake_handle())?;
    let network_config = config
        .as_ref()
        .map(|config| config.network.clone())
        .unwrap_or_default();
    let network = if is_preview {
        log::info!("network service: running preview session; using mock backend");
        crate::network::NetworkHandle::spawn_auto(crate::network::NetworkServiceOptions {
            backend: crate::network::NetworkServiceBackend::Mock,
        })
    } else {
        crate::network::NetworkHandle::spawn_auto(crate::network::NetworkServiceOptions {
            backend: crate::network::NetworkServiceBackend::Config(network_config.backend),
        })
    };
    let mut system_status = host_system.detect_status();
    apply_network_snapshot(&mut system_status, &network.snapshot());
    let bluetooth = if is_preview {
        log::info!("bluetooth subsystem: running preview session; using mock backend");
        let mock = crate::bluetooth::MockBluetoothBackend::new();
        // Seed a live link so preview shows the HUD's connected-device name
        // and the detail view's "connected" row without host hardware.
        let _ = mock.connect("AC:12:34:56:78:9A");
        crate::bluetooth::BluetoothHandle::spawn_with_backend(mock)
    } else {
        crate::bluetooth::BluetoothHandle::spawn_auto()
    };
    // The cast service owns discovery and sessions. Its policy comes from the
    // `[cast]` configuration; the default is the hardware-validated 720p30
    // subset, not an invented bitfield.
    let cast_config = config
        .as_ref()
        .map(|config| config.cast.clone())
        .unwrap_or_default();
    let casting = crate::casting::CastHandle::spawn_auto(crate::casting::CastServiceOptions {
        video_formats: cast_config.video_formats,
        source: match cast_config.source {
            tessera_config::CastSource::Desktop => tessera_cast::session::MediaSource::Desktop,
            tessera_config::CastSource::Pattern => tessera_cast::session::MediaSource::Pattern,
        },
        opening: match cast_config.opening {
            tessera_config::CastOpening::Sink => tessera_cast::cast::Opening::Sink,
            tessera_config::CastOpening::Source => tessera_cast::cast::Opening::Initiator,
        },
        audio: cast_config.audio,
        audio_source: match cast_config.audio_source {
            tessera_config::CastAudioSource::System => tessera_cast::media::AudioSourceKind::System,
            tessera_config::CastAudioSource::Microphone => {
                tessera_cast::media::AudioSourceKind::Microphone
            }
        },
        audio_bitrate_kbps: cast_config.audio_bitrate_kbps,
        fps: cast_config.fps,
        control_port: cast_config.control_port,
        rtp_port: cast_config.rtp_port,
        settle: std::time::Duration::from_secs(cast_config.settle_seconds),
        session_timeout: std::time::Duration::from_secs(cast_config.session_timeout_seconds),
    });
    // The subsystem reports adapter power when a Bluetooth service answered;
    // otherwise the host's rfkill probe is the fallback, exactly as it seeds
    // `bluetooth_enabled` in `detect_status`.
    let bluetooth_snapshot = bluetooth.snapshot();
    system_status.bluetooth_enabled = bluetooth_snapshot
        .enabled
        .or_else(crate::host_system::detect_bluetooth_radio);
    system_status.bluetooth_state = bluetooth_snapshot.state;
    system_status.bluetooth_devices = bluetooth_snapshot.devices;
    system_status.input = input_status;
    system_status.display = tessera_desktop::settings::DisplayStatus {
        configurable: host.name() == "drm",
        topology: configured_display_topology(config),
        outputs: server.output_infos_owned(),
        vrr_modes: configured_vrr_modes(config),
        error: None,
        pending_revert_seconds: None,
    };
    system_status.do_not_disturb = notif_queue
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .do_not_disturb();
    shell.set_system_status(system_status.clone());
    // The material's power rules read the status just published (ADR-0252).
    apply_appearance(shell, desktop_preferences, config);
    // A held or inactive frame owner only needs the latest host sample.
    let pending_status = std::sync::Arc::new(std::sync::Mutex::new(None));
    let publish_status = std::sync::Arc::clone(&pending_status);
    let status_wake = capture_worker.wake_handle();
    // A single outstanding request coalesces a burst of system actions.
    let (status_refresh_tx, status_refresh_rx) = std::sync::mpsc::sync_channel::<()>(1);
    let poller_host = host_system.clone();
    if let Err(error) = std::thread::Builder::new()
        .name("tessera-status".into())
        .spawn(move || {
            // Background status polling: de-prioritized and pinned off the
            // frame CPU so probes never compete with presentation.
            sched::mark_background();
            // Last-known values for the forked fields; carried across cheap
            // polls so the snapshot stays coherent between full probes.
            struct StatusProbe {
                last: crate::host_system::ForkedStatus,
            }
            impl StatusProbe {
                fn full(
                    &mut self,
                    hs: &dyn crate::host_system::HostSystem,
                ) -> tessera_shell::component::SystemStatus {
                    self.last = hs.detect_forked_status();
                    hs.detect_status_lightweight(&self.last)
                }
                fn cheap(
                    &self,
                    hs: &dyn crate::host_system::HostSystem,
                ) -> tessera_shell::component::SystemStatus {
                    hs.detect_status_lightweight(&self.last)
                }
            }
            let mut probe = StatusProbe {
                last: crate::host_system::ForkedStatus::default(),
            };
            let publish = |sample| {
                *publish_status.lock().unwrap_or_else(|e| e.into_inner()) = Some(sample);
                capture::signal_completion(&status_wake);
            };
            publish(probe.full(&*poller_host));
            let mut next_forked_deadline = std::time::Instant::now() + FORKED_STATUS_INTERVAL;
            loop {
                let refresh = match status_refresh_rx.recv_timeout(SYSTEM_STATUS_INTERVAL) {
                    Ok(()) => true,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => false,
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                };
                let now = std::time::Instant::now();
                if refresh || now >= next_forked_deadline {
                    publish(probe.full(&*poller_host));
                    next_forked_deadline = now + FORKED_STATUS_INTERVAL;
                } else {
                    publish(probe.cheap(&*poller_host));
                }
            }
        })
    {
        log::warn!(
            "failed to spawn status poller thread: {error}; continuing without periodic status updates"
        );
    }
    let quit_requested = false;
    let config_worker = ConfigWorker::spawn(config_source, capture_worker.wake_handle());

    Ok(ProbesBootstrap {
        probes: HostProbes {
            system_status,
            network,
            bluetooth,
            casting,
            pending_status,
            status_refresh_tx,
            battery_latches: tessera_desktop::system::BatteryWarningLatches::default(),
            night_light: tessera_desktop::night_light::NightLight::default(),
            night_light_last_eval: std::time::Instant::now() - std::time::Duration::from_secs(2),
            input_status_last_probe: std::time::Instant::now() - std::time::Duration::from_secs(3),
            last_network_revision: 0,
            last_bluetooth_revision: 0,
            host_actions,
        },
        config_worker,
        quit_requested,
    })
}

pub(super) struct IpcBootstrap {
    pub(super) ingress: IpcIngress,
    pub(super) journal:
        std::sync::Arc<std::sync::Mutex<tessera_audit::AuditLog<tessera_audit::journal::Entry>>>,
    pub(super) live: std::sync::Arc<LiveState>,
    pub(super) ipc: Option<tessera_ipc::Server>,
    pub(super) observations: ObservationRegistry,
    pub(super) settings_revision: u64,
}

pub(super) fn init_ipc_and_ingress(
    config: Option<&tessera_config::Config>,
    desktop_preferences: &tessera_desktop::settings::DesktopPreferences,
    notif_queue: &std::sync::Arc<std::sync::Mutex<tessera_desktop::notify::NotificationQueue>>,
    preview_sandbox: Option<&PreviewSandbox>,
    shell: &mut tessera_shell::Shell,
    system_status: &tessera_desktop::system::SystemStatus,
    capture_worker: &CaptureWorker,
    start: std::time::Instant,
) -> Result<IpcBootstrap, Box<dyn std::error::Error>> {
    // IPC and introspection surface (ADR-0027). A unix socket at
    // `$XDG_RUNTIME_DIR/tessera.sock` serves the `query` capability over a
    // snapshot shared with the main loop via an `Arc`. Connection threads
    // read the snapshot; the main loop writes it each frame. `control`/
    // `session` commands come back through `ipc_cmd_rx` and are applied on
    // this thread. Bind failure is non-fatal so the compositor runs without
    // IPC rather than crashing. `ipc` is held to the end of `run()` so its
    // `Drop` removes the socket.
    let (ipc_cmd_tx, ipc_cmd_rx) = frame_mailbox::<IpcCommandRequest>(capture_worker.wake_handle());
    let (transact_tx, transact_rx) = frame_mailbox::<TransactRequest>(capture_worker.wake_handle());
    let (system_control_tx, system_control_rx) =
        frame_mailbox::<SystemControlRequest>(capture_worker.wake_handle());
    let (capture_tx, capture_rx) = frame_mailbox::<CaptureRequest>(capture_worker.wake_handle());
    let (interaction_domain_control_tx, interaction_domain_control_rx) =
        frame_mailbox::<InteractionDomainControlRequest>(capture_worker.wake_handle());
    let (settings_control_tx, settings_control_rx) =
        frame_mailbox::<SettingsControlRequest>(capture_worker.wake_handle());
    let (wallpaper_control_tx, wallpaper_control_rx) =
        frame_mailbox::<WallpaperControlRequest>(capture_worker.wake_handle());
    let (interaction_domain_capture_tx, interaction_domain_capture_rx) =
        frame_mailbox::<InteractionDomainCaptureRequest>(capture_worker.wake_handle());
    let (window_capture_tx, window_capture_rx) =
        frame_mailbox::<WindowCaptureRequest>(capture_worker.wake_handle());
    let (interaction_domain_observe_tx, interaction_domain_observe_rx) =
        frame_mailbox::<InteractionDomainObserveRequest>(capture_worker.wake_handle());
    let (desktop_tx, desktop_rx) = frame_mailbox::<DesktopRequest>(capture_worker.wake_handle());
    let (actor_action_tx, actor_action_rx) =
        frame_mailbox::<InteractionDomainActorActionRequest>(capture_worker.wake_handle());
    let (observation_discard_tx, observation_discard_rx) =
        frame_mailbox::<ObservationDiscardRequest>(capture_worker.wake_handle());
    let (actor_disconnect_tx, actor_disconnect_rx) = std::sync::mpsc::channel::<u64>();
    let (stream_control_tx, stream_control_rx) =
        frame_mailbox::<StreamControlRequest>(capture_worker.wake_handle());
    let (idle_control_tx, idle_control_rx) =
        frame_mailbox::<IdleControlRequest>(capture_worker.wake_handle());
    let (pick_control_tx, pick_control_rx) =
        frame_mailbox::<PickControlRequest>(capture_worker.wake_handle());
    let (app_pick_control_tx, app_pick_control_rx) =
        frame_mailbox::<AppPickControlRequest>(capture_worker.wake_handle());
    let (secret_prompt_control_tx, secret_prompt_control_rx) =
        frame_mailbox::<SecretPromptControlRequest>(capture_worker.wake_handle());
    let (confirm_pick_control_tx, confirm_pick_control_rx) =
        frame_mailbox::<ConfirmPickControlRequest>(capture_worker.wake_handle());
    let (capability_pick_control_tx, capability_pick_control_rx) =
        frame_mailbox::<CapabilityPickControlRequest>(capture_worker.wake_handle());
    let data_home = if let Some(sandbox) = &preview_sandbox {
        sandbox.0.join("share")
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(std::path::PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(|home| std::path::PathBuf::from(home).join(".local/share"))
            })
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "XDG_DATA_HOME/HOME is required for durable Actor identity state",
                )
            })?
    };
    let journal_capacity = config
        .as_ref()
        .map(|config| config.audit.capacity)
        .unwrap_or(tessera_audit::DEFAULT_CAPACITY);
    let journal = tessera_audit::AuditLog::<tessera_audit::journal::Entry>::new(journal_capacity);
    log::info!(
        "observability: in-memory event bus ready (capacity {} entries)",
        journal.capacity()
    );
    let journal = std::sync::Arc::new(std::sync::Mutex::new(journal));
    let agent_registry = PrincipalRegistry::load(data_home.join("tessera/principals.json"));
    let grant_store = GrantStore::load(data_home.join("tessera/grants.json"));
    let journal_broadcaster = tessera_ipc::JournalBroadcaster::default();
    let agent_lockdown = config.is_none_or(|config| config.agent.lockdown);
    let observations = ObservationRegistry::try_new()?;
    let live = std::sync::Arc::new(LiveState::new(
        LiveChannels {
            commands: ipc_cmd_tx,
            transacts: transact_tx,
            system_controls: system_control_tx,
            capture: capture_tx,
            interaction_domain_controls: interaction_domain_control_tx,
            settings_controls: settings_control_tx,
            wallpaper_controls: wallpaper_control_tx,
            interaction_domain_capture: interaction_domain_capture_tx,
            window_capture: window_capture_tx,
            interaction_domain_observe: interaction_domain_observe_tx,
            desktop_requests: desktop_tx,
            actor_actions: actor_action_tx,
            observation_discards: observation_discard_tx,
            actor_disconnects: actor_disconnect_tx,
            stream_controls: stream_control_tx,
            idle_controls: idle_control_tx,
            pick_controls: pick_control_tx,
            app_pick_controls: app_pick_control_tx,
            secret_prompt_controls: secret_prompt_control_tx,
            confirm_pick_controls: confirm_pick_control_tx,
            capability_pick_controls: capability_pick_control_tx,
        },
        observations.compositor_lifetime(),
        capture_worker.delivery_gate(),
        std::sync::Arc::clone(notif_queue),
        std::sync::Arc::clone(&journal),
        builtin_ipc_scopes(),
        agent_registry,
        grant_store,
        agent_lockdown,
        start,
        journal_broadcaster.clone(),
    ));
    let settings_revision = 0;
    // The built-in scope executable allowlists ride the live config
    // (ADR-0128): seed from the freshly loaded file, then follow every
    // successful reload (see the watcher path in iteration).
    live.set_scope_executables(
        config
            .as_ref()
            .map(|config| config.ipc.scope_executables.clone())
            .unwrap_or_default(),
    );
    let settings_snapshot = tessera_protocol::SettingsSnapshot {
        color_theme: config.and_then(|c| c.appearance.resolved_theme),
        cast: config.map(|c| c.cast.video.clone()).unwrap_or_default(),
        receivers: system_status.cast.receivers.clone(),
        sounds: config.map(|c| c.sounds).unwrap_or_default(),
        hot_zones: settings::hot_zone_settings(config, shell),
        revision: settings_revision,
        input: system_status.input.clone(),
        display: system_status.display.clone(),
        preferences: desktop_preferences.clone(),
        idle: config
            .as_ref()
            .map(|config| config.idle)
            .unwrap_or_default(),
        dock: config
            .as_ref()
            .map(|config| tessera_desktop::settings::DockSettings {
                minimize_animation: config.dock.minimize_animation,
            })
            .unwrap_or_default(),
        wallpaper: config
            .as_ref()
            .map(|config| tessera_desktop::settings::WallpaperSettings {
                mode: match config.wallpaper.mode {
                    tessera_config::WallpaperMode::Image => "image".into(),
                    tessera_config::WallpaperMode::Video => "video".into(),
                    tessera_config::WallpaperMode::ThreeD => "3d".into(),
                    tessera_config::WallpaperMode::Parallax => "parallax".into(),
                },
                source: config.wallpaper.source.clone(),
            })
            .unwrap_or_default(),
        material: shell.material_resolution(),
    };
    live.set_settings(settings_snapshot.clone());
    shell.set_settings(settings_snapshot);
    live.set_system_status(system_status.clone());
    let ipc_path: Result<std::path::PathBuf, String> = match tessera_env::ipc_socket_override() {
        Ok(Some(path)) => Ok(path),
        Ok(None) => tessera_env::runtime_dir()
            .map(|dir| tessera_ipc::socket_paths::default_socket_path(&dir))
            .map_err(|error| error.to_string()),
        Err(error) => Err(error.to_string()),
    };
    let ipc: Option<tessera_ipc::Server> = match ipc_path {
        Ok(path) => {
            match tessera_ipc::Server::start_with_journal_broadcaster_and_thread_init(
                &path,
                std::sync::Arc::clone(&live),
                journal_broadcaster,
                Some(sched::mark_session_spawner),
            ) {
                Ok(s) => {
                    log::info!("ipc: listening on {}", path.display());
                    Some(s)
                }
                Err(e) => {
                    log::warn!("ipc: failed to bind {}: {e}", path.display());
                    None
                }
            }
        }
        Err(error) => {
            log::warn!("ipc: {error}; no IPC socket");
            None
        }
    };
    // The compositor's event wait only observes Wayland, backend, and capture
    // fds. Without this registration an IPC command applied while the desktop
    // is idle waits for the maintenance tick (~1 s). Share the capture
    // eventfd: it is level-triggered and drained once per loop pass, so the
    // two producers coalesce into one wakeup.
    if let Some(server) = ipc.as_ref() {
        server.set_wakeup_fd(capture_worker.wake_handle());
    }
    Ok(IpcBootstrap {
        ingress: IpcIngress {
            ipc_cmd_rx,
            transact_rx,
            system_control_rx,
            capture_rx,
            interaction_domain_control_rx,
            settings_control_rx,
            wallpaper_control_rx,
            interaction_domain_capture_rx,
            window_capture_rx,
            interaction_domain_observe_rx,
            desktop_rx,
            actor_action_rx,
            observation_discard_rx,
            actor_disconnect_rx,
            stream_control_rx,
            idle_control_rx,
            pick_rx: pick_control_rx,
            app_pick_rx: app_pick_control_rx,
            secret_prompt_rx: secret_prompt_control_rx,
            confirm_pick_rx: confirm_pick_control_rx,
            capability_pick_rx: capability_pick_control_rx,
        },
        journal,
        live,
        ipc,
        observations,
        settings_revision,
    })
}
