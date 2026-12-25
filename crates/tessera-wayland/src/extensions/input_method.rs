use super::*;

use tessera_authority::interaction_domain::SeatId;
use tessera_primitives::input::ButtonState;
use tessera_primitives::input::TextInputEvent;
use tessera_primitives::input::TextInputState;

const MAX_SURROUNDING_TEXT_BYTES: usize = 4_000;

fn truncate_utf8_bytes(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

#[derive(Default)]
struct PendingInputMethodEdit {
    commit: Option<String>,
    preedit: Option<(String, i32, i32)>,
    delete: Option<(u32, u32)>,
}

struct InputMethodRec {
    state: *mut State,
    seat: SeatId,
    unavailable: bool,
    active: bool,
    done_count: u32,
    text_state: TextInputState,
    cursor_anchor: Option<TextInputCursorAnchor>,
    pending: PendingInputMethodEdit,
    popups: Vec<*mut ffi::wl_resource>,
    keyboard_grab: *mut ffi::wl_resource,
}

struct InputPopupRec {
    state: *mut State,
    seat: SeatId,
    input_method: *mut ffi::wl_resource,
    surface: *mut SurfaceRec,
    last_text_input_rectangle: Option<(i32, i32, i32, i32)>,
}

struct InputMethodKeyboardGrabRec {
    state: *mut State,
    input_method: *mut ffi::wl_resource,
}

struct VirtualKeyboardRec {
    state: *mut State,
    seat: SeatId,
    keymap_set: bool,
}

fn resource_belongs_to_client(
    resource: *mut ffi::wl_resource,
    client: *mut ffi::wl_client,
) -> bool {
    !resource.is_null() && unsafe { ffi::wl_resource_get_client(resource) == client }
}

/// Keyboard-grab ownership follows the grab resource, independently of the
/// active/deactivated text-input state carried on the input-method object.
fn keyboard_grab_owns_key_stream(
    _text_input_active: bool,
    keyboard_grab: *mut ffi::wl_resource,
) -> bool {
    !keyboard_grab.is_null()
}

static INPUT_METHOD_MANAGER_IMPL: ffi::zwp_input_method_manager_v2_interface_impl =
    ffi::zwp_input_method_manager_v2_interface_impl {
        get_input_method: input_method_manager_get,
        destroy: crate::res_destroy,
    };

static INPUT_METHOD_IMPL: ffi::zwp_input_method_v2_interface_impl =
    ffi::zwp_input_method_v2_interface_impl {
        commit_string: input_method_commit_string,
        set_preedit_string: input_method_set_preedit,
        delete_surrounding_text: input_method_delete_surrounding,
        commit: input_method_commit,
        get_input_popup_surface: input_method_get_popup,
        grab_keyboard: input_method_grab_keyboard,
        destroy: input_method_destroy,
    };

static INPUT_POPUP_IMPL: ffi::zwp_input_popup_surface_v2_interface_impl =
    ffi::zwp_input_popup_surface_v2_interface_impl {
        destroy: input_popup_destroy,
    };

static INPUT_METHOD_KEYBOARD_GRAB_IMPL: ffi::zwp_input_method_keyboard_grab_v2_interface_impl =
    ffi::zwp_input_method_keyboard_grab_v2_interface_impl {
        release: input_method_keyboard_grab_release,
    };

static VIRTUAL_KEYBOARD_MANAGER_IMPL: ffi::zwp_virtual_keyboard_manager_v1_interface_impl =
    ffi::zwp_virtual_keyboard_manager_v1_interface_impl {
        create_virtual_keyboard: virtual_keyboard_manager_create,
    };

static VIRTUAL_KEYBOARD_IMPL: ffi::zwp_virtual_keyboard_v1_interface_impl =
    ffi::zwp_virtual_keyboard_v1_interface_impl {
        keymap: virtual_keyboard_keymap,
        key: virtual_keyboard_key,
        modifiers: virtual_keyboard_modifiers,
        destroy: virtual_keyboard_destroy,
    };

pub(crate) unsafe extern "C" fn input_method_manager_bind(
    client: *mut ffi::wl_client,
    data: *mut c_void,
    version: u32,
    id: u32,
) {
    unsafe {
        let resource = ffi::checked_bound_resource_create(
            client,
            &ffi::zwp_input_method_manager_v2_interface,
            version,
            id,
        );
        if resource.is_null() {
            return;
        }
        ffi::wl_resource_set_implementation(
            resource,
            &INPUT_METHOD_MANAGER_IMPL as *const _ as *const c_void,
            data,
            None,
        );
    }
}

pub(crate) unsafe extern "C" fn virtual_keyboard_manager_bind(
    client: *mut ffi::wl_client,
    data: *mut c_void,
    version: u32,
    id: u32,
) {
    unsafe {
        let resource = ffi::checked_bound_resource_create(
            client,
            &ffi::zwp_virtual_keyboard_manager_v1_interface,
            version,
            id,
        );
        if resource.is_null() {
            return;
        }
        ffi::wl_resource_set_implementation(
            resource,
            &VIRTUAL_KEYBOARD_MANAGER_IMPL as *const _ as *const c_void,
            data,
            None,
        );
    }
}

unsafe extern "C" fn input_method_manager_get(
    client: *mut ffi::wl_client,
    manager: *mut ffi::wl_resource,
    seat_resource: *mut ffi::wl_resource,
    id: u32,
) {
    unsafe {
        let state = ffi::wl_resource_get_user_data(manager) as *mut State;
        if state.is_null() {
            return;
        }
        let Some(advertised_seat) = (*state).seat_for_resource(seat_resource) else {
            return;
        };
        let Some(_guard) =
            crate::ActiveSeatGuard::for_client_seat_resource(state, client, seat_resource, true)
        else {
            return;
        };
        let seat = (*state).active_seat;
        let unavailable = !active_input_method(state, seat).is_null();
        let resource = ffi::checked_child_resource_create(
            client,
            manager,
            &ffi::zwp_input_method_v2_interface,
            id,
        );
        if resource.is_null() {
            return;
        }
        let rec = Box::into_raw(Box::new(InputMethodRec {
            state,
            seat,
            unavailable,
            active: false,
            done_count: 0,
            text_state: TextInputState::default(),
            cursor_anchor: None,
            pending: PendingInputMethodEdit::default(),
            popups: Vec::new(),
            keyboard_grab: std::ptr::null_mut(),
        }));
        ffi::wl_resource_set_implementation(
            resource,
            &INPUT_METHOD_IMPL as *const _ as *const c_void,
            rec.cast(),
            Some(input_method_resource_destroy),
        );
        (*state).track_routed_seat_resource(resource, advertised_seat, seat);
        (*state).input_methods.push(resource);
        if unavailable {
            ffi::wl_resource_post_event(resource, ffi::ZWP_INPUT_METHOD_V2_UNAVAILABLE);
            return;
        }
        if !(*state).session_lock_phase.is_active()
            && let Some((current, cursor_anchor)) = super::current_text_input_context(state, seat)
        {
            publish_text_input_state(resource, current, cursor_anchor);
        }
    }
}

unsafe fn active_input_method(state: *mut State, seat: SeatId) -> *mut ffi::wl_resource {
    unsafe {
        if state.is_null() {
            return std::ptr::null_mut();
        }
        (*state)
            .seat_runtime(seat)
            .into_iter()
            .flat_map(|runtime| runtime.input_methods.iter().copied())
            .find(|resource| {
                if resource.is_null() {
                    return false;
                }
                let rec = ffi::wl_resource_get_user_data(*resource) as *mut InputMethodRec;
                !rec.is_null() && !(*rec).unavailable
            })
            .unwrap_or(std::ptr::null_mut())
    }
}

pub(crate) unsafe fn route_text_input_state(
    state: *mut State,
    seat: SeatId,
    text_state: TextInputState,
    cursor_anchor: Option<TextInputCursorAnchor>,
) -> bool {
    unsafe {
        if (*state).session_lock_phase.is_active() && text_state.enabled {
            return false;
        }
        let input_method = active_input_method(state, seat);
        if input_method.is_null() {
            return false;
        }
        publish_text_input_state(input_method, text_state, cursor_anchor);
        true
    }
}

unsafe fn publish_text_input_state(
    input_method: *mut ffi::wl_resource,
    text_state: TextInputState,
    cursor_anchor: Option<TextInputCursorAnchor>,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(input_method) as *mut InputMethodRec;
        if rec.is_null() || (*rec).unavailable {
            return;
        }
        let was_active = (*rec).active;
        if !text_state.enabled {
            if was_active {
                ffi::wl_resource_post_event(input_method, ffi::ZWP_INPUT_METHOD_V2_DEACTIVATE);
                send_input_method_done(input_method, rec);
            }
            (*rec).active = false;
            (*rec).text_state = TextInputState::default();
            (*rec).cursor_anchor = None;
            (*rec).pending = PendingInputMethodEdit::default();
            update_input_popup_positions((*rec).state, (*rec).seat, true);
            return;
        }

        if !was_active {
            (*rec).pending = PendingInputMethodEdit::default();
            ffi::wl_resource_post_event(input_method, ffi::ZWP_INPUT_METHOD_V2_ACTIVATE);
        }
        if let Some(text) = text_state.surrounding_text.as_deref()
            && let Ok(text) = CString::new(truncate_utf8_bytes(text, MAX_SURROUNDING_TEXT_BYTES))
        {
            let len = text.as_bytes().len() as i32;
            ffi::wl_resource_post_event(
                input_method,
                ffi::ZWP_INPUT_METHOD_V2_SURROUNDING_TEXT,
                text.as_ptr(),
                text_state.cursor.clamp(0, len) as u32,
                text_state.anchor.clamp(0, len) as u32,
            );
        }
        ffi::wl_resource_post_event(
            input_method,
            ffi::ZWP_INPUT_METHOD_V2_TEXT_CHANGE_CAUSE,
            text_state.change_cause,
        );
        ffi::wl_resource_post_event(
            input_method,
            ffi::ZWP_INPUT_METHOD_V2_CONTENT_TYPE,
            text_state.content_hint,
            text_state.content_purpose,
        );
        (*rec).active = true;
        (*rec).text_state = text_state;
        (*rec).cursor_anchor = cursor_anchor;
        send_input_method_done(input_method, rec);
        update_input_popup_positions((*rec).state, (*rec).seat, true);
    }
}

unsafe fn send_input_method_done(input_method: *mut ffi::wl_resource, rec: *mut InputMethodRec) {
    unsafe {
        (*rec).done_count = (*rec).done_count.wrapping_add(1);
        ffi::wl_resource_post_event(input_method, ffi::ZWP_INPUT_METHOD_V2_DONE);
    }
}

unsafe extern "C" fn input_method_commit_string(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    text: *const std::os::raw::c_char,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut InputMethodRec;
        if rec.is_null() || (*rec).unavailable || text.is_null() {
            return;
        }
        (*rec).pending.commit = Some(CStr::from_ptr(text).to_string_lossy().into_owned());
    }
}

unsafe extern "C" fn input_method_set_preedit(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    text: *const std::os::raw::c_char,
    cursor_begin: i32,
    cursor_end: i32,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut InputMethodRec;
        if rec.is_null() || (*rec).unavailable || text.is_null() {
            return;
        }
        (*rec).pending.preedit = Some((
            CStr::from_ptr(text).to_string_lossy().into_owned(),
            cursor_begin,
            cursor_end,
        ));
    }
}

unsafe extern "C" fn input_method_delete_surrounding(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    before_length: u32,
    after_length: u32,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut InputMethodRec;
        if rec.is_null() || (*rec).unavailable {
            return;
        }
        (*rec).pending.delete = Some((before_length, after_length));
    }
}

unsafe extern "C" fn input_method_commit(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    _serial: u32,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut InputMethodRec;
        if rec.is_null() || (*rec).unavailable {
            return;
        }
        let pending = std::mem::take(&mut (*rec).pending);
        if !(*rec).active {
            return;
        }
        let state = (*rec).state;
        if state.is_null() || (*state).session_lock_phase.is_active() {
            return;
        }
        // A stale serial means the input method based this transaction on an
        // older text-input state. The protocol still requires the compositor
        // to apply the staged text edits; only the input-method object's
        // current state must remain unchanged, and this path does not mutate
        // that state.
        let Some(_guard) = crate::ActiveSeatGuard::enter(&mut *state, (*rec).seat) else {
            return;
        };
        if let Some((text, cursor_begin, cursor_end)) = pending.preedit {
            super::forward_text_input_event(
                state,
                &TextInputEvent::Preedit {
                    text: Some(text),
                    cursor_begin,
                    cursor_end,
                },
            );
        }
        if let Some((before_length, after_length)) = pending.delete {
            super::forward_text_input_event(
                state,
                &TextInputEvent::DeleteSurrounding {
                    before_length,
                    after_length,
                },
            );
        }
        if let Some(text) = pending.commit {
            super::forward_text_input_event(state, &TextInputEvent::Commit(Some(text)));
        }
        super::forward_text_input_event(state, &TextInputEvent::Done);
    }
}

unsafe extern "C" fn input_method_get_popup(
    client: *mut ffi::wl_client,
    input_method: *mut ffi::wl_resource,
    id: u32,
    surface_resource: *mut ffi::wl_resource,
) {
    unsafe {
        let input_method_rec = ffi::wl_resource_get_user_data(input_method) as *mut InputMethodRec;
        if input_method_rec.is_null() || (*input_method_rec).unavailable {
            return;
        }
        let surface = ffi::wl_resource_get_user_data(surface_resource) as *mut SurfaceRec;
        if surface.is_null() {
            return;
        }
        if crate::surface_has_role(&*surface) {
            ffi::wl_resource_post_error(
                input_method,
                ffi::ZWP_INPUT_METHOD_V2_ERROR_ROLE,
                c"wl_surface already has a role".as_ptr(),
            );
            return;
        }
        let resource = ffi::checked_child_resource_create(
            client,
            input_method,
            &ffi::zwp_input_popup_surface_v2_interface,
            id,
        );
        if resource.is_null() {
            return;
        }
        let rec = Box::into_raw(Box::new(InputPopupRec {
            state: (*input_method_rec).state,
            seat: (*input_method_rec).seat,
            input_method,
            surface,
            last_text_input_rectangle: None,
        }));
        ffi::wl_resource_set_implementation(
            resource,
            &INPUT_POPUP_IMPL as *const _ as *const c_void,
            rec.cast(),
            Some(input_popup_resource_destroy),
        );
        (*surface).input_popup_role = true;
        (*surface).input_popup_surface = rec.cast();
        (*input_method_rec).popups.push(resource);
        (*(*input_method_rec).state).track_seat_resource(resource, (*input_method_rec).seat);
        update_input_popup_positions((*input_method_rec).state, (*input_method_rec).seat, true);
    }
}

unsafe extern "C" fn input_popup_destroy(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
) {
    unsafe { ffi::wl_resource_destroy(resource) };
}

unsafe extern "C" fn input_popup_resource_destroy(resource: *mut ffi::wl_resource) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut InputPopupRec;
        if rec.is_null() {
            return;
        }
        if !(*rec).surface.is_null() {
            (*(*rec).surface).input_popup_surface = std::ptr::null_mut();
        }
        if !(*rec).input_method.is_null() {
            let input_method_rec =
                ffi::wl_resource_get_user_data((*rec).input_method) as *mut InputMethodRec;
            if !input_method_rec.is_null() {
                (*input_method_rec)
                    .popups
                    .retain(|candidate| *candidate != resource);
            }
        }
        if !(*rec).state.is_null() {
            (*(*rec).state).untrack_seat_resource(resource);
        }
        drop(Box::from_raw(rec));
    }
}

unsafe extern "C" fn input_method_grab_keyboard(
    client: *mut ffi::wl_client,
    input_method: *mut ffi::wl_resource,
    id: u32,
) {
    unsafe {
        let input_method_rec = ffi::wl_resource_get_user_data(input_method) as *mut InputMethodRec;
        if input_method_rec.is_null() || (*input_method_rec).unavailable {
            return;
        }
        if !(*input_method_rec).keyboard_grab.is_null() {
            ffi::wl_resource_destroy((*input_method_rec).keyboard_grab);
        }
        let resource = ffi::checked_child_resource_create(
            client,
            input_method,
            &ffi::zwp_input_method_keyboard_grab_v2_interface,
            id,
        );
        if resource.is_null() {
            return;
        }
        let rec = Box::into_raw(Box::new(InputMethodKeyboardGrabRec {
            state: (*input_method_rec).state,
            input_method,
        }));
        ffi::wl_resource_set_implementation(
            resource,
            &INPUT_METHOD_KEYBOARD_GRAB_IMPL as *const _ as *const c_void,
            rec.cast(),
            Some(input_method_keyboard_grab_resource_destroy),
        );
        (*input_method_rec).keyboard_grab = resource;
        (*(*input_method_rec).state).track_seat_resource(resource, (*input_method_rec).seat);
        let state = (*input_method_rec).state;
        let Some(_guard) = crate::ActiveSeatGuard::enter(&mut *state, (*input_method_rec).seat)
        else {
            return;
        };
        let modifiers = (*state)
            .keyboard
            .as_ref()
            .map(crate::keyboard::Keyboard::modifiers)
            .unwrap_or(((*state).depressed_mods.0, 0, 0, 0));
        if let Some(keyboard) = (*state).keyboard.as_ref()
            && let Ok(fd) = keyboard.dup_keymap_fd()
        {
            ffi::wl_resource_post_event(
                resource,
                ffi::ZWP_INPUT_METHOD_KEYBOARD_GRAB_V2_KEYMAP,
                ffi::WL_KEYBOARD_KEYMAP_FORMAT_XKB_V1,
                fd,
                keyboard.keymap_size() as u32,
            );
        }
        let repeat = (*state).keyboard_repeat;
        ffi::wl_resource_post_event(
            resource,
            ffi::ZWP_INPUT_METHOD_KEYBOARD_GRAB_V2_REPEAT_INFO,
            repeat.repeat_rate as i32,
            repeat.repeat_delay_ms as i32,
        );
        // A grab can be created while one or more modifiers are already
        // physically held. input-method-v2 has no wl_keyboard.enter-style
        // pressed-key array, so seed its xkb shadow with the authoritative
        // modifier snapshot before the first key event.
        let serial = ffi::wl_display_next_serial((*state).display);
        ffi::wl_resource_post_event(
            resource,
            ffi::ZWP_INPUT_METHOD_KEYBOARD_GRAB_V2_MODIFIERS,
            serial,
            modifiers.0,
            modifiers.1,
            modifiers.2,
            modifiers.3,
        );
    }
}

unsafe extern "C" fn input_method_keyboard_grab_release(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
) {
    unsafe { ffi::wl_resource_destroy(resource) };
}

unsafe extern "C" fn input_method_keyboard_grab_resource_destroy(resource: *mut ffi::wl_resource) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut InputMethodKeyboardGrabRec;
        if rec.is_null() {
            return;
        }
        if !(*rec).input_method.is_null() {
            let input_method_rec =
                ffi::wl_resource_get_user_data((*rec).input_method) as *mut InputMethodRec;
            if !input_method_rec.is_null() && (*input_method_rec).keyboard_grab == resource {
                (*input_method_rec).keyboard_grab = std::ptr::null_mut();
                // Releasing a grab need not destroy its virtual keyboard.
                // Finish the old forwarded stream before direct routing resumes.
                let state = (*rec).state;
                if !state.is_null()
                    && let Some(_guard) = crate::ActiveSeatGuard::enter_existing(
                        &mut *state,
                        (*input_method_rec).seat,
                    )
                {
                    let client = ffi::wl_resource_get_client(resource);
                    let keyboards = (*state).virtual_keyboards.clone();
                    for keyboard in keyboards {
                        if resource_belongs_to_client(keyboard, client) {
                            retire_virtual_keyboard(&mut *state, keyboard);
                        }
                    }
                }
            }
        }
        if !(*rec).state.is_null() {
            (*(*rec).state).untrack_seat_resource(resource);
        }
        drop(Box::from_raw(rec));
    }
}

pub(crate) unsafe fn input_method_grab_key(
    state: *mut State,
    evdev_code: u32,
    button_state: ButtonState,
    outcome: crate::keyboard::KeyOutcome,
    time: u32,
) -> bool {
    unsafe {
        if (*state).session_lock_phase.is_active() {
            return false;
        }
        let seat = (*state).active_seat;
        let input_method = active_input_method(state, seat);
        if input_method.is_null() {
            return false;
        }
        let rec = ffi::wl_resource_get_user_data(input_method) as *mut InputMethodRec;
        if rec.is_null() || !keyboard_grab_owns_key_stream((*rec).active, (*rec).keyboard_grab) {
            return false;
        }
        // A zwp_input_method_keyboard_grab_v2 owns the hardware key stream
        // for its whole resource lifetime, not only while a text-input field
        // is active. In particular, focus changes publish deactivate/activate
        // on a different client connection: a modifier may be pressed before
        // that boundary and released during it. Bypassing the grab while
        // inactive would strand the modifier in the input method's XKB state
        // (Super+Tab window switching used to leave Super stuck, after which
        // foot composition was swallowed). The input method forwards keys it
        // does not consume through virtual-keyboard-v1.
        let serial = ffi::wl_display_next_serial((*state).display);
        // The grab closely follows wl_keyboard v6. Preserve the core
        // wl_keyboard ordering contract: key first, then the modifier state
        // resulting from that key. Sending modifiers first made two-modifier
        // chords order-dependent in input-method xkb shadows.
        ffi::wl_resource_post_event(
            (*rec).keyboard_grab,
            ffi::ZWP_INPUT_METHOD_KEYBOARD_GRAB_V2_KEY,
            serial,
            time,
            evdev_code,
            u32::from(button_state.is_pressed()),
        );
        ffi::wl_resource_post_event(
            (*rec).keyboard_grab,
            ffi::ZWP_INPUT_METHOD_KEYBOARD_GRAB_V2_MODIFIERS,
            serial,
            outcome.depressed,
            outcome.latched,
            outcome.locked,
            outcome.group,
        );
        true
    }
}

unsafe extern "C" fn virtual_keyboard_manager_create(
    client: *mut ffi::wl_client,
    manager: *mut ffi::wl_resource,
    seat_resource: *mut ffi::wl_resource,
    id: u32,
) {
    unsafe {
        let state = ffi::wl_resource_get_user_data(manager) as *mut State;
        if state.is_null() {
            return;
        }
        let Some(advertised_seat) = (*state).seat_for_resource(seat_resource) else {
            return;
        };
        let Some(_guard) =
            crate::ActiveSeatGuard::for_client_seat_resource(state, client, seat_resource, true)
        else {
            return;
        };
        let seat = (*state).active_seat;
        let resource = ffi::checked_child_resource_create(
            client,
            manager,
            &ffi::zwp_virtual_keyboard_v1_interface,
            id,
        );
        if resource.is_null() {
            return;
        }
        let rec = Box::into_raw(Box::new(VirtualKeyboardRec {
            state,
            seat,
            keymap_set: false,
        }));
        ffi::wl_resource_set_implementation(
            resource,
            &VIRTUAL_KEYBOARD_IMPL as *const _ as *const c_void,
            rec.cast(),
            Some(virtual_keyboard_resource_destroy),
        );
        (*state).track_routed_seat_resource(resource, advertised_seat, seat);
        (*state).virtual_keyboards.push(resource);
    }
}

unsafe fn virtual_keyboard_authorized(
    resource: *mut ffi::wl_resource,
) -> Option<*mut VirtualKeyboardRec> {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut VirtualKeyboardRec;
        if rec.is_null() || (*rec).state.is_null() {
            return None;
        }
        if (*(*rec).state).session_lock_phase.is_active() {
            return None;
        }
        let input_method = active_input_method((*rec).state, (*rec).seat);
        if input_method.is_null()
            || ffi::wl_resource_get_client(input_method) != ffi::wl_resource_get_client(resource)
        {
            return None;
        }
        Some(rec)
    }
}

unsafe extern "C" fn virtual_keyboard_keymap(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    format: u32,
    fd: i32,
    size: u32,
) {
    unsafe {
        let rec = virtual_keyboard_authorized(resource);
        if let Some(rec) = rec {
            (*rec).keymap_set =
                format == ffi::WL_KEYBOARD_KEYMAP_FORMAT_XKB_V1 && size > 0 && size <= 1_048_576;
        }
        crate::libc_close(fd);
    }
}

unsafe extern "C" fn virtual_keyboard_key(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    time: u32,
    key: u32,
    key_state: u32,
) {
    unsafe {
        let Some(rec) = virtual_keyboard_authorized(resource) else {
            return;
        };
        if !(*rec).keymap_set {
            ffi::wl_resource_post_error(
                resource,
                ffi::ZWP_VIRTUAL_KEYBOARD_V1_ERROR_NO_KEYMAP,
                c"virtual keyboard keymap was not set".as_ptr(),
            );
            return;
        }
        if key_state > 1 || key > 0x2ff {
            return;
        }
        let state = (*rec).state;
        let Some(_guard) = crate::ActiveSeatGuard::enter(&mut *state, (*rec).seat) else {
            return;
        };
        // virtual-keyboard-v1 is a client-facing logical stream, not a raw
        // evdev replay channel. Reject duplicate presses and orphan releases
        // before posting wl_keyboard.key. This also collapses host-generated
        // repeats: wl_keyboard clients repeat from repeat_info after the one
        // legal press.
        if !crate::keyboard::apply_logical_key_state(
            &mut (*state).client_pressed_keys,
            crate::keyboard::KeySource::Virtual(resource),
            key,
            key_state == 1,
        ) {
            return;
        }
        if (*state).keyboard_focus.is_null() {
            return;
        }
        let serial = ffi::wl_display_next_serial((*state).display);
        let focus_client = ffi::wl_resource_get_client((*state).keyboard_focus);
        for keyboard in (*state)
            .keyboard_resources
            .iter()
            .copied()
            .filter(|keyboard| resource_belongs_to_client(*keyboard, focus_client))
        {
            ffi::wl_resource_post_event(
                keyboard,
                ffi::WL_KEYBOARD_KEY,
                serial,
                time,
                key,
                key_state,
            );
        }
    }
}

unsafe extern "C" fn virtual_keyboard_modifiers(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    depressed: u32,
    latched: u32,
    locked: u32,
    group: u32,
) {
    unsafe {
        let Some(rec) = virtual_keyboard_authorized(resource) else {
            return;
        };
        if !(*rec).keymap_set {
            ffi::wl_resource_post_error(
                resource,
                ffi::ZWP_VIRTUAL_KEYBOARD_V1_ERROR_NO_KEYMAP,
                c"virtual keyboard keymap was not set".as_ptr(),
            );
            return;
        }
        let state = (*rec).state;
        let Some(_guard) = crate::ActiveSeatGuard::enter(&mut *state, (*rec).seat) else {
            return;
        };
        if (*state).keyboard_focus.is_null() {
            return;
        }
        let serial = ffi::wl_display_next_serial((*state).display);
        let focus_client = ffi::wl_resource_get_client((*state).keyboard_focus);
        for keyboard in (*state)
            .keyboard_resources
            .iter()
            .copied()
            .filter(|keyboard| resource_belongs_to_client(*keyboard, focus_client))
        {
            ffi::wl_resource_post_event(
                keyboard,
                ffi::WL_KEYBOARD_MODIFIERS,
                serial,
                depressed,
                latched,
                locked,
                group,
            );
        }
    }
}

unsafe extern "C" fn virtual_keyboard_destroy(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
) {
    unsafe { ffi::wl_resource_destroy(resource) };
}

/// Close the disconnected keyboard's client-visible sequences without
/// mutating physical XKB or delivering a key to a different seat.
fn retire_virtual_keyboard(state: &mut State, resource: *mut ffi::wl_resource) {
    let owner = crate::keyboard::KeySource::Virtual(resource);
    let mut released = Vec::new();
    state.client_pressed_keys.retain(|&key, source| {
        if *source == owner {
            released.push(key);
            return false;
        }
        true
    });
    if state.keyboard_focus.is_null() || state.session_lock_phase.is_active() {
        return;
    }
    let mods = state
        .keyboard
        .as_ref()
        .map(crate::keyboard::Keyboard::modifiers)
        .unwrap_or((state.depressed_mods.0, 0, 0, 0));
    let time = crate::monotonic_ms();
    // SAFETY: the seat guard selects the live seat. Focus and keyboard
    // resources are removed by their destroy callbacks on this thread.
    unsafe {
        let client = ffi::wl_resource_get_client(state.keyboard_focus);
        for code in released {
            let serial = ffi::wl_display_next_serial(state.display);
            for &k in &state.keyboard_resources {
                if resource_belongs_to_client(k, client) {
                    ffi::wl_resource_post_event(k, ffi::WL_KEYBOARD_KEY, serial, time, code, 0u32);
                }
            }
        }
        // A modifier-only virtual update may have no associated key edge.
        let serial = ffi::wl_display_next_serial(state.display);
        for &k in &state.keyboard_resources {
            if resource_belongs_to_client(k, client) {
                ffi::wl_resource_post_event(
                    k,
                    ffi::WL_KEYBOARD_MODIFIERS,
                    serial,
                    mods.0,
                    mods.1,
                    mods.2,
                    mods.3,
                );
            }
        }
    }
}

unsafe extern "C" fn virtual_keyboard_resource_destroy(resource: *mut ffi::wl_resource) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut VirtualKeyboardRec;
        if rec.is_null() {
            return;
        }
        if !(*rec).state.is_null() {
            let guard = crate::ActiveSeatGuard::enter_existing(&mut *(*rec).state, (*rec).seat);
            if guard.is_some() && (*rec).keymap_set {
                retire_virtual_keyboard(&mut *(*rec).state, resource);
            }
            (*(*rec).state)
                .virtual_keyboards
                .retain(|candidate| *candidate != resource);
            (*(*rec).state).untrack_seat_resource(resource);
        }
        drop(Box::from_raw(rec));
    }
}

unsafe extern "C" fn input_method_destroy(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
) {
    unsafe { ffi::wl_resource_destroy(resource) };
}

unsafe extern "C" fn input_method_resource_destroy(resource: *mut ffi::wl_resource) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut InputMethodRec;
        if rec.is_null() {
            return;
        }
        let state = (*rec).state;
        let seat = (*rec).seat;
        let client = ffi::wl_resource_get_client(resource);
        let grab = std::mem::replace(&mut (*rec).keyboard_grab, std::ptr::null_mut());
        let popups = std::mem::take(&mut (*rec).popups);
        if !grab.is_null() {
            ffi::wl_resource_destroy(grab);
        }
        for popup in popups {
            if !popup.is_null() {
                ffi::wl_resource_destroy(popup);
            }
        }
        if !state.is_null() {
            let Some(_guard) = crate::ActiveSeatGuard::enter_existing(&mut *state, seat) else {
                (*state).untrack_seat_resource(resource);
                drop(Box::from_raw(rec));
                return;
            };
            (*state)
                .input_methods
                .retain(|candidate| *candidate != resource);
            let virtual_keyboards = (*state)
                .virtual_keyboards
                .iter()
                .copied()
                .filter(|keyboard| {
                    !(*rec).unavailable && resource_belongs_to_client(*keyboard, client)
                })
                .collect::<Vec<_>>();
            for keyboard in virtual_keyboards {
                ffi::wl_resource_destroy(keyboard);
            }
            (*state).untrack_seat_resource(resource);
            if !(*rec).unavailable
                && let Some(current) = super::current_text_input_state(state, seat)
            {
                (*state).pending_text_input_states.push(current);
            }
        }
        drop(Box::from_raw(rec));
    }
}

pub(crate) unsafe fn input_popup_surface_destroyed(surface: *mut SurfaceRec) {
    unsafe {
        if surface.is_null() || (*surface).input_popup_surface.is_null() {
            return;
        }
        let popup = (*surface).input_popup_surface as *mut InputPopupRec;
        (*popup).surface = std::ptr::null_mut();
        (*surface).input_popup_surface = std::ptr::null_mut();
    }
}

pub(crate) unsafe fn input_popup_surface_committed(surface: *mut SurfaceRec) {
    unsafe {
        if surface.is_null() || (*surface).input_popup_surface.is_null() {
            return;
        }
        let popup = (*surface).input_popup_surface as *mut InputPopupRec;
        update_input_popup_positions((*popup).state, (*popup).seat, true);
    }
}

pub(crate) unsafe fn input_popup_resources(
    state: *mut State,
    seat: SeatId,
) -> Vec<*mut ffi::wl_resource> {
    unsafe {
        if state.is_null() || (*state).session_lock_phase.is_active() {
            return Vec::new();
        }
        let input_method = active_input_method(state, seat);
        if input_method.is_null() {
            return Vec::new();
        }
        let rec = ffi::wl_resource_get_user_data(input_method) as *mut InputMethodRec;
        if rec.is_null() || !(*rec).active {
            return Vec::new();
        }
        // The text-input rectangle is surface-local. Recompute its compositor
        // position at presentation time so moving the focused window also
        // moves the input-method popup, even when the client has not committed
        // another text-input state.
        update_input_popup_positions(state, seat, false);
        (*rec)
            .popups
            .iter()
            .copied()
            .filter_map(|popup_resource| {
                let popup = ffi::wl_resource_get_user_data(popup_resource) as *mut InputPopupRec;
                if popup.is_null() || (*popup).surface.is_null() {
                    None
                } else {
                    Some((*(*popup).surface).resource)
                }
            })
            .collect()
    }
}

impl crate::Server {
    /// Attach a new supervised Wayland input-method generation and return its
    /// pre-authenticated client endpoint (ADR-0307).
    ///
    /// Any previous generation is disconnected first so at most one supervised
    /// input method exists and its grabs, popups, and virtual keyboards are
    /// cleanly retired. The connection is bound to
    /// `Principal::component("tessera-input-method")`, granting strictly
    /// `Action::InputInject` (`zwp_input_method_manager_v2` and
    /// `zwp_virtual_keyboard_manager_v1`) while keeping the public socket
    /// fail-closed.
    pub fn connect_input_method_client(
        &mut self,
    ) -> std::io::Result<std::os::unix::net::UnixStream> {
        self.disconnect_input_method_client();
        let (server, client) = std::os::unix::net::UnixStream::pair()?;
        let id = crate::server::attach_client(&mut self.state, server, None)?;
        // SO_PEERCRED on a socket pair names its creator; the endpoint is
        // handed to a child, so that PID is not its identity.
        self.state.client_process_ids.remove(&id);
        let raw = self
            .state
            .clients
            .iter()
            .find_map(|(raw, candidate)| (*candidate == id).then_some(*raw))
            .ok_or_else(|| std::io::Error::other("input method client was not registered"))?;
        let principal = tessera_authority::authority::Principal::component("tessera-input-method")
            .map_err(std::io::Error::other)?;
        self.set_client_principal(id, principal);
        self.state.input_method_client = raw as *mut ffi::wl_client;
        self.state.input_method_generation = self.state.input_method_generation.wrapping_add(1);
        log::info!(
            "[server] input method generation {} attached",
            self.state.input_method_generation
        );
        Ok(client)
    }

    /// Disconnect the current supervised input-method generation, destroying
    /// all of its protocol objects (input method, keyboard grab, popups,
    /// virtual keyboards). No-op without one.
    pub fn disconnect_input_method_client(&mut self) {
        let client = self.state.input_method_client;
        if client.is_null() {
            return;
        }
        self.state.input_method_client = std::ptr::null_mut();
        unsafe { ffi::wl_client_destroy(client) };
        log::info!(
            "[server] input method generation {} disconnected",
            self.state.input_method_generation
        );
    }

    /// Whether a supervised input-method generation is currently connected.
    pub fn input_method_client_connected(&self) -> bool {
        !self.state.input_method_client.is_null()
    }

    /// Monotonically increasing generation counter of the supervised input
    /// method connection.
    pub fn input_method_generation(&self) -> u64 {
        self.state.input_method_generation
    }
}

fn input_popup_position(
    anchor: tessera_primitives::Rect,
    popup_size: tessera_primitives::Size,
    output: tessera_primitives::Rect,
) -> tessera_primitives::Point {
    let max_x = output
        .origin
        .x
        .saturating_add(output.size.w.saturating_sub(popup_size.w).max(0));
    let max_y = output
        .origin
        .y
        .saturating_add(output.size.h.saturating_sub(popup_size.h).max(0));
    let below = anchor.origin.y.saturating_add(anchor.size.h);
    let above = anchor.origin.y.saturating_sub(popup_size.h);
    let output_bottom = output.origin.y.saturating_add(output.size.h);
    let popup_y = if below.saturating_add(popup_size.h) <= output_bottom {
        below
    } else {
        above
    };
    tessera_primitives::Point {
        x: anchor.origin.x.clamp(output.origin.x, max_x),
        y: popup_y.clamp(output.origin.y, max_y),
    }
}

fn input_popup_anchor(
    rect: Option<(i32, i32, i32, i32)>,
    surface_origin: tessera_primitives::Point,
    surface_size: tessera_primitives::Size,
) -> tessera_primitives::Rect {
    match rect {
        Some((x, y, width, height)) => tessera_primitives::Rect::new(
            x.saturating_add(surface_origin.x),
            y.saturating_add(surface_origin.y),
            width.max(1),
            height.max(1),
        ),
        // Match the established wlroots/Sway fallback: without cursor
        // rectangle support, bind the popup to the current text surface's
        // whole logical area. This is less precise than a caret but, crucially,
        // can never retain the previous focus's coordinates.
        None => tessera_primitives::Rect::new(
            surface_origin.x,
            surface_origin.y,
            surface_size.w.max(1),
            surface_size.h.max(1),
        ),
    }
}

unsafe fn update_input_popup_positions(state: *mut State, seat: SeatId, force_notify: bool) {
    unsafe {
        let input_method = active_input_method(state, seat);
        if input_method.is_null() {
            return;
        }
        let rec = ffi::wl_resource_get_user_data(input_method) as *mut InputMethodRec;
        if rec.is_null() || !(*rec).active {
            return;
        }
        let (anchor, cursor_rectangle) = if let Some(cursor_anchor) = (*rec).cursor_anchor {
            let surface = ffi::wl_resource_get_user_data(cursor_anchor.surface) as *mut SurfaceRec;
            if surface.is_null() {
                return;
            }
            let origin = crate::surface_draw_origin(&*surface);
            let size = crate::surface_logical_size(&*surface);
            let cursor_rectangle = cursor_anchor.rect.map(|(x, y, width, height)| {
                (
                    x.saturating_add(origin.x),
                    y.saturating_add(origin.y),
                    width,
                    height,
                )
            });
            (
                input_popup_anchor(cursor_anchor.rect, origin, size),
                cursor_rectangle,
            )
        } else {
            let Some(rect) = (*rec).text_state.cursor_rect else {
                return;
            };
            (
                input_popup_anchor(
                    Some(rect),
                    tessera_primitives::Point { x: 0, y: 0 },
                    tessera_primitives::Size { w: 1, h: 1 },
                ),
                Some(rect),
            )
        };
        let output = (*state)
            .output_infos
            .iter()
            .map(|output| output.geometry.logical_rect())
            .find(|output| output.contains(anchor.origin))
            .unwrap_or_else(|| (*state).output_geometry.logical_rect());
        for popup_resource in (*rec).popups.clone() {
            let popup = ffi::wl_resource_get_user_data(popup_resource) as *mut InputPopupRec;
            if popup.is_null() || (*popup).surface.is_null() {
                continue;
            }
            let surface = (*popup).surface;
            let popup_size = crate::surface_logical_size(&*surface);
            (*surface).position = input_popup_position(anchor, popup_size, output);
            if let Some((x, y, width, height)) = cursor_rectangle {
                // input-method-v2 wants the protected text area relative to
                // the popup after compositor placement (the same convention
                // used by Sway's constrain_popup).
                let text_input_rectangle = (
                    x.saturating_sub((*surface).position.x),
                    y.saturating_sub((*surface).position.y),
                    width,
                    height,
                );
                if force_notify || (*popup).last_text_input_rectangle != Some(text_input_rectangle)
                {
                    ffi::wl_resource_post_event(
                        popup_resource,
                        ffi::ZWP_INPUT_POPUP_SURFACE_V2_TEXT_INPUT_RECTANGLE,
                        text_input_rectangle.0,
                        text_input_rectangle.1,
                        text_input_rectangle.2,
                        text_input_rectangle.3,
                    );
                    (*popup).last_text_input_rectangle = Some(text_input_rectangle);
                }
            } else {
                // No cursor feature in this activation. Forget the old wire
                // rectangle so a later caret at identical coordinates is
                // still announced as fresh.
                (*popup).last_text_input_rectangle = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supervised_ime_crash_mid_chord_restores_direct_shortcuts() {
        use ButtonState::{Pressed, Released};
        use tessera_desktop::keybind::{Action, Keymap};
        let mut server = crate::Server::new_without_listener().unwrap();
        let map = Keymap::defaults();
        let endpoint = server.connect_input_method_client().unwrap();
        let client = server.state.input_method_client;
        let state: *mut State = &mut *server.state;
        // SAFETY: create actual libwayland resources on the test display.
        // Only the test owns the peer. Disconnect runs production destructors.
        unsafe {
            let seat = ffi::checked_bound_resource_create(client, &ffi::wl_seat_interface, 1, 0);
            assert!(!seat.is_null());
            server.state.track_seat_resource(seat, crate::HUMAN_SEAT);
            input_method_manager_bind(client, state.cast(), 1, 2);
            let manager = ffi::wl_client_get_object(client, 2);
            assert!(!manager.is_null());
            input_method_manager_get(client, manager, seat, 3);
            let ime = ffi::wl_client_get_object(client, 3);
            assert!(!ime.is_null());
            virtual_keyboard_manager_bind(client, state.cast(), 1, 4);
            let manager = ffi::wl_client_get_object(client, 4);
            assert!(!manager.is_null());
            virtual_keyboard_manager_create(client, manager, seat, 5);
            let vk = ffi::wl_client_get_object(client, 5);
            assert!(!vk.is_null());
            let kb = server.state.keyboard.as_ref().unwrap();
            virtual_keyboard_keymap(
                client,
                vk,
                ffi::WL_KEYBOARD_KEYMAP_FORMAT_XKB_V1,
                kb.dup_keymap_fd().unwrap(),
                kb.keymap_size() as u32,
            );
            server.keyboard_key(29, Pressed, Some(&map));
            input_method_grab_keyboard(client, ime, 6);
            assert!(!ffi::wl_client_get_object(client, 6).is_null());
            server.keyboard_key(29, Released, Some(&map));
            assert!(server.state.client_pressed_keys.is_empty());
            server.keyboard_key(125, Pressed, Some(&map));
            assert!(server.state.client_pressed_keys.is_empty());
            virtual_keyboard_key(client, vk, 1, 125, 1);
            assert_eq!(
                server.state.client_pressed_keys.get(&125),
                Some(&crate::keyboard::KeySource::Virtual(vk))
            );
            server.state.untrack_seat_resource(seat);
        }
        drop(endpoint);
        server.dispatch();
        assert!(!server.input_method_client_connected());
        assert!(server.state.virtual_keyboards.is_empty());
        assert!(server.state.client_pressed_keys.is_empty());
        assert_eq!(
            server.keyboard_key(15, Pressed, Some(&map)),
            Some(Action::CycleFocus)
        );
        server.keyboard_key(15, Released, Some(&map));
        server.keyboard_key(125, Released, Some(&map));
        assert_eq!(server.depressed_modifiers().0, 0);
        assert!(server.state.client_pressed_keys.is_empty());
    }

    #[test]
    fn ime_disconnect_retires_only_its_own_presses_and_allows_reuse() {
        use crate::keyboard::{KeySource, apply_logical_key_state};
        let mut server = crate::Server::new_without_listener().unwrap();
        let first = std::ptr::dangling_mut::<ffi::wl_resource>();
        let second = std::ptr::without_provenance_mut::<ffi::wl_resource>(32);
        let keys = &mut server.state.client_pressed_keys;
        assert!(apply_logical_key_state(keys, KeySource::Seat, 29, true));
        assert!(apply_logical_key_state(
            keys,
            KeySource::Virtual(first),
            125,
            true
        ));
        assert!(apply_logical_key_state(
            keys,
            KeySource::Virtual(second),
            56,
            true
        ));
        assert!(!apply_logical_key_state(
            keys,
            KeySource::Virtual(second),
            125,
            false
        ));
        retire_virtual_keyboard(&mut server.state, first);
        assert_eq!(
            server
                .state
                .client_pressed_keys
                .keys()
                .copied()
                .collect::<Vec<_>>(),
            [29, 56]
        );
        assert!(apply_logical_key_state(
            &mut server.state.client_pressed_keys,
            KeySource::Virtual(second),
            125,
            true
        ));
        retire_virtual_keyboard(&mut server.state, first);
        assert!(server.state.client_pressed_keys.contains_key(&125));
    }

    #[test]
    fn destroyed_keyboard_resource_never_matches_a_client() {
        assert!(!resource_belongs_to_client(
            std::ptr::null_mut(),
            std::ptr::null_mut()
        ));
    }

    #[test]
    fn surrounding_text_truncation_preserves_utf8_boundaries() {
        let text = format!("{}界", "a".repeat(MAX_SURROUNDING_TEXT_BYTES - 1));
        let truncated = truncate_utf8_bytes(&text, MAX_SURROUNDING_TEXT_BYTES);
        assert_eq!(truncated.len(), MAX_SURROUNDING_TEXT_BYTES - 1);
        assert!(truncated.is_char_boundary(truncated.len()));
    }

    #[test]
    fn keyboard_grab_survives_text_input_deactivation() {
        let grab = std::ptr::dangling_mut::<ffi::wl_resource>();
        assert!(keyboard_grab_owns_key_stream(true, grab));
        assert!(keyboard_grab_owns_key_stream(false, grab));
        assert!(!keyboard_grab_owns_key_stream(true, std::ptr::null_mut()));
    }

    #[test]
    fn popup_prefers_below_the_cursor_and_clamps_horizontally() {
        let output = tessera_primitives::Rect::new(100, 50, 800, 600);
        let anchor = tessera_primitives::Rect::new(880, 200, 2, 20);
        let popup = tessera_primitives::Size { w: 240, h: 100 };
        assert_eq!(
            input_popup_position(anchor, popup, output),
            tessera_primitives::Point { x: 660, y: 220 }
        );
    }

    #[test]
    fn popup_moves_above_the_cursor_when_below_would_overflow() {
        let output = tessera_primitives::Rect::new(0, 0, 800, 600);
        let anchor = tessera_primitives::Rect::new(320, 575, 2, 20);
        let popup = tessera_primitives::Size { w: 240, h: 100 };
        assert_eq!(
            input_popup_position(anchor, popup, output),
            tessera_primitives::Point { x: 320, y: 475 }
        );
    }

    #[test]
    fn popup_anchor_tracks_a_moved_text_input_surface() {
        let local = (72, 0, 9, 19);
        assert_eq!(
            input_popup_anchor(
                Some(local),
                tessera_primitives::Point { x: 17, y: 46 },
                tessera_primitives::Size { w: 800, h: 600 }
            ),
            tessera_primitives::Rect::new(89, 46, 9, 19)
        );
        assert_eq!(
            input_popup_anchor(
                Some(local),
                tessera_primitives::Point { x: 300, y: 220 },
                tessera_primitives::Size { w: 800, h: 600 }
            ),
            tessera_primitives::Rect::new(372, 220, 9, 19)
        );
    }

    #[test]
    fn popup_without_caret_rebinds_to_the_new_text_surface() {
        let size = tessera_primitives::Size { w: 640, h: 480 };
        assert_eq!(
            input_popup_anchor(None, tessera_primitives::Point { x: 20, y: 30 }, size),
            tessera_primitives::Rect::new(20, 30, 640, 480)
        );
        assert_eq!(
            input_popup_anchor(None, tessera_primitives::Point { x: 900, y: 70 }, size),
            tessera_primitives::Rect::new(900, 70, 640, 480)
        );
    }

    #[test]
    fn connect_input_method_client_replaces_previous_generation_and_disconnects() {
        use std::io::Read;

        let mut server = crate::Server::new_without_listener().unwrap();
        let mut first = server.connect_input_method_client().unwrap();
        assert!(server.input_method_client_connected());
        assert_eq!(server.input_method_generation(), 1);
        assert!(server.state.client_process_ids.is_empty());

        let mut second = server.connect_input_method_client().unwrap();
        assert!(server.input_method_client_connected());
        assert_eq!(server.input_method_generation(), 2);
        // The retired generation received EOF immediately on replacement.
        assert_eq!(first.read(&mut [0]).unwrap(), 0);

        server.disconnect_input_method_client();
        assert!(!server.input_method_client_connected());
        assert_eq!(second.read(&mut [0]).unwrap(), 0);
    }

    #[test]
    fn session_lock_suppresses_input_method_key_grab_and_popups() {
        let mut state = State::new(std::ptr::null_mut());
        state.session_lock_phase = crate::SessionLockPhase::Locked {
            frame_pending: false,
        };
        let outcome = crate::keyboard::KeyOutcome {
            keysym: 0,
            depressed: 0,
            latched: 0,
            locked: 0,
            group: 0,
            utf8: None,
        };
        unsafe {
            assert!(!input_method_grab_key(
                &mut state,
                30,
                ButtonState::Pressed,
                outcome,
                0
            ));
            assert!(
                input_popup_resources(
                    &mut state,
                    tessera_authority::interaction_domain::HUMAN_SEAT
                )
                .is_empty()
            );
            assert!(!route_text_input_state(
                &mut state,
                tessera_authority::interaction_domain::HUMAN_SEAT,
                TextInputState {
                    enabled: true,
                    ..TextInputState::default()
                },
                None
            ));
        }
    }
}
