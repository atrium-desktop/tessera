//! Run host service tools on status and mutation workers.
//!
//! Probes capture stdout. Mutations run in a FIFO worker and return the tool's
//! exit status before the compositor publishes a receipt.

use std::process::{Child, Command, Stdio};
use std::sync::{OnceLock, mpsc};
use std::time::{Duration, Instant};

/// Run `program` with `args` and return its trimmed stdout, or `None` when it
/// is missing, fails, or produces nothing usable.
///
/// Locale is pinned to `C` because every caller parses a value out of the
/// output, and localized decimals (`0,65`) or translated labels would silently
/// change the meaning of the parse.
pub(crate) fn command_output(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Execute one mutation tool with a bounded wait. A successful exit means
/// the tool accepted the operation. A fresh host observation still governs
/// the published inventory and actual device state.
pub(crate) fn run_host_command(program: &str, args: &[&str]) -> Result<(), String> {
    const TIMEOUT: Duration = Duration::from_secs(5);
    let mut child = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("failed to start {program}: {error}"))?;
    let deadline = Instant::now() + TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => return Err(format!("{program} exited with {status}")),
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            state => {
                // A child stuck in an uninterruptible syscall can outlive a
                // kill. Reap it separately so the mutation lane can recover.
                let _ = child.kill();
                if let Some(reaper) = host_command_reaper() {
                    reaper.reap(child);
                }
                return Err(match state {
                    Err(error) => format!("failed to check {program}: {error}"),
                    _ => format!("{program} timed out"),
                });
            }
        }
    }
}

struct HostCommandReaper {
    tx: mpsc::Sender<Child>,
}

impl HostCommandReaper {
    fn reap(&self, child: Child) {
        let _ = self.tx.send(child);
    }
}

fn host_command_reaper() -> Option<&'static HostCommandReaper> {
    static REAPER: OnceLock<Option<HostCommandReaper>> = OnceLock::new();
    REAPER
        .get_or_init(|| {
            let (tx, rx) = mpsc::channel::<Child>();
            match std::thread::Builder::new()
                .name("tessera-host-cmd-reaper".into())
                .spawn(move || {
                    crate::runtime::sched::mark_background();
                    while let Ok(mut child) = rx.recv() {
                        let _ = child.wait();
                    }
                }) {
                Ok(_) => Some(HostCommandReaper { tx }),
                Err(error) => {
                    log::error!("failed to spawn host-command reaper: {error}");
                    None
                }
            }
        })
        .as_ref()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_mutation_reports_the_child_exit_status() {
        assert!(run_host_command("/bin/sh", &["-c", "exit 0"]).is_ok());
        let failure = run_host_command("/bin/sh", &["-c", "exit 17"]).unwrap_err();
        assert!(failure.contains("17"));
    }
}
