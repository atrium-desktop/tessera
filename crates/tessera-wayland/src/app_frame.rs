//! Opt-in application pacing events, correlated with a client's Wayland object IDs.

use crate::{SurfaceRec, ffi, surface_root_toplevel};
use std::fmt;

pub(crate) const TARGET: &str = "tessera::app_frame";

/// Call only for a live Wayland surface while dispatch or presentation owns the
/// surface tree. Popup and subsurface events belong to the root application.
pub(crate) unsafe fn event(surface: *mut SurfaceRec, now_ns: u64, detail: fmt::Arguments<'_>) {
    // SAFETY: the caller holds the live surface tree for this synchronous log.
    unsafe {
        let Some(root) = surface_root_toplevel(surface).as_ref() else {
            return;
        };
        let rec = &*surface;
        log::trace!(
            target: TARGET,
            "mono_ns={now_ns} window={} app={:?} surface={} generation={} {detail}",
            root.window.id.0,
            root.window.app_id.as_deref().unwrap_or(""),
            ffi::wl_resource_get_id(rec.resource),
            rec.generation,
        );
    }
}

/// Record the Wayland feedback IDs on the commit they describe, before the
/// buffer path moves them to the ready or fence-staged queue.
pub(crate) unsafe fn commit(
    surface: *mut SurfaceRec,
    buffer_set: bool,
    buffer: *mut ffi::wl_resource,
) {
    let attachment = match (buffer_set, buffer.is_null()) {
        (false, _) => "unchanged",
        (true, true) => "detached",
        (true, false) => "buffer",
    };
    // SAFETY: pending objects belong to this live surface until applied or destroyed.
    unsafe {
        let feedback = &(*surface).pending_presentation_feedback;
        let ids = FeedbackIds(feedback);
        event(
            surface,
            crate::monotonic_ns(),
            format_args!("event=commit attachment={attachment} feedback_ids={ids:?}"),
        );
    }
}

pub(crate) unsafe fn promoted(surface: *mut SurfaceRec, now_ns: u64, held_ns: u64, ready: bool) {
    unsafe {
        // now_ns can be shared across a batch of surfaces. Sample this latch
        // separately before the diagnostic ioctl.
        let latched_ns = crate::monotonic_ns();
        // The promoted buffer retains its owned sync_file until it is retired.
        // Inspect only an already resolved fd. Tracing must never export a point.
        let fd = (*surface).dmabuf.as_ref().and_then(|buffer| {
            let fd = buffer.acquire_fence.get();
            (fd >= 0).then(|| std::os::fd::BorrowedFd::borrow_raw(fd))
        });
        let signal = tessera_telemetry::fence::sync_file_signal_time(fd);
        let ids = FeedbackIds(&(*surface).presentation_feedback);
        event(
            surface,
            now_ns,
            format_args!(
                "event=promote held_ns={held_ns} acquire_ready={ready} feedback_ids={ids:?} latched_ns={latched_ns} acquire_signal_mono_us={:?} acquire_status={signal}",
                signal.micros()
            ),
        );
    }
}

pub(crate) unsafe fn staged(surface: *mut SurfaceRec, now_ns: u64, slot: &'static str) {
    unsafe {
        event(surface, now_ns, format_args!("event=stage slot={slot}"));
    }
}

pub(crate) unsafe fn superseded(
    surface: *mut SurfaceRec,
    now_ns: u64,
    slot: &'static str,
    fence_transferred: bool,
) {
    unsafe {
        event(
            surface,
            now_ns,
            format_args!("event=supersede slot={slot} fence_transferred={fence_transferred}"),
        );
    }
}

struct FeedbackIds<'a>(&'a [*mut ffi::wl_resource]);

impl fmt::Debug for FeedbackIds<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // SAFETY: commit borrows the live pending queue for the duration of this log.
        f.debug_list()
            .entries(
                self.0
                    .iter()
                    .filter(|fb| !fb.is_null())
                    .map(|fb| unsafe { ffi::wl_resource_get_id(*fb) }),
            )
            .finish()
    }
}
