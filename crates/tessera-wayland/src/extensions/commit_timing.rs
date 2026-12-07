use super::*;

// ----- commit-timing-v1 ---------------------------------------------------

const COMMIT_TIMING_MANAGER_ERROR_EXISTS: u32 = 0;
const COMMIT_TIMER_ERROR_INVALID_TIMESTAMP: u32 = 0;
const COMMIT_TIMER_ERROR_TIMESTAMP_EXISTS: u32 = 1;
const COMMIT_TIMER_ERROR_SURFACE_DESTROYED: u32 = 2;

struct CommitTimerRec {
    surface: *mut SurfaceRec,
}

static COMMIT_TIMING_MANAGER_IMPL: ffi::wp_commit_timing_manager_v1_interface_impl =
    ffi::wp_commit_timing_manager_v1_interface_impl {
        destroy: crate::res_destroy,
        get_timer: commit_timing_get_timer,
    };

static COMMIT_TIMER_IMPL: ffi::wp_commit_timer_v1_interface_impl =
    ffi::wp_commit_timer_v1_interface_impl {
        set_timestamp: commit_timer_set_timestamp,
        destroy: commit_timer_destroy,
    };

pub(crate) unsafe extern "C" fn commit_timing_bind(
    client: *mut ffi::wl_client,
    data: *mut c_void,
    version: u32,
    id: u32,
) {
    unsafe {
        let res = ffi::checked_resource_create(
            client,
            &ffi::wp_commit_timing_manager_v1_interface,
            version as c_int,
            id,
        );
        if res.is_null() {
            return;
        }
        ffi::wl_resource_set_implementation(
            res,
            &COMMIT_TIMING_MANAGER_IMPL as *const _ as *const c_void,
            data,
            None,
        );
    }
}

unsafe extern "C" fn commit_timing_get_timer(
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
        if !(*rec).commit_timer_res.is_null() {
            ffi::wl_resource_post_error(
                mgr,
                COMMIT_TIMING_MANAGER_ERROR_EXISTS,
                c"wl_surface already has a wp_commit_timer_v1 object".as_ptr(),
            );
            return;
        }
        let ver = ffi::wl_resource_get_version(mgr);
        let res = ffi::checked_resource_create(client, &ffi::wp_commit_timer_v1_interface, ver, id);
        if res.is_null() {
            return;
        }
        let timer_rec = Box::into_raw(Box::new(CommitTimerRec { surface: rec }));
        ffi::wl_resource_set_implementation(
            res,
            &COMMIT_TIMER_IMPL as *const _ as *const c_void,
            timer_rec as *mut c_void,
            Some(commit_timer_resource_destroy),
        );
        (*rec).commit_timer_res = res;
    }
}

unsafe extern "C" fn commit_timer_set_timestamp(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    tv_sec_hi: u32,
    tv_sec_lo: u32,
    tv_nsec: u32,
) {
    unsafe {
        let timer_rec = ffi::wl_resource_get_user_data(resource) as *mut CommitTimerRec;
        if timer_rec.is_null() || (*timer_rec).surface.is_null() {
            ffi::wl_resource_post_error(
                resource,
                COMMIT_TIMER_ERROR_SURFACE_DESTROYED,
                c"wp_commit_timer_v1: wl_surface was destroyed".as_ptr(),
            );
            return;
        }
        if tv_nsec >= 1_000_000_000 {
            ffi::wl_resource_post_error(
                resource,
                COMMIT_TIMER_ERROR_INVALID_TIMESTAMP,
                c"wp_commit_timer_v1: tv_nsec must be < 1_000_000_000".as_ptr(),
            );
            return;
        }
        let surface = (*timer_rec).surface;
        if (*surface).pending_commit_timestamp_ns.is_some() {
            ffi::wl_resource_post_error(
                resource,
                COMMIT_TIMER_ERROR_TIMESTAMP_EXISTS,
                c"wp_commit_timer_v1: timestamp already set for pending commit".as_ptr(),
            );
            return;
        }
        let secs = (u64::from(tv_sec_hi) << 32) | u64::from(tv_sec_lo);
        let ns = secs
            .saturating_mul(1_000_000_000)
            .saturating_add(u64::from(tv_nsec));
        (*surface).pending_commit_timestamp_ns = Some(ns);
    }
}

unsafe extern "C" fn commit_timer_destroy(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
) {
    unsafe {
        ffi::wl_resource_destroy(resource);
    }
}

unsafe extern "C" fn commit_timer_resource_destroy(resource: *mut ffi::wl_resource) {
    unsafe {
        let timer_rec = ffi::wl_resource_get_user_data(resource) as *mut CommitTimerRec;
        if timer_rec.is_null() {
            return;
        }
        if !(*timer_rec).surface.is_null() {
            let surface = (*timer_rec).surface;
            if (*surface).commit_timer_res == resource {
                (*surface).commit_timer_res = std::ptr::null_mut();
                (*surface).pending_commit_timestamp_ns = None;
            }
        }
        drop(Box::from_raw(timer_rec));
    }
}

pub(crate) unsafe fn commit_timing_surface_destroyed(surface: *mut SurfaceRec) {
    unsafe {
        if surface.is_null() || (*surface).commit_timer_res.is_null() {
            return;
        }
        let timer_rec =
            ffi::wl_resource_get_user_data((*surface).commit_timer_res) as *mut CommitTimerRec;
        if !timer_rec.is_null() {
            (*timer_rec).surface = std::ptr::null_mut();
        }
        (*surface).commit_timer_res = std::ptr::null_mut();
    }
}
