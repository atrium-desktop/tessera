//! Shell operations that can overlap another client's output deadline.

fn monotonic_ns() -> Option<u64> {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: clock_gettime writes one timespec into the supplied storage.
    (unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut time) } == 0)
        .then(|| time.tv_sec as u64 * 1_000_000_000 + time.tv_nsec as u64)
}

pub(crate) fn measure<T>(stage: &str, run: impl FnOnce() -> T) -> T {
    if !log::log_enabled!(target: "tessera::shell_frame", log::Level::Trace) {
        return run();
    }
    let start = monotonic_ns();
    let result = run();
    if let (Some(start), Some(end)) = (start, monotonic_ns()) {
        log::trace!(target: "tessera::shell_frame",
            "kind=span pid={} stage={stage} start_ns={start} end_ns={end}", std::process::id());
    }
    result
}
