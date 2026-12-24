//! Non-blocking Linux sync_file timestamps for opt-in acquisition and scanout traces.
use std::os::fd::{AsRawFd, BorrowedFd};

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct SyncFenceInfo {
    obj_name: [u8; 32],
    driver_name: [u8; 32],
    status: i32,
    flags: u32,
    timestamp_ns: u64,
}

#[repr(C)]
#[derive(Default)]
struct SyncFileInfo {
    name: [u8; 32],
    status: i32,
    flags: u32,
    num_fences: u32,
    pad: u32,
    sync_fence_info: u64,
}

const SYNC_IOC_FILE_INFO: libc::c_ulong = 0xC038_3E04;
const _: () = assert!(std::mem::size_of::<SyncFileInfo>() == 56);
const _: () = assert!(std::mem::size_of::<SyncFenceInfo>() == 80);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FenceSignalTime {
    Signaled(u64),
    NoFence,
    Pending,
    FenceError(i32),
    QueryFailed(i32),
    Empty,
    TooManyFences(u32),
    MissingTimestamp,
}

impl FenceSignalTime {
    pub fn micros(self) -> Option<u64> {
        match self {
            Self::Signaled(us) => Some(us),
            _ => None,
        }
    }

    fn incomplete(status: i32) -> Option<Self> {
        match status {
            1 => None,
            0 => Some(Self::Pending),
            other => Some(Self::FenceError(other)),
        }
    }

    fn query_failed() -> Self {
        Self::QueryFailed(std::io::Error::last_os_error().raw_os_error().unwrap_or(0))
    }
}

impl std::fmt::Display for FenceSignalTime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Signaled(_) => f.write_str("signaled"),
            Self::NoFence => f.write_str("no_fence"),
            Self::Pending => f.write_str("pending"),
            Self::FenceError(status) => write!(f, "fence_error({status})"),
            Self::QueryFailed(errno) => write!(f, "ioctl_error({errno})"),
            Self::Empty => f.write_str("empty"),
            Self::TooManyFences(count) => write!(f, "too_many_fences({count})"),
            Self::MissingTimestamp => f.write_str("missing_timestamp"),
        }
    }
}

fn last_fence_signal(fences: &[SyncFenceInfo]) -> FenceSignalTime {
    if fences.is_empty() {
        return FenceSignalTime::Empty;
    }
    let mut last = 0;
    for fence in fences {
        if let Some(state) = FenceSignalTime::incomplete(fence.status) {
            return state;
        }
        if fence.timestamp_ns == 0 {
            return FenceSignalTime::MissingTimestamp;
        }
        last = last.max(fence.timestamp_ns);
    }
    FenceSignalTime::Signaled(last / 1_000)
}

/// Read the latest signal time across all constituent fences, without waiting.
pub fn sync_file_signal_time(fd: Option<BorrowedFd<'_>>) -> FenceSignalTime {
    let Some(fd) = fd else {
        return FenceSignalTime::NoFence;
    };
    let mut info = SyncFileInfo::default();
    // SAFETY: writable UAPI header; a zero fence count requests the header only.
    if unsafe { libc::ioctl(fd.as_raw_fd(), SYNC_IOC_FILE_INFO, &mut info) } != 0 {
        return FenceSignalTime::query_failed();
    }
    if let Some(state) = FenceSignalTime::incomplete(info.status) {
        return state;
    }
    if info.num_fences == 0 {
        return FenceSignalTime::Empty;
    }
    // Sync files normally have a single entry. Bound the trace's stack
    // storage even if a driver hands us a much larger merged fence.
    let mut fences = [SyncFenceInfo::default(); 8];
    if info.num_fences as usize > fences.len() {
        return FenceSignalTime::TooManyFences(info.num_fences);
    }
    info.sync_fence_info = fences.as_mut_ptr() as usize as u64;
    // SAFETY: the array lives through the ioctl and can hold the advertised count.
    if unsafe { libc::ioctl(fd.as_raw_fd(), SYNC_IOC_FILE_INFO, &mut info) } != 0 {
        return FenceSignalTime::query_failed();
    }
    if let Some(state) = FenceSignalTime::incomplete(info.status) {
        return state;
    }
    match fences.get(..info.num_fences as usize) {
        Some(entries) => last_fence_signal(entries),
        None => FenceSignalTime::TooManyFences(info.num_fences),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readiness_requires_every_fence_to_have_a_signal_time() {
        let entry = |status, timestamp_ns| SyncFenceInfo {
            status,
            timestamp_ns,
            ..Default::default()
        };
        let ready = entry(1, 3800);
        assert_eq!(last_fence_signal(&[]), FenceSignalTime::Empty);
        assert_eq!(
            last_fence_signal(&[ready, entry(1, 1600)]).micros(),
            Some(3)
        );
        assert_eq!(
            last_fence_signal(&[ready, entry(1, 0)]),
            FenceSignalTime::MissingTimestamp
        );
        assert_eq!(
            last_fence_signal(&[ready, entry(0, 0)]),
            FenceSignalTime::Pending
        );
        assert_eq!(
            last_fence_signal(&[ready, entry(-libc::EIO, 8500)]),
            FenceSignalTime::FenceError(-libc::EIO)
        );
    }
}
