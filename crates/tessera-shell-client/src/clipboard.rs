//! Publish small, user-requested text selections. Each source owns its own
//! payload until cancellation. The panel never reads another client's offer.
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::time::{Duration, Instant};
use wayland_client::{
    Connection, Dispatch, QueueHandle,
    globals::GlobalList,
    protocol::{
        wl_data_device::{self, WlDataDevice},
        wl_data_device_manager::WlDataDeviceManager,
        wl_data_offer::WlDataOffer,
        wl_data_source::{self, WlDataSource},
        wl_seat::WlSeat,
    },
};

use crate::app::App;

const MIME: [&str; 3] = ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING"];
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CONCURRENT_WRITES: usize = 8;

static ACTIVE_WRITES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

struct WriteSlot;

impl WriteSlot {
    fn try_acquire() -> Option<Self> {
        use std::sync::atomic::Ordering;
        let mut current = ACTIVE_WRITES.load(Ordering::Relaxed);
        while current < MAX_CONCURRENT_WRITES {
            match ACTIVE_WRITES.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => return Some(Self),
                Err(observed) => current = observed,
            }
        }
        None
    }
}

impl Drop for WriteSlot {
    fn drop(&mut self) {
        ACTIVE_WRITES.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

pub(crate) struct Clipboard {
    manager: WlDataDeviceManager,
    device: WlDataDevice,
}

impl Clipboard {
    pub fn new(globals: &GlobalList, seat: &WlSeat, qh: &QueueHandle<App>) -> Option<Self> {
        let manager: WlDataDeviceManager = globals.bind(qh, 1..=3, ()).ok()?;
        let device = manager.get_data_device(seat, qh, ());
        Some(Self { manager, device })
    }

    pub fn copy(&self, qh: &QueueHandle<App>, serial: u32, text: String) {
        let source = self.manager.create_data_source(qh, text);
        for mime in MIME {
            source.offer(mime.to_owned());
        }
        self.device.set_selection(Some(&source), serial);
    }
}

wayland_client::delegate_noop!(App: ignore WlDataDeviceManager);
wayland_client::delegate_noop!(App: ignore WlDataOffer);

impl Dispatch<WlDataDevice, ()> for App {
    fn event(
        _: &mut Self,
        _: &WlDataDevice,
        event: wl_data_device::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_data_device::Event::DataOffer { id } = event {
            id.destroy();
        }
    }
    wayland_client::event_created_child!(App, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, ()),
    ]);
}

impl Dispatch<WlDataSource, String> for App {
    fn event(
        _: &mut Self,
        source: &WlDataSource,
        event: wl_data_source::Event,
        text: &String,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_source::Event::Cancelled => source.destroy(),
            wl_data_source::Event::Send { mime_type, fd }
                if MIME.iter().any(|m| mime_type.eq_ignore_ascii_case(m)) =>
            {
                send_nonblocking_or_spawn(fd, text);
            }
            _ => {}
        }
    }
}

/// Write immediately without blocking the panel event loop. If the payload
/// exceeds the kernel pipe buffer and returns `WouldBlock`, finish the
/// remaining bytes on a detached worker thread with a hard timeout so the
/// transfer neither blocks the panel nor silently truncates.
fn send_nonblocking_or_spawn(fd: OwnedFd, text: &str) {
    let raw = fd.as_raw_fd();
    // SAFETY: `fd` owns `raw` throughout both fcntl calls.
    let nonblocking_ok = unsafe {
        let flags = libc::fcntl(raw, libc::F_GETFL);
        flags >= 0 && libc::fcntl(raw, libc::F_SETFL, flags | libc::O_NONBLOCK) == 0
    };
    if !nonblocking_ok {
        return;
    }
    let bytes = text.as_bytes();
    let mut offset = 0usize;
    while offset < bytes.len() {
        let remaining = &bytes[offset..];
        // SAFETY: `raw` is a valid open descriptor and `remaining` is valid for its length.
        let written = unsafe { libc::write(raw, remaining.as_ptr().cast(), remaining.len()) };
        if written > 0 {
            offset += written as usize;
            continue;
        }
        if written == 0 {
            return;
        }
        let error = io::Error::last_os_error();
        match error.kind() {
            io::ErrorKind::Interrupted => continue,
            io::ErrorKind::WouldBlock => {
                let Some(slot) = WriteSlot::try_acquire() else {
                    log::debug!("shell: dropping clipboard write; too many concurrent transfers");
                    return;
                };
                let rest = bytes[offset..].to_vec();
                let _ = std::thread::Builder::new()
                    .name("shell-clipboard-write".into())
                    .spawn(move || {
                        let _slot = slot;
                        finish_write_bounded(fd, &rest, WRITE_TIMEOUT);
                    });
                return;
            }
            _ => {
                log::debug!("shell clipboard transfer failed: {error}");
                return;
            }
        }
    }
}

fn finish_write_bounded(fd: OwnedFd, bytes: &[u8], timeout: Duration) {
    let raw = fd.as_raw_fd();
    let deadline = Instant::now() + timeout;
    let mut offset = 0usize;
    while offset < bytes.len() {
        let Some(wait) = deadline.checked_duration_since(Instant::now()) else {
            log::debug!("shell clipboard transfer timed out");
            return;
        };
        let mut pfd = libc::pollfd {
            fd: raw,
            events: libc::POLLOUT,
            revents: 0,
        };
        let timeout_ms = wait.as_millis().min(i32::MAX as u128) as i32;
        // SAFETY: one valid pollfd is supplied.
        let ready = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
        if ready < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return;
        }
        if ready == 0 || (pfd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0) {
            return;
        }
        let remaining = &bytes[offset..];
        // SAFETY: `raw` is a valid open descriptor and `remaining` is valid for its length.
        let written = unsafe { libc::write(raw, remaining.as_ptr().cast(), remaining.len()) };
        if written > 0 {
            offset += written as usize;
        } else if written < 0 {
            match io::Error::last_os_error().kind() {
                io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock => continue,
                _ => return,
            }
        } else {
            return;
        }
    }
}
