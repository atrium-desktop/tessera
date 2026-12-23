use std::process::ExitCode;
use std::str::FromStr;

use tessera_bluetooth_system::DaemonBackend;
use tessera_bluetooth_system::daemon::{self, DaemonOptions};

fn main() -> ExitCode {
    #[cfg(target_os = "linux")]
    {
        // The compositor supervises this process. If the compositor dies
        // without sending Shutdown, the Bluetooth service must not linger with
        // the system bus and a live socket.
        // SAFETY: `prctl(PR_SET_PDEATHSIG)` only configures a signal on parent
        // death and has no memory-safety preconditions.
        unsafe {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
        }
        // SAFETY: `getppid` has no preconditions and cannot fail.
        if unsafe { libc::getppid() } == 1 {
            return ExitCode::SUCCESS;
        }
    }

    tessera_env::init("info");
    let mut options = DaemonOptions::default();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut index = 0;
    while index < args.len() {
        if matches!(args[index].as_str(), "help" | "--help" | "-h") {
            println!(
                "tessera-bluetoothd: the out-of-process Bluetooth service (ADR-0339)\n\n\
                 USAGE:\n    \
                 tessera-bluetoothd [--socket PATH] [--backend auto|bluez|mock]\n\n\
                 The service listens on a per-user Unix socket (default\n\
                 $XDG_RUNTIME_DIR/tessera-bluetoothd.sock), owns the system D-Bus\n\
                 connection to BlueZ, and publishes a backend-neutral Bluetooth\n\
                 snapshot. `auto` and `bluez` connect to org.bluez without\n\
                 D-Bus activation and report an absent service or adapter as\n\
                 unavailable. `mock` is for preview and tests only."
            );
            return ExitCode::SUCCESS;
        }
        let Some(value) = args.get(index + 1) else {
            eprintln!("tessera-bluetoothd: {} needs a value", args[index]);
            return ExitCode::from(1);
        };
        match args[index].as_str() {
            "--socket" => options.socket = value.into(),
            "--backend" => match DaemonBackend::from_str(value) {
                Ok(backend) => options.backend = backend,
                Err(error) => {
                    eprintln!("tessera-bluetoothd: {error}");
                    return ExitCode::from(1);
                }
            },
            other => {
                eprintln!("tessera-bluetoothd: unknown option '{other}'");
                return ExitCode::from(1);
            }
        }
        index += 2;
    }

    match daemon::run(options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("tessera-bluetoothd: {error}");
            ExitCode::from(1)
        }
    }
}
