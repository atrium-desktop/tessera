use super::*;

// ----- xdg-toplevel-icon-v1 -----------------------------------------------

const XDG_TOPLEVEL_ICON_MANAGER_ICON_SIZE: u32 = 0;
const XDG_TOPLEVEL_ICON_MANAGER_DONE: u32 = 1;

const XDG_TOPLEVEL_ICON_ERROR_INVALID_BUFFER: u32 = 1;
const XDG_TOPLEVEL_ICON_ERROR_IMMUTABLE: u32 = 2;

const PREFERRED_ICON_SIZES: &[i32] = &[16, 24, 32, 48, 64, 128];

struct XdgToplevelIconRec {
    name: Option<String>,
    buffers: Vec<XdgToplevelIconBuffer>,
    immutable: bool,
}

#[allow(dead_code)]
struct XdgToplevelIconBuffer {
    size: i32,
    scale: i32,
    bgra: Vec<u8>,
}

static XDG_TOPLEVEL_ICON_MANAGER_IMPL: ffi::xdg_toplevel_icon_manager_v1_interface_impl =
    ffi::xdg_toplevel_icon_manager_v1_interface_impl {
        destroy: crate::res_destroy,
        create_icon: xdg_toplevel_icon_manager_create_icon,
        set_icon: xdg_toplevel_icon_manager_set_icon,
    };

static XDG_TOPLEVEL_ICON_IMPL: ffi::xdg_toplevel_icon_v1_interface_impl =
    ffi::xdg_toplevel_icon_v1_interface_impl {
        destroy: xdg_toplevel_icon_destroy,
        set_name: xdg_toplevel_icon_set_name,
        add_buffer: xdg_toplevel_icon_add_buffer,
    };

pub(crate) unsafe extern "C" fn xdg_toplevel_icon_manager_bind(
    client: *mut ffi::wl_client,
    data: *mut c_void,
    version: u32,
    id: u32,
) {
    unsafe {
        let res = ffi::checked_resource_create(
            client,
            &ffi::xdg_toplevel_icon_manager_v1_interface,
            version as c_int,
            id,
        );
        if res.is_null() {
            return;
        }
        ffi::wl_resource_set_implementation(
            res,
            &XDG_TOPLEVEL_ICON_MANAGER_IMPL as *const _ as *const c_void,
            data,
            None,
        );
        for &size in PREFERRED_ICON_SIZES {
            ffi::wl_resource_post_event(res, XDG_TOPLEVEL_ICON_MANAGER_ICON_SIZE, size);
        }
        ffi::wl_resource_post_event(res, XDG_TOPLEVEL_ICON_MANAGER_DONE);
    }
}

unsafe extern "C" fn xdg_toplevel_icon_manager_create_icon(
    client: *mut ffi::wl_client,
    mgr: *mut ffi::wl_resource,
    id: u32,
) {
    unsafe {
        let ver = ffi::wl_resource_get_version(mgr);
        let res =
            ffi::checked_resource_create(client, &ffi::xdg_toplevel_icon_v1_interface, ver, id);
        if res.is_null() {
            return;
        }
        let rec = Box::into_raw(Box::new(XdgToplevelIconRec {
            name: None,
            buffers: Vec::new(),
            immutable: false,
        }));
        ffi::wl_resource_set_implementation(
            res,
            &XDG_TOPLEVEL_ICON_IMPL as *const _ as *const c_void,
            rec as *mut c_void,
            Some(xdg_toplevel_icon_resource_destroy),
        );
    }
}

unsafe extern "C" fn xdg_toplevel_icon_manager_set_icon(
    _client: *mut ffi::wl_client,
    _mgr: *mut ffi::wl_resource,
    toplevel: *mut ffi::wl_resource,
    icon: *mut ffi::wl_resource,
) {
    unsafe {
        let surface = ffi::wl_resource_get_user_data(toplevel) as *mut SurfaceRec;
        if surface.is_null() {
            return;
        }
        if icon.is_null() {
            (*surface).window.icon_name = None;
            return;
        }
        let icon_rec = ffi::wl_resource_get_user_data(icon) as *mut XdgToplevelIconRec;
        if icon_rec.is_null() {
            return;
        }
        (*icon_rec).immutable = true;
        (*surface).window.icon_name = (*icon_rec).name.clone();
    }
}

unsafe extern "C" fn xdg_toplevel_icon_set_name(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    icon_name: *const std::os::raw::c_char,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut XdgToplevelIconRec;
        if rec.is_null() {
            return;
        }
        if (*rec).immutable {
            ffi::wl_resource_post_error(
                resource,
                XDG_TOPLEVEL_ICON_ERROR_IMMUTABLE,
                c"xdg_toplevel_icon_v1: icon is immutable after set_icon".as_ptr(),
            );
            return;
        }
        let name = if icon_name.is_null() {
            String::new()
        } else {
            std::ffi::CStr::from_ptr(icon_name)
                .to_string_lossy()
                .into_owned()
        };
        (*rec).name = if name.is_empty() { None } else { Some(name) };
    }
}

unsafe extern "C" fn xdg_toplevel_icon_add_buffer(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    buffer: *mut ffi::wl_resource,
    scale: i32,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut XdgToplevelIconRec;
        if rec.is_null() {
            return;
        }
        if (*rec).immutable {
            ffi::wl_resource_post_error(
                resource,
                XDG_TOPLEVEL_ICON_ERROR_IMMUTABLE,
                c"xdg_toplevel_icon_v1: icon is immutable after set_icon".as_ptr(),
            );
            return;
        }
        if buffer.is_null() || scale <= 0 {
            ffi::wl_resource_post_error(
                resource,
                XDG_TOPLEVEL_ICON_ERROR_INVALID_BUFFER,
                c"xdg_toplevel_icon_v1: invalid icon buffer or scale".as_ptr(),
            );
            return;
        }
        let shm = ffi::wl_shm_buffer_get(buffer);
        if shm.is_null() {
            ffi::wl_resource_post_error(
                resource,
                XDG_TOPLEVEL_ICON_ERROR_INVALID_BUFFER,
                c"xdg_toplevel_icon_v1: buffer must be a wl_shm buffer".as_ptr(),
            );
            return;
        }
        let w = ffi::wl_shm_buffer_get_width(shm);
        let h = ffi::wl_shm_buffer_get_height(shm);
        let stride = ffi::wl_shm_buffer_get_stride(shm);
        let src = ffi::wl_shm_buffer_get_data(shm) as *const u8;
        if w <= 0 || w != h || stride < w * 4 || src.is_null() {
            ffi::wl_resource_post_error(
                resource,
                XDG_TOPLEVEL_ICON_ERROR_INVALID_BUFFER,
                c"xdg_toplevel_icon_v1: icon buffer must be square and non-empty".as_ptr(),
            );
            return;
        }
        ffi::wl_shm_buffer_begin_access(shm);
        let mut bgra = Vec::with_capacity((w as usize) * (h as usize) * 4);
        let row_bytes = (w as usize) * 4;
        for row in 0..(h as usize) {
            let row_ptr = src.add(row * (stride as usize));
            bgra.extend_from_slice(std::slice::from_raw_parts(row_ptr, row_bytes));
        }
        ffi::wl_shm_buffer_end_access(shm);
        ffi::wl_resource_post_event(buffer, ffi::WL_BUFFER_RELEASE);
        (*rec).buffers.push(XdgToplevelIconBuffer {
            size: w,
            scale,
            bgra,
        });
    }
}

unsafe extern "C" fn xdg_toplevel_icon_destroy(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
) {
    unsafe {
        ffi::wl_resource_destroy(resource);
    }
}

unsafe extern "C" fn xdg_toplevel_icon_resource_destroy(resource: *mut ffi::wl_resource) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut XdgToplevelIconRec;
        if !rec.is_null() {
            drop(Box::from_raw(rec));
        }
    }
}
