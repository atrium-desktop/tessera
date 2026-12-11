use super::*;

mod authority_scene;
mod clipboard_e2e;
mod dmabuf_server;
mod drag_e2e;
mod output_damage;
mod popup_e2e;
mod protocol_state;
mod shell;
mod transitions;
mod version_parity;

/// Source of a Wayland client probe under this crate's `tests/fixtures/`.
///
/// The probes are checked in beside the tests that compile them, so a missing
/// file is a broken checkout rather than an environment gap: fail, never skip.
fn probe_source(name: &str) -> std::path::PathBuf {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    assert!(path.is_file(), "probe source {} is missing", path.display());
    path
}

/// Bind a test Wayland server inside its own private temporary runtime
/// directory so parallel nextest processes and spawned clients can never
/// collide on `wayland-N` socket names in a shared `XDG_RUNTIME_DIR`.
fn isolated_test_server() -> (tempfile::TempDir, Server) {
    let dir = tempfile::tempdir().expect("create private Wayland runtime dir");
    let socket_path = dir.path().join("wayland-0");
    let server = Server::new_with_socket(
        socket_path
            .to_str()
            .expect("tempdir path must be valid UTF-8"),
    )
    .expect("Server::new_with_socket");
    (dir, server)
}
