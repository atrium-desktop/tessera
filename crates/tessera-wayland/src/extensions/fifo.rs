use super::*;

// ----- fifo-v1 ------------------------------------------------------------

const FIFO_MANAGER_ERROR_ALREADY_EXISTS: u32 = 0;
const FIFO_ERROR_SURFACE_DESTROYED: u32 = 0;

struct FifoSurfaceRec {
    surface: *mut SurfaceRec,
}

static FIFO_MANAGER_IMPL: ffi::wp_fifo_manager_v1_interface_impl =
    ffi::wp_fifo_manager_v1_interface_impl {
        destroy: crate::res_destroy,
        get_fifo: fifo_manager_get_fifo,
    };

static FIFO_IMPL: ffi::wp_fifo_v1_interface_impl = ffi::wp_fifo_v1_interface_impl {
    set_barrier: fifo_set_barrier,
    wait_barrier: fifo_wait_barrier,
    destroy: fifo_destroy,
};

pub(crate) unsafe extern "C" fn fifo_manager_bind(
    client: *mut ffi::wl_client,
    data: *mut c_void,
    version: u32,
    id: u32,
) {
    unsafe {
        let res = ffi::checked_resource_create(
            client,
            &ffi::wp_fifo_manager_v1_interface,
            version as c_int,
            id,
        );
        if res.is_null() {
            return;
        }
        ffi::wl_resource_set_implementation(
            res,
            &FIFO_MANAGER_IMPL as *const _ as *const c_void,
            data,
            None,
        );
    }
}

unsafe extern "C" fn fifo_manager_get_fifo(
    client: *mut ffi::wl_client,
    mgr: *mut ffi::wl_resource,
    id: u32,
    surface: *mut ffi::wl_resource,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(surface) as *mut SurfaceRec;
        if rec.is_null() {
            return;
        }
        if !(*rec).fifo_res.is_null() {
            ffi::wl_resource_post_error(
                mgr,
                FIFO_MANAGER_ERROR_ALREADY_EXISTS,
                c"wl_surface already has a wp_fifo_v1 object".as_ptr(),
            );
            return;
        }
        let ver = ffi::wl_resource_get_version(mgr);
        let res = ffi::checked_resource_create(client, &ffi::wp_fifo_v1_interface, ver, id);
        if res.is_null() {
            return;
        }
        let fifo_rec = Box::into_raw(Box::new(FifoSurfaceRec { surface: rec }));
        ffi::wl_resource_set_implementation(
            res,
            &FIFO_IMPL as *const _ as *const c_void,
            fifo_rec as *mut c_void,
            Some(fifo_resource_destroy),
        );
        (*rec).fifo_res = res;
    }
}

unsafe extern "C" fn fifo_set_barrier(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
) {
    unsafe {
        let fifo_rec = ffi::wl_resource_get_user_data(resource) as *mut FifoSurfaceRec;
        if fifo_rec.is_null() || (*fifo_rec).surface.is_null() {
            ffi::wl_resource_post_error(
                resource,
                FIFO_ERROR_SURFACE_DESTROYED,
                c"wp_fifo_v1: wl_surface was destroyed".as_ptr(),
            );
            return;
        }
        (*(*fifo_rec).surface).pending_fifo_set_barrier = true;
    }
}

unsafe extern "C" fn fifo_wait_barrier(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
) {
    unsafe {
        let fifo_rec = ffi::wl_resource_get_user_data(resource) as *mut FifoSurfaceRec;
        if fifo_rec.is_null() || (*fifo_rec).surface.is_null() {
            ffi::wl_resource_post_error(
                resource,
                FIFO_ERROR_SURFACE_DESTROYED,
                c"wp_fifo_v1: wl_surface was destroyed".as_ptr(),
            );
            return;
        }
        (*(*fifo_rec).surface).pending_fifo_wait_barrier = true;
    }
}

unsafe extern "C" fn fifo_destroy(_client: *mut ffi::wl_client, resource: *mut ffi::wl_resource) {
    unsafe {
        ffi::wl_resource_destroy(resource);
    }
}

unsafe extern "C" fn fifo_resource_destroy(resource: *mut ffi::wl_resource) {
    unsafe {
        let fifo_rec = ffi::wl_resource_get_user_data(resource) as *mut FifoSurfaceRec;
        if fifo_rec.is_null() {
            return;
        }
        if !(*fifo_rec).surface.is_null() {
            let surface = (*fifo_rec).surface;
            if (*surface).fifo_res == resource {
                (*surface).fifo_res = std::ptr::null_mut();
                (*surface).pending_fifo_set_barrier = false;
                (*surface).pending_fifo_wait_barrier = false;
                (*surface).fifo_barrier_pending = false;
            }
        }
        drop(Box::from_raw(fifo_rec));
    }
}

pub(crate) unsafe fn fifo_surface_destroyed(surface: *mut SurfaceRec) {
    unsafe {
        if surface.is_null() || (*surface).fifo_res.is_null() {
            return;
        }
        let fifo_rec = ffi::wl_resource_get_user_data((*surface).fifo_res) as *mut FifoSurfaceRec;
        if !fifo_rec.is_null() {
            (*fifo_rec).surface = std::ptr::null_mut();
        }
        (*surface).fifo_res = std::ptr::null_mut();
    }
}
