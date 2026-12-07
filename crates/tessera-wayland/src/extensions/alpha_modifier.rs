use super::*;

// ----- alpha-modifier-v1 --------------------------------------------------

const ALPHA_MODIFIER_ERROR_ALREADY_CONSTRUCTED: u32 = 0;
const ALPHA_MODIFIER_SURFACE_ERROR_NO_SURFACE: u32 = 0;

struct AlphaModifierSurfaceRec {
    surface: *mut SurfaceRec,
}

static ALPHA_MODIFIER_IMPL: ffi::wp_alpha_modifier_v1_interface_impl =
    ffi::wp_alpha_modifier_v1_interface_impl {
        destroy: crate::res_destroy,
        get_surface: alpha_modifier_get_surface,
    };

static ALPHA_MODIFIER_SURFACE_IMPL: ffi::wp_alpha_modifier_surface_v1_interface_impl =
    ffi::wp_alpha_modifier_surface_v1_interface_impl {
        destroy: alpha_modifier_surface_destroy,
        set_multiplier: alpha_modifier_surface_set_multiplier,
    };

pub(crate) unsafe extern "C" fn alpha_modifier_bind(
    client: *mut ffi::wl_client,
    data: *mut c_void,
    version: u32,
    id: u32,
) {
    unsafe {
        let res = ffi::checked_resource_create(
            client,
            &ffi::wp_alpha_modifier_v1_interface,
            version as c_int,
            id,
        );
        if res.is_null() {
            return;
        }
        ffi::wl_resource_set_implementation(
            res,
            &ALPHA_MODIFIER_IMPL as *const _ as *const c_void,
            data,
            None,
        );
    }
}

unsafe extern "C" fn alpha_modifier_get_surface(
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
        if !(*rec).alpha_modifier.is_null() {
            ffi::wl_resource_post_error(
                mgr,
                ALPHA_MODIFIER_ERROR_ALREADY_CONSTRUCTED,
                c"wl_surface already has a wp_alpha_modifier_surface_v1".as_ptr(),
            );
            return;
        }
        let ver = ffi::wl_resource_get_version(mgr);
        let res = ffi::checked_resource_create(
            client,
            &ffi::wp_alpha_modifier_surface_v1_interface,
            ver,
            id,
        );
        if res.is_null() {
            return;
        }
        let surf_rec = Box::into_raw(Box::new(AlphaModifierSurfaceRec { surface: rec }));
        ffi::wl_resource_set_implementation(
            res,
            &ALPHA_MODIFIER_SURFACE_IMPL as *const _ as *const c_void,
            surf_rec as *mut c_void,
            Some(alpha_modifier_surface_resource_destroy),
        );
        (*rec).alpha_modifier = res;
    }
}

unsafe extern "C" fn alpha_modifier_surface_set_multiplier(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    factor: u32,
) {
    unsafe {
        let surf_rec = ffi::wl_resource_get_user_data(resource) as *mut AlphaModifierSurfaceRec;
        if surf_rec.is_null() || (*surf_rec).surface.is_null() {
            ffi::wl_resource_post_error(
                resource,
                ALPHA_MODIFIER_SURFACE_ERROR_NO_SURFACE,
                c"wp_alpha_modifier_surface_v1: wl_surface was destroyed".as_ptr(),
            );
            return;
        }
        (*(*surf_rec).surface).pending_alpha_multiplier = (factor as f64 / u32::MAX as f64) as f32;
    }
}

unsafe extern "C" fn alpha_modifier_surface_destroy(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
) {
    unsafe {
        ffi::wl_resource_destroy(resource);
    }
}

unsafe extern "C" fn alpha_modifier_surface_resource_destroy(resource: *mut ffi::wl_resource) {
    unsafe {
        let surf_rec = ffi::wl_resource_get_user_data(resource) as *mut AlphaModifierSurfaceRec;
        if surf_rec.is_null() {
            return;
        }
        if !(*surf_rec).surface.is_null() {
            let surface = (*surf_rec).surface;
            if (*surface).alpha_modifier == resource {
                (*surface).alpha_modifier = std::ptr::null_mut();
                (*surface).pending_alpha_multiplier = 1.0;
            }
        }
        drop(Box::from_raw(surf_rec));
    }
}

pub(crate) unsafe fn alpha_modifier_surface_destroyed(surface: *mut SurfaceRec) {
    unsafe {
        if surface.is_null() || (*surface).alpha_modifier.is_null() {
            return;
        }
        let surf_rec = ffi::wl_resource_get_user_data((*surface).alpha_modifier)
            as *mut AlphaModifierSurfaceRec;
        if !surf_rec.is_null() {
            (*surf_rec).surface = std::ptr::null_mut();
        }
        (*surface).alpha_modifier = std::ptr::null_mut();
    }
}
