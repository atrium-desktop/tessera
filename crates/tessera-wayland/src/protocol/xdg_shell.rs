use crate::*;

// ----- xdg_wm_base --------------------------------------------------------

static XDG_WM_BASE_IMPL: ffi::xdg_wm_base_interface_impl = ffi::xdg_wm_base_interface_impl {
    destroy: res_destroy,
    create_positioner: xdg_wm_base_create_positioner,
    get_xdg_surface: xdg_wm_base_get_xdg_surface,
    pong: xdg_noop_serial,
};

pub(crate) unsafe extern "C" fn xdg_wm_base_bind(
    client: *mut ffi::wl_client,
    data: *mut c_void,
    version: u32,
    id: u32,
) {
    unsafe {
        let res =
            ffi::checked_bound_resource_create(client, &ffi::xdg_wm_base_interface, version, id);
        if res.is_null() {
            return;
        }
        // The resource data is the server State, so get_xdg_surface can reach the
        // display for serials.
        ffi::wl_resource_set_implementation(
            res,
            &XDG_WM_BASE_IMPL as *const _ as *const c_void,
            data,
            None,
        );
    }
}

static POSITIONER_IMPL: ffi::xdg_positioner_interface_impl = ffi::xdg_positioner_interface_impl {
    destroy: res_destroy,
    set_size: positioner_set_size,
    set_anchor_rect: positioner_set_anchor_rect,
    set_anchor: positioner_set_anchor,
    set_gravity: positioner_set_gravity,
    set_constraint_adjustment: positioner_set_constraint_adjustment,
    set_offset: positioner_set_offset,
    set_reactive: positioner_set_reactive,
    set_parent_size: positioner_set_parent_size,
    set_parent_configure: positioner_set_parent_configure,
};

static POPUP_IMPL: ffi::xdg_popup_interface_impl = ffi::xdg_popup_interface_impl {
    destroy: popup_destroy,
    grab: popup_grab,
    reposition: popup_reposition,
};

unsafe extern "C" fn xdg_wm_base_create_positioner(
    client: *mut ffi::wl_client,
    wm_base: *mut ffi::wl_resource,
    id: u32,
) {
    unsafe {
        let pos =
            ffi::checked_child_resource_create(client, wm_base, &ffi::xdg_positioner_interface, id);
        if pos.is_null() {
            return;
        }
        let st = Box::into_raw(Box::new(PositionerState::default()));
        ffi::wl_resource_set_implementation(
            pos,
            &POSITIONER_IMPL as *const _ as *const c_void,
            st as *mut c_void,
            Some(positioner_resource_destroy),
        );
    }
}

unsafe extern "C" fn positioner_resource_destroy(resource: *mut ffi::wl_resource) {
    unsafe {
        let st = ffi::wl_resource_get_user_data(resource) as *mut PositionerState;
        if !st.is_null() {
            drop(Box::from_raw(st));
        }
    }
}

unsafe extern "C" fn positioner_set_size(
    _c: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    w: i32,
    h: i32,
) {
    unsafe {
        let st = ffi::wl_resource_get_user_data(resource) as *mut PositionerState;
        if !st.is_null() && w > 0 && h > 0 {
            (*st).size = Some(tessera_primitives::Size { w, h });
        }
    }
}

unsafe extern "C" fn positioner_set_anchor_rect(
    _c: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) {
    unsafe {
        let st = ffi::wl_resource_get_user_data(resource) as *mut PositionerState;
        if !st.is_null() {
            (*st).anchor_rect = Some(tessera_primitives::Rect::new(x, y, w, h));
        }
    }
}

unsafe extern "C" fn positioner_set_offset(
    _c: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    x: i32,
    y: i32,
) {
    unsafe {
        let st = ffi::wl_resource_get_user_data(resource) as *mut PositionerState;
        if !st.is_null() {
            (*st).offset = tessera_primitives::Point { x, y };
        }
    }
}

unsafe extern "C" fn positioner_set_anchor(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    anchor: u32,
) {
    unsafe {
        let state = ffi::wl_resource_get_user_data(resource) as *mut PositionerState;
        if !state.is_null() && anchor <= 8 {
            (*state).anchor = anchor;
        }
    }
}

unsafe extern "C" fn positioner_set_gravity(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    gravity: u32,
) {
    unsafe {
        let state = ffi::wl_resource_get_user_data(resource) as *mut PositionerState;
        if !state.is_null() && gravity <= 8 {
            (*state).gravity = gravity;
        }
    }
}

unsafe extern "C" fn positioner_set_constraint_adjustment(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    adjustment: u32,
) {
    unsafe {
        let state = ffi::wl_resource_get_user_data(resource) as *mut PositionerState;
        if !state.is_null() {
            (*state).constraint_adjustment = adjustment & 0x3f;
        }
    }
}

unsafe extern "C" fn positioner_set_reactive(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
) {
    unsafe {
        let state = ffi::wl_resource_get_user_data(resource) as *mut PositionerState;
        if !state.is_null() {
            (*state).reactive = true;
        }
    }
}

unsafe extern "C" fn positioner_set_parent_size(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    parent_width: i32,
    parent_height: i32,
) {
    unsafe {
        let state = ffi::wl_resource_get_user_data(resource) as *mut PositionerState;
        if !state.is_null() {
            (*state).parent_size = Some(tessera_primitives::Size {
                w: parent_width.max(0),
                h: parent_height.max(0),
            });
        }
    }
}

unsafe extern "C" fn positioner_set_parent_configure(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    serial: u32,
) {
    unsafe {
        let state = ffi::wl_resource_get_user_data(resource) as *mut PositionerState;
        if !state.is_null() {
            (*state).parent_configure = Some(serial);
        }
    }
}

const POSITIONER_SLIDE_X: u32 = 1;
const POSITIONER_SLIDE_Y: u32 = 2;
const POSITIONER_FLIP_X: u32 = 4;
const POSITIONER_FLIP_Y: u32 = 8;
const POSITIONER_RESIZE_X: u32 = 16;
const POSITIONER_RESIZE_Y: u32 = 32;

fn positioner_origin(
    anchor_rect: tessera_primitives::Rect,
    popup_size: tessera_primitives::Size,
    anchor: u32,
    gravity: u32,
    offset: tessera_primitives::Point,
    flip_x: bool,
    flip_y: bool,
) -> tessera_primitives::Point {
    let anchor_x = match anchor {
        3 | 5 | 6 if flip_x => anchor_rect.origin.x + anchor_rect.size.w,
        4 | 7 | 8 if flip_x => anchor_rect.origin.x,
        3 | 5 | 6 => anchor_rect.origin.x,
        4 | 7 | 8 => anchor_rect.origin.x + anchor_rect.size.w,
        _ => anchor_rect.origin.x + anchor_rect.size.w / 2,
    };
    let anchor_y = match anchor {
        1 | 5 | 7 if flip_y => anchor_rect.origin.y + anchor_rect.size.h,
        2 | 6 | 8 if flip_y => anchor_rect.origin.y,
        1 | 5 | 7 => anchor_rect.origin.y,
        2 | 6 | 8 => anchor_rect.origin.y + anchor_rect.size.h,
        _ => anchor_rect.origin.y + anchor_rect.size.h / 2,
    };
    let gravity_x = match gravity {
        3 | 5 | 6 if flip_x => 0,
        4 | 7 | 8 if flip_x => -popup_size.w,
        3 | 5 | 6 => -popup_size.w,
        4 | 7 | 8 => 0,
        _ => -popup_size.w / 2,
    };
    let gravity_y = match gravity {
        1 | 5 | 7 if flip_y => 0,
        2 | 6 | 8 if flip_y => -popup_size.h,
        1 | 5 | 7 => -popup_size.h,
        2 | 6 | 8 => 0,
        _ => -popup_size.h / 2,
    };
    tessera_primitives::Point {
        x: anchor_x + gravity_x + offset.x,
        y: anchor_y + gravity_y + offset.y,
    }
}

fn axis_is_constrained(origin: i32, size: i32, min: i32, max: i32) -> bool {
    origin < min || i64::from(origin) + i64::from(size) > i64::from(max)
}

fn slide_axis(origin: i32, size: i32, min: i32, max: i32) -> i32 {
    origin.clamp(min, max.saturating_sub(size).max(min))
}

fn resize_axis(origin: i32, size: i32, min: i32, max: i32) -> (i32, i32) {
    let end = i64::from(origin) + i64::from(size);
    let resized_origin = origin.max(min);
    let resized_end = end.min(i64::from(max));
    (
        resized_origin,
        (resized_end - i64::from(resized_origin)).max(1) as i32,
    )
}

/// Apply xdg-positioner constraint adjustments in protocol order: flip,
/// slide, then resize. `bounds` is expressed in the parent window geometry's
/// local coordinate space, just like the returned popup origin.
fn constrain_positioner(
    anchor_rect: tessera_primitives::Rect,
    popup_size: tessera_primitives::Size,
    anchor: u32,
    gravity: u32,
    offset: tessera_primitives::Point,
    adjustment: u32,
    bounds: tessera_primitives::Rect,
) -> (tessera_primitives::Point, tessera_primitives::Size) {
    let original = positioner_origin(
        anchor_rect,
        popup_size,
        anchor,
        gravity,
        offset,
        false,
        false,
    );
    let mut origin = original;
    let mut size = popup_size;
    let min_x = bounds.origin.x;
    let min_y = bounds.origin.y;
    let max_x = bounds.origin.x.saturating_add(bounds.size.w);
    let max_y = bounds.origin.y.saturating_add(bounds.size.h);

    if adjustment & POSITIONER_FLIP_X != 0 && axis_is_constrained(origin.x, size.w, min_x, max_x) {
        let flipped = positioner_origin(
            anchor_rect,
            popup_size,
            anchor,
            gravity,
            offset,
            true,
            false,
        );
        if !axis_is_constrained(flipped.x, size.w, min_x, max_x) {
            origin.x = flipped.x;
        }
    }
    if adjustment & POSITIONER_FLIP_Y != 0 && axis_is_constrained(origin.y, size.h, min_y, max_y) {
        let flipped = positioner_origin(
            anchor_rect,
            popup_size,
            anchor,
            gravity,
            offset,
            false,
            true,
        );
        if !axis_is_constrained(flipped.y, size.h, min_y, max_y) {
            origin.y = flipped.y;
        }
    }
    if adjustment & POSITIONER_SLIDE_X != 0 && axis_is_constrained(origin.x, size.w, min_x, max_x) {
        origin.x = slide_axis(origin.x, size.w, min_x, max_x);
    }
    if adjustment & POSITIONER_SLIDE_Y != 0 && axis_is_constrained(origin.y, size.h, min_y, max_y) {
        origin.y = slide_axis(origin.y, size.h, min_y, max_y);
    }
    if adjustment & POSITIONER_RESIZE_X != 0 && axis_is_constrained(origin.x, size.w, min_x, max_x)
    {
        (origin.x, size.w) = resize_axis(origin.x, size.w, min_x, max_x);
    }
    if adjustment & POSITIONER_RESIZE_Y != 0 && axis_is_constrained(origin.y, size.h, min_y, max_y)
    {
        (origin.y, size.h) = resize_axis(origin.y, size.h, min_y, max_y);
    }

    (origin, size)
}

unsafe extern "C" fn xdg_wm_base_get_xdg_surface(
    client: *mut ffi::wl_client,
    wm_base: *mut ffi::wl_resource,
    id: u32,
    surface: *mut ffi::wl_resource,
) {
    unsafe {
        let state = ffi::wl_resource_get_user_data(wm_base) as *mut State;
        let rec = ffi::wl_resource_get_user_data(surface) as *mut SurfaceRec;
        if rec.is_null() || surface_has_role(&*rec) {
            ffi::wl_resource_post_error(wm_base, 0, c"wl_surface already has a role".as_ptr());
            return;
        }
        let xdg_surface =
            ffi::checked_child_resource_create(client, wm_base, &ffi::xdg_surface_interface, id);
        if xdg_surface.is_null() {
            return;
        }
        (*rec).xdg_surface = xdg_surface;
        (*rec).display = (*state).display;
        ffi::wl_resource_set_implementation(
            xdg_surface,
            &XDG_SURFACE_IMPL as *const _ as *const c_void,
            rec as *mut c_void,
            None,
        );
    }
}

// ----- xdg_surface --------------------------------------------------------

static XDG_SURFACE_IMPL: ffi::xdg_surface_interface_impl = ffi::xdg_surface_interface_impl {
    destroy: xdg_surface_destroy,
    get_toplevel: xdg_surface_get_toplevel,
    get_popup: xdg_surface_get_popup,
    set_window_geometry: xdg_surface_set_window_geometry,
    ack_configure: xdg_surface_ack_configure,
};

unsafe extern "C" fn xdg_surface_ack_configure(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    serial: u32,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut SurfaceRec;
        if rec.is_null() {
            return;
        }
        let Some(index) = (*rec)
            .pending_xdg_configures
            .iter()
            .position(|candidate| *candidate == serial)
        else {
            ffi::wl_resource_post_error(
                resource,
                4,
                c"xdg_surface.ack_configure used an unknown serial".as_ptr(),
            );
            return;
        };
        (*rec).pending_xdg_configures.drain(..=index);
        (*rec).xdg_configure_acked = true;
    }
}

unsafe extern "C" fn xdg_surface_set_window_geometry(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut SurfaceRec;
        if rec.is_null() || width <= 0 || height <= 0 {
            return;
        }
        (*rec).pending_window_geometry = Some(tessera_primitives::Rect::new(x, y, width, height));
    }
}

unsafe extern "C" fn xdg_surface_destroy(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut SurfaceRec;
        if !rec.is_null() {
            if !(*rec).xdg_toplevel.is_null() || !(*rec).xdg_popup.is_null() {
                ffi::wl_resource_post_error(
                    resource,
                    6,
                    c"xdg_surface role object must be destroyed first".as_ptr(),
                );
                return;
            }
            (*rec).xdg_surface = std::ptr::null_mut();
            (*rec).xdg_configured = false;
            (*rec).xdg_configure_acked = false;
            (*rec).pending_xdg_configures.clear();
        }
        ffi::wl_resource_destroy(resource);
    }
}

unsafe extern "C" fn xdg_surface_get_toplevel(
    client: *mut ffi::wl_client,
    xdg_surface: *mut ffi::wl_resource,
    id: u32,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(xdg_surface) as *mut SurfaceRec;
        if rec.is_null() || !(*rec).xdg_toplevel.is_null() || !(*rec).xdg_popup.is_null() {
            ffi::wl_resource_post_error(
                xdg_surface,
                2,
                c"xdg_surface already has a role object".as_ptr(),
            );
            return;
        }
        let ver = ffi::wl_resource_get_version(xdg_surface);
        let toplevel = ffi::checked_child_resource_create(
            client,
            xdg_surface,
            &ffi::xdg_toplevel_interface,
            id,
        );
        if toplevel.is_null() {
            return;
        }
        (*rec).xdg_toplevel = toplevel;
        (*rec).xdg_toplevel_version = ver;
        // Initialize the window metadata so subsequent state requests (set_title,
        // set_min_size, ...) have somewhere to write.
        // Allocate a durable window id (ADR-0032). The surface address is no
        // longer the window's identity; the id is monotonic and never reused.
        let window_id = if !(*rec).state.is_null() {
            (*(*rec).state).alloc_window_id()
        } else {
            tessera_desktop::window::WindowId(0)
        };
        (*rec).window = tessera_desktop::window::Window::new(window_id);
        if !(*rec).state.is_null()
            && let Err(error) = (*(*rec).state).register_window((*rec).client_id, window_id)
        {
            // A window without an interaction group cannot receive input. Keep
            // the surface alive for protocol correctness, but fail closed and
            // make the model failure visible in diagnostics.
            log::error!(
                "[interaction_domain] failed to register window {} for client {}: {error}",
                window_id.0,
                (*rec).client_id.0
            );
        }
        ffi::wl_resource_set_implementation(
            toplevel,
            &XDG_TOPLEVEL_IMPL as *const _ as *const c_void,
            rec as *mut c_void,
            None,
        );
        if ver >= 5 {
            let mut caps = [
                ffi::XDG_TOPLEVEL_WM_CAPABILITIES_WINDOW_MENU,
                ffi::XDG_TOPLEVEL_WM_CAPABILITIES_MAXIMIZE,
                ffi::XDG_TOPLEVEL_WM_CAPABILITIES_FULLSCREEN,
                ffi::XDG_TOPLEVEL_WM_CAPABILITIES_MINIMIZE,
            ];
            let mut arr = ffi::wl_array {
                size: std::mem::size_of_val(&caps),
                alloc: std::mem::size_of_val(&caps),
                data: caps.as_mut_ptr() as *mut c_void,
            };
            ffi::wl_resource_post_event(
                toplevel,
                ffi::XDG_TOPLEVEL_WM_CAPABILITIES,
                &mut arr as *mut ffi::wl_array,
            );
        }
    }
}

unsafe extern "C" fn xdg_surface_get_popup(
    client: *mut ffi::wl_client,
    xdg_surface: *mut ffi::wl_resource,
    id: u32,
    parent: *mut ffi::wl_resource,
    positioner: *mut ffi::wl_resource,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(xdg_surface) as *mut SurfaceRec;
        if rec.is_null() || !(*rec).xdg_toplevel.is_null() || !(*rec).xdg_popup.is_null() {
            ffi::wl_resource_post_error(
                xdg_surface,
                2,
                c"xdg_surface already has a role object".as_ptr(),
            );
            return;
        }
        if positioner.is_null() {
            ffi::wl_resource_post_error(xdg_surface, 5, c"popup requires a positioner".as_ptr());
            return;
        }
        let pop =
            ffi::checked_child_resource_create(client, xdg_surface, &ffi::xdg_popup_interface, id);
        if pop.is_null() {
            return;
        }
        // Compute the popup position from the positioner + parent.
        let pos_state = ffi::wl_resource_get_user_data(positioner) as *mut PositionerState;
        let parent_rec = if parent.is_null() {
            std::ptr::null_mut::<SurfaceRec>()
        } else {
            ffi::wl_resource_get_user_data(parent) as *mut SurfaceRec
        };
        let (local_origin, popup_size, popup_pos) =
            compute_popup_placement(rec, parent_rec, pos_state);
        (*rec).position = popup_pos;
        (*rec).xdg_toplevel = std::ptr::null_mut(); // popups are not toplevels
        (*rec).xdg_popup = pop;
        (*rec).popup_parent = parent_rec;
        ffi::wl_resource_set_implementation(
            pop,
            &POPUP_IMPL as *const _ as *const c_void,
            rec as *mut c_void,
            None,
        );
        // Send the initial configure so the client sizes and maps its buffer.
        ffi::wl_resource_post_event(
            pop,
            ffi::XDG_POPUP_CONFIGURE,
            local_origin.x,
            local_origin.y,
            popup_size.w,
            popup_size.h,
        );
        // The xdg_surface configure serial must follow per xdg-shell.
        if !(*rec).xdg_surface.is_null() {
            send_xdg_surface_configure(rec);
            (*rec).xdg_configured = true;
        }
    }
}

unsafe fn compute_popup_placement(
    rec: *mut SurfaceRec,
    parent_rec: *mut SurfaceRec,
    pos_state: *mut PositionerState,
) -> (
    tessera_primitives::Point,
    tessera_primitives::Size,
    tessera_primitives::Point,
) {
    unsafe {
        let parent_origin = if parent_rec.is_null() {
            tessera_primitives::Point::default()
        } else {
            // Positioner and configure coordinates are relative to the
            // parent's window geometry, not the potentially inset buffer.
            (*parent_rec).position
        };
        let anchor_rect = if !pos_state.is_null() {
            (*pos_state)
                .anchor_rect
                .unwrap_or_else(|| tessera_primitives::Rect::new(0, 0, 1, 1))
        } else {
            tessera_primitives::Rect::new(0, 0, 1, 1)
        };
        let anchor = if pos_state.is_null() {
            0
        } else {
            (*pos_state).anchor
        };
        let gravity = if pos_state.is_null() {
            0
        } else {
            (*pos_state).gravity
        };
        let offset = if pos_state.is_null() {
            tessera_primitives::Point::default()
        } else {
            (*pos_state).offset
        };
        let popup_size = if !pos_state.is_null() {
            (*pos_state)
                .size
                .unwrap_or(tessera_primitives::Size { w: 0, h: 0 })
        } else {
            tessera_primitives::Size { w: 0, h: 0 }
        };
        let adjustment = if pos_state.is_null() {
            0
        } else {
            (*pos_state).constraint_adjustment
        };
        let (local_origin, popup_size) = if !(*rec).state.is_null() {
            let root = surface_root_toplevel(rec);
            let bounds = if !root.is_null() {
                (*(*rec).state).output_rect_for_window((*root).window.id)
            } else {
                (*(*rec).state).output_geometry.logical_rect()
            };
            constrain_positioner(
                anchor_rect,
                popup_size,
                anchor,
                gravity,
                offset,
                adjustment,
                tessera_primitives::Rect::new(
                    bounds.origin.x - parent_origin.x,
                    bounds.origin.y - parent_origin.y,
                    bounds.size.w,
                    bounds.size.h,
                ),
            )
        } else {
            (
                positioner_origin(
                    anchor_rect,
                    popup_size,
                    anchor,
                    gravity,
                    offset,
                    false,
                    false,
                ),
                popup_size,
            )
        };
        let popup_pos = tessera_primitives::Point {
            x: parent_origin.x + local_origin.x,
            y: parent_origin.y + local_origin.y,
        };
        (local_origin, popup_size, popup_pos)
    }
}

unsafe extern "C" fn popup_reposition(
    _client: *mut ffi::wl_client,
    popup: *mut ffi::wl_resource,
    positioner: *mut ffi::wl_resource,
    token: u32,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(popup) as *mut SurfaceRec;
        if rec.is_null() || positioner.is_null() {
            return;
        }
        let pos_state = ffi::wl_resource_get_user_data(positioner) as *mut PositionerState;
        let (local_origin, popup_size, popup_pos) =
            compute_popup_placement(rec, (*rec).popup_parent, pos_state);
        (*rec).position = popup_pos;
        ffi::wl_resource_post_event(popup, ffi::XDG_POPUP_REPOSITIONED, token);
        ffi::wl_resource_post_event(
            popup,
            ffi::XDG_POPUP_CONFIGURE,
            local_origin.x,
            local_origin.y,
            popup_size.w,
            popup_size.h,
        );
        if !(*rec).xdg_surface.is_null() {
            send_xdg_surface_configure(rec);
        }
    }
}

unsafe extern "C" fn popup_destroy(_client: *mut ffi::wl_client, resource: *mut ffi::wl_resource) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut SurfaceRec;
        if !rec.is_null() {
            let grab_seat = (*rec).popup_grab_seat;
            let mut focus_after_dismissal = popup_keyboard_focus_after_dismissal(rec);
            reset_xdg_configure_state_after_unmap(&mut *rec);
            (*rec).xdg_popup = std::ptr::null_mut();
            (*rec).popup_parent = std::ptr::null_mut();
            (*rec).popup_grabbed = false;
            (*rec).popup_grab_seat = None;
            (*rec).mapped = false;
            if !(*rec).state.is_null() {
                // The popup may have been under a stationary cursor; re-hit
                // so the surface beneath sees wl_pointer.enter again.
                schedule_pointer_rehit((*rec).state, None);
            }
            if let Some(seat) = grab_seat
                && !(*rec).state.is_null()
            {
                if focus_after_dismissal.is_null() {
                    focus_after_dismissal =
                        keyboard_focus_fallback(&*(*rec).state, seat, (*rec).resource);
                }
                (*(*rec).state).pending_keyboard_focus.insert(
                    seat,
                    DeferredKeyboardFocus {
                        target: focus_after_dismissal,
                        restoring_from: (*rec).resource,
                    },
                );
            }
        }
        ffi::wl_resource_destroy(resource);
    }
}

unsafe extern "C" fn popup_grab(
    client: *mut ffi::wl_client,
    popup: *mut ffi::wl_resource,
    seat: *mut ffi::wl_resource,
    serial: u32,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(popup) as *mut SurfaceRec;
        if rec.is_null() || (*rec).state.is_null() || seat.is_null() {
            return;
        }
        let state = (*rec).state;
        let Some(_guard) = ActiveSeatGuard::for_client_seat_resource(state, client, seat, true)
        else {
            return;
        };
        if ffi::wl_resource_get_client((*rec).resource) != client {
            return;
        }

        // xdg-shell specification:
        // A popup grab requires that the client holds active focus or provides a
        // valid recent user interaction serial. Background clients without user
        // interaction must be rejected and dismissed with popup_done.
        let seat_id = (*state).active_seat;
        let client_focused = (*state).seats.get(&seat_id).is_some_and(|runtime| {
            let k = runtime.keyboard_focus;
            let p = runtime.pointer_focus;
            (!k.is_null() && ffi::wl_resource_get_client(k) == client)
                || (!p.is_null() && ffi::wl_resource_get_client(p) == client)
        });
        let serial_valid = serial != 0 && serial == (*state).last_button_serial;
        if !client_focused && !serial_valid {
            if !(*rec).xdg_popup.is_null() {
                ffi::wl_resource_post_event((*rec).xdg_popup, ffi::XDG_POPUP_POPUP_DONE);
            }
            return;
        }

        (*rec).popup_grabbed = true;
        (*rec).popup_grab_seat = Some((*state).active_seat);
        // xdg_popup.grab is requested before the first mapping commit. The
        // commit path defers keyboard focus until the surface is actually
        // mapped; see `surface_commit`.
        if (*rec).mapped {
            (*state).pending_keyboard_focus.insert(
                (*state).active_seat,
                DeferredKeyboardFocus {
                    target: (*rec).resource,
                    restoring_from: std::ptr::null_mut(),
                },
            );
        }
    }
}

/// Topmost mapped popup holding an explicit grab for `seat`.
///
/// Creation order is also popup stacking order, and raising a toplevel keeps
/// the surfaces in each toplevel unit ordered, so the last matching record is
/// the protocol's topmost grabbing popup.
pub(crate) fn topmost_grabbed_popup(state: &State, seat: SeatId) -> Option<*mut SurfaceRec> {
    state
        .live_surfaces()
        .filter(|surface| unsafe {
            (**surface).mapped
                && !(**surface).xdg_popup.is_null()
                && (**surface).popup_grabbed
                && (**surface).popup_grab_seat == Some(seat)
        })
        .last()
}

/// Keyboard target after the topmost popup is dismissed: a grabbing parent
/// popup regains the grab; otherwise focus returns to the owning toplevel.
pub(crate) unsafe fn popup_keyboard_focus_after_dismissal(
    popup: *mut SurfaceRec,
) -> *mut ffi::wl_resource {
    unsafe {
        if popup.is_null() {
            return std::ptr::null_mut();
        }
        let parent = (*popup).popup_parent;
        if !parent.is_null()
            && (*parent).mapped
            && !(*parent).xdg_popup.is_null()
            && (*parent).popup_grabbed
            && (*parent).popup_grab_seat == (*popup).popup_grab_seat
        {
            return (*parent).resource;
        }
        let root = surface_root_toplevel(popup);
        if root.is_null() {
            std::ptr::null_mut()
        } else {
            (*root).resource
        }
    }
}

// ----- xdg_toplevel -------------------------------------------------------

static XDG_TOPLEVEL_IMPL: ffi::xdg_toplevel_interface_impl = ffi::xdg_toplevel_interface_impl {
    destroy: xdg_toplevel_destroy,
    set_parent: toplevel_set_parent,
    set_title: toplevel_set_title,
    set_app_id: toplevel_set_app_id,
    show_window_menu: xdg_noop_menu,
    move_: toplevel_move,
    resize: toplevel_resize,
    set_max_size: toplevel_set_max_size,
    set_min_size: toplevel_set_min_size,
    set_maximized: toplevel_set_maximized,
    unset_maximized: toplevel_unset_maximized,
    set_fullscreen: toplevel_set_fullscreen,
    unset_fullscreen: toplevel_unset_fullscreen,
    set_minimized: toplevel_set_minimized,
};

unsafe extern "C" fn xdg_toplevel_destroy(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut SurfaceRec;
        if !rec.is_null() {
            if !(*rec).xdg_decoration.is_null() {
                ffi::wl_resource_post_error(
                    (*rec).xdg_decoration,
                    ffi::ZXDG_TOPLEVEL_DECORATION_V1_ERROR_ORPHANED,
                    c"xdg_toplevel destroyed before its decoration object".as_ptr(),
                );
                return;
            }
            defer_keyboard_focus_after_toplevel_unmap(rec);
            if !(*rec).state.is_null() {
                // ADR-0029 close transition: a destroyed toplevel that was
                // still mapped (no null-buffer unmap first) snapshots its
                // last frame here, before the surface rec is reclaimed.
                (*(*rec).state).note_close_transition(rec);
                (*(*rec).state).unregister_window((*rec).window.id);
                extensions::xdg_foreign_surface_destroyed(rec, (*rec).state);
            }
            reset_xdg_configure_state_after_unmap(&mut *rec);
            (*rec).xdg_toplevel = std::ptr::null_mut();
            (*rec).mapped = false;
        }
        ffi::wl_resource_destroy(resource);
    }
}

// ----- xdg_toplevel metadata + state requests ----------------------------
//
// M3 partial: real handlers for the metadata and state requests. Interactive
// move and resize (`move_`, `resize`) remain no-ops pending the pointer-state
// machine that drives them; `show_window_menu` and `set_minimized` are
// accepted but inert until the shell grows window-list and menu chrome. The
// state-changing handlers (maximize, fullscreen) emit a fresh
// `xdg_toplevel.configure` with the appropriate states array so clients
// reconfigure themselves.

unsafe fn cstr_to_string(p: *const std::os::raw::c_char) -> Option<String> {
    unsafe {
        if p.is_null() {
            return None;
        }
        Some(CStr::from_ptr(p).to_string_lossy().into_owned())
    }
}

unsafe extern "C" fn toplevel_set_title(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    title: *const std::os::raw::c_char,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut SurfaceRec;
        if !rec.is_null() {
            (*rec).window.title = cstr_to_string(title);
            if !(*rec).state.is_null() {
                extensions::foreign_toplevel_updated(rec, (*rec).state);
            }
        }
    }
}

unsafe extern "C" fn toplevel_set_app_id(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    app_id: *const std::os::raw::c_char,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut SurfaceRec;
        if !rec.is_null() {
            (*rec).window.app_id = cstr_to_string(app_id);
            if !(*rec).state.is_null() {
                // Geometry policy is resolved on the initial no-buffer
                // commit, after the client has also had a chance to set its
                // transient parent.  Applying app-id state here races
                // `set_parent`, sends a configure before the protocol's
                // initial configure, and makes dialogs inherit their main
                // window's remembered size.
                extensions::foreign_toplevel_updated(rec, (*rec).state);
            }
        }
    }
}

unsafe extern "C" fn toplevel_set_parent(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    parent_resource: *mut ffi::wl_resource,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut SurfaceRec;
        if rec.is_null() {
            return;
        }
        extensions::xdg_foreign_clear_child_parent(rec);
        if parent_resource.is_null() {
            (*rec).window.parent = None;
            return;
        }
        let parent_rec = ffi::wl_resource_get_user_data(parent_resource) as *mut SurfaceRec;
        if parent_rec.is_null() {
            (*rec).window.parent = None;
        } else {
            (*rec).window.parent = Some(parent_rec as usize);
        }
    }
}

unsafe extern "C" fn toplevel_set_min_size(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    w: i32,
    h: i32,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut SurfaceRec;
        if !rec.is_null() {
            (*rec).window.size_hints.min_w = w.max(0);
            (*rec).window.size_hints.min_h = h.max(0);
        }
    }
}

unsafe extern "C" fn toplevel_set_max_size(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    w: i32,
    h: i32,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut SurfaceRec;
        if !rec.is_null() {
            (*rec).window.size_hints.max_w = w.max(0);
            (*rec).window.size_hints.max_h = h.max(0);
        }
    }
}

pub(crate) fn clamp_size_to_hints(
    requested: tessera_primitives::Size,
    hints: tessera_desktop::window::SizeHints,
) -> tessera_primitives::Size {
    let min_w = hints.min_w.max(1);
    let min_h = hints.min_h.max(1);
    let max_w = if hints.max_w > 0 {
        hints.max_w.max(min_w)
    } else {
        i32::MAX
    };
    let max_h = if hints.max_h > 0 {
        hints.max_h.max(min_h)
    } else {
        i32::MAX
    };
    tessera_primitives::Size {
        w: requested.w.clamp(min_w, max_w),
        h: requested.h.clamp(min_h, max_h),
    }
}

/// Dimensions for a state-only configure. Once a toplevel has a compositor
/// size, activation/deactivation and decoration changes must preserve it.
/// Sending 0,0 here delegates sizing back to the client; Firefox responds to
/// the focus-time `activated` configure by reverting to its own small default.
pub(crate) fn state_configure_dimensions(size: tessera_primitives::Size) -> (i32, i32) {
    if size.w > 0 && size.h > 0 {
        (size.w, size.h)
    } else {
        // Before first map there may not be an authoritative size yet.
        (0, 0)
    }
}

/// Capture the window's current floating rectangle into `saved_floating_rect`
/// before entering maximized or fullscreen state.
///
/// Never captures a zero-sized rectangle (such as a pre-map maximize before the
/// client's first buffer commit): in that case, seeds `saved_floating_rect`
/// from the remembered floating geometry in `window_state_store` if available,
/// and otherwise leaves it `None`.
pub(crate) unsafe fn capture_floating_rect_if_needed(rec: *mut SurfaceRec) {
    unsafe {
        if rec.is_null() || (*rec).saved_floating_rect.is_some() {
            return;
        }
        if (*rec).window.size.w > 0 && (*rec).window.size.h > 0 {
            (*rec).saved_floating_rect = Some(tessera_primitives::Rect {
                origin: (*rec).position,
                size: (*rec).window.size,
            });
        } else if let Some(remembered) = remembered_floating_rect(rec) {
            (*rec).saved_floating_rect = Some(remembered);
        }
    }
}

/// Apply the compositor-side geometry effects of a state transition —
/// fullscreen covers the whole output, maximization the chrome-inset work
/// area, and both save the floating rectangle restored on exit — and return
/// the size for the next configure. Split from the posting half of
/// [`reconfigure_with_state`] so the save/restore contract can be
/// unit-tested without a live `wl_resource`.
pub(crate) unsafe fn apply_state_geometry(rec: *mut SurfaceRec) -> (i32, i32) {
    unsafe {
        if rec.is_null() {
            return (0, 0);
        }
        // While minimized, the live position/size hold the dock-flight animation
        // target; focus-drop or suspended-state reconfigures must neither
        // clobber that flight geometry nor consume `saved_floating_rect`.
        if (*rec).window.minimized {
            let size = (*rec)
                .saved_minimize_rect
                .map(|r| r.size)
                .unwrap_or((*rec).window.size);
            return state_configure_dimensions(size);
        }
        if (*rec).window.state.fullscreen {
            capture_floating_rect_if_needed(rec);
            // Re-entering a state discards any half-finished restore: the
            // committed sizes that follow belong to the new state, not to the
            // abandoned floating geometry.
            (*rec).restore_pending_size = None;
            (*rec).restore_stale_size = None;
            if !(*rec).state.is_null() {
                let rect = (*(*rec).state).output_rect_for_window((*rec).window.id);
                reposition_toplevel_with_popups(rec, rect.origin);
                (*rec).window.size = rect.size;
                (*rec).layout_target = Some(rect);
                (rect.size.w, rect.size.h)
            } else {
                (0, 0)
            }
        } else if (*rec).window.state.maximized {
            capture_floating_rect_if_needed(rec);
            (*rec).restore_pending_size = None;
            (*rec).restore_stale_size = None;
            if !(*rec).state.is_null() {
                let rect = (*(*rec).state).work_area_for_window((*rec).window.id);
                reposition_toplevel_with_popups(rec, rect.origin);
                (*rec).window.size = rect.size;
                (*rec).layout_target = Some(rect);
                (rect.size.w, rect.size.h)
            } else {
                (0, 0)
            }
        } else {
            if let Some(saved) = (*rec).saved_floating_rect.take() {
                let stale_size = (*rec).window.size;
                reposition_toplevel_with_popups(rec, saved.origin);
                (*rec).window.size = saved.size;
                if saved.size.w > 0 && saved.size.h > 0 {
                    (*rec).restore_pending_size = Some(saved.size);
                    (*rec).restore_stale_size =
                        (stale_size.w > 0 && stale_size.h > 0).then_some(stale_size);
                }
            } else if (*rec).layout_target.is_some() {
                // Exiting maximized/fullscreen with no saved floating geometry
                // (e.g. a brand-new window that maximized pre-map): clear the
                // maximized size so the client decides its floating size rather
                // than replaying the work-area/output dimensions.
                (*rec).window.size = tessera_primitives::Size { w: 0, h: 0 };
                (*rec).restore_pending_size = None;
                (*rec).restore_stale_size = None;
            }
            (*rec).layout_target = None;
            state_configure_dimensions((*rec).window.size)
        }
    }
}

/// Drop every compositor-managed state bit and the associated save/restore
/// bookkeeping. For paths that install a new floating geometry outright
/// (IPC `set_window_geometry`): the caller's rectangle replaces the floating
/// geometry, so the saved rect must be consumed — leaving it set would make
/// the next maximize skip its capture (`is_none()` guard) and the following
/// restore resurrect the *previous* floating size instead of the current one.
pub(crate) unsafe fn leave_state_floating_geometry(rec: *mut SurfaceRec) {
    unsafe {
        if rec.is_null() {
            return;
        }
        (*rec).window.state.maximized = false;
        (*rec).window.state.fullscreen = false;
        (*rec).saved_floating_rect = None;
        (*rec).restore_pending_size = None;
        (*rec).restore_stale_size = None;
    }
}

/// Common path for state transitions: update compositor-owned geometry and
/// send a configure carrying both the new states array and the authoritative
/// current size.
pub(crate) unsafe fn reconfigure_with_state(rec: *mut SurfaceRec) {
    unsafe {
        if rec.is_null() {
            return;
        }
        let (w, h) = apply_state_geometry(rec);
        reconfigure_with_size(rec, w, h);
    }
}

/// Record an interactive-resize size: update the model and, if the size moved,
/// owe the client one coalesced `xdg_toplevel.configure`.
///
/// Returns whether a configure is now owed. Pure bookkeeping over the record so
/// the coalescing rule is testable without a display: the model size always
/// follows the newest pointer position, while the wire message is deduplicated
/// and flushed at most once per dispatch pass.
pub(crate) fn coalesce_interactive_size(
    rec: &mut SurfaceRec,
    size: tessera_primitives::Size,
) -> bool {
    if rec.window.size == size {
        return rec.pending_configure_size.is_some();
    }
    rec.window.size = size;
    rec.pending_configure_size = Some(size);
    true
}

/// Post an `xdg_toplevel.configure` with an explicit width/height (the
/// tiling path forces a size, unlike the state-bit path). `w`/`h` of 0 mean
/// "client decides" per xdg-shell. The current window-state bits are sent
/// unchanged; tiling carries no protocol state of its own.
pub(crate) unsafe fn reconfigure_with_size(rec: *mut SurfaceRec, w: i32, h: i32) {
    unsafe {
        if rec.is_null() {
            return;
        }
        // An explicit size configure supersedes a pending state restore: the
        // compositor is driving geometry directly again (tiling, IPC
        // set-geometry, interactive resize), so the commit guard must stop
        // pinning the restored size. The restore path itself lands here with
        // the very size it armed, so it survives this check.
        if let Some(target) = (*rec).restore_pending_size
            && (target.w != w || target.h != h)
        {
            (*rec).restore_pending_size = None;
            (*rec).restore_stale_size = None;
        }
        if (*rec).xdg_toplevel.is_null() {
            return;
        }
        if (*rec).xdg_toplevel_version >= 4 && !(*rec).state.is_null() {
            let bounds = (*(*rec).state).output_rect_for_window((*rec).window.id);
            ffi::wl_resource_post_event(
                (*rec).xdg_toplevel,
                ffi::XDG_TOPLEVEL_CONFIGURE_BOUNDS,
                bounds.size.w.max(0),
                bounds.size.h.max(0),
            );
        }
        let mut states = (*rec).window.state.to_state_array();
        if (*rec).xdg_toplevel_version >= 2
            && (*rec).window.layout_role == tessera_desktop::layout::LayoutRole::Tiled
        {
            states.push(ffi::XDG_TOPLEVEL_STATE_TILED_LEFT);
            states.push(ffi::XDG_TOPLEVEL_STATE_TILED_RIGHT);
            states.push(ffi::XDG_TOPLEVEL_STATE_TILED_TOP);
            states.push(ffi::XDG_TOPLEVEL_STATE_TILED_BOTTOM);
        }
        if (*rec).xdg_toplevel_version >= 6
            && ((*rec).window.minimized || (*rec).window.suspended_by_modal || (*rec).xdg_suspended)
        {
            states.push(ffi::XDG_TOPLEVEL_STATE_SUSPENDED);
        }
        let mut arr = ffi::wl_array::empty();
        // Pack the active state values into a wl_array as u32s. Each state entry
        // is one `uint` per the protocol, so the array's element size is 4.
        if !states.is_empty() {
            let bytes_needed = states.len() * std::mem::size_of::<u32>();
            let buf = malloc(bytes_needed) as *mut u32;
            if !buf.is_null() {
                for (i, s) in states.iter().enumerate() {
                    std::ptr::write(buf.add(i), *s);
                }
                arr.size = bytes_needed;
                arr.alloc = bytes_needed;
                arr.data = buf as *mut c_void;
            }
        }
        ffi::wl_resource_post_event(
            (*rec).xdg_toplevel,
            ffi::XDG_TOPLEVEL_CONFIGURE,
            w,
            h,
            &mut arr as *mut ffi::wl_array,
        );
        if !arr.data.is_null() {
            free(arr.data);
        }
        // Also fire xdg_surface.configure so the client acks the new state.
        if !(*rec).xdg_surface.is_null() {
            send_xdg_surface_configure(rec);
        }
    }
}

unsafe extern "C" fn toplevel_set_maximized(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut SurfaceRec;
        if rec.is_null() {
            return;
        }
        (*rec).window.state.maximized = true;
        // Per xdg-shell, state requests before the initial commit take effect
        // on the initial configure once all startup metadata (`set_app_id`,
        // `set_parent`) has been sent.
        if (*rec).xdg_configured {
            reconfigure_with_state(rec);
        }
    }
}

unsafe extern "C" fn toplevel_unset_maximized(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut SurfaceRec;
        if rec.is_null() {
            return;
        }
        (*rec).window.state.maximized = false;
        if (*rec).xdg_configured {
            reconfigure_with_state(rec);
        }
    }
}

unsafe extern "C" fn toplevel_set_fullscreen(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    _output: *mut ffi::wl_resource,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut SurfaceRec;
        if rec.is_null() {
            return;
        }
        (*rec).window.state.fullscreen = true;
        if (*rec).xdg_configured {
            reconfigure_with_state(rec);
        }
    }
}

unsafe extern "C" fn toplevel_unset_fullscreen(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut SurfaceRec;
        if rec.is_null() {
            return;
        }
        (*rec).window.state.fullscreen = false;
        if (*rec).xdg_configured {
            reconfigure_with_state(rec);
        }
    }
}

/// `xdg_toplevel.set_minimized`: the client asks the compositor to hide it.
/// Unlike maximize/fullscreen this is not a configure state — the compositor
/// stops rendering and hit-testing the surface but keeps it mapped so the
/// client retains its buffers and can be restored. If the minimized toplevel
/// held keyboard focus, drop it (post `wl_keyboard.leave`, clear activated)
/// so typing no longer routes to an invisible window. Restore happens when a
/// later focus gain clears the flag (see `set_activated_for_surface`).
unsafe extern "C" fn toplevel_set_minimized(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut SurfaceRec;
        if rec.is_null() {
            return;
        }
        minimize_toplevel_record(rec);
    }
}

/// The rect a minimize flight aims at for `window_id`: the style-adjusted
/// resting dock-icon rect when the shell has reported one, else the legacy
/// screen-edge stub derived from `window_rect`. Shared by the minimize and
/// restore paths so a window flies out of the point it flew into.
pub(crate) fn minimize_flight_target(
    state: &State,
    window_id: tessera_desktop::window::WindowId,
    window_rect: tessera_primitives::Rect,
) -> tessera_primitives::Rect {
    if let Some(icon) = state.minimize_targets.get(&window_id) {
        return tessera_desktop::transition::minimize_target_rect(state.minimize_animation, *icon);
    }
    let screen_h = state.output_geometry.logical_rect().size.h;
    tessera_primitives::Rect {
        origin: tessera_primitives::Point {
            x: window_rect.origin.x + window_rect.size.w / 4,
            y: screen_h - 20,
        },
        size: tessera_primitives::Size {
            w: (window_rect.size.w / 2).max(40),
            h: 20,
        },
    }
}

/// The transition driving a minimize flight (or, with `from` on the icon
/// side, a restore). When the window has a reported dock tile the transition
/// carries the configured genie/scale/suck effect and per-style timing; the
/// stub fallback keeps the legacy plain lerp.
pub(crate) fn minimize_transition(
    state: &State,
    window_id: tessera_desktop::window::WindowId,
    from: tessera_primitives::Rect,
) -> tessera_desktop::transition::WindowTransition {
    let now = state.now_ms();
    match state.minimize_targets.get(&window_id) {
        Some(icon) => tessera_desktop::transition::WindowTransition::minimize(
            from,
            now,
            state.minimize_animation,
            *icon,
        ),
        None => tessera_desktop::transition::WindowTransition::new(from, now),
    }
}

/// Apply compositor-internal minimization to one live toplevel record.
/// Kept separate from the protocol callback so shell/IPC actions follow the
/// exact same focus, configure, and client-flush semantics.
pub(crate) unsafe fn minimize_toplevel_record(rec: *mut SurfaceRec) {
    unsafe {
        if rec.is_null() || (*rec).xdg_toplevel.is_null() || (*rec).window.minimized {
            return;
        }
        let state = (*rec).state;
        let old = tessera_primitives::Rect {
            origin: (*rec).position,
            size: (*rec).window.size,
        };
        // Save pre-minimize geometry in its own slot, strictly separate from
        // `saved_floating_rect`, so minimize/unminimize never disturbs
        // maximize/fullscreen restore state and works identically under
        // reduced motion.
        (*rec).saved_minimize_rect = Some(old);
        if !state.is_null() && !(*state).reduced_motion {
            let window_id = (*rec).window.id;
            let target = minimize_flight_target(&*state, window_id, old);
            (*rec).window.transition = Some(minimize_transition(&*state, window_id, old));
            // The flight target moves the window toward the dock; popups are
            // unmapped by the minimize path's focus loss in practice, but keep
            // the subtree coherent if one is still up.
            reposition_toplevel_with_popups(rec, target.origin);
            (*rec).window.size = target.size;
        }
        (*rec).window.minimized = true;
        if state.is_null() {
            return;
        }
        let descendants: Vec<*mut SurfaceRec> = (*state)
            .live_surfaces_pub()
            .filter(|p| {
                let p = *p;
                !p.is_null()
                    && p != rec
                    && !(*p).xdg_toplevel.is_null()
                    && !(*p).window.minimized
                    && is_transient_descendant_of(p, rec, &*state)
            })
            .collect();
        for child in descendants {
            (*child).window.minimized = true;
        }
        // A minimized toplevel is no longer a valid focus target on any seat.
        // This free protocol handler mirrors the complete dependency set in
        // `Server::change_keyboard_focus`, not just wl_keyboard.
        let root = surface_root_toplevel(rec);
        let seats = (*state).seats.keys().copied().collect::<Vec<_>>();
        let mut focus_dropped = false;
        for seat in seats {
            let Some(_guard) = ActiveSeatGuard::enter_existing(&mut *state, seat) else {
                continue;
            };
            let old_focus = (*state).keyboard_focus;
            if old_focus.is_null() {
                continue;
            }
            let focused_rec = ffi::wl_resource_get_user_data(old_focus) as *mut SurfaceRec;
            if focused_rec.is_null() || surface_root_toplevel(focused_rec) != root {
                continue;
            }
            let serial = ffi::wl_display_next_serial((*state).display);
            let old_client = ffi::wl_resource_get_client(old_focus);
            let keyboards = (*state)
                .keyboard_resources
                .iter()
                .copied()
                .filter(|keyboard| {
                    !keyboard.is_null() && ffi::wl_resource_get_client(*keyboard) == old_client
                })
                .collect::<Vec<_>>();
            for keyboard in keyboards {
                ffi::wl_resource_post_event(keyboard, ffi::WL_KEYBOARD_LEAVE, serial, old_focus);
            }
            (*state).keyboard_focus = std::ptr::null_mut();
            keyboard_focus_dependencies_changed(state, old_focus, std::ptr::null_mut());
            // Focus moves on to the next window instead of dying with the
            // minimized one. `window.minimized` is already set, so the
            // fallback scan skips this window; dispatch applies the
            // restoration after this callback returns.
            let fallback = keyboard_focus_fallback(&*state, seat, std::ptr::null_mut());
            if !fallback.is_null() {
                (*state).pending_keyboard_focus.insert(
                    seat,
                    DeferredKeyboardFocus {
                        target: fallback,
                        restoring_from: old_focus,
                    },
                );
            }
            focus_dropped = true;
        }
        if focus_dropped {
            (*rec).window.state.activated = false;
            reconfigure_with_state(rec);
        }
        ffi::wl_display_flush_clients((*state).display);
    }
}

/// Restore a minimized toplevel's pre-minimize position and size and clear its
/// minimized flag, returning the restored rectangle.
///
/// Consumes `saved_minimize_rect` without touching `saved_floating_rect`:
/// - For maximized/fullscreen windows, restores to the current work area /
///   output rect (keeping `saved_floating_rect` intact for a later unmaximize).
/// - For floating windows, restores the exact pre-minimize rect.
pub(crate) unsafe fn restore_minimized_geometry(rec: *mut SurfaceRec) -> tessera_primitives::Rect {
    unsafe {
        let saved_min = (*rec).saved_minimize_rect.take();
        let target = if (*rec).window.state.fullscreen && !(*rec).state.is_null() {
            (*(*rec).state).output_rect_for_window((*rec).window.id)
        } else if (*rec).window.state.maximized && !(*rec).state.is_null() {
            (*(*rec).state).work_area_for_window((*rec).window.id)
        } else if let Some(saved) = saved_min {
            saved
        } else {
            tessera_primitives::Rect {
                origin: (*rec).position,
                size: (*rec).window.size,
            }
        };
        reposition_toplevel_with_popups(rec, target.origin);
        (*rec).window.size = target.size;
        (*rec).window.minimized = false;
        target
    }
}

// ----- interactive move / resize -----------------------------------------
//
// `xdg_toplevel.move` / `resize` start an interactive grab when the supplied
// serial matches the last pointer-button press. While the grab is active,
// pointer motion updates the window's geometry (move: translate position;
// resize: grow/shrink along the requested edges, clamped to size hints).
// Button release ends the grab.
//
// The grab is compositor-side: the window moves whether or not the client
// cooperative-processes; the client still receives `wl_pointer.motion`
// events as normal during the grab (per protocol, the pointer stays with
// the surface that had it when the grab began).

/// Compute re-anchored origin when tearing off a maximized or fullscreen window via interactive drag.
///
/// In maximized / fullscreen state, the user grab position `cursor` is relative to screen coordinates.
/// To ensure the floating window stays directly underneath the user's cursor without jumping,
/// the horizontal position is placed proportionally based on where along the maximized width the
/// grab happened, and the vertical offset is preserved from the top of the window (keeping the cursor
/// locked to the title bar / grab header).
pub(crate) fn reanchor_tear_off(
    cursor: (f32, f32),
    current_origin: tessera_primitives::Point,
    current_size: tessera_primitives::Size,
    target_size: tessera_primitives::Size,
) -> tessera_primitives::Point {
    let (cursor_x, cursor_y) = cursor;
    let curr_x = current_origin.x as f32;
    let curr_y = current_origin.y as f32;
    let curr_w = current_size.w as f32;
    let curr_h = current_size.h as f32;
    let target_w = (target_size.w.max(1)) as f32;
    let target_h = (target_size.h.max(1)) as f32;

    // Horizontal ratio: where in the maximized/fullscreen window was the cursor grabbed?
    let ratio_x = if curr_w > 0.0 {
        ((cursor_x - curr_x) / curr_w).clamp(0.0, 1.0)
    } else {
        0.5
    };

    let new_x = cursor_x - ratio_x * target_w;

    // Vertical handling:
    // If grabbed within the floating height bounds, preserve absolute delta (title bar offset).
    // If grabbed below target_h (e.g. middle of a large fullscreen window), scale proportionally.
    let delta_y = cursor_y - curr_y;
    let new_y = if delta_y >= 0.0 && delta_y < target_h {
        cursor_y - delta_y
    } else if curr_h > 0.0 {
        let ratio_y = (delta_y / curr_h).clamp(0.0, 1.0);
        cursor_y - ratio_y * target_h
    } else {
        cursor_y
    };

    tessera_primitives::Point {
        x: new_x.round() as i32,
        y: new_y.round() as i32,
    }
}

/// Detach a toplevel from any tiled, maximized, or fullscreen layout and initiate an
/// interactive move. When tearing off from maximized or fullscreen state, the floating
/// position is dynamically re-anchored so that the cursor maintains its relative horizontal
/// ratio and vertical grab depth on the restored window.
pub(crate) unsafe fn begin_toplevel_interactive_move(rec: *mut SurfaceRec, origin: (f32, f32)) {
    unsafe {
        if rec.is_null() {
            return;
        }
        let state_ptr = (*rec).state;
        if state_ptr.is_null() {
            return;
        }

        let was_maximized = (*rec).window.state.maximized;
        let was_fullscreen = (*rec).window.state.fullscreen;
        let was_tiled = (*rec).window.layout_role != tessera_desktop::layout::LayoutRole::Floating;

        let start_position = if was_maximized || was_fullscreen {
            let curr_origin = (*rec).position;
            let curr_size = (*rec).window.size;

            let target_size = if let Some(saved) = (*rec).saved_floating_rect.take() {
                saved.size
            } else {
                let hints = (*rec).window.size_hints;
                let default_w = if hints.min_w > 0 {
                    hints.min_w
                } else {
                    (curr_size.w * 7 / 10).max(320)
                };
                let default_h = if hints.min_h > 0 {
                    hints.min_h
                } else {
                    (curr_size.h * 7 / 10).max(240)
                };
                let w = if hints.max_w > 0 {
                    default_w.min(hints.max_w)
                } else {
                    default_w
                };
                let h = if hints.max_h > 0 {
                    default_h.min(hints.max_h)
                } else {
                    default_h
                };
                tessera_primitives::Size { w, h }
            };

            let reanchored = reanchor_tear_off(origin, curr_origin, curr_size, target_size);

            (*rec).window.state.maximized = false;
            (*rec).window.state.fullscreen = false;
            (*rec).window.layout_role = tessera_desktop::layout::LayoutRole::Floating;
            (*rec).layout_target = None;
            // Arm the commit guard with the restored floating size: the client
            // still has maximized-sized buffers in flight during the drag, and
            // latching one would overwrite `window.size` and persist the
            // maximized size on button release.
            (*rec).restore_pending_size =
                (target_size.w > 0 && target_size.h > 0).then_some(target_size);
            (*rec).restore_stale_size = (curr_size.w > 0 && curr_size.h > 0).then_some(curr_size);
            (*rec).window.size = target_size;

            reposition_toplevel_with_popups(rec, reanchored);
            let (w, h) = state_configure_dimensions(target_size);
            reconfigure_with_size(rec, w, h);

            reanchored
        } else {
            if was_tiled {
                (*rec).window.layout_role = tessera_desktop::layout::LayoutRole::Floating;
                (*rec).layout_target = None;
            }
            (*rec).position
        };

        (*state_ptr).interactive = Some(tessera_desktop::window::Interactive::Move {
            window_id: (*rec).window.id,
            origin,
            start_position,
        });
        (*state_ptr).compositor_pointer_grab = false;
        (*state_ptr).damaged_windows.insert((*rec).window.id);
    }
}

unsafe extern "C" fn toplevel_move(
    client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    seat: *mut ffi::wl_resource,
    _serial: u32,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut SurfaceRec;
        if rec.is_null() {
            return;
        }
        let state_ptr = (*rec).state;
        if state_ptr.is_null()
            || !(*state_ptr).implicit_grab_active
            || seat.is_null()
            || ffi::wl_resource_get_client(seat) != client
            || ffi::wl_resource_get_client((*rec).resource) != client
        {
            return;
        }
        if (*state_ptr).interactive.is_some() {
            return; // Already grabbing; ignore.
        }
        let origin = ((*state_ptr).pointer_x, (*state_ptr).pointer_y);
        begin_toplevel_interactive_move(rec, origin);
    }
}

unsafe extern "C" fn toplevel_resize(
    client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    seat: *mut ffi::wl_resource,
    _serial: u32,
    edges: u32,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut SurfaceRec;
        if rec.is_null() {
            return;
        }
        let state_ptr = (*rec).state;
        if state_ptr.is_null()
            || !(*state_ptr).implicit_grab_active
            || seat.is_null()
            || ffi::wl_resource_get_client(seat) != client
            || ffi::wl_resource_get_client((*rec).resource) != client
        {
            return;
        }
        if (*state_ptr).interactive.is_some() {
            return;
        }
        let edges = tessera_desktop::window::ResizeEdges(edges);
        if edges.is_none() {
            return;
        }
        (*rec).window.layout_role = tessera_desktop::layout::LayoutRole::Floating;
        (*rec).window.state.maximized = false;
        (*rec).window.state.fullscreen = false;
        (*rec).window.state.resizing = true;
        reconfigure_with_state(rec);
        let start_size = if (*rec).window.size.w > 0 && (*rec).window.size.h > 0 {
            (*rec).window.size
        } else {
            (*rec)
                .window_geometry
                .map(|geometry| geometry.size)
                .unwrap_or_else(|| surface_logical_size(&*rec))
        };
        (*state_ptr).interactive = Some(tessera_desktop::window::Interactive::Resize {
            window_id: (*rec).window.id,
            edges,
            origin: ((*state_ptr).pointer_x, (*state_ptr).pointer_y),
            start_position: (*rec).position,
            start_size,
        });
        (*state_ptr).compositor_pointer_grab = false;
    }
}

/// Apply a pointer-motion delta to an active interactive grab. Returns
/// `true` if the motion was consumed by the grab (the position changed) and
/// the caller may want to still forward the motion event to the focused
/// client, or `false` if there was no active grab.
///
/// On resize, the new window size is clamped to the toplevel's `size_hints`
/// (min and max) and a minimum of 1×1. The server then posts a fresh
/// `xdg_toplevel.configure` with the new width/height so the client can
/// reallocate its buffer.
impl Server {
    /// Post a size `xdg_toplevel.configure` for every surface whose interactive
    /// resize accumulated a new target during the last dispatch pass.
    ///
    /// Called once per `Server::dispatch`, after the event loop drained: the
    /// coalescing window is exactly one pass of client events, which is the
    /// smallest unit that can produce more than one size for a single
    /// composited frame. Posting here rather than inside `pointer_motion` keeps
    /// the per-event path allocation-free and leaves the protocol shape
    /// unchanged — one `xdg_toplevel.configure` plus one `xdg_surface.configure`
    /// per surface per pass.
    pub(crate) fn flush_pending_size_configures(&mut self) {
        let pending: Vec<*mut SurfaceRec> = self
            .state
            .live_surfaces()
            .filter(|pointer| unsafe { !(**pointer).pending_configure_size.is_none() })
            .collect();
        for pointer in pending {
            unsafe {
                let Some(size) = (*pointer).pending_configure_size.take() else {
                    continue;
                };
                reconfigure_with_size(pointer, size.w, size.h);
            }
        }
    }

    pub(crate) fn apply_interactive_motion(&mut self, x: f32, y: f32) -> bool {
        let interactive = match self.state.interactive {
            Some(i) => i,
            None => return false,
        };
        // Find the surface rec backing this window id.
        let rec_ptr: *mut SurfaceRec = self.find_surface_by_window_id(interactive.window_id());
        if rec_ptr.is_null() {
            self.state.interactive = None;
            self.state.compositor_pointer_grab = false;
            return false;
        }
        match interactive {
            tessera_desktop::window::Interactive::Move {
                start_position,
                origin,
                ..
            } => {
                let new_x = start_position.x as f32 + (x - origin.0);
                let new_y = start_position.y as f32 + (y - origin.1);
                // Round to integer logical pixels.
                let pos = tessera_primitives::Point {
                    x: new_x.round() as i32,
                    y: new_y.round() as i32,
                };
                unsafe {
                    consume_placement_nudge(&mut *rec_ptr, pos);
                    reposition_toplevel_with_popups(rec_ptr, pos);
                }
                self.state.damaged_windows.insert(interactive.window_id());
                true
            }
            tessera_desktop::window::Interactive::Resize {
                edges,
                origin,
                start_position,
                start_size,
                ..
            } => {
                let dx = (x - origin.0).round() as i32;
                let dy = (y - origin.1).round() as i32;
                let mut new_x = start_position.x;
                let mut new_y = start_position.y;
                let mut new_w = start_size.w;
                let mut new_h = start_size.h;
                // Horizontal axis.
                if edges.has_right() {
                    new_w = start_size.w + dx;
                } else if edges.has_left() {
                    new_w = start_size.w - dx;
                    new_x = start_position.x + dx;
                }
                // Vertical axis.
                if edges.has_bottom() {
                    new_h = start_size.h + dy;
                } else if edges.has_top() {
                    new_h = start_size.h - dy;
                    new_y = start_position.y + dy;
                }
                // Clamp to size hints and a 1×1 floor. If a max constraint
                // forces a smaller size on the growing side, also pull back the
                // position to keep the opposite edge anchored.
                let hints = unsafe { (*rec_ptr).window.size_hints };
                let min_w = hints.min_w.max(1);
                let min_h = hints.min_h.max(1);
                let max_w = if hints.max_w > 0 {
                    hints.max_w
                } else {
                    i32::MAX
                };
                let max_h = if hints.max_h > 0 {
                    hints.max_h
                } else {
                    i32::MAX
                };
                if new_w < min_w {
                    if edges.has_left() {
                        new_x += min_w - new_w;
                    }
                    new_w = min_w;
                } else if new_w > max_w {
                    if edges.has_left() {
                        new_x += max_w - new_w;
                    }
                    new_w = max_w;
                }
                if new_h < min_h {
                    if edges.has_top() {
                        new_y += min_h - new_h;
                    }
                    new_h = min_h;
                } else if new_h > max_h {
                    if edges.has_top() {
                        new_y += max_h - new_h;
                    }
                    new_h = max_h;
                }
                // Apply and send a configure with the new dimensions so the
                // client reallocates its buffer.
                unsafe {
                    let pos = tessera_primitives::Point { x: new_x, y: new_y };
                    consume_placement_nudge(&mut *rec_ptr, pos);
                    reposition_toplevel_with_popups(rec_ptr, pos);
                    // A user-driven resize supersedes any pending state
                    // restore; commits during the drag carry stale buffers.
                    (*rec_ptr).restore_pending_size = None;
                    (*rec_ptr).restore_stale_size = None;

                    // One `xdg_toplevel.configure` per *frame*, not per input
                    // event. A high-resolution mouse delivers several motion
                    // events per refresh interval; each used to allocate a
                    // state array and post a configure, so the client rebuilt
                    // its buffer several times for one displayed frame. The
                    // intermediary sizes were never composited.
                    //
                    // The model's `size` is updated on every event — that is
                    // what the compositor renders and what the hit test uses —
                    // but the wire configure is coalesced: the last size of a
                    // frame is the one posted, and `finish_interactive` posts
                    // the final size after the grab ends. A single event whose
                    // size equals what the client already knows sends nothing.
                    coalesce_interactive_size(
                        &mut *rec_ptr,
                        tessera_primitives::Size { w: new_w, h: new_h },
                    );
                }
                self.state.damaged_windows.insert(interactive.window_id());
                true
            }
        }
    }

    pub(crate) fn find_surface_by_window_id(
        &self,
        id: tessera_desktop::window::WindowId,
    ) -> *mut SurfaceRec {
        for p in self.state.live_surfaces() {
            if unsafe { (*p).window.id } == id {
                return p;
            }
        }
        std::ptr::null_mut()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cascading_menu_flips_to_left_when_right_side_is_constrained() {
        let (origin, size) = constrain_positioner(
            tessera_primitives::Rect::new(850, 100, 50, 40),
            tessera_primitives::Size { w: 260, h: 160 },
            4, // right
            4, // right
            tessera_primitives::Point::default(),
            POSITIONER_FLIP_X,
            tessera_primitives::Rect::new(0, 0, 1_000, 800),
        );

        assert_eq!(origin, tessera_primitives::Point { x: 590, y: 40 });
        assert_eq!(size, tessera_primitives::Size { w: 260, h: 160 });
    }

    #[test]
    fn corner_popup_can_flip_on_both_axes() {
        let (origin, size) = constrain_positioner(
            tessera_primitives::Rect::new(900, 700, 50, 40),
            tessera_primitives::Size { w: 200, h: 150 },
            8, // bottom-right
            8, // bottom-right
            tessera_primitives::Point::default(),
            POSITIONER_FLIP_X | POSITIONER_FLIP_Y,
            tessera_primitives::Rect::new(0, 0, 1_000, 800),
        );

        assert_eq!(origin, tessera_primitives::Point { x: 700, y: 550 });
        assert_eq!(size, tessera_primitives::Size { w: 200, h: 150 });
    }

    #[test]
    fn failed_flip_falls_through_to_slide_then_resize() {
        let (origin, size) = constrain_positioner(
            tessera_primitives::Rect::new(10, 10, 10, 10),
            tessera_primitives::Size { w: 120, h: 20 },
            4, // right
            4, // right
            tessera_primitives::Point::default(),
            POSITIONER_FLIP_X | POSITIONER_SLIDE_X | POSITIONER_RESIZE_X,
            tessera_primitives::Rect::new(0, 0, 100, 100),
        );

        assert_eq!(origin.x, 0);
        assert_eq!(size.w, 100);
    }

    #[test]
    fn reanchor_tear_off_centers_and_preserves_titlebar_grab() {
        let current_origin = tessera_primitives::Point { x: 0, y: 0 };
        let current_size = tessera_primitives::Size { w: 1920, h: 1080 };
        let target_size = tessera_primitives::Size { w: 800, h: 600 };

        // Center grab on maximized title bar: (960, 20)
        let reanchored =
            reanchor_tear_off((960.0, 20.0), current_origin, current_size, target_size);
        // Ratio x is 960 / 1920 = 0.5. Target w is 800.
        // New x = 960 - 0.5 * 800 = 560.
        // New y = 20 - 20 = 0.
        assert_eq!(reanchored, tessera_primitives::Point { x: 560, y: 0 });

        // Cursor at 960 is 400px from left of 800px window (50% width).
        assert_eq!(960 - reanchored.x, 400);
        // Cursor at 20 is 20px from top of window.
        assert_eq!(20 - reanchored.y, 20);
    }

    #[test]
    fn reanchor_tear_off_scales_horizontal_ratio_consistently() {
        let current_origin = tessera_primitives::Point { x: 0, y: 0 };
        let current_size = tessera_primitives::Size { w: 2000, h: 1000 };
        let target_size = tessera_primitives::Size { w: 1000, h: 500 };

        // Grab at 80% width (1600, 30)
        let reanchored_right =
            reanchor_tear_off((1600.0, 30.0), current_origin, current_size, target_size);
        // 1600 - 0.8 * 1000 = 800.
        assert_eq!(reanchored_right, tessera_primitives::Point { x: 800, y: 0 });
        assert_eq!(1600 - reanchored_right.x, 800); // 80% of 1000px

        // Grab at 20% width (400, 30)
        let reanchored_left =
            reanchor_tear_off((400.0, 30.0), current_origin, current_size, target_size);
        // 400 - 0.2 * 1000 = 200.
        assert_eq!(reanchored_left, tessera_primitives::Point { x: 200, y: 0 });
        assert_eq!(400 - reanchored_left.x, 200); // 20% of 1000px
    }

    #[test]
    fn reanchor_tear_off_handles_fullscreen_deep_grabs() {
        let current_origin = tessera_primitives::Point { x: 0, y: 0 };
        let current_size = tessera_primitives::Size { w: 1920, h: 1080 };
        let target_size = tessera_primitives::Size { w: 600, h: 400 };

        // Super+drag at bottom-middle (960, 810) - 75% down
        let reanchored =
            reanchor_tear_off((960.0, 810.0), current_origin, current_size, target_size);
        // ratio_x = 0.5 -> new_x = 960 - 300 = 660.
        // ratio_y = 810 / 1080 = 0.75 -> new_y = 810 - 0.75 * 400 = 510.
        assert_eq!(reanchored, tessera_primitives::Point { x: 660, y: 510 });

        // Cursor at (960, 810) is inside the 600x400 window starting at (660, 510).
        assert_eq!(960 - reanchored.x, 300); // 50% width
        assert_eq!(810 - reanchored.y, 300); // 75% height
    }
}
