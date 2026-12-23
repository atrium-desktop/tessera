//! `tessera-nora` — First-party AI desktop steward executable (ADR-0341).
#![forbid(unsafe_code)]

use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use serde_json::Value;
use tessera_ipc::Client;
use tessera_nora::{
    ConfirmationHandler, DesktopBackend, IpcBackend, LocalIntentProvider, NoraPolicy, NoraProvider,
    NoraSession, OpenAiCompatibleConfig, OpenAiCompatibleProvider, PlanOutcome,
};
use tessera_protocol::{
    ConfirmPickResult, ConnectionCapabilities, EntryDescriptor, LOCAL_NORA_SCOPE,
};

struct DynamicProvider {
    remote: Option<OpenAiCompatibleProvider>,
}

impl DynamicProvider {
    fn from_env() -> Self {
        Self {
            remote: OpenAiCompatibleConfig::from_env().map(OpenAiCompatibleProvider::new),
        }
    }
}

impl NoraProvider for DynamicProvider {
    fn name(&self) -> &str {
        match &self.remote {
            Some(p) => p.name(),
            None => LocalIntentProvider.name(),
        }
    }

    fn plan(
        &self,
        prompt: &str,
        context: &tessera_protocol::DesktopContextSnapshot,
        entries: &[EntryDescriptor],
    ) -> Result<PlanOutcome, String> {
        match &self.remote {
            Some(p) => p.plan(prompt, context, entries),
            None => LocalIntentProvider.plan(prompt, context, entries),
        }
    }
}

struct CompositorFirstConfirm {
    auto_approve: bool,
    interactive: bool,
}

impl ConfirmationHandler<IpcBackend> for CompositorFirstConfirm {
    fn confirm(
        &mut self,
        backend: &mut IpcBackend,
        entry: &EntryDescriptor,
        params: &Value,
        rationale: &str,
    ) -> Result<bool, String> {
        if self.auto_approve {
            return Ok(true);
        }
        // Prefer the compositor's trusted modal confirmation surface (ADR-0341).
        let title = format!("Nora: confirm {}", entry.id);
        let body = format!(
            "Risk: {:?}\nAction: {}\nParams: {}",
            entry.risk, rationale, params
        );
        if let Some(Ok(result)) = backend.pick_confirm(title, body, Some("Allow".to_string())) {
            return Ok(matches!(
                result,
                ConfirmPickResult::Confirmed | ConfirmPickResult::ConfirmedAndRemember
            ));
        }
        if !self.interactive {
            return Err(format!(
                "refusing {:?} entry '{}' without confirmation (re-run interactively or pass --yes)",
                entry.risk, entry.id
            ));
        }
        eprint!(
            "Nora requests confirmation for [{:?}] {} ({}) params={}: [y/N] ",
            entry.risk, entry.id, rationale, params
        );
        let _ = io::stderr().flush();
        let mut line = String::new();
        io::stdin()
            .read_line(&mut line)
            .map_err(|e| format!("failed to read confirmation: {e}"))?;
        let answer = line.trim().to_ascii_lowercase();
        Ok(matches!(answer.as_str(), "y" | "yes"))
    }
}

fn connect(socket: Option<PathBuf>) -> Result<Client, String> {
    let path = socket
        .or_else(|| std::env::var_os("TESSERA_IPC_SOCKET").map(PathBuf::from))
        .or_else(|| {
            tessera_env::runtime_dir()
                .ok()
                .map(|dir| tessera_ipc::socket_paths::default_socket_path(&dir))
        })
        .ok_or_else(|| "cannot resolve Tessera IPC socket path".to_string())?;
    // Request query, control, and session capability classes; the server's
    // built-in `LOCAL_NORA_SCOPE` (ADR-0341) enforces the fine-grained
    // allowlist (permitting `ALL_SETTINGS_WRITE` while hard-excluding
    // `QuitSession`, `ControlHostPower`, `InjectInput`, and policy writes).
    let caps = ConnectionCapabilities {
        query: true,
        control: true,
        input: false,
        session: true,
        interaction_domain: false,
    };
    Client::connect_scoped(&path, caps, LOCAL_NORA_SCOPE)
        .map_err(|e| format!("failed to connect to Tessera IPC ({}): {e}", path.display()))
}

fn main() -> ExitCode {
    tessera_env::init("info");

    let mut socket: Option<PathBuf> = None;
    let mut json = false;
    let mut auto_approve = false;
    let mut show_context = false;
    let mut show_entries = false;
    let mut prompt_parts: Vec<String> = Vec::new();

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!(
                    "Nora — Tessera AI desktop steward (ADR-0341)\n\n\
                     Usage: tessera-nora [OPTIONS] [PROMPT...]\n\n\
                     Options:\n  \
                       --socket <PATH>   Explicit Tessera IPC socket\n  \
                       --context         Print unified DesktopContextSnapshot\n  \
                       --entries         List available unified desktop entries\n  \
                       --yes             Approve disruptive/sensitive entries non-interactively\n  \
                       -j, --json        Emit structured JSON output\n  \
                       -h, --help        Print help"
                );
                return ExitCode::SUCCESS;
            }
            "-j" | "--json" => json = true,
            "--yes" => auto_approve = true,
            "--context" => show_context = true,
            "--entries" => show_entries = true,
            "--socket" => match args.next() {
                Some(v) => socket = Some(PathBuf::from(v)),
                None => {
                    eprintln!("error: --socket requires a path");
                    return ExitCode::FAILURE;
                }
            },
            _ => prompt_parts.push(arg),
        }
    }

    let mut client = match connect(socket) {
        Ok(c) => c,
        Err(err) => {
            eprintln!("nora: {err}");
            return ExitCode::FAILURE;
        }
    };

    if show_entries {
        match client.list_entries() {
            Ok(entries) => {
                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&entries).unwrap_or_default()
                    );
                } else {
                    for e in entries {
                        println!("{:<32} [{:?}/{:?}] {}", e.id, e.kind, e.risk, e.summary);
                    }
                }
                return ExitCode::SUCCESS;
            }
            Err(err) => {
                eprintln!("nora: failed to list entries: {err}");
                return ExitCode::FAILURE;
            }
        }
    }

    if show_context {
        match client.get_desktop_context() {
            Ok(ctx) => {
                println!("{}", serde_json::to_string_pretty(&ctx).unwrap_or_default());
                return ExitCode::SUCCESS;
            }
            Err(err) => {
                eprintln!("nora: failed to read desktop context: {err}");
                return ExitCode::FAILURE;
            }
        }
    }

    let policy = match NoraPolicy::default_path() {
        Some(path) => match NoraPolicy::load_optional(&path) {
            Ok(p) => p,
            Err(err) => {
                eprintln!("nora: {err}");
                return ExitCode::FAILURE;
            }
        },
        None => NoraPolicy::default(),
    };

    let interactive = prompt_parts.is_empty();
    let mut session = NoraSession::new(
        IpcBackend::new(client),
        DynamicProvider::from_env(),
        CompositorFirstConfirm {
            auto_approve,
            interactive,
        },
        policy,
    );

    if !interactive {
        let prompt = prompt_parts.join(" ");
        return match session.send(&prompt) {
            Ok(report) => {
                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&report).unwrap_or_default()
                    );
                } else {
                    println!("{}", report.reply);
                    for exec in &report.executions {
                        println!("  - {} [{:?}] {:?}", exec.entry_id, exec.risk, exec.status);
                    }
                }
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("nora: {err}");
                ExitCode::FAILURE
            }
        };
    }

    // Interactive REPL
    println!("Nora is listening. Type a request or 'exit' to quit.");
    let stdin = io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if matches!(trimmed, "exit" | "quit") {
            break;
        }
        match session.send(trimmed) {
            Ok(report) => {
                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&report).unwrap_or_default()
                    );
                } else {
                    println!("Nora: {}", report.reply);
                    for exec in &report.executions {
                        println!("  - {} [{:?}] {:?}", exec.entry_id, exec.risk, exec.status);
                    }
                }
            }
            Err(err) => eprintln!("nora: {err}"),
        }
    }
    ExitCode::SUCCESS
}
