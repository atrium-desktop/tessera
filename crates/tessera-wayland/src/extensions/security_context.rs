use super::*;
use crate::libc_close;

// ----- security-context-v1 ------------------------------------------------

const SECURITY_CONTEXT_MANAGER_ERROR_INVALID_LISTEN_FD: u32 = 1;
const SECURITY_CONTEXT_MANAGER_ERROR_NESTED: u32 = 2;

const SECURITY_CONTEXT_ERROR_ALREADY_USED: u32 = 1;
const SECURITY_CONTEXT_ERROR_ALREADY_SET: u32 = 2;
const SECURITY_CONTEXT_ERROR_INVALID_METADATA: u32 = 3;

const SOL_SOCKET: c_int = 1;
const SO_ACCEPTCONN: c_int = 30;
const SOCK_NONBLOCK: c_int = 0x800;
const SOCK_CLOEXEC: c_int = 0x80000;
const WL_EVENT_READABLE: u32 = 0x01;
const WL_EVENT_HANGUP: u32 = 0x04;

unsafe extern "C" {
    fn getsockopt(
        sockfd: c_int,
        level: c_int,
        optname: c_int,
        optval: *mut c_void,
        optlen: *mut u32,
    ) -> c_int;
    fn accept4(sockfd: c_int, addr: *mut c_void, addrlen: *mut u32, flags: c_int) -> c_int;
    fn wl_display_get_event_loop(display: *mut ffi::wl_display) -> *mut ffi::wl_event_loop;
    fn wl_event_loop_add_fd(
        loop_: *mut ffi::wl_event_loop,
        fd: c_int,
        mask: u32,
        func: unsafe extern "C" fn(c_int, u32, *mut c_void) -> c_int,
        data: *mut c_void,
    ) -> *mut c_void;
    fn wl_event_source_remove(source: *mut c_void) -> c_int;
    fn wl_client_create(display: *mut ffi::wl_display, fd: c_int) -> *mut ffi::wl_client;
}

/// Verified sandbox metadata attached to a client connected through a
/// `wp_security_context_v1` listener.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SecurityContextMetadata {
    pub sandbox_engine: Option<String>,
    pub app_id: Option<String>,
    pub instance_id: Option<String>,
}

struct SecurityContextRec {
    state: *mut State,
    listen_fd: c_int,
    close_fd: c_int,
    metadata: SecurityContextMetadata,
    committed: bool,
}

struct SecurityContextListener {
    state: *mut State,
    listen_fd: c_int,
    close_fd: c_int,
    listen_source: *mut c_void,
    close_source: *mut c_void,
    metadata: SecurityContextMetadata,
}

static SECURITY_CONTEXT_MANAGER_IMPL: ffi::wp_security_context_manager_v1_interface_impl =
    ffi::wp_security_context_manager_v1_interface_impl {
        destroy: crate::res_destroy,
        create_listener: security_context_create_listener,
    };

static SECURITY_CONTEXT_IMPL: ffi::wp_security_context_v1_interface_impl =
    ffi::wp_security_context_v1_interface_impl {
        destroy: security_context_destroy,
        set_sandbox_engine: security_context_set_sandbox_engine,
        set_app_id: security_context_set_app_id,
        set_instance_id: security_context_set_instance_id,
        commit: security_context_commit,
    };

pub(crate) unsafe extern "C" fn security_context_manager_bind(
    client: *mut ffi::wl_client,
    data: *mut c_void,
    version: u32,
    id: u32,
) {
    unsafe {
        let res = ffi::checked_resource_create(
            client,
            &ffi::wp_security_context_manager_v1_interface,
            version as c_int,
            id,
        );
        if res.is_null() {
            return;
        }
        ffi::wl_resource_set_implementation(
            res,
            &SECURITY_CONTEXT_MANAGER_IMPL as *const _ as *const c_void,
            data,
            None,
        );
    }
}

unsafe fn is_listening_socket(fd: c_int) -> bool {
    if fd < 0 {
        return false;
    }
    let mut acceptconn: c_int = 0;
    let mut len: u32 = std::mem::size_of::<c_int>() as u32;
    let rc = unsafe {
        getsockopt(
            fd,
            SOL_SOCKET,
            SO_ACCEPTCONN,
            &mut acceptconn as *mut c_int as *mut c_void,
            &mut len,
        )
    };
    rc == 0 && acceptconn != 0
}

unsafe extern "C" fn security_context_create_listener(
    client: *mut ffi::wl_client,
    mgr: *mut ffi::wl_resource,
    id: u32,
    listen_fd: c_int,
    close_fd: c_int,
) {
    unsafe {
        let state = ffi::wl_resource_get_user_data(mgr) as *mut State;
        if state.is_null() {
            if listen_fd >= 0 {
                libc_close(listen_fd);
            }
            if close_fd >= 0 {
                libc_close(close_fd);
            }
            return;
        }
        // Nested security contexts are forbidden by the specification.
        let client_id = (*state).ensure_client(client);
        if (*state).security_contexts.contains_key(&client_id) {
            if listen_fd >= 0 {
                libc_close(listen_fd);
            }
            if close_fd >= 0 {
                libc_close(close_fd);
            }
            ffi::wl_resource_post_error(
                mgr,
                SECURITY_CONTEXT_MANAGER_ERROR_NESTED,
                c"wp_security_context_manager_v1: nested security contexts are forbidden".as_ptr(),
            );
            return;
        }
        if !is_listening_socket(listen_fd) || close_fd < 0 {
            if listen_fd >= 0 {
                libc_close(listen_fd);
            }
            if close_fd >= 0 {
                libc_close(close_fd);
            }
            ffi::wl_resource_post_error(
                mgr,
                SECURITY_CONTEXT_MANAGER_ERROR_INVALID_LISTEN_FD,
                c"wp_security_context_manager_v1: listen_fd is not a listening socket".as_ptr(),
            );
            return;
        }
        let ver = ffi::wl_resource_get_version(mgr);
        let res =
            ffi::checked_resource_create(client, &ffi::wp_security_context_v1_interface, ver, id);
        if res.is_null() {
            libc_close(listen_fd);
            libc_close(close_fd);
            return;
        }
        let rec = Box::into_raw(Box::new(SecurityContextRec {
            state,
            listen_fd,
            close_fd,
            metadata: SecurityContextMetadata::default(),
            committed: false,
        }));
        ffi::wl_resource_set_implementation(
            res,
            &SECURITY_CONTEXT_IMPL as *const _ as *const c_void,
            rec as *mut c_void,
            Some(security_context_resource_destroy),
        );
    }
}

unsafe fn set_metadata_field(
    resource: *mut ffi::wl_resource,
    raw: *const std::os::raw::c_char,
    slot: impl FnOnce(&mut SecurityContextMetadata) -> &mut Option<String>,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut SecurityContextRec;
        if rec.is_null() {
            return;
        }
        if (*rec).committed {
            ffi::wl_resource_post_error(
                resource,
                SECURITY_CONTEXT_ERROR_ALREADY_USED,
                c"wp_security_context_v1: already committed".as_ptr(),
            );
            return;
        }
        let target = slot(&mut (*rec).metadata);
        if target.is_some() {
            ffi::wl_resource_post_error(
                resource,
                SECURITY_CONTEXT_ERROR_ALREADY_SET,
                c"wp_security_context_v1: metadata field already set".as_ptr(),
            );
            return;
        }
        if raw.is_null() {
            ffi::wl_resource_post_error(
                resource,
                SECURITY_CONTEXT_ERROR_INVALID_METADATA,
                c"wp_security_context_v1: null metadata string".as_ptr(),
            );
            return;
        }
        let Ok(value) = std::ffi::CStr::from_ptr(raw).to_str() else {
            ffi::wl_resource_post_error(
                resource,
                SECURITY_CONTEXT_ERROR_INVALID_METADATA,
                c"wp_security_context_v1: invalid UTF-8 metadata".as_ptr(),
            );
            return;
        };
        if value.is_empty() {
            ffi::wl_resource_post_error(
                resource,
                SECURITY_CONTEXT_ERROR_INVALID_METADATA,
                c"wp_security_context_v1: empty metadata string".as_ptr(),
            );
            return;
        }
        *target = Some(value.to_owned());
    }
}

unsafe extern "C" fn security_context_set_sandbox_engine(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    name: *const std::os::raw::c_char,
) {
    unsafe { set_metadata_field(resource, name, |m| &mut m.sandbox_engine) };
}

unsafe extern "C" fn security_context_set_app_id(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    app_id: *const std::os::raw::c_char,
) {
    unsafe { set_metadata_field(resource, app_id, |m| &mut m.app_id) };
}

unsafe extern "C" fn security_context_set_instance_id(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
    instance_id: *const std::os::raw::c_char,
) {
    unsafe { set_metadata_field(resource, instance_id, |m| &mut m.instance_id) };
}

unsafe extern "C" fn security_context_commit(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut SecurityContextRec;
        if rec.is_null() || (*rec).state.is_null() {
            return;
        }
        if (*rec).committed {
            ffi::wl_resource_post_error(
                resource,
                SECURITY_CONTEXT_ERROR_ALREADY_USED,
                c"wp_security_context_v1: already committed".as_ptr(),
            );
            return;
        }
        (*rec).committed = true;
        let listen_fd = std::mem::replace(&mut (*rec).listen_fd, -1);
        let close_fd = std::mem::replace(&mut (*rec).close_fd, -1);
        let metadata = (*rec).metadata.clone();
        let state = (*rec).state;
        let event_loop = wl_display_get_event_loop((*state).display);
        if event_loop.is_null() {
            if listen_fd >= 0 {
                libc_close(listen_fd);
            }
            if close_fd >= 0 {
                libc_close(close_fd);
            }
            return;
        }
        let listener = Box::into_raw(Box::new(SecurityContextListener {
            state,
            listen_fd,
            close_fd,
            listen_source: std::ptr::null_mut(),
            close_source: std::ptr::null_mut(),
            metadata,
        }));
        (*listener).listen_source = wl_event_loop_add_fd(
            event_loop,
            listen_fd,
            WL_EVENT_READABLE,
            security_context_accept_cb,
            listener as *mut c_void,
        );
        (*listener).close_source = wl_event_loop_add_fd(
            event_loop,
            close_fd,
            WL_EVENT_HANGUP,
            security_context_close_cb,
            listener as *mut c_void,
        );
        (*state).security_context_listeners.push(listener as usize);
    }
}

unsafe extern "C" fn security_context_accept_cb(fd: c_int, _mask: u32, data: *mut c_void) -> c_int {
    unsafe {
        let listener = data as *mut SecurityContextListener;
        if listener.is_null() || (*listener).state.is_null() {
            return 0;
        }
        let client_fd = accept4(
            fd,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            SOCK_NONBLOCK | SOCK_CLOEXEC,
        );
        if client_fd < 0 {
            return 0;
        }
        let state = (*listener).state;
        let client = wl_client_create((*state).display, client_fd);
        if client.is_null() {
            libc_close(client_fd);
            return 0;
        }
        let client_id = (*state).ensure_client(client);
        (*state)
            .security_contexts
            .insert(client_id, (*listener).metadata.clone());
        0
    }
}

unsafe extern "C" fn security_context_close_cb(_fd: c_int, _mask: u32, data: *mut c_void) -> c_int {
    unsafe {
        let listener = data as *mut SecurityContextListener;
        if !listener.is_null() {
            if !(*listener).state.is_null() {
                (*(*listener).state)
                    .security_context_listeners
                    .retain(|&addr| addr != listener as usize);
            }
            destroy_security_context_listener(listener);
        }
        0
    }
}

unsafe fn destroy_security_context_listener(listener: *mut SecurityContextListener) {
    unsafe {
        if listener.is_null() {
            return;
        }
        if !(*listener).listen_source.is_null() {
            wl_event_source_remove((*listener).listen_source);
            (*listener).listen_source = std::ptr::null_mut();
        }
        if !(*listener).close_source.is_null() {
            wl_event_source_remove((*listener).close_source);
            (*listener).close_source = std::ptr::null_mut();
        }
        if (*listener).listen_fd >= 0 {
            libc_close((*listener).listen_fd);
            (*listener).listen_fd = -1;
        }
        if (*listener).close_fd >= 0 {
            libc_close((*listener).close_fd);
            (*listener).close_fd = -1;
        }
        drop(Box::from_raw(listener));
    }
}

pub(crate) unsafe fn teardown_security_context_listeners(state: &mut State) {
    unsafe {
        for addr in state.security_context_listeners.drain(..) {
            destroy_security_context_listener(addr as *mut SecurityContextListener);
        }
    }
}

unsafe extern "C" fn security_context_destroy(
    _client: *mut ffi::wl_client,
    resource: *mut ffi::wl_resource,
) {
    unsafe {
        ffi::wl_resource_destroy(resource);
    }
}

unsafe extern "C" fn security_context_resource_destroy(resource: *mut ffi::wl_resource) {
    unsafe {
        let rec = ffi::wl_resource_get_user_data(resource) as *mut SecurityContextRec;
        if rec.is_null() {
            return;
        }
        if (*rec).listen_fd >= 0 {
            libc_close((*rec).listen_fd);
        }
        if (*rec).close_fd >= 0 {
            libc_close((*rec).close_fd);
        }
        drop(Box::from_raw(rec));
    }
}
