use super::*;

// ----- xdg-dialog-v1 ------------------------------------------------------

const XDG_WM_DIALOG_ERROR_ALREADY_USED: u32 = 0;

struct XdgDialogRec {
    surface: *mut SurfaceRec,
}

static XDG_WM_DIALOG_IMPL: ffi::xdg_wm_dialog_v1_interface_impl =
    ffi::xdg_wm_dialog_v1_interface_impl {
        destroy: crate::res_destroy,
        get_xdg_dialog: xdg_wm_dialog_get,
    };

static XDG_DIALOG_IMPL: ffi::xdg_dialog_v1_interface_impl = ffi::xdg_dialog_v1_interface_impl {
    destroy: xdg_dialog_destroy,
    set_modal: xdg_dialog_set_modal,
    unset_modal: xdg_dialog_unset_modal,
};

pub(crate) unsafe extern "C" fn xdg_wm_dialog_bind(
    client: *mut ffi::wl_client,
    data: *mut c_void,
    version: u32,
    id: u32,
) {
    unsafe {
        let res = ffi::checked_resource_create(
            client,
            &ffi::xdg_wm_dialog_v1_interface,
            version as c_int,
            id,
        );
        if res.is_null() {
            return;
        }
        ffi::wl_resource_set_implementation(
            res,
            &XDG_WM_DIALOG_IMPL as *const _ as *const c_void,
            data,
            None,
        );
    }
}

unsafe extern "C" fn xdg_wm_dialog_get(
    client: *mut ffi::wl_client,
    mgr: *mut ffi::wl_resource,
    id: u32,
    toplevel: *mut ffi::wl_resource,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(toplevel) as *mut SurfaceRec;
        if rec.is_null() {
            return;
        }
        if !(*rec).xdg_dialog_res.is_null() {
            ffi::wl_resource_post_error(
                mgr,
                XDG_WM_DIALOG_ERROR_ALREADY_USED,
                c"xdg_toplevel already has an xdg_dialog_v1 object".as_ptr(),
            );
            return;
        }
        let ver = ffi::wl_resource_get_version(mgr);
        let res = ffi::checked_resource_create(client, &ffi::xdg_dialog_v1_interface, ver, id);
        if res.is_null() {
            return;
        }
        let dialog_rec = Box::into_raw(Box::new(XdgDialogRec { surface: rec }));
        ffi::wl_resource_set_implementation(
            res,
            &XDG_DIALOG_IMPL as *const _ as *const c_void,
            dialog_rec as *mut c_void,
            Some(xdg_dialog_resource_destroy),
        );
        (*rec).xdg_dialog_res = res;
    }
}

unsafe extern "C" fn xdg_dialog_set_modal(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
) {
    unsafe {
        let dialog_rec = ffi::wl_resource_get_user_data(resource) as *mut XdgDialogRec;
        if !dialog_rec.is_null() && !(*dialog_rec).surface.is_null() {
            (*(*dialog_rec).surface).window.modal = true;
        }
    }
}

unsafe extern "C" fn xdg_dialog_unset_modal(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
) {
    unsafe {
        let dialog_rec = ffi::wl_resource_get_user_data(resource) as *mut XdgDialogRec;
        if !dialog_rec.is_null() && !(*dialog_rec).surface.is_null() {
            (*(*dialog_rec).surface).window.modal = false;
        }
    }
}

unsafe extern "C" fn xdg_dialog_destroy(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
) {
    unsafe {
        ffi::wl_resource_destroy(resource);
    }
}

unsafe extern "C" fn xdg_dialog_resource_destroy(resource: *mut ffi::wl_resource) {
    unsafe {
        let dialog_rec = ffi::wl_resource_get_user_data(resource) as *mut XdgDialogRec;
        if dialog_rec.is_null() {
            return;
        }
        if !(*dialog_rec).surface.is_null() {
            let surface = (*dialog_rec).surface;
            if (*surface).xdg_dialog_res == resource {
                (*surface).xdg_dialog_res = std::ptr::null_mut();
                (*surface).window.modal = false;
            }
        }
        drop(Box::from_raw(dialog_rec));
    }
}

pub(crate) unsafe fn xdg_dialog_surface_destroyed(surface: *mut SurfaceRec) {
    unsafe {
        if surface.is_null() || (*surface).xdg_dialog_res.is_null() {
            return;
        }
        let dialog_rec =
            ffi::wl_resource_get_user_data((*surface).xdg_dialog_res) as *mut XdgDialogRec;
        if !dialog_rec.is_null() {
            (*dialog_rec).surface = std::ptr::null_mut();
        }
        (*surface).xdg_dialog_res = std::ptr::null_mut();
        (*surface).window.modal = false;
    }
}
