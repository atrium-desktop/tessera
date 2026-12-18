use crate::*;

pub(crate) enum SocketSpec {
    None,
    Auto,
    #[cfg(test)]
    Named(String),
}

impl Server {
    /// Create the display, bind an auto-named socket, and advertise the core
    /// globals.
    pub fn new() -> Result<Server, ServerError> {
        Self::new_with_render_caps(true, true, Vec::new())
    }

    /// Create a server whose advertised buffer protocols match the actual
    /// Vulkan device. Clients must never discover dma-buf or explicit-sync
    /// globals that the renderer cannot honor.
    pub fn new_with_render_caps(
        dmabuf_supported: bool,
        explicit_sync_supported: bool,
        dmabuf_formats: Vec<tessera_primitives::dmabuf::DmabufFormat>,
    ) -> Result<Server, ServerError> {
        Self::new_with_render_caps_and_device(
            dmabuf_supported,
            explicit_sync_supported,
            dmabuf_formats,
            None,
        )
    }

    /// Create a server with renderer capabilities plus the renderer's Linux
    /// DRM device identity. A discoverable device enables linux-dmabuf v4
    /// feedback, which GPU clients use to select the same render device.
    pub fn new_with_render_caps_and_device(
        dmabuf_supported: bool,
        explicit_sync_supported: bool,
        dmabuf_formats: Vec<tessera_primitives::dmabuf::DmabufFormat>,
        dmabuf_main_device: Option<u64>,
    ) -> Result<Server, ServerError> {
        Self::new_with_dmabuf_feedback(
            dmabuf_supported,
            explicit_sync_supported,
            dmabuf_formats,
            dmabuf_main_device,
            Vec::new(),
            None,
        )
    }

    /// Create a server with separate renderer and KMS scanout capabilities.
    /// The scanout set is advertised as a preferred linux-dmabuf v4 tranche;
    /// the renderer set remains the mandatory fallback tranche.
    pub fn new_with_dmabuf_feedback(
        dmabuf_supported: bool,
        explicit_sync_supported: bool,
        dmabuf_formats: Vec<tessera_primitives::dmabuf::DmabufFormat>,
        dmabuf_main_device: Option<u64>,
        dmabuf_scanout_formats: Vec<tessera_primitives::dmabuf::DmabufFormat>,
        dmabuf_scanout_device: Option<u64>,
    ) -> Result<Server, ServerError> {
        Self::create_display(
            SocketSpec::Auto,
            dmabuf_supported,
            explicit_sync_supported,
            dmabuf_formats,
            dmabuf_main_device,
            dmabuf_scanout_formats,
            dmabuf_scanout_device,
        )
    }

    /// Create a display bound to an explicit socket path or name. Tests use
    /// this with a private temporary directory so parallel test processes
    /// never collide on `wayland-N` names in a shared `XDG_RUNTIME_DIR`.
    #[cfg(test)]
    pub(crate) fn new_with_socket(socket_name: &str) -> Result<Self, ServerError> {
        Self::create_display(
            SocketSpec::Named(socket_name.to_owned()),
            true,
            true,
            Vec::new(),
            None,
            Vec::new(),
            None,
        )
    }

    /// Create a display without publishing a listening socket. Embedders and
    /// tests connect peers explicitly through [`Self::connect_client`].
    pub fn new_without_listener() -> Result<Self, ServerError> {
        Self::create_display(
            SocketSpec::None,
            false,
            false,
            Vec::new(),
            None,
            Vec::new(),
            None,
        )
    }

    /// Create a listener-free display with explicit renderer and scanout
    /// dmabuf capabilities so unit tests never touch `XDG_RUNTIME_DIR`.
    #[cfg(test)]
    pub(crate) fn new_without_listener_with_dmabuf_feedback(
        dmabuf_supported: bool,
        explicit_sync_supported: bool,
        dmabuf_formats: Vec<tessera_primitives::dmabuf::DmabufFormat>,
        dmabuf_main_device: Option<u64>,
        dmabuf_scanout_formats: Vec<tessera_primitives::dmabuf::DmabufFormat>,
        dmabuf_scanout_device: Option<u64>,
    ) -> Result<Self, ServerError> {
        Self::create_display(
            SocketSpec::None,
            dmabuf_supported,
            explicit_sync_supported,
            dmabuf_formats,
            dmabuf_main_device,
            dmabuf_scanout_formats,
            dmabuf_scanout_device,
        )
    }

    pub(crate) fn create_display(
        socket_spec: SocketSpec,
        dmabuf_supported: bool,
        explicit_sync_supported: bool,
        dmabuf_formats: Vec<tessera_primitives::dmabuf::DmabufFormat>,
        dmabuf_main_device: Option<u64>,
        dmabuf_scanout_formats: Vec<tessera_primitives::dmabuf::DmabufFormat>,
        dmabuf_scanout_device: Option<u64>,
    ) -> Result<Self, ServerError> {
        unsafe {
            let display = ffi::wl_display_create();
            if display.is_null() {
                return Err(ServerError::DisplayCreate);
            }
            let socket = match socket_spec {
                SocketSpec::Auto => {
                    let sock = ffi::wl_display_add_socket_auto(display);
                    if sock.is_null() {
                        ffi::wl_display_destroy(display);
                        return Err(ServerError::Socket);
                    }
                    CStr::from_ptr(sock).to_string_lossy().into_owned()
                }
                #[cfg(test)]
                SocketSpec::Named(name) => {
                    let Ok(c_name) = std::ffi::CString::new(name.as_str()) else {
                        ffi::wl_display_destroy(display);
                        return Err(ServerError::Socket);
                    };
                    if ffi::wl_display_add_socket(display, c_name.as_ptr()) != 0 {
                        ffi::wl_display_destroy(display);
                        return Err(ServerError::Socket);
                    }
                    name
                }
                SocketSpec::None => String::new(),
            };
            if ffi::wl_display_init_shm(display) != 0 {
                ffi::wl_display_destroy(display);
                return Err(ServerError::Shm);
            }

            let mut state = Box::new(State::new(display));
            // Renderer-provided format/modifier table: the Vulkan device's real
            // sampleable+importable modifiers per fourcc, advertised verbatim
            // over zwp_linux_dmabuf_v1 so clients allocate GPU-optimal buffers
            // instead of falling back to LINEAR.
            state.dmabuf_formats = dmabuf_formats;
            state.dmabuf_main_device = dmabuf_main_device;
            state.dmabuf_scanout_formats = dmabuf_scanout_formats;
            state.dmabuf_scanout_device = dmabuf_scanout_device;
            // The keyboard is optional in the sense that its absence should
            // not crash the compositor — but a working keymap is needed for
            // interactive use, so a failure here is logged loudly. The seat
            // advertises keyboard capability only when this succeeded.
            match keyboard::Keyboard::new() {
                Ok(kb) => {
                    state.keyboard = Some(kb);
                }
                Err(e) => {
                    log::error!("[server] keyboard init failed: {e}; keyboard capability disabled");
                }
            }
            let data = &mut *state as *mut State as *mut c_void;

            ffi::checked_global_create(
                display,
                &ffi::wl_compositor_interface,
                ffi::V_WL_COMPOSITOR,
                data,
                compositor_bind,
            );
            let initial_output = state.output_infos[0].clone();
            create_output_global(state.as_mut(), initial_output, None);
            ffi::checked_global_create(
                display,
                &ffi::xdg_wm_base_interface,
                ffi::V_XDG_WM_BASE,
                data,
                xdg_wm_base_bind,
            );
            ffi::checked_global_create(
                display,
                &ffi::wl_subcompositor_interface,
                1,
                data,
                subcompositor_bind,
            );
            if create_seat_global(state.as_mut(), HUMAN_SEAT).is_null() {
                ffi::wl_display_destroy(display);
                return Err(ServerError::SeatGlobal);
            }
            ffi::checked_global_create(
                display,
                &ffi::wl_data_device_manager_interface,
                ffi::V_WL_DATA_DEVICE_MANAGER,
                data,
                ddm_bind,
            );
            // ext-data-control-v1 (ADR-0133): clipboard managers set and read
            // the selection without a focused surface. wl-clipboard prefers
            // this global and then skips its invisible focus-stealing helper
            // window entirely.
            let data_control_global = ffi::checked_global_create(
                display,
                &ffi::ext_data_control_manager_v1_interface,
                1,
                data,
                data_control_manager_bind,
            );
            state
                .interaction_domain_hidden_globals
                .insert(data_control_global as usize);
            state.privileged_globals.insert(
                data_control_global as usize,
                (
                    tessera_authority::authority::Action::ClipboardControl,
                    tessera_authority::authority::Resource::Session,
                ),
            );
            if dmabuf_supported {
                let version = if state.dmabuf_main_device.is_some() {
                    6
                } else {
                    3
                };
                ffi::checked_global_create(
                    display,
                    &ffi::zwp_linux_dmabuf_v1_interface,
                    version,
                    data,
                    dmabuf_bind,
                );
            }
            if dmabuf_supported && explicit_sync_supported {
                state.syncobj_device =
                    extensions::SyncobjDevice::open_for_device(state.dmabuf_main_device);
                if state.syncobj_device.is_some() {
                    log::info!("wayland: wp_linux_drm_syncobj_v1 enabled (DRM timeline syncobj)");
                    ffi::checked_global_create(
                        display,
                        &ffi::wp_linux_drm_syncobj_manager_v1_interface,
                        1,
                        data,
                        extensions::drm_syncobj_manager_bind,
                    );
                }
            }
            ffi::checked_global_create(
                display,
                &ffi::wp_viewporter_interface,
                1,
                data,
                viewporter_bind,
            );
            // Extension protocols. Each advertises its global so clients that
            // require it connect without a protocol error.
            ffi::checked_global_create(
                display,
                &ffi::zxdg_output_manager_v1_interface,
                3,
                data,
                extensions::xdg_output_manager_bind,
            );
            ffi::checked_global_create(
                display,
                &ffi::zxdg_decoration_manager_v1_interface,
                2,
                data,
                extensions::xdg_decoration_manager_bind,
            );
            // Cross-client transient parenting for out-of-process portal
            // dialogs. Both globals are visible to Interaction Domain clients: possession
            // of an unguessable export handle is the explicit authority, and
            // the portal prompter must import handles from sandboxed apps.
            ffi::checked_global_create(
                display,
                &ffi::zxdg_exporter_v2_interface,
                1,
                data,
                extensions::xdg_exporter_bind,
            );
            ffi::checked_global_create(
                display,
                &ffi::zxdg_importer_v2_interface,
                1,
                data,
                extensions::xdg_importer_bind,
            );
            // presentation-time (stable, ADR-0122). Feedback is tied to the
            // surface commit that reaches the display: the object is queued at
            // `wp_presentation.feedback`, completed with the real presentation
            // timestamp and refresh interval when the frame presents, and
            // discarded if the surface goes away first. This is what lets a
            // client learn the display refresh rate (120/144 Hz) instead of
            // assuming 60 Hz ([INV-PACE-02]).
            ffi::checked_global_create(
                display,
                &ffi::wp_presentation_interface,
                2,
                data,
                extensions::presentation_bind,
            );
            ffi::checked_global_create(
                display,
                &ffi::wp_fractional_scale_manager_v1_interface,
                1,
                data,
                extensions::fractional_scale_bind,
            );
            // wp_tearing_control_v1 (staging) at v1: per-surface tearing presentation hints (ADR-0219).
            ffi::checked_global_create(
                display,
                &ffi::wp_tearing_control_manager_v1_interface,
                1,
                data,
                extensions::tearing_control_bind,
            );
            // wp_content_type_v1 (staging) at v1: per-surface content kind
            // hints for connector content type and presentation policy.
            ffi::checked_global_create(
                display,
                &ffi::wp_content_type_manager_v1_interface,
                1,
                data,
                extensions::content_type_bind,
            );
            // wp_color_management_v1 (staging) at v3: parametric + ICC +
            // Windows scRGB/BT.2100 image descriptions.
            ffi::checked_global_create(
                display,
                &ffi::wp_color_manager_v1_interface,
                3,
                data,
                extensions::color_manager_bind,
            );
            ffi::checked_global_create(
                display,
                &ffi::wp_single_pixel_buffer_manager_v1_interface,
                1,
                data,
                extensions::single_pixel_buffer_bind,
            );
            ffi::checked_global_create(
                display,
                &ffi::wp_alpha_modifier_v1_interface,
                1,
                data,
                extensions::alpha_modifier_bind,
            );
            ffi::checked_global_create(
                display,
                &ffi::wp_color_representation_manager_v1_interface,
                1,
                data,
                extensions::color_representation_bind,
            );
            ffi::checked_global_create(
                display,
                &ffi::wp_fifo_manager_v1_interface,
                1,
                data,
                extensions::fifo_manager_bind,
            );
            ffi::checked_global_create(
                display,
                &ffi::wp_commit_timing_manager_v1_interface,
                1,
                data,
                extensions::commit_timing_bind,
            );
            let idle_inhibit_global = ffi::checked_global_create(
                display,
                &ffi::zwp_idle_inhibit_manager_v1_interface,
                1,
                data,
                extensions::idle_inhibit_bind,
            );
            state
                .interaction_domain_hidden_globals
                .insert(idle_inhibit_global as usize);
            state.privileged_globals.insert(
                idle_inhibit_global as usize,
                (
                    tessera_authority::authority::Action::SessionInhibitIdle,
                    tessera_authority::authority::Resource::Session,
                ),
            );
            ffi::checked_global_create(
                display,
                &ffi::ext_idle_notifier_v1_interface,
                2,
                data,
                extensions::idle_notifier_bind,
            );
            let session_lock_global = ffi::checked_global_create(
                display,
                &ffi::ext_session_lock_manager_v1_interface,
                1,
                data,
                extensions::session_lock_bind,
            );
            state
                .interaction_domain_hidden_globals
                .insert(session_lock_global as usize);
            state.privileged_globals.insert(
                session_lock_global as usize,
                (
                    tessera_authority::authority::Action::SessionLock,
                    tessera_authority::authority::Resource::Session,
                ),
            );
            ffi::checked_global_create(
                display,
                &ffi::zwp_relative_pointer_manager_v1_interface,
                1,
                data,
                extensions::relative_pointer_bind,
            );
            ffi::checked_global_create(
                display,
                &ffi::zwp_pointer_constraints_v1_interface,
                1,
                data,
                extensions::pointer_constraints_bind,
            );
            ffi::checked_global_create(
                display,
                &ffi::zwp_pointer_gestures_v1_interface,
                3,
                data,
                extensions::pointer_gestures_bind,
            );
            ffi::checked_global_create(
                display,
                &ffi::zwp_tablet_manager_v2_interface,
                2,
                data,
                extensions::tablet_manager_bind,
            );
            ffi::checked_global_create(
                display,
                &ffi::zwp_keyboard_shortcuts_inhibit_manager_v1_interface,
                1,
                data,
                extensions::keyboard_shortcuts_inhibit_bind,
            );
            let foreign_toplevel_global = ffi::checked_global_create(
                display,
                &ffi::ext_foreign_toplevel_list_v1_interface,
                1,
                data,
                extensions::foreign_toplevel_bind,
            );
            state
                .interaction_domain_hidden_globals
                .insert(foreign_toplevel_global as usize);
            state.privileged_globals.insert(
                foreign_toplevel_global as usize,
                (
                    tessera_authority::authority::Action::Observe,
                    tessera_authority::authority::Resource::Window(
                        tessera_authority::authority::WindowSelector::Any,
                    ),
                ),
            );
            ffi::checked_global_create(
                display,
                &ffi::wp_cursor_shape_manager_v1_interface,
                2,
                data,
                extensions::cursor_shape_bind,
            );
            ffi::checked_global_create(
                display,
                &ffi::zwp_text_input_manager_v3_interface,
                ffi::V_ZWP_TEXT_INPUT_MANAGER_V3,
                data,
                extensions::text_input_bind,
            );
            let input_method_global = ffi::checked_global_create(
                display,
                &ffi::zwp_input_method_manager_v2_interface,
                1,
                data,
                extensions::input_method_manager_bind,
            );
            state
                .interaction_domain_hidden_globals
                .insert(input_method_global as usize);
            state.privileged_globals.insert(
                input_method_global as usize,
                (
                    tessera_authority::authority::Action::InputInject,
                    tessera_authority::authority::Resource::Window(
                        tessera_authority::authority::WindowSelector::Any,
                    ),
                ),
            );
            let virtual_keyboard_global = ffi::checked_global_create(
                display,
                &ffi::zwp_virtual_keyboard_manager_v1_interface,
                1,
                data,
                extensions::virtual_keyboard_manager_bind,
            );
            state
                .interaction_domain_hidden_globals
                .insert(virtual_keyboard_global as usize);
            state.privileged_globals.insert(
                virtual_keyboard_global as usize,
                (
                    tessera_authority::authority::Action::InputInject,
                    tessera_authority::authority::Resource::Window(
                        tessera_authority::authority::WindowSelector::Any,
                    ),
                ),
            );
            ffi::checked_global_create(
                display,
                &ffi::xdg_activation_v1_interface,
                1,
                data,
                extensions::xdg_activation_bind,
            );
            ffi::checked_global_create(
                display,
                &ffi::xdg_toplevel_drag_manager_v1_interface,
                1,
                data,
                extensions::xdg_toplevel_drag_manager_bind,
            );
            ffi::checked_global_create(
                display,
                &ffi::xdg_wm_dialog_v1_interface,
                1,
                data,
                extensions::xdg_wm_dialog_bind,
            );
            ffi::checked_global_create(
                display,
                &ffi::xdg_toplevel_icon_manager_v1_interface,
                1,
                data,
                extensions::xdg_toplevel_icon_manager_bind,
            );
            ffi::checked_global_create(
                display,
                &ffi::xdg_toplevel_tag_manager_v1_interface,
                1,
                data,
                extensions::xdg_toplevel_tag_bind,
            );
            ffi::checked_global_create(
                display,
                &ffi::wp_pointer_warp_v1_interface,
                1,
                data,
                extensions::pointer_warp_bind,
            );
            let security_context_global = ffi::checked_global_create(
                display,
                &ffi::wp_security_context_manager_v1_interface,
                1,
                data,
                extensions::security_context_manager_bind,
            );
            state
                .interaction_domain_hidden_globals
                .insert(security_context_global as usize);
            state.privileged_globals.insert(
                security_context_global as usize,
                (
                    tessera_authority::authority::Action::PolicyWrite,
                    tessera_authority::authority::Resource::Session,
                ),
            );
            // Private shell role (ADR-0297): the filter advertises it to the
            // current shell generation's connection only.
            state.shell_global = ffi::checked_global_create(
                display,
                &ffi::tessera_shell_v1_interface,
                5,
                data,
                extensions::shell_bind,
            );
            ffi::wl_display_set_global_filter(
                display,
                Some(interaction_domain_global_filter),
                data,
            );

            Ok(Server {
                state,
                socket,
                runtime_dir: None,
                interaction_domain_portals: Vec::new(),
                epoch: std::time::Instant::now(),
            })
        }
    }

    /// Inject the validated XDG runtime directory (ADR-0147 Decision 2).
    ///
    /// The composition root resolves the environment through
    /// `tessera_env::runtime_dir()` and hands the result in here;
    /// the compositor core never reads the environment itself. Required
    /// before any interaction-domain portal launch; portal naming is
    /// derived from the IPC contract.
    pub fn set_runtime_dir(&mut self, runtime_dir: PathBuf) {
        self.runtime_dir = Some(runtime_dir);
    }

    /// Access the unified Policy Decision Point governing privileged Wayland globals.
    pub fn policy_engine_mut(&mut self) -> &mut tessera_authority::authority::PolicyEngine {
        &mut self.state.policy_engine
    }

    /// Bind an authenticated [`tessera_authority::authority::Principal`] to a
    /// live Wayland client (e.g. via pre-authenticated fd or session supervisor).
    pub fn set_client_principal(
        &mut self,
        client_id: tessera_authority::interaction_domain::ClientId,
        principal: tessera_authority::authority::Principal,
    ) {
        self.state.client_principals.insert(client_id, principal);
    }

    /// Connect a client over an anonymous socket pair. The endpoint carries
    /// ordinary client authority; possession alone grants no shell roles.
    pub fn connect_client(&mut self) -> std::io::Result<std::os::unix::net::UnixStream> {
        let (server, client) = std::os::unix::net::UnixStream::pair()?;
        let id = attach_client(&mut self.state, server, None)?;
        // SO_PEERCRED on a socket pair identifies its creator. The endpoint
        // can be transferred to a child, so that PID is not its identity.
        self.state.client_process_ids.remove(&id);
        Ok(client)
    }

    /// The socket name for `WAYLAND_DISPLAY`, or empty for a listener-free display.
    pub fn socket(&self) -> &str {
        &self.socket
    }

    /// Read the current presentation clock timestamp in milliseconds.
    ///
    /// This clock is `CLOCK_MONOTONIC` — the same clock announced by the
    /// `wp_presentation` global — ensuring that `wl_surface.frame` and
    /// `wp_presentation_feedback` share a single coherent epoch.
    pub fn monotonic_ms(&self) -> u32 {
        crate::monotonic_ms()
    }

    /// Raw fd of the server's Wayland event loop, for embedding in an outer
    /// poll set. It reads ready when client requests (surface commits, new
    /// connections) are pending, which is how an idle compositor gets woken
    /// by a committing client. Ownership stays with the display: never close
    /// it, and only ever dispatch it through [`Server::dispatch`].
    pub fn event_loop_fd(&self) -> std::os::fd::RawFd {
        unsafe {
            let loop_ = ffi::wl_display_get_event_loop(self.state.display);
            ffi::wl_event_loop_get_fd(loop_)
        }
    }
}

pub(crate) fn attach_client(
    state: &mut State,
    stream: std::os::unix::net::UnixStream,
    domain: Option<InteractionDomainId>,
) -> std::io::Result<tessera_authority::interaction_domain::ClientId> {
    stream.set_nonblocking(true)?;
    let fd = stream.into_raw_fd();
    let client = unsafe { ffi::wl_client_create(state.display, fd) };
    if client.is_null() {
        let error = std::io::Error::last_os_error();
        unsafe { libc_close(fd) };
        return Err(error);
    }
    Ok(unsafe { state.ensure_client_with_interaction_domain(client, domain) })
}

impl Drop for Server {
    fn drop(&mut self) {
        unsafe {
            extensions::teardown_security_context_listeners(&mut self.state);
            // Destroy clients while their callback state is still alive.
            // Each live resource's destroy notify runs here;
            // `surface_resource_destroy` frees each surface's box and nulls its
            // slot. This MUST run before the orphan-reclaim loop below — the
            // opposite order frees the boxes while the wl_resources still hold
            // dangling user_data pointers, so the notifies fired here would
            // dereference freed memory (use-after-free, observed as a flaky
            // shutdown segfault roughly one run in three).
            ffi::wl_display_destroy_clients(self.state.display);
            ffi::wl_display_destroy(self.state.display);
            // Reclaim any orphaned boxes whose destroy notify never fired
            // (slot still non-null). Boxes freed via their notify have a null
            // slot and are skipped, so there is no double-free.
            for &p in &self.state.surfaces {
                if !p.is_null() {
                    drop(Box::from_raw(p));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    use std::process::{Child, Command, Stdio};

    fn send_sync(client: &mut UnixStream) {
        // wl_display.sync(new_id=2), native-endian Wayland wire.
        let words = [1_u32, 12 << 16, 2];
        let bytes: Vec<_> = words.into_iter().flat_map(u32::to_ne_bytes).collect();
        client.write_all(&bytes).unwrap();
    }

    fn expect_sync(client: &mut UnixStream) {
        // wl_callback.done and wl_display.delete_id are each 12 bytes.
        let mut reply = [0; 24];
        client.read_exact(&mut reply).unwrap();
        assert_eq!(&reply[0..4], &2_u32.to_ne_bytes());
        assert_eq!(&reply[4..8], &(12_u32 << 16).to_ne_bytes());
        assert_eq!(&reply[12..16], &1_u32.to_ne_bytes());
        assert_eq!(&reply[16..20], &((12_u32 << 16) | 1).to_ne_bytes());
        assert_eq!(&reply[20..24], &2_u32.to_ne_bytes());
    }

    #[test]
    fn listener_free_clients_make_progress_independently_and_are_revoked_on_disconnect() {
        let mut server = Server::new_without_listener().unwrap();
        let mut stalled = server.connect_client().unwrap();
        let mut responsive = server.connect_client().unwrap();
        responsive.set_nonblocking(true).unwrap();

        struct StalledClient(Child);

        impl Drop for StalledClient {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        send_sync(&mut stalled);
        let fd: std::os::fd::OwnedFd = stalled.into();
        let stalled = StalledClient(
            Command::new("/bin/sleep")
                .arg("30")
                .stdin(Stdio::from(fd))
                .spawn()
                .unwrap(),
        );
        send_sync(&mut responsive);
        server.dispatch();
        expect_sync(&mut responsive);
        assert_eq!(server.state.clients.len(), 2);
        assert!(server.state.client_process_ids.is_empty());

        drop(stalled);
        server.dispatch();
        assert_eq!(server.state.clients.len(), 1);

        // The same remaining connection can continue after its peer exits.
        send_sync(&mut responsive);
        server.dispatch();
        expect_sync(&mut responsive);

        drop(server);
        assert_eq!(responsive.read(&mut [0]).unwrap(), 0);
    }
}
