//! Centralized per-seat clipboard domain: selection ownership, cross-protocol
//! synchronization (`wl_data_device` <-> `ext_data_control_v1`), cross-domain
//! offer revocation, and non-blocking timeout-bounded transfer of
//! compositor-owned payloads.

use std::os::raw::c_char;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::*;

/// Maximum aggregate size retained by one compositor-owned clipboard
/// selection. This matches the IPC capture blob ceiling and prevents an
/// internal caller from pinning unbounded memory until the next selection.
const MAX_OWNED_CLIPBOARD_BYTES: usize = 288 * 1024 * 1024;
const MAX_OWNED_CLIPBOARD_MIME_TYPES: usize = 32;
const MAX_CLIPBOARD_MIME_LEN: usize = 255;
const CLIPBOARD_WRITE_QUEUE_DEPTH: usize = 16;
const MAX_CONCURRENT_TRANSFERS: usize = 16;
const CLIPBOARD_WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// Which protocol interface the selection's `source` resource belongs to.
/// The two clipboard families define *different* event opcodes for the same
/// logical operations (`send`/`cancelled`), so every event posted to a
/// selection source must be marshalled for the interface the client actually
/// bound — posting a `wl_data_source` opcode to an
/// `ext_data_control_source_v1` (or vice versa) desynchronises the client's
/// protocol stream. Selections may be created by either family and read by
/// either family; the kind travels with the selection and with every offer
/// built from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum SelectionSourceKind {
    /// `wl_data_source` — events: target=0, send=1, cancelled=2.
    #[default]
    WlDataSource,
    /// `ext_data_control_source_v1` — events: send=0, cancelled=1.
    DataControl,
}

impl SelectionSourceKind {
    pub(crate) const fn send_opcode(self) -> u32 {
        match self {
            Self::WlDataSource => ffi::WL_DATA_SOURCE_SEND,
            Self::DataControl => ffi::EXT_DATA_CONTROL_SOURCE_V1_SEND,
        }
    }

    pub(crate) const fn cancelled_opcode(self) -> u32 {
        match self {
            Self::WlDataSource => ffi::WL_DATA_SOURCE_CANCELLED,
            Self::DataControl => ffi::EXT_DATA_CONTROL_SOURCE_V1_CANCELLED,
        }
    }
}

/// One immutable snapshot of compositor-owned clipboard data. Offers retain
/// this snapshot independently, so replacing the current selection cannot
/// invalidate an already-issued capability (unless explicitly revoked across
/// an Interaction Domain boundary).
#[derive(Clone)]
pub(crate) struct OwnedSelection {
    payloads: Arc<Vec<(String, Arc<[u8]>)>>,
}

impl OwnedSelection {
    pub(crate) fn payload(&self, mime_type: &str) -> Option<Arc<[u8]>> {
        self.payloads
            .iter()
            .find_map(|(mime, bytes)| (mime == mime_type).then(|| Arc::clone(bytes)))
    }
}

/// The active clipboard selection and its advertised MIME types. A selection
/// is owned either by a client's `wl_data_source` / data-control source, or
/// by immutable compositor payloads, and is advertised to the focused client
/// through `wl_data_offer` and to clipboard managers through
/// `ext_data_control_offer_v1`.
pub(crate) struct Selection {
    pub(crate) source: *mut ffi::wl_resource,
    /// Interface family of `source`; decides event opcodes. `WlDataSource`
    /// is the default so a null-source (compositor-owned) selection needs no
    /// special casing — nothing is ever posted to a null source.
    pub(crate) source_kind: SelectionSourceKind,
    pub(crate) mime_types: Vec<String>,
    /// Immutable compositor-owned payloads. Client-owned selections leave
    /// this unset and transfer through the source's `send` instead.
    pub(crate) owned: Option<OwnedSelection>,
}

impl Selection {
    pub(crate) fn client_owned(
        source: *mut ffi::wl_resource,
        source_kind: SelectionSourceKind,
        mime_types: Vec<String>,
    ) -> Self {
        Self {
            source,
            source_kind,
            mime_types,
            owned: None,
        }
    }

    /// Post `cancelled` to the owning source, marshalled for its actual
    /// interface. No-op for compositor-owned selections. Send marshalling
    /// lives with the offers (each carries its own `source_kind` copy),
    /// because an offer can outlive the selection it was built from.
    pub(crate) unsafe fn post_cancelled(&self) {
        unsafe {
            if self.source.is_null() {
                return;
            }
            ffi::wl_resource_post_event(self.source, self.source_kind.cancelled_opcode());
        }
    }
}

/// Centrally encapsulated per-seat clipboard state.
///
/// `selection` is private to `server::clipboard` so every mutation is forced
/// through [`replace_clipboard_selection`], guaranteeing symmetric
/// `wl_data_device` + `ext_data_control_v1` notification and proper
/// `cancelled` delivery.
#[derive(Default)]
pub(crate) struct SeatClipboard {
    selection: Option<Selection>,
    pub(crate) data_control_devices: Vec<*mut ffi::wl_resource>,
    pub(crate) data_control_offers: Vec<*mut ffi::wl_resource>,
}

impl SeatClipboard {
    pub(crate) fn selection(&self) -> Option<&Selection> {
        self.selection.as_ref()
    }
}

/// Errors installing compositor-owned clipboard data.
#[derive(Debug, PartialEq, Eq)]
pub enum ClipboardError {
    SeatUnavailable(SeatId),
    Empty,
    TooManyMimeTypes,
    InvalidMime(String),
    DuplicateMime(String),
    TooLarge,
}

impl std::fmt::Display for ClipboardError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SeatUnavailable(seat) => {
                write!(f, "seat {} is unknown, paused, or revoked", seat.0)
            }
            Self::Empty => f.write_str("clipboard data must contain at least one MIME payload"),
            Self::TooManyMimeTypes => f.write_str("clipboard data contains too many MIME payloads"),
            Self::InvalidMime(mime) => write!(f, "invalid clipboard MIME type {mime:?}"),
            Self::DuplicateMime(mime) => write!(f, "duplicate clipboard MIME type {mime:?}"),
            Self::TooLarge => {
                write!(
                    f,
                    "clipboard data exceeds the {MAX_OWNED_CLIPBOARD_BYTES}-byte limit"
                )
            }
        }
    }
}

impl std::error::Error for ClipboardError {}

/// Single authoritative mutation point for the active seat's clipboard
/// selection. Cancels any displaced client source and notifies both
/// `wl_data_device` and `ext_data_control_v1` symmetrically.
pub(crate) unsafe fn replace_clipboard_selection(
    state: *mut State,
    replacement: Option<Selection>,
) {
    unsafe {
        let replacement_source = replacement
            .as_ref()
            .map(|selection| selection.source)
            .unwrap_or(std::ptr::null_mut());
        if let Some(old) = std::mem::replace(&mut (*state).clipboard.selection, replacement)
            && old.source != replacement_source
        {
            old.post_cancelled();
        }
        crate::protocol::notify_selection_changed(state);
        // ext-data-control devices see the same change immediately; the two
        // protocol families are views of one per-seat selection.
        crate::protocol::notify_data_control_selection(state, (*state).active_seat);
    }
}

/// Centralized cleanup when any selection source (`wl_data_source` or
/// `ext_data_control_source_v1`) is destroyed on the active seat:
/// 1. Relinquishes the selection (notifying BOTH protocol families).
/// 2. Nulls back-pointers in all live offers of BOTH protocol families so late
///    `receive` requests fail closed instead of dereferencing freed memory.
pub(crate) unsafe fn handle_selection_source_destroyed(
    state: *mut State,
    resource: *mut ffi::wl_resource,
) {
    unsafe {
        if (*state)
            .clipboard
            .selection
            .as_ref()
            .is_some_and(|selection| selection.source == resource)
        {
            replace_clipboard_selection(state, None);
        }
        for offer in (*state)
            .data_offers
            .iter()
            .copied()
            .filter(|p| !p.is_null())
        {
            let offer_rec = ffi::wl_resource_get_user_data(offer) as *mut DataOfferRec;
            if !offer_rec.is_null() && (*offer_rec).source == resource {
                (*offer_rec).source = std::ptr::null_mut();
            }
        }
        for offer in (*state)
            .clipboard
            .data_control_offers
            .iter()
            .copied()
            .filter(|p| !p.is_null())
        {
            let offer_rec = ffi::wl_resource_get_user_data(offer) as *mut DataControlOfferRec;
            if !offer_rec.is_null() && (*offer_rec).source == resource {
                (*offer_rec).source = std::ptr::null_mut();
            }
        }
    }
}

/// Centralized `receive` transfer dispatcher shared by `wl_data_offer` and
/// `ext_data_control_offer_v1`. Always takes ownership of `fd` (either passing
/// it to the non-blocking compositor writer or closing it).
pub(crate) unsafe fn dispatch_offer_receive(
    owned: Option<&OwnedSelection>,
    source: *mut ffi::wl_resource,
    source_kind: SelectionSourceKind,
    mime_type: *const c_char,
    fd: i32,
) {
    unsafe {
        if let Some(owned) = owned {
            let mime = if mime_type.is_null() {
                None
            } else {
                CStr::from_ptr(mime_type).to_str().ok()
            };
            if let Some(bytes) = mime.and_then(|mime| owned.payload(mime)) {
                queue_owned_clipboard_write(fd, bytes);
            } else if fd >= 0 {
                libc_close(fd);
            }
            return;
        }
        if source.is_null() {
            if fd >= 0 {
                libc_close(fd);
            }
            return;
        }
        // Marshal `send` for the interface the source actually is: a
        // data-control source's send event has a different opcode than
        // wl_data_source's, and posting the wrong one desynchronises the
        // client's protocol stream.
        ffi::wl_resource_post_event(source, source_kind.send_opcode(), mime_type, fd);
        // The source owns writing to fd; close our copy.
        if fd >= 0 {
            libc_close(fd);
        }
    }
}

/// Revoke all clipboard offers belonging to `client` on `runtime` before the
/// client migrates across an Interaction Domain / seat boundary. Clears both
/// client-source back-pointers AND compositor-owned payload snapshots so no
/// previously issued offer can leak data across the boundary.
pub(crate) unsafe fn revoke_client_clipboard_offers(
    runtime: &mut SeatRuntime,
    client: *mut ffi::wl_client,
) {
    unsafe {
        for device in runtime.data_devices.iter().copied().filter(|resource| {
            !resource.is_null() && ffi::wl_resource_get_client(*resource) == client
        }) {
            ffi::wl_resource_post_event(
                device,
                ffi::WL_DATA_DEVICE_SELECTION,
                std::ptr::null_mut::<ffi::wl_resource>(),
            );
        }
        for offer in runtime.data_offers.iter().copied().filter(|resource| {
            !resource.is_null() && ffi::wl_resource_get_client(*resource) == client
        }) {
            let record = ffi::wl_resource_get_user_data(offer) as *mut DataOfferRec;
            if !record.is_null() {
                (*record).source = std::ptr::null_mut();
                (*record).owned = None;
            }
        }
        for device in runtime
            .clipboard
            .data_control_devices
            .iter()
            .copied()
            .filter(|resource| {
                !resource.is_null() && ffi::wl_resource_get_client(*resource) == client
            })
        {
            ffi::wl_resource_post_event(
                device,
                ffi::EXT_DATA_CONTROL_DEVICE_V1_SELECTION,
                std::ptr::null_mut::<ffi::wl_resource>(),
            );
        }
        for offer in runtime
            .clipboard
            .data_control_offers
            .iter()
            .copied()
            .filter(|resource| {
                !resource.is_null() && ffi::wl_resource_get_client(*resource) == client
            })
        {
            let record = ffi::wl_resource_get_user_data(offer) as *mut DataControlOfferRec;
            if !record.is_null() {
                (*record).source = std::ptr::null_mut();
                (*record).owned = None;
            }
        }
    }
}

/// Retarget all migrated/restored `ext_data_control_device_v1` records for
/// `client` on `runtime` to `seat` so subsequent `set_selection` requests
/// address the seat that now owns the device.
pub(crate) unsafe fn reseat_client_data_control_devices(
    runtime: &SeatRuntime,
    client: *mut ffi::wl_client,
    seat: SeatId,
) {
    unsafe {
        for resource in runtime.clipboard.data_control_devices.iter().copied() {
            if !resource.is_null() && ffi::wl_resource_get_client(resource) == client {
                crate::protocol::reseat_data_control_device(resource, seat);
            }
        }
    }
}

impl Server {
    /// Replace one seat's clipboard with immutable compositor-owned data.
    ///
    /// The selection is visible only to the focused client on `seat`; it is
    /// never copied into another Interaction Domain. Payload transfer happens off the
    /// compositor thread and remains valid after the caller drops its bytes.
    pub fn set_clipboard_data(
        &mut self,
        seat: SeatId,
        payloads: Vec<(String, Vec<u8>)>,
    ) -> Result<(), ClipboardError> {
        install_owned_clipboard(self.state.as_mut(), seat, payloads)
    }

    /// Arc-preserving variant for large compositor-produced payloads such as
    /// screenshots. The capture worker and the clipboard selection can share
    /// one immutable PNG allocation while the worker finishes the independent
    /// atomic disk write.
    pub fn set_clipboard_data_shared(
        &mut self,
        seat: SeatId,
        payloads: Vec<(String, Arc<[u8]>)>,
    ) -> Result<(), ClipboardError> {
        install_owned_clipboard_shared(self.state.as_mut(), seat, payloads)
    }
}

fn install_owned_clipboard(
    state: &mut State,
    seat: SeatId,
    payloads: Vec<(String, Vec<u8>)>,
) -> Result<(), ClipboardError> {
    install_owned_clipboard_shared(
        state,
        seat,
        payloads
            .into_iter()
            .map(|(mime, bytes)| (mime, Arc::from(bytes)))
            .collect(),
    )
}

fn install_owned_clipboard_shared(
    state: &mut State,
    seat: SeatId,
    payloads: Vec<(String, Arc<[u8]>)>,
) -> Result<(), ClipboardError> {
    let selection = build_owned_selection_shared(payloads)?;
    let Some(_guard) = ActiveSeatGuard::enter(state, seat) else {
        return Err(ClipboardError::SeatUnavailable(seat));
    };
    unsafe { replace_clipboard_selection(state, Some(selection)) };
    Ok(())
}

#[cfg(test)]
fn build_owned_selection(payloads: Vec<(String, Vec<u8>)>) -> Result<Selection, ClipboardError> {
    build_owned_selection_shared(
        payloads
            .into_iter()
            .map(|(mime, bytes)| (mime, Arc::from(bytes)))
            .collect(),
    )
}

fn build_owned_selection_shared(
    payloads: Vec<(String, Arc<[u8]>)>,
) -> Result<Selection, ClipboardError> {
    if payloads.is_empty() {
        return Err(ClipboardError::Empty);
    }
    if payloads.len() > MAX_OWNED_CLIPBOARD_MIME_TYPES {
        return Err(ClipboardError::TooManyMimeTypes);
    }

    let mut total = 0usize;
    let mut mime_types = Vec::with_capacity(payloads.len());
    let mut owned = Vec::with_capacity(payloads.len());
    for (mime, bytes) in payloads {
        if mime.is_empty()
            || mime.len() > MAX_CLIPBOARD_MIME_LEN
            || mime.as_bytes().contains(&0)
            || !mime.contains('/')
        {
            return Err(ClipboardError::InvalidMime(mime));
        }
        if mime_types.iter().any(|existing| existing == &mime) {
            return Err(ClipboardError::DuplicateMime(mime));
        }
        total = total
            .checked_add(bytes.len())
            .ok_or(ClipboardError::TooLarge)?;
        if total > MAX_OWNED_CLIPBOARD_BYTES {
            return Err(ClipboardError::TooLarge);
        }
        mime_types.push(mime.clone());
        owned.push((mime, bytes));
    }

    Ok(Selection {
        source: std::ptr::null_mut(),
        // Irrelevant for a compositor-owned selection (nothing is ever
        // posted to a null source), but set explicitly for clarity.
        source_kind: SelectionSourceKind::WlDataSource,
        mime_types,
        owned: Some(OwnedSelection {
            payloads: Arc::new(owned),
        }),
    })
}

struct ClipboardWriteJob {
    fd: i32,
    bytes: Arc<[u8]>,
}

struct ActiveTransfer {
    fd: i32,
    bytes: Arc<[u8]>,
    offset: usize,
    deadline: Instant,
}

impl Drop for ActiveTransfer {
    fn drop(&mut self) {
        if self.fd >= 0 {
            unsafe { libc_close(self.fd) };
            self.fd = -1;
        }
    }
}

enum StepOutcome {
    Complete,
    Pending,
    Failed,
}

fn set_nonblocking(fd: i32) -> bool {
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags < 0 {
            return false;
        }
        libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) == 0
    }
}

/// Write as many bytes as the pipe currently accepts without blocking.
fn try_advance_transfer(transfer: &mut ActiveTransfer) -> StepOutcome {
    while transfer.offset < transfer.bytes.len() {
        let remaining = &transfer.bytes[transfer.offset..];
        let written = unsafe {
            libc::write(
                transfer.fd,
                remaining.as_ptr().cast::<c_void>(),
                remaining.len(),
            )
        };
        if written > 0 {
            transfer.offset += written as usize;
            continue;
        }
        if written == 0 {
            return StepOutcome::Failed;
        }
        let err = std::io::Error::last_os_error();
        match err.kind() {
            std::io::ErrorKind::Interrupted => continue,
            std::io::ErrorKind::WouldBlock => return StepOutcome::Pending,
            _ => {
                log::debug!("clipboard transfer failed: {err}");
                return StepOutcome::Failed;
            }
        }
    }
    StepOutcome::Complete
}

/// Multiplex non-blocking clipboard pipe writes with per-transfer deadlines so
/// one stalled receiver can never head-of-line block other paste recipients.
fn run_transfer_loop(
    rx: std::sync::mpsc::Receiver<ClipboardWriteJob>,
    wake_fd: i32,
    timeout: Duration,
) {
    let mut active: Vec<ActiveTransfer> = Vec::new();
    let mut disconnected = false;

    let adopt_job = |job: ClipboardWriteJob, active: &mut Vec<ActiveTransfer>| {
        if !set_nonblocking(job.fd) {
            unsafe { libc_close(job.fd) };
            return;
        }
        let mut transfer = ActiveTransfer {
            fd: job.fd,
            bytes: job.bytes,
            offset: 0,
            deadline: Instant::now() + timeout,
        };
        if matches!(try_advance_transfer(&mut transfer), StepOutcome::Pending) {
            active.push(transfer);
        }
        // Complete or Failed drops `transfer` immediately, closing its fd.
    };

    loop {
        while !disconnected && active.len() < MAX_CONCURRENT_TRANSFERS {
            match rx.try_recv() {
                Ok(job) => adopt_job(job, &mut active),
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }

        if active.is_empty() {
            if disconnected {
                break;
            }
            match rx.recv() {
                Ok(job) => {
                    drain_eventfd(wake_fd);
                    adopt_job(job, &mut active);
                    continue;
                }
                Err(_) => break,
            }
        }

        let now = Instant::now();
        let next_deadline = active
            .iter()
            .map(|transfer| transfer.deadline)
            .min()
            .unwrap_or(now);
        // Round sub-millisecond remaining durations up to 1ms so `poll` does
        // not busy-spin right before a deadline expires.
        let remaining = next_deadline.saturating_duration_since(now);
        let timeout_ms = if remaining.is_zero() {
            0
        } else {
            ((remaining.as_nanos().saturating_add(999_999)) / 1_000_000).min(i32::MAX as u128)
                as i32
        };

        let listen_wake = !disconnected && active.len() < MAX_CONCURRENT_TRANSFERS && wake_fd >= 0;
        let mut pollfds = Vec::with_capacity(active.len() + usize::from(listen_wake));
        if listen_wake {
            pollfds.push(libc::pollfd {
                fd: wake_fd,
                events: libc::POLLIN,
                revents: 0,
            });
        }
        for transfer in &active {
            pollfds.push(libc::pollfd {
                fd: transfer.fd,
                events: libc::POLLOUT,
                revents: 0,
            });
        }

        let ready = unsafe {
            libc::poll(
                pollfds.as_mut_ptr(),
                pollfds.len() as libc::nfds_t,
                timeout_ms,
            )
        };
        if ready < 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            log::warn!("clipboard transfer poll failed: {err}");
            active.clear();
            continue;
        }

        let transfer_offset = usize::from(listen_wake);
        if listen_wake && (pollfds[0].revents & libc::POLLIN != 0) {
            drain_eventfd(wake_fd);
        }

        let now = Instant::now();
        let mut idx = 0usize;
        while idx < active.len() {
            let revents = pollfds[transfer_offset + idx].revents;
            let remove = if revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                true
            } else if revents & libc::POLLOUT != 0 {
                match try_advance_transfer(&mut active[idx]) {
                    StepOutcome::Complete | StepOutcome::Failed => true,
                    StepOutcome::Pending => {
                        if now >= active[idx].deadline {
                            log::debug!("clipboard transfer timed out after {timeout:?}");
                            true
                        } else {
                            false
                        }
                    }
                }
            } else if now >= active[idx].deadline {
                log::debug!("clipboard transfer timed out after {timeout:?}");
                true
            } else {
                false
            };
            if remove {
                active.swap_remove(idx);
                pollfds.swap_remove(transfer_offset + idx);
            } else {
                idx += 1;
            }
        }
    }

    if wake_fd >= 0 {
        unsafe { libc_close(wake_fd) };
    }
}

fn drain_eventfd(fd: i32) {
    if fd < 0 {
        return;
    }
    let mut counter: u64 = 0;
    let _ = unsafe {
        libc::read(
            fd,
            (&mut counter as *mut u64).cast::<c_void>(),
            std::mem::size_of::<u64>(),
        )
    };
}

fn signal_eventfd(fd: i32) {
    if fd < 0 {
        return;
    }
    let inc: u64 = 1;
    let _ = unsafe {
        libc::write(
            fd,
            (&inc as *const u64).cast::<c_void>(),
            std::mem::size_of::<u64>(),
        )
    };
}

struct ReadyWriter {
    tx: std::sync::mpsc::SyncSender<ClipboardWriteJob>,
    wake_fd: i32,
}

enum ClipboardWriter {
    Ready(ReadyWriter),
    Unavailable,
}

fn spawn_transfer_worker(timeout: Duration) -> ClipboardWriter {
    let wake_fd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
    if wake_fd < 0 {
        log::error!(
            "could not create clipboard transfer eventfd: {}",
            std::io::Error::last_os_error()
        );
        return ClipboardWriter::Unavailable;
    }
    let (tx, rx) = std::sync::mpsc::sync_channel::<ClipboardWriteJob>(CLIPBOARD_WRITE_QUEUE_DEPTH);
    match std::thread::Builder::new()
        .name("tessera-clipboard".into())
        .spawn(move || {
            // This worker is lazily spawned from the Wayland dispatch
            // thread, which may already run under SCHED_FIFO. Demote to
            // SCHED_OTHER so pipe writes never compete at RT.
            #[cfg(target_os = "linux")]
            {
                let param = libc::sched_param { sched_priority: 0 };
                let _ = unsafe { libc::sched_setscheduler(0, libc::SCHED_OTHER, &param) };
            }
            run_transfer_loop(rx, wake_fd, timeout);
        }) {
        Ok(_) => ClipboardWriter::Ready(ReadyWriter { tx, wake_fd }),
        Err(error) => {
            unsafe { libc_close(wake_fd) };
            log::error!("could not start clipboard transfer worker: {error}");
            ClipboardWriter::Unavailable
        }
    }
}

fn clipboard_writer() -> &'static ClipboardWriter {
    static WRITER: std::sync::OnceLock<ClipboardWriter> = std::sync::OnceLock::new();
    WRITER.get_or_init(|| spawn_transfer_worker(CLIPBOARD_WRITE_TIMEOUT))
}

/// Transfer a compositor-owned offer without blocking the Wayland dispatch
/// thread on pipe backpressure. The queue and concurrent transfer count are
/// deliberately bounded, and every transfer carries a hard deadline so a
/// stalled client cannot block other paste recipients.
pub(crate) fn queue_owned_clipboard_write(fd: i32, bytes: Arc<[u8]>) {
    if fd < 0 {
        return;
    }
    let job = ClipboardWriteJob { fd, bytes };
    let rejected = match clipboard_writer() {
        ClipboardWriter::Ready(writer) => match writer.tx.try_send(job) {
            Ok(()) => {
                signal_eventfd(writer.wake_fd);
                return;
            }
            Err(std::sync::mpsc::TrySendError::Full(job))
            | Err(std::sync::mpsc::TrySendError::Disconnected(job)) => job,
        },
        ClipboardWriter::Unavailable => job,
    };
    unsafe { libc_close(rejected.fd) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owned_clipboard_validates_mime_types() {
        assert_eq!(
            build_owned_selection(Vec::new()).err().unwrap(),
            ClipboardError::Empty
        );
        assert!(matches!(
            build_owned_selection(vec![("png".into(), vec![1])]),
            Err(ClipboardError::InvalidMime(_))
        ));
        assert!(matches!(
            build_owned_selection(vec![
                ("image/png".into(), vec![1]),
                ("image/png".into(), vec![2]),
            ]),
            Err(ClipboardError::DuplicateMime(_))
        ));
    }

    #[test]
    fn shared_clipboard_keeps_the_original_payload_allocation() {
        let png: Arc<[u8]> = Arc::from(&b"png-bytes"[..]);
        let selection =
            build_owned_selection_shared(vec![("image/png".into(), Arc::clone(&png))]).unwrap();
        let installed = selection
            .owned
            .as_ref()
            .unwrap()
            .payload("image/png")
            .unwrap();
        assert!(Arc::ptr_eq(&png, &installed));
    }

    #[test]
    fn owned_clipboard_is_scoped_to_the_requested_seat() {
        let mut state = State::new(std::ptr::null_mut());
        let agent = state
            .authority
            .create_agent_interaction_domain("clipboard-agent", SeatCapabilities::POINTER_KEYBOARD);
        state.insert_extra_seat(
            agent.seat,
            Box::new(SeatRuntime::new(
                agent.seat,
                agent.interaction_domain,
                agent.principal,
                SeatCapabilities::POINTER_KEYBOARD,
            )),
        );

        install_owned_clipboard(
            &mut state,
            HUMAN_SEAT,
            vec![("image/png".into(), vec![1, 2, 3])],
        )
        .unwrap();
        assert!(
            state
                .seat_runtime(HUMAN_SEAT)
                .unwrap()
                .clipboard
                .selection()
                .is_some()
        );
        assert!(
            state
                .seat_runtime(agent.seat)
                .unwrap()
                .clipboard
                .selection()
                .is_none()
        );

        install_owned_clipboard(
            &mut state,
            agent.seat,
            vec![("text/plain".into(), b"agent".to_vec())],
        )
        .unwrap();
        let human = state
            .seat_runtime(HUMAN_SEAT)
            .unwrap()
            .clipboard
            .selection()
            .unwrap()
            .owned
            .as_ref()
            .unwrap();
        let agent_owned = state
            .seat_runtime(agent.seat)
            .unwrap()
            .clipboard
            .selection()
            .unwrap()
            .owned
            .as_ref()
            .unwrap();
        assert_eq!(&*human.payload("image/png").unwrap(), &[1, 2, 3]);
        assert_eq!(&*agent_owned.payload("text/plain").unwrap(), b"agent");
    }

    #[test]
    fn owned_clipboard_transfer_writes_and_closes_the_destination_fd() {
        use std::io::Read;
        use std::os::fd::IntoRawFd;

        let (reader, writer) = std::os::unix::net::UnixStream::pair().unwrap();
        queue_owned_clipboard_write(writer.into_raw_fd(), Arc::from(&b"png"[..]));
        let mut received = Vec::new();
        (&reader).read_to_end(&mut received).unwrap();
        assert_eq!(received, b"png");
    }

    #[test]
    fn stalled_receiver_does_not_block_concurrent_clipboard_transfer() {
        use std::io::Read;
        use std::os::fd::IntoRawFd;

        let writer = match spawn_transfer_worker(Duration::from_millis(80)) {
            ClipboardWriter::Ready(writer) => writer,
            ClipboardWriter::Unavailable => panic!("worker failed to spawn"),
        };

        // Create a pipe whose read end is kept open without reading, and send a
        // payload larger than the kernel pipe buffer so the write must block.
        let mut stalled_fds = [0i32; 2];
        assert_eq!(
            unsafe { libc::pipe2(stalled_fds.as_mut_ptr(), libc::O_CLOEXEC) },
            0
        );
        let stalled_read = stalled_fds[0];
        let stalled_write = stalled_fds[1];
        let large_payload: Arc<[u8]> = Arc::from(vec![b'A'; 512 * 1024]);
        writer
            .tx
            .try_send(ClipboardWriteJob {
                fd: stalled_write,
                bytes: large_payload,
            })
            .unwrap();
        signal_eventfd(writer.wake_fd);

        // Immediately enqueue a second transfer on an independent pair; it must
        // complete quickly without waiting for the stalled receiver's timeout.
        let (fast_reader, fast_writer) = std::os::unix::net::UnixStream::pair().unwrap();
        let started = Instant::now();
        writer
            .tx
            .try_send(ClipboardWriteJob {
                fd: fast_writer.into_raw_fd(),
                bytes: Arc::from(&b"fast-paste"[..]),
            })
            .unwrap();
        signal_eventfd(writer.wake_fd);

        let mut received = Vec::new();
        (&fast_reader).read_to_end(&mut received).unwrap();
        assert_eq!(received, b"fast-paste");
        assert!(
            started.elapsed() < Duration::from_millis(50),
            "fast transfer was head-of-line blocked by stalled receiver: {:?}",
            started.elapsed()
        );

        // Let the stalled transfer exceed its 80ms deadline before draining; the
        // worker must close its write end so draining hits EOF short of 512 KiB.
        std::thread::sleep(Duration::from_millis(140));
        let mut drained = Vec::new();
        let mut stalled_file = unsafe { std::fs::File::from_raw_fd(stalled_read) };
        stalled_file.read_to_end(&mut drained).unwrap();
        assert!(
            drained.len() < 512 * 1024,
            "stalled transfer should have timed out before delivering full payload"
        );
    }
}
