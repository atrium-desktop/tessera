//! Native domain commands for inspecting and controlling a running Tessera session.
//!
//! Domain commands remain an external IPC client at runtime even though they
//! share the `tessera` executable with the compositor. The [`run`] entry point is
//! unit-testable against a loopback server; the binary selects client or
//! compositor mode before initializing either runtime.

mod cli;
mod error;
mod previous;
mod sys_metrics;

pub use cli::{
    Cli, Command, ConfigCmd, DisplayCmd, EntryCmd, InteractionDomainCmd, JournalCmd,
    NotificationCmd, OnOff, ParseError, ParseErrorKind, PermissionsCmd, Region, RoleArg, Shell,
    SystemCmd, TopologyArg, VirtualDisplayCmd, WindowCmd, WorkspaceCmd, WorkspaceTarget,
};
pub use error::CliError;

use std::path::{Path, PathBuf};

use serde::Serialize;
use tessera_authority::interaction_domain::InteractionDomainId;
use tessera_authority::interaction_domain::InteractionDomainMutation;
use tessera_authority::interaction_domain::InteractionDomainSnapshot;
use tessera_authority::interaction_domain::InteractionDomainState;
use tessera_authority::interaction_domain::SeatCapabilities;
use tessera_authority::interaction_domain::VirtualOutput;
use tessera_ipc::Client;
use tessera_protocol::{
    ConnectionCapabilities, Event, InteractionDomainAction, InteractionDomainActionResult,
};

use self::cli::Command as Cmd;

/// Parse the current process arguments into the unified Tessera command model.
///
/// The executable calls this before initializing logging or either runtime.
pub fn parse_env() -> Result<Cli, ParseError> {
    Cli::try_parse()
}

/// Parse arguments excluding the executable name and dispatch the command.
/// Local commands can use an empty socket path.
pub fn run(socket: &Path, args: &[String]) -> Result<String, CliError> {
    match parse_cli(args)? {
        ParseOutcome::Rendered(text) => Ok(text),
        ParseOutcome::Cli(cli) => dispatch_command(socket, cli),
    }
}

/// Like [`run`], but the caller has already parsed argv. Useful for embedding.
pub fn run_with(socket: &Path, cli: Cli) -> Result<String, CliError> {
    dispatch_command(socket, cli)
}

/// Help and version requests return text without exiting the caller.
enum ParseOutcome {
    /// A real subcommand to dispatch on.
    Cli(Cli),
    /// Pre-rendered help or version text.
    Rendered(String),
}

fn parse_cli(args: &[String]) -> Result<ParseOutcome, CliError> {
    match Cli::parse_args(args.iter().cloned()) {
        Ok(cli) => Ok(ParseOutcome::Cli(cli)),
        Err(error) => match error.kind {
            ParseErrorKind::DisplayHelp | ParseErrorKind::DisplayVersion => {
                Ok(ParseOutcome::Rendered(error.to_string()))
            }
            _ => Err(CliError::Usage(error)),
        },
    }
}

/// Connect to `socket`, dispatch one command, and return the formatted
/// output (or `Ok("")` for streaming / completion commands, which print
/// directly to stdout).
fn dispatch_command(socket: &Path, cli: Cli) -> Result<String, CliError> {
    let Cli { json, command, .. } = cli;
    let command = command.ok_or_else(client_command_required)?;
    match command {
        Cmd::Run => Err(client_command_required()),
        Cmd::Calc { expression } => tessera_launch_services::eval_math(&expression)
            .ok_or_else(|| CliError::Io(format!("invalid arithmetic expression: {expression}"))),
        Cmd::Query { query } => {
            let i18n = tessera_i18n::Localizer::from_env();
            use tessera_launch_services::{IntentEngine, QueryMode};
            let (mode, needle) = QueryMode::parse_prefix(&query);
            let apps = if mode == QueryMode::Unified && !needle.is_empty() {
                tessera_launch_services::entries::enumerate_metadata()
            } else {
                Vec::new()
            };
            // Explicit live-window queries require a session. Other commands
            // remain usable offline, including catalog search.
            let windows = if mode == QueryMode::Window {
                owner_client(socket, query_caps())
                    .map_err(connect_err)?
                    .windows()
                    .map_err(io_err)?
            } else {
                Vec::new()
            };
            let items = IntentEngine {
                apps: &apps,
                windows: &windows,
                entries: &[],
                i18n: &i18n,
                agent_available: true,
            }
            .query(&query);
            if json {
                let rows: Vec<_> = items.iter().map(|item| serde_json::json!({
                    "title": item.title, "subtitle": item.subtitle,
                    "kind": format!("{:?}", item.kind), "action": format!("{:?}", item.action),
                })).collect();
                serde_json::to_string_pretty(&rows).map_err(|e| CliError::Io(e.to_string()))
            } else {
                Ok(items
                    .iter()
                    .map(|item| match item.subtitle.as_deref() {
                        Some(subtitle) => format!("{} ({subtitle})", item.title),
                        None => item.title.clone(),
                    })
                    .collect::<Vec<_>>()
                    .join("\n"))
            }
        }
        Cmd::Entry { command } => dispatch_entry(socket, command, json),
        Cmd::Nora { args } => dispatch_nora(socket, args, json),
        Cmd::Display { command } => dispatch_display(socket, command, json),
        Cmd::Window { command } => dispatch_window(socket, command, json),
        Cmd::Workspace { command } => dispatch_workspace(socket, command, json),
        Cmd::Notification { command } => dispatch_notification(socket, command, json),
        Cmd::Journal { command } => dispatch_journal(socket, command, json),
        Cmd::InteractionDomain { command } => {
            dispatch_interaction_domain(socket, command.unwrap_or(InteractionDomainCmd::List), json)
        }
        Cmd::Permissions { command } => {
            dispatch_permissions(socket, command.unwrap_or(PermissionsCmd::List), json)
        }
        Cmd::Config { command } => {
            dispatch_config(command.unwrap_or(ConfigCmd::Validate { path: None }), json)
        }
        Cmd::System { command } => {
            dispatch_system(socket, command.unwrap_or(SystemCmd::Status), json)
        }
        Cmd::Previous { evidence } => previous::previous(json, evidence.as_deref()),
        Cmd::RecordPressure => previous::record(),
        Cmd::Doctor => dispatch_doctor(socket, json),
        Cmd::Diagnose {
            profile,
            duration_secs,
            facets,
            out,
        } => dispatch_diagnose(socket, profile, duration_secs, facets, out.as_deref(), json),
        Cmd::Vista => {
            let mut client = owner_client(socket, control_caps()).map_err(connect_err)?;
            client
                .command(tessera_protocol::Command::ToggleVista)
                .map_err(io_err)?;
            Ok(receipt("toggled vista", json))
        }
        Cmd::Events => {
            run_stream(socket, None, json)?;
            Ok(String::new())
        }
        Cmd::Completions { shell } => {
            shell.generate(&mut std::io::stdout());
            Ok(String::new())
        }
        Cmd::Quit => {
            let mut client = owner_client(socket, control_caps()).map_err(connect_err)?;
            client
                .command(tessera_protocol::Command::Quit)
                .map_err(io_err)?;
            Ok(receipt("quit requested", json))
        }
    }
}

fn dispatch_entry(socket: &Path, command: cli::EntryCmd, json: bool) -> Result<String, CliError> {
    match command {
        cli::EntryCmd::List => {
            let mut client = owner_client(socket, control_caps()).map_err(connect_err)?;
            let entries = client.list_entries().map_err(io_err)?;
            if json {
                serde_json::to_string_pretty(&entries).map_err(|e| CliError::Io(e.to_string()))
            } else {
                Ok(entries
                    .iter()
                    .map(|e| format!("{:<32} [{:?}/{:?}] {}", e.id, e.kind, e.risk, e.summary))
                    .collect::<Vec<_>>()
                    .join("\n"))
            }
        }
        cli::EntryCmd::Context => {
            let mut client = owner_client(socket, query_caps()).map_err(connect_err)?;
            let context = client.get_desktop_context().map_err(io_err)?;
            serde_json::to_string_pretty(&context).map_err(|e| CliError::Io(e.to_string()))
        }
        cli::EntryCmd::Call {
            id,
            params,
            expected_revision,
        } => {
            let parsed_params: serde_json::Value = match params {
                Some(raw) => serde_json::from_str(&raw)
                    .map_err(|e| CliError::Io(format!("invalid JSON params: {e}")))?,
                None => serde_json::json!({}),
            };
            let mut client = owner_client(socket, control_caps()).map_err(connect_err)?;
            let (invoked_id, risk, result) = client
                .invoke_entry(id, parsed_params, expected_revision)
                .map_err(io_err)?;
            if json {
                serde_json::to_string_pretty(&serde_json::json!({
                    "id": invoked_id,
                    "risk": risk,
                    "result": result,
                }))
                .map_err(|e| CliError::Io(e.to_string()))
            } else {
                Ok(format!(
                    "{invoked_id} ({risk:?}): {}",
                    serde_json::to_string(&result).unwrap_or_default()
                ))
            }
        }
    }
}

fn dispatch_nora(socket: &Path, args: Vec<String>, json: bool) -> Result<String, CliError> {
    let exe = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|dir| dir.join("tessera-nora")))
        .filter(|p| p.exists())
        .unwrap_or_else(|| std::path::PathBuf::from("tessera-nora"));
    let mut cmd = std::process::Command::new(&exe);
    cmd.arg("--socket").arg(socket);
    if json {
        cmd.arg("--json");
    }
    let interactive = args.is_empty();
    cmd.args(args);
    if interactive {
        let status = cmd.status().map_err(|e| {
            CliError::Io(format!(
                "failed to launch tessera-nora ({}): {e}",
                exe.display()
            ))
        })?;
        if !status.success() {
            return Err(CliError::Io(format!("tessera-nora exited with {status}")));
        }
        return Ok(String::new());
    }
    let output = cmd.output().map_err(|e| {
        CliError::Io(format!(
            "failed to launch tessera-nora ({}): {e}",
            exe.display()
        ))
    })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let msg = if !stderr.is_empty() { stderr } else { stdout };
        return Err(CliError::Io(msg));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_string())
}

fn dispatch_config(command: ConfigCmd, json: bool) -> Result<String, CliError> {
    let resolve_path = |path: Option<std::path::PathBuf>| {
        path.or_else(tessera_config::default_path).ok_or_else(|| {
            CliError::Fs(
                "$XDG_CONFIG_HOME and HOME are unset; provide an explicit config path".into(),
            )
        })
    };
    match command {
        ConfigCmd::Validate { path } => {
            let path = resolve_path(path)?;
            match tessera_config::load(&path).map_err(config_error)? {
                Some(config) => {
                    // Live reload can retain a prior palette. Offline validation
                    // must report broken references even without a running session.
                    if let Some(error) = config.appearance.theme_error {
                        return Err(CliError::Fs(format!("appearance.theme: {error}")));
                    }
                    if json {
                        Ok(serde_json::json!({
                            "path": path,
                            "schema_version": config.schema_version,
                            "valid": true,
                        })
                        .to_string())
                    } else {
                        Ok(format!(
                            "configuration valid: {} (schema {})",
                            path.display(),
                            config.schema_version
                        ))
                    }
                }
                None => Err(CliError::Fs(format!(
                    "configuration does not exist: {}",
                    path.display()
                ))),
            }
        }
        ConfigCmd::Migrate { path } => {
            let path = resolve_path(path)?;
            match tessera_config::migrate_file(&path).map_err(config_error)? {
                tessera_config::MigrationOutcome::AlreadyCurrent { version, .. } => {
                    if json {
                        Ok(serde_json::json!({
                            "path": path,
                            "schema_version": version,
                            "migrated": false,
                        })
                        .to_string())
                    } else {
                        Ok(format!(
                            "configuration already current: {} (schema {version})",
                            path.display()
                        ))
                    }
                }
                tessera_config::MigrationOutcome::Migrated {
                    backup,
                    from_version,
                    to_version,
                    ..
                } => {
                    if json {
                        Ok(serde_json::json!({
                            "path": path,
                            "backup": backup,
                            "from_schema_version": from_version,
                            "to_schema_version": to_version,
                            "migrated": true,
                        })
                        .to_string())
                    } else if from_version == to_version {
                        Ok(format!(
                            "migrated {} (schema {to_version}); backup: {}",
                            path.display(),
                            backup.display()
                        ))
                    } else {
                        Ok(format!(
                            "migrated {} from schema {from_version} to {to_version}; backup: {}",
                            path.display(),
                            backup.display()
                        ))
                    }
                }
            }
        }
    }
}

fn config_error(error: tessera_config::LoadError) -> CliError {
    match error {
        tessera_config::LoadError::Invalid { path, diagnostics } => CliError::Fs(format!(
            "{}: {}",
            path.display(),
            diagnostics
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; ")
        )),
        other => CliError::Fs(other.to_string()),
    }
}

fn client_command_required() -> CliError {
    CliError::Usage(ParseError::new(
        ParseErrorKind::MissingSubcommand,
        "a domain command is required when using the IPC client",
    ))
}

fn dispatch_display(
    socket: &Path,
    command: Option<DisplayCmd>,
    json: bool,
) -> Result<String, CliError> {
    match command.unwrap_or(DisplayCmd::List) {
        DisplayCmd::List => {
            let mut client = owner_client(socket, query_caps()).map_err(connect_err)?;
            let displays = client.outputs().map_err(io_err)?;
            Ok(render(&displays, json, |value| format_outputs(value)))
        }
        DisplayCmd::Capture { path, region } => {
            let mut client = owner_client(socket, control_caps()).map_err(connect_err)?;
            let path = match path {
                Some(path) => path,
                None => screenshot_path(&tessera_config::default_screenshot_dir())?,
            };
            let (_w, _h, png) = client
                .capture_output_region(region.map(Into::into))
                .map_err(io_err)?;
            std::fs::write(&path, &png).map_err(io_err)?;
            Ok(receipt(format!("display captured → {path}"), json))
        }
        DisplayCmd::Virtual { command } => {
            let to_mode =
                |spec: tessera_desktop::output::ModeSpec| tessera_desktop::output::OutputMode {
                    width: spec.width,
                    height: spec.height,
                    refresh_mhz: spec.refresh_hz.unwrap_or(60).saturating_mul(1_000),
                };
            let parse_mode = |raw: &str| -> Result<tessera_desktop::output::OutputMode, CliError> {
                let spec: tessera_desktop::output::ModeSpec = raw.parse().map_err(|()| {
                    CliError::Io(format!(
                        "invalid display mode '{raw}' (expected WxH or WxH@Hz)"
                    ))
                })?;
                Ok(to_mode(spec))
            };
            let mut client = owner_client(socket, control_caps()).map_err(connect_err)?;
            match command {
                VirtualDisplayCmd::Create {
                    connector,
                    mode,
                    scale,
                    x,
                    y,
                } => {
                    let mode = parse_mode(&mode)?;
                    let logical_origin = match (x, y) {
                        (Some(x), Some(y)) => Some(tessera_primitives::Point { x, y }),
                        (Some(x), None) => Some(tessera_primitives::Point { x, y: 0 }),
                        (None, Some(y)) => Some(tessera_primitives::Point { x: 0, y }),
                        (None, None) => None,
                    };
                    let spec = tessera_desktop::output::VirtualOutputSpec {
                        connector,
                        mode,
                        scale: tessera_desktop::output::Scale(scale),
                        logical_origin,
                        persistent: true,
                    };
                    if let Err(reason) = spec.validate() {
                        return Err(CliError::Io(reason.to_owned()));
                    }
                    let output = client.create_virtual_output(spec).map_err(io_err)?;
                    Ok(render(&output, json, |created| {
                        format!(
                            "virtual display {} ({}x{}@{}.{:03}Hz)",
                            created.connector,
                            mode.width,
                            mode.height,
                            mode.refresh_mhz / 1_000,
                            mode.refresh_mhz % 1_000,
                        )
                    }))
                }
                VirtualDisplayCmd::Resize {
                    connector,
                    mode,
                    scale,
                    x,
                    y,
                } => {
                    let mode = parse_mode(&mode)?;
                    let logical_origin = match (x, y) {
                        (Some(x), Some(y)) => Some(tessera_primitives::Point { x, y }),
                        (Some(x), None) => Some(tessera_primitives::Point { x, y: 0 }),
                        (None, Some(y)) => Some(tessera_primitives::Point { x: 0, y }),
                        (None, None) => None,
                    };
                    let output = client
                        .resize_virtual_output(
                            connector,
                            mode,
                            scale.map(tessera_desktop::output::Scale),
                            logical_origin,
                        )
                        .map_err(io_err)?;
                    Ok(render(&output, json, |resized| {
                        format!(
                            "virtual display {} resized ({}x{}@{}.{:03}Hz)",
                            resized.connector,
                            mode.width,
                            mode.height,
                            mode.refresh_mhz / 1_000,
                            mode.refresh_mhz % 1_000,
                        )
                    }))
                }
                VirtualDisplayCmd::Destroy { connector } => {
                    let destroyed = client.destroy_virtual_output(connector).map_err(io_err)?;
                    Ok(receipt(
                        format!("destroyed virtual display {destroyed}"),
                        json,
                    ))
                }
            }
        }
        DisplayCmd::Confirm => {
            let mut client = owner_client(socket, control_caps()).map_err(connect_err)?;
            client
                .apply_settings(
                    None,
                    tessera_desktop::settings::SettingsAction::ConfirmDisplay,
                )
                .map_err(io_err)?;
            Ok(receipt("display settings confirmed", json))
        }
        DisplayCmd::Topology { topology } => {
            let mut client = owner_client(socket, control_caps()).map_err(connect_err)?;
            client
                .apply_settings(
                    None,
                    tessera_desktop::settings::SettingsAction::SetDisplayTopology {
                        topology: topology.into(),
                    },
                )
                .map_err(io_err)?;
            let name = match topology {
                TopologyArg::Auto => "auto",
                TopologyArg::Extend => "extend",
                TopologyArg::Mirror => "mirror",
            };
            Ok(receipt(format!("display topology → {name}"), json))
        }
        DisplayCmd::Role {
            connector,
            role,
            source,
        } => {
            let mut client = owner_client(socket, control_caps()).map_err(connect_err)?;
            let outputs = client.outputs().map_err(io_err)?;
            let index = outputs
                .iter()
                .position(|output| output.connector == connector)
                .ok_or_else(|| CliError::Io(format!("display '{connector}' is not connected")))?;
            let output = &outputs[index];
            let mode = tessera_desktop::output::ModeSpec {
                width: output.geometry.mode.width,
                height: output.geometry.mode.height,
                refresh_hz: Some(output.geometry.mode.refresh_mhz.saturating_add(500) / 1_000),
            };
            // A mirror's `geometry.scale`/`logical_origin` are the source's,
            // not its own. When leaving the mirror role, let the backend and
            // policy pick its native scale/position instead of pinning the
            // source's rectangle onto a second output.
            let (current_scale, current_position) = if output.role.is_mirror() {
                (None, None)
            } else {
                (
                    Some(f64::from(output.geometry.scale.as_f32())),
                    Some(output.geometry.logical_origin),
                )
            };
            let (role, mode, scale, position, primary) = match role {
                RoleArg::Automatic => (
                    None,
                    Some(mode),
                    current_scale,
                    current_position,
                    index == 0,
                ),
                RoleArg::Extend => (
                    Some(tessera_desktop::output::OutputRole::Extend),
                    Some(mode),
                    current_scale,
                    current_position,
                    index == 0,
                ),
                RoleArg::Mirror => {
                    let source = source.ok_or_else(|| {
                        CliError::Io("--source is required for a mirror role".into())
                    })?;
                    if source == connector {
                        return Err(CliError::Io("an output cannot mirror itself".into()));
                    }
                    if !outputs.iter().any(|candidate| {
                        candidate.connector == source
                            && candidate.kind.is_physical()
                            && !candidate.role.is_mirror()
                    }) {
                        return Err(CliError::Io(format!(
                            "mirror source '{source}' is not a connected extended display"
                        )));
                    }
                    (
                        Some(tessera_desktop::output::OutputRole::Mirror { source }),
                        Some(mode),
                        None,
                        None,
                        false,
                    )
                }
            };
            client
                .apply_settings(
                    None,
                    tessera_desktop::settings::SettingsAction::SetDisplay {
                        settings: tessera_desktop::settings::DisplaySettings {
                            connector: connector.clone(),
                            role,
                            mode,
                            scale,
                            position,
                            primary,
                            vrr: None,
                            tentative: true,
                        },
                    },
                )
                .map_err(io_err)?;
            Ok(receipt(format!("display {connector} role updated"), json))
        }
    }
}

fn dispatch_window(
    socket: &Path,
    command: Option<WindowCmd>,
    json: bool,
) -> Result<String, CliError> {
    match command.unwrap_or(WindowCmd::List) {
        WindowCmd::List => {
            let mut client = owner_client(socket, query_caps()).map_err(connect_err)?;
            let windows = client.windows().map_err(io_err)?;
            Ok(render(&windows, json, |value| format_windows(value)))
        }
        WindowCmd::Focus { id } => {
            let mut client = owner_client(socket, control_caps()).map_err(connect_err)?;
            client
                .command(tessera_protocol::Command::Focus {
                    id: tessera_desktop::window::WindowId(id),
                    reveal: true,
                })
                .map_err(io_err)?;
            Ok(receipt(format!("focused {id}"), json))
        }
        WindowCmd::Minimize { id } => {
            let mut client = owner_client(socket, control_caps()).map_err(connect_err)?;
            client
                .command(tessera_protocol::Command::Minimize {
                    id: tessera_desktop::window::WindowId(id),
                })
                .map_err(io_err)?;
            Ok(receipt(format!("minimized {id}"), json))
        }
        WindowCmd::AlwaysOnTop { id, state } => {
            let mut client = owner_client(socket, control_caps()).map_err(connect_err)?;
            let on_top = bool::from(state);
            client
                .command(tessera_protocol::Command::SetAlwaysOnTop {
                    id: tessera_desktop::window::WindowId(id),
                    on_top,
                })
                .map_err(io_err)?;
            Ok(receipt(format!("always-on-top {on_top} for {id}"), json))
        }
        WindowCmd::Fullscreen { id, state } => {
            let mut client = owner_client(socket, control_caps()).map_err(connect_err)?;
            let fullscreen = bool::from(state);
            client
                .command(tessera_protocol::Command::SetFullscreen {
                    id: tessera_desktop::window::WindowId(id),
                    fullscreen,
                })
                .map_err(io_err)?;
            Ok(receipt(format!("fullscreen {fullscreen} for {id}"), json))
        }
        WindowCmd::Close { id } => {
            let mut client = owner_client(socket, control_caps()).map_err(connect_err)?;
            client
                .command(tessera_protocol::Command::Close {
                    id: tessera_desktop::window::WindowId(id),
                })
                .map_err(io_err)?;
            Ok(receipt(format!("close requested for {id}"), json))
        }
        WindowCmd::Geometry {
            id,
            x,
            y,
            width,
            height,
        } => {
            let mut client = owner_client(socket, control_caps()).map_err(connect_err)?;
            let rect = tessera_primitives::Rect::new(x, y, width, height);
            client
                .set_window_geometry(tessera_desktop::window::WindowId(id), rect)
                .map_err(io_err)?;
            Ok(receipt(
                format!("set window {id} geometry to {x},{y} {width}x{height}"),
                json,
            ))
        }
    }
}

fn dispatch_workspace(
    socket: &Path,
    command: Option<WorkspaceCmd>,
    json: bool,
) -> Result<String, CliError> {
    match command.unwrap_or(WorkspaceCmd::List) {
        WorkspaceCmd::List => {
            let mut client = owner_client(socket, query_caps()).map_err(connect_err)?;
            let workspaces = client.workspaces().map_err(io_err)?;
            Ok(render(&workspaces, json, format_workspaces))
        }
        WorkspaceCmd::Switch { target } => {
            let mut client = owner_client(socket, control_caps()).map_err(connect_err)?;
            match target {
                WorkspaceTarget::Id(id) => {
                    client
                        .switch_workspace_to(tessera_desktop::workspace::WorkspaceId(id))
                        .map_err(io_err)?;
                    Ok(receipt(format!("switched to workspace {id}"), json))
                }
                WorkspaceTarget::Next => {
                    let direction = tessera_desktop::workspace::Switch::Next;
                    client.switch_workspace(direction).map_err(io_err)?;
                    Ok(receipt(format!("switched {direction:?}"), json))
                }
                WorkspaceTarget::Previous => {
                    let direction = tessera_desktop::workspace::Switch::Prev;
                    client.switch_workspace(direction).map_err(io_err)?;
                    Ok(receipt(format!("switched {direction:?}"), json))
                }
            }
        }
        WorkspaceCmd::MoveWindow { window, workspace } => {
            let mut client = owner_client(socket, control_caps()).map_err(connect_err)?;
            client
                .command(tessera_protocol::Command::MoveToWorkspace {
                    window: tessera_desktop::window::WindowId(window),
                    workspace: tessera_desktop::workspace::WorkspaceId(workspace),
                })
                .map_err(io_err)?;
            Ok(receipt(
                format!("moved window {window} to workspace {workspace}"),
                json,
            ))
        }
    }
}

fn dispatch_notification(
    socket: &Path,
    command: Option<NotificationCmd>,
    json: bool,
) -> Result<String, CliError> {
    match command.unwrap_or(NotificationCmd::List) {
        NotificationCmd::List => {
            let mut client = owner_client(socket, query_caps()).map_err(connect_err)?;
            let notifications = client.notifications().map_err(io_err)?;
            Ok(render(&notifications, json, |value| {
                format_notifications(value)
            }))
        }
        NotificationCmd::Send { summary, body } => {
            let mut client = owner_client(socket, control_caps()).map_err(connect_err)?;
            client
                .notify(summary, body.unwrap_or_default(), None)
                .map_err(io_err)?;
            Ok(receipt("notification sent", json))
        }
        NotificationCmd::Dismiss { id } => {
            let mut client = owner_client(socket, control_caps()).map_err(connect_err)?;
            client.dismiss_notification(id).map_err(io_err)?;
            Ok(receipt(format!("dismissed {id}"), json))
        }
    }
}

fn dispatch_journal(
    socket: &Path,
    command: Option<JournalCmd>,
    json: bool,
) -> Result<String, CliError> {
    match command.unwrap_or(JournalCmd::List {
        since: None,
        topics: Vec::new(),
    }) {
        JournalCmd::List { since, topics } => {
            let mut client = owner_client(socket, query_caps()).map_err(connect_err)?;
            let filter = (!topics.is_empty()).then_some(topics);
            let snapshot = client
                .journal_filtered(since.unwrap_or(0), filter)
                .map_err(io_err)?;
            Ok(render(&snapshot, json, format_journal))
        }
        JournalCmd::Follow { topics } => {
            let filter = (!topics.is_empty()).then_some(topics);
            run_stream(socket, Some(filter), json)?;
            Ok(String::new())
        }
    }
}

fn dispatch_system(socket: &Path, command: SystemCmd, json: bool) -> Result<String, CliError> {
    let (action, acknowledgement) = match command {
        SystemCmd::Status => {
            let mut client = owner_client(socket, query_caps()).map_err(connect_err)?;
            let status = client.system_status().map_err(io_err)?;
            return Ok(render(&status, json, format_system_status));
        }
        SystemCmd::FrameStats { watch_ms } => {
            let mut client = owner_client(socket, query_caps()).map_err(connect_err)?;
            let mut sampler = sys_metrics::HostMetricsSampler::new();
            if let Some(interval_ms) = watch_ms {
                return run_frame_stats_watch(&mut client, &mut sampler, interval_ms, json);
            }
            let frame = client.frame_stats().map_err(io_err)?;
            let host = sampler.sample(frame.compositor_pid);
            let report = FrameStatsReport {
                ts_ms: unix_now_ms(),
                frame,
                host,
            };
            return Ok(render(&report, json, format_frame_stats_report));
        }
        SystemCmd::Mute => (tessera_protocol::SystemAction::ToggleMute, "mute toggled"),
        SystemCmd::StepVolume { delta } => (
            tessera_protocol::SystemAction::StepVolume { delta },
            "volume step queued",
        ),
        SystemCmd::Volume { level } => (
            tessera_protocol::SystemAction::SetVolume { level },
            "volume change queued",
        ),
        SystemCmd::AudioOutput { name } => (
            tessera_protocol::SystemAction::SetAudioOutput { name },
            "audio output change queued",
        ),
        SystemCmd::AudioProfile { device, profile } => (
            tessera_protocol::SystemAction::SetAudioProfile { device, profile },
            "audio profile change queued",
        ),
        SystemCmd::MicMute => (
            tessera_protocol::SystemAction::ToggleMicrophoneMute,
            "microphone mute toggled",
        ),
        SystemCmd::MicVolume { level } => (
            tessera_protocol::SystemAction::SetMicrophoneVolume { level },
            "microphone volume change queued",
        ),
        SystemCmd::AudioInput { name } => (
            tessera_protocol::SystemAction::SetAudioInput { name },
            "audio input change queued",
        ),
        SystemCmd::Brightness { level } => (
            tessera_protocol::SystemAction::SetBrightness { level },
            "brightness change queued",
        ),
        SystemCmd::Wifi { state } => (
            tessera_protocol::SystemAction::SetWifi {
                enabled: state.into(),
            },
            "Wi-Fi change queued",
        ),
        SystemCmd::Bluetooth { state } => (
            tessera_protocol::SystemAction::SetBluetooth {
                enabled: state.into(),
            },
            "Bluetooth change queued",
        ),
        SystemCmd::DoNotDisturb { state } => (
            tessera_protocol::SystemAction::SetDoNotDisturb {
                enabled: state.into(),
            },
            "Do Not Disturb change queued",
        ),
        SystemCmd::PowerProfile { name } => (
            tessera_protocol::SystemAction::SetPowerProfile { name },
            "power profile change queued",
        ),
        SystemCmd::Suspend => (tessera_protocol::SystemAction::Suspend, "system suspending"),
        SystemCmd::Reboot => (tessera_protocol::SystemAction::Reboot, "system rebooting"),
        SystemCmd::PowerOff => (
            tessera_protocol::SystemAction::PowerOff,
            "system powering off",
        ),
    };
    let mut client = owner_client(socket, control_caps()).map_err(connect_err)?;
    client.apply_system_action(action).map_err(io_err)?;
    Ok(receipt(acknowledgement, json))
}

fn dispatch_permissions(
    socket: &Path,
    action: PermissionsCmd,
    json: bool,
) -> Result<String, CliError> {
    match action {
        PermissionsCmd::List => {
            let mut client = Client::connect_scoped(
                socket,
                query_caps(),
                tessera_protocol::LOCAL_AGENT_ADMIN_SCOPE,
            )
            .map_err(connect_err)?;
            let principals = client.agent_principals().map_err(io_err)?;
            let grants = client.agent_grants(None).map_err(io_err)?;
            #[derive(Serialize)]
            struct PermissionsView {
                principals: Vec<tessera_protocol::AgentPrincipalInfo>,
                grants: Vec<tessera_protocol::AgentGrantInfo>,
            }
            let view = PermissionsView { principals, grants };
            Ok(render(&view, json, |view| {
                format_permissions(&view.principals, &view.grants)
            }))
        }
        PermissionsCmd::Revoke { principal, op } => {
            let mut client = Client::connect_scoped(
                socket,
                control_caps(),
                tessera_protocol::LOCAL_AGENT_ADMIN_SCOPE,
            )
            .map_err(connect_err)?;
            client.revoke_agent_grant(&principal, op).map_err(io_err)?;
            Ok(receipt(
                format!("revoked the {op:?} grant for {principal}"),
                json,
            ))
        }
        PermissionsCmd::Forget { principal } => {
            let mut client = Client::connect_scoped(
                socket,
                control_caps(),
                tessera_protocol::LOCAL_AGENT_ADMIN_SCOPE,
            )
            .map_err(connect_err)?;
            client.forget_agent_principal(&principal).map_err(io_err)?;
            Ok(receipt(format!("forgot principal {principal}"), json))
        }
        PermissionsCmd::Rename { principal, label } => {
            let mut client = Client::connect_scoped(
                socket,
                control_caps(),
                tessera_protocol::LOCAL_AGENT_ADMIN_SCOPE,
            )
            .map_err(connect_err)?;
            client
                .rename_agent_principal(&principal, label.as_deref())
                .map_err(io_err)?;
            let message = match label {
                Some(label) => format!("renamed {principal} to '{label}'"),
                None => format!("cleared the label of {principal}"),
            };
            Ok(receipt(message, json))
        }
        PermissionsCmd::SetCeiling {
            principal,
            pregrant,
            gated,
        } => {
            let mut client = Client::connect_scoped(
                socket,
                control_caps(),
                tessera_protocol::LOCAL_AGENT_ADMIN_SCOPE,
            )
            .map_err(connect_err)?;
            client
                .set_agent_ceiling(&principal, pregrant, gated)
                .map_err(io_err)?;
            Ok(receipt(
                format!("replaced the ceiling of {principal}"),
                json,
            ))
        }
        PermissionsCmd::Register {
            label,
            pregrant,
            gated,
        } => {
            let mut client = Client::connect_scoped(
                socket,
                control_caps(),
                tessera_protocol::LOCAL_AGENT_ADMIN_SCOPE,
            )
            .map_err(connect_err)?;
            let (principal, credential) = client
                .register_agent(label.as_deref(), pregrant, gated)
                .map_err(io_err)?;
            #[derive(Serialize)]
            struct Registered {
                principal: String,
                credential: String,
            }
            impl Drop for Registered {
                fn drop(&mut self) {
                    use zeroize::Zeroize as _;
                    self.credential.zeroize();
                }
            }
            let registered = Registered {
                principal,
                credential,
            };
            Ok(render(&registered, json, |registered| {
                format!(
                    "registered {}\ncredential: {}\nplant it in the agent identity store",
                    registered.principal, registered.credential
                )
            }))
        }
    }
}

fn format_permissions(
    principals: &[tessera_protocol::AgentPrincipalInfo],
    grants: &[tessera_protocol::AgentGrantInfo],
) -> String {
    if principals.is_empty() {
        return "no paired agents".into();
    }
    let mut out = String::new();
    for principal in principals {
        match &principal.label {
            Some(label) => out.push_str(&format!("{label} ({})\n", principal.principal)),
            None => out.push_str(&format!("{}\n", principal.principal)),
        }
        let pregranted = op_names(&principal.pregranted);
        let gated = op_names(&principal.gated);
        out.push_str(&format!(
            "  ceiling: {pregranted}{}\n",
            if gated.is_empty() {
                String::new()
            } else {
                format!(" (gated: {gated})")
            }
        ));
        let own = grants
            .iter()
            .filter(|grant| grant.principal == principal.principal)
            .collect::<Vec<_>>();
        if own.is_empty() {
            out.push_str("  grants: none\n");
        } else {
            out.push_str("  grants:\n");
            for grant in own {
                out.push_str(&format!("    {:?}: {:?}\n", grant.op, grant.decision));
            }
        }
    }
    out.trim_end().to_string()
}

fn op_names(ops: &[tessera_protocol::ActorCapability]) -> String {
    ops.iter()
        .map(|op| format!("{op:?}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn dispatch_interaction_domain(
    socket: &Path,
    action: InteractionDomainCmd,
    json: bool,
) -> Result<String, CliError> {
    let caps = ConnectionCapabilities {
        query: true,
        control: true,
        input: false,
        session: true,
        interaction_domain: true,
    };
    let mut client = Client::connect_scoped(
        socket,
        caps,
        tessera_protocol::LOCAL_INTERACTION_DOMAIN_ADMIN_SCOPE,
    )
    .map_err(connect_err)?;
    match action {
        InteractionDomainCmd::List => {
            let snapshot = client.interaction_domains().map_err(io_err)?;
            Ok(render(&snapshot, json, format_interaction_domains))
        }
        InteractionDomainCmd::Create { label } => {
            let result = client
                .interaction_domain_action(InteractionDomainAction::Create {
                    label,
                    capabilities: SeatCapabilities::POINTER_KEYBOARD,
                    output: Some(VirtualOutput::DEFAULT_AGENT),
                })
                .map_err(io_err)?;
            format_interaction_domain_action(result, json)
        }
        InteractionDomainCmd::Pause { interaction_domain } => {
            let interaction_domain = validate_interaction_domain_id(interaction_domain)?;
            let snapshot = client.interaction_domains().map_err(io_err)?;
            let result = client
                .interaction_domain_action(InteractionDomainAction::Transact {
                    expected_revision: Some(snapshot.revision),
                    mutations: vec![InteractionDomainMutation::SetState {
                        interaction_domain,
                        state: InteractionDomainState::Paused,
                    }],
                })
                .map_err(io_err)?;
            format_interaction_domain_action(result, json)
        }
        InteractionDomainCmd::Resume { interaction_domain } => {
            let interaction_domain = validate_interaction_domain_id(interaction_domain)?;
            let snapshot = client.interaction_domains().map_err(io_err)?;
            let result = client
                .interaction_domain_action(InteractionDomainAction::Transact {
                    expected_revision: Some(snapshot.revision),
                    mutations: vec![InteractionDomainMutation::SetState {
                        interaction_domain,
                        state: InteractionDomainState::Active,
                    }],
                })
                .map_err(io_err)?;
            format_interaction_domain_action(result, json)
        }
        InteractionDomainCmd::Transfer {
            window,
            interaction_domain,
            no_mirror,
        } => {
            let interaction_domain = validate_interaction_domain_id(interaction_domain)?;
            let window = tessera_desktop::window::WindowId(window);
            let snapshot = client.interaction_domains().map_err(io_err)?;
            let result = client
                .interaction_domain_action(InteractionDomainAction::Transact {
                    expected_revision: Some(snapshot.revision),
                    mutations: vec![InteractionDomainMutation::TransferWindow {
                        window,
                        target: interaction_domain,
                        retain_source_as_observer: !no_mirror,
                        expected_members: None,
                    }],
                })
                .map_err(io_err)?;
            format_interaction_domain_action(result, json)
        }
        InteractionDomainCmd::Launch {
            interaction_domain,
            desktop_id,
        } => {
            let interaction_domain = validate_interaction_domain_id(interaction_domain)?;
            client
                .launch_in_interaction_domain(interaction_domain, desktop_id.clone())
                .map_err(io_err)?;
            Ok(receipt(
                format!(
                    "launch of {desktop_id} queued in Interaction Domain {}",
                    interaction_domain.0
                ),
                json,
            ))
        }
        InteractionDomainCmd::Capture {
            interaction_domain,
            path,
            region,
        } => {
            let interaction_domain = validate_interaction_domain_id(interaction_domain)?;
            let capture = client
                .capture_interaction_domain(interaction_domain, region.map(Into::into))
                .map_err(io_err)?;
            let path = match path {
                Some(p) => std::path::PathBuf::from(p),
                None => interaction_domain_capture_path(
                    &tessera_config::default_screenshot_dir(),
                    interaction_domain,
                )?,
            };
            atomic_write(&path, &capture.png)?;
            if json {
                serde_json::to_string(&serde_json::json!({
                    "interaction_domain": capture.interaction_domain,
                    "width": capture.width,
                    "height": capture.height,
                    "scale_milli": capture.scale_milli,
                    "region": capture.region,
                    "placements": capture.placements,
                    "revision": capture.revision,
                    "path": path,
                }))
                .map_err(|e| CliError::Io(e.to_string()))
            } else {
                Ok(format!(
                    "captured Interaction Domain {} at {}x{} (r{}) → {}",
                    interaction_domain.0,
                    capture.width,
                    capture.height,
                    capture.revision,
                    path.display()
                ))
            }
        }
        InteractionDomainCmd::Revoke {
            interaction_domain,
            fallback,
        } => {
            let interaction_domain = validate_interaction_domain_id(interaction_domain)?;
            let fallback = if fallback == 0 {
                return Err(CliError::InvalidFallbackInteractionDomain(fallback));
            } else {
                InteractionDomainId(fallback)
            };
            let snapshot = client.interaction_domains().map_err(io_err)?;
            let result = client
                .interaction_domain_action(InteractionDomainAction::Revoke {
                    interaction_domain,
                    fallback,
                    expected_revision: Some(snapshot.revision),
                })
                .map_err(io_err)?;
            format_interaction_domain_action(result, json)
        }
    }
}

// ---- streaming subscriptions (kept separate: they don't return a string) --

/// Subscribe to the event stream and print each event as a line until the
/// connection closes. Returns the error that ended the stream.
pub fn run_subscribe(socket: &Path) -> Result<(), CliError> {
    run_stream(socket, None, false)
}

/// Subscribe to the detailed observability event bus and print entries until
/// the connection closes.
pub fn run_subscribe_journal(socket: &Path) -> Result<(), CliError> {
    run_stream(socket, Some(None), false)
}

fn run_stream(
    socket: &Path,
    journal: Option<Option<Vec<tessera_protocol::EventTopic>>>,
    json: bool,
) -> Result<(), CliError> {
    let mut client = owner_client(socket, query_caps()).map_err(connect_err)?;
    if let Some(topics) = journal {
        client
            .subscribe_journal_topics(topics)
            .map_err(|e| CliError::Io(format!("subscribe journal: {e}")))?;
    } else {
        client
            .subscribe()
            .map_err(|e| CliError::Io(format!("subscribe: {e}")))?;
    }
    loop {
        let ev = client
            .next_event()
            .map_err(|e| CliError::Io(format!("event stream ended: {e}")))?;
        if json {
            println!(
                "{}",
                serde_json::to_string(&ev).map_err(|error| CliError::Io(error.to_string()))?
            );
        } else {
            println!("{}", format_event(&ev));
        }
    }
}

// ---- capability constants ----------------------------------------------

fn query_caps() -> ConnectionCapabilities {
    ConnectionCapabilities {
        query: true,
        control: false,
        input: false,
        session: false,
        interaction_domain: false,
    }
}

fn control_caps() -> ConnectionCapabilities {
    ConnectionCapabilities {
        query: true,
        control: true,
        input: false,
        session: true,
        interaction_domain: false,
    }
}

fn owner_client(socket: &Path, caps: ConnectionCapabilities) -> std::io::Result<Client> {
    Client::connect_scoped(socket, caps, tessera_protocol::LOCAL_OWNER_ADMIN_SCOPE)
}

fn connect_err(e: std::io::Error) -> CliError {
    CliError::Connect(e.to_string())
}

fn io_err(e: std::io::Error) -> CliError {
    CliError::Io(e.to_string())
}

fn validate_interaction_domain_id(raw: u64) -> Result<InteractionDomainId, CliError> {
    if raw == 0 {
        return Err(CliError::ZeroInteractionDomainId);
    }
    Ok(InteractionDomainId(raw))
}

// ---- tiny renderer helper: collapse the `if json { } else { }` pattern ---

/// Render a query result as JSON when `json` is set, otherwise hand it to the
/// human-readable formatter. Keeps each dispatcher arm one line of layout.
fn render<T: Serialize>(value: &T, json: bool, human: impl FnOnce(&T) -> String) -> String {
    if json {
        serde_json::to_string(value).unwrap_or_else(|e| format!("{{\"error\":\"serialize: {e}\"}}"))
    } else {
        human(value)
    }
}

/// Render a successful mutation in the same global output mode as queries.
/// A small stable envelope keeps script output machine-readable while the
/// human acknowledgement remains concise.
fn receipt(message: impl Into<String>, json: bool) -> String {
    let message = message.into();
    if json {
        serde_json::json!({ "ok": true, "message": message }).to_string()
    } else {
        message
    }
}

// ---- path helpers --------------------------------------------------------

fn interaction_domain_capture_path(
    dir: &Path,
    interaction_domain: InteractionDomainId,
) -> Result<std::path::PathBuf, CliError> {
    std::fs::create_dir_all(dir).map_err(|e| {
        CliError::Fs(format!(
            "create screenshot directory {}: {e}",
            dir.display()
        ))
    })?;
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    Ok(dir.join(format!(
        "tessera-interaction-domain-{}-{ms}.png",
        interaction_domain.0
    )))
}

/// Generate a timestamped screenshot path and ensure its parent exists.
fn screenshot_path(dir: &Path) -> Result<String, CliError> {
    std::fs::create_dir_all(dir).map_err(|e| {
        CliError::Fs(format!(
            "create screenshot directory {}: {e}",
            dir.display()
        ))
    })?;
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    Ok(dir
        .join(format!("tessera-screenshot-{ms}.png"))
        .to_string_lossy()
        .into_owned())
}

/// Atomically write a capture file: create a mode-`0600` temp file, sync it,
/// then rename. A failed write removes the temp file and never leaves a
/// partial PNG at `path`.
fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), CliError> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)
        .map_err(|e| CliError::Fs(format!("create {}: {e}", parent.display())))?;
    let file_name = path
        .file_name()
        .ok_or_else(|| CliError::Fs(format!("capture path {} has no file name", path.display())))?
        .to_string_lossy();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let temporary = parent.join(format!(".{file_name}.{}.{}.tmp", std::process::id(), nonce));
    let result = (|| {
        let mut file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&temporary)
            .map_err(|e| CliError::Fs(format!("create {}: {e}", temporary.display())))?;
        file.write_all(bytes)
            .map_err(|e| CliError::Fs(format!("write {}: {e}", temporary.display())))?;
        file.sync_all()
            .map_err(|e| CliError::Fs(format!("sync {}: {e}", temporary.display())))?;
        std::fs::rename(&temporary, path).map_err(|e| {
            CliError::Fs(format!(
                "commit capture {} → {}: {e}",
                temporary.display(),
                path.display()
            ))
        })
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

// ---- human-readable formatters ------------------------------------------

fn format_interaction_domain_action(
    result: InteractionDomainActionResult,
    json: bool,
) -> Result<String, CliError> {
    if json {
        return serde_json::to_string(&result).map_err(|e| CliError::Io(e.to_string()));
    }
    Ok(match result {
        InteractionDomainActionResult::Created { bundle } => format!(
            "created Interaction Domain {} with seat {} (r{}); launches use private mount-scoped portals",
            bundle.interaction_domain.0, bundle.seat.0, bundle.revision
        ),
        InteractionDomainActionResult::TransactionCommitted { receipt } => format!(
            "committed {} Interaction Domain mutation(s), r{} → r{}",
            receipt.results.len(),
            receipt.before_revision,
            receipt.after_revision
        ),
        InteractionDomainActionResult::Revoked { receipt } => format!(
            "revoked Interaction Domain {}; {} interaction group(s) returned to Interaction Domain {} (r{})",
            receipt.interaction_domain.0,
            receipt.transferred_groups.len(),
            receipt.fallback.0,
            receipt.revision
        ),
    })
}

fn format_interaction_domains(snapshot: &InteractionDomainSnapshot) -> String {
    let mut out = format!("authority revision {}\n", snapshot.revision);
    for interaction_domain in &snapshot.interaction_domains {
        let seats = snapshot
            .seats
            .iter()
            .filter(|seat| seat.interaction_domain == interaction_domain.id)
            .map(|seat| seat.name.as_str())
            .collect::<Vec<_>>()
            .join(",");
        let windows = snapshot
            .interaction_groups
            .iter()
            .filter(|group| group.control_interaction_domain == interaction_domain.id)
            .map(|group| group.windows.len())
            .sum::<usize>();
        out.push_str(&format!(
            "{:<5} {:<20} {:?} {:?} seats=[{}] windows={}\n",
            interaction_domain.id.0,
            interaction_domain.label,
            interaction_domain.kind,
            interaction_domain.state,
            seats,
            windows
        ));
    }
    out
}

fn format_windows(wins: &[tessera_desktop::window::Window]) -> String {
    if wins.is_empty() {
        return "no windows".into();
    }
    let mut out = String::new();
    for w in wins {
        let title = w.title.as_deref().unwrap_or("<untitled>");
        let app = w.app_id.as_deref().unwrap_or("-");
        let mark = if w.state.activated { "*" } else { " " };
        out.push_str(&format!("{mark}{:<14} {} ({})\n", w.id.0, title, app));
    }
    out
}

fn format_workspaces(snap: &tessera_desktop::workspace::WorkspaceSnapshot) -> String {
    if snap.outputs.is_empty() {
        return "no displays".into();
    }
    let mut out = String::new();
    for o in &snap.outputs {
        out.push_str(&format!("display {} ({})\n", o.id.0, o.connector));
        for (i, ws) in o.workspaces.iter().enumerate() {
            let cur = if o.current == Some(ws.id) { "*" } else { " " };
            out.push_str(&format!(
                "  {cur}{} ws {} ({} window(s))\n",
                i + 1,
                ws.id.0,
                ws.toplevels.len()
            ));
        }
    }
    out
}

fn format_outputs(outs: &[tessera_desktop::output::OutputInfo]) -> String {
    if outs.is_empty() {
        return "no displays".into();
    }
    let mut out = String::new();
    for o in outs {
        let g = &o.geometry;
        let logical = g.logical_size();
        // Surface the output's class (ADR-0188): a `VIRTUAL-*` extend display
        // and an internal panel are what a user needs to tell apart from an
        // ordinary external monitor. `External` is the default and stays
        // unmarked so the common line is unchanged.
        let kind = match o.kind {
            tessera_desktop::output::OutputKind::External => "",
            tessera_desktop::output::OutputKind::Internal => " [internal]",
            tessera_desktop::output::OutputKind::Virtual => " [virtual]",
        };
        let role = match (&o.role, o.role_source) {
            (tessera_desktop::output::OutputRole::Extend, source)
                if source.is_auto() && o.kind.is_physical() =>
            {
                " [auto]".to_owned()
            }
            (tessera_desktop::output::OutputRole::Extend, _) => String::new(),
            (tessera_desktop::output::OutputRole::Mirror { source }, role_source) => {
                if role_source.is_auto() {
                    format!(" [mirror of {source}, auto]")
                } else {
                    format!(" [mirror of {source}]")
                }
            }
        };
        out.push_str(&format!(
            "{}{}{} {}x{}@{}.{:03}Hz scale {:.2} {:?} → logical {}x{}\n",
            o.connector,
            kind,
            role,
            g.mode.width,
            g.mode.height,
            g.mode.refresh_mhz / 1000,
            g.mode.refresh_mhz % 1000,
            g.scale.as_f32(),
            g.transform,
            logical.w,
            logical.h,
        ));
        if !o.available_modes.is_empty() {
            let modes = o
                .available_modes
                .iter()
                .map(|m| {
                    let base = format!(
                        "{}x{}@{}.{:03}Hz",
                        m.width,
                        m.height,
                        m.refresh_mhz / 1000,
                        m.refresh_mhz % 1000,
                    );
                    if m == &g.mode {
                        format!("{base} (current)")
                    } else {
                        base
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            out.push_str(&format!("  modes: {modes}\n"));
        }
    }
    out
}

fn format_notifications(notifications: &[tessera_desktop::notify::Notification]) -> String {
    if notifications.is_empty() {
        return "no notifications".into();
    }
    let mut out = String::new();
    for n in notifications {
        let app = n.app_id.as_deref().unwrap_or("-");
        if n.body.is_empty() {
            out.push_str(&format!("{:<6} {} ({app})\n", n.id, n.summary));
        } else {
            out.push_str(&format!("{:<6} {} — {} ({app})\n", n.id, n.summary, n.body));
        }
    }
    out
}

#[derive(Debug, Clone, Serialize)]
struct FrameStatsReport {
    ts_ms: u64,
    frame: tessera_protocol::FrameStatsSnapshot,
    host: sys_metrics::HostMetricsSnapshot,
}

fn unix_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn run_frame_stats_watch(
    client: &mut Client,
    sampler: &mut sys_metrics::HostMetricsSampler,
    interval_ms: u64,
    json: bool,
) -> Result<String, CliError> {
    use std::io::{IsTerminal as _, Write as _};

    let interval = std::time::Duration::from_millis(interval_ms);
    let is_tty = std::io::stdout().is_terminal();
    let mut stdout = std::io::stdout().lock();

    loop {
        let frame = client.frame_stats().map_err(io_err)?;
        let host = sampler.sample(frame.compositor_pid);
        let report = FrameStatsReport {
            ts_ms: unix_now_ms(),
            frame,
            host,
        };
        if json {
            let line = serde_json::to_string(&report).map_err(|e| CliError::Io(e.to_string()))?;
            if writeln!(stdout, "{line}").is_err() || stdout.flush().is_err() {
                return Ok(String::new());
            }
        } else {
            let body = format_frame_stats_report(&report);
            let res = if is_tty {
                writeln!(stdout, "\x1b[2J\x1b[H{body}")
            } else {
                writeln!(stdout, "{body}\n---")
            };
            if res.is_err() || stdout.flush().is_err() {
                return Ok(String::new());
            }
        }
        std::thread::sleep(interval);
    }
}

fn format_frame_stats_report(report: &FrameStatsReport) -> String {
    let stats = &report.frame;
    let host = &report.host;
    let miss_pct = if stats.total_frames > 0 {
        (stats.budget_miss_frames as f64 * 100.0) / stats.total_frames as f64
    } else {
        0.0
    };
    let w = &stats.path_counts_window;
    let w_total = stats.window_frames.max(1) as f64;
    let mut out = format!(
        "frames: {} (window: {}) | last_path: {}\n\
         budget: {:.2}ms (missed: {}, {:.2}%) | watchdog: {:.1}ms (stalls: {})\n\
         frame time: avg {:.2}ms | p50 {:.2}ms | p95 {:.2}ms | p99 {:.2}ms | max {:.2}ms\n\
         bypass (window): direct {:.0}% ({}) | overlay {:.0}% ({}) | underlay {:.0}% ({}) | composited {:.0}% ({}) | cursor {:.0}% ({})\n\
         stage avg: dispatch-to-render {:.2}ms | cursor {:.2}ms | shell {:.2}ms | acquire {:.2}ms | render {:.2}ms | submit {:.2}ms | commit {:.2}ms | sync_wait {:.2}ms\n\
         stage max: dispatch-to-render {:.2}ms | cursor {:.2}ms | shell {:.2}ms | acquire {:.2}ms | render {:.2}ms | submit {:.2}ms | commit {:.2}ms | sync_wait {:.2}ms",
        stats.total_frames,
        stats.window_frames,
        if stats.last_path.is_empty() {
            "unknown"
        } else {
            stats.last_path.as_str()
        },
        stats.refresh_budget_us as f64 / 1000.0,
        stats.budget_miss_frames,
        miss_pct,
        stats.watchdog_budget_us as f64 / 1000.0,
        stats.stall_frames,
        stats.avg_us as f64 / 1000.0,
        stats.p50_us as f64 / 1000.0,
        stats.p95_us as f64 / 1000.0,
        stats.p99_us as f64 / 1000.0,
        stats.max_us as f64 / 1000.0,
        (w.direct_scanout as f64 * 100.0) / w_total,
        w.direct_scanout,
        (w.overlay as f64 * 100.0) / w_total,
        w.overlay,
        (w.underlay as f64 * 100.0) / w_total,
        w.underlay,
        (w.composited as f64 * 100.0) / w_total,
        w.composited,
        (w.cursor_only as f64 * 100.0) / w_total,
        w.cursor_only,
        stats.stage_avg.dispatch_to_render_us as f64 / 1000.0,
        stats.stage_avg.cursor_us as f64 / 1000.0,
        stats.stage_avg.shell_us as f64 / 1000.0,
        stats.stage_avg.acquire_us as f64 / 1000.0,
        stats.stage_avg.render_us as f64 / 1000.0,
        stats.stage_avg.submit_us as f64 / 1000.0,
        stats.stage_avg.commit_us as f64 / 1000.0,
        stats.stage_avg.sync_wait_us as f64 / 1000.0,
        stats.stage_max.dispatch_to_render_us as f64 / 1000.0,
        stats.stage_max.cursor_us as f64 / 1000.0,
        stats.stage_max.shell_us as f64 / 1000.0,
        stats.stage_max.acquire_us as f64 / 1000.0,
        stats.stage_max.render_us as f64 / 1000.0,
        stats.stage_max.submit_us as f64 / 1000.0,
        stats.stage_max.commit_us as f64 / 1000.0,
        stats.stage_max.sync_wait_us as f64 / 1000.0,
    );

    if stats.retry_frames > 0 {
        out.push_str(&format!(
            "\nretries: {} (max streak: {})",
            stats.retry_frames, stats.max_retry_streak
        ));
    }
    if stats.target_px_window > 0 {
        use std::fmt::Write as _;
        let pct = |px: u64| px as f64 * 100.0 / stats.target_px_window as f64;
        let _ = write!(
            out,
            "\nGPU targets (window): damage {:.1}% | repaint {:.1}%",
            pct(stats.damage_px_window),
            pct(stats.repaint_px_window)
        );
    }

    let cpu_str = match (host.cpu_busy_pct, host.cpu_iowait_pct) {
        (Some(busy), Some(io)) => format!("{busy:.1}% (iowait {io:.1}%)"),
        (Some(busy), None) => format!("{busy:.1}%"),
        _ => "n/a".into(),
    };
    let psi_str = format!(
        "cpu={}/mem={}/io={}",
        host.psi_cpu_some_avg10
            .map_or_else(|| "n/a".into(), |v| format!("{v:.1}%")),
        host.psi_mem_some_avg10
            .map_or_else(|| "n/a".into(), |v| format!("{v:.1}%")),
        host.psi_io_some_avg10
            .map_or_else(|| "n/a".into(), |v| format!("{v:.1}%")),
    );
    let gpu_str = match (
        host.gpu_freq_cur_mhz,
        host.gpu_freq_max_mhz,
        host.gpu_busy_pct,
        host.compositor_gpu_render_pct,
    ) {
        (Some(cur), Some(max), _, Some(ren)) => {
            format!("{cur}/{max} MHz (compositor render {ren:.1}%)")
        }
        (Some(cur), Some(max), Some(busy), None) => format!("{cur}/{max} MHz (busy {busy:.1}%)"),
        (Some(cur), Some(max), None, None) => format!("{cur}/{max} MHz"),
        (Some(cur), None, _, _) => format!("{cur} MHz"),
        (None, _, Some(busy), _) => format!("busy {busy:.1}%"),
        (None, _, None, Some(ren)) => format!("compositor render {ren:.1}%"),
        _ => "n/a".into(),
    };
    let mem_str = match (host.mem_used_mib, host.mem_total_mib, host.swap_used_mib) {
        (Some(used), Some(total), Some(swap)) => format!("{used}/{total} MiB (swap {swap} MiB)"),
        (Some(used), Some(total), None) => format!("{used}/{total} MiB"),
        _ => "n/a".into(),
    };
    let rss_str = match (host.compositor_rss_kib, host.compositor_vmlck_kib) {
        (Some(rss), Some(lck)) => {
            format!("{} MiB (locked {} MiB)", rss / 1024, lck / 1024)
        }
        (Some(rss), None) => format!("{} MiB", rss / 1024),
        _ => "n/a".into(),
    };
    out.push_str(&format!(
        "\nhost: cpu {cpu_str} | psi(10s) {psi_str} | gpu {gpu_str}\n\
         memory: {mem_str} | compositor rss {rss_str}"
    ));

    if host.pressure.is_some() {
        out.push_str(&format!("\n{}", host.pressure_line()));
    }
    if let Some(frame) = host.frame_thread {
        out.push_str(&format!(
            "\nframe thread: {} | rt priority {} | nice {}",
            frame.policy_name(),
            frame.realtime_priority,
            frame.nice,
        ));
        if let Some(us) = frame.runqueue_wait_delta_us {
            out.push_str(&format!(
                " | runnable wait since sample {:.2}ms",
                us as f64 / 1000.0
            ));
        }
    }
    for sample in &stats.output_flips {
        let timing = |us: Option<u64>| {
            us.map_or_else(|| "n/a".into(), |us| format!("{:.2}ms", us as f64 / 1000.0))
        };
        out.push_str(&format!(
            "\n{} (CRTC {}) | flip #{} | commit-to-flip {} | flip interval {}",
            sample.connector,
            sample.crtc,
            sample.sequence,
            timing(sample.commit_to_flip_us),
            timing(sample.interval_us),
        ));
        if sample.intervals.samples > 0 {
            out.push_str(&format!(
                " | flip interval p99 {:.2}ms max {:.2}ms ({} samples)",
                sample.intervals.p99_us as f64 / 1000.0,
                sample.intervals.max_us as f64 / 1000.0,
                sample.intervals.samples,
            ));
        }
        if let Some(gap) = sample.last_vblank_gap {
            out.push_str(&format!(
                " | last multi-vblank interval {:.2}ms ({} vblanks, flip #{})",
                gap.interval_us as f64 / 1000.0,
                gap.vblanks,
                gap.sequence,
            ));
        }
    }

    for (output, planes) in &stats.plane_inventory {
        use std::fmt::Write as _;
        let underlay = if planes.auxiliary == 0 {
            "no-aux-plane"
        } else if planes.below_primary == 0 {
            "no-lower-zpos"
        } else if planes.underlay_capable == 0 {
            "no-primary-alpha"
        } else {
            "candidate-dependent"
        };
        let _ = write!(
            out,
            "\n{output} auxiliary planes: {} | NV12 {} | P010 {} | underlay {} ({underlay})",
            planes.auxiliary, planes.nv12, planes.p010, planes.underlay_capable
        );
    }
    let rej = &stats.plane_rejections;
    if rej.direct_current_block.is_some()
        || !rej.direct.is_empty()
        || !rej.overlay.is_empty()
        || !rej.underlay.is_empty()
    {
        use std::fmt::Write as _;
        let fmt_top = |map: &std::collections::BTreeMap<String, u64>| -> String {
            if map.is_empty() {
                return "none".into();
            }
            let mut items: Vec<_> = map.iter().collect();
            items.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
            items
                .into_iter()
                .take(5)
                .map(|(reason, count)| format!("{reason}={count}"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let _ = write!(out, "\nplane rejections (total):");
        if let Some(block) = &rej.direct_current_block {
            let _ = write!(out, " direct-block={block} |");
        }
        let _ = write!(
            out,
            " direct [{}] | overlay [{}] | underlay [{}]",
            fmt_top(&rej.direct),
            fmt_top(&rej.overlay),
            fmt_top(&rej.underlay),
        );
    }

    if !stats.recent_slow_frames.is_empty() {
        out.push_str("\nrecent slow frames:");
        for entry in &stats.recent_slow_frames {
            let s = &entry.stages;
            out.push_str(&format!(
                "\n  +{}ms total={:.1}ms dispatch-to-render={:.1}ms [cursor={:.1} shell={:.1} acquire={:.1} render={:.1} submit={:.1} commit={:.1} sync_wait={:.1}] path={} flags={}",
                entry.since_start_ms,
                entry.total_us as f64 / 1000.0,
                s.dispatch_to_render_us as f64 / 1000.0,
                s.cursor_us as f64 / 1000.0,
                s.shell_us as f64 / 1000.0,
                s.acquire_us as f64 / 1000.0,
                s.render_us as f64 / 1000.0,
                s.submit_us as f64 / 1000.0,
                s.commit_us as f64 / 1000.0,
                s.sync_wait_us as f64 / 1000.0,
                entry.path,
                entry.flags,
            ));
        }
    }
    out
}

#[derive(serde::Serialize)]
struct DoctorReport {
    overall: tessera_telemetry::Severity,
    findings: Vec<tessera_telemetry::Finding>,
    frame: tessera_protocol::FrameStatsSnapshot,
    host: sys_metrics::HostMetricsSnapshot,
}

fn dispatch_doctor(socket: &Path, json: bool) -> Result<String, CliError> {
    let mut client = owner_client(socket, query_caps()).map_err(connect_err)?;
    let mut sampler = sys_metrics::HostMetricsSampler::new();
    let frame = client.frame_stats().map_err(io_err)?;
    let host = sampler.sample(frame.compositor_pid);

    let mut findings = Vec::new();
    if frame.stall_frames > 0 {
        findings.push(tessera_telemetry::Finding {
            code: "compositor.watchdog_stalls".into(),
            severity: tessera_telemetry::Severity::Critical,
            title: "Compositor frame watchdog stalls recorded".into(),
            detail: format!(
                "{} stall frame(s) exceeded {:.1} ms budget (worst {:.2} ms).",
                frame.stall_frames,
                frame.watchdog_budget_us as f64 / 1000.0,
                frame.max_us as f64 / 1000.0,
            ),
        });
    }
    if frame.max_retry_streak >= 4 {
        findings.push(tessera_telemetry::Finding {
            code: "drm.retry_streak".into(),
            severity: tessera_telemetry::Severity::Warning,
            title: "Elevated untracked DRM retry streak".into(),
            detail: format!(
                "{} total retries (max consecutive streak {}). Run `tessera diagnose` for a live trace.",
                frame.retry_frames, frame.max_retry_streak,
            ),
        });
    }
    for flip in &frame.output_flips {
        if let Some(gap) = flip.last_vblank_gap
            && (gap.vblanks >= 6 || gap.interval_us >= 50_000)
        {
            findings.push(tessera_telemetry::Finding {
                code: "scanout.recent_vblank_gap".into(),
                severity: tessera_telemetry::Severity::Warning,
                title: format!("Recent multi-vblank gap on {}", flip.connector),
                detail: format!(
                    "Last gap skipped {} vblanks ({:.1} ms, flip #{}). Note: idle screens also span vblanks; run `tessera diagnose` while reproducing active stutter.",
                    gap.vblanks,
                    gap.interval_us as f64 / 1000.0,
                    gap.sequence,
                ),
            });
        }
    }
    if let Some(ft) = host.frame_thread
        && ft.policy_name() == "OTHER"
    {
        findings.push(tessera_telemetry::Finding {
            code: "sched.not_realtime".into(),
            severity: tessera_telemetry::Severity::Warning,
            title: "Compositor frame thread is not running realtime".into(),
            detail: "Frame thread policy is SCHED_OTHER; check RLIMIT_RTPRIO drop-in.".into(),
        });
    }

    let overall = findings
        .iter()
        .map(|f| f.severity)
        .max()
        .unwrap_or(tessera_telemetry::Severity::Ok);
    let report = DoctorReport {
        overall,
        findings,
        frame,
        host,
    };
    Ok(render(&report, json, |r| {
        let mut s = format!(
            "Tessera Doctor [{}] — {} frames (path: {}, p99 {:.2}ms, max {:.2}ms, stalls {}, retries {})\n",
            r.overall.label(),
            r.frame.total_frames,
            if r.frame.last_path.is_empty() {
                "unknown"
            } else {
                r.frame.last_path.as_str()
            },
            r.frame.p99_us as f64 / 1000.0,
            r.frame.max_us as f64 / 1000.0,
            r.frame.stall_frames,
            r.frame.retry_frames,
        );
        if r.findings.is_empty() {
            s.push_str("  verdict: Session looks healthy. Use `tessera diagnose` for live multi-facet capture.");
        } else {
            for f in &r.findings {
                s.push_str(&format!(
                    "  - [{}] {}: {}\n",
                    f.severity.label(),
                    f.title,
                    f.detail
                ));
            }
        }
        s
    }))
}

#[derive(serde::Serialize)]
struct DiagnoseBundle {
    report: tessera_telemetry::DiagnosisReport,
    frame_stats: tessera_protocol::FrameStatsSnapshot,
    host: sys_metrics::HostMetricsSnapshot,
    snapshot: tessera_telemetry::FlightSnapshot,
}

fn dispatch_diagnose(
    socket: &Path,
    profile: tessera_telemetry::DiagnosticProfile,
    duration_secs: u32,
    explicit_facets: Option<u32>,
    out_path: Option<&Path>,
    json: bool,
) -> Result<String, CliError> {
    let mut client = owner_client(socket, query_caps()).map_err(connect_err)?;
    let mut sampler = sys_metrics::HostMetricsSampler::new();
    let facets = explicit_facets.unwrap_or_else(|| profile.facets());
    let duration_ms = duration_secs.saturating_mul(1_000);
    let trigger = match profile {
        tessera_telemetry::DiagnosticProfile::Stutter
        | tessera_telemetry::DiagnosticProfile::DirectScanout => {
            Some(tessera_telemetry::FlightTrigger::AnyStutter)
        }
        _ => None,
    };

    let lease = client
        .flight_recorder_start(facets, duration_ms, trigger)
        .map_err(io_err)?;
    let deadline =
        std::time::Instant::now() + std::time::Duration::from_millis(u64::from(lease.duration_ms));
    while std::time::Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        std::thread::sleep(remaining.min(std::time::Duration::from_millis(250)));
        if trigger.is_some() {
            match client.flight_recorder_snapshot(lease.lease_id, false, true) {
                Ok(meta) if !meta.active => break,
                Ok(_) => {}
                Err(_) => break,
            }
        }
    }

    let snapshot = client
        .flight_recorder_snapshot(lease.lease_id, true, false)
        .map_err(io_err)?;

    let frame_stats = client.frame_stats().map_err(io_err)?;
    let host = sampler.sample(frame_stats.compositor_pid);
    let report = tessera_telemetry::diagnose_snapshot(profile, &snapshot);

    if let Some(path) = out_path {
        let bundle = DiagnoseBundle {
            report: report.clone(),
            frame_stats,
            host,
            snapshot,
        };
        let encoded = serde_json::to_string_pretty(&bundle)
            .map_err(|e| CliError::Fs(format!("failed to serialize diagnosis bundle: {e}")))?;
        std::fs::write(path, encoded)
            .map_err(|e| CliError::Fs(format!("failed to write {}: {e}", path.display())))?;
    }

    if json {
        serde_json::to_string(&report)
            .map_err(|e| CliError::Fs(format!("failed to serialize report: {e}")))
    } else {
        let mut text = report.format_human();
        if let Some(path) = out_path {
            text.push_str(&format!("  saved bundle: {}\n", path.display()));
        }
        Ok(text.trim_end().to_owned())
    }
}

fn format_system_status(status: &tessera_protocol::SystemStatus) -> String {
    let volume = status
        .volume
        .map(|level| format!("{level}%"))
        .unwrap_or_else(|| "unavailable".into());
    let network = match status.network {
        tessera_desktop::system::NetworkState::Offline => "offline",
        tessera_desktop::system::NetworkState::Wifi => "wifi",
        tessera_desktop::system::NetworkState::Wired => "wired",
    };
    let battery = status
        .battery
        .map(|battery| {
            use tessera_desktop::system::BatteryTime;
            let time = match battery.time {
                BatteryTime::Minutes(minutes) => format!(
                    " ({}h{:02}m {})",
                    minutes / 60,
                    minutes % 60,
                    if battery.charging { "to full" } else { "left" }
                ),
                BatteryTime::Estimating => " (estimating)".to_owned(),
                BatteryTime::Unknown => String::new(),
            };
            format!(
                "{}%{}{time}",
                battery.percent,
                if battery.charging { " charging" } else { "" }
            )
        })
        .unwrap_or_else(|| "unavailable".into());
    let brightness = status
        .brightness
        .map(|level| format!("{level}%"))
        .unwrap_or_else(|| "unavailable".into());
    let bluetooth_device = status
        .bluetooth_devices
        .iter()
        .find(|device| device.connected)
        .map(|device| format!("\nbluetooth device: {}", device.name))
        .unwrap_or_default();
    // Outputs and inputs are named by their stable node name, because that is
    // the handle `tessera system audio-output` and `audio-input` take; the
    // description is there for the human reading the list (ADR-0215, ADR-0216).
    let audio_outputs = status
        .audio_outputs
        .iter()
        .map(|output| {
            format!(
                "\n  {}{} — {}",
                if output.is_default { "* " } else { "  " },
                output.name,
                output.description
            )
        })
        .collect::<String>();
    let audio_inputs = status
        .audio_inputs
        .iter()
        .map(|input| {
            format!(
                "\n  {}{} — {}",
                if input.is_default { "* " } else { "  " },
                input.name,
                input.description
            )
        })
        .collect::<String>();
    let audio_devices = status
        .audio_devices
        .iter()
        .map(|device| {
            let profiles = device
                .profiles
                .iter()
                .map(|profile| {
                    if profile.is_active {
                        format!("*{}", profile.name)
                    } else {
                        profile.name.clone()
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!(
                "\n  profile {} ({}) — {}",
                device.name, device.description, profiles
            )
        })
        .collect::<String>();
    // The microphone line says three things a script can act on: the capture
    // level (or absence of one), the server's mute, and whether a client is
    // capturing right now. "in use" is an observation, so it is never inferred
    // from anything the CLI itself did (ADR-0216).
    let microphone = format!(
        "microphone: {} ({}; {})",
        status
            .microphone_volume
            .map(|level| format!("{level}%"))
            .unwrap_or_else(|| "unavailable".into()),
        if status.microphone_muted {
            "muted"
        } else {
            "unmuted"
        },
        if status.microphone_active {
            "in use"
        } else {
            "idle"
        }
    );
    format!(
        "audio: {volume} ({})\n{microphone}\nnetwork: {network}; wifi: {}; bluetooth: {}{bluetooth_device}\n\
         battery: {battery}; brightness: {brightness}\n\
         power profile: {} ({}), available: {}, idle inhibited: {}\n\
         do not disturb: {}\
         {audio_outputs}{audio_inputs}{audio_devices}",
        if status.muted { "muted" } else { "unmuted" },
        format_optional_switch(status.wifi_enabled),
        format_optional_switch(status.bluetooth_enabled),
        status.power_profile.name,
        if status.power.on_battery {
            "battery"
        } else {
            "plugged in"
        },
        status.power_profile.available.join(", "),
        status.idle_inhibited,
        if status.do_not_disturb { "on" } else { "off" },
    )
}

fn format_optional_switch(value: Option<bool>) -> &'static str {
    match value {
        Some(true) => "on",
        Some(false) => "off",
        None => "unavailable",
    }
}

fn format_journal(snapshot: &tessera_protocol::JournalSnapshot) -> String {
    if snapshot.entries.is_empty() {
        return format!(
            "no journal entries (oldest {}, latest {})",
            snapshot.oldest_seq, snapshot.latest_seq
        );
    }
    let mut out = String::new();
    for entry in &snapshot.entries {
        out.push_str(&format!(
            "#{:<6} {:<8} {:?} {} => {:?}\n",
            entry.seq,
            format!("{}ms", entry.ts_mono_ms),
            entry.origin,
            format_mutation(&entry.mutation),
            entry.effect,
        ));
    }
    out
}

/// Human-readable one-liner for a journal mutation. Agent-authorization
/// lifecycle events (ADR-0088) get a readable summary; everything else
/// keeps the debug form.
fn format_mutation(mutation: &tessera_protocol::JournalMutation) -> String {
    match mutation {
        tessera_protocol::JournalMutation::AgentAuth { principal, action } => {
            let action = match action {
                tessera_protocol::AgentAuthAction::Paired => "paired".to_owned(),
                tessera_protocol::AgentAuthAction::Granted { op, persistence } => {
                    let scope = match persistence {
                        tessera_protocol::GrantPersistence::Once => "once",
                        tessera_protocol::GrantPersistence::Session => "for this session",
                        tessera_protocol::GrantPersistence::Always => "always",
                        tessera_protocol::GrantPersistence::DeniedSession => {
                            return format!(
                                "agent {principal}: denied \"{}\" for this session",
                                op.label()
                            );
                        }
                    };
                    format!("granted \"{}\" {scope}", op.label())
                }
                tessera_protocol::AgentAuthAction::GrantRevoked { op } => {
                    format!("revoked grant for \"{}\"", op.label())
                }
                tessera_protocol::AgentAuthAction::Forgotten => "forgotten".to_owned(),
                tessera_protocol::AgentAuthAction::Renamed => "renamed".to_owned(),
                tessera_protocol::AgentAuthAction::CeilingChanged => "ceiling changed".to_owned(),
            };
            format!("agent {principal}: {action}")
        }
        tessera_protocol::JournalMutation::External {
            source,
            kind,
            detail,
            ..
        } => match detail {
            Some(detail) => format!("{source} {kind} {detail}"),
            None => format!("{source} {kind}"),
        },
        other => format!("{other:?}"),
    }
}

/// Format one server-pushed event as a single line for `subscribe`.
pub fn format_event(ev: &Event) -> String {
    match ev {
        Event::WindowsChanged => "windows changed".into(),
        Event::SpaceUseChanged { state } => format!("space use changed: {state:?}"),
        Event::WorkspaceChanged => "workspace changed".into(),
        Event::Notified { notification } => {
            let n = notification;
            match (&n.summary, n.body.as_str()) {
                (s, "") => format!("notify #{}: {s}", n.id),
                (s, b) => format!("notify #{}: {s} — {b}", n.id),
            }
        }
        Event::Journal { entry } => {
            format!(
                "journal #{} {:?}: {}",
                entry.seq,
                entry.origin,
                format_mutation(&entry.mutation)
            )
        }
        Event::InteractionDomainsChanged { revision } => {
            format!("interaction_domains changed r{revision}")
        }
        Event::NotificationsChanged { revision } => {
            format!("notifications changed r{revision}")
        }
        Event::SettingsChanged { revision } => format!("settings changed r{revision}"),
        Event::SystemStatusChanged => "system status changed".into(),
        Event::InteractionDomainDamaged {
            interaction_domain,
            sequence,
            revision,
            ..
        } => format!(
            "interaction_domain {} damaged {} at authority revision {}",
            interaction_domain.0, sequence, revision
        ),
        Event::StreamFrame {
            stream_id,
            sequence,
            width,
            height,
            dropped,
            ..
        } => format!("stream {stream_id} frame #{sequence} {width}x{height} ({dropped} dropped)"),
        Event::StreamEnded { stream_id, reason } => format!("stream {stream_id} ended: {reason}"),
        Event::StreamGeometryChanged {
            stream_id,
            width,
            height,
        } => format!("stream {stream_id} geometry changed to {width}x{height}; restart it"),
    }
}

/// Whether command execution needs a live session socket.
pub fn requires_session(cli: &Cli) -> bool {
    match cli.command.as_ref() {
        Some(Command::Query { query }) => {
            use tessera_launch_services::QueryMode;
            QueryMode::parse_prefix(query).0 == QueryMode::Window
        }
        None
        | Some(
            Command::Run
            | Command::Previous { .. }
            | Command::RecordPressure
            | Command::Calc { .. }
            | Command::Completions { .. }
            | Command::Config { .. },
        ) => false,
        _ => true,
    }
}

/// Resolve the explicit or process-local socket before executing a typed command.
pub fn execute(cli: Cli) -> Result<String, CliError> {
    let socket = if requires_session(&cli) {
        match cli.socket.clone() {
            Some(path) => path,
            None => match tessera_env::ipc_socket_override()
                .map_err(|error| CliError::Connect(error.to_string()))?
            {
                Some(path) => path,
                None => tessera_env::runtime_dir()
                    .map(|dir| tessera_ipc::socket_paths::default_socket_path(&dir))
                    .map_err(|error| CliError::Connect(error.to_string()))?,
            },
        }
    } else {
        PathBuf::new()
    };
    run_with(&socket, cli)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;
    use tessera_desktop::notify::Notification;

    #[test]
    fn only_explicit_window_search_requires_a_session() {
        for (query, live) in [
            ("editor", false),
            ("=6*7", false),
            (">lock", false),
            (" @term", true),
        ] {
            let cli = Cli::try_parse_from(["tessera", "query", query]).unwrap();
            assert_eq!(requires_session(&cli), live);
        }
    }

    #[test]
    fn format_event_windows_and_workspace() {
        assert_eq!(format_event(&Event::WindowsChanged), "windows changed");
        assert_eq!(
            format_event(&Event::SpaceUseChanged {
                state: tessera_desktop::window::SpaceUse::Maximized,
            }),
            "space use changed: Maximized"
        );
        assert_eq!(format_event(&Event::WorkspaceChanged), "workspace changed");
        assert_eq!(
            format_event(&Event::SettingsChanged { revision: 9 }),
            "settings changed r9"
        );
        assert_eq!(
            format_event(&Event::SystemStatusChanged),
            "system status changed"
        );
    }

    #[test]
    fn format_event_notified_with_and_without_body() {
        let with_body = Event::Notified {
            notification: Notification {
                id: 7,
                summary: "ping".into(),
                body: "hello".into(),
                app_id: None,
                external_id: None,
                at_ms: 0,
            },
        };
        assert_eq!(format_event(&with_body), "notify #7: ping — hello");

        let no_body = Event::Notified {
            notification: Notification {
                id: 8,
                summary: "beep".into(),
                body: String::new(),
                app_id: None,
                external_id: None,
                at_ms: 0,
            },
        };
        assert_eq!(format_event(&no_body), "notify #8: beep");
    }

    #[test]
    fn region_parses_four_ints_and_rejects_bad_input() {
        assert!(Region::from_str("1,2,3").is_err());
        assert!(Region::from_str("a,b,c,d").is_err());
        assert!(Region::from_str("1,2,0,4").is_err());
        assert_eq!(
            Region::from_str("10,20,100,80").unwrap().0,
            tessera_primitives::Rect::new(10, 20, 100, 80)
        );
    }

    #[test]
    fn screenshot_path_uses_lowercase_directory_and_creates_it() {
        let dir = std::env::temp_dir().join(format!(
            "tessera-command-screenshots-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = std::path::PathBuf::from(screenshot_path(&dir).unwrap());
        assert_eq!(path.parent(), Some(dir.as_path()));
        assert!(
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .ends_with(".png")
        );
        assert!(dir.is_dir());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn system_frame_stats_cli_and_formatter() {
        let parsed = crate::cli::Cli::try_parse_from(["tessera", "system", "frame-stats"]).unwrap();
        assert!(matches!(
            parsed.command,
            Some(crate::cli::Command::System {
                command: Some(crate::cli::SystemCmd::FrameStats { watch_ms: None })
            })
        ));

        let watch_default =
            crate::cli::Cli::try_parse_from(["tessera", "system", "frame-stats", "--watch"])
                .unwrap();
        assert!(matches!(
            watch_default.command,
            Some(crate::cli::Command::System {
                command: Some(crate::cli::SystemCmd::FrameStats {
                    watch_ms: Some(1000)
                })
            })
        ));

        let watch_custom =
            crate::cli::Cli::try_parse_from(["tessera", "system", "frame-stats", "--watch", "250"])
                .unwrap();
        assert!(matches!(
            watch_custom.command,
            Some(crate::cli::Command::System {
                command: Some(crate::cli::SystemCmd::FrameStats {
                    watch_ms: Some(250)
                })
            })
        ));

        assert!(
            crate::cli::Cli::try_parse_from(["tessera", "system", "frame-stats", "--watch", "10",])
                .is_err()
        );

        let stats = tessera_protocol::FrameStatsSnapshot {
            compositor_pid: 1234,
            total_frames: 100,
            window_frames: 100,
            refresh_budget_us: 8_333,
            watchdog_budget_us: 100_000,
            budget_miss_frames: 5,
            stall_frames: 1,
            retry_frames: 0,
            max_retry_streak: 0,
            last_path: "direct_scanout".into(),
            plane_inventory: [(
                "eDP-1".into(),
                tessera_protocol::PlaneInventory {
                    auxiliary: 4,
                    nv12: 2,
                    p010: 2,
                    ..Default::default()
                },
            )]
            .into_iter()
            .collect(),
            plane_rejections: tessera_protocol::PlaneRejectionStats {
                direct_current_block: Some("color-mismatch".into()),
                direct: [("color-mismatch".into(), 9), ("kms-rejected".into(), 2)]
                    .into_iter()
                    .collect(),
                overlay: [("plane-format".into(), 4)].into_iter().collect(),
                underlay: std::collections::BTreeMap::new(),
            },
            path_counts_total: tessera_protocol::FramePathCounts {
                direct_scanout: 80,
                overlay: 10,
                composited: 10,
                ..Default::default()
            },
            path_counts_window: tessera_protocol::FramePathCounts {
                direct_scanout: 80,
                overlay: 10,
                composited: 10,
                ..Default::default()
            },
            damage_px_window: 125,
            repaint_px_window: 250,
            target_px_window: 1000,
            avg_us: 3_000,
            p50_us: 2_500,
            p95_us: 9_000,
            p99_us: 15_000,
            max_us: 140_000,
            stage_avg: tessera_protocol::FrameStageStats::default(),
            stage_max: tessera_protocol::FrameStageStats {
                commit_us: 130_000,
                ..Default::default()
            },
            output_flips: vec![tessera_protocol::OutputFlipSample {
                connector: "DP-1".into(),
                crtc: 42,
                sequence: 5,
                commit_to_flip_us: Some(2_000),
                interval_us: Some(8_333),
                flip_mono_us: Some(150_000),
                last_vblank_gap: Some(tessera_protocol::schema::OutputVblankGap {
                    sequence: 3,
                    vblanks: 2,
                    interval_us: 16_667,
                    flip_mono_us: Some(133_334),
                }),
                commit_to_flip: Default::default(),
                intervals: Default::default(),
            }],
            recent_slow_frames: vec![tessera_protocol::SlowFrameEntry {
                since_start_ms: 12_345,
                budget_us: 100_000,
                total_us: 140_000,
                interval_us: 8_333,
                path: "composited".into(),
                flags: "damage_full".into(),
                stages: tessera_protocol::FrameStageStats {
                    commit_us: 130_000,
                    ..Default::default()
                },
            }],
        };
        let report = FrameStatsReport {
            ts_ms: 1_700_000_000_000,
            frame: stats,
            host: sys_metrics::HostMetricsSnapshot {
                cpu_busy_pct: Some(85.5),
                cpu_iowait_pct: Some(1.2),
                psi_cpu_some_avg10: Some(14.3),
                gpu_freq_cur_mhz: Some(800),
                gpu_freq_max_mhz: Some(2350),
                compositor_gpu_render_pct: Some(12.5),
                mem_used_mib: Some(8000),
                mem_total_mib: Some(32000),
                swap_used_mib: Some(0),
                compositor_rss_kib: Some(409_600),
                compositor_vmlck_kib: Some(112_640),
                ..Default::default()
            },
        };
        let rendered = format_frame_stats_report(&report);
        assert!(rendered.contains("frames: 100 (window: 100) | last_path: direct_scanout"));
        assert!(rendered.contains("missed: 5, 5.00%"));
        assert!(rendered.contains("direct 80% (80)"));
        assert!(rendered.contains("underlay 0 (no-lower-zpos)"));
        assert!(rendered.contains(
            "plane rejections (total): direct-block=color-mismatch | direct [color-mismatch=9, kms-rejected=2] | overlay [plane-format=4] | underlay [none]"
        ));
        assert!(rendered.contains("GPU targets (window): damage 12.5% | repaint 25.0%"));
        assert!(rendered.contains("gpu 800/2350 MHz (compositor render 12.5%)"));
        assert!(rendered.contains("recent slow frames:"));
        assert!(rendered.contains("DP-1 (CRTC 42) | flip #5 | commit-to-flip 2.00ms"));
        assert!(rendered.contains("commit=130.0"));
    }

    #[test]
    fn doctor_and_diagnose_cli_parsing() {
        let doc = crate::cli::Cli::try_parse_from(["tessera", "doctor"]).unwrap();
        assert!(matches!(doc.command, Some(crate::cli::Command::Doctor)));

        let diag_default = crate::cli::Cli::try_parse_from(["tessera", "diagnose"]).unwrap();
        assert!(matches!(
            diag_default.command,
            Some(crate::cli::Command::Diagnose {
                profile: tessera_telemetry::DiagnosticProfile::Stutter,
                duration_secs: 10,
                facets: None,
                out: None,
            })
        ));

        let diag_custom = crate::cli::Cli::try_parse_from([
            "tessera",
            "diagnose",
            "direct-scanout",
            "--duration",
            "5",
            "--facets",
            "pacing,scanout",
            "--out",
            "/tmp/diag.json",
        ])
        .unwrap();
        assert!(matches!(
            diag_custom.command,
            Some(crate::cli::Command::Diagnose {
                profile: tessera_telemetry::DiagnosticProfile::DirectScanout,
                duration_secs: 5,
                facets: Some(f),
                out: Some(_),
            }) if f == (tessera_telemetry::Facet::PACING | tessera_telemetry::Facet::SCANOUT)
        ));
    }

    #[test]
    fn format_system_status_lists_audio_device_profiles() {
        let status = tessera_protocol::SystemStatus {
            audio_devices: vec![tessera_desktop::system::AudioDevice {
                name: "bluez_card.C8_24_78_B8_93_EC".into(),
                description: "EDIFIER W830NB".into(),
                kind: tessera_desktop::system::AudioOutputKind::Bluetooth,
                profiles: vec![
                    tessera_desktop::system::AudioProfile {
                        name: "a2dp-sink".into(),
                        description: "A2DP".into(),
                        is_active: true,
                    },
                    tessera_desktop::system::AudioProfile {
                        name: "headset-head-unit".into(),
                        description: "HFP".into(),
                        is_active: false,
                    },
                ],
            }],
            ..tessera_protocol::SystemStatus::default()
        };
        let rendered = format_system_status(&status);
        assert!(
            rendered.contains(
                "profile bluez_card.C8_24_78_B8_93_EC (EDIFIER W830NB) — *a2dp-sink, headset-head-unit"
            ),
            "{rendered}"
        );
    }
}
