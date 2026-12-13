//! Binary-entry tests for the unified `tessera` command surface.

use std::sync::Arc;

use tessera_desktop::window::Window;
use tessera_desktop::window::WindowId;
use tessera_ipc::{Handler, Server};

struct EntryHandler;

impl Handler for EntryHandler {
    fn policy_caps(&self) -> tessera_protocol::ConnectionCapabilities {
        tessera_protocol::ConnectionCapabilities::QUERY
    }

    fn windows(&self) -> Vec<Window> {
        let mut window = Window::new(WindowId(7));
        window.title = Some("entry-test".into());
        window.app_id = Some("entry-test".into());
        vec![window]
    }

    fn workspaces(&self) -> tessera_desktop::workspace::WorkspaceSnapshot {
        tessera_desktop::workspace::WorkspaceSnapshot {
            outputs: Vec::new(),
        }
    }

    fn notifications(&self) -> Vec<tessera_desktop::notify::Notification> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<tessera_desktop::output::OutputInfo> {
        Vec::new()
    }

    fn journal_since(&self, _since: u64) -> tessera_protocol::JournalSnapshot {
        tessera_protocol::JournalSnapshot {
            entries: Vec::new(),
            oldest_seq: 0,
            latest_seq: 0,
        }
    }

    fn command(
        &self,
        _conn_id: u64,
        _subject: Option<&str>,
        _command: tessera_protocol::Command,
    ) -> Result<(), String> {
        Ok(())
    }

    // The CLI connects as the owner tool through the owner-admin scope.
    fn resolve_scope(&self, name: &str) -> Option<tessera_protocol::Scope> {
        (name == tessera_protocol::LOCAL_OWNER_ADMIN_SCOPE)
            .then(tessera_protocol::Scope::owner_admin)
    }
}

#[test]
fn query_resolves_local_desktop_entries_and_explicit_live_windows() {
    let runtime = tempfile::tempdir().unwrap();
    let socket = runtime.path().join("tessera.sock");
    let applications = runtime.path().join("applications");
    std::fs::create_dir(&applications).unwrap();
    std::fs::write(
        applications.join("fixture.desktop"),
        "[Desktop Entry]\nType=Application\nName=Fixture Editor\nExec=/bin/true\nKeywords=文档;\n",
    )
    .unwrap();
    let query = |needle: &str| {
        let output = std::process::Command::new(crate::common::binary("tessera"))
            .env("XDG_RUNTIME_DIR", runtime.path())
            .env("XDG_DATA_HOME", runtime.path())
            .env("XDG_DATA_DIRS", runtime.path())
            .env_remove("TESSERA_IPC_SOCKET")
            .args(["--json", "query", needle])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    let apps = query("文档");
    assert_eq!(apps[0]["title"], "Fixture Editor");
    assert!(
        apps[0]["action"]
            .as_str()
            .unwrap()
            .contains("fixture.desktop")
    );
    let _server = Server::start(&socket, Arc::new(EntryHandler)).unwrap();
    let windows = query("@entry");
    assert_eq!(windows[0]["title"], "entry-test");
}

#[test]
fn domain_command_reaches_the_running_session() {
    let runtime = tempfile::tempdir().unwrap();
    let socket = runtime.path().join("tessera.sock");
    let _server = Server::start(&socket, Arc::new(EntryHandler)).unwrap();

    let output = std::process::Command::new(crate::common::binary("tessera"))
        .env("XDG_RUNTIME_DIR", runtime.path())
        .arg("window")
        .output()
        .unwrap();

    assert!(output.status.success(), "{:?}", output.status);
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("entry-test"), "stdout was {stdout:?}");
}

#[test]
fn help_is_local_and_advertises_resource_domains() {
    let output = std::process::Command::new(crate::common::binary("tessera"))
        .env_remove("XDG_RUNTIME_DIR")
        .arg("--help")
        .output()
        .unwrap();

    assert!(output.status.success(), "{:?}", output.status);
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("Commands:"), "stdout was {stdout:?}");
    assert!(stdout.contains("display"), "stdout was {stdout:?}");
    assert!(stdout.contains("window"), "stdout was {stdout:?}");
    assert!(!stdout.contains("tessera-cli"), "stdout was {stdout:?}");
    assert!(!stdout.contains("tessera-ctl"), "stdout was {stdout:?}");
    assert!(!stdout.contains("tessera-control"), "stdout was {stdout:?}");
}

#[test]
fn local_commands_do_not_require_a_session() {
    let output = std::process::Command::new(crate::common::binary("tessera"))
        .env_remove("XDG_RUNTIME_DIR")
        .args(["calc", "25 * 4"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output);
    assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), "100");

    let output = std::process::Command::new(crate::common::binary("tessera"))
        .env_remove("XDG_RUNTIME_DIR")
        .args(["query", "100 / 2", "--json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output);
    let rows: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(rows[0]["title"], "= 50");
}

#[test]
fn compositor_mode_rejects_client_only_output_flags() {
    let output = std::process::Command::new(crate::common::binary("tessera"))
        .env_remove("XDG_RUNTIME_DIR")
        .args(["--json", "run"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("--json requires a session-management command"),
        "stderr was {stderr:?}"
    );
}
