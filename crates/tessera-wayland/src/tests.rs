use super::*;

mod authority_scene;
mod client;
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

/// Compile a checked-in client against the same Wayland installation as
/// the server. Keep the directory alive for exactly one test.
fn build_client_probe(source: &str, protocols: &[&str]) -> (tempfile::TempDir, std::path::PathBuf) {
    use std::process::Command;
    fn variable(package: &str, key: &str) -> std::path::PathBuf {
        let result = Command::new("pkg-config")
            .arg(format!("--variable={key}"))
            .arg(package)
            .output()
            .unwrap();
        assert!(result.status.success(), "pkg-config {package} {key}");
        let value = String::from_utf8(result.stdout).unwrap();
        assert!(!value.trim().is_empty());
        value.trim().into()
    }

    let out = tempfile::tempdir().unwrap();
    let bin = out.path().join("probe");
    let xml_dir = variable("wayland-protocols", "pkgdatadir");
    let mut compiler = Command::new(std::env::var_os("CC").unwrap_or_else(|| "cc".into()));
    compiler.arg("-o").arg(&bin).arg(probe_source(source));
    for protocol in protocols {
        let xml = xml_dir.join(protocol);
        let name = xml.file_stem().unwrap().to_str().unwrap();
        let code = out.path().join(format!("{name}-protocol.c"));
        let header = out.path().join(format!("{name}-client.h"));
        for (mode, destination) in [("client-header", header), ("private-code", code.clone())] {
            let scan = Command::new("wayland-scanner")
                .arg(mode)
                .arg(&xml)
                .arg(destination)
                .output()
                .unwrap();
            assert!(
                scan.status.success(),
                "scan {protocol}: {}",
                String::from_utf8_lossy(&scan.stderr)
            );
        }
        compiler.arg(code);
    }
    let build = compiler
        .arg("-I")
        .arg(out.path())
        .arg("-I")
        .arg(variable("wayland-client", "includedir"))
        .arg("-L")
        .arg(variable("wayland-client", "libdir"))
        .args([
            "-lwayland-client",
            "-lm",
            "-Werror=implicit-function-declaration",
            "-Wall",
            "-Wextra",
        ])
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "build {source}: {}",
        String::from_utf8_lossy(&build.stderr)
    );
    (out, bin)
}
