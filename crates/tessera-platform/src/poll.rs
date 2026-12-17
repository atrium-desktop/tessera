//! Frame deadlines shared by DRM and the nested Wayland backend.
use std::{io, time::Instant};

fn remaining(deadline: Option<Instant>, now: Instant) -> Option<libc::timespec> {
    let duration = deadline?.saturating_duration_since(now);
    Some(libc::timespec {
        tv_sec: duration.as_secs().try_into().unwrap_or(libc::time_t::MAX),
        tv_nsec: duration.subsec_nanos().into(),
    })
}

/// Preserve fractional milliseconds and charge fd setup and interrupted
/// waits against the same deadline. None waits for an event indefinitely.
pub(crate) fn poll_until(fds: &mut [libc::pollfd], deadline: Option<Instant>) -> io::Result<usize> {
    let timeout = remaining(deadline, Instant::now());
    // SAFETY: both the writable slice and optional timeout live through ppoll.
    // A null signal mask leaves the caller's signal handling unchanged.
    let result = unsafe {
        libc::ppoll(
            fds.as_mut_ptr(),
            fds.len() as _,
            timeout
                .as_ref()
                .map_or(std::ptr::null(), std::ptr::from_ref),
            std::ptr::null(),
        )
    };
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(result as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn deadlines_preserve_submillisecond_precision() {
        let now = Instant::now();
        assert!(remaining(None, now).is_none());
        for ns in [0, 1, 999_999, 8_333_333, 1_000_123_456] {
            let delta = Duration::from_nanos(ns);
            let timeout = remaining(Some(now + delta), now).unwrap();
            assert_eq!(timeout.tv_sec as u64, delta.as_secs());
            assert_eq!(timeout.tv_nsec as u32, delta.subsec_nanos());
        }
        let expired = remaining(Some(now), now + Duration::from_nanos(1)).unwrap();
        assert_eq!((expired.tv_sec, expired.tv_nsec), (0, 0));
        assert_eq!(poll_until(&mut [], Some(now)).unwrap(), 0);
    }
}
