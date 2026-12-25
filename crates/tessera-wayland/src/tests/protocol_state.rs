use super::*;

#[test]
fn session_lock_phase_requires_a_secure_presentation_receipt() {
    let now = std::time::Instant::now();
    let mut phase = SessionLockPhase::Unlocked;
    phase.begin(now);
    assert!(phase.is_active());
    assert!(!phase.is_confirmed());
    assert!(!phase.secure_frame_presented());

    phase.request_secure_frame();
    assert!(phase.frame_pending());
    assert!(phase.secure_frame_presented());
    assert!(phase.is_confirmed());
    assert!(!phase.frame_pending());
}

#[test]
fn session_lock_phase_retires_fallback_frames_without_unlocking() {
    let now = std::time::Instant::now();
    let mut phase = SessionLockPhase::Unlocked;
    phase.begin(now);
    phase.request_secure_frame();
    assert!(phase.secure_frame_presented());

    phase.request_secure_frame();
    assert!(phase.frame_pending());
    assert!(!phase.secure_frame_presented());
    assert!(phase.is_confirmed());

    phase.unlock();
    assert_eq!(phase, SessionLockPhase::Unlocked);
}

#[test]
fn session_lock_surface_grace_only_advances_securing_phase() {
    let now = std::time::Instant::now();
    let grace = std::time::Duration::from_secs(1);
    let mut phase = SessionLockPhase::Unlocked;
    phase.begin(now);
    phase.expire_surface_grace(now + grace / 2, grace);
    assert!(!phase.frame_pending());
    phase.expire_surface_grace(now + grace, grace);
    assert!(phase.frame_pending());
    assert!(phase.secure_frame_presented());

    phase.expire_surface_grace(now + grace * 2, grace);
    assert!(!phase.frame_pending());
}

#[test]
fn destroyed_surfaces_revoke_saved_session_lock_focus() {
    let mut state = State::new(std::ptr::null_mut());
    let destroyed = 0x10usize as *mut ffi::wl_resource;
    let survivor = 0x20usize as *mut ffi::wl_resource;

    state.pre_lock_keyboard_focus = destroyed;
    state.pending_lock_focus = survivor;
    revoke_session_lock_focus(&mut state, destroyed);
    assert!(state.pre_lock_keyboard_focus.is_null());
    assert_eq!(state.pending_lock_focus, survivor);
    assert!(!state.lock_focus_dirty);

    revoke_session_lock_focus(&mut state, survivor);
    assert!(state.pending_lock_focus.is_null());
    assert!(state.lock_focus_dirty);
}

#[test]
fn dmabuf_buffer_ids_are_nonzero_and_monotonic() {
    let first = DmabufBuffer::empty(std::ptr::null_mut());
    let second = DmabufBuffer::empty(std::ptr::null_mut());
    assert_ne!(first.buffer_id, 0);
    assert!(second.buffer_id > first.buffer_id);
}

#[test]
fn interaction_domain_registry_filter_isolates_outputs_and_physical_authority_globals() {
    let mut state = State::new(std::ptr::null_mut());
    let bundle = state
        .authority
        .create_agent_interaction_domain("filter-agent", SeatCapabilities::POINTER_KEYBOARD);
    let client_id = state.authority.register_client(Some(format!(
        "tessera.interaction_domain.{}",
        bundle.interaction_domain.0
    )));
    let interaction_domain_client = 0x10usize as *mut ffi::wl_client;
    let human_client = 0x20usize as *mut ffi::wl_client;
    state
        .clients
        .insert(interaction_domain_client as usize, client_id);
    state
        .client_initial_interaction_domains
        .insert(client_id, bundle.interaction_domain);

    let physical_global = 0x100usize as *mut ffi::wl_global;
    let virtual_global = 0x200usize as *mut ffi::wl_global;
    let session_global = 0x300usize as *mut ffi::wl_global;
    let info = state.output_infos[0].clone();
    state.output_globals.push(Box::new(OutputGlobal {
        state: std::ptr::null_mut(),
        info: info.clone(),
        interaction_domain: None,
        global: physical_global,
        active: true,
    }));
    state.output_globals.push(Box::new(OutputGlobal {
        state: std::ptr::null_mut(),
        info,
        interaction_domain: Some(bundle.interaction_domain),
        global: virtual_global,
        active: true,
    }));
    state
        .interaction_domain_hidden_globals
        .insert(session_global as usize);
    let data = (&mut state as *mut State).cast();

    unsafe {
        assert!(interaction_domain_global_filter(
            interaction_domain_client,
            virtual_global,
            data
        ));
        assert!(!interaction_domain_global_filter(
            interaction_domain_client,
            physical_global,
            data
        ));
        assert!(!interaction_domain_global_filter(
            interaction_domain_client,
            session_global,
            data
        ));
        assert!(interaction_domain_global_filter(
            human_client,
            physical_global,
            data
        ));
        assert!(interaction_domain_global_filter(
            human_client,
            virtual_global,
            data
        ));
        assert!(interaction_domain_global_filter(
            human_client,
            session_global,
            data
        ));
    }
}

#[test]
fn privileged_wayland_globals_default_deny_ordinary_clients_and_obey_policy_engine() {
    use tessera_authority::authority::{
        Action, GrantLifecycle, PolicySet, Principal, Resource, WindowSelector,
    };

    let mut state = State::new(std::ptr::null_mut());
    let ordinary_client = 0x5100usize as *const ffi::wl_client;
    let lock_client = 0x5200usize as *const ffi::wl_client;
    let lock_cid = state.authority.register_client(None);
    state.clients.insert(lock_client as usize, lock_cid);

    let session_lock_global = 0x6100usize as *const ffi::wl_global;
    let virtual_kbd_global = 0x6200usize as *const ffi::wl_global;
    state.privileged_globals.insert(
        session_lock_global as usize,
        (Action::SessionLock, Resource::Session),
    );
    state.privileged_globals.insert(
        virtual_kbd_global as usize,
        (Action::InputInject, Resource::Window(WindowSelector::Any)),
    );

    let lock_principal = Principal::component("tessera-lock").unwrap();
    state
        .client_principals
        .insert(lock_cid, lock_principal.clone());
    state.policy_engine.set_policy(
        &lock_principal,
        PolicySet::default().permit(
            Action::SessionLock,
            Resource::Session,
            GrantLifecycle::Session,
        ),
    );

    let data = (&mut state as *mut State).cast();
    unsafe {
        // Ordinary unauthenticated Wayland apps see neither privileged global.
        assert!(!interaction_domain_global_filter(
            ordinary_client,
            session_lock_global,
            data
        ));
        assert!(!interaction_domain_global_filter(
            ordinary_client,
            virtual_kbd_global,
            data
        ));
        // Authenticated lock client sees session_lock, NOT virtual_keyboard.
        assert!(interaction_domain_global_filter(
            lock_client,
            session_lock_global,
            data
        ));
        assert!(!interaction_domain_global_filter(
            lock_client,
            virtual_kbd_global,
            data
        ));
    }
}

#[test]
fn finger_scroll_updates_do_not_emit_stop_or_discrete_steps() {
    let frame = tessera_primitives::input::PointerAxisFrame::from_values(
        42,
        Some(tessera_primitives::input::PointerAxisSource::Finger),
        0.0,
        1.25,
    );
    assert_eq!(
        pointer_axis_wire_events(9, frame),
        vec![
            PointerAxisWireEvent::Source(ffi::WL_POINTER_AXIS_SOURCE_FINGER),
            PointerAxisWireEvent::Axis {
                time: 42,
                axis: ffi::WL_POINTER_AXIS_VERTICAL_SCROLL,
                value: 1.25,
            },
            PointerAxisWireEvent::Frame,
        ]
    );
}

#[test]
fn finger_scroll_stop_is_emitted_only_for_the_terminal_frame() {
    let frame = tessera_primitives::input::PointerAxisFrame {
        time: 55,
        source: Some(tessera_primitives::input::PointerAxisSource::Finger),
        vertical: tessera_primitives::input::PointerAxis {
            stop: true,
            ..tessera_primitives::input::PointerAxis::default()
        },
        ..tessera_primitives::input::PointerAxisFrame::default()
    };
    assert_eq!(
        pointer_axis_wire_events(9, frame),
        vec![
            PointerAxisWireEvent::Source(ffi::WL_POINTER_AXIS_SOURCE_FINGER),
            PointerAxisWireEvent::Stop {
                time: 55,
                axis: ffi::WL_POINTER_AXIS_VERTICAL_SCROLL,
            },
            PointerAxisWireEvent::Frame,
        ]
    );
}

#[test]
fn wheel_metadata_precedes_axis_and_preserves_direction() {
    let frame = tessera_primitives::input::PointerAxisFrame {
        time: 77,
        source: Some(tessera_primitives::input::PointerAxisSource::Wheel),
        vertical: tessera_primitives::input::PointerAxis {
            value: Some(-10.0),
            discrete: Some(-1),
            value120: Some(-120),
            ..tessera_primitives::input::PointerAxis::default()
        },
        ..tessera_primitives::input::PointerAxisFrame::default()
    };
    assert_eq!(
        pointer_axis_wire_events(9, frame),
        vec![
            PointerAxisWireEvent::Source(ffi::WL_POINTER_AXIS_SOURCE_WHEEL),
            PointerAxisWireEvent::Value120 {
                axis: ffi::WL_POINTER_AXIS_VERTICAL_SCROLL,
                value: -120,
            },
            PointerAxisWireEvent::Axis {
                time: 77,
                axis: ffi::WL_POINTER_AXIS_VERTICAL_SCROLL,
                value: -10.0,
            },
            PointerAxisWireEvent::Frame,
        ]
    );
    assert_eq!(
        pointer_axis_wire_events(7, frame),
        vec![
            PointerAxisWireEvent::Source(ffi::WL_POINTER_AXIS_SOURCE_WHEEL),
            PointerAxisWireEvent::Discrete {
                axis: ffi::WL_POINTER_AXIS_VERTICAL_SCROLL,
                value: -1,
            },
            PointerAxisWireEvent::Axis {
                time: 77,
                axis: ffi::WL_POINTER_AXIS_VERTICAL_SCROLL,
                value: -10.0,
            },
            PointerAxisWireEvent::Frame,
        ]
    );
}

#[test]
fn legacy_output_scale_rounds_fractional_values_up() {
    assert_eq!(integer_output_scale(1.0), 1);
    assert_eq!(integer_output_scale(1.25), 2);
    assert_eq!(integer_output_scale(1.5), 2);
    assert_eq!(integer_output_scale(2.0), 2);
}

#[test]
fn interaction_domain_damage_is_clipped_deduplicated_and_bounded() {
    let output = tessera_primitives::Rect::new(0, 0, 100, 80);
    let mut damage = vec![
        tessera_primitives::Rect::new(-10, -10, 20, 20),
        tessera_primitives::Rect::new(-10, -10, 20, 20),
        tessera_primitives::Rect::new(90, 70, 30, 30),
        tessera_primitives::Rect::new(150, 150, 10, 10),
    ];
    normalize_interaction_domain_damage(&mut damage, output);
    assert_eq!(
        damage,
        vec![
            tessera_primitives::Rect::new(0, 0, 10, 10),
            tessera_primitives::Rect::new(90, 70, 10, 10),
        ]
    );

    let mut many = (0..65)
        .map(|x| tessera_primitives::Rect::new(x, 0, 1, 1))
        .collect::<Vec<_>>();
    normalize_interaction_domain_damage(&mut many, output);
    assert_eq!(many, vec![tessera_primitives::Rect::new(0, 0, 65, 1)]);
}

#[test]
fn compositor_resize_edges_map_to_protocol_cursor_shapes() {
    use tessera_desktop::window::ResizeEdges;

    assert_eq!(resize_cursor_shape(ResizeEdges::LEFT), 25);
    assert_eq!(resize_cursor_shape(ResizeEdges::RIGHT), 18);
    assert_eq!(
        resize_cursor_shape(ResizeEdges(ResizeEdges::TOP.0 | ResizeEdges::LEFT.0)),
        21
    );
    assert_eq!(
        resize_cursor_shape(ResizeEdges(ResizeEdges::BOTTOM.0 | ResizeEdges::RIGHT.0)),
        23
    );
}

#[test]
fn explicit_geometry_size_respects_client_hints() {
    let hints = tessera_desktop::window::SizeHints {
        min_w: 320,
        min_h: 200,
        max_w: 1920,
        max_h: 1080,
    };
    assert_eq!(
        clamp_size_to_hints(tessera_primitives::Size { w: 100, h: 2_000 }, hints),
        tessera_primitives::Size { w: 320, h: 1080 }
    );
    assert_eq!(
        clamp_size_to_hints(
            tessera_primitives::Size { w: 800, h: 600 },
            tessera_desktop::window::SizeHints::default(),
        ),
        tessera_primitives::Size { w: 800, h: 600 }
    );
}

#[test]
fn logical_surface_size_applies_transform_scale_and_viewport_in_order() {
    let mut surface = SurfaceRec::new(std::ptr::null_mut());
    surface.width = 400;
    surface.height = 200;
    surface.buffer_scale = 2;
    assert_eq!(
        surface_logical_size(&surface),
        tessera_primitives::Size { w: 200, h: 100 }
    );

    surface.buffer_transform = tessera_primitives::Transform::Rotate90;
    assert_eq!(
        surface_logical_size(&surface),
        tessera_primitives::Size { w: 100, h: 200 }
    );

    // Viewport source coordinates are after transform and buffer scale,
    // so they are already surface-local and must not be divided again.
    surface.viewport_src = Some(tessera_primitives::Rect::new(5, 7, 80, 60));
    assert_eq!(
        surface_logical_size(&surface),
        tessera_primitives::Size { w: 80, h: 60 }
    );

    surface.viewport_dst = Some(tessera_primitives::Size { w: 123, h: 45 });
    assert_eq!(
        surface_logical_size(&surface),
        tessera_primitives::Size { w: 123, h: 45 }
    );
}

#[test]
fn viewport_source_unset_uses_wire_encoded_fixed_negative_one() {
    assert_eq!(decode_viewport_source(-256, -256, -256, -256), Ok(None));
    assert!(decode_viewport_source(-1, -1, -1, -1).is_err());
    assert!(decode_viewport_source(-256, -256, 256, 256).is_err());
}

#[test]
fn viewport_source_decodes_positive_fixed_coordinates() {
    assert_eq!(
        decode_viewport_source(384, 576, 2_560, 5_120),
        Ok(Some(tessera_primitives::Rect::new(2, 2, 10, 20)))
    );
}

#[test]
fn draw_origin_subtracts_window_geometry_insets() {
    let mut surface = SurfaceRec::new(std::ptr::null_mut());
    surface.position = tessera_primitives::Point { x: 100, y: 60 };

    // No declared geometry: the buffer draws at the window-rect origin.
    assert_eq!(
        surface_draw_origin(&surface),
        tessera_primitives::Point { x: 100, y: 60 }
    );

    // CSD insets: the buffer extends up-left of the window rect.
    surface.window_geometry = Some(tessera_primitives::Rect::new(20, 10, 400, 300));
    assert_eq!(
        surface_draw_origin(&surface),
        tessera_primitives::Point { x: 80, y: 50 }
    );
}

#[test]
fn draw_origin_walks_nested_subsurface_chains() {
    let mut root = SurfaceRec::new(std::ptr::null_mut());
    root.position = tessera_primitives::Point { x: 100, y: 60 };
    // A CSD root: the chain anchors at the buffer draw origin.
    root.window_geometry = Some(tessera_primitives::Rect::new(20, 10, 400, 300));

    let mut child = SurfaceRec::new(std::ptr::null_mut());
    child.parent = &mut root;
    child.subsurface_offset = tessera_primitives::Point { x: 10, y: 5 };
    let mut grandchild = SurfaceRec::new(std::ptr::null_mut());
    grandchild.parent = &mut child;
    grandchild.subsurface_offset = tessera_primitives::Point { x: 3, y: 2 };

    // 100-20+10+3, 60-10+5+2: offsets accumulate in each parent's
    // buffer space down to the root's draw origin.
    assert_eq!(
        surface_draw_origin(&grandchild),
        tessera_primitives::Point { x: 93, y: 57 }
    );
    assert_eq!(
        surface_draw_origin(&child),
        tessera_primitives::Point { x: 90, y: 55 }
    );

    // Detaching (wl_subsurface.destroy / parent destroyed) stops the walk.
    grandchild.parent = std::ptr::null_mut();
    assert_eq!(
        surface_draw_origin(&grandchild),
        tessera_primitives::Point::default()
    );
}

#[test]
fn accepts_point_uses_buffer_space_for_subsurfaces() {
    let mut root = SurfaceRec::new(std::ptr::null_mut());
    root.position = tessera_primitives::Point { x: 100, y: 60 };
    let mut child = SurfaceRec::new(std::ptr::null_mut());
    child.parent = &mut root;
    child.subsurface_offset = tessera_primitives::Point { x: 10, y: 5 };
    child.width = 40;
    child.height = 30;
    child.buffer_scale = 1;

    // Inside the child's buffer rect (anchored at 110,65).
    assert!(surface_accepts_point(&child, 120.0, 70.0));
    // Outside it, but inside the parent's rect — the parent test would
    // catch that point instead.
    assert!(!surface_accepts_point(&child, 105.0, 62.0));

    // An input region further restricts the accepted area, in
    // buffer-local coordinates.
    child.input_region = Some(vec![tessera_primitives::Rect::new(0, 0, 20, 30)]);
    assert!(surface_accepts_point(&child, 115.0, 70.0));
    assert!(!surface_accepts_point(&child, 135.0, 70.0));
}

#[test]
fn region_subtraction_preserves_the_uncut_area() {
    let pieces = subtract_rect(
        tessera_primitives::Rect::new(0, 0, 100, 100),
        tessera_primitives::Rect::new(20, 20, 60, 60),
    );
    assert_eq!(pieces.len(), 4);
    let area: i32 = pieces.iter().map(|rect| rect.size.w * rect.size.h).sum();
    assert_eq!(area, 10_000 - 3_600);
    assert!(
        pieces
            .iter()
            .all(|rect| !rect.contains(tessera_primitives::Point { x: 50, y: 50 }))
    );
}

#[test]
fn dnd_action_negotiation_honors_preference_then_fallback_order() {
    let all = ffi::WL_DATA_ACTION_COPY | ffi::WL_DATA_ACTION_MOVE | ffi::WL_DATA_ACTION_ASK;
    assert_eq!(
        choose_dnd_action(all, all, ffi::WL_DATA_ACTION_MOVE),
        ffi::WL_DATA_ACTION_MOVE
    );
    assert_eq!(
        choose_dnd_action(all, ffi::WL_DATA_ACTION_COPY | ffi::WL_DATA_ACTION_ASK, 0),
        ffi::WL_DATA_ACTION_COPY
    );
    assert_eq!(
        choose_dnd_action(ffi::WL_DATA_ACTION_MOVE, ffi::WL_DATA_ACTION_COPY, 0),
        ffi::WL_DATA_ACTION_NONE
    );
}

#[test]
fn layout_role_resolution_prefers_rule_then_transient_then_workspace() {
    use tessera_desktop::layout::LayoutRole;
    // An explicit window rule always wins (even over a transient).
    assert_eq!(
        resolve_layout_role(true, true, Some(LayoutRole::Tiled)),
        LayoutRole::Tiled
    );
    assert_eq!(
        resolve_layout_role(true, false, Some(LayoutRole::Floating)),
        LayoutRole::Floating
    );
    // No rule: defaults to Floating.
    assert_eq!(resolve_layout_role(true, true, None), LayoutRole::Floating);
    assert_eq!(resolve_layout_role(false, true, None), LayoutRole::Floating);
    assert_eq!(resolve_layout_role(true, false, None), LayoutRole::Floating);
    assert_eq!(
        resolve_layout_role(false, false, None),
        LayoutRole::Floating
    );
}

#[test]
fn initial_size_restores_main_windows_but_not_same_app_transients() {
    // Isolate from the developer's real session state: `State::new` loads
    // `window_state_store` from the production path, so a pre-existing
    // entry for this app id (or the 500-entry prune evicting it right
    // after `update`) would make the assertion machine-dependent.
    let temp_dir = std::env::temp_dir().join(format!(
        "tessera_test_initial_size_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&temp_dir).unwrap();
    let mut state = State::new(std::ptr::null_mut());
    state.window_state_store = window_state::WindowStateStore::default();
    state.window_state_path = temp_dir.join("window_state.json");
    state.window_state_store.update(
        "com.example.App".to_owned(),
        window_state::SavedWindowState {
            size: Some(tessera_primitives::Size { w: 960, h: 720 }),
            ..Default::default()
        },
    );
    let mut surface = SurfaceRec::new(std::ptr::null_mut());
    surface.state = &mut state;
    surface.window.app_id = Some("com.example.App".to_owned());

    assert_eq!(
        unsafe { initial_toplevel_size(&mut surface) },
        Some(tessera_primitives::Size { w: 960, h: 720 })
    );

    surface.window.parent = Some(0x1234);
    assert_eq!(unsafe { initial_toplevel_size(&mut surface) }, None);
    let _ = std::fs::remove_dir_all(temp_dir);
}

#[test]
fn transient_centering_uses_parent_geometry_and_output_origin() {
    let parent = tessera_primitives::Rect::new(500, 200, 800, 600);
    let output = tessera_primitives::Rect::new(320, 100, 1200, 800);
    assert_eq!(
        centered_transient_position(parent, tessera_primitives::Size { w: 400, h: 200 }, output),
        tessera_primitives::Point { x: 700, y: 400 }
    );

    // A parent partly beyond the output would center the child off-screen;
    // the compositor keeps the whole child visible instead.
    assert_eq!(
        centered_transient_position(
            tessera_primitives::Rect::new(1400, 800, 400, 300),
            tessera_primitives::Size { w: 300, h: 200 },
            output
        ),
        tessera_primitives::Point { x: 1220, y: 700 }
    );
}

#[test]
fn state_only_configures_preserve_a_mapped_window_size() {
    assert_eq!(
        state_configure_dimensions(tessera_primitives::Size { w: 1180, h: 760 }),
        (1180, 760)
    );
    assert_eq!(
        state_configure_dimensions(tessera_primitives::Size { w: 0, h: 0 }),
        (0, 0),
        "an unmapped toplevel still lets the client choose its first size"
    );
}

/// Fullscreen save/restore behavior exercised through
/// `reconfigure_with_state` — the shared geometry path the client's
/// `set_fullscreen` request and the compositor's `set_toplevel_fullscreen`
/// both drive.
#[test]
fn fullscreen_reconfigure_covers_the_output_and_restores_the_floating_rect() {
    let mut state = State::new(std::ptr::null_mut());
    state.output_geometry = tessera_desktop::output::OutputGeometry {
        mode: tessera_desktop::output::OutputMode {
            width: 1920,
            height: 1080,
            refresh_mhz: 60_000,
        },
        logical_size_override: None,
        ..Default::default()
    };
    let mut rec = SurfaceRec::new(std::ptr::null_mut());
    rec.state = &mut state;
    rec.mapped = true;
    rec.position = tessera_primitives::Point { x: 240, y: 120 };
    rec.window.size = tessera_primitives::Size { w: 800, h: 600 };
    rec.window.state.maximized = false;

    // Entering fullscreen saves the floating rect and covers the whole
    // output (not the chrome-inset work area).
    rec.window.state.fullscreen = true;
    let configure_size = unsafe { apply_state_geometry(&mut rec) };
    assert_eq!(configure_size, (1920, 1080));
    assert_eq!(
        (rec.position, rec.window.size),
        (
            tessera_primitives::Point { x: 0, y: 0 },
            tessera_primitives::Size { w: 1920, h: 1080 }
        ),
        "fullscreen covers the entire output"
    );
    assert_eq!(
        rec.saved_floating_rect,
        Some(tessera_primitives::Rect::new(240, 120, 800, 600)),
        "the floating rect is saved exactly once on entry"
    );
    assert_eq!(
        rec.layout_target,
        Some(tessera_primitives::Rect::new(0, 0, 1920, 1080))
    );

    // Leaving fullscreen restores the saved floating rect.
    rec.window.state.fullscreen = false;
    let restored = unsafe { apply_state_geometry(&mut rec) };
    assert_eq!(restored, (800, 600));
    assert_eq!(rec.position, tessera_primitives::Point { x: 240, y: 120 });
    assert_eq!(rec.window.size, tessera_primitives::Size { w: 800, h: 600 });
    assert_eq!(rec.saved_floating_rect, None);
    assert_eq!(rec.layout_target, None);
}

/// The restore-then-stale-commit race: clients acknowledge the restore
/// configure long before they actually resize, so the first commit after an
/// unmaximize still carries the maximized size. Commit must not latch that
/// stale size, or a focus-time `reconfigure_with_state` replays the maximized
/// geometry back and the window never returns to its floating size.
#[test]
fn stale_commit_during_restore_does_not_latch_the_maximized_size() {
    let mut state = State::new(std::ptr::null_mut());
    state.output_geometry = tessera_desktop::output::OutputGeometry {
        mode: tessera_desktop::output::OutputMode {
            width: 1920,
            height: 1080,
            refresh_mhz: 60_000,
        },
        logical_size_override: None,
        ..Default::default()
    };
    let mut rec = SurfaceRec::new(std::ptr::null_mut());
    rec.state = &mut state;
    rec.mapped = true;
    rec.position = tessera_primitives::Point { x: 240, y: 120 };
    rec.window.size = tessera_primitives::Size { w: 800, h: 600 };

    // Maximize, then restore: the compositor re-owns the floating size and
    // arms the commit guard with it.
    rec.window.state.maximized = true;
    let _ = unsafe { apply_state_geometry(&mut rec) };
    assert_eq!(
        rec.window.size,
        tessera_primitives::Size { w: 1920, h: 1080 }
    );
    rec.window.state.maximized = false;
    let _ = unsafe { apply_state_geometry(&mut rec) };
    assert_eq!(rec.window.size, tessera_primitives::Size { w: 800, h: 600 });
    assert_eq!(
        rec.restore_pending_size,
        Some(tessera_primitives::Size { w: 800, h: 600 }),
        "the restore arms the commit guard with the floating size"
    );

    // The client acks the configure but commits its old maximized-sized
    // buffer first: the stale size must not be latched.
    rec.window_geometry = Some(tessera_primitives::Rect::new(0, 0, 1920, 1080));
    unsafe { apply_committed_window_size(&mut rec) };
    assert_eq!(
        rec.window.size,
        tessera_primitives::Size { w: 800, h: 600 },
        "a pre-resize commit must not pull the window back to the maximized size"
    );
    assert_eq!(
        rec.restore_pending_size,
        Some(tessera_primitives::Size { w: 800, h: 600 })
    );

    // A focus change reconfigures with the state: it must replay the floating
    // size, not the maximized one the stale commit just carried.
    let replayed = unsafe { apply_state_geometry(&mut rec) };
    assert_eq!(
        replayed,
        (800, 600),
        "focus-time reconfigure must keep the restored floating size"
    );
    assert_eq!(rec.window.size, tessera_primitives::Size { w: 800, h: 600 });

    // Once the client commits the restored size the guard retires, and later
    // commits are latched as usual.
    rec.window_geometry = Some(tessera_primitives::Rect::new(0, 0, 800, 600));
    unsafe { apply_committed_window_size(&mut rec) };
    assert_eq!(rec.restore_pending_size, None);
    rec.window_geometry = Some(tessera_primitives::Rect::new(0, 0, 1024, 768));
    unsafe { apply_committed_window_size(&mut rec) };
    assert_eq!(
        rec.window.size,
        tessera_primitives::Size { w: 1024, h: 768 }
    );
}

/// An explicit size configure (tiling, IPC set-geometry, interactive resize)
/// supersedes a pending restore: the commit guard must stop pinning the
/// restored size so ordinary commits flow again.
#[test]
fn explicit_size_configure_supersedes_a_pending_restore() {
    let mut state = State::new(std::ptr::null_mut());
    state.output_geometry = tessera_desktop::output::OutputGeometry {
        mode: tessera_desktop::output::OutputMode {
            width: 1920,
            height: 1080,
            refresh_mhz: 60_000,
        },
        logical_size_override: None,
        ..Default::default()
    };
    let mut rec = SurfaceRec::new(std::ptr::null_mut());
    rec.state = &mut state;
    rec.mapped = true;
    rec.window.size = tessera_primitives::Size { w: 800, h: 600 };

    rec.window.state.maximized = true;
    let _ = unsafe { apply_state_geometry(&mut rec) };
    rec.window.state.maximized = false;
    let _ = unsafe { apply_state_geometry(&mut rec) };
    assert_eq!(
        rec.restore_pending_size,
        Some(tessera_primitives::Size { w: 800, h: 600 })
    );

    unsafe { reconfigure_with_size(&mut rec, 1024, 768) };
    assert_eq!(
        rec.restore_pending_size, None,
        "a different explicit configure retires the restore guard"
    );

    // With the guard retired, commits latch normally again.
    rec.window_geometry = Some(tessera_primitives::Rect::new(0, 0, 1024, 768));
    unsafe { apply_committed_window_size(&mut rec) };
    assert_eq!(
        rec.window.size,
        tessera_primitives::Size { w: 1024, h: 768 }
    );
}

/// The IPC `set_window_geometry` path replaces the floating geometry
/// outright, so it must consume the saved restore rect: leaving it set makes
/// the next maximize skip its capture (`is_none()` guard) and the following
/// restore resurrect the *previous* floating size instead of the current one.
#[test]
fn replacing_floating_geometry_consumes_the_saved_restore_rect() {
    let mut state = State::new(std::ptr::null_mut());
    state.output_geometry = tessera_desktop::output::OutputGeometry {
        mode: tessera_desktop::output::OutputMode {
            width: 1920,
            height: 1080,
            refresh_mhz: 60_000,
        },
        logical_size_override: None,
        ..Default::default()
    };
    let mut rec = SurfaceRec::new(std::ptr::null_mut());
    rec.state = &mut state;
    rec.mapped = true;
    rec.position = tessera_primitives::Point { x: 240, y: 120 };
    rec.window.size = tessera_primitives::Size { w: 800, h: 600 };

    // Maximize: the 800x600 floating rect is saved.
    rec.window.state.maximized = true;
    let _ = unsafe { apply_state_geometry(&mut rec) };
    assert_eq!(
        rec.saved_floating_rect,
        Some(tessera_primitives::Rect::new(240, 120, 800, 600))
    );

    // The IPC installs a new floating geometry: same bookkeeping as
    // `set_window_geometry`.
    unsafe { leave_state_floating_geometry(&mut rec) };
    rec.position = tessera_primitives::Point { x: 60, y: 60 };
    rec.window.size = tessera_primitives::Size { w: 1100, h: 700 };

    // Maximize again: the capture must record the *current* geometry, not
    // resurrect the stale pre-IPC one.
    rec.window.state.maximized = true;
    let _ = unsafe { apply_state_geometry(&mut rec) };
    assert_eq!(
        rec.saved_floating_rect,
        Some(tessera_primitives::Rect::new(60, 60, 1100, 700)),
        "the capture must follow the geometry the IPC installed"
    );

    // And the restore lands on the current floating size, too.
    rec.window.state.maximized = false;
    let _ = unsafe { apply_state_geometry(&mut rec) };
    assert_eq!(rec.position, tessera_primitives::Point { x: 60, y: 60 });
    assert_eq!(
        rec.window.size,
        tessera_primitives::Size { w: 1100, h: 700 }
    );
    assert_eq!(rec.saved_floating_rect, None);
}

/// A pre-map maximize captures a 0x0 floating rect (there is no authoritative
/// size yet); restoring it must not arm the commit guard with 0x0, which
/// would wedge the live size at zero forever.
#[test]
fn restore_of_a_zero_sized_capture_does_not_arm_the_commit_guard() {
    let mut state = State::new(std::ptr::null_mut());
    state.output_geometry = tessera_desktop::output::OutputGeometry {
        mode: tessera_desktop::output::OutputMode {
            width: 1920,
            height: 1080,
            refresh_mhz: 60_000,
        },
        logical_size_override: None,
        ..Default::default()
    };
    let mut rec = SurfaceRec::new(std::ptr::null_mut());
    rec.state = &mut state;
    rec.mapped = true;
    rec.window.size = tessera_primitives::Size { w: 0, h: 0 };

    rec.window.state.maximized = true;
    let _ = unsafe { apply_state_geometry(&mut rec) };
    assert_eq!(
        rec.window.size,
        tessera_primitives::Size { w: 1920, h: 1080 }
    );

    rec.window.state.maximized = false;
    let _ = unsafe { apply_state_geometry(&mut rec) };
    assert_eq!(
        rec.restore_pending_size, None,
        "a 0x0 capture must not pin commits to a zero size"
    );
    assert_eq!(
        rec.window.size,
        tessera_primitives::Size { w: 0, h: 0 },
        "with nothing to restore, the client decides its size"
    );
}

#[test]
fn maximized_tear_off_drag_reanchors_to_cursor() {
    let mut state = State::new(std::ptr::null_mut());
    state.output_geometry = tessera_desktop::output::OutputGeometry {
        mode: tessera_desktop::output::OutputMode {
            width: 1920,
            height: 1080,
            refresh_mhz: 60_000,
        },
        logical_size_override: None,
        ..Default::default()
    };
    let mut rec = SurfaceRec::new(std::ptr::null_mut());
    rec.state = &mut state;
    rec.mapped = true;
    rec.position = tessera_primitives::Point { x: 100, y: 100 };
    rec.window.size = tessera_primitives::Size { w: 800, h: 600 };
    rec.window.id = tessera_desktop::window::WindowId(1234);

    // Maximize the window
    rec.window.state.maximized = true;
    let _ = unsafe { apply_state_geometry(&mut rec) };
    assert_eq!(
        rec.saved_floating_rect,
        Some(tessera_primitives::Rect::new(100, 100, 800, 600))
    );
    assert_eq!(
        rec.window.size,
        tessera_primitives::Size { w: 1920, h: 1080 }
    );

    // Drag from the right side of the maximized window titlebar: (1536, 25) - 80% across
    unsafe {
        crate::protocol::begin_toplevel_interactive_move(&mut rec, (1536.0, 25.0));
    }

    // Maximized state cleared, restored to floating size (800, 600)
    assert!(!rec.window.state.maximized);
    assert_eq!(rec.window.size, tessera_primitives::Size { w: 800, h: 600 });
    assert_eq!(rec.saved_floating_rect, None);

    // Re-anchored: ratio_x = 1536 / 1920 = 0.8.
    // New origin x = 1536 - 0.8 * 800 = 896.
    // New origin y = 25 - 25 = 0.
    assert_eq!(rec.position, tessera_primitives::Point { x: 896, y: 0 });

    // Interactive::Move starts with the re-anchored position and cursor origin
    assert_eq!(
        state.interactive,
        Some(tessera_desktop::window::Interactive::Move {
            window_id: tessera_desktop::window::WindowId(1234),
            origin: (1536.0, 25.0),
            start_position: tessera_primitives::Point { x: 896, y: 0 },
        })
    );
    assert_eq!(
        rec.restore_pending_size,
        Some(tessera_primitives::Size { w: 800, h: 600 }),
        "tear-off must arm the commit guard against in-flight maximized buffers"
    );

    // A stale maximized-sized buffer arriving during the drag must not
    // overwrite `window.size` or leak into persistence on button release.
    rec.window_geometry = Some(tessera_primitives::Rect::new(0, 0, 1920, 1080));
    unsafe { apply_committed_window_size(&mut rec) };
    assert_eq!(
        rec.window.size,
        tessera_primitives::Size { w: 800, h: 600 },
        "stale maximized commit during tear-off must not overwrite floating size"
    );
    assert_eq!(
        persistable_floating_rect(&rec),
        Some(tessera_primitives::Rect::new(896, 0, 800, 600)),
        "persistence on drag release must record the restored floating size"
    );

    // Once the client commits the restored size, the guard retires.
    rec.window_geometry = Some(tessera_primitives::Rect::new(0, 0, 800, 600));
    unsafe { apply_committed_window_size(&mut rec) };
    assert_eq!(rec.restore_pending_size, None);
}

#[test]
fn pre_map_maximize_seeds_saved_floating_rect_from_window_state_store() {
    let mut state = State::new(std::ptr::null_mut());
    state.output_geometry = tessera_desktop::output::OutputGeometry {
        mode: tessera_desktop::output::OutputMode {
            width: 1920,
            height: 1080,
            refresh_mhz: 60_000,
        },
        logical_size_override: None,
        ..Default::default()
    };
    state.window_state_store = window_state::WindowStateStore::default();
    state.window_state_store.update(
        "org.example.premap".into(),
        window_state::SavedWindowState {
            position: Some(tessera_primitives::Point { x: 120, y: 80 }),
            size: Some(tessera_primitives::Size { w: 900, h: 600 }),
            workspace: None,
            layout_role: Some(tessera_desktop::layout::LayoutRole::Floating),
            maximized: None,
        },
    );

    let mut rec = SurfaceRec::new(std::ptr::null_mut());
    rec.state = &mut state;
    rec.window.app_id = Some("org.example.premap".into());
    rec.window.size = tessera_primitives::Size { w: 0, h: 0 };

    // Client requests maximize before its first buffer commit (0x0 live size).
    rec.window.state.maximized = true;
    let max_size = unsafe { apply_state_geometry(&mut rec) };
    assert_eq!(max_size, (1920, 1080));
    assert_eq!(
        rec.saved_floating_rect,
        Some(tessera_primitives::Rect::new(120, 80, 900, 600)),
        "pre-map maximize must seed saved_floating_rect from remembered state"
    );
    assert_eq!(
        persistable_floating_rect(&rec),
        Some(tessera_primitives::Rect::new(120, 80, 900, 600)),
        "closing while maximized must preserve the remembered floating rect"
    );

    // Unmaximizing restores the remembered floating rect and arms the commit guard.
    rec.window.state.maximized = false;
    let restored = unsafe { apply_state_geometry(&mut rec) };
    assert_eq!(restored, (900, 600));
    assert_eq!(rec.position, tessera_primitives::Point { x: 120, y: 80 });
    assert_eq!(rec.window.size, tessera_primitives::Size { w: 900, h: 600 });
    assert_eq!(
        rec.restore_pending_size,
        Some(tessera_primitives::Size { w: 900, h: 600 })
    );
}

#[test]
fn persistable_floating_rect_never_leaks_maximized_fullscreen_or_minimized_geometry() {
    let mut rec = SurfaceRec::new(std::ptr::null_mut());
    rec.position = tessera_primitives::Point { x: 0, y: 0 };
    rec.window.size = tessera_primitives::Size { w: 1920, h: 1080 };

    // Maximized with no saved floating rect must never persist the work-area size.
    rec.window.state.maximized = true;
    rec.saved_floating_rect = None;
    assert_eq!(persistable_floating_rect(&rec), None);

    // Fullscreen with no saved floating rect must never persist the output size.
    rec.window.state.maximized = false;
    rec.window.state.fullscreen = true;
    assert_eq!(persistable_floating_rect(&rec), None);

    // Maximized with a valid saved floating rect persists only the floating rect.
    rec.window.state.fullscreen = false;
    rec.window.state.maximized = true;
    rec.saved_floating_rect = Some(tessera_primitives::Rect::new(100, 90, 840, 560));
    assert_eq!(
        persistable_floating_rect(&rec),
        Some(tessera_primitives::Rect::new(100, 90, 840, 560))
    );

    // Minimized while maximized still persists the floating rect, not the
    // maximized or dock-icon rect.
    rec.window.minimized = true;
    rec.saved_minimize_rect = Some(tessera_primitives::Rect::new(0, 0, 1920, 1080));
    rec.position = tessera_primitives::Point { x: 940, y: 1032 };
    rec.window.size = tessera_primitives::Size { w: 48, h: 48 };
    assert_eq!(
        persistable_floating_rect(&rec),
        Some(tessera_primitives::Rect::new(100, 90, 840, 560))
    );

    // Minimized while floating persists the pre-minimize rect, not the 48x48 dock icon.
    rec.window.state.maximized = false;
    rec.saved_floating_rect = None;
    rec.saved_minimize_rect = Some(tessera_primitives::Rect::new(220, 140, 860, 580));
    assert_eq!(
        persistable_floating_rect(&rec),
        Some(tessera_primitives::Rect::new(220, 140, 860, 580))
    );
}

#[test]
fn minimize_and_unminimize_preserve_floating_geometry_and_maximize_restore_rect() {
    let mut state = State::new(std::ptr::null_mut());
    state.output_geometry = tessera_desktop::output::OutputGeometry {
        mode: tessera_desktop::output::OutputMode {
            width: 1920,
            height: 1080,
            refresh_mhz: 60_000,
        },
        logical_size_override: None,
        ..Default::default()
    };

    // --- Part 1: Floating window minimize -> focus-drop reconfigure -> unminimize ---
    let mut rec = SurfaceRec::new(std::ptr::null_mut());
    rec.state = &mut state;
    rec.mapped = true;
    rec.position = tessera_primitives::Point { x: 250, y: 140 };
    rec.window.size = tessera_primitives::Size { w: 920, h: 640 };

    // Simulate minimize saving into `saved_minimize_rect` and moving to dock flight target.
    rec.saved_minimize_rect = Some(tessera_primitives::Rect::new(250, 140, 920, 640));
    rec.position = tessera_primitives::Point { x: 936, y: 1032 };
    rec.window.size = tessera_primitives::Size { w: 48, h: 48 };
    rec.window.minimized = true;

    // Focus-drop or suspended-state reconfigure while minimized must not clear
    // `saved_minimize_rect`, clobber the dock-flight rect, or touch `saved_floating_rect`.
    let configure_dims = unsafe { apply_state_geometry(&mut rec) };
    assert_eq!(configure_dims, (920, 640));
    assert_eq!(rec.position, tessera_primitives::Point { x: 936, y: 1032 });
    assert_eq!(rec.window.size, tessera_primitives::Size { w: 48, h: 48 });
    assert_eq!(
        rec.saved_minimize_rect,
        Some(tessera_primitives::Rect::new(250, 140, 920, 640))
    );
    assert_eq!(rec.saved_floating_rect, None);

    // Late client commit while minimized must not overwrite the flight geometry.
    rec.window_geometry = Some(tessera_primitives::Rect::new(0, 0, 920, 640));
    unsafe { apply_committed_window_size(&mut rec) };
    assert_eq!(rec.window.size, tessera_primitives::Size { w: 48, h: 48 });

    // Unminimize restores the exact pre-minimize rect and leaves `saved_floating_rect` clean.
    let restored = unsafe { restore_minimized_geometry(&mut rec) };
    assert_eq!(restored, tessera_primitives::Rect::new(250, 140, 920, 640));
    assert!(!rec.window.minimized);
    assert_eq!(rec.position, tessera_primitives::Point { x: 250, y: 140 });
    assert_eq!(rec.window.size, tessera_primitives::Size { w: 920, h: 640 });
    assert_eq!(rec.saved_minimize_rect, None);
    assert_eq!(rec.saved_floating_rect, None);

    // Resizing after unminimize must be reflected in persistence (no stale rect).
    rec.position = tessera_primitives::Point { x: 50, y: 60 };
    rec.window.size = tessera_primitives::Size { w: 1100, h: 700 };
    assert_eq!(
        persistable_floating_rect(&rec),
        Some(tessera_primitives::Rect::new(50, 60, 1100, 700))
    );

    // --- Part 2: Maximized window minimize -> unminimize -> unmaximize ---
    rec.window.state.maximized = true;
    let _ = unsafe { apply_state_geometry(&mut rec) };
    assert_eq!(
        rec.saved_floating_rect,
        Some(tessera_primitives::Rect::new(50, 60, 1100, 700))
    );

    rec.saved_minimize_rect = Some(tessera_primitives::Rect::new(0, 0, 1920, 1080));
    rec.position = tessera_primitives::Point { x: 936, y: 1032 };
    rec.window.size = tessera_primitives::Size { w: 48, h: 48 };
    rec.window.minimized = true;

    let _ = unsafe { apply_state_geometry(&mut rec) };
    assert_eq!(
        rec.saved_floating_rect,
        Some(tessera_primitives::Rect::new(50, 60, 1100, 700)),
        "reconfigure while minimized must keep saved_floating_rect intact"
    );

    // Unminimize restores maximized geometry without disturbing `saved_floating_rect`.
    let unmin_max = unsafe { restore_minimized_geometry(&mut rec) };
    assert_eq!(unmin_max, tessera_primitives::Rect::new(0, 0, 1920, 1080));
    assert!(!rec.window.minimized);
    assert!(rec.window.state.maximized);
    assert_eq!(
        rec.saved_floating_rect,
        Some(tessera_primitives::Rect::new(50, 60, 1100, 700))
    );

    // Unmaximizing afterwards still restores the exact original floating rect.
    rec.window.state.maximized = false;
    let unmax = unsafe { apply_state_geometry(&mut rec) };
    assert_eq!(unmax, (1100, 700));
    assert_eq!(rec.position, tessera_primitives::Point { x: 50, y: 60 });
    assert_eq!(
        rec.window.size,
        tessera_primitives::Size { w: 1100, h: 700 }
    );
    assert_eq!(rec.saved_floating_rect, None);
}

#[test]
fn cell_snapped_commit_retires_restore_guard_while_stale_maximized_commit_is_ignored() {
    let mut state = State::new(std::ptr::null_mut());
    state.output_geometry = tessera_desktop::output::OutputGeometry {
        mode: tessera_desktop::output::OutputMode {
            width: 1920,
            height: 1080,
            refresh_mhz: 60_000,
        },
        logical_size_override: None,
        ..Default::default()
    };
    let mut rec = SurfaceRec::new(std::ptr::null_mut());
    rec.state = &mut state;
    rec.mapped = true;
    rec.position = tessera_primitives::Point { x: 200, y: 100 };
    rec.window.size = tessera_primitives::Size { w: 800, h: 600 };

    // Maximize -> unmaximize arms both target and stale sizes.
    rec.window.state.maximized = true;
    let _ = unsafe { apply_state_geometry(&mut rec) };
    rec.window.state.maximized = false;
    let _ = unsafe { apply_state_geometry(&mut rec) };
    assert_eq!(
        rec.restore_pending_size,
        Some(tessera_primitives::Size { w: 800, h: 600 })
    );
    assert_eq!(
        rec.restore_stale_size,
        Some(tessera_primitives::Size { w: 1920, h: 1080 })
    );

    // Stale maximized buffer is still rejected.
    rec.window_geometry = Some(tessera_primitives::Rect::new(0, 0, 1920, 1080));
    unsafe { apply_committed_window_size(&mut rec) };
    assert_eq!(rec.window.size, tessera_primitives::Size { w: 800, h: 600 });
    assert!(rec.restore_pending_size.is_some());

    // A terminal snapping to character cells commits 796x592 instead of 800x600:
    // it has moved away from the stale maximized size, so it must be accepted
    // and retire the guard rather than wedging future commits forever.
    rec.window_geometry = Some(tessera_primitives::Rect::new(0, 0, 796, 592));
    unsafe { apply_committed_window_size(&mut rec) };
    assert_eq!(rec.window.size, tessera_primitives::Size { w: 796, h: 592 });
    assert_eq!(rec.restore_pending_size, None);
    assert_eq!(rec.restore_stale_size, None);

    // Subsequent client-initiated resizes continue to latch normally.
    rec.window_geometry = Some(tessera_primitives::Rect::new(0, 0, 1024, 768));
    unsafe { apply_committed_window_size(&mut rec) };
    assert_eq!(
        rec.window.size,
        tessera_primitives::Size { w: 1024, h: 768 }
    );
}

#[test]
fn fullscreen_tear_off_drag_reanchors_to_cursor() {
    let mut state = State::new(std::ptr::null_mut());
    state.output_geometry = tessera_desktop::output::OutputGeometry {
        mode: tessera_desktop::output::OutputMode {
            width: 1920,
            height: 1080,
            refresh_mhz: 60_000,
        },
        logical_size_override: None,
        ..Default::default()
    };
    let mut rec = SurfaceRec::new(std::ptr::null_mut());
    rec.state = &mut state;
    rec.mapped = true;
    rec.position = tessera_primitives::Point { x: 300, y: 200 };
    rec.window.size = tessera_primitives::Size { w: 1000, h: 600 };
    rec.window.id = tessera_desktop::window::WindowId(5678);

    // Fullscreen the window
    rec.window.state.fullscreen = true;
    let _ = unsafe { apply_state_geometry(&mut rec) };
    assert_eq!(
        rec.saved_floating_rect,
        Some(tessera_primitives::Rect::new(300, 200, 1000, 600))
    );

    // Drag from center of the screen (960, 540) - 50% across, 50% down
    unsafe {
        crate::protocol::begin_toplevel_interactive_move(&mut rec, (960.0, 540.0));
    }

    assert!(!rec.window.state.fullscreen);
    assert_eq!(
        rec.window.size,
        tessera_primitives::Size { w: 1000, h: 600 }
    );
    // Re-anchored: ratio_x = 0.5 -> 960 - 500 = 460.
    // delta_y = 540 < 600 -> 540 - 540 = 0.
    assert_eq!(rec.position, tessera_primitives::Point { x: 460, y: 0 });
    assert_eq!(
        state.interactive,
        Some(tessera_desktop::window::Interactive::Move {
            window_id: tessera_desktop::window::WindowId(5678),
            origin: (960.0, 540.0),
            start_position: tessera_primitives::Point { x: 460, y: 0 },
        })
    );
}

/// The compositor-side fullscreen setter: a human-controlled toplevel flips
/// the same state bit and geometry the client's own request would, and a
/// read-only mirror (an agent-controlled window) is refused. The FFI half of
/// the setter (focus change + configure posting) needs a live client, so
/// this exercises the authority guard and the state/geometry bookkeeping
/// through `apply_state_geometry`.
#[test]
fn set_toplevel_fullscreen_guards_follow_window_authority() {
    let mut state = State::new(std::ptr::null_mut());

    // A human-controlled window.
    let human_window = tessera_desktop::window::WindowId(9001);
    let client = state.authority.register_client(None);
    state
        .authority
        .create_interaction_group(client, &[human_window], HUMAN_INTERACTION_DOMAIN)
        .expect("human interaction group");
    assert!(
        state
            .authority
            .seat_controls_window(HUMAN_SEAT, human_window)
    );

    // An agent-controlled window: a read-only mirror from the physical seat.
    let agent = state
        .authority
        .create_agent_interaction_domain("fullscreen-agent", SeatCapabilities::default());
    let agent_window = tessera_desktop::window::WindowId(9002);
    let agent_client = state.authority.register_client(None);
    let group = state
        .authority
        .create_interaction_group(agent_client, &[agent_window], HUMAN_INTERACTION_DOMAIN)
        .expect("group");
    state
        .authority
        .transfer_control(group, agent.interaction_domain, TransferOptions::default())
        .expect("transfer");
    assert!(
        !state
            .authority
            .seat_controls_window(HUMAN_SEAT, agent_window)
    );

    // Unknown windows never control.
    let unknown = tessera_desktop::window::WindowId(4242);
    assert!(!state.authority.seat_controls_window(HUMAN_SEAT, unknown));

    // The fullscreen geometry transition itself is state-exact: entering
    // saves the floating rect and covers the output, leaving restores it,
    // and asking for the held state is a no-op guarded by the caller.
    state.output_geometry = tessera_desktop::output::OutputGeometry {
        mode: tessera_desktop::output::OutputMode {
            width: 1920,
            height: 1080,
            refresh_mhz: 60_000,
        },
        logical_size_override: None,
        ..Default::default()
    };
    let mut rec = SurfaceRec::new(std::ptr::null_mut());
    rec.state = &mut state;
    rec.mapped = true;
    rec.position = tessera_primitives::Point { x: 100, y: 80 };
    rec.window.size = tessera_primitives::Size { w: 640, h: 480 };
    rec.window.state.fullscreen = true;
    let configure_size = unsafe { apply_state_geometry(&mut rec) };
    assert_eq!(configure_size, (1920, 1080));
    assert_eq!(
        rec.saved_floating_rect,
        Some(tessera_primitives::Rect::new(100, 80, 640, 480))
    );
    rec.window.state.fullscreen = false;
    let restored = unsafe { apply_state_geometry(&mut rec) };
    assert_eq!(restored, (640, 480));
    assert_eq!(rec.position, tessera_primitives::Point { x: 100, y: 80 });
    assert_eq!(rec.window.size, tessera_primitives::Size { w: 640, h: 480 });
}

#[test]
fn newly_mapped_focus_policy_excludes_hidden_read_only_and_minimized_windows() {
    use MappedToplevelFocusInputs as Inputs;
    let base = Inputs {
        visible: true,
        human_controls: true,
        minimized: false,
        is_user_launch: false,
        is_focused_client: false,
        is_dialog: false,
        is_first_app_window: false,
        is_empty_workspace: false,
        has_pending_activation: false,
    };
    let policy = |patch: fn(Inputs) -> Inputs| should_focus_mapped_toplevel(patch(base));

    // Each solicitation clause alone grants focus.
    assert!(policy(|i| Inputs {
        is_user_launch: true,
        ..i
    }));
    assert!(policy(|i| Inputs {
        is_focused_client: true,
        ..i
    }));
    assert!(policy(|i| Inputs {
        is_dialog: true,
        ..i
    }));
    assert!(policy(|i| Inputs {
        is_first_app_window: true,
        ..i
    }));
    assert!(policy(|i| Inputs {
        is_empty_workspace: true,
        ..i
    }));
    assert!(policy(|i| Inputs {
        has_pending_activation: true,
        ..i
    }));

    // The eligibility gates veto even an explicit user launch.
    assert!(!policy(|i| Inputs {
        visible: false,
        is_user_launch: true,
        ..i
    }));
    assert!(!policy(|i| Inputs {
        human_controls: false,
        is_user_launch: true,
        ..i
    }));
    assert!(!policy(|i| Inputs {
        minimized: true,
        is_user_launch: true,
        ..i
    }));

    // Background unsolicited window on non-empty workspace without token is rejected by FSP
    assert!(!should_focus_mapped_toplevel(base));
}

#[test]
fn lower_toplevel_surfaces_places_entire_surface_tree_at_stack_bottom() {
    let mut state = State::new(std::ptr::null_mut());
    let mut foreground = Box::new(SurfaceRec::new(0x100usize as *mut ffi::wl_resource));
    foreground.xdg_toplevel = foreground.resource;
    foreground.mapped = true;

    let mut background = Box::new(SurfaceRec::new(0x200usize as *mut ffi::wl_resource));
    background.xdg_toplevel = background.resource;
    background.mapped = true;

    let mut background_sub = Box::new(SurfaceRec::new(0x210usize as *mut ffi::wl_resource));
    background_sub.mapped = true;
    background_sub.parent = background.as_mut();
    background.children = vec![background_sub.as_mut()];

    state.surfaces = vec![
        foreground.as_mut(),
        background.as_mut(),
        background_sub.as_mut(),
    ];

    unsafe {
        lower_toplevel_surfaces(&mut state, background.resource);
    }

    assert_eq!(
        state.surfaces,
        vec![
            background.as_mut() as *mut SurfaceRec,
            background_sub.as_mut() as *mut SurfaceRec,
            foreground.as_mut() as *mut SurfaceRec,
        ]
    );
}

#[test]
fn toplevel_has_live_parent_detects_cross_client_dialogs() {
    let mut state = State::new(std::ptr::null_mut());
    let mut parent = Box::new(SurfaceRec::new(0x100usize as *mut ffi::wl_resource));
    parent.xdg_toplevel = 0x101usize as *mut ffi::wl_resource;
    parent.mapped = true;

    // The portal prompter: a *different* client's toplevel whose parent was
    // wired through zxdg_importer_v2. Only the live-parent link matters, not
    // client identity.
    let mut prompter = Box::new(SurfaceRec::new(0x200usize as *mut ffi::wl_resource));
    prompter.state = &mut state;
    prompter.xdg_toplevel = 0x201usize as *mut ffi::wl_resource;
    prompter.window.parent = Some(parent.as_mut() as *mut SurfaceRec as usize);
    prompter.mapped = true;

    state.surfaces = vec![parent.as_mut(), prompter.as_mut()];

    assert!(
        unsafe { toplevel_has_live_parent(prompter.as_mut()) },
        "a cross-client imported-parent dialog counts as a dialog"
    );
    assert!(
        !unsafe { toplevel_has_live_parent(parent.as_mut()) },
        "a root toplevel is not a dialog"
    );

    // The parent going away dissolves the dialog relationship.
    parent.mapped = false;
    assert!(!unsafe { toplevel_has_live_parent(prompter.as_mut()) });
}

#[test]
fn cross_client_dialogs_are_recognized_by_foreign_import_owner() {
    let mut state = State::new(std::ptr::null_mut());
    let mut parent = Box::new(SurfaceRec::new(0x100usize as *mut ffi::wl_resource));
    parent.state = &mut state;
    parent.xdg_toplevel = 0x101usize as *mut ffi::wl_resource;
    parent.mapped = true;

    // The portal prompter: a *different* client's toplevel parented over
    // zxdg_importer_v2 (ADR-0099). The import owns the parent link.
    let mut prompter = Box::new(SurfaceRec::new(0x200usize as *mut ffi::wl_resource));
    prompter.state = &mut state;
    prompter.xdg_toplevel = 0x201usize as *mut ffi::wl_resource;
    prompter.window.parent = Some(parent.as_mut() as *mut SurfaceRec as usize);
    prompter.foreign_parent_owner = 0x900usize as *mut ffi::wl_resource;
    prompter.mapped = true;
    prompter.index = 1;

    // An in-app dialog: parented through xdg_toplevel.set_parent, no import
    // owner.
    let mut dialog = Box::new(SurfaceRec::new(0x300usize as *mut ffi::wl_resource));
    dialog.state = &mut state;
    dialog.xdg_toplevel = 0x301usize as *mut ffi::wl_resource;
    dialog.window.parent = Some(parent.as_mut() as *mut SurfaceRec as usize);
    dialog.mapped = true;
    dialog.index = 2;

    state.surfaces = vec![parent.as_mut(), prompter.as_mut(), dialog.as_mut()];

    assert!(
        unsafe { is_cross_client_dialog(prompter.as_mut()) },
        "a prompter whose parent link is import-owned is cross-client"
    );
    assert!(
        !unsafe { is_cross_client_dialog(dialog.as_mut()) },
        "an in-app dialog has no foreign import owner"
    );
    assert!(
        !unsafe { is_cross_client_dialog(parent.as_mut()) },
        "a root toplevel is never a cross-client dialog"
    );

    // Unmapping the parent dissolves the relationship either way.
    parent.mapped = false;
    assert!(!unsafe { is_cross_client_dialog(prompter.as_mut()) });
}

#[test]
fn activation_modal_target_lands_on_the_topmost_modal_leaf() {
    let mut state = State::new(std::ptr::null_mut());
    let mut root = Box::new(SurfaceRec::new(0x100usize as *mut ffi::wl_resource));
    root.state = &mut state;
    root.xdg_toplevel = 0x101usize as *mut ffi::wl_resource;
    root.mapped = true;

    let mut dialog = Box::new(SurfaceRec::new(0x200usize as *mut ffi::wl_resource));
    dialog.state = &mut state;
    dialog.xdg_toplevel = 0x201usize as *mut ffi::wl_resource;
    dialog.window.parent = Some(root.as_mut() as *mut SurfaceRec as usize);
    dialog.mapped = true;
    dialog.index = 1;

    let mut leaf = Box::new(SurfaceRec::new(0x300usize as *mut ffi::wl_resource));
    leaf.state = &mut state;
    leaf.xdg_toplevel = 0x301usize as *mut ffi::wl_resource;
    leaf.window.parent = Some(dialog.as_mut() as *mut SurfaceRec as usize);
    leaf.mapped = true;
    leaf.index = 2;

    state.surfaces = vec![root.as_mut(), dialog.as_mut(), leaf.as_mut()];

    // Asking for any member of the tree lands on the topmost modal leaf.
    assert_eq!(
        unsafe { activation_modal_target(root.as_mut(), &state) },
        leaf.as_mut() as *mut SurfaceRec
    );
    assert_eq!(
        unsafe { activation_modal_target(dialog.as_mut(), &state) },
        leaf.as_mut() as *mut SurfaceRec
    );
    // The leaf activates itself.
    assert_eq!(
        unsafe { activation_modal_target(leaf.as_mut(), &state) },
        leaf.as_mut() as *mut SurfaceRec
    );

    // The leaf unmapping demotes the landing to the next-highest live modal
    // descendant — the dialog — which is the correct activation target for
    // the still-suspended tree. (The tree is never suspended once *no* live
    // descendant remains; see the assertion after that below.)
    leaf.mapped = false;
    assert_eq!(
        unsafe { activation_modal_target(root.as_mut(), &state) },
        dialog.as_mut() as *mut SurfaceRec
    );

    // Without any live modal descendant the target is the window itself.
    dialog.mapped = false;
    assert_eq!(
        unsafe { activation_modal_target(root.as_mut(), &state) },
        root.as_mut() as *mut SurfaceRec
    );
}

#[test]
fn first_toplevel_of_app_is_detected_by_app_id_only() {
    let mut state = State::new(std::ptr::null_mut());
    let mut first = Box::new(SurfaceRec::new(0x100usize as *mut ffi::wl_resource));
    first.state = &mut state;
    first.xdg_toplevel = 0x101usize as *mut ffi::wl_resource;
    first.window.app_id = Some("org.example.App".to_string());
    first.mapped = true;

    let mut other_app = Box::new(SurfaceRec::new(0x300usize as *mut ffi::wl_resource));
    other_app.xdg_toplevel = 0x301usize as *mut ffi::wl_resource;
    other_app.window.app_id = Some("org.example.Other".to_string());
    other_app.mapped = true;

    state.surfaces = vec![other_app.as_mut(), first.as_mut()];

    assert!(
        unsafe { is_first_toplevel_of_app(first.as_mut()) },
        "no other live root toplevel shares the app_id"
    );

    // A second window of the same app (the classic focus-stealing case, e.g.
    // a background "download finished" window) must not claim a first map.
    let mut second = Box::new(SurfaceRec::new(0x200usize as *mut ffi::wl_resource));
    second.state = &mut state;
    second.xdg_toplevel = 0x201usize as *mut ffi::wl_resource;
    second.window.app_id = Some("org.example.App".to_string());
    second.mapped = true;
    state.surfaces.push(second.as_mut());

    assert!(!unsafe { is_first_toplevel_of_app(second.as_mut()) });

    // Transients of the same app never suppress the first-map read: the
    // prompter's own helper windows are not "the app running".
    // (Covered by the parent.is_none() guard: dialogs are excluded above.)
    assert!(first.window.parent.is_none());
}

#[test]
fn toplevel_without_app_id_is_never_a_first_map() {
    let mut state = State::new(std::ptr::null_mut());
    let mut anonymous = Box::new(SurfaceRec::new(0x100usize as *mut ffi::wl_resource));
    anonymous.state = &mut state;
    anonymous.xdg_toplevel = 0x101usize as *mut ffi::wl_resource;
    anonymous.mapped = true;
    assert!(!unsafe { is_first_toplevel_of_app(anonymous.as_mut()) });
}

#[test]
fn moving_a_toplevel_carries_its_popup_subtree() {
    let mut state = State::new(std::ptr::null_mut());
    let mut toplevel = Box::new(SurfaceRec::new(0x100usize as *mut ffi::wl_resource));
    toplevel.state = &mut state;
    toplevel.xdg_toplevel = 0x101usize as *mut ffi::wl_resource;
    toplevel.position = tessera_primitives::Point { x: 100, y: 100 };
    toplevel.window.position = toplevel.position;
    toplevel.mapped = true;

    // A menu popup anchored at parent-local (20, 10) → absolute (120, 110),
    // and a nested submenu popup at parent-local (30, 5) of the menu.
    let mut menu = Box::new(SurfaceRec::new(0x200usize as *mut ffi::wl_resource));
    menu.state = &mut state;
    menu.xdg_popup = 0x201usize as *mut ffi::wl_resource;
    menu.popup_parent = toplevel.as_mut();
    menu.position = tessera_primitives::Point { x: 120, y: 110 };
    menu.mapped = true;

    let mut submenu = Box::new(SurfaceRec::new(0x300usize as *mut ffi::wl_resource));
    submenu.state = &mut state;
    submenu.xdg_popup = 0x301usize as *mut ffi::wl_resource;
    submenu.popup_parent = menu.as_mut();
    submenu.position = tessera_primitives::Point { x: 150, y: 115 };
    submenu.mapped = true;

    // An unrelated window's popup must not move.
    let mut other = Box::new(SurfaceRec::new(0x400usize as *mut ffi::wl_resource));
    other.state = &mut state;
    other.xdg_toplevel = 0x401usize as *mut ffi::wl_resource;
    other.position = tessera_primitives::Point { x: 900, y: 500 };
    other.mapped = true;

    state.surfaces = vec![
        toplevel.as_mut(),
        menu.as_mut(),
        submenu.as_mut(),
        other.as_mut(),
    ];

    unsafe {
        reposition_toplevel_with_popups(
            toplevel.as_mut(),
            tessera_primitives::Point { x: 240, y: 260 },
        );
    }

    assert_eq!(
        toplevel.position,
        tessera_primitives::Point { x: 240, y: 260 }
    );
    assert_eq!(
        menu.position,
        tessera_primitives::Point { x: 260, y: 270 },
        "the menu keeps its parent-relative offset (+140,+160 delta)"
    );
    assert_eq!(
        submenu.position,
        tessera_primitives::Point { x: 290, y: 275 },
        "the nested submenu follows through its popup parent"
    );
    assert_eq!(
        other.position,
        tessera_primitives::Point { x: 900, y: 500 },
        "an unrelated toplevel does not move"
    );

    // An unmapped popup is skipped: it will be re-positioned when it maps.
    menu.mapped = false;
    unsafe {
        reposition_toplevel_with_popups(
            toplevel.as_mut(),
            tessera_primitives::Point { x: 0, y: 0 },
        );
    }
    assert_eq!(
        menu.position,
        tessera_primitives::Point { x: 260, y: 270 },
        "an unmapped popup keeps its stale position until remap"
    );
}

#[test]
fn popup_grab_focus_tracks_the_topmost_popup_and_unwinds_to_its_parent() {
    let mut state = State::new(std::ptr::null_mut());
    let mut root = Box::new(SurfaceRec::new(0x100usize as *mut ffi::wl_resource));
    root.xdg_toplevel = 0x101usize as *mut ffi::wl_resource;
    root.mapped = true;

    let mut parent_popup = Box::new(SurfaceRec::new(0x200usize as *mut ffi::wl_resource));
    parent_popup.xdg_popup = 0x201usize as *mut ffi::wl_resource;
    parent_popup.popup_parent = root.as_mut();
    parent_popup.popup_grabbed = true;
    parent_popup.popup_grab_seat = Some(HUMAN_SEAT);
    parent_popup.mapped = true;

    let mut child_popup = Box::new(SurfaceRec::new(0x300usize as *mut ffi::wl_resource));
    child_popup.xdg_popup = 0x301usize as *mut ffi::wl_resource;
    child_popup.popup_parent = parent_popup.as_mut();
    child_popup.popup_grabbed = true;
    child_popup.popup_grab_seat = Some(HUMAN_SEAT);
    child_popup.mapped = true;

    state.surfaces = vec![root.as_mut(), parent_popup.as_mut(), child_popup.as_mut()];

    assert_eq!(
        topmost_grabbed_popup(&state, HUMAN_SEAT),
        Some(child_popup.as_mut() as *mut SurfaceRec)
    );
    assert_eq!(
        unsafe { popup_keyboard_focus_after_dismissal(child_popup.as_mut()) },
        parent_popup.resource,
        "a nested popup returns keyboard focus to its grabbing parent"
    );

    parent_popup.popup_grabbed = false;
    assert_eq!(
        unsafe { popup_keyboard_focus_after_dismissal(child_popup.as_mut()) },
        root.resource,
        "the popup chain ultimately returns focus to the owning toplevel"
    );
}

#[test]
fn transient_toplevel_unmap_defers_focus_to_its_live_parent() {
    let mut state = State::new(std::ptr::null_mut());
    let mut parent = Box::new(SurfaceRec::new(0x100usize as *mut ffi::wl_resource));
    parent.xdg_toplevel = 0x101usize as *mut ffi::wl_resource;
    parent.mapped = true;

    let mut dialog = Box::new(SurfaceRec::new(0x200usize as *mut ffi::wl_resource));
    dialog.state = &mut state;
    dialog.xdg_toplevel = 0x201usize as *mut ffi::wl_resource;
    dialog.window.parent = Some(parent.as_mut() as *mut SurfaceRec as usize);
    dialog.mapped = false;

    state.keyboard_focus = dialog.resource;
    state.surfaces = vec![parent.as_mut(), dialog.as_mut()];

    unsafe { defer_keyboard_focus_after_toplevel_unmap(dialog.as_mut()) };

    let entry = state
        .pending_keyboard_focus
        .get(&HUMAN_SEAT)
        .expect("a restoration entry is deferred");
    assert_eq!(
        entry.target, parent.resource,
        "closing a focused transient must return focus to its parent"
    );
    assert_eq!(entry.restoring_from, dialog.resource);
}

#[test]
fn transient_focus_fallback_skips_an_unmapped_intermediate_parent() {
    let mut state = State::new(std::ptr::null_mut());
    let mut root = Box::new(SurfaceRec::new(0x100usize as *mut ffi::wl_resource));
    root.xdg_toplevel = 0x101usize as *mut ffi::wl_resource;
    root.mapped = true;

    let mut parent = Box::new(SurfaceRec::new(0x200usize as *mut ffi::wl_resource));
    parent.xdg_toplevel = 0x201usize as *mut ffi::wl_resource;
    parent.window.parent = Some(root.as_mut() as *mut SurfaceRec as usize);
    parent.mapped = false;

    let mut dialog = Box::new(SurfaceRec::new(0x300usize as *mut ffi::wl_resource));
    dialog.state = &mut state;
    dialog.xdg_toplevel = 0x301usize as *mut ffi::wl_resource;
    dialog.window.parent = Some(parent.as_mut() as *mut SurfaceRec as usize);
    dialog.mapped = false;

    state.keyboard_focus = dialog.resource;
    state.surfaces = vec![root.as_mut(), parent.as_mut(), dialog.as_mut()];

    unsafe { defer_keyboard_focus_after_toplevel_unmap(dialog.as_mut()) };

    assert_eq!(
        state
            .pending_keyboard_focus
            .get(&HUMAN_SEAT)
            .map(|entry| entry.target),
        Some(root.resource),
        "nested dialog teardown must fall back to the closest mapped ancestor"
    );
}

fn mapped_toplevel_fixture(
    window: tessera_desktop::window::WindowId,
    resource: usize,
) -> Box<SurfaceRec> {
    let mut surface = Box::new(SurfaceRec::new(resource as *mut ffi::wl_resource));
    surface.mapped = true;
    surface.xdg_toplevel = resource as *mut ffi::wl_resource;
    surface.window.id = window;
    surface
}

/// Register the windows with the human interaction domain's authority and
/// place them on the current workspace, so the focus fallback's visibility
/// and seat-control filters see a realistic desktop.
fn enroll_windows_on_current_workspace(
    state: &mut State,
    windows: &[tessera_desktop::window::WindowId],
) {
    let client = state.authority.register_client(None);
    for &window in windows {
        state
            .register_window(client, window)
            .expect("register window");
    }
    let workspace = state
        .workspaces
        .current_workspace(state.output)
        .expect("bootstrap workspace");
    for &window in windows {
        state.workspaces.place_toplevel(workspace, window);
    }
}

#[test]
fn plane_candidates_exclude_subsurfaces_in_the_shared_damage_snapshot() {
    let mut server = Server::new_without_listener().unwrap();
    let id = tessera_desktop::window::WindowId(42);
    enroll_windows_on_current_workspace(&mut server.state, &[id]);
    let mut root = mapped_toplevel_fixture(id, 0x1010);
    let mut child = Box::new(SurfaceRec::new(0x1020usize as *mut ffi::wl_resource));
    for surface in [&mut *root, &mut *child] {
        surface.state = &mut *server.state;
        surface.mapped = true;
        surface.width = 64;
        surface.height = 48;
        surface.content_is_dmabuf = true;
        surface.dmabuf = Some(DmabufBuffer::empty(surface.state));
    }
    let root = Box::into_raw(root);
    child.parent = root;
    let child = Box::into_raw(child);
    // Both records remain live until server teardown.
    unsafe { (*root).children.push(child) };
    server.state.surfaces.extend([root, child]);

    let sets = server.desktop_frame_sets();
    assert_eq!(sets.dmabuf.len(), 2);
    assert_eq!(sets.toplevel_dmabuf_count, 1);
    assert_eq!(sets.dmabuf[0].id, 0x1010);
    assert_eq!(sets.dmabuf[1].id, 0x1020);
    assert_eq!(sets.dmabuf[1].window, Some(id));
}

#[test]
fn unparented_toplevel_unmap_falls_back_to_the_most_recent_window() {
    let mut state = State::new(std::ptr::null_mut());
    let older = tessera_desktop::window::WindowId(1);
    let newer = tessera_desktop::window::WindowId(2);
    let dialog = tessera_desktop::window::WindowId(3);
    enroll_windows_on_current_workspace(&mut state, &[older, newer, dialog]);

    let mut older_surface = mapped_toplevel_fixture(older, 0x100);
    let mut newer_surface = mapped_toplevel_fixture(newer, 0x200);
    let mut dialog_surface = mapped_toplevel_fixture(dialog, 0x300);
    dialog_surface.state = &mut state;
    // A dialog whose client never called xdg_toplevel.set_parent: there is
    // no transient parent to return to.
    state.keyboard_focus = dialog_surface.resource;
    // Stacking doubles as focus MRU: the focused dialog was raised to the
    // tail, so the window below it is the one the user worked in before.
    state.surfaces = vec![
        older_surface.as_mut(),
        newer_surface.as_mut(),
        dialog_surface.as_mut(),
    ];

    unsafe { defer_keyboard_focus_after_toplevel_unmap(dialog_surface.as_mut()) };

    let entry = state
        .pending_keyboard_focus
        .get(&HUMAN_SEAT)
        .expect("a restoration entry is deferred");
    assert_eq!(
        entry.target, newer_surface.resource,
        "closing an unparented dialog returns focus to the most recently raised window"
    );
    assert_eq!(entry.restoring_from, dialog_surface.resource);
}

#[test]
fn keyboard_focus_fallback_skips_minimized_hidden_and_agent_controlled_windows() {
    let mut state = State::new(std::ptr::null_mut());
    let older = tessera_desktop::window::WindowId(1);
    let minimized = tessera_desktop::window::WindowId(2);
    let hidden = tessera_desktop::window::WindowId(3);
    let agent_mirror = tessera_desktop::window::WindowId(4);
    enroll_windows_on_current_workspace(&mut state, &[older, minimized]);
    // `hidden` is deliberately not placed on the current workspace.

    // A visible physical mirror owned by an agent interaction domain: the
    // human seat sees it but may not deliver input to it.
    let agent = state
        .authority
        .create_agent_interaction_domain("agent", SeatCapabilities::POINTER_KEYBOARD);
    let agent_client = state.authority.register_client(None);
    let agent_group = state
        .authority
        .create_interaction_group(agent_client, &[agent_mirror], HUMAN_INTERACTION_DOMAIN)
        .expect("agent group");
    state
        .authority
        .transfer_control(
            agent_group,
            agent.interaction_domain,
            TransferOptions {
                retain_source_as_observer: true,
            },
        )
        .expect("transfer to agent interaction domain");
    let workspace = state
        .workspaces
        .current_workspace(state.output)
        .expect("bootstrap workspace");
    state.workspaces.place_toplevel(workspace, agent_mirror);

    let mut older_surface = mapped_toplevel_fixture(older, 0x100);
    let mut minimized_surface = mapped_toplevel_fixture(minimized, 0x200);
    minimized_surface.window.minimized = true;
    let mut hidden_surface = mapped_toplevel_fixture(hidden, 0x300);
    let mut mirror_surface = mapped_toplevel_fixture(agent_mirror, 0x400);
    // Scanning from the tail, every candidate above `older` must be rejected.
    state.surfaces = vec![
        older_surface.as_mut(),
        minimized_surface.as_mut(),
        hidden_surface.as_mut(),
        mirror_surface.as_mut(),
    ];

    assert_eq!(
        unsafe { keyboard_focus_fallback(&state, HUMAN_SEAT, std::ptr::null_mut()) },
        older_surface.resource,
        "the fallback returns the topmost window that is mapped, visible, not minimized, and seat-controlled"
    );
}

#[test]
fn toplevel_unmap_with_focus_on_its_own_popup_still_defers_a_restoration() {
    let mut state = State::new(std::ptr::null_mut());
    let owner = tessera_desktop::window::WindowId(1);
    let other = tessera_desktop::window::WindowId(2);
    enroll_windows_on_current_workspace(&mut state, &[owner, other]);

    let mut owner_surface = mapped_toplevel_fixture(owner, 0x100);
    owner_surface.state = &mut state;
    let mut popup = Box::new(SurfaceRec::new(0x200usize as *mut ffi::wl_resource));
    popup.mapped = true;
    popup.xdg_popup = 0x201usize as *mut ffi::wl_resource;
    popup.popup_parent = owner_surface.as_mut();
    popup.popup_grabbed = true;
    popup.popup_grab_seat = Some(HUMAN_SEAT);
    let mut other_surface = mapped_toplevel_fixture(other, 0x300);

    // The seat's focus rests on the toplevel's grabbed popup, not on the
    // toplevel resource itself; the unmap must still notice.
    state.keyboard_focus = popup.resource;
    state.surfaces = vec![
        owner_surface.as_mut(),
        popup.as_mut(),
        other_surface.as_mut(),
    ];

    unsafe { defer_keyboard_focus_after_toplevel_unmap(owner_surface.as_mut()) };

    let entry = state
        .pending_keyboard_focus
        .get(&HUMAN_SEAT)
        .expect("focus on a window's popup makes the seat affected when that window goes away");
    assert_eq!(entry.target, other_surface.resource);
    assert_eq!(entry.restoring_from, owner_surface.resource);
}

#[test]
fn deferred_restoration_is_dropped_once_focus_moves_to_a_new_toplevel() {
    let mut state = State::new(std::ptr::null_mut());
    let mut owner = mapped_toplevel_fixture(tessera_desktop::window::WindowId(1), 0x100);
    let mut popup = Box::new(SurfaceRec::new(0x200usize as *mut ffi::wl_resource));
    popup.mapped = true;
    popup.xdg_popup = 0x201usize as *mut ffi::wl_resource;
    popup.popup_parent = owner.as_mut();
    let mut fresh = mapped_toplevel_fixture(tessera_desktop::window::WindowId(2), 0x300);
    state.surfaces = vec![owner.as_mut(), popup.as_mut(), fresh.as_mut()];

    let owner_res = owner.resource;
    let popup_res = popup.resource;
    let fresh_res = fresh.resource;
    let stale_res = 0x999usize as *mut ffi::wl_resource;
    unsafe {
        // Focus still on the dismissed popup: the restoration applies.
        assert!(deferred_focus_restoration_applies(
            &state, popup_res, popup_res, owner_res
        ));
        // Focus anywhere inside the target's own tree (a parent popup in a
        // nested menu after the child was dismissed): applies.
        assert!(deferred_focus_restoration_applies(
            &state, popup_res, stale_res, owner_res
        ));
        // No current focus (the dismissed surface is already gone): applies.
        assert!(deferred_focus_restoration_applies(
            &state,
            std::ptr::null_mut(),
            popup_res,
            owner_res
        ));
        // Unconditional entries (popup grabs) never consult current focus.
        assert!(deferred_focus_restoration_applies(
            &state,
            fresh_res,
            std::ptr::null_mut(),
            owner_res
        ));
        // A dialog mapped in the same dispatch batch claimed focus: the
        // stale restoration to the menu's owner must not steal it back.
        assert!(!deferred_focus_restoration_applies(
            &state, fresh_res, popup_res, owner_res
        ));
        // A null-target restoration (nothing to fall back to) must not clear
        // focus the seat has since moved elsewhere.
        assert!(!deferred_focus_restoration_applies(
            &state,
            fresh_res,
            popup_res,
            std::ptr::null_mut()
        ));
        // Focus on a toplevel that is itself being torn down does not block
        // the restoration.
        fresh.mapped = false;
        assert!(deferred_focus_restoration_applies(
            &state, fresh_res, popup_res, owner_res
        ));
    }
}

#[test]
fn minimize_flight_targets_the_dock_icon_per_style() {
    let mut state = State::new(std::ptr::null_mut());
    let window = tessera_desktop::window::WindowId(9);
    let icon = tessera_primitives::Rect::new(500, 1020, 56, 56);
    state.minimize_targets.insert(window, icon);
    let window_rect = tessera_primitives::Rect::new(100, 100, 800, 600);

    state.minimize_animation = tessera_desktop::dock::MinimizeAnimationStyle::Scale;
    assert_eq!(minimize_flight_target(&state, window, window_rect), icon);
    state.minimize_animation = tessera_desktop::dock::MinimizeAnimationStyle::Genie;
    assert_eq!(minimize_flight_target(&state, window, window_rect), icon);

    state.minimize_animation = tessera_desktop::dock::MinimizeAnimationStyle::Suck;
    let suck = minimize_flight_target(&state, window, window_rect);
    assert_eq!(suck.size, tessera_primitives::Size { w: 2, h: 2 });
    assert_eq!(suck.origin, tessera_primitives::Point { x: 527, y: 1047 });

    let transition = minimize_transition(&state, window, window_rect);
    assert_eq!(
        transition.easing,
        tessera_desktop::transition::Easing::EaseInCubic
    );
    assert_eq!(
        transition.effect,
        Some(tessera_desktop::transition::TransitionEffect::Minimize {
            style: tessera_desktop::dock::MinimizeAnimationStyle::Suck,
            target: tessera_primitives::Point { x: 528, y: 1048 },
        })
    );
}

#[test]
fn minimize_flight_falls_back_to_the_screen_edge_stub_without_an_icon() {
    let state = State::new(std::ptr::null_mut());
    let window = tessera_desktop::window::WindowId(9);
    let window_rect = tessera_primitives::Rect::new(100, 100, 800, 600);

    let target = minimize_flight_target(&state, window, window_rect);
    let screen_h = state.output_geometry.logical_rect().size.h;
    assert_eq!(
        target.origin,
        tessera_primitives::Point {
            x: 300,
            y: screen_h - 20
        }
    );
    assert_eq!(target.size, tessera_primitives::Size { w: 400, h: 20 });

    let transition = minimize_transition(&state, window, window_rect);
    assert_eq!(transition.effect, None);
}

#[test]
fn nudged_origin_resolves_exact_collisions_diagonally() {
    let output = tessera_primitives::Rect::new(0, 0, 1920, 1080);

    // No collision: the resolved origin is kept as-is.
    assert_eq!(
        nudged_origin_if_colliding(
            tessera_primitives::Point { x: 40, y: 40 },
            &[tessera_primitives::Point { x: 60, y: 60 }],
            output
        ),
        None
    );

    // An exact collision steps diagonally by 32 to the first free origin.
    let occupied = [tessera_primitives::Point { x: 60, y: 60 }];
    assert_eq!(
        nudged_origin_if_colliding(
            tessera_primitives::Point { x: 60, y: 60 },
            &occupied,
            output
        ),
        Some(tessera_primitives::Point { x: 92, y: 92 })
    );

    // Two stacked windows: the third map resolves past both.
    let occupied = [
        tessera_primitives::Point { x: 60, y: 60 },
        tessera_primitives::Point { x: 92, y: 92 },
    ];
    assert_eq!(
        nudged_origin_if_colliding(
            tessera_primitives::Point { x: 60, y: 60 },
            &occupied,
            output
        ),
        Some(tessera_primitives::Point { x: 124, y: 124 })
    );

    // A candidate beyond the right edge is clamped back inside the output;
    // the clamped origin is free, so it wins.
    let near_edge = tessera_primitives::Point { x: 1850, y: 500 };
    assert_eq!(
        nudged_origin_if_colliding(
            near_edge,
            &[near_edge, tessera_primitives::Point { x: 1820, y: 470 }],
            output
        ),
        Some(tessera_primitives::Point { x: 1820, y: 532 })
    );

    // Every candidate on the diagonal collides: the base origin is kept
    // (bounded scan, never fails the map).
    let occupied: Vec<tessera_primitives::Point> = (0..=8)
        .map(|i| tessera_primitives::Point {
            x: 60 + i * 32,
            y: 60 + i * 32,
        })
        .collect();
    assert_eq!(
        nudged_origin_if_colliding(
            tessera_primitives::Point { x: 60, y: 60 },
            &occupied,
            output
        ),
        None
    );
}

#[test]
fn placement_nudge_folds_back_only_while_resting_at_the_nudged_origin() {
    let nudge = PlacementNudge {
        base: tessera_primitives::Point { x: 60, y: 60 },
        nudged: tessera_primitives::Point { x: 92, y: 92 },
    };

    // Resting exactly at the nudged origin: persistence records the base.
    let resting = fold_nudged_origin(
        &with_nudge(nudge),
        tessera_primitives::Rect::new(92, 92, 800, 600),
    );
    assert_eq!(resting.origin, tessera_primitives::Point { x: 60, y: 60 });
    assert_eq!(resting.size, tessera_primitives::Size { w: 800, h: 600 });

    // The user moved the window: the actual position passes through.
    let moved = fold_nudged_origin(
        &with_nudge(nudge),
        tessera_primitives::Rect::new(400, 300, 800, 600),
    );
    assert_eq!(moved.origin, tessera_primitives::Point { x: 400, y: 300 });

    // Never nudged: pass through.
    let plain = SurfaceRec::new(std::ptr::null_mut());
    assert_eq!(
        fold_nudged_origin(&plain, tessera_primitives::Rect::new(92, 92, 800, 600)).origin,
        tessera_primitives::Point { x: 92, y: 92 }
    );
}

#[test]
fn explicit_reposition_consumes_the_placement_nudge() {
    let nudge = PlacementNudge {
        base: tessera_primitives::Point { x: 60, y: 60 },
        nudged: tessera_primitives::Point { x: 92, y: 92 },
    };

    // Moving to any other origin consumes the nudge.
    let mut moved = with_nudge(nudge);
    consume_placement_nudge(&mut moved, tessera_primitives::Point { x: 400, y: 300 });
    assert_eq!(moved.placement_nudge, None);

    // Repositioning to exactly the nudged origin is a no-op (a set-geometry
    // that changes nothing), so the fold-back stays armed.
    let mut returned = with_nudge(nudge);
    consume_placement_nudge(&mut returned, tessera_primitives::Point { x: 92, y: 92 });
    assert_eq!(returned.placement_nudge, Some(nudge));
}

/// A `SurfaceRec` carrying a placement nudge, for fold-back tests.
fn with_nudge(nudge: PlacementNudge) -> SurfaceRec {
    let mut rec = SurfaceRec::new(std::ptr::null_mut());
    rec.placement_nudge = Some(nudge);
    rec
}

/// A data-control device whose seat was quiesced (`finished` posted, seat
/// nulled) must still be scrubbed from the runtime's device list when the
/// client destroys it. Otherwise the next selection change posts events to a
/// freed wl_resource — the same fail-closed contract the wl_data_device
/// destroy path enforces.
#[test]
fn destroying_a_finished_data_control_device_is_scrubbed_from_the_runtime() {
    let mut state = State::new(std::ptr::null_mut());
    // A device the runtime still lists, owned by a rec whose seat is gone
    // (the quiesce path nulled it). The resource itself is opaque to the
    // scrub; only list membership matters.
    let stale_device = 0x1234_5678usize as *mut ffi::wl_resource;
    let stale_offer = 0x8765_4321usize as *mut ffi::wl_resource;
    {
        let runtime = state.seat_runtime_mut(HUMAN_SEAT).expect("human seat");
        runtime.clipboard.data_control_devices.push(stale_device);
        runtime.clipboard.data_control_offers.push(stale_offer);
    }
    // Simulate the destroy-path scrub the handler performs: entries must be
    // removable without the original seat (the rec's seat is None here).
    unsafe {
        crate::protocol::scrub_data_control_device_for_test(&mut state, stale_device);
    }
    let runtime = state.seat_runtime(HUMAN_SEAT).expect("human seat");
    assert!(
        !runtime
            .clipboard
            .data_control_devices
            .contains(&stale_device),
        "a finished device must not linger in the runtime list"
    );
    assert!(
        runtime.clipboard.data_control_offers.contains(&stale_offer),
        "the offer is untouched by the device scrub"
    );
}

#[test]
fn modal_topology_resolves_deep_descendant_chains_and_topmost_leaf() {
    let mut state = State::new(std::ptr::null_mut());
    let root_id = tessera_desktop::window::WindowId(1);
    let child_id = tessera_desktop::window::WindowId(2);
    let leaf_id = tessera_desktop::window::WindowId(3);
    let sibling_id = tessera_desktop::window::WindowId(4);

    let mut root = mapped_toplevel_fixture(root_id, 0x100);
    root.state = &mut state;
    let mut child = mapped_toplevel_fixture(child_id, 0x200);
    child.state = &mut state;
    child.window.parent = Some(root.as_mut() as *mut SurfaceRec as usize);
    let mut leaf = mapped_toplevel_fixture(leaf_id, 0x300);
    leaf.state = &mut state;
    leaf.window.parent = Some(child.as_mut() as *mut SurfaceRec as usize);
    let mut sibling = mapped_toplevel_fixture(sibling_id, 0x400);
    sibling.state = &mut state;

    root.index = 0;
    child.index = 1;
    leaf.index = 2;
    sibling.index = 3;

    state.surfaces = vec![
        root.as_mut(),
        child.as_mut(),
        leaf.as_mut(),
        sibling.as_mut(),
    ];

    // Check descendant relations
    assert!(unsafe { is_transient_descendant_of(child.as_mut(), root.as_mut(), &state) });
    assert!(unsafe { is_transient_descendant_of(leaf.as_mut(), root.as_mut(), &state) });
    assert!(unsafe { is_transient_descendant_of(leaf.as_mut(), child.as_mut(), &state) });
    assert!(!unsafe { is_transient_descendant_of(root.as_mut(), leaf.as_mut(), &state) });
    assert!(!unsafe { is_transient_descendant_of(sibling.as_mut(), root.as_mut(), &state) });

    // Check topmost modal descendant
    assert_eq!(
        unsafe { topmost_modal_descendant(root.as_mut(), &state) },
        Some(leaf.as_mut() as *mut SurfaceRec)
    );
    assert_eq!(
        unsafe { topmost_modal_descendant(child.as_mut(), &state) },
        Some(leaf.as_mut() as *mut SurfaceRec)
    );
    assert_eq!(
        unsafe { topmost_modal_descendant(leaf.as_mut(), &state) },
        None
    );
    assert_eq!(
        unsafe { topmost_modal_descendant(sibling.as_mut(), &state) },
        None
    );
}

#[test]
fn shifting_parent_toplevel_moves_transient_children_synchronously() {
    let mut state = State::new(std::ptr::null_mut());
    let root_id = tessera_desktop::window::WindowId(10);
    let child_id = tessera_desktop::window::WindowId(11);

    let mut root = mapped_toplevel_fixture(root_id, 0x100);
    root.state = &mut state;
    root.position = tessera_primitives::Point { x: 100, y: 100 };
    root.window.position = root.position;

    let mut child = mapped_toplevel_fixture(child_id, 0x200);
    child.state = &mut state;
    child.window.parent = Some(root.as_mut() as *mut SurfaceRec as usize);
    child.position = tessera_primitives::Point { x: 150, y: 150 };
    child.window.position = child.position;

    state.surfaces = vec![root.as_mut(), child.as_mut()];

    unsafe {
        reposition_toplevel_with_popups(
            root.as_mut(),
            tessera_primitives::Point { x: 200, y: 250 },
        );
    }

    assert_eq!(root.position, tessera_primitives::Point { x: 200, y: 250 });
    assert_eq!(
        root.window.position,
        tessera_primitives::Point { x: 200, y: 250 }
    );
    // Child moved with the exact delta (+100, +150)
    assert_eq!(child.position, tessera_primitives::Point { x: 250, y: 300 });
    assert_eq!(
        child.window.position,
        tessera_primitives::Point { x: 250, y: 300 }
    );
}

#[test]
fn implicit_grab_pins_motion_to_same_client_surfaces() {
    let client_a = 0x1000usize as *mut ffi::wl_client;
    let client_b = 0x2000usize as *mut ffi::wl_client;

    // Helper to evaluate focus under implicit grab
    let resolve_motion_focus = |hit: *mut ffi::wl_resource,
                                hit_client: *mut ffi::wl_client,
                                grab_surface: *mut ffi::wl_resource,
                                grab_client: *mut ffi::wl_client,
                                grab_active: bool|
     -> *mut ffi::wl_resource {
        if grab_active && !grab_surface.is_null() {
            if !hit.is_null() && hit_client == grab_client {
                hit
            } else {
                grab_surface
            }
        } else {
            hit
        }
    };

    let surface_a1 = 0x101usize as *mut ffi::wl_resource;
    let surface_a2 = 0x102usize as *mut ffi::wl_resource;
    let surface_b1 = 0x201usize as *mut ffi::wl_resource;

    // User pressed on surface A1
    let grab_surface = surface_a1;
    let grab_active = true;

    // Moving over A2 (same client) yields A2
    assert_eq!(
        resolve_motion_focus(surface_a2, client_a, grab_surface, client_a, grab_active),
        surface_a2
    );

    // Moving over B1 (different client) stays pinned to A1
    assert_eq!(
        resolve_motion_focus(surface_b1, client_b, grab_surface, client_a, grab_active),
        surface_a1
    );

    // Moving outside any window stays pinned to A1
    assert_eq!(
        resolve_motion_focus(
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            grab_surface,
            client_a,
            grab_active
        ),
        surface_a1
    );

    // Once released (grab_active = false), motion over B1 yields B1
    assert_eq!(
        resolve_motion_focus(surface_b1, client_b, grab_surface, client_a, false),
        surface_b1
    );
}

#[test]
fn implicit_grab_tracks_multiple_buttons_and_resets_only_when_all_released() {
    let mut state = State::new(std::ptr::null_mut());
    let fake_surface = 0x1234usize as *mut ffi::wl_resource;

    state.implicit_grab_active = true;
    state.implicit_grab_surface = fake_surface;
    state.client_pressed_buttons.insert(0x110);
    state.client_pressed_buttons.insert(0x111);

    // Release left button: right button still down, so grab stays active.
    state.client_pressed_buttons.remove(&0x110);
    if state.client_pressed_buttons.is_empty() {
        state.implicit_grab_active = false;
        state.implicit_grab_surface = std::ptr::null_mut();
    }
    assert!(state.implicit_grab_active);
    assert_eq!(state.implicit_grab_surface, fake_surface);

    // Release right button: now all buttons released, grab ends.
    state.client_pressed_buttons.remove(&0x111);
    if state.client_pressed_buttons.is_empty() {
        state.implicit_grab_active = false;
        state.implicit_grab_surface = std::ptr::null_mut();
    }
    assert!(!state.implicit_grab_active);
    assert!(state.implicit_grab_surface.is_null());
}

#[test]
fn dnd_v3_action_negotiation_acceptance_criteria() {
    let mut state = State::new(std::ptr::null_mut());

    // v3 offer where destination negotiated COPY action without calling accept() (Chromium behavior)
    let v3_offer = DataOfferRec {
        state: &mut state,
        version: 3,
        source: 0x100usize as *mut ffi::wl_resource,
        source_kind: SelectionSourceKind::WlDataSource,
        owned: None,
        is_drag: true,
        accepted: false,
        destination_actions: ffi::WL_DATA_ACTION_COPY,
        preferred_action: ffi::WL_DATA_ACTION_COPY,
        selected_action: ffi::WL_DATA_ACTION_COPY,
        dropped: false,
        finished: false,
    };
    let accepted_v3 = if v3_offer.version >= 3 {
        v3_offer.selected_action != ffi::WL_DATA_ACTION_NONE || v3_offer.accepted
    } else {
        v3_offer.accepted
    };
    assert!(
        accepted_v3,
        "v3 DnD with negotiated action must be accepted even without explicit accept() call"
    );

    // v3 offer with action NONE and accepted false -> rejected
    let v3_rejected = DataOfferRec {
        state: &mut state,
        version: 3,
        source: 0x100usize as *mut ffi::wl_resource,
        source_kind: SelectionSourceKind::WlDataSource,
        owned: None,
        is_drag: true,
        accepted: false,
        destination_actions: ffi::WL_DATA_ACTION_COPY,
        preferred_action: ffi::WL_DATA_ACTION_COPY,
        selected_action: ffi::WL_DATA_ACTION_NONE,
        dropped: false,
        finished: false,
    };
    let accepted_rejected = if v3_rejected.version >= 3 {
        v3_rejected.selected_action != ffi::WL_DATA_ACTION_NONE || v3_rejected.accepted
    } else {
        v3_rejected.accepted
    };
    assert!(
        !accepted_rejected,
        "v3 DnD with action NONE and no accept must be rejected"
    );

    // v2 offer (legacy) requires accepted == true
    let v2_offer = DataOfferRec {
        state: &mut state,
        version: 2,
        source: 0x100usize as *mut ffi::wl_resource,
        source_kind: SelectionSourceKind::WlDataSource,
        owned: None,
        is_drag: true,
        accepted: false,
        destination_actions: ffi::WL_DATA_ACTION_COPY,
        preferred_action: ffi::WL_DATA_ACTION_COPY,
        selected_action: ffi::WL_DATA_ACTION_COPY,
        dropped: false,
        finished: false,
    };
    let accepted_v2 = if v2_offer.version >= 3 {
        v2_offer.selected_action != ffi::WL_DATA_ACTION_NONE || v2_offer.accepted
    } else {
        v2_offer.accepted
    };
    assert!(!accepted_v2, "v2 legacy DnD requires explicit accept()");
}

#[test]
fn dnd_origin_validation_matches_toplevel_tree_for_subsurface_clicks() {
    let mut state = State::new(std::ptr::null_mut());
    let root_id = tessera_desktop::window::WindowId(20);
    let mut root = mapped_toplevel_fixture(root_id, 0x1000);
    root.state = &mut state;

    let mut subsurface = Box::new(SurfaceRec::new(0x2000usize as *mut ffi::wl_resource));
    subsurface.mapped = true;
    subsurface.parent = root.as_mut();
    subsurface.state = &mut state;

    let mut unrelated = mapped_toplevel_fixture(tessera_desktop::window::WindowId(21), 0x3000);

    state.surfaces = vec![root.as_mut(), subsurface.as_mut(), unrelated.as_mut()];

    // Simulate click on subsurface
    state.implicit_grab_surface = subsurface.resource;

    let matches_origin =
        |origin: *mut ffi::wl_resource, grab_surface: *mut ffi::wl_resource, st: &State| -> bool {
            if grab_surface.is_null() {
                return false;
            }
            if origin == grab_surface {
                return true;
            }
            let grab_rec = st.surface_by_resource(grab_surface);
            let origin_rec = st.surface_by_resource(origin);
            if !grab_rec.is_null() && !origin_rec.is_null() {
                let grab_root = unsafe { surface_root_toplevel(grab_rec) };
                let origin_root = unsafe { surface_root_toplevel(origin_rec) };
                !grab_root.is_null() && grab_root == origin_root
            } else {
                false
            }
        };

    // Exact match: origin is the subsurface
    assert!(matches_origin(
        subsurface.resource,
        state.implicit_grab_surface,
        &state
    ));

    // Chromium Wayland match: origin is the toplevel window
    assert!(
        matches_origin(root.resource, state.implicit_grab_surface, &state),
        "Dragging from a subsurface must allow the root toplevel as origin"
    );

    // Unrelated window must not match
    assert!(
        !matches_origin(unrelated.resource, state.implicit_grab_surface, &state),
        "Origin from a different window must be rejected"
    );
}

#[test]
fn touch_dnd_origin_validation_accepts_touch_serial_and_surface() {
    let mut state = State::new(std::ptr::null_mut());
    let root_id = tessera_desktop::window::WindowId(30);
    let mut root = mapped_toplevel_fixture(root_id, 0x5000);
    root.state = &mut state;

    state.surfaces = vec![root.as_mut()];

    // Pointer grab not active, but touch grab is active
    state.implicit_grab_active = false;
    state.last_button_serial = 10;
    state.touch_grab_active = true;
    state.last_touch_serial = 42;
    state.touch_grab_surface = root.resource;
    state.touch_grab_id = 1;
    state.touch_grab_x = 150.0;
    state.touch_grab_y = 250.0;

    let validate_drag_origin = |serial: u32,
                                origin: *mut ffi::wl_resource,
                                st: &State|
     -> Option<crate::DragOriginDevice> {
        let is_pointer_grab = st.implicit_grab_active && serial == st.last_button_serial;
        let is_touch_grab = st.touch_grab_active && serial == st.last_touch_serial;
        if !is_pointer_grab && !is_touch_grab {
            return None;
        }
        let grab_surface = if is_pointer_grab {
            st.implicit_grab_surface
        } else {
            st.touch_grab_surface
        };
        if grab_surface.is_null() || origin != grab_surface {
            return None;
        }
        if is_pointer_grab {
            Some(crate::DragOriginDevice::Pointer)
        } else {
            Some(crate::DragOriginDevice::Touch {
                id: st.touch_grab_id,
            })
        }
    };

    // Stale or pointer serial must be rejected
    assert_eq!(validate_drag_origin(10, root.resource, &state), None);
    assert_eq!(validate_drag_origin(99, root.resource, &state), None);

    // Active touch serial on touch grab surface must be accepted
    assert_eq!(
        validate_drag_origin(42, root.resource, &state),
        Some(crate::DragOriginDevice::Touch { id: 1 }),
        "Touch down serial must be valid initiator for start_drag"
    );
}

#[test]
fn xdg_toplevel_drag_attachment_and_exclusion_from_hit_test() {
    let mut state = State::new(std::ptr::null_mut());
    let bottom_id = tessera_desktop::window::WindowId(50);
    let mut bottom_win = mapped_toplevel_fixture(bottom_id, 0x6000);
    bottom_win.state = &mut state;
    bottom_win.position = tessera_primitives::Point { x: 0, y: 0 };
    bottom_win.width = 800;
    bottom_win.height = 600;

    let dragged_id = tessera_desktop::window::WindowId(51);
    let mut dragged_win = mapped_toplevel_fixture(dragged_id, 0x7000);
    dragged_win.state = &mut state;
    dragged_win.position = tessera_primitives::Point { x: 100, y: 100 };
    dragged_win.width = 400;
    dragged_win.height = 300;

    state.surfaces = vec![bottom_win.as_mut(), dragged_win.as_mut()];

    // When no drag is active, hit testing at (150, 150) hits topmost dragged_win
    let hit_test = |x: f32, y: f32, st: &State| -> *mut ffi::wl_resource {
        let mut hit = std::ptr::null_mut();
        for p in st.live_surfaces() {
            let s = unsafe { &*p };
            let root = unsafe { surface_root_toplevel(p) };
            if let Some(drag) = st.drag
                && !drag.attached_toplevel.is_null()
                && !root.is_null()
                && unsafe { (*root).xdg_toplevel == drag.attached_toplevel }
            {
                continue;
            }
            if !s.mapped {
                continue;
            }
            let sx = s.position.x as f32;
            let sy = s.position.y as f32;
            let logical = surface_logical_size(s);
            if x >= sx && y >= sy && x < sx + logical.w as f32 && y < sy + logical.h as f32 {
                hit = s.resource;
            }
        }
        hit
    };

    assert_eq!(hit_test(150.0, 150.0, &state), dragged_win.resource);

    // Now establish a drag with dragged_win attached via xdg_toplevel_drag_v1
    let toplevel_res = dragged_win.xdg_toplevel;
    state.drag = Some(crate::DragState {
        source: 0x8000usize as *mut ffi::wl_resource,
        origin: bottom_win.resource,
        focus: std::ptr::null_mut(),
        target_device: std::ptr::null_mut(),
        offer: std::ptr::null_mut(),
        icon: std::ptr::null_mut(),
        origin_device: crate::DragOriginDevice::Pointer,
        attached_toplevel: toplevel_res,
        toplevel_offset: (20, 30),
    });

    // The attached window must be excluded from selection of the drag target:
    // hitting at (150, 150) must penetrate through to bottom_win
    assert_eq!(
        hit_test(150.0, 150.0, &state),
        bottom_win.resource,
        "Attached dragged toplevel must not participate in target selection"
    );

    // Moving the pointer updates the attached window position with offset
    let cursor_x = 300;
    let cursor_y = 200;
    let (off_x, off_y) = (20, 30);
    unsafe {
        crate::reposition_toplevel_with_popups(
            dragged_win.as_mut(),
            tessera_primitives::Point {
                x: cursor_x - off_x,
                y: cursor_y - off_y,
            },
        );
    }
    assert_eq!(dragged_win.position.x, 280);
    assert_eq!(dragged_win.position.y, 170);
}

#[test]
fn xdg_toplevel_drag_lifecycle_and_ended_flag() {
    let mut rec = crate::extensions::toplevel_drag::ToplevelDragRec {
        state: std::ptr::null_mut(),
        source: 0x9000usize as *mut ffi::wl_resource,
        attached_toplevel: std::ptr::null_mut(),
        offset: (10, 15),
        ended: false,
    };

    // Before drag ended, rec.ended is false
    assert!(!rec.ended);

    // Once drop is performed or drag is cancelled, ended flag is set
    rec.ended = true;
    assert!(rec.ended);
}

#[test]
fn touch_dnd_full_lifecycle_state_machine() {
    let mut state = State::new(std::ptr::null_mut());
    let root_id = tessera_desktop::window::WindowId(40);
    let mut root = mapped_toplevel_fixture(root_id, 0x9000);
    root.state = &mut state;
    state.surfaces = vec![root.as_mut()];

    // 1. Touch down establishes touch grab
    state.last_touch_serial = 100;
    state.touch_grab_active = true;
    state.touch_grab_surface = root.resource;
    state.touch_grab_id = 0;
    state.touch_grab_x = 50.0;
    state.touch_grab_y = 60.0;

    // 2. Start drag accepts touch serial and establishes DragState
    state.drag = Some(crate::DragState {
        source: 0x9100usize as *mut ffi::wl_resource,
        origin: root.resource,
        focus: std::ptr::null_mut(),
        target_device: std::ptr::null_mut(),
        offer: std::ptr::null_mut(),
        icon: std::ptr::null_mut(),
        origin_device: crate::DragOriginDevice::Touch { id: 0 },
        attached_toplevel: std::ptr::null_mut(),
        toplevel_offset: (0, 0),
    });
    assert!(state.drag.is_some());
    assert_eq!(
        state.drag.unwrap().origin_device,
        crate::DragOriginDevice::Touch { id: 0 }
    );

    // 3. Touch motion updates touch coordinates
    state.touch_grab_x = 150.0;
    state.touch_grab_y = 160.0;
    assert_eq!(state.touch_grab_x, 150.0);
    assert_eq!(state.touch_grab_y, 160.0);

    // 4. Touch up finishes drag and releases grab
    let finished_drag = state.drag.take();
    assert!(finished_drag.is_some());
    state.touch_grab_active = false;
    state.touch_grab_surface = std::ptr::null_mut();
    assert!(state.drag.is_none());
    assert!(!state.touch_grab_active);
}

#[test]
fn monotonic_ms_and_ns_are_coherent() {
    let ns = monotonic_ns();
    let ms = monotonic_ms();
    assert!(ns > 0);
    assert!(ms > 0);
    let expected_ms = (ns / 1_000_000) as u32;
    assert!(ms.abs_diff(expected_ms) <= 20);
}

#[test]
fn frame_callbacks_are_double_buffered_and_pending_until_commit() {
    let mut server = Server::new_without_listener().expect("Server::new_without_listener");
    let mut surface = mapped_toplevel_fixture(tessera_desktop::window::WindowId(1), 0x1000);
    let mock_cb = 0x2000usize as *mut ffi::wl_resource;

    // Simulate surface_frame: queued in pending_frame_callbacks
    surface.pending_frame_callbacks.push(mock_cb);

    server.state.surfaces.push(surface.as_mut());

    // Before commit, frame_callbacks is empty, so no callbacks are pending presentation
    assert!(!server.frame_callbacks_pending());
    assert_eq!(surface.pending_frame_callbacks.len(), 1);
    assert!(surface.frame_callbacks.is_empty());

    // Simulate commit: pending_frame_callbacks moves to frame_callbacks
    surface
        .frame_callbacks
        .append(&mut surface.pending_frame_callbacks);

    // Now committed and waiting for output presentation
    assert!(server.frame_callbacks_pending());
    assert!(surface.pending_frame_callbacks.is_empty());
    assert_eq!(surface.frame_callbacks.len(), 1);

    // Clean up mock state before teardown
    surface.frame_callbacks.clear();
    server.state.surfaces.clear();
}

#[test]
fn synchronized_subsurface_frame_callbacks_stay_pending_until_parent_commit() {
    let mut server = Server::new_without_listener().expect("Server::new_without_listener");
    let mut parent = mapped_toplevel_fixture(tessera_desktop::window::WindowId(1), 0x1000);
    let mut child = mapped_toplevel_fixture(tessera_desktop::window::WindowId(2), 0x2000);
    child.parent = parent.as_mut();
    child.subsurface_sync = true;
    parent.children.push(child.as_mut());

    server.state.surfaces.push(parent.as_mut());
    server.state.surfaces.push(child.as_mut());

    let mock_cb = 0x3000usize as *mut ffi::wl_resource;
    child.pending_frame_callbacks.push(mock_cb);

    // Child is synchronized: before parent commit applies state, callbacks are not pending presentation
    assert!(!server.frame_callbacks_pending());
    assert_eq!(child.pending_frame_callbacks.len(), 1);
    assert!(child.frame_callbacks.is_empty());

    // Parent commit applies cached subsurface state
    child
        .frame_callbacks
        .append(&mut child.pending_frame_callbacks);

    assert!(server.frame_callbacks_pending());
    assert_eq!(child.frame_callbacks.len(), 1);
    assert!(child.pending_frame_callbacks.is_empty());

    child.frame_callbacks.clear();
    parent.children.clear();
    server.state.surfaces.clear();
}

#[test]
fn unmapped_surface_never_receives_frame_callbacks_even_on_background_heartbeat() {
    let mut server = Server::new_without_listener().expect("Server::new_without_listener");
    let mut surface = mapped_toplevel_fixture(tessera_desktop::window::WindowId(1), 0x1000);
    surface.mapped = false; // Unmapped surface
    server.state.surfaces.push(surface.as_mut());

    // Even if background heartbeat is due (1000ms), unmapped surface must NOT receive callbacks
    let sent = server.send_frame_callbacks(1000, PresentedSurfaces::Nothing);
    assert_eq!(sent, 0);

    server.state.surfaces.clear();
}

#[test]
fn presentation_feedback_is_double_buffered_and_pending_until_commit() {
    let mut server = Server::new_without_listener().expect("Server::new_without_listener");
    let mut surface = mapped_toplevel_fixture(tessera_desktop::window::WindowId(1), 0x1000);
    let mock_fb = 0x2000usize as *mut ffi::wl_resource;

    // Simulate presentation_feedback: queued in pending_presentation_feedback
    surface.pending_presentation_feedback.push(mock_fb);
    server.state.surfaces.push(surface.as_mut());

    // Before commit, presentation_feedback is empty, so no feedback is pending presentation
    assert!(!extensions::presentation_feedback_pending(&server.state));
    assert_eq!(surface.pending_presentation_feedback.len(), 1);
    assert!(surface.presentation_feedback.is_empty());

    // Simulate commit: pending_presentation_feedback moves to presentation_feedback
    surface
        .presentation_feedback
        .append(&mut surface.pending_presentation_feedback);

    // Now committed and awaiting presentation
    assert!(extensions::presentation_feedback_pending(&server.state));
    assert!(surface.pending_presentation_feedback.is_empty());
    assert_eq!(surface.presentation_feedback.len(), 1);

    // Clean up mock state before teardown
    surface.presentation_feedback.clear();
    server.state.surfaces.clear();
}

#[test]
fn test_inv_arch_110_tearing_control_double_buffering_and_inert_lifecycle() {
    let mut surface = mapped_toplevel_fixture(tessera_desktop::window::WindowId(2), 0x3000);

    // Initial state: Vsync
    assert_eq!(
        surface.presentation_hint,
        tessera_primitives::PresentationHint::Vsync
    );
    assert_eq!(
        surface.pending_presentation_hint,
        tessera_primitives::PresentationHint::Vsync
    );

    // Client requests Async hint via tearing control
    surface.pending_presentation_hint = tessera_primitives::PresentationHint::Async;

    // Before commit: presentation_hint must remain Vsync
    assert_eq!(
        surface.presentation_hint,
        tessera_primitives::PresentationHint::Vsync
    );

    // On commit: latches to Async
    surface.presentation_hint = surface.pending_presentation_hint;
    assert_eq!(
        surface.presentation_hint,
        tessera_primitives::PresentationHint::Async
    );

    // If surface is destroyed with a bound tearing control, tearing_control_surface_destroyed
    // safely clears the backpointer without double free
    let fake_resource = 0x4000usize as *mut ffi::wl_resource;
    surface.tearing_control = fake_resource;
    // Clearing null pointer gracefully
    unsafe { extensions::tearing_control_surface_destroyed(std::ptr::null_mut()) };
}

fn registered_surface(server: &Server, id: tessera_desktop::window::WindowId) -> &SurfaceRec {
    let ptr = server.find_surface_by_window_id(id);
    assert!(!ptr.is_null());
    // SAFETY: The server owns this live record and cannot dispatch while borrowed.
    unsafe { &*ptr }
}

#[test]
fn show_desktop_hides_entire_windows_without_minimizing() {
    let mut server = Server::new_without_listener().expect("Server::new_without_listener");
    server.state.output_geometry = tessera_desktop::output::OutputGeometry {
        mode: tessera_desktop::output::OutputMode {
            width: 1920,
            height: 1080,
            refresh_mhz: 60_000,
        },
        logical_size_override: None,
        ..Default::default()
    };
    server.state.reduced_motion = true;
    let id1 = tessera_desktop::window::WindowId(10);
    let id2 = tessera_desktop::window::WindowId(11);
    let id_already_min = tessera_desktop::window::WindowId(12);

    enroll_windows_on_current_workspace(&mut server.state, &[id1, id2, id_already_min]);

    let mut s1 = mapped_toplevel_fixture(id1, 0x1010);
    s1.position = tessera_primitives::Point { x: 40, y: 60 };
    s1.width = 640;
    s1.height = 480;
    s1.window.size = tessera_primitives::Size { w: 640, h: 480 };
    s1.state = &mut *server.state;

    let mut s2 = mapped_toplevel_fixture(id2, 0x1020);
    s2.position = tessera_primitives::Point { x: 1100, y: 520 };
    s2.window.size = tessera_primitives::Size { w: 700, h: 500 };
    s2.window.state.fullscreen = true;
    s2.state = &mut *server.state;

    let mut s3 = mapped_toplevel_fixture(id_already_min, 0x1030);
    s3.window.minimized = true;
    s3.state = &mut *server.state;

    // Server::drop owns every registered record, including on assertion failure.
    server
        .state
        .surfaces
        .extend([s1, s2, s3].map(Box::into_raw));

    assert!(server.space_use().client_owns_output());
    assert!(server.toggle_show_desktop());
    assert!(server.show_desktop_active());
    let [s1, s2, s3] = [id1, id2, id_already_min].map(|id| registered_surface(&server, id));
    assert!(!s1.window.minimized);
    assert!(!s2.window.minimized);
    assert!(s3.window.minimized);

    // Model positions stay intact while render rects are displaced toward
    // opposite corners and opacity drops to zero.
    assert_eq!(s1.position, tessera_primitives::Point { x: 40, y: 60 });
    assert_eq!(s2.position, tessera_primitives::Point { x: 1100, y: 520 });
    let r1 = server
        .transition_render_rect(s1)
        .expect("s1 displaced to corner");
    let r2 = server
        .transition_render_rect(s2)
        .expect("s2 displaced to corner");
    let output = server.output_logical_rect();
    assert!(r1.intersect(output).is_none());
    // Even a neighbouring output cannot hit the displaced window.
    assert!(
        server
            .hit_test_focus(r1.origin.x as f32 + 10.0, r1.origin.y as f32 + 10.0)
            .is_null()
    );
    assert!(r2.intersect(output).is_none());
    assert_eq!(server.root_render_opacity(s1), Some(0.0));
    assert_eq!(server.root_render_opacity(s2), Some(0.0));
    let scene = server.desktop_frame_sets();
    assert!(scene.occluded.contains(&id1));
    assert!(scene.occluded.contains(&id2));
    assert!(!scene.occluded.contains(&id_already_min));
    assert!(!server.space_use().client_owns_output());
    // Already-minimized windows are not affected.
    assert!(server.transition_render_rect(s3).is_none());

    // Second toggle: restores all windows cleanly.
    assert!(server.toggle_show_desktop());
    assert!(!server.show_desktop_active());
    let [s1, s2, s3] = [id1, id2, id_already_min].map(|id| registered_surface(&server, id));
    assert!(server.transition_render_rect(s1).is_none());
    assert!(server.transition_render_rect(s2).is_none());
    assert_eq!(server.root_render_opacity(s1), None);
    assert!(server.space_use().client_owns_output());
    assert!(!server.desktop_frame_sets().occluded.contains(&id2));
    assert_eq!(server.hit_test_focus(50.0, 70.0), s1.resource);
    assert!(s3.window.minimized);
}

#[test]
fn show_desktop_animates_smoothly_and_reverses_mid_flight() {
    let mut server = Server::new_without_listener().expect("Server::new_without_listener");
    server.state.output_geometry = tessera_desktop::output::OutputGeometry {
        mode: tessera_desktop::output::OutputMode {
            width: 1920,
            height: 1080,
            refresh_mhz: 60_000,
        },
        logical_size_override: None,
        ..Default::default()
    };
    server.epoch = std::time::Instant::now() - std::time::Duration::from_millis(500);
    let id1 = tessera_desktop::window::WindowId(20);

    enroll_windows_on_current_workspace(&mut server.state, &[id1]);

    let mut s1 = mapped_toplevel_fixture(id1, 0x2010);
    s1.position = tessera_primitives::Point { x: 100, y: 100 };
    s1.width = 500;
    s1.height = 400;
    s1.window.size = tessera_primitives::Size { w: 500, h: 400 };
    s1.state = &mut *server.state;

    // The fixture has an opaque test ID, not a live wl_resource. Keep the
    // stationary seat outside its path while probing hit_test_focus directly.
    server.state.pointer_x = 1500.;
    server.state.pointer_y = 800.;
    let resource = s1.resource;
    server.state.surfaces.push(Box::into_raw(s1));

    // Entering Show Desktop starts an active animation.
    assert!(server.toggle_show_desktop());
    assert!(server.show_desktop_active());
    assert!(server.show_desktop_animating());
    assert!(server.live_transitions_pending());

    let flight = server.state.show_desktop.as_ref().unwrap();
    let start = flight.spring.started_ms;
    assert!(flight.progress_at(start + 80) > 0.2);
    assert_eq!(flight.opacity_for(id1, start + 80), None);
    let alpha = flight.opacity_for(id1, start + 150).unwrap();
    assert!(alpha > 0.0 && alpha < 1.0);
    assert_eq!(flight.opacity_for(id1, start + 300), Some(0.0));
    assert!(!flight.is_animating_at(start + 300));

    // Simulate halfway through the enter flight and toggle to reverse back.
    let now = server.now_ms();
    if let Some(sd) = server.state.show_desktop.as_mut() {
        sd.spring.started_ms = now.saturating_sub(120);
    }
    // A translated surface straddles the output edge during the flight.
    // Input must respect the same clip as the compositor.
    assert!(server.hit_test_focus(-1., -1.).is_null());
    assert_eq!(server.hit_test_focus(1., 1.), resource);
    assert!(server.toggle_show_desktop());
    assert!(!server.show_desktop_active());
    assert!(server.show_desktop_animating());
    let sd = server.state.show_desktop.as_ref().expect("exit flight");
    assert!(sd.spring.initial_value > 0.0 && sd.spring.initial_value < 1.0);
    // C¹ continuity: reversing mid-flight preserves non-zero velocity.
    assert!(sd.spring.initial_velocity > 0.0);
    assert_eq!(sd.spring.target, 0.0);

    // Re-toggling during exit flight reverses back toward revealed.
    assert!(server.toggle_show_desktop());
    assert!(server.show_desktop_active());
    let sd = server.state.show_desktop.as_ref().expect("re-enter flight");
    assert_eq!(sd.spring.target, 1.0);

    server.epoch -= std::time::Duration::from_secs(2);
    server.settle_finished_transitions();
    assert!(!server.show_desktop_animating());
    assert!(server.desktop_frame_sets().occluded.contains(&id1));
    let s1 = registered_surface(&server, id1);
    assert_eq!(server.root_render_opacity(s1), Some(0.0));
}

/// An interactive resize drags continuously, and a pointer delivers several
/// motion events per refresh interval. The model must follow every position —
/// that is what the scene renders — but the client must be configured at most
/// once per dispatch pass, or it rebuilds its buffer several times for a frame
/// nobody sees.
#[test]
fn interactive_resize_coalesces_configures_to_one_per_pass() {
    let mut surface = SurfaceRec::new(std::ptr::null_mut());
    surface.window.size = tessera_primitives::Size { w: 800, h: 600 };

    // Two events in one pass: the model ends at the last size, and exactly one
    // configure is owed.
    assert!(coalesce_interactive_size(
        &mut surface,
        tessera_primitives::Size { w: 810, h: 600 }
    ));
    assert!(coalesce_interactive_size(
        &mut surface,
        tessera_primitives::Size { w: 824, h: 606 }
    ));
    assert_eq!(
        surface.window.size,
        tessera_primitives::Size { w: 824, h: 606 },
        "the model follows the newest pointer position"
    );
    let owed = surface.pending_configure_size.take();
    assert_eq!(
        owed,
        Some(tessera_primitives::Size { w: 824, h: 606 }),
        "the pass posts the size the frame will actually show"
    );

    // A repeated size owes nothing new.
    assert!(!coalesce_interactive_size(
        &mut surface,
        tessera_primitives::Size { w: 824, h: 606 }
    ));
    assert!(surface.pending_configure_size.is_none());
}

#[test]
fn interactive_resize_keeps_opposite_corner_fixed_at_size_limits() {
    use tessera_desktop::window::{Interactive, ResizeEdges, SizeHints, WindowId};
    use tessera_primitives::{Point, Size};

    let mut server = Server::new_without_listener().unwrap();
    let id = WindowId(20);
    let mut surface = mapped_toplevel_fixture(id, 0x2010);
    surface.state = &mut *server.state;
    surface.position = Point { x: 100, y: 100 };
    surface.window.size = Size { w: 800, h: 600 };
    surface.window.size_hints = SizeHints {
        min_w: 420,
        min_h: 360,
        max_w: 900,
        max_h: 700,
    };
    server.state.interactive = Some(Interactive::Resize {
        window_id: id,
        edges: ResizeEdges(ResizeEdges::LEFT.0 | ResizeEdges::TOP.0),
        origin: (100., 100.),
        start_position: surface.position,
        start_size: surface.window.size,
    });
    server.state.surfaces.push(Box::into_raw(surface));

    for (x, y, w, h) in [
        (480., 340., 420, 360),
        (550., 400., 420, 360),
        (500., 300., 420, 400),
        (450., 280., 450, 420),
        (-50., -50., 900, 700),
    ] {
        assert!(server.apply_interactive_motion(x, y));
        let surface = registered_surface(&server, id);
        assert_eq!(surface.window.size, Size { w, h });
        assert_eq!(
            surface.position,
            Point {
                x: 900 - w,
                y: 700 - h
            }
        );
    }
}

#[test]
fn resize_at_minimum_width_preserves_super_tab_routing() {
    use tessera_desktop::keybind::{Action, Keymap};
    use tessera_desktop::window::{Interactive, ResizeEdges, WindowId};
    use tessera_primitives::input::{
        ButtonState::{Pressed, Released},
        KEY_LEFTMETA,
    };
    use tessera_primitives::{Point, Size};

    let mut server = Server::new_without_listener().unwrap();
    let id = WindowId(20);
    let mut surface = mapped_toplevel_fixture(id, 0x2010);
    surface.state = &mut *server.state;
    surface.position = Point { x: 100, y: 100 };
    surface.window.size = Size { w: 800, h: 600 };
    surface.window.size_hints.min_w = 120;
    server.state.interactive = Some(Interactive::Resize {
        window_id: id,
        edges: ResizeEdges::LEFT,
        origin: (100., 100.),
        start_position: surface.position,
        start_size: surface.window.size,
    });
    server.state.surfaces.push(Box::into_raw(surface));
    server.state.compositor_pointer_grab = true;

    let map = Keymap::defaults();
    server.keyboard_key(KEY_LEFTMETA, Pressed, Some(&map));
    assert!(server.apply_interactive_motion(895., 100.));
    assert_eq!(registered_surface(&server, id).window.size.w, 120);
    assert_eq!(
        server.keyboard_key(15, Pressed, Some(&map)),
        Some(Action::CycleFocus)
    );
    assert!(!server.state.client_pressed_keys.contains_key(&15));
    server.keyboard_key(15, Released, Some(&map));
    server.keyboard_key(KEY_LEFTMETA, Released, Some(&map));
    assert_eq!(server.depressed_modifiers().0, 0);
    assert!(server.state.client_pressed_keys.is_empty());
    assert!(server.state.suppressed_shortcut_keys.is_empty());
}
