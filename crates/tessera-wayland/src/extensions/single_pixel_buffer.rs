use super::*;

// ----- single-pixel-buffer-v1 ---------------------------------------------

/// A zero-memory 1x1 premultiplied RGBA32 buffer created by
/// `wp_single_pixel_buffer_manager_v1.create_u32_rgba_buffer`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SinglePixelBuffer {
    pub(crate) r: u32,
    pub(crate) g: u32,
    pub(crate) b: u32,
    pub(crate) a: u32,
}

impl SinglePixelBuffer {
    /// Convert the 32-bit premultiplied RGBA channels into tightly packed
    /// 8-bit BGRA pixels (the server's canonical SHM snapshot layout) and an
    /// opacity flag.
    pub(crate) fn to_bgra8(self) -> ([u8; 4], bool) {
        let b = (self.b >> 24) as u8;
        let g = (self.g >> 24) as u8;
        let r = (self.r >> 24) as u8;
        let a = (self.a >> 24) as u8;
        ([b, g, r, a], self.a == u32::MAX)
    }
}

static SINGLE_PIXEL_MANAGER_IMPL: ffi::wp_single_pixel_buffer_manager_v1_interface_impl =
    ffi::wp_single_pixel_buffer_manager_v1_interface_impl {
        destroy: crate::res_destroy,
        create_u32_rgba_buffer: single_pixel_create_u32_rgba_buffer,
    };

static SINGLE_PIXEL_BUFFER_IMPL: ffi::wl_buffer_interface_impl = ffi::wl_buffer_interface_impl {
    destroy: crate::res_destroy,
};

pub(crate) unsafe extern "C" fn single_pixel_buffer_bind(
    client: *mut ffi::wl_client,
    data: *mut c_void,
    version: u32,
    id: u32,
) {
    unsafe {
        let res = ffi::checked_bound_resource_create(
            client,
            &ffi::wp_single_pixel_buffer_manager_v1_interface,
            version,
            id,
        );
        if res.is_null() {
            return;
        }
        ffi::wl_resource_set_implementation(
            res,
            &SINGLE_PIXEL_MANAGER_IMPL as *const _ as *const c_void,
            data,
            None,
        );
    }
}

unsafe extern "C" fn single_pixel_create_u32_rgba_buffer(
    client: *mut ffi::wl_client,
    _mgr: *mut ffi::wl_resource,
    id: u32,
    r: u32,
    g: u32,
    b: u32,
    a: u32,
) {
    unsafe {
        let buf = ffi::checked_fixed_v1_resource_create(client, &ffi::wl_buffer_interface, id);
        if buf.is_null() {
            return;
        }
        let rec = Box::into_raw(Box::new(SinglePixelBuffer { r, g, b, a }));
        ffi::wl_resource_set_implementation(
            buf,
            &SINGLE_PIXEL_BUFFER_IMPL as *const _ as *const c_void,
            rec as *mut c_void,
            Some(single_pixel_buffer_destroy),
        );
    }
}

unsafe extern "C" fn single_pixel_buffer_destroy(resource: *mut ffi::wl_resource) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut SinglePixelBuffer;
        if !rec.is_null() {
            drop(Box::from_raw(rec));
        }
    }
}

/// If `buffer` is a `wp_single_pixel_buffer_v1`-created `wl_buffer`, return
/// its RGBA32 payload.
pub(crate) unsafe fn single_pixel_buffer_get(
    buffer: *mut ffi::wl_resource,
) -> Option<SinglePixelBuffer> {
    unsafe {
        if buffer.is_null() {
            return None;
        }
        if ffi::wl_resource_instance_of(
            buffer,
            &ffi::wl_buffer_interface,
            &SINGLE_PIXEL_BUFFER_IMPL as *const _ as *const c_void,
        ) == 0
        {
            return None;
        }
        let rec = ffi::wl_resource_get_user_data(buffer) as *const SinglePixelBuffer;
        if rec.is_null() { None } else { Some(*rec) }
    }
}
