//! Completion of reads performed by the GPU or a display controller.

use std::cell::Cell;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::rc::Rc;

/// A receipt for one atomic commit on one CRTC. Only its owner can
/// certify presentation or certify that the scanout was retired.
#[derive(Clone, Debug)]
pub struct FlipReceipt(Rc<Cell<FlipState>>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlipState {
    Pending,
    Presented(FlipStamp),
    Retired,
}

/// The completion event for one scanout, on the compositor's monotonic clock.
/// When the device uses another clock, record the dispatch time instead.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FlipStamp {
    pub monotonic_ns: u64,
    pub sequence: u64,
    pub hardware_clock: bool,
    pub vsync: bool,
    pub variable_refresh: bool,
}

/// Owned by the CRTC slot until an event or a successful disable.
#[derive(Debug)]
pub struct FlipSignal(Rc<Cell<FlipState>>);

impl FlipSignal {
    pub fn pending() -> (Self, FlipReceipt) {
        let state = Rc::new(Cell::new(FlipState::Pending));
        (Self(Rc::clone(&state)), FlipReceipt(state))
    }

    pub fn receipt(&self) -> FlipReceipt {
        FlipReceipt(Rc::clone(&self.0))
    }

    pub fn presented(self, stamp: FlipStamp) {
        self.0.set(FlipState::Presented(stamp));
    }

    pub fn retired(self) {
        self.0.set(FlipState::Retired);
    }
}

impl FlipReceipt {
    pub fn same_submission(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    pub fn state(&self) -> FlipState {
        self.0.get()
    }
}

/// A sync_file can be imported by the GPU or the client. A flip receipt
/// is observed by dispatching the DRM fd and never handed to those APIs.
#[derive(Clone, Debug)]
pub enum ReadCompletion {
    SyncFile(Rc<OwnedFd>),
    Flip(FlipReceipt),
}

impl ReadCompletion {
    pub fn sync_file(&self) -> Option<RawFd> {
        match self {
            Self::SyncFile(fd) => Some(fd.as_raw_fd()),
            Self::Flip(_) => None,
        }
    }

    pub fn is_complete(&self, sync_file_ready: impl FnOnce(RawFd) -> bool) -> bool {
        match self {
            Self::SyncFile(fd) => sync_file_ready(fd.as_raw_fd()),
            Self::Flip(receipt) => receipt.state() != FlipState::Pending,
        }
    }

    pub fn same_source(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::SyncFile(first), Self::SyncFile(second)) => Rc::ptr_eq(first, second),
            (Self::Flip(first), Self::Flip(second)) => first.same_submission(second),
            _ => false,
        }
    }
}
