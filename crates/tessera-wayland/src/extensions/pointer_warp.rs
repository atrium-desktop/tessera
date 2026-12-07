use super::*;

// ----- pointer-warp-v1 ----------------------------------------------------

static POINTER_WARP_IMPL: ffi::wp_pointer_warp_v1_interface_impl =
    ffi::wp_pointer_warp_v1_interface_impl {
        destroy: crate::res_destroy,
        warp_pointer: pointer_warp_warp,
    };

pub(crate) unsafe extern "C" fn pointer_warp_bind(
    client: *mut ffi::wl_client,
    data: *mut c_void,
    version: u32,
    id: u32,
) {
    unsafe {
        let res = ffi::checked_resource_create(
            client,
            &ffi::wp_pointer_warp_v1_interface,
            version as c_int,
            id,
        );
        if res.is_null() {
            return;
        }
        ffi::wl_resource_set_implementation(
            res,
            &POINTER_WARP_IMPL as *const _ as *const c_void,
            data,
            None,
        );
    }
}

unsafe extern "C" fn pointer_warp_warp(
    _client: *mut ffi::wl_client,
    mgr: *mut ffi::wl_resource,
    surface: *mut ffi::wl_resource,
    pointer: *mut ffi::wl_resource,
    x: i32,
    y: i32,
    _serial: u32,
) {
    unsafe {
        let state = ffi::wl_resource_get_user_data(mgr) as *mut State;
        if state.is_null() || surface.is_null() || pointer.is_null() {
            return;
        }
        let rec = ffi::wl_resource_get_user_data(surface) as *mut SurfaceRec;
        if rec.is_null() {
            return;
        }
        // Only warp when the requesting surface currently holds pointer focus
        // on the physical human seat (spec: ignored if not focused).
        let Some(seat_state) = (*state).seats.get(&crate::HUMAN_SEAT) else {
            return;
        };
        if seat_state.pointer_focus != surface {
            return;
        }
        let local_x = (x as f32 / 256.0).max(0.0);
        let local_y = (y as f32 / 256.0).max(0.0);
        let global_x = (*rec).position.x as f32 + local_x;
        let global_y = (*rec).position.y as f32 + local_y;
        (*state).pointer_x = global_x;
        (*state).pointer_y = global_y;
        ffi::wl_resource_post_event(pointer, ffi::WL_POINTER_MOTION, 0u32, x, y);
        if ffi::wl_resource_get_version(pointer) >= 5 {
            ffi::wl_resource_post_event(pointer, ffi::WL_POINTER_FRAME);
        }
    }
}
