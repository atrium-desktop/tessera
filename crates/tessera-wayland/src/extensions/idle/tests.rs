use super::*;
use std::time::{Duration, Instant};

struct TestClient {
    client: *mut ffi::wl_client,
    _peer_fd: std::os::unix::net::UnixStream,
}

impl TestClient {
    unsafe fn new(display: *mut ffi::wl_display) -> Self {
        let (server_sock, peer_sock) =
            std::os::unix::net::UnixStream::pair().expect("unix socketpair");
        let server_fd = std::os::fd::IntoRawFd::into_raw_fd(server_sock);
        let client = unsafe { ffi::wl_client_create(display, server_fd) };
        assert!(!client.is_null(), "wl_client_create failed");
        Self {
            client,
            _peer_fd: peer_sock,
        }
    }
}

impl Drop for TestClient {
    fn drop(&mut self) {
        unsafe {
            if !self.client.is_null() {
                ffi::wl_client_destroy(self.client);
            }
        }
    }
}

unsafe fn attach_notification(
    state: *mut State,
    client: *mut ffi::wl_client,
    timeout: Duration,
    activity_at: Instant,
    ignore_inhibitors: bool,
) -> *mut IdleNotificationRec {
    unsafe {
        let res =
            ffi::checked_resource_create(client, &ffi::ext_idle_notification_v1_interface, 1, 0);
        assert!(!res.is_null());
        let record = Box::into_raw(Box::new(IdleNotificationRec {
            state,
            seat: tessera_authority::interaction_domain::HUMAN_SEAT,
            resource: res,
            timeout,
            activity_at,
            idle: false,
            ignore_inhibitors,
        }));
        ffi::wl_resource_set_implementation(
            res,
            &IDLE_NOTIFICATION_IMPL as *const _ as *const c_void,
            record as *mut c_void,
            Some(idle_notification_resource_destroy),
        );
        (*state).idle_notifications.push(res);
        record
    }
}

#[test]
fn releasing_inhibitor_resets_timers_instead_of_firing_stale_idle() {
    let mut server = crate::Server::new_without_listener().expect("server without listener");
    let t0 = Instant::now();
    let timeout = Duration::from_secs(300);
    unsafe {
        let client = TestClient::new(server.state.display);
        let state = server.state.as_mut() as *mut State;
        let normal = attach_notification(state, client.client, timeout, t0, false);
        let input_only = attach_notification(state, client.client, timeout, t0, true);

        // Acquire IPC inhibitor before timeout and simulate 2 hours of playback.
        set_ipc_idle_inhibit(state, true);
        assert!((*state).ipc_idle_inhibit_honored);
        let t_mid = t0 + Duration::from_secs(3600);
        update_idle_notifications_at(state, t_mid);
        assert!(
            !(*normal).idle,
            "inhibitable timer stays resumed during playback"
        );
        assert!((*input_only).idle, "input-only timer ignores inhibitors");

        // Release inhibitor after another hour with no intervening ticks.
        (*state).ipc_idle_inhibit = false;
        (*state).ipc_idle_inhibit_honored = false;
        let t_release = t0 + Duration::from_secs(7200);
        update_idle_notifications_at(state, t_release);
        assert!(
            !(*normal).idle,
            "releasing inhibitor must reset timer rather than firing immediately"
        );
        assert_eq!((*normal).activity_at, t_release);

        // Just before full timeout after release: still active.
        update_idle_notifications_at(state, t_release + timeout - Duration::from_secs(1));
        assert!(!(*normal).idle);

        // At full timeout after release: idles on schedule.
        update_idle_notifications_at(state, t_release + timeout);
        assert!((*normal).idle);
    }
}

#[test]
fn late_ipc_inhibitor_does_not_wake_already_idle_session_until_activity() {
    let mut server = crate::Server::new_without_listener().expect("server without listener");
    let now = Instant::now();
    let timeout = Duration::from_secs(60);
    let past = now.checked_sub(timeout).unwrap_or(now);
    unsafe {
        let client = TestClient::new(server.state.display);
        let state = server.state.as_mut() as *mut State;
        let notif = attach_notification(state, client.client, timeout, past, false);

        // Reach idle first.
        update_idle_notifications_at(state, now);
        assert!((*notif).idle);

        // Late IPC inhibitor must NOT wake the already-idle notification.
        set_ipc_idle_inhibit(state, true);
        assert!(!(*state).ipc_idle_inhibit_honored);
        assert!((*notif).idle, "late IPC inhibitor must not send RESUMED");

        // New user activity resumes and honors the held IPC inhibitor.
        idle_user_activity(state);
        assert!(!(*notif).idle);
        assert!((*state).ipc_idle_inhibit_honored);

        // Now the honored inhibitor prevents re-idling past timeout.
        let t_later = Instant::now() + timeout + Duration::from_secs(600);
        update_idle_notifications_at(state, t_later);
        assert!(!(*notif).idle);
    }
}

#[test]
fn simulated_user_activity_is_ignored_while_session_is_locked() {
    let mut server = crate::Server::new_without_listener().expect("server without listener");
    let now = Instant::now();
    let timeout = Duration::from_secs(60);
    let past = now.checked_sub(timeout).unwrap_or(now);
    unsafe {
        let client = TestClient::new(server.state.display);
        let state = server.state.as_mut() as *mut State;
        let notif = attach_notification(state, client.client, timeout, past, false);

        // Idle and lock the session.
        update_idle_notifications_at(state, now);
        assert!((*notif).idle);
        (*state).session_lock_phase.begin(now);
        assert!((*state).session_lock_phase.is_active());

        // IPC SimulateUserActivity must be ignored behind the lock screen.
        server.simulate_user_activity();
        assert!(
            (*notif).idle,
            "simulated activity must not wake locked session"
        );

        // Real physical input still wakes the locked session (e.g. to show the locker).
        server.note_user_activity();
        assert!(
            !(*notif).idle,
            "physical input must resume idle notifications"
        );
    }
}

#[test]
fn minimized_toplevel_and_destroyed_surface_deactivate_inhibitor_immediately() {
    let mut server = crate::Server::new_without_listener().expect("server without listener");
    let now = Instant::now();
    let timeout = Duration::from_secs(60);
    unsafe {
        let client = TestClient::new(server.state.display);
        let state = server.state.as_mut() as *mut State;
        let notif = attach_notification(state, client.client, timeout, now, false);

        // Create a mapped, workspace-visible toplevel surface with an inhibitor.
        let surf_res =
            ffi::checked_resource_create(client.client, &ffi::wl_surface_interface, 1, 0);
        assert!(!surf_res.is_null());
        let mut surf = Box::new(SurfaceRec::new(surf_res));
        surf.state = state;
        surf.display = (*state).display;
        surf.mapped = true;
        // Non-null sentinel marks this surface as its own xdg_toplevel root.
        surf.xdg_toplevel = surf_res;
        let win_id = tessera_primitives::WindowId(42);
        surf.window.id = win_id;
        let workspace = (*state)
            .workspaces
            .current_workspace((*state).output)
            .expect("bootstrap workspace");
        (*state).workspaces.place_toplevel(workspace, win_id);
        let client_id = (*state)
            .authority
            .register_client(Some("test.player".into()));
        (*state)
            .authority
            .create_interaction_group(
                client_id,
                &[win_id],
                tessera_authority::interaction_domain::HUMAN_INTERACTION_DOMAIN,
            )
            .expect("register human-controlled window");
        let surf_ptr = Box::into_raw(surf);

        let inh_res = ffi::checked_resource_create(
            client.client,
            &ffi::zwp_idle_inhibitor_v1_interface,
            1,
            0,
        );
        assert!(!inh_res.is_null());
        let inh_rec = Box::into_raw(Box::new(IdleInhibitorRec {
            state,
            surface: surf_ptr,
            resource: inh_res,
            honored: true,
        }));
        ffi::wl_resource_set_implementation(
            inh_res,
            &IDLE_INHIBITOR_IMPL as *const _ as *const c_void,
            inh_rec as *mut c_void,
            Some(idle_inhibitor_resource_destroy),
        );
        (*state).idle_inhibitors.push(inh_res);

        // Active while mapped and not minimized.
        assert!(idle_inhibitor_is_active(inh_rec));
        update_idle_notifications_at(state, now + Duration::from_secs(600));
        assert!(!(*notif).idle);
        assert!((*state).idle_inhibited);

        // Minimizing the window immediately deactivates its inhibitor.
        (*surf_ptr).window.minimized = true;
        assert!(!idle_inhibitor_is_active(inh_rec));
        let t_min = now + Duration::from_secs(610);
        update_idle_notifications_at(state, t_min);
        assert!(!(*state).idle_inhibited);
        assert!(!(*notif).idle, "timer resets on deactivation");
        update_idle_notifications_at(state, t_min + timeout);
        assert!((*notif).idle, "minimized window must not prevent idling");

        // Restore window + activity, then destroy the surface.
        (*surf_ptr).window.minimized = false;
        idle_user_activity(state);
        update_idle_notifications_at(state, Instant::now());
        assert!((*state).idle_inhibited);

        idle_inhibit_surface_destroyed(surf_ptr);
        assert!((*inh_rec).surface.is_null());
        assert!(
            !(*state).idle_inhibited,
            "surface destruction must immediately refresh idle inhibition"
        );

        drop(Box::from_raw(surf_ptr));
    }
}
