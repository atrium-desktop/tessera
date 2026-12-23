//! Instant wakeups for `/sys/class/power_supply` kernel uevents.
//!
//! The status poller runs on a 3 s cadence as a fallback, which feels sluggish
//! when a user plugs or unplugs a charger. Listening on `NETLINK_KOBJECT_UEVENT`
//! wakes the poller for a cheap `/sys`-only sample as soon as the kernel
//! announces a `power_supply` change, coalesced over a short window so paired
//! AC + battery uevents settle before reading.
//!
//! Dropping [`StatusRefreshHandle`] signals both the status poller thread and
//! the uevent watcher thread to exit cleanly without leaking threads.

use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

const REFRESH_CHEAP: u8 = 1 << 0;
const REFRESH_FULL: u8 = 1 << 1;
const REFRESH_CLOSED: u8 = 1 << 2;

/// Coalesces paired `AC` and `BAT*` uevents emitted milliseconds apart when a
/// charger is plugged or unplugged, and caps pathological driver chatter.
const UEVENT_COALESCE_WINDOW: Duration = Duration::from_millis(100);

/// Wakeup signal returned by [`StatusRefreshReceiver::wait_timeout`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RefreshKind {
    /// Periodic timeout elapsed; run a cheap poll unless the forked deadline is due.
    Timeout,
    /// Immediate `/sys`-only refresh requested (e.g. `power_supply` uevent).
    Cheap,
    /// Full refresh requested (e.g. audio or system action completed).
    Full,
    /// The owning [`StatusRefreshHandle`] was dropped; exit the poller thread.
    Closed,
}

#[derive(Default)]
struct Shared {
    flags: Mutex<u8>,
    cv: Condvar,
}

impl Shared {
    fn set_flag(&self, bit: u8) {
        let mut flags = self.flags.lock().unwrap_or_else(|e| e.into_inner());
        *flags |= bit;
        self.cv.notify_all();
    }
}

/// Owned handle held by the compositor runtime. Dropping it closes both the
/// status poller and any spawned uevent watcher thread.
pub(super) struct StatusRefreshHandle {
    shared: Arc<Shared>,
    watcher_shutdown: Mutex<Option<Arc<OwnedFd>>>,
}

/// Receiver end owned by the background status poller thread.
pub(super) struct StatusRefreshReceiver {
    shared: Arc<Shared>,
}

/// Create a paired coalescing refresh handle and receiver.
pub(super) fn status_refresh_channel() -> (StatusRefreshHandle, StatusRefreshReceiver) {
    let shared = Arc::new(Shared::default());
    let receiver = StatusRefreshReceiver {
        shared: Arc::clone(&shared),
    };
    let handle = StatusRefreshHandle {
        shared,
        watcher_shutdown: Mutex::new(None),
    };
    (handle, receiver)
}

impl StatusRefreshHandle {
    /// Request a full status sample (including forked audio probes).
    pub(super) fn request_full(&self) {
        self.shared.set_flag(REFRESH_FULL);
    }

    /// Spawn a low-priority background thread that watches kernel
    /// `power_supply` uevents and triggers cheap `/sys`-only refreshes.
    pub(super) fn spawn_power_supply_watcher(&self) {
        let Some(sock) = open_uevent_socket() else {
            log::debug!(
                "power_supply uevent watcher unavailable; relying on periodic status polling"
            );
            return;
        };
        let Some(shutdown_fd) = open_shutdown_eventfd() else {
            log::debug!(
                "power_supply uevent shutdown eventfd unavailable; relying on periodic status polling"
            );
            return;
        };
        let shutdown_fd = Arc::new(shutdown_fd);
        let worker_shutdown = Arc::clone(&shutdown_fd);
        let weak_shared: Weak<Shared> = Arc::downgrade(&self.shared);
        *self
            .watcher_shutdown
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(shutdown_fd);

        if let Err(error) = std::thread::Builder::new()
            .name("tessera-power-uevent".into())
            .spawn(move || {
                super::sched::mark_background();
                run_uevent_loop(sock, worker_shutdown, weak_shared);
            })
        {
            log::debug!("failed to spawn power_supply uevent watcher: {error}");
        }
    }
}

impl Drop for StatusRefreshHandle {
    fn drop(&mut self) {
        self.shared.set_flag(REFRESH_CLOSED);
        if let Some(fd) = self
            .watcher_shutdown
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            signal_eventfd(&fd);
        }
    }
}

impl StatusRefreshReceiver {
    /// Wait up to `timeout` for a refresh request, returning the highest
    /// priority request accumulated so a cheap wake never masks a full wake.
    pub(super) fn wait_timeout(&self, timeout: Duration) -> RefreshKind {
        let mut flags = self.shared.flags.lock().unwrap_or_else(|e| e.into_inner());
        if *flags == 0 {
            let (guard, _) = self
                .shared
                .cv
                .wait_timeout_while(flags, timeout, |pending| *pending == 0)
                .unwrap_or_else(|e| e.into_inner());
            flags = guard;
        }
        if *flags & REFRESH_CLOSED != 0 {
            return RefreshKind::Closed;
        }
        let pending = std::mem::take(&mut *flags);
        if pending & REFRESH_FULL != 0 {
            RefreshKind::Full
        } else if pending & REFRESH_CHEAP != 0 {
            RefreshKind::Cheap
        } else {
            RefreshKind::Timeout
        }
    }
}

/// Returns `true` when a raw `NETLINK_KOBJECT_UEVENT` payload belongs to the
/// `power_supply` kernel subsystem.
fn is_power_supply_uevent(payload: &[u8]) -> bool {
    payload
        .split(|&byte| byte == 0)
        .any(|field| field == b"SUBSYSTEM=power_supply")
}

struct OwnedFd(libc::c_int);

impl Drop for OwnedFd {
    fn drop(&mut self) {
        // SAFETY: `self.0` is a valid file descriptor owned exclusively by this guard.
        unsafe {
            libc::close(self.0);
        }
    }
}

fn open_shutdown_eventfd() -> Option<OwnedFd> {
    // SAFETY: Standard Linux `eventfd` creation with `EFD_CLOEXEC | EFD_NONBLOCK`.
    let fd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
    (fd >= 0).then_some(OwnedFd(fd))
}

fn signal_eventfd(fd: &OwnedFd) {
    let value: u64 = 1;
    // SAFETY: `fd.0` is a valid eventfd and `value` is an initialized `u64`.
    let _ = unsafe {
        libc::write(
            fd.0,
            (&raw const value).cast::<libc::c_void>(),
            std::mem::size_of::<u64>(),
        )
    };
}

/// Open a `NETLINK_KOBJECT_UEVENT` broadcast socket subscribed to kernel
/// uevents (group 1). Returns `None` in restricted sandboxes where netlink is
/// unavailable so the caller gracefully falls back to periodic polling.
fn open_uevent_socket() -> Option<OwnedFd> {
    // SAFETY: Standard Linux netlink socket creation with `SOCK_CLOEXEC | SOCK_NONBLOCK`.
    let fd = unsafe {
        libc::socket(
            libc::AF_NETLINK,
            libc::SOCK_RAW | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
            libc::NETLINK_KOBJECT_UEVENT,
        )
    };
    if fd < 0 {
        return None;
    }
    let owned = OwnedFd(fd);
    let mut addr: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
    addr.nl_family = libc::AF_NETLINK as libc::sa_family_t;
    addr.nl_pid = 0;
    addr.nl_groups = 1; // KOBJECT_UEVENT kernel broadcast group.
    // SAFETY: `addr` is properly initialized and sized for `sockaddr_nl`.
    let rc = unsafe {
        libc::bind(
            owned.0,
            (&raw const addr).cast::<libc::sockaddr>(),
            std::mem::size_of::<libc::sockaddr_nl>() as libc::socklen_t,
        )
    };
    if rc < 0 {
        return None;
    }
    Some(owned)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PollResult {
    Shutdown,
    SocketReady,
    Timeout,
    Error,
}

fn poll_socket_or_shutdown(
    sock_fd: libc::c_int,
    shutdown_fd: libc::c_int,
    timeout_ms: libc::c_int,
) -> PollResult {
    let mut pfds = [
        libc::pollfd {
            fd: sock_fd,
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: shutdown_fd,
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    loop {
        // SAFETY: `pfds` is a valid 2-element `pollfd` array.
        let rc = unsafe { libc::poll(pfds.as_mut_ptr(), pfds.len() as libc::nfds_t, timeout_ms) };
        if rc < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return PollResult::Error;
        }
        if rc == 0 {
            return PollResult::Timeout;
        }
        if pfds[1].revents != 0 {
            return PollResult::Shutdown;
        }
        if pfds[0].revents & libc::POLLIN != 0 {
            return PollResult::SocketReady;
        }
        return PollResult::Error;
    }
}

fn run_uevent_loop(sock: OwnedFd, shutdown_fd: Arc<OwnedFd>, weak_shared: Weak<Shared>) {
    let mut buf = [0u8; 4096];
    loop {
        match poll_socket_or_shutdown(sock.0, shutdown_fd.0, -1) {
            PollResult::SocketReady => {}
            PollResult::Shutdown | PollResult::Error => return,
            PollResult::Timeout => continue,
        }
        let mut saw_power = false;
        loop {
            // SAFETY: `sock.0` is a valid non-blocking netlink fd and `buf` is writable.
            let n = unsafe {
                libc::recv(
                    sock.0,
                    buf.as_mut_ptr().cast::<libc::c_void>(),
                    buf.len(),
                    libc::MSG_DONTWAIT,
                )
            };
            if n < 0 {
                let err = std::io::Error::last_os_error();
                if err.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                if err.kind() == std::io::ErrorKind::WouldBlock {
                    break;
                }
                log::debug!("power_supply uevent watcher stopped: {err}");
                return;
            }
            if n == 0 {
                return;
            }
            if is_power_supply_uevent(&buf[..n as usize]) {
                saw_power = true;
            }
        }
        if !saw_power {
            continue;
        }
        // Coalesce paired uevents (e.g. AC online followed by BAT0 status)
        // over a short window before waking the status poller.
        let deadline = Instant::now() + UEVENT_COALESCE_WINDOW;
        while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
            let timeout_ms = remaining.as_millis().min(i32::MAX as u128) as libc::c_int;
            match poll_socket_or_shutdown(sock.0, shutdown_fd.0, timeout_ms) {
                PollResult::Shutdown | PollResult::Error => return,
                PollResult::Timeout => break,
                PollResult::SocketReady => loop {
                    // SAFETY: `sock.0` is a valid non-blocking netlink fd and `buf` is writable.
                    let drained = unsafe {
                        libc::recv(
                            sock.0,
                            buf.as_mut_ptr().cast::<libc::c_void>(),
                            buf.len(),
                            libc::MSG_DONTWAIT,
                        )
                    };
                    if drained <= 0 {
                        break;
                    }
                },
            }
        }
        let Some(shared) = weak_shared.upgrade() else {
            return;
        };
        shared.set_flag(REFRESH_CHEAP);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_power_supply_uevent_payloads() {
        let power = b"change@/devices/LNXSYSTM:00/power_supply/AC\0ACTION=change\0DEVPATH=/devices/LNXSYSTM:00/power_supply/AC\0SUBSYSTEM=power_supply\0POWER_SUPPLY_ONLINE=1\0";
        let input = b"add@/devices/pci0000:00/input/input5\0ACTION=add\0SUBSYSTEM=input\0";
        assert!(is_power_supply_uevent(power));
        assert!(!is_power_supply_uevent(input));
        assert!(!is_power_supply_uevent(b""));
    }

    #[test]
    fn full_refresh_outranks_cheap_refresh_when_coalesced() {
        let (handle, rx) = status_refresh_channel();
        handle.shared.set_flag(REFRESH_CHEAP);
        handle.request_full();
        assert_eq!(
            rx.wait_timeout(Duration::from_millis(10)),
            RefreshKind::Full
        );
        assert_eq!(
            rx.wait_timeout(Duration::from_millis(1)),
            RefreshKind::Timeout
        );
    }

    #[test]
    fn cheap_refresh_wakes_without_escalating_to_full() {
        let (handle, rx) = status_refresh_channel();
        handle.shared.set_flag(REFRESH_CHEAP);
        assert_eq!(
            rx.wait_timeout(Duration::from_millis(10)),
            RefreshKind::Cheap
        );
    }

    #[test]
    fn dropping_handle_closes_receiver_immediately() {
        let (handle, rx) = status_refresh_channel();
        drop(handle);
        assert_eq!(rx.wait_timeout(Duration::from_secs(5)), RefreshKind::Closed);
    }
}
