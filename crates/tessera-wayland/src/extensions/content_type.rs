use super::*;

// ----- wp_content_type_v1 ------------------------------------------------
//
// A per-surface hint describing what the client displays. The value is
// double-buffered: `set_content_type` and `destroy` write the pending value,
// and `wl_surface.commit` applies it. When the surface is destroyed first the
// object becomes inert (its record forgets the surface) until the client
// destroys it.

struct ContentTypeRec {
    surface: *mut SurfaceRec,
}

static CONTENT_TYPE_MANAGER_IMPL: ffi::wp_content_type_manager_v1_interface_impl =
    ffi::wp_content_type_manager_v1_interface_impl {
        destroy: crate::res_destroy,
        get_surface_content_type: content_type_manager_get,
    };

static CONTENT_TYPE_IMPL: ffi::wp_content_type_v1_interface_impl =
    ffi::wp_content_type_v1_interface_impl {
        destroy: content_type_destroy,
        set_content_type: content_type_set,
    };

pub(crate) unsafe extern "C" fn content_type_bind(
    client: *mut ffi::wl_client,
    data: *mut c_void,
    version: u32,
    id: u32,
) {
    unsafe {
        let res = ffi::checked_resource_create(
            client,
            &ffi::wp_content_type_manager_v1_interface,
            version as c_int,
            id,
        );
        if res.is_null() {
            return;
        }
        ffi::wl_resource_set_implementation(
            res,
            &CONTENT_TYPE_MANAGER_IMPL as *const _ as *const c_void,
            data,
            None,
        );
    }
}

unsafe extern "C" fn content_type_manager_get(
    client: *mut ffi::wl_client,
    manager: *mut ffi::wl_resource,
    id: u32,
    surface: *mut ffi::wl_resource,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(surface) as *mut SurfaceRec;
        if rec.is_null() {
            return;
        }
        if !(*rec).content_type_object.is_null() {
            ffi::wl_resource_post_error(
                manager,
                ffi::WP_CONTENT_TYPE_MANAGER_V1_ERROR_ALREADY_CONSTRUCTED,
                c"wl_surface already has a content type object".as_ptr(),
            );
            return;
        }
        let version = ffi::wl_resource_get_version(manager);
        let res =
            ffi::checked_resource_create(client, &ffi::wp_content_type_v1_interface, version, id);
        if res.is_null() {
            return;
        }
        let record = Box::into_raw(Box::new(ContentTypeRec { surface: rec }));
        ffi::wl_resource_set_implementation(
            res,
            &CONTENT_TYPE_IMPL as *const _ as *const c_void,
            record as *mut c_void,
            Some(content_type_resource_destroy),
        );
        (*rec).content_type_object = res;
    }
}

unsafe extern "C" fn content_type_set(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    value: u32,
) {
    unsafe {
        // The protocol defines no error for an out-of-range enum; like other
        // compositors, treat it as a malformed request rather than guessing.
        let Some(content_type) = tessera_primitives::ContentType::from_protocol(value) else {
            ffi::wl_resource_post_error(
                resource,
                ffi::WL_DISPLAY_ERROR_INVALID_METHOD,
                c"wp_content_type_v1.set_content_type: unknown content type".as_ptr(),
            );
            return;
        };
        let record = ffi::wl_resource_get_user_data(resource) as *mut ContentTypeRec;
        if record.is_null() || (*record).surface.is_null() {
            // Inert: the surface is gone.
            return;
        }
        (*(*record).surface).pending_content_type = content_type;
    }
}

unsafe extern "C" fn content_type_destroy(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
) {
    unsafe {
        let record = ffi::wl_resource_get_user_data(resource) as *mut ContentTypeRec;
        if !record.is_null() && !(*record).surface.is_null() {
            // "Equivalent to setting the content type to none, including
            // double buffering semantics."
            (*(*record).surface).pending_content_type = tessera_primitives::ContentType::None;
        }
        ffi::wl_resource_destroy(resource);
    }
}

unsafe extern "C" fn content_type_resource_destroy(resource: *mut ffi::wl_resource) {
    unsafe {
        let record = ffi::wl_resource_get_user_data(resource) as *mut ContentTypeRec;
        if record.is_null() {
            return;
        }
        let surface = (*record).surface;
        if !surface.is_null() && (*surface).content_type_object == resource {
            (*surface).content_type_object = std::ptr::null_mut();
        }
        drop(Box::from_raw(record));
    }
}

/// The surface is being destroyed: make its content type object inert.
pub(crate) unsafe fn content_type_surface_destroyed(surface: *mut SurfaceRec) {
    unsafe {
        if surface.is_null() || (*surface).content_type_object.is_null() {
            return;
        }
        let record =
            ffi::wl_resource_get_user_data((*surface).content_type_object) as *mut ContentTypeRec;
        if !record.is_null() {
            (*record).surface = std::ptr::null_mut();
        }
        (*surface).content_type_object = std::ptr::null_mut();
    }
}
