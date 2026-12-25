//! `tessera-shell` — the desktop shell process the compositor supervises
//! (ADR-0297). It is started by the compositor with its panel endpoint in
//! `WAYLAND_SOCKET`; started any other way it cannot obtain the panel role.

mod actions;
mod app;
mod chrome;
mod clipboard;
mod dock;
mod dock_state;
mod gpu;
mod ime;
mod input;
mod link;
mod pace;
mod panel;
mod protocol;
mod role;
mod seat;

use std::path::PathBuf;

const USAGE: &str = "\
Usage: tessera-shell [OPTIONS]

The Tessera desktop shell. The compositor starts it with the panel endpoint
in WAYLAND_SOCKET; it is not meant to be started by hand.

Options:
  --socket PATH   Compositor IPC socket (default: $TESSERA_IPC_SOCKET or $XDG_RUNTIME_DIR/tessera.sock)
  -h, --help      Show this help
  -V, --version   Show the version";

fn parse_args(mut args: impl Iterator<Item = String>) -> Result<Option<Option<PathBuf>>, String> {
    let mut socket = None;
    while let Some(argument) = args.next() {
        match argument.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(None);
            }
            "-V" | "--version" => {
                println!("tessera-shell {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--socket" => {
                socket = Some(PathBuf::from(
                    args.next().ok_or("--socket requires a path")?,
                ));
            }
            value if value.starts_with("--socket=") => {
                socket = Some(PathBuf::from(&value["--socket=".len()..]));
            }
            value => return Err(format!("unknown argument: {value}")),
        }
    }
    Ok(Some(socket))
}

fn main() {
    tessera_env::init("info");
    let socket = match parse_args(std::env::args().skip(1)) {
        Ok(Some(socket)) => socket,
        Ok(None) => return,
        Err(error) => {
            eprintln!("tessera-shell: {error}\n\n{USAGE}");
            std::process::exit(2);
        }
    };
    if let Err(error) = run(socket) {
        log::error!("shell: {error}");
        eprintln!("tessera-shell: {error}");
        std::process::exit(1);
    }
}

fn run(socket: Option<PathBuf>) -> Result<(), Box<dyn std::error::Error>> {
    let socket = match socket {
        Some(path) => path,
        None => match tessera_env::ipc_socket_override()? {
            Some(path) => path,
            None => tessera_ipc::socket_paths::default_socket_path(&tessera_env::runtime_dir()?),
        },
    };
    app::run(app::Options { socket })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Option<Option<PathBuf>>, String> {
        parse_args(args.iter().map(|arg| (*arg).to_owned()))
    }

    #[test]
    fn the_socket_accepts_both_spellings() {
        assert_eq!(parse(&["--socket", "/a"]), parse(&["--socket=/a"]));
        assert_eq!(parse(&[]), Ok(Some(None)));
    }

    #[test]
    fn unknown_arguments_are_refused() {
        assert!(parse(&["--wat"]).is_err());
        assert!(parse(&["page"]).is_err());
    }
}
