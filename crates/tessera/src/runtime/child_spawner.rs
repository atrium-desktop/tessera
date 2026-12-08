//! Session children can be prepared and exec'd without waiting on a frame.
use std::{
    io,
    os::fd::OwnedFd,
    process::Child,
    sync::{Arc, mpsc},
    thread::{self, JoinHandle},
};

type Launch = Box<dyn FnOnce() -> io::Result<Child> + Send>;

pub(super) struct ChildSpawner {
    launches: Option<mpsc::SyncSender<Launch>>,
    children: mpsc::Receiver<io::Result<Child>>,
    worker: Option<JoinHandle<()>>,
}

impl ChildSpawner {
    pub(super) fn new(wake: Arc<OwnedFd>) -> io::Result<Self> {
        let (launches, jobs) = mpsc::sync_channel::<Launch>(1);
        // The supervisor owns at most one outstanding launch and polls
        // this completion before it schedules a replacement.
        let (ready, children) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("tessera-session-spawn".into())
            .spawn(move || {
                super::sched::mark_session_spawner();
                while let Ok(launch) = jobs.recv() {
                    if let Err(error) = ready.send(launch()) {
                        if let Ok(child) = error.0 {
                            terminate(child);
                        }
                        break;
                    }
                    super::capture::signal_completion(&wake);
                }
            })?;
        Ok(Self {
            launches: Some(launches),
            children,
            worker: Some(worker),
        })
    }

    pub(super) fn submit(
        &self,
        launch: impl FnOnce() -> io::Result<Child> + Send + 'static,
    ) -> io::Result<()> {
        let launches = self
            .launches
            .as_ref()
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "child launcher stopped"))?;
        launches
            .try_send(Box::new(launch))
            .map_err(|error| match error {
                mpsc::TrySendError::Full(_) => {
                    io::Error::new(io::ErrorKind::WouldBlock, "child launch already queued")
                }
                mpsc::TrySendError::Disconnected(_) => {
                    io::Error::new(io::ErrorKind::BrokenPipe, "child launcher stopped")
                }
            })
    }

    pub(super) fn poll(&self) -> Option<io::Result<Child>> {
        match self.children.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "child launcher stopped",
            ))),
        }
    }
}

impl Drop for ChildSpawner {
    fn drop(&mut self) {
        self.launches.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        for child in self.children.try_iter().flatten() {
            terminate(child);
        }
    }
}

fn terminate(mut child: Child) {
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::time::Duration;

    #[test]
    fn pending_launch_does_not_require_a_reply_and_completion_wakes_the_loop() {
        let fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
        assert!(fd >= 0);
        let wake = Arc::new(unsafe { OwnedFd::from_raw_fd(fd) });
        let spawner = ChildSpawner::new(Arc::clone(&wake)).unwrap();
        let (release, gate) = mpsc::channel();
        spawner
            .submit(move || {
                gate.recv_timeout(Duration::from_secs(5)).unwrap();
                std::process::Command::new("/bin/true").spawn()
            })
            .unwrap();
        assert!(spawner.poll().is_none());
        release.send(()).unwrap();
        let mut poll = libc::pollfd {
            fd: wake.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        assert_eq!(unsafe { libc::poll(&mut poll, 1, 5000) }, 1);
        assert!(spawner.poll().unwrap().unwrap().wait().unwrap().success());
    }
}
