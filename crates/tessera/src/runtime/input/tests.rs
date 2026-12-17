use super::*;
use tessera_authority::interaction_domain::InteractionDomainId;
use tessera_desktop::window::WindowId;
use tessera_primitives::Point;
use tessera_primitives::input::ButtonState;
use tessera_primitives::input::InputEvent;
use tessera_primitives::input::SyntheticInputAction;

fn frame(input: tessera_shell::component::Input, had_input: bool) -> FrameState {
    FrameState {
        input,
        session_locked: false,
        cursor_hidden: false,
        cursor_shape: 1,
        had_input,
        input_pointer_only: false,
        cursor_fast_path: false,
    }
}

/// The out-of-band cursor commit is decided per input iteration; a
/// merged accumulation must not carry a stale fast-path decision into
/// the render transaction once a later iteration captured the pointer.
#[test]
fn frame_state_merge_drops_the_fast_path_once_a_later_iteration_qualifies_out() {
    let mut first = frame(
        tessera_shell::component::Input::new((100.0, 80.0), 0.0),
        true,
    );
    first.input_pointer_only = true;
    first.cursor_fast_path = true;

    // A later iteration with a button press no longer qualifies: the
    // merged frame must reflect that, or the render path would treat a
    // click batch as pointer-only motion.
    let second = frame(
        tessera_shell::component::Input::new((100.0, 80.0), 0.0),
        true,
    );
    first.merge(second);
    assert!(!first.input_pointer_only);
    assert!(!first.cursor_fast_path);

    // Two qualifying motion iterations keep the fast path: the latest
    // position has still only moved the pointer.
    let mut third = frame(
        tessera_shell::component::Input::new((100.0, 80.0), 0.0),
        true,
    );
    third.input_pointer_only = true;
    third.cursor_fast_path = true;
    first.input_pointer_only = true;
    first.cursor_fast_path = true;
    first.merge(third);
    assert!(first.input_pointer_only);
    assert!(first.cursor_fast_path);
}

/// [INV-ARCH-71]: a non-input wakeup (a page-flip completion, client commit,
/// or capture-worker event with `had_input == false`) must not erase an
/// earlier iteration's pointer-only classification. Doing so escalated
/// plain pointer motion into a full-output composite.
#[test]
fn test_inv_arch_71_merge_preserves_pointer_only_across_a_non_input_wakeup() {
    let mut first = frame(
        tessera_shell::component::Input::new((100.0, 80.0), 0.0),
        true,
    );
    first.input_pointer_only = true;
    first.cursor_fast_path = true;

    // A wakeup that carried no input at all cannot reclassify the batch.
    first.merge(frame(
        tessera_shell::component::Input::new((100.0, 80.0), 0.0),
        false,
    ));
    assert!(first.input_pointer_only);
    assert!(first.cursor_fast_path);
    assert!(first.had_input);
}

#[test]
fn frame_state_merge_preserves_edges_until_redraw() {
    let mut first = tessera_shell::component::Input::new((100.0, 80.0), 0.0);
    first
        .set_cursor(10.0, 20.0)
        .set_mouse_down(optics_ui::MouseButton::Left, true)
        .set_mouse_pressed(optics_ui::MouseButton::Left, true)
        .set_scroll(1.0, 2.0)
        .set_text("a")
        .push_key(optics_ui::key::LEFT, true, false);
    first.as_raw_mut().ime_delete_before = 2;
    let mut merged = frame(first, true);

    let mut second = tessera_shell::component::Input::new((120.0, 90.0), 0.0);
    second
        .set_cursor(30.0, 40.0)
        .set_mouse_down(optics_ui::MouseButton::Left, false)
        .set_mouse_released(optics_ui::MouseButton::Left, true)
        .set_scroll(3.0, 4.0)
        .set_text("b")
        .push_key(optics_ui::key::RIGHT, true, false);
    second.as_raw_mut().ime_delete_before = 3;
    second.as_raw_mut().ime_delete_after = 4;
    merged.merge(frame(second, true));

    let raw = merged.input.as_raw();
    assert_eq!(merged.input.cursor(), (30.0, 40.0));
    assert_eq!(merged.input.display_size(), (120.0, 90.0));
    assert!(!merged.input.mouse_down(optics_ui::MouseButton::Left));
    assert!(merged.input.mouse_pressed(optics_ui::MouseButton::Left));
    assert!(merged.input.mouse_released(optics_ui::MouseButton::Left));
    assert_eq!(merged.input.scroll(), (4.0, 6.0));
    let keys: Vec<i32> = merged.input.pressed_keys().map(|ev| ev.key).collect();
    assert_eq!(keys, vec![optics_ui::key::LEFT, optics_ui::key::RIGHT]);
    assert_eq!(raw.ime_delete_before, 5);
    assert_eq!(raw.ime_delete_after, 4);
    assert_eq!(merged.input.text(), "ab");
}

#[test]
fn keybinding_invocation_keeps_the_trigger_edge_modifier_state() {
    let invocation = keybinding_invocation(
        tessera_desktop::keybind::Action::CycleFocus,
        (20.0, 30.0),
        tessera_primitives::input::KeyChar {
            keysym: tessera_primitives::input::XKB_KEY_Tab,
            ch: None,
            mods: tessera_primitives::input::Mods::SUPER,
        },
    );
    let end_of_batch_mods = tessera_primitives::input::Mods::NONE;

    assert!(invocation.super_held);
    assert!(!end_of_batch_mods.has(tessera_primitives::input::Mods::SUPER));
}

#[test]
fn the_modal_escape_chord_matches_ctrl_alt_escape_exactly() {
    use tessera_primitives::input::KeyChar;
    use tessera_primitives::input::Mods;
    use tessera_primitives::input::XKB_KEY_Escape;
    use tessera_primitives::input::XKB_KEY_Return;
    let chord = |mods, keysym| {
        is_modal_escape_chord(Some(KeyChar {
            keysym,
            ch: None,
            mods,
        }))
    };
    assert!(chord(Mods::CTRL | Mods::ALT, XKB_KEY_Escape));
    // A bare Escape, extra modifiers, the wrong key, or a non-key event
    // are not the chord.
    assert!(!chord(Mods::NONE, XKB_KEY_Escape));
    assert!(!chord(Mods::CTRL | Mods::ALT | Mods::SHIFT, XKB_KEY_Escape));
    assert!(!chord(Mods::CTRL | Mods::ALT, XKB_KEY_Return));
    assert!(!is_modal_escape_chord(None));
}

#[test]
fn applied_agent_actions_become_ordered_privacy_preserving_feedback() {
    let actions = [
        SyntheticInputAction::PointerMove {
            position: Point { x: 4, y: 5 },
        },
        SyntheticInputAction::Click {
            position: Point { x: 8, y: 9 },
            button: 0x110,
        },
        SyntheticInputAction::KeyPress { code: 30 },
    ];
    let events = [
        InputEvent::pointer_move_to(104.0, 205.0),
        InputEvent::pointer_move_to(108.0, 209.0),
        InputEvent::PointerButton {
            button: 0x110,
            state: ButtonState::Pressed,
        },
        InputEvent::PointerButton {
            button: 0x110,
            state: ButtonState::Released,
        },
        InputEvent::Key {
            code: 30,
            state: ButtonState::Pressed,
        },
        InputEvent::Key {
            code: 30,
            state: ButtonState::Released,
        },
    ];
    let mut sequence = 40;
    let feedback = agent_activities_from_applied_input(
        InteractionDomainId(7),
        "Fuji",
        WindowId(42),
        &actions,
        &events,
        &mut sequence,
        Some(1),
    );

    assert_eq!(feedback.len(), 3);
    assert_eq!(feedback[0].sequence, 41);
    assert_eq!(feedback[0].position, Some(Point { x: 104, y: 205 }));
    assert_eq!(feedback[0].cursor_shape, Some(1));
    assert_eq!(feedback[1].position, Some(Point { x: 108, y: 209 }));
    assert_eq!(feedback[1].cursor_shape, Some(1));
    assert_eq!(
        feedback[1].kind,
        tessera_shell::component::AgentInputKind::Click { button: 0x110 }
    );
    assert_eq!(feedback[2].sequence, 43);
    assert_eq!(feedback[2].position, None);
    assert_eq!(
        feedback[2].kind,
        tessera_shell::component::AgentInputKind::Keyboard {
            key_name: Some("A".into())
        }
    );
    assert_eq!(sequence, 43);
}

#[test]
fn malformed_prepared_event_stream_does_not_invent_pointer_feedback() {
    let actions = [SyntheticInputAction::Click {
        position: Point { x: 8, y: 9 },
        button: 0x110,
    }];
    let mut sequence = 3;
    let feedback = agent_activities_from_applied_input(
        InteractionDomainId(7),
        "Fuji",
        WindowId(42),
        &actions,
        &[],
        &mut sequence,
        None,
    );
    assert!(feedback.is_empty());
    assert_eq!(sequence, 3);
}

fn test_output(
    connector: &str,
    width: i32,
    height: i32,
    refresh_mhz: u32,
    role: tessera_desktop::output::OutputRole,
) -> tessera_desktop::output::OutputInfo {
    tessera_desktop::output::OutputInfo {
        connector: connector.to_owned(),
        geometry: tessera_desktop::output::OutputGeometry {
            mode: tessera_desktop::output::OutputMode {
                width,
                height,
                refresh_mhz,
            },
            scale: tessera_desktop::output::Scale::IDENTITY,
            transform: tessera_primitives::Transform::Normal,
            logical_origin: Point::default(),
            logical_size_override: None,
        },
        kind: tessera_desktop::output::OutputKind::External,
        available_modes: Vec::new(),
        color_caps: tessera_primitives::edid::EdidColorCapabilities::default(),
        role,
        role_source: tessera_desktop::output::OutputRoleSource::Auto,
        vrr: Default::default(),
        scanout_device: Default::default(),
    }
}

#[test]
fn mirror_hotplug_forces_redraw_and_cursor_reset_even_when_union_size_is_unchanged() {
    let edp = test_output(
        "eDP-1",
        3072,
        1920,
        120_000,
        tessera_desktop::output::OutputRole::Extend,
    );
    let hdmi_mirror = test_output(
        "HDMI-A-1",
        3840,
        2160,
        60_000,
        tessera_desktop::output::OutputRole::Mirror {
            source: "eDP-1".to_owned(),
        },
    );
    // Connecting a mirror leaves the union size at 3072x1920 but switches
    // to software cursor rendering.
    assert!(resize_requires_redraw_and_cursor_reset(
        false,
        false,
        std::slice::from_ref(&edp),
        &[edp.clone(), hdmi_mirror.clone()],
    ));
    // Disconnecting the mirror restores hardware cursor rendering; we must
    // repaint so the old software cursor does not remain baked into eDP-1.
    assert!(resize_requires_redraw_and_cursor_reset(
        false,
        false,
        &[edp.clone(), hdmi_mirror],
        std::slice::from_ref(&edp),
    ));
    // A pure refresh-rate change with identical layout keeps damage history.
    let edp_60 = test_output(
        "eDP-1",
        3072,
        1920,
        60_000,
        tessera_desktop::output::OutputRole::Extend,
    );
    assert!(!resize_requires_redraw_and_cursor_reset(
        false,
        false,
        std::slice::from_ref(&edp),
        std::slice::from_ref(&edp_60),
    ));
}

#[test]
fn overview_swipe_commit_uses_signed_distance_and_honours_cancellation() {
    for open in [true, false] {
        let dy = if open { 120.0 } else { -120.0 };
        assert_eq!(overview_swipe_destination(open, dy, false), !open);
        assert_eq!(overview_swipe_destination(open, -dy, false), open);
        assert_eq!(overview_swipe_destination(open, dy * 0.9, false), open);
        assert_eq!(overview_swipe_destination(open, dy * 2.0, true), open);
    }
}
