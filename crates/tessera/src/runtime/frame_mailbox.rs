//! Bounded ingress from IPC connection threads into the compositor loop.
use std::{
    os::fd::OwnedFd,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use super::capture::signal_completion;

/// Separate mailboxes preserve service between unrelated request classes.
/// At most this many requests of one class are applied per loop pass.
pub(super) const PER_ITERATION: usize = 8;
const CAPACITY: usize = 32;

pub(super) const FRAME_REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

/// The IPC thread and frame owner arbitrate cancellation and admission once.
/// A timeout before admission guarantees that the mutation will not execute.
pub(super) struct MutationReply<T> {
    deadline: Instant,
    decided: Arc<AtomicBool>,
    tx: mpsc::Sender<Result<T, String>>,
}

pub(super) struct MutationReceipt<T> {
    deadline: Instant,
    decided: Arc<AtomicBool>,
    rx: mpsc::Receiver<Result<T, String>>,
}

pub(super) fn mutation_receipt<T>(deadline: Instant) -> (MutationReply<T>, MutationReceipt<T>) {
    let (tx, rx) = mpsc::channel();
    let decided = Arc::new(AtomicBool::new(false));
    (
        MutationReply {
            deadline,
            decided: Arc::clone(&decided),
            tx,
        },
        MutationReceipt {
            deadline,
            decided,
            rx,
        },
    )
}

impl<T> MutationReply<T> {
    pub(super) fn expired(&self) -> bool {
        Instant::now() >= self.deadline
    }

    pub(super) fn admit(&self) -> bool {
        !self.expired() && !self.decided.swap(true, Ordering::AcqRel) && !self.expired()
    }

    pub(super) fn send(self, result: Result<T, String>) {
        let _ = self.tx.send(result);
    }
}

impl<T> MutationReceipt<T> {
    pub(super) fn wait(self, operation: &str) -> Result<T, String> {
        match self
            .rx
            .recv_timeout(self.deadline.saturating_duration_since(Instant::now()))
        {
            Ok(result) => result,
            Err(mpsc::RecvTimeoutError::Disconnected) if !self.decided.load(Ordering::Acquire) => {
                Err(format!(
                    "{operation}: compositor disconnected before admission"
                ))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(outcome_unknown(operation)),
            Err(mpsc::RecvTimeoutError::Timeout) => self.resolve_admission_timeout(operation),
        }
    }

    fn resolve_admission_timeout(self, operation: &str) -> Result<T, String> {
        if !self.decided.swap(true, Ordering::AcqRel) {
            return Err(format!("{operation} timed out before execution"));
        }
        // Admission already won. A second bounded wait only applies on the
        // IPC thread and can return an authoritative result.
        self.rx
            .recv_timeout(Duration::from_secs(30))
            .map_err(|_| outcome_unknown(operation))?
    }
}

fn outcome_unknown(operation: &str) -> String {
    format!("{operation} was admitted, but its outcome could not be confirmed")
}

pub(super) struct FrameSender<T> {
    tx: mpsc::SyncSender<T>,
    wake: Arc<OwnedFd>,
}

pub(super) struct FrameInbox<T> {
    rx: mpsc::Receiver<T>,
    wake: Arc<OwnedFd>,
}

pub(super) fn frame_mailbox<T>(wake: Arc<OwnedFd>) -> (FrameSender<T>, FrameInbox<T>) {
    let (tx, rx) = mpsc::sync_channel(CAPACITY);
    (
        FrameSender {
            tx,
            wake: Arc::clone(&wake),
        },
        FrameInbox { rx, wake },
    )
}

impl<T> FrameSender<T> {
    pub(super) fn submit(&self, request: T) -> Result<(), String> {
        self.tx.try_send(request).map_err(|error| match error {
            mpsc::TrySendError::Full(_) => "compositor request queue is full".to_owned(),
            mpsc::TrySendError::Disconnected(_) => "compositor is shutting down".to_owned(),
        })?;
        signal_completion(&self.wake);
        Ok(())
    }
    /// Reliable delivery for cleanup callbacks on IPC reader/writer threads.
    /// Backpressure can block that peer while the frame owner drains its
    /// finite budget. It must never be called from the compositor loop.
    pub(super) fn deliver_cleanup(&self, request: T) {
        signal_completion(&self.wake);
        if self.tx.send(request).is_ok() {
            signal_completion(&self.wake);
        }
    }
}

impl<T> FrameInbox<T> {
    /// Apply one cleanup batch. A full batch leaves actions gated until
    /// a later iteration observes the cleanup channel empty.
    pub(super) fn drain_cleanup(&self, mut apply: impl FnMut(T)) -> bool {
        for index in 0..PER_ITERATION {
            let Some(item) = self.take(index) else {
                return true;
            };
            apply(item);
        }
        false
    }

    /// The caller starts at zero each iteration and stops on the first None.
    /// Rearm after a full batch because the original wake was coalesced.
    pub(super) fn take(&self, index: usize) -> Option<T> {
        if index >= PER_ITERATION {
            return None;
        }
        let item = self.rx.try_recv().ok()?;
        if index + 1 == PER_ITERATION {
            signal_completion(&self.wake);
        }
        Some(item)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::{AsRawFd, FromRawFd};

    #[test]
    fn an_expired_receipt_cannot_execute_queued_work() {
        let (reply, receipt) = mutation_receipt::<()>(Instant::now());
        assert_eq!(
            receipt.wait("operation").unwrap_err(),
            "operation timed out before execution"
        );
        assert!(!reply.admit());
    }

    #[test]
    fn admitted_work_returns_its_actual_result_after_admission_deadline() {
        let (reply, receipt) = mutation_receipt(Instant::now() + Duration::from_secs(5));
        assert!(reply.admit());
        let worker = std::thread::spawn(move || receipt.resolve_admission_timeout("operation"));
        reply.send(Ok(42));
        assert_eq!(worker.join().unwrap().unwrap(), 42);
    }

    #[test]
    fn losing_an_admitted_receipt_reports_an_unknown_outcome() {
        let (reply, receipt) = mutation_receipt::<()>(Instant::now() + Duration::from_secs(5));
        assert!(reply.admit());
        drop(reply);
        assert_eq!(
            receipt.wait("operation").unwrap_err(),
            outcome_unknown("operation")
        );
    }

    #[test]
    fn cleanup_is_delivered_in_fifo_order_when_admission_is_full() {
        let fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
        assert!(fd >= 0);
        let wake = Arc::new(unsafe { OwnedFd::from_raw_fd(fd) });
        let (sender, inbox) = frame_mailbox(wake);
        for item in 0..CAPACITY {
            sender.submit(item).unwrap();
        }
        let writer = std::thread::spawn(move || sender.deliver_cleanup(CAPACITY));
        for item in 0..CAPACITY {
            assert_eq!(inbox.take(item % PER_ITERATION), Some(item));
        }
        writer.join().unwrap();
        assert_eq!(inbox.take(0), Some(CAPACITY));
    }

    #[test]
    fn cleanup_reports_drained_only_after_observing_an_empty_inbox() {
        let fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
        assert!(fd >= 0);
        let (sender, inbox) = frame_mailbox(Arc::new(unsafe { OwnedFd::from_raw_fd(fd) }));
        for item in 0..=PER_ITERATION {
            sender.submit(item).unwrap();
        }
        let mut drained = Vec::new();
        assert!(!inbox.drain_cleanup(|item| drained.push(item)));
        assert_eq!(drained, (0..PER_ITERATION).collect::<Vec<_>>());
        assert!(inbox.drain_cleanup(|item| drained.push(item)));
        assert_eq!(drained, (0..=PER_ITERATION).collect::<Vec<_>>());
    }

    #[test]
    fn bounded_ingress_reports_pressure_and_rearms_after_a_full_batch() {
        let fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
        assert!(fd >= 0);
        let wake = Arc::new(unsafe { OwnedFd::from_raw_fd(fd) });
        let (sender, inbox) = frame_mailbox(Arc::clone(&wake));
        for item in 0..CAPACITY {
            sender.submit(item).unwrap();
        }
        assert_eq!(
            sender.submit(CAPACITY).unwrap_err(),
            "compositor request queue is full"
        );

        let mut signals = 0_u64;
        let read_wake = |signals: &mut u64| unsafe {
            libc::read(
                wake.as_raw_fd(),
                (&raw mut *signals).cast(),
                size_of::<u64>(),
            )
        };
        assert_eq!(read_wake(&mut signals), 8);
        for item in 0..PER_ITERATION {
            assert_eq!(inbox.take(item), Some(item));
        }
        assert_eq!(inbox.take(PER_ITERATION), None);
        assert_eq!(read_wake(&mut signals), 8);
        assert_eq!(inbox.take(0), Some(PER_ITERATION));
        drop(inbox);
        assert_eq!(
            sender.submit(CAPACITY).unwrap_err(),
            "compositor is shutting down"
        );
    }
}
