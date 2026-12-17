use super::*;

#[test]
fn sandbox_apps_share_a_background_workspace_without_switching_the_human_view() {
    use tessera_primitives::WindowId;
    let mut server = Server::new_without_listener().unwrap();
    let domain = server
        .create_agent_interaction_domain("Agent", SeatCapabilities::POINTER_KEYBOARD)
        .unwrap()
        .interaction_domain;
    let current = server
        .state
        .workspaces
        .current_workspace(server.state.output)
        .unwrap();
    let human = server.state.authority.register_client(None);
    server.state.register_window(human, WindowId(1)).unwrap();
    server.state.workspaces.place_toplevel(current, WindowId(1));
    for id in [WindowId(2), WindowId(3)] {
        server.reserve_interaction_domain_workspace(domain);
        let client = server.state.authority.register_client(None);
        server
            .state
            .client_initial_interaction_domains
            .insert(client, domain);
        server.state.register_window(client, id).unwrap();
        assert!(server.state.place_domain_mirror(id));
        assert!(!server.state.authority.seat_controls_window(HUMAN_SEAT, id));
        assert_eq!(
            server
                .state
                .workspaces
                .current_workspace(server.state.output),
            Some(current)
        );
    }
    let workspace = server.state.workspaces.workspace_of(WindowId(2)).unwrap();
    assert_ne!(workspace, current);
    assert_eq!(
        server.state.workspaces.workspace_of(WindowId(3)),
        Some(workspace)
    );
    assert!(!server.state.place_domain_mirror(WindowId(1)));
    assert_eq!(
        server.state.workspaces.workspace_of(WindowId(1)),
        Some(current)
    );
}

#[test]
fn agent_seat_lifecycle_is_fail_closed() {
    let mut server = Server::new_without_listener().expect("Server::new_without_listener");
    // ADR-0147 D2: the environment-resolved runtime directory is
    // injected, exactly as the composition root does in production.
    let runtime_dir = tempfile::tempdir().expect("create private runtime dir");
    server.set_runtime_dir(runtime_dir.path().to_path_buf());
    let bundle = server
        .create_agent_interaction_domain("test-agent", SeatCapabilities::POINTER_KEYBOARD)
        .expect("create agent interaction_domain");
    let portal = server
        .prepare_interaction_domain_portal(bundle.interaction_domain)
        .expect("prepare InteractionDomain portal");
    let _interaction_domain_client = std::os::unix::net::UnixStream::connect(portal.path())
        .expect("connect InteractionDomain portal");
    std::fs::remove_file(portal.path()).expect("remove ambient portal name");
    std::fs::remove_dir(portal.path().parent().unwrap()).expect("remove portal directory");
    server
        .activate_interaction_domain_portal(portal)
        .expect("activate private InteractionDomain portal");
    server.dispatch();
    assert_eq!(server.interaction_domain_portal_count(), 1);
    assert!(
        server
            .interaction_domain_snapshot()
            .clients
            .iter()
            .any(|client| {
                client.connected
                    && client.security_context.as_deref()
                        == Some(
                            format!("tessera.interaction_domain.{}", bundle.interaction_domain.0)
                                .as_str(),
                        )
            })
    );
    assert!(
        server
            .interaction_domain_snapshot()
            .seats
            .iter()
            .any(|seat| seat.id == bundle.seat && seat.enabled)
    );

    server
        .pause_interaction_domain(bundle.interaction_domain)
        .expect("pause");
    assert!(matches!(
        server.forward_agent_input(bundle.seat, &[]),
        Err(InteractionDomainRuntimeError::SeatUnavailable(id)) if id == bundle.seat
    ));

    server
        .resume_interaction_domain(bundle.interaction_domain)
        .expect("resume");
    server
        .forward_agent_input(bundle.seat, &[])
        .expect("resumed input route");

    server
        .revoke_interaction_domain(bundle.interaction_domain, HUMAN_INTERACTION_DOMAIN)
        .expect("revoke");
    assert_eq!(server.interaction_domain_portal_count(), 0);
    assert!(
        server
            .interaction_domain_snapshot()
            .clients
            .iter()
            .all(|client| {
                client.security_context.as_deref()
                    != Some(
                        format!("tessera.interaction_domain.{}", bundle.interaction_domain.0)
                            .as_str(),
                    )
                    || !client.connected
            })
    );
    assert!(matches!(
        server.prepare_interaction_domain_portal(bundle.interaction_domain),
        Err(InteractionDomainRuntimeError::Model(InteractionDomainError::InteractionDomainNotActive(id))) if id == bundle.interaction_domain
    ));
    assert!(matches!(
        server.forward_agent_input(bundle.seat, &[]),
        Err(InteractionDomainRuntimeError::SeatUnavailable(id)) if id == bundle.seat
    ));
}

#[test]
fn interaction_domain_window_registration_schedules_layout_and_damage_observation() {
    let mut server = Server::new_without_listener().expect("Server::new_without_listener");
    let bundle = server
        .create_agent_interaction_domain("damage-agent", SeatCapabilities::POINTER_KEYBOARD)
        .expect("create agent interaction_domain");
    // Model the trusted identity assignment performed for a private
    // compositor-mediated launch portal.
    let client = server.state.authority.register_client(Some(format!(
        "tessera.interaction_domain.{}",
        bundle.interaction_domain.0
    )));
    server
        .state
        .client_initial_interaction_domains
        .insert(client, bundle.interaction_domain);
    let window = tessera_desktop::window::WindowId(4242);
    server
        .state
        .register_window(client, window)
        .expect("register InteractionDomain window");
    let group = server
        .state
        .authority
        .interaction_group_for_window(window)
        .expect("registered interaction group");
    assert_eq!(group.control_interaction_domain, bundle.interaction_domain);
    assert!(
        group
            .observer_interaction_domains
            .contains(&HUMAN_INTERACTION_DOMAIN),
        "Agent-launched windows are visible physical mirrors without sharing input authority"
    );
    assert!(
        !server
            .state
            .authority
            .seat_controls_window(HUMAN_SEAT, window)
    );
    assert!(
        server
            .state
            .pending_interaction_domain_layouts
            .contains(&bundle.interaction_domain)
    );

    server.dispatch();
    assert!(
        server
            .state
            .interaction_domain_placements
            .contains_key(&(bundle.interaction_domain, window))
    );
    // Discard the full-layout notification, then prove a later surface
    // commit is mapped to only the registered window's placement.
    let _ = server.take_interaction_domain_damage();
    server.state.damaged_windows.insert(window);
    let damage = server.take_interaction_domain_damage();
    assert_eq!(
        damage
            .get(&bundle.interaction_domain)
            .and_then(|rects| rects.first()),
        server
            .state
            .interaction_domain_placements
            .get(&(bundle.interaction_domain, window))
    );
}

#[test]
fn single_seat_client_route_follows_atomic_group_authority() {
    let mut state = State::new(std::ptr::null_mut());
    let agent = state
        .authority
        .create_agent_interaction_domain("agent", SeatCapabilities::POINTER_KEYBOARD);
    state.seats.insert(
        agent.seat,
        Box::new(SeatRuntime::new(
            agent.seat,
            agent.interaction_domain,
            agent.principal,
            SeatCapabilities::POINTER_KEYBOARD,
        )),
    );
    let client = state.authority.register_client(None);
    let raw_client = std::ptr::dangling_mut::<ffi::wl_client>();
    state.clients.insert(raw_client as usize, client);
    let group = state
        .authority
        .create_interaction_group(
            client,
            &[tessera_desktop::window::WindowId(1)],
            HUMAN_INTERACTION_DOMAIN,
        )
        .unwrap();

    unsafe { state.note_client_used_seat(raw_client, HUMAN_SEAT) };
    assert_eq!(state.client_routed_seat(raw_client, HUMAN_SEAT), HUMAN_SEAT);
    state
        .authority
        .transfer_control(group, agent.interaction_domain, TransferOptions::default())
        .unwrap();
    assert_eq!(
        state.client_routed_seat(raw_client, HUMAN_SEAT),
        agent.seat,
        "one client-facing seat is a compatibility gateway"
    );

    unsafe { state.note_client_used_seat(raw_client, agent.seat) };
    assert_eq!(
        state.client_routed_seat(raw_client, HUMAN_SEAT),
        HUMAN_SEAT,
        "requesting child resources on two advertised seats proves native multi-seat support"
    );
}

#[test]
fn observers_are_surface_output_members_without_receiving_control() {
    let mut state = State::new(std::ptr::null_mut());
    let agent = state
        .authority
        .create_agent_interaction_domain("agent", SeatCapabilities::POINTER_KEYBOARD);
    let window = tessera_desktop::window::WindowId(7);
    let client = state.authority.register_client(None);
    let group = state
        .authority
        .create_interaction_group(client, &[window], HUMAN_INTERACTION_DOMAIN)
        .unwrap();

    state
        .authority
        .set_observer(group, agent.interaction_domain, true)
        .unwrap();
    assert_eq!(
        output_interaction_domains_for_window(&state, window),
        [HUMAN_INTERACTION_DOMAIN, agent.interaction_domain]
            .into_iter()
            .collect()
    );

    state
        .authority
        .transfer_control(
            group,
            agent.interaction_domain,
            TransferOptions {
                retain_source_as_observer: true,
            },
        )
        .unwrap();
    assert_eq!(
        output_interaction_domains_for_window(&state, window),
        [HUMAN_INTERACTION_DOMAIN, agent.interaction_domain]
            .into_iter()
            .collect(),
        "retaining the source as an observer preserves its output membership"
    );
    assert_eq!(
        state
            .authority
            .interaction_group(group)
            .unwrap()
            .control_interaction_domain,
        agent.interaction_domain
    );
}

#[test]
fn physical_observer_mirror_blocks_click_through_without_taking_focus() {
    let mut state = State::new(std::ptr::null_mut());
    let agent = state
        .authority
        .create_agent_interaction_domain("agent", SeatCapabilities::POINTER_KEYBOARD);
    let bottom_window = tessera_desktop::window::WindowId(1);
    let mirror_window = tessera_desktop::window::WindowId(2);
    let bottom_client = state.authority.register_client(None);
    let mirror_client = state.authority.register_client(None);
    state
        .authority
        .create_interaction_group(bottom_client, &[bottom_window], HUMAN_INTERACTION_DOMAIN)
        .unwrap();
    let mirror_group = state
        .authority
        .create_interaction_group(mirror_client, &[mirror_window], HUMAN_INTERACTION_DOMAIN)
        .unwrap();
    state
        .authority
        .transfer_control(
            mirror_group,
            agent.interaction_domain,
            TransferOptions {
                retain_source_as_observer: true,
            },
        )
        .unwrap();

    let workspace = state
        .workspaces
        .current_workspace(state.output)
        .expect("bootstrap workspace");
    state.workspaces.place_toplevel(workspace, bottom_window);
    state.workspaces.place_toplevel(workspace, mirror_window);

    let make_surface =
        |window: tessera_desktop::window::WindowId, resource: usize| -> Box<SurfaceRec> {
            let mut surface = Box::new(SurfaceRec::new(resource as *mut ffi::wl_resource));
            surface.mapped = true;
            surface.xdg_toplevel = resource as *mut ffi::wl_resource;
            surface.width = 100;
            surface.height = 100;
            surface.window.id = window;
            surface.window.size = tessera_primitives::Size { w: 100, h: 100 };
            surface
        };
    let mut bottom = make_surface(bottom_window, 0x100);
    let mut mirror = make_surface(mirror_window, 0x200);
    state.surfaces = vec![bottom.as_mut(), mirror.as_mut()];

    // Avoid Server::drop: these are synthetic resource pointers and
    // there is no wl_display to destroy in this pure hit-test fixture.
    let mut server = std::mem::ManuallyDrop::new(Server {
        state: Box::new(state),
        socket: String::new(),
        runtime_dir: None,
        interaction_domain_portals: Vec::new(),
        epoch: std::time::Instant::now(),
    });
    assert!(
        server.hit_test_focus(10.0, 10.0).is_null(),
        "the visible mirror consumes the visual hit but receives no focus"
    );

    server
        .state
        .authority
        .set_observer(mirror_group, HUMAN_INTERACTION_DOMAIN, false)
        .unwrap();
    assert_eq!(
        server.hit_test_focus(10.0, 10.0),
        bottom.resource,
        "a non-presented InteractionDomain window must not block the physical scene"
    );
}

#[test]
fn switcher_preview_does_not_restack_and_stationary_rehit_tracks_the_commit() {
    let mut state = State::new(std::ptr::null_mut());
    let selected_window = tessera_desktop::window::WindowId(1);
    let old_top_window = tessera_desktop::window::WindowId(2);
    let client = state.authority.register_client(None);
    state
        .authority
        .create_interaction_group(
            client,
            &[selected_window, old_top_window],
            HUMAN_INTERACTION_DOMAIN,
        )
        .unwrap();
    let workspace = state
        .workspaces
        .current_workspace(state.output)
        .expect("bootstrap workspace");
    state.workspaces.place_toplevel(workspace, selected_window);
    state.workspaces.place_toplevel(workspace, old_top_window);

    let make_surface =
        |window: tessera_desktop::window::WindowId, resource: usize| -> Box<SurfaceRec> {
            let mut surface = Box::new(SurfaceRec::new(resource as *mut ffi::wl_resource));
            surface.mapped = true;
            surface.xdg_toplevel = surface.resource;
            surface.width = 100;
            surface.height = 100;
            surface.window.id = window;
            surface.window.size = tessera_primitives::Size { w: 100, h: 100 };
            surface
        };
    let mut selected = make_surface(selected_window, 0x100);
    let mut old_top = make_surface(old_top_window, 0x200);
    state.surfaces = vec![selected.as_mut(), old_top.as_mut()];
    state.pointer_x = 10.0;
    state.pointer_y = 10.0;
    state.pointer_focus = old_top.resource;
    state.keyboard_focus = old_top.resource;

    // Avoid Server::drop and focus event posting: these are synthetic
    // resources in a pure stacking/hit-test fixture.
    let mut server = std::mem::ManuallyDrop::new(Server {
        state: Box::new(state),
        socket: String::new(),
        runtime_dir: None,
        interaction_domain_portals: Vec::new(),
        epoch: std::time::Instant::now(),
    });
    assert_eq!(
        server.stationary_pointer_rehit_target(),
        Some(old_top.resource)
    );

    server.start_window_switcher();
    server.cycle_focus(true);

    assert_eq!(server.focused_toplevel_id(), Some(old_top_window));
    assert_eq!(
        server
            .state
            .surfaces
            .iter()
            .map(|surface| unsafe { (**surface).window.id })
            .collect::<Vec<_>>(),
        vec![selected_window, old_top_window],
        "previewing must not raise or focus the selected candidate"
    );
    assert_eq!(
        server.window_switcher_snapshot().unwrap().1,
        Some(selected_window)
    );
    server.cancel_window_switcher();

    server.raise_toplevel(selected.resource);

    assert_eq!(
        server.stationary_pointer_rehit_target(),
        Some(selected.resource),
        "the next click or axis frame must target the newly raised window"
    );
    server.state.implicit_grab_active = true;
    assert_eq!(server.stationary_pointer_rehit_target(), None);
}

#[test]
fn window_snapshot_drops_an_unmapped_toplevel() {
    let mut state = State::new(std::ptr::null_mut());
    let window = tessera_desktop::window::WindowId(77);
    let client = state.authority.register_client(None);
    state
        .authority
        .create_interaction_group(client, &[window], HUMAN_INTERACTION_DOMAIN)
        .expect("register physical window authority");
    let workspace = state
        .workspaces
        .current_workspace(state.output)
        .expect("bootstrap workspace");
    state.workspaces.place_toplevel(workspace, window);

    let mut surface = Box::new(SurfaceRec::new(0x100usize as *mut ffi::wl_resource));
    surface.mapped = true;
    surface.xdg_toplevel = 0x200usize as *mut ffi::wl_resource;
    surface.window.id = window;
    surface.window.app_id = Some("org.example.App".into());
    state.surfaces = vec![surface.as_mut()];

    // Avoid Server::drop: this fixture uses synthetic resource pointers and
    // has no wl_display to destroy.
    let server = std::mem::ManuallyDrop::new(Server {
        state: Box::new(state),
        socket: String::new(),
        runtime_dir: None,
        interaction_domain_portals: Vec::new(),
        epoch: std::time::Instant::now(),
    });

    let mapped = server.derive_visible_windows(None);
    assert_eq!(mapped.windows.len(), 1);

    // Closing the last window may only unmap the xdg_toplevel while the
    // application's process and role resource stay alive. It must disappear
    // from the shell snapshot so Dock/Launcher choose Spawn, not stale Focus.
    surface.mapped = false;
    let unmapped = server.derive_visible_windows(Some(&mapped));
    assert!(unmapped.windows.is_empty());

    // Chrome is told about the unmapped set, and ownership reflects that the
    // window no longer appears in the visible set. The unmapped window keeps
    // holding focus (it is still mapped from the client's point of view until
    // it destroys the role), so the derived *metadata* does not change — but
    // membership does, and that is what a rebuilding consumer keys on.
    assert_eq!(unmapped.diff.mapped().count(), 0);
}

#[test]
fn derive_visible_windows_reports_a_drag_as_placement_only() {
    let mut state = State::new(std::ptr::null_mut());
    let window = tessera_desktop::window::WindowId(79);
    let client = state.authority.register_client(None);
    state
        .authority
        .create_interaction_group(client, &[window], HUMAN_INTERACTION_DOMAIN)
        .expect("register physical window authority");
    let workspace = state
        .workspaces
        .current_workspace(state.output)
        .expect("bootstrap workspace");
    state.workspaces.place_toplevel(workspace, window);

    let mut surface = Box::new(SurfaceRec::new(0x500usize as *mut ffi::wl_resource));
    surface.mapped = true;
    surface.xdg_toplevel = 0x600usize as *mut ffi::wl_resource;
    surface.window.id = window;
    surface.window.app_id = Some("drag.test.app".into());
    surface.window.size = tessera_primitives::Size { w: 640, h: 480 };
    state.surfaces = vec![surface.as_mut()];

    let server = std::mem::ManuallyDrop::new(Server {
        state: Box::new(state),
        socket: String::new(),
        runtime_dir: None,
        interaction_domain_portals: Vec::new(),
        epoch: std::time::Instant::now(),
    });

    let resting = server.derive_visible_windows(None);
    surface.window.position.x += 17;
    let dragged = server.derive_visible_windows(Some(&resting));

    assert!(dragged.scope.placement_only());
    assert!(!dragged.scope.chrome(), "a drag must not rebuild chrome");
    assert!(!dragged.scope.ipc_event(), "a drag is not an IPC event");
    assert!(
        dragged.scope.ipc_snapshot(),
        "but the snapshot stays current"
    );
    assert_eq!(resting.signature.membership, dragged.signature.membership);
    assert_eq!(resting.signature.metadata, dragged.signature.metadata);
    assert_ne!(resting.signature.placement, dragged.signature.placement);
}

#[test]
fn a_repeated_derivation_from_the_same_state_is_idle() {
    // The frame loop derives the set once per frame and compares it with the
    // previous derivation. With no change in between, the second derivation
    // must report nothing to rebuild, alert, or repaint — that idle answer is
    // what lets a settled desktop skip work entirely.
    let mut state = State::new(std::ptr::null_mut());
    let window = tessera_desktop::window::WindowId(78);
    let client = state.authority.register_client(None);
    state
        .authority
        .create_interaction_group(client, &[window], HUMAN_INTERACTION_DOMAIN)
        .expect("register physical window authority");
    let workspace = state
        .workspaces
        .current_workspace(state.output)
        .expect("bootstrap workspace");
    state.workspaces.place_toplevel(workspace, window);

    let mut surface = Box::new(SurfaceRec::new(0x300usize as *mut ffi::wl_resource));
    surface.mapped = true;
    surface.xdg_toplevel = 0x400usize as *mut ffi::wl_resource;
    surface.window.id = window;
    surface.window.app_id = Some("memo.test.app".into());
    state.surfaces = vec![surface.as_mut()];

    let server = std::mem::ManuallyDrop::new(Server {
        state: Box::new(state),
        socket: String::new(),
        runtime_dir: None,
        interaction_domain_portals: Vec::new(),
        epoch: std::time::Instant::now(),
    });

    let first = server.derive_visible_windows(None);
    assert!(
        first.scope.is_empty(),
        "the first observation is not a change"
    );
    let again = server.derive_visible_windows(Some(&first));
    assert!(again.scope.is_empty());
    assert_eq!(again.signature, first.signature);

    // Identity changes are visible without re-walking: the same derivation
    // that produced the snapshot answers "must a chrome surface rebuild".
    surface.window.title = Some("changed".into());
    let retitled = server.derive_visible_windows(Some(&again));
    assert!(retitled.scope.metadata);
    assert!(retitled.scope.chrome());
    assert!(!retitled.scope.placement);
}

#[test]
fn physical_window_snapshot_contains_only_controlled_or_observed_windows() {
    let mut state = State::new(std::ptr::null_mut());
    let agent = state
        .authority
        .create_agent_interaction_domain("agent", SeatCapabilities::POINTER_KEYBOARD);
    let window = tessera_desktop::window::WindowId(78);
    let client = state.authority.register_client(Some("agent".into()));
    let group = state
        .authority
        .create_interaction_group(client, &[window], agent.interaction_domain)
        .expect("register Agent window authority");
    let workspace = state
        .workspaces
        .current_workspace(state.output)
        .expect("bootstrap workspace");
    state.workspaces.place_toplevel(workspace, window);

    let mut surface = Box::new(SurfaceRec::new(0x300usize as *mut ffi::wl_resource));
    surface.mapped = true;
    surface.xdg_toplevel = 0x400usize as *mut ffi::wl_resource;
    surface.window.id = window;
    surface.window.size = tessera_primitives::Size { w: 100, h: 100 };
    state.surfaces = vec![surface.as_mut()];

    let mut server = std::mem::ManuallyDrop::new(Server {
        state: Box::new(state),
        socket: String::new(),
        runtime_dir: None,
        interaction_domain_portals: Vec::new(),
        epoch: std::time::Instant::now(),
    });

    assert!(
        server.derive_visible_windows(None).windows.is_empty(),
        "an Agent-only window must not leak into physical chrome"
    );
    server
        .state
        .authority
        .set_observer(group, HUMAN_INTERACTION_DOMAIN, true)
        .expect("present physical mirror");
    let windows = server.derive_visible_windows(None).windows;
    assert_eq!(windows.len(), 1);
    assert!(windows[0].read_only);
}

#[test]
fn raising_a_toplevel_keeps_its_surface_tree_together() {
    let mut state = State::new(std::ptr::null_mut());
    let mut settings = Box::new(SurfaceRec::new(0x100usize as *mut ffi::wl_resource));
    settings.xdg_toplevel = settings.resource;
    let mut terminal = Box::new(SurfaceRec::new(0x200usize as *mut ffi::wl_resource));
    terminal.xdg_toplevel = terminal.resource;
    let mut popup = Box::new(SurfaceRec::new(0x300usize as *mut ffi::wl_resource));
    popup.xdg_popup = popup.resource;
    popup.popup_parent = terminal.as_mut();

    state.surfaces = vec![settings.as_mut(), terminal.as_mut(), popup.as_mut()];
    for (index, surface) in state.surfaces.iter().copied().enumerate() {
        unsafe { (*surface).index = index };
    }
    let mut server = std::mem::ManuallyDrop::new(Server {
        state: Box::new(state),
        socket: String::new(),
        runtime_dir: None,
        interaction_domain_portals: Vec::new(),
        epoch: std::time::Instant::now(),
    });

    server.raise_toplevel(settings.resource);

    assert_eq!(
        server
            .state
            .surfaces
            .iter()
            .map(|surface| unsafe { (**surface).resource as usize })
            .collect::<Vec<_>>(),
        vec![
            terminal.resource as usize,
            popup.resource as usize,
            settings.resource as usize,
        ]
    );
    assert_eq!(terminal.index, 0);
    assert_eq!(popup.index, 1);
    assert_eq!(settings.index, 2);
}

#[test]
fn always_on_top_windows_stay_above_raised_normal_windows() {
    let mut state = State::new(std::ptr::null_mut());
    let window_a = tessera_desktop::window::WindowId(1);
    let window_b = tessera_desktop::window::WindowId(2);
    let client = state.authority.register_client(None);
    state
        .authority
        .create_interaction_group(client, &[window_a, window_b], HUMAN_INTERACTION_DOMAIN)
        .unwrap();

    let mut a = Box::new(SurfaceRec::new(0x100usize as *mut ffi::wl_resource));
    a.xdg_toplevel = a.resource;
    a.window.id = window_a;
    let mut a_popup = Box::new(SurfaceRec::new(0x200usize as *mut ffi::wl_resource));
    a_popup.xdg_popup = a_popup.resource;
    a_popup.popup_parent = a.as_mut();
    let mut b = Box::new(SurfaceRec::new(0x300usize as *mut ffi::wl_resource));
    b.xdg_toplevel = b.resource;
    b.window.id = window_b;

    state.surfaces = vec![a.as_mut(), a_popup.as_mut(), b.as_mut()];
    for (index, surface) in state.surfaces.iter().copied().enumerate() {
        unsafe { (*surface).index = index };
    }
    let mut server = std::mem::ManuallyDrop::new(Server {
        state: Box::new(state),
        socket: String::new(),
        runtime_dir: None,
        interaction_domain_portals: Vec::new(),
        epoch: std::time::Instant::now(),
    });

    let order = |server: &Server| {
        server
            .state
            .surfaces
            .iter()
            .map(|surface| unsafe { (**surface).resource as usize })
            .collect::<Vec<_>>()
    };
    let band_above = vec![
        b.resource as usize,
        a.resource as usize,
        a_popup.resource as usize,
    ];

    // Enabling always-on-top raises the window's whole tree into the band at
    // the top of the stacking order.
    server.set_toplevel_always_on_top(window_a, true);
    assert!(a.window.always_on_top);
    assert_eq!(order(&server), band_above);

    // Raising a normal window must not stack it above the always-on-top
    // band, and the band tree stays contiguous at the Vec tail.
    server.raise_toplevel(b.resource);
    assert_eq!(order(&server), band_above);
    assert_eq!(b.index, 0);
    assert_eq!(a.index, 1);
    assert_eq!(a_popup.index, 2);

    // The setter is idempotent: a repeated enable changes nothing.
    server.set_toplevel_always_on_top(window_a, true);
    assert_eq!(order(&server), band_above);

    // Disabling only clears the flag; the stacking position is untouched.
    server.set_toplevel_always_on_top(window_a, false);
    assert!(!a.window.always_on_top);
    assert_eq!(order(&server), band_above);

    // Normal raise behavior resumes once the flag is cleared.
    server.raise_toplevel(b.resource);
    assert_eq!(
        order(&server),
        vec![
            a.resource as usize,
            a_popup.resource as usize,
            b.resource as usize,
        ]
    );
}

#[test]
fn restack_keeps_unfocused_newcomers_below_the_always_on_top_band() {
    let mut state = State::new(std::ptr::null_mut());
    let window_a = tessera_desktop::window::WindowId(1);
    let window_c = tessera_desktop::window::WindowId(3);
    let client = state.authority.register_client(None);
    state
        .authority
        .create_interaction_group(client, &[window_a, window_c], HUMAN_INTERACTION_DOMAIN)
        .unwrap();

    let mut a = Box::new(SurfaceRec::new(0x100usize as *mut ffi::wl_resource));
    a.xdg_toplevel = a.resource;
    a.window.id = window_a;
    a.window.always_on_top = true;
    // A window that maps without taking focus (hidden workspace, observation
    // mirror) keeps its wl_surface creation slot at the Vec tail until the
    // post-dispatch restack runs.
    let mut c = Box::new(SurfaceRec::new(0x300usize as *mut ffi::wl_resource));
    c.xdg_toplevel = c.resource;
    c.window.id = window_c;

    state.surfaces = vec![a.as_mut(), c.as_mut()];
    for (index, surface) in state.surfaces.iter().copied().enumerate() {
        unsafe { (*surface).index = index };
    }
    let mut server = std::mem::ManuallyDrop::new(Server {
        state: Box::new(state),
        socket: String::new(),
        runtime_dir: None,
        interaction_domain_portals: Vec::new(),
        epoch: std::time::Instant::now(),
    });

    server.restack_always_on_top_band();

    assert_eq!(
        server
            .state
            .surfaces
            .iter()
            .map(|surface| unsafe { (**surface).resource as usize })
            .collect::<Vec<_>>(),
        vec![c.resource as usize, a.resource as usize]
    );
    assert_eq!(c.index, 0);
    assert_eq!(a.index, 1);
}

#[test]
fn client_surface_order_keeps_each_window_tree_occluded_as_a_unit() {
    let mut state = State::new(std::ptr::null_mut());
    let background_window = tessera_desktop::window::WindowId(10);
    let foreground_window = tessera_desktop::window::WindowId(20);
    let client = state.authority.register_client(None);
    state
        .authority
        .create_interaction_group(
            client,
            &[background_window, foreground_window],
            HUMAN_INTERACTION_DOMAIN,
        )
        .unwrap();
    let workspace = state
        .workspaces
        .current_workspace(state.output)
        .expect("bootstrap workspace");
    state
        .workspaces
        .place_toplevel(workspace, background_window);
    state
        .workspaces
        .place_toplevel(workspace, foreground_window);

    let mut background = Box::new(SurfaceRec::new(0x100usize as *mut ffi::wl_resource));
    background.mapped = true;
    background.xdg_toplevel = background.resource;
    background.window.id = background_window;
    let mut background_below = Box::new(SurfaceRec::new(0x110usize as *mut ffi::wl_resource));
    background_below.mapped = true;
    background_below.parent = background.as_mut();
    background_below.subsurface_above_parent = false;
    let mut background_chrome = Box::new(SurfaceRec::new(0x120usize as *mut ffi::wl_resource));
    background_chrome.mapped = true;
    background_chrome.parent = background.as_mut();
    background.children = vec![background_below.as_mut(), background_chrome.as_mut()];

    let mut foreground = Box::new(SurfaceRec::new(0x200usize as *mut ffi::wl_resource));
    foreground.mapped = true;
    foreground.xdg_toplevel = foreground.resource;
    foreground.window.id = foreground_window;
    let mut foreground_chrome = Box::new(SurfaceRec::new(0x220usize as *mut ffi::wl_resource));
    foreground_chrome.mapped = true;
    foreground_chrome.parent = foreground.as_mut();
    foreground.children = vec![foreground_chrome.as_mut()];

    // A popup allocated after the foreground surface still belongs to the
    // background stacking unit and must not escape above the foreground.
    let mut background_popup = Box::new(SurfaceRec::new(0x130usize as *mut ffi::wl_resource));
    background_popup.mapped = true;
    background_popup.xdg_popup = background_popup.resource;
    background_popup.popup_parent = background.as_mut();
    let mut background_popup_child = Box::new(SurfaceRec::new(0x131usize as *mut ffi::wl_resource));
    background_popup_child.mapped = true;
    background_popup_child.parent = background_popup.as_mut();
    background_popup_child.width = 1;
    background_popup_child.height = 1;
    background_popup_child.pixels = vec![0, 0, 0, 0xff].into();
    background_popup.children = vec![background_popup_child.as_mut()];

    state.surfaces = vec![
        background.as_mut(),
        background_below.as_mut(),
        background_chrome.as_mut(),
        foreground.as_mut(),
        foreground_chrome.as_mut(),
        background_popup.as_mut(),
        background_popup_child.as_mut(),
    ];
    let server = std::mem::ManuallyDrop::new(Server {
        state: Box::new(state),
        socket: String::new(),
        runtime_dir: None,
        interaction_domain_portals: Vec::new(),
        epoch: std::time::Instant::now(),
    });

    let expected_order = vec![
        background_below.resource as usize,
        background.resource as usize,
        background_chrome.resource as usize,
        background_popup.resource as usize,
        background_popup_child.resource as usize,
        foreground.resource as usize,
        foreground_chrome.resource as usize,
    ];
    assert_eq!(server.client_surface_frame_order(), expected_order);
    assert_eq!(
        server.toplevel_frame_order(),
        expected_order,
        "the compatibility API must not expose the old global role order"
    );
    assert_eq!(
        server
            .client_surface_frames()
            .iter()
            .map(|frame| frame.id)
            .collect::<Vec<_>>(),
        vec![background_popup_child.resource as usize],
        "subsurfaces attached to xdg-popups must be included in the scene"
    );
}

#[test]
fn raising_a_non_fullscreen_window_above_fullscreen_unlocks_space_use() {
    use tessera_desktop::window::SpaceUse;

    let mut state = State::new(std::ptr::null_mut());
    let fs_id = tessera_desktop::window::WindowId(30);
    let float_id = tessera_desktop::window::WindowId(31);
    let max_id = tessera_desktop::window::WindowId(32);
    let client = state.authority.register_client(None);
    state
        .authority
        .create_interaction_group(client, &[fs_id, float_id, max_id], HUMAN_INTERACTION_DOMAIN)
        .unwrap();
    let workspace = state
        .workspaces
        .current_workspace(state.output)
        .expect("bootstrap workspace");
    for id in [fs_id, float_id, max_id] {
        state.workspaces.place_toplevel(workspace, id);
    }

    let mut fs = Box::new(SurfaceRec::new(0x400usize as *mut ffi::wl_resource));
    fs.mapped = true;
    fs.xdg_toplevel = fs.resource;
    fs.window.id = fs_id;
    fs.window.state.fullscreen = true;

    let mut floating = Box::new(SurfaceRec::new(0x410usize as *mut ffi::wl_resource));
    floating.mapped = true;
    floating.xdg_toplevel = floating.resource;
    floating.window.id = float_id;

    let mut maximized = Box::new(SurfaceRec::new(0x420usize as *mut ffi::wl_resource));
    maximized.mapped = true;
    maximized.xdg_toplevel = maximized.resource;
    maximized.window.id = max_id;
    maximized.window.state.maximized = true;

    // Initial Z-order: maximized, floating, fullscreen (topmost).
    state.surfaces = vec![maximized.as_mut(), floating.as_mut(), fs.as_mut()];
    for (index, surface) in state.surfaces.iter().copied().enumerate() {
        unsafe { (*surface).index = index };
    }
    let mut server = std::mem::ManuallyDrop::new(Server {
        state: Box::new(state),
        socket: String::new(),
        runtime_dir: None,
        interaction_domain_portals: Vec::new(),
        epoch: std::time::Instant::now(),
    });

    assert_eq!(server.space_use(), SpaceUse::Fullscreen);

    // Switching to the floating window stacks it above fullscreen without hiding
    // fullscreen, and immediately releases Fullscreen space ownership.
    server.raise_toplevel(floating.resource);
    assert_eq!(server.space_use(), SpaceUse::Available);

    // Switching to the maximized window stacks it above fullscreen -> Maximized.
    server.raise_toplevel(maximized.resource);
    assert_eq!(server.space_use(), SpaceUse::Maximized);

    // Returning focus to the fullscreen window restores Fullscreen ownership.
    server.raise_toplevel(fs.resource);
    assert_eq!(server.space_use(), SpaceUse::Fullscreen);

    // An always-on-top window stays above a raised fullscreen window and
    // unlocks SpaceUse until always-on-top is cleared and fullscreen is raised.
    server.set_toplevel_always_on_top(float_id, true);
    assert_eq!(server.space_use(), SpaceUse::Available);
    server.raise_toplevel(fs.resource);
    assert_eq!(
        server.space_use(),
        SpaceUse::Available,
        "always-on-top window remains stacked above fullscreen"
    );
    server.set_toplevel_always_on_top(float_id, false);
    server.raise_toplevel(fs.resource);
    assert_eq!(server.space_use(), SpaceUse::Fullscreen);
}

#[test]
fn client_cursor_surface_snapshot_tracks_mapped_shm_cursor_only() {
    let state = State::new(std::ptr::null_mut());
    let server = std::mem::ManuallyDrop::new(Server {
        state: Box::new(state),
        socket: String::new(),
        runtime_dir: None,
        interaction_domain_portals: Vec::new(),
        epoch: std::time::Instant::now(),
    });
    assert!(
        server.client_cursor_surface().is_none(),
        "no cursor surface assigned -> None"
    );

    let mut rec = SurfaceRec::new(0x500usize as *mut ffi::wl_resource);
    rec.cursor_role = true;
    rec.width = 16;
    rec.height = 16;
    rec.buffer_scale = 2;
    rec.generation = 9;
    rec.attach_offset = tessera_primitives::Point { x: 1, y: 2 };
    let hotspot = tessera_primitives::Point { x: 5, y: 6 };

    // Unmapped -> None.
    assert!(crate::server::client_cursor_surface_from_rec(&rec, hotspot).is_none());

    // Mapped with empty pixels -> None.
    rec.mapped = true;
    assert!(crate::server::client_cursor_surface_from_rec(&rec, hotspot).is_none());

    // Mapped SHM with pixels -> Some with exact metadata.
    rec.pixels = vec![0xFF; 16 * 16 * 4].into();
    let snap = crate::server::client_cursor_surface_from_rec(&rec, hotspot)
        .expect("mapped SHM cursor surface produces snapshot");
    assert_eq!(snap.id, 0x500);
    assert_eq!(snap.generation, 9);
    assert_eq!((snap.width, snap.height), (16, 16));
    assert_eq!(snap.buffer_scale, 2);
    assert_eq!(snap.hotspot, hotspot);
    assert_eq!(snap.attach_offset, tessera_primitives::Point { x: 1, y: 2 });
    assert_eq!(snap.pixels.len(), 16 * 16 * 4);

    // Mapped dma-buf cursor -> None (cannot offload SHM pixels directly).
    rec.content_is_dmabuf = true;
    assert!(crate::server::client_cursor_surface_from_rec(&rec, hotspot).is_none());
}

#[test]
fn adr_0299_preview_rejects_membership_race_and_reclaim_clears_held_state() {
    let mut server = Server::new_without_listener().expect("Server::new_without_listener");
    let agent = server
        .create_agent_interaction_domain("adr-0299-agent", SeatCapabilities::POINTER_KEYBOARD)
        .expect("create agent domain");

    // Client A owns two toplevels (editor + auxiliary window) in one group.
    let editor_client = server.state.authority.register_client(None);
    let win_a1 = tessera_desktop::window::WindowId(9001);
    let win_a2 = tessera_desktop::window::WindowId(9002);
    server
        .state
        .register_window(editor_client, win_a1)
        .expect("register win_a1");

    // Client B is an independent human terminal client.
    let human_client = server.state.authority.register_client(None);
    let win_human = tessera_desktop::window::WindowId(9099);
    server
        .state
        .register_window(human_client, win_human)
        .expect("register win_human");

    // Step 1: Preview handoff when only win_a1 exists.
    let preview = server
        .preview_interaction_group_transfer(win_a1, agent.interaction_domain, true)
        .expect("preview transfer");
    assert_eq!(preview.members, std::collections::BTreeSet::from([win_a1]));

    // Step 2: Race — client opens a second toplevel win_a2 before commit.
    server
        .state
        .register_window(editor_client, win_a2)
        .expect("register win_a2");

    // Committing against the stale member set must fail even without revision check.
    let err = server
        .transact_interaction_domains(
            None,
            &[InteractionDomainMutation::TransferWindow {
                window: win_a1,
                target: agent.interaction_domain,
                retain_source_as_observer: true,
                expected_members: Some(preview.members),
            }],
        )
        .expect_err("membership change before commit must be rejected");
    assert!(matches!(
        err,
        InteractionDomainRuntimeError::Model(InteractionDomainError::GroupMembershipChanged { .. })
    ));

    // Step 3: Updated preview includes both toplevels; commit succeeds atomically.
    let updated_preview = server
        .preview_interaction_group_transfer(win_a1, agent.interaction_domain, true)
        .expect("updated preview");
    assert_eq!(
        updated_preview.members,
        std::collections::BTreeSet::from([win_a1, win_a2])
    );
    server
        .transact_interaction_domains(
            Some(updated_preview.authority_revision),
            &[InteractionDomainMutation::TransferWindow {
                window: win_a1,
                target: agent.interaction_domain,
                retain_source_as_observer: true,
                expected_members: Some(updated_preview.members),
            }],
        )
        .expect("commit updated preview");

    assert!(
        server
            .state
            .authority
            .seat_controls_window(agent.seat, win_a1)
    );
    assert!(
        server
            .state
            .authority
            .seat_controls_window(agent.seat, win_a2)
    );
    assert!(
        server
            .state
            .authority
            .seat_controls_window(HUMAN_SEAT, win_human)
    );
    assert!(
        !server
            .state
            .authority
            .seat_controls_window(agent.seat, win_human)
    );

    // Step 4: Simulate held buttons, held keys, depressed modifiers, and synthetic
    // target on the Agent seat, then reclaim back to Human.
    {
        let agent_seat = server
            .state
            .seat_runtime_mut(agent.seat)
            .expect("agent seat runtime");
        agent_seat.client_pressed_buttons.insert(0x110);
        agent_seat.client_pressed_keys.insert(29); // KEY_LEFTCTRL
        agent_seat.depressed_mods = tessera_primitives::input::Mods::CTRL;
        agent_seat.implicit_grab_active = true;
        agent_seat.synthetic_target = Some(win_a1);
    }

    server
        .transact_interaction_domains(
            None,
            &[InteractionDomainMutation::TransferWindow {
                window: win_a1,
                target: HUMAN_INTERACTION_DOMAIN,
                retain_source_as_observer: false,
                expected_members: None,
            }],
        )
        .expect("reclaim to human");

    let agent_seat = server
        .state
        .seat_runtime(agent.seat)
        .expect("agent seat runtime");
    assert!(
        agent_seat.client_pressed_buttons.is_empty(),
        "reclaim must clear held buttons on outgoing seat"
    );
    assert!(
        agent_seat.client_pressed_keys.is_empty(),
        "reclaim must clear held keys on outgoing seat"
    );
    assert_eq!(
        agent_seat.depressed_mods,
        tessera_primitives::input::Mods::NONE,
        "reclaim must reset modifiers on outgoing seat"
    );
    assert!(!agent_seat.implicit_grab_active);
    assert_eq!(agent_seat.synthetic_target, None);
    assert!(
        server
            .state
            .authority
            .seat_controls_window(HUMAN_SEAT, win_a1)
    );
    assert!(
        server
            .state
            .authority
            .seat_controls_window(HUMAN_SEAT, win_a2)
    );
}

#[test]
fn agent_input_outside_a_toplevel_requires_a_mapped_popup_of_that_target() {
    use tessera_primitives::{
        Point, WindowId,
        input::{InputEvent, SyntheticInputAction},
    };
    let mut state = State::new(std::ptr::null_mut());
    let caps = SeatCapabilities::POINTER_KEYBOARD;
    let agent = state
        .authority
        .create_agent_interaction_domain("agent", caps);
    state.seats.insert(
        agent.seat,
        Box::new(SeatRuntime::new(
            agent.seat,
            agent.interaction_domain,
            agent.principal,
            caps,
        )),
    );
    let client = state.authority.register_client(None);
    let window = WindowId(1);
    state
        .authority
        .create_interaction_group(client, &[window], agent.interaction_domain)
        .unwrap();

    let mut root = Box::new(SurfaceRec::new(0x100usize as *mut ffi::wl_resource));
    root.xdg_toplevel = root.resource;
    root.mapped = true;
    root.window.id = window;
    root.position = Point { x: 60, y: 50 };
    root.window.size = tessera_primitives::Size { w: 100, h: 100 };
    let mut popup = Box::new(SurfaceRec::new(0x200usize as *mut ffi::wl_resource));
    popup.xdg_popup = popup.resource;
    popup.popup_parent = root.as_mut();
    popup.mapped = true;
    popup.width = 50;
    popup.height = 50;
    popup.position = Point { x: 30, y: 60 };
    state.surfaces = vec![root.as_mut(), popup.as_mut()];
    // Synthetic resources have no display to tear down.
    let server = std::mem::ManuallyDrop::new(Server {
        state: Box::new(state),
        socket: String::new(),
        runtime_dir: None,
        interaction_domain_portals: Vec::new(),
        epoch: std::time::Instant::now(),
    });
    let prepare = |x| {
        server.prepare_agent_synthetic_input(
            agent.seat,
            window,
            &[SyntheticInputAction::PointerMove {
                position: Point { x, y: 20 },
            }],
        )
    };
    assert!(matches!(
        prepare(-20).as_deref(),
        Some([InputEvent::PointerMotion {
            x: 40.0,
            y: 70.0,
            ..
        }])
    ));
    assert!(prepare(-31).is_none());
    popup.mapped = false;
    assert!(prepare(-20).is_none());
    popup.mapped = true;
    let mut other = Box::new(SurfaceRec::new(0x300usize as *mut ffi::wl_resource));
    other.xdg_toplevel = other.resource;
    popup.popup_parent = other.as_mut();
    assert!(prepare(-20).is_none());
}
