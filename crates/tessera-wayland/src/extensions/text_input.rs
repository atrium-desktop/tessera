use super::*;

// ----- text-input-unstable-v3 ---------------------------------------------

struct TextInputRec {
    state: *mut State,
    seat: tessera_authority::interaction_domain::SeatId,
    current_surface: *mut ffi::wl_resource,
    pending: tessera_primitives::input::TextInputState,
    current: tessera_primitives::input::TextInputState,
    commit_serial: u32,
}

#[derive(Clone, Copy)]
pub(crate) struct TextInputCursorAnchor {
    pub(crate) surface: *mut ffi::wl_resource,
    /// Cursor rectangle in the focused text surface's local coordinates.
    ///
    /// `None` is still a useful context: the input popup must be rebound to
    /// this surface instead of retaining the previous focus's coordinates.
    pub(crate) rect: Option<(i32, i32, i32, i32)>,
}

static TEXT_INPUT_MANAGER_IMPL: ffi::zwp_text_input_manager_v3_interface_impl =
    ffi::zwp_text_input_manager_v3_interface_impl {
        destroy: crate::res_destroy,
        get_text_input: text_input_manager_get,
    };

static TEXT_INPUT_IMPL: ffi::zwp_text_input_v3_interface_impl =
    ffi::zwp_text_input_v3_interface_impl {
        destroy: text_input_destroy,
        enable: text_input_enable,
        disable: text_input_disable,
        set_surrounding_text: text_input_set_surrounding_text,
        set_text_change_cause: text_input_set_text_change_cause,
        set_content_type: text_input_set_content_type,
        set_cursor_rectangle: text_input_set_cursor_rectangle,
        commit: text_input_commit,
        set_available_actions: text_input_set_available_actions,
        show_input_panel: text_input_show_input_panel,
        hide_input_panel: text_input_hide_input_panel,
    };

fn count_text_input_commit(serial: &mut u32) {
    *serial = serial.wrapping_add(1);
}

fn apply_pending_text_input_state(
    pending: &mut tessera_primitives::input::TextInputState,
) -> tessera_primitives::input::TextInputState {
    let current = pending.clone();
    // change_cause is applied once and returns to input_method (zero) after
    // every commit; the remaining fields persist until enable/disable.
    pending.change_cause = 0;
    current
}

pub(crate) unsafe extern "C" fn text_input_bind(
    client: *mut ffi::wl_client,
    data: *mut c_void,
    version: u32,
    id: u32,
) {
    unsafe {
        let res = ffi::checked_bound_resource_create(
            client,
            &ffi::zwp_text_input_manager_v3_interface,
            version,
            id,
        );
        if res.is_null() {
            return;
        }
        ffi::wl_resource_set_implementation(
            res,
            &TEXT_INPUT_MANAGER_IMPL as *const _ as *const c_void,
            data,
            None,
        );
    }
}

unsafe extern "C" fn text_input_manager_get(
    client: *mut ffi::wl_client,
    mgr: *mut ffi::wl_resource,
    id: u32,
    seat: *mut ffi::wl_resource,
) {
    unsafe {
        let state = ffi::wl_resource_get_user_data(seat) as *mut State;
        if state.is_null() {
            return;
        }
        let Some(advertised_seat) = (*state).seat_for_resource(seat) else {
            return;
        };
        let Some(_guard) =
            crate::ActiveSeatGuard::for_client_seat_resource(state, client, seat, true)
        else {
            return;
        };
        let seat_id = (*state).active_seat;
        let res =
            ffi::checked_child_resource_create(client, mgr, &ffi::zwp_text_input_v3_interface, id);
        if res.is_null() {
            return;
        }
        let current_surface = if !state.is_null()
            && !(*state).keyboard_focus.is_null()
            && ffi::wl_resource_get_client((*state).keyboard_focus) == client
        {
            (*state).keyboard_focus
        } else {
            std::ptr::null_mut()
        };
        let rec = Box::into_raw(Box::new(TextInputRec {
            state,
            seat: seat_id,
            current_surface,
            pending: tessera_primitives::input::TextInputState::default(),
            current: tessera_primitives::input::TextInputState::default(),
            commit_serial: 0,
        }));
        ffi::wl_resource_set_implementation(
            res,
            &TEXT_INPUT_IMPL as *const _ as *const c_void,
            rec as *mut c_void,
            Some(text_input_resource_destroy),
        );
        (*state).track_routed_seat_resource(res, advertised_seat, seat_id);
        (*state).text_inputs.push(res);
        if !current_surface.is_null() {
            ffi::wl_resource_post_event(res, ffi::ZWP_TEXT_INPUT_V3_ENTER, current_surface);
        }
        let _ = mgr;
    }
}

unsafe extern "C" fn text_input_destroy(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
) {
    unsafe {
        ffi::wl_resource_destroy(resource);
    }
}

unsafe extern "C" fn text_input_resource_destroy(resource: *mut ffi::wl_resource) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut TextInputRec;
        if rec.is_null() {
            return;
        }
        let state = (*rec).state;
        if !state.is_null() {
            let _guard = crate::ActiveSeatGuard::enter_existing(&mut *state, (*rec).seat);
            // Prune every seat list, not just the record's seat: a resource
            // migrated between seats after creation must not leave a stale
            // entry behind (use-after-free on the next focus change).
            for (_, runtime) in (*state).iter_seats_mut() {
                runtime.text_inputs.retain(|r| *r != resource);
            }
            if (*rec).current.enabled {
                route_or_queue_text_input_state(
                    state,
                    (*rec).seat,
                    tessera_primitives::input::TextInputState::default(),
                    None,
                );
            }
            (*state).untrack_seat_resource(resource);
        }
        drop(Box::from_raw(rec));
    }
}

/// Retarget a text_input to the seat whose list now holds it. The record's
/// seat is authoritative for routing and for destruction, so seat
/// migration must keep it current.
pub(crate) unsafe fn reseat_text_input(
    resource: *mut ffi::wl_resource,
    seat: tessera_authority::interaction_domain::SeatId,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut TextInputRec;
        if !rec.is_null() {
            (*rec).seat = seat;
        }
    }
}

/// Mark a text_input as enabled (it now wants IME input) and associate it with
/// the focused surface so enter/leave route correctly.
unsafe extern "C" fn text_input_enable(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut TextInputRec;
        if rec.is_null() || (*rec).current_surface.is_null() {
            return;
        }
        (*rec).pending = tessera_primitives::input::TextInputState {
            enabled: true,
            ..Default::default()
        };
    }
}

unsafe extern "C" fn text_input_disable(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut TextInputRec;
        if rec.is_null() || (*rec).current_surface.is_null() {
            return;
        }
        (*rec).pending = tessera_primitives::input::TextInputState::default();
    }
}

unsafe extern "C" fn text_input_set_surrounding_text(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    text: *const std::os::raw::c_char,
    cursor: i32,
    anchor: i32,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut TextInputRec;
        if rec.is_null() || (*rec).current_surface.is_null() || text.is_null() {
            return;
        }
        (*rec).pending.surrounding_text = Some(CStr::from_ptr(text).to_string_lossy().into_owned());
        (*rec).pending.cursor = cursor;
        (*rec).pending.anchor = anchor;
    }
}

unsafe extern "C" fn text_input_set_text_change_cause(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    cause: u32,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut TextInputRec;
        if !rec.is_null() && !(*rec).current_surface.is_null() {
            (*rec).pending.change_cause = cause;
        }
    }
}

unsafe extern "C" fn text_input_set_content_type(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    hint: u32,
    purpose: u32,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut TextInputRec;
        if !rec.is_null() && !(*rec).current_surface.is_null() {
            (*rec).pending.content_hint = hint;
            (*rec).pending.content_purpose = purpose;
        }
    }
}

unsafe extern "C" fn text_input_set_cursor_rectangle(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut TextInputRec;
        if !rec.is_null() && !(*rec).current_surface.is_null() {
            (*rec).pending.cursor_rect = Some((x, y, width, height));
        }
    }
}

unsafe extern "C" fn text_input_set_available_actions(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    available_actions: *mut ffi::wl_array,
) {
    unsafe {
        if available_actions.is_null()
            || !(*available_actions)
                .size
                .is_multiple_of(std::mem::size_of::<u32>())
        {
            ffi::wl_resource_post_error(
                resource,
                0, // zwp_text_input_v3.error.invalid_action
                c"set_available_actions: invalid array length".as_ptr(),
            );
            return;
        }
        let count = (*available_actions).size / std::mem::size_of::<u32>();
        if count > 0 && !(*available_actions).data.is_null() {
            let slice = std::slice::from_raw_parts((*available_actions).data as *const u32, count);
            let mut seen = std::collections::HashSet::with_capacity(count);
            for &action in slice {
                if action == 0 || !seen.insert(action) {
                    ffi::wl_resource_post_error(
                        resource,
                        0, // zwp_text_input_v3.error.invalid_action
                        c"set_available_actions: action none or duplicate action".as_ptr(),
                    );
                    return;
                }
            }
        }
    }
}

unsafe extern "C" fn text_input_show_input_panel(
    _client: *mut ffi::wl_client,
    _resource: *mut ffi::wl_resource,
) {
    // Hint for on-screen keyboard; ignored on hardware-keyboard sessions per spec.
}

unsafe extern "C" fn text_input_hide_input_panel(
    _client: *mut ffi::wl_client,
    _resource: *mut ffi::wl_resource,
) {
    // Hint for on-screen keyboard; ignored on hardware-keyboard sessions per spec.
}

unsafe extern "C" fn text_input_commit(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut TextInputRec;
        if rec.is_null() {
            return;
        }
        // The protocol serial is the number of commit requests received on
        // this object, including requests ignored while it has no focused
        // surface. Counting only focused commits desynchronizes clients after
        // a leave/enter race: the next input-method transaction is then
        // acknowledged with a serial the application considers stale.
        count_text_input_commit(&mut (*rec).commit_serial);
        if (*rec).current_surface.is_null() {
            return;
        }
        if (*rec).pending.enabled && another_text_input_is_enabled(rec, resource) {
            // text-input-v3 permits only one enabled object per seat. An
            // enable racing with an already active sibling is ignored in its
            // entirety and must not remain pending for a later commit.
            (*rec).pending = Default::default();
            return;
        }
        (*rec).current = apply_pending_text_input_state(&mut (*rec).pending);
        queue_text_input_state(rec);
    }
}

unsafe fn another_text_input_is_enabled(
    rec: *mut TextInputRec,
    resource: *mut ffi::wl_resource,
) -> bool {
    unsafe {
        let state = (*rec).state;
        if state.is_null() {
            return false;
        }
        (*state).text_inputs.iter().copied().any(|candidate| {
            if candidate.is_null() || candidate == resource {
                return false;
            }
            let other = ffi::wl_resource_get_user_data(candidate) as *mut TextInputRec;
            !other.is_null() && (*other).seat == (*rec).seat && (*other).current.enabled
        })
    }
}

unsafe fn queue_text_input_state(rec: *mut TextInputRec) {
    unsafe {
        let state = (*rec).state;
        if state.is_null() {
            return;
        }
        let Some(_guard) = crate::ActiveSeatGuard::enter(&mut *state, (*rec).seat) else {
            return;
        };
        if (*rec).current_surface != (*state).keyboard_focus {
            return;
        }
        let value = text_input_state_in_compositor_space(rec);
        let cursor_anchor = text_input_cursor_anchor(rec);
        route_or_queue_text_input_state(state, (*rec).seat, value, cursor_anchor);
    }
}

unsafe fn route_or_queue_text_input_state(
    state: *mut State,
    seat: tessera_authority::interaction_domain::SeatId,
    value: tessera_primitives::input::TextInputState,
    cursor_anchor: Option<TextInputCursorAnchor>,
) {
    unsafe {
        if !super::route_text_input_state(state, seat, value.clone(), cursor_anchor) {
            (*state).pending_text_input_states.push(value);
        }
    }
}

unsafe fn text_input_cursor_anchor(rec: *mut TextInputRec) -> Option<TextInputCursorAnchor> {
    unsafe {
        if rec.is_null() || !(*rec).current.enabled || (*rec).current_surface.is_null() {
            return None;
        }
        Some(TextInputCursorAnchor {
            surface: (*rec).current_surface,
            rect: (*rec).current.cursor_rect,
        })
    }
}

unsafe fn text_input_state_in_compositor_space(
    rec: *mut TextInputRec,
) -> tessera_primitives::input::TextInputState {
    unsafe {
        let mut value = (*rec).current.clone();
        if let Some((x, y, width, height)) = value.cursor_rect {
            let surface = ffi::wl_resource_get_user_data((*rec).current_surface) as *mut SurfaceRec;
            if !surface.is_null() {
                // The cursor rect is surface-local; publish it in compositor
                // space relative to the buffer's draw origin.
                let origin = crate::surface_draw_origin(&*surface);
                value.cursor_rect = Some((x + origin.x, y + origin.y, width, height));
            }
        }
        value
    }
}

pub(crate) unsafe fn current_text_input_state(
    state: *mut State,
    seat: tessera_authority::interaction_domain::SeatId,
) -> Option<tessera_primitives::input::TextInputState> {
    unsafe { current_text_input_context(state, seat).map(|(text_state, _)| text_state) }
}

pub(crate) unsafe fn current_text_input_context(
    state: *mut State,
    seat: tessera_authority::interaction_domain::SeatId,
) -> Option<(
    tessera_primitives::input::TextInputState,
    Option<TextInputCursorAnchor>,
)> {
    unsafe {
        let _guard = crate::ActiveSeatGuard::enter_existing(&mut *state, seat)?;
        let focus = (*state).keyboard_focus;
        if focus.is_null() {
            return None;
        }
        let resources = (*state).text_inputs.clone();
        resources.into_iter().find_map(|resource| {
            let rec = ffi::wl_resource_get_user_data(resource) as *mut TextInputRec;
            if rec.is_null()
                || (*rec).seat != seat
                || (*rec).current_surface != focus
                || !(*rec).current.enabled
            {
                None
            } else {
                Some((
                    text_input_state_in_compositor_space(rec),
                    text_input_cursor_anchor(rec),
                ))
            }
        })
    }
}

/// Send `enter` to the focused client's enabled text_inputs and `leave` to
/// those that lost focus. Called from `change_keyboard_focus`.
pub(crate) unsafe fn text_input_focus_changed(
    state: *mut State,
    old_focus: *mut ffi::wl_resource,
    new_focus: *mut ffi::wl_resource,
) {
    unsafe {
        if state.is_null() {
            return;
        }
        let seat = (*state).active_seat;
        // Clone resource pointers to avoid borrowing State across libwayland
        // calls. Leave is deliberately a separate phase from enter: when one
        // client owns multiple text-input objects, the protocol requires all
        // old-focus leave notifications to precede the new-focus enters.
        let entries: Vec<*mut ffi::wl_resource> = (*state).text_inputs.clone();
        let mut deactivate = false;
        for ti in entries.iter().copied() {
            if ti.is_null() {
                continue;
            }
            let ti_client = ffi::wl_resource_get_client(ti);
            let rec = ffi::wl_resource_get_user_data(ti) as *mut TextInputRec;
            if rec.is_null() || (*rec).seat != seat {
                continue;
            }
            if !old_focus.is_null() && ffi::wl_resource_get_client(old_focus) == ti_client {
                ffi::wl_resource_post_event(ti, ffi::ZWP_TEXT_INPUT_V3_LEAVE, old_focus);
                deactivate |= (*rec).current.enabled;
                (*rec).current_surface = std::ptr::null_mut();
                (*rec).pending = Default::default();
                (*rec).current = Default::default();
            }
        }
        if deactivate {
            route_or_queue_text_input_state(
                state,
                seat,
                tessera_primitives::input::TextInputState::default(),
                None,
            );
        }
        for ti in entries {
            if ti.is_null() {
                continue;
            }
            let ti_client = ffi::wl_resource_get_client(ti);
            let rec = ffi::wl_resource_get_user_data(ti) as *mut TextInputRec;
            if rec.is_null() || (*rec).seat != seat {
                continue;
            }
            if !new_focus.is_null() && ffi::wl_resource_get_client(new_focus) == ti_client {
                // Enter invalidates every state field even when this client
                // was not the immediately preceding focus owner.
                (*rec).pending = Default::default();
                (*rec).current = Default::default();
                (*rec).current_surface = new_focus;
                ffi::wl_resource_post_event(ti, ffi::ZWP_TEXT_INPUT_V3_ENTER, new_focus);
            }
        }
    }
}

pub(crate) unsafe fn forward_text_input_event(
    state: *mut State,
    event: &tessera_primitives::input::TextInputEvent,
) {
    unsafe {
        if state.is_null() || (*state).keyboard_focus.is_null() {
            return;
        }
        let focus = (*state).keyboard_focus;
        let client = ffi::wl_resource_get_client(focus);
        let targets: Vec<*mut ffi::wl_resource> = (*state)
            .text_inputs
            .iter()
            .copied()
            .filter(|r| !r.is_null() && ffi::wl_resource_get_client(*r) == client)
            .filter(|r| {
                let rec = ffi::wl_resource_get_user_data(*r) as *mut TextInputRec;
                !rec.is_null() && (*rec).current_surface == focus && (*rec).current.enabled
            })
            .collect();
        for target in targets {
            let rec = ffi::wl_resource_get_user_data(target) as *mut TextInputRec;
            match event {
                tessera_primitives::input::TextInputEvent::Preedit {
                    text,
                    cursor_begin,
                    cursor_end,
                } => {
                    let text = text.as_ref().and_then(|s| CString::new(s.as_str()).ok());
                    ffi::wl_resource_post_event(
                        target,
                        ffi::ZWP_TEXT_INPUT_V3_PREEDIT_STRING,
                        text.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
                        *cursor_begin,
                        *cursor_end,
                    );
                }
                tessera_primitives::input::TextInputEvent::Commit(text) => {
                    let text = text.as_ref().and_then(|s| CString::new(s.as_str()).ok());
                    ffi::wl_resource_post_event(
                        target,
                        ffi::ZWP_TEXT_INPUT_V3_COMMIT_STRING,
                        text.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
                    );
                }
                tessera_primitives::input::TextInputEvent::DeleteSurrounding {
                    before_length,
                    after_length,
                } => ffi::wl_resource_post_event(
                    target,
                    ffi::ZWP_TEXT_INPUT_V3_DELETE_SURROUNDING_TEXT,
                    *before_length,
                    *after_length,
                ),
                tessera_primitives::input::TextInputEvent::Done => ffi::wl_resource_post_event(
                    target,
                    ffi::ZWP_TEXT_INPUT_V3_DONE,
                    (*rec).commit_serial,
                ),
            }
        }
    }
}

// Raw zwp_text_input_v3 wire values. Check against generated client enums in tests.
fn sensitive_text_field(purpose: u32, hints: u32) -> bool {
    const PASSWORD: u32 = 8;
    const PIN: u32 = 9;
    const HIDDEN_TEXT: u32 = 0x40;
    const SENSITIVE_DATA: u32 = 0x80;
    matches!(purpose, PASSWORD | PIN) || hints & (HIDDEN_TEXT | SENSITIVE_DATA) != 0
}

/// Commit a bounded UTF-8 string directly via the active domain seat's live
/// `zwp_text_input_v3` session on `target_window`, without touching any other
/// seat's IME composition, surrounding text, or selection (Stage 4 / ADR-0299).
///
/// Reject missing, disabled or sensitive sessions before sending any event.
pub(crate) unsafe fn commit_agent_text_on_seat(
    state: *mut State,
    target_window: tessera_desktop::window::WindowId,
    text: &str,
) -> Result<(), String> {
    if text.is_empty() || text.len() > tessera_authority::authority::MAX_COMMIT_TEXT_BYTES {
        return Err("commit text length is out of range".into());
    }
    let c_text =
        CString::new(text).map_err(|_| "commit text must not contain NUL bytes".to_owned())?;
    unsafe {
        if state.is_null() || (*state).keyboard_focus.is_null() {
            return Err("no active keyboard focus for text-input-v3 commit".into());
        }
        let focus = (*state).keyboard_focus;
        let focus_rec = ffi::wl_resource_get_user_data(focus) as *mut SurfaceRec;
        let root = crate::surface_root_toplevel(focus_rec);
        if root.is_null() || (*root).window.id != target_window {
            return Err("domain seat keyboard focus is not on the target window".into());
        }
        let client = ffi::wl_resource_get_client(focus);
        let seat = (*state).active_seat;
        let targets: Vec<*mut ffi::wl_resource> = (*state)
            .text_inputs
            .iter()
            .copied()
            .filter(|r| !r.is_null() && ffi::wl_resource_get_client(*r) == client)
            .filter(|r| {
                let rec = ffi::wl_resource_get_user_data(*r) as *mut TextInputRec;
                !rec.is_null()
                    && (*rec).seat == seat
                    && (*rec).current_surface == focus
                    && (*rec).current.enabled
            })
            .collect();
        if targets.is_empty() {
            return Err("target window has no enabled text-input-v3 session on this seat".into());
        }
        for &target in &targets {
            let rec = ffi::wl_resource_get_user_data(target) as *mut TextInputRec;
            let current = &(*rec).current;
            if sensitive_text_field(current.content_purpose, current.content_hint) {
                return Err("target text-input-v3 session is sensitive".into());
            }
        }
        for target in targets {
            let rec = ffi::wl_resource_get_user_data(target) as *mut TextInputRec;
            ffi::wl_resource_post_event(
                target,
                ffi::ZWP_TEXT_INPUT_V3_COMMIT_STRING,
                c_text.as_ptr(),
            );
            ffi::wl_resource_post_event(target, ffi::ZWP_TEXT_INPUT_V3_DONE, (*rec).commit_serial);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensitive_fields_follow_the_wayland_wire_enums() {
        use wayland_protocols::wp::text_input::zv3::client::zwp_text_input_v3::{
            ContentHint as Hint, ContentPurpose as Purpose,
        };
        for purpose in [Purpose::Password, Purpose::Pin] {
            assert!(sensitive_text_field(purpose as u32, 0));
        }
        for purpose in [
            Purpose::Normal,
            Purpose::Date,
            Purpose::Time,
            Purpose::Terminal,
        ] {
            assert!(!sensitive_text_field(
                purpose as u32,
                Hint::Multiline.bits()
            ));
            for hint in [Hint::HiddenText, Hint::SensitiveData] {
                assert!(sensitive_text_field(
                    purpose as u32,
                    (hint | Hint::Multiline).bits()
                ));
            }
        }
    }

    #[test]
    fn commit_counter_advances_even_when_request_will_be_ignored() {
        let mut serial = 41;
        count_text_input_commit(&mut serial);
        assert_eq!(serial, 42);
        serial = u32::MAX;
        count_text_input_commit(&mut serial);
        assert_eq!(serial, 0);
    }

    #[test]
    fn committed_change_cause_is_one_shot_but_context_persists() {
        let mut pending = tessera_primitives::input::TextInputState {
            enabled: true,
            surrounding_text: Some("context".to_owned()),
            cursor: 7,
            anchor: 7,
            change_cause: 1,
            content_hint: 3,
            content_purpose: 13,
            cursor_rect: Some((10, 20, 2, 18)),
        };
        let current = apply_pending_text_input_state(&mut pending);
        assert_eq!(current.change_cause, 1);
        assert_eq!(pending.change_cause, 0);
        assert!(pending.enabled);
        assert_eq!(pending.surrounding_text.as_deref(), Some("context"));
        assert_eq!(pending.cursor_rect, Some((10, 20, 2, 18)));
    }
}
