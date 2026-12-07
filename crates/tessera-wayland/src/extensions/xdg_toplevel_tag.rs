use super::*;

// ----- xdg-toplevel-tag-v1 ------------------------------------------------

static XDG_TOPLEVEL_TAG_MANAGER_IMPL: ffi::xdg_toplevel_tag_manager_v1_interface_impl =
    ffi::xdg_toplevel_tag_manager_v1_interface_impl {
        destroy: crate::res_destroy,
        set_toplevel_tag: xdg_toplevel_tag_set_tag,
        set_toplevel_description: xdg_toplevel_tag_set_description,
    };

pub(crate) unsafe extern "C" fn xdg_toplevel_tag_bind(
    client: *mut ffi::wl_client,
    data: *mut c_void,
    version: u32,
    id: u32,
) {
    unsafe {
        let res = ffi::checked_resource_create(
            client,
            &ffi::xdg_toplevel_tag_manager_v1_interface,
            version as c_int,
            id,
        );
        if res.is_null() {
            return;
        }
        ffi::wl_resource_set_implementation(
            res,
            &XDG_TOPLEVEL_TAG_MANAGER_IMPL as *const _ as *const c_void,
            data,
            None,
        );
    }
}

unsafe extern "C" fn xdg_toplevel_tag_set_tag(
    _client: *mut ffi::wl_client,
    _mgr: *mut ffi::wl_resource,
    toplevel: *mut ffi::wl_resource,
    tag: *const std::os::raw::c_char,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(toplevel) as *mut SurfaceRec;
        if rec.is_null() {
            return;
        }
        let value = if tag.is_null() {
            String::new()
        } else {
            std::ffi::CStr::from_ptr(tag).to_string_lossy().into_owned()
        };
        (*rec).window.tag = if value.is_empty() { None } else { Some(value) };
    }
}

unsafe extern "C" fn xdg_toplevel_tag_set_description(
    _client: *mut ffi::wl_client,
    _mgr: *mut ffi::wl_resource,
    toplevel: *mut ffi::wl_resource,
    description: *const std::os::raw::c_char,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(toplevel) as *mut SurfaceRec;
        if rec.is_null() {
            return;
        }
        let value = if description.is_null() {
            String::new()
        } else {
            std::ffi::CStr::from_ptr(description)
                .to_string_lossy()
                .into_owned()
        };
        (*rec).window.description = if value.is_empty() { None } else { Some(value) };
    }
}
