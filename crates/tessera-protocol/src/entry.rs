//! Unified Desktop Entry and Context Contract (ADR-0340).
//!
//! Single source of truth for semantic desktop capabilities shared by UI
//! (`tessera-shell-client`, `tessera-settings`), CLI (`tessera-control`),
//! Nora (`tessera-nora`), and external MCP clients (`tessera-mcp`).

use serde_json::{Value, json};
use tessera_authority::interaction_domain::InteractionDomainSnapshot;
use tessera_desktop::notify::Notification;
use tessera_desktop::settings::{SettingsAction, SettingsSnapshot};
use tessera_desktop::system::{SystemAction, SystemStatus};
use tessera_desktop::window::{Window, WindowId};
use tessera_desktop::workspace::{LaunchPlacement, Switch, WorkspaceId, WorkspaceSnapshot};
use tessera_primitives::Rect;

use crate::schema::{
    ActorCapability, Command, ConnectionCapabilities, OutputInfo, settings_action_capability,
};

/// Classification of a unified desktop entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    /// Read-only inspection of desktop state.
    Query,
    /// State-mutating desktop action.
    Action,
    /// Session-lifecycle transition (lock, suspend, reboot, power-off, quit).
    Session,
}

/// Risk tier governing confirmation and undo policy across frontends.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum EntryRisk {
    /// No state mutation; safe for autonomous execution.
    ReadOnly,
    /// Low-risk, reversible change (focus, volume, brightness, workspace, DND).
    Reversible,
    /// Disruptive change (closing windows, disconnecting radios/cast, forgetting credentials).
    Disruptive,
    /// Privacy- or session-critical action (microphone mute, suspend, reboot, power-off, quit).
    Sensitive,
}

impl EntryRisk {
    /// Whether autonomous AI actors must obtain explicit user confirmation
    /// before dispatching an entry at this risk tier (ADR-0341 `[INV-NORA-02]`).
    pub const fn requires_confirmation(self) -> bool {
        matches!(self, Self::Disruptive | Self::Sensitive)
    }
}

/// Self-describing metadata for one canonical desktop entry.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EntryDescriptor {
    /// Canonical dot-namespaced identifier (e.g. `audio.set_volume`).
    pub id: String,
    /// Logical capability domain (e.g. `audio`, `window`, `display`).
    pub domain: String,
    /// Query, Action, or Session.
    pub kind: EntryKind,
    /// Risk tier for confirmation and undo policies.
    pub risk: EntryRisk,
    /// Coarse IPC connection capabilities required to invoke this entry.
    pub required_caps: ConnectionCapabilities,
    /// Concise human- and model-readable description.
    pub summary: String,
    /// JSON Schema (draft-07 compatible object) describing `params`.
    pub input_schema: Value,
}

/// Single-round-trip structured view of the desktop for Nora and diagnostics.
///
/// Every section is populated strictly fail-closed according to the caller's
/// authorized scope; unauthorized sections remain `None`.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct DesktopContextSnapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outputs: Option<Vec<OutputInfo>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspaces: Option<WorkspaceSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub windows: Option<Vec<Window>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focused_window_id: Option<WindowId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<SystemStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<SettingsSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notifications: Option<Vec<Notification>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interaction_domains: Option<InteractionDomainSnapshot>,
}

/// Read-only query variants addressable through the Unified Entry contract.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum EntryQuery {
    DesktopContext,
    Windows { all: bool },
    Workspaces,
    Outputs,
    Notifications,
    SystemStatus,
    Settings,
    InteractionDomains,
}

/// Strongly typed invocation decoded from `(entry_id, params)`.
#[derive(Debug, Clone, PartialEq)]
pub enum EntryCall {
    Query(EntryQuery),
    Command(Command),
    Settings(SettingsAction),
}

impl EntryCall {
    /// Canonical entry identifier for this typed call.
    pub fn id(&self) -> &'static str {
        match self {
            Self::Query(q) => match q {
                EntryQuery::DesktopContext => "desktop.context",
                EntryQuery::Windows { all: true } => "window.list_all",
                EntryQuery::Windows { all: false } => "window.list",
                EntryQuery::Workspaces => "workspace.list",
                EntryQuery::Outputs => "display.list",
                EntryQuery::Notifications => "notification.list",
                EntryQuery::SystemStatus => "system.status",
                EntryQuery::Settings => "settings.get",
                EntryQuery::InteractionDomains => "privacy.interaction_domains",
            },
            Self::Command(cmd) => match cmd {
                Command::Focus { .. } => "window.focus",
                Command::Minimize { .. } => "window.minimize",
                Command::SetMaximized { .. } => "window.set_maximized",
                Command::SetFullscreen { .. } => "window.set_fullscreen",
                Command::SetAlwaysOnTop { .. } => "window.set_always_on_top",
                Command::Close { .. } => "window.close",
                Command::Move { .. } => "window.move",
                Command::SetWindowGeometry { .. } => "window.set_geometry",
                Command::LaunchApp { .. } => "app.launch",
                Command::Cycle { .. } => "window.cycle",
                Command::SwitchWorkspace { .. } => "workspace.switch_relative",
                Command::SwitchWorkspaceTo { .. } => "workspace.switch",
                Command::MoveToWorkspace { .. } => "window.move_to_workspace",
                Command::Notify { .. } => "notification.post",
                Command::DismissNotification { .. } => "notification.dismiss",
                Command::ToggleVista => "vista.toggle",
                Command::Quit => "session.quit",
                Command::InjectInput { .. } => "window.inject_input",
                Command::InjectOutputInput { .. } => "display.inject_input",
                Command::LaunchInInteractionDomain { .. } => "interaction_domain.launch",
                Command::System { action } => system_action_entry_id(action),
            },
            Self::Settings(action) => match action {
                SettingsAction::SetDesktopPreferences { .. } => "settings.set_preferences",
                SettingsAction::SetInput { .. } => "settings.set_input",
                SettingsAction::SetDisplay { .. } => "display.set_mode",
                SettingsAction::SetDisplayTopology { .. } => "display.set_topology",
                SettingsAction::ConfirmDisplay => "display.confirm",
                SettingsAction::SetIdle { .. } => "settings.set_power_profiles",
                SettingsAction::SetHotZones { .. } => "settings.set_hot_zones",
                SettingsAction::SetSounds { .. } => "settings.set_sounds",
                SettingsAction::SetDock { .. } => "settings.set_dock",
                SettingsAction::SetWallpaper { .. } => "settings.set_wallpaper",
                SettingsAction::SetCastVideo { .. } => "cast.set_video",
            },
        }
    }

    /// Risk tier of this typed call.
    pub fn risk(&self) -> EntryRisk {
        match self {
            Self::Query(_) => EntryRisk::ReadOnly,
            Self::Command(cmd) => match cmd {
                Command::Close { .. } => EntryRisk::Disruptive,
                Command::Quit
                | Command::InjectInput { .. }
                | Command::InjectOutputInput { .. }
                | Command::LaunchInInteractionDomain { .. } => EntryRisk::Sensitive,
                Command::System { action } => system_action_risk(action),
                _ => EntryRisk::Reversible,
            },
            Self::Settings(_) => EntryRisk::Reversible,
        }
    }

    /// Required connection capabilities for this typed call.
    pub fn required_caps(&self) -> ConnectionCapabilities {
        match self {
            Self::Query(_) => cap_query(),
            Self::Command(cmd) => cmd.required_cap(),
            Self::Settings(_) => cap_session(),
        }
    }

    /// Fine-grained [`ActorCapability`] governing this typed call inside an
    /// `ActorScope` (ADR-0340 `[INV-ENTRY-02]`). Returns `None` only for
    /// `desktop.context`, which dynamically populates every observation class
    /// permitted by the caller's scope.
    pub fn required_actor_capability(&self) -> Option<ActorCapability> {
        match self {
            Self::Query(q) => match q {
                EntryQuery::DesktopContext => None,
                EntryQuery::Windows { .. } => Some(ActorCapability::ObserveWindows),
                EntryQuery::Workspaces => Some(ActorCapability::ObserveWorkspaces),
                EntryQuery::Outputs => Some(ActorCapability::ObserveOutputs),
                EntryQuery::Notifications => Some(ActorCapability::ObserveNotifications),
                EntryQuery::SystemStatus => Some(ActorCapability::ObserveSystem),
                EntryQuery::Settings => Some(ActorCapability::ObserveSettings),
                EntryQuery::InteractionDomains => Some(ActorCapability::ObserveInteractionDomains),
            },
            Self::Command(cmd) => Some(cmd.op_class()),
            Self::Settings(action) => Some(settings_action_capability(action)),
        }
    }

    /// Encode this typed call into `(entry_id, params_json)` for wire transport.
    pub fn to_wire(&self) -> (String, Value) {
        let id = self.id().to_string();
        let params = match self {
            Self::Query(_) => json!({}),
            Self::Command(cmd) => match cmd {
                Command::Focus { id, reveal } => json!({ "id": id.0, "reveal": reveal }),
                Command::Minimize { id } => json!({ "id": id.0 }),
                Command::SetMaximized { id, maximized } => {
                    json!({ "id": id.0, "maximized": maximized })
                }
                Command::SetFullscreen { id, fullscreen } => {
                    json!({ "id": id.0, "fullscreen": fullscreen })
                }
                Command::SetAlwaysOnTop { id, on_top } => {
                    json!({ "id": id.0, "on_top": on_top })
                }
                Command::Close { id } => json!({ "id": id.0 }),
                Command::Move { id } => json!({ "id": id.0 }),
                Command::SetWindowGeometry { id, rect } => json!({
                    "id": id.0,
                    "x": rect.origin.x,
                    "y": rect.origin.y,
                    "width": rect.size.w,
                    "height": rect.size.h,
                }),
                Command::LaunchApp {
                    desktop_id,
                    placement,
                } => json!({ "desktop_id": desktop_id, "placement": placement }),
                Command::Cycle { forward } => json!({ "forward": forward }),
                Command::SwitchWorkspace { dir } => json!({ "direction": match dir {
                    Switch::Prev => "prev",
                    Switch::Next => "next",
                }}),
                Command::SwitchWorkspaceTo { id } => json!({ "id": id.0 }),
                Command::MoveToWorkspace { window, workspace } => {
                    json!({ "window": window.0, "workspace": workspace.0 })
                }
                Command::Notify {
                    summary,
                    body,
                    app_id,
                    external_id,
                } => json!({
                    "summary": summary,
                    "body": body,
                    "app_id": app_id,
                    "external_id": external_id,
                }),
                Command::DismissNotification { id } => json!({ "id": id }),
                Command::ToggleVista | Command::Quit => json!({}),
                Command::System { action } => system_action_to_params(action),
                other => serde_json::to_value(other).unwrap_or_else(|_| json!({})),
            },
            Self::Settings(action) => match action {
                SettingsAction::ConfirmDisplay => json!({}),
                other => serde_json::to_value(other).unwrap_or_else(|_| json!({})),
            },
        };
        (id, params)
    }
}

fn system_action_entry_id(action: &SystemAction) -> &'static str {
    match action {
        SystemAction::ToggleMute => "audio.toggle_mute",
        SystemAction::StepVolume { .. } => "audio.step_volume",
        SystemAction::SetVolume { .. } => "audio.set_volume",
        SystemAction::SetAudioOutput { .. } => "audio.set_output",
        SystemAction::SetAudioProfile { .. } => "audio.set_profile",
        SystemAction::SetAudioInput { .. } => "audio.set_input",
        SystemAction::SetMicrophoneVolume { .. } => "audio.set_mic_volume",
        SystemAction::ToggleMicrophoneMute => "audio.toggle_mic_mute",
        SystemAction::SetBrightness { .. } => "display.set_brightness",
        SystemAction::SetKeyboardBrightness { .. } => "display.set_keyboard_brightness",
        SystemAction::StepKeyboardBrightness => "display.step_keyboard_brightness",
        SystemAction::SetWifi { .. } => "network.set_wifi",
        SystemAction::ScanWifi => "network.scan_wifi",
        SystemAction::ConnectWifi { .. } => "network.connect_wifi",
        SystemAction::DisconnectWifi => "network.disconnect_wifi",
        SystemAction::ForgetWifi { .. } => "network.forget_wifi",
        SystemAction::SetWifiAutoConnect { .. } => "network.set_wifi_auto_connect",
        SystemAction::SetBluetooth { .. } => "bluetooth.set_enabled",
        SystemAction::ScanBluetooth => "bluetooth.scan",
        SystemAction::ConnectBluetooth { .. } => "bluetooth.connect",
        SystemAction::DisconnectBluetooth { .. } => "bluetooth.disconnect",
        SystemAction::PairBluetooth { .. } => "bluetooth.pair",
        SystemAction::ForgetBluetooth { .. } => "bluetooth.forget",
        SystemAction::SetDoNotDisturb { .. } => "dnd.set",
        SystemAction::ScanCast => "cast.scan",
        SystemAction::StopCastDiscovery => "cast.stop_scan",
        SystemAction::ConnectCast { .. } => "cast.connect",
        SystemAction::DisconnectCast { .. } => "cast.disconnect",
        SystemAction::SetOutputPower { .. } => "display.set_power",
        SystemAction::SetPowerProfile { .. } => "power.set_profile",
        SystemAction::Suspend => "session.suspend",
        SystemAction::Reboot => "session.reboot",
        SystemAction::PowerOff => "session.power_off",
    }
}

fn system_action_risk(action: &SystemAction) -> EntryRisk {
    match action {
        SystemAction::ToggleMicrophoneMute
        | SystemAction::SetAudioInput { .. }
        | SystemAction::SetMicrophoneVolume { .. }
        | SystemAction::SetOutputPower { .. }
        | SystemAction::Suspend
        | SystemAction::Reboot
        | SystemAction::PowerOff => EntryRisk::Sensitive,
        SystemAction::DisconnectWifi
        | SystemAction::ForgetWifi { .. }
        | SystemAction::DisconnectBluetooth { .. }
        | SystemAction::ForgetBluetooth { .. }
        | SystemAction::DisconnectCast { .. } => EntryRisk::Disruptive,
        _ => EntryRisk::Reversible,
    }
}

fn system_action_to_params(action: &SystemAction) -> Value {
    match action {
        SystemAction::ToggleMute
        | SystemAction::ToggleMicrophoneMute
        | SystemAction::StepKeyboardBrightness
        | SystemAction::ScanWifi
        | SystemAction::DisconnectWifi
        | SystemAction::ScanBluetooth
        | SystemAction::ScanCast
        | SystemAction::StopCastDiscovery
        | SystemAction::Suspend
        | SystemAction::Reboot
        | SystemAction::PowerOff => json!({}),
        SystemAction::StepVolume { delta } => json!({ "delta": delta }),
        SystemAction::SetVolume { level }
        | SystemAction::SetMicrophoneVolume { level }
        | SystemAction::SetBrightness { level }
        | SystemAction::SetKeyboardBrightness { level } => json!({ "level": level }),
        SystemAction::SetAudioOutput { name } | SystemAction::SetAudioInput { name } => {
            json!({ "name": name })
        }
        SystemAction::SetAudioProfile { device, profile } => {
            json!({ "device": device, "profile": profile })
        }
        SystemAction::SetWifi { enabled }
        | SystemAction::SetBluetooth { enabled }
        | SystemAction::SetDoNotDisturb { enabled } => json!({ "enabled": enabled }),
        SystemAction::ConnectWifi { ssid, passphrase } => {
            json!({ "ssid": ssid, "passphrase": passphrase })
        }
        SystemAction::ForgetWifi { ssid } => json!({ "ssid": ssid }),
        SystemAction::SetWifiAutoConnect { ssid, auto_connect } => {
            json!({ "ssid": ssid, "auto_connect": auto_connect })
        }
        SystemAction::ConnectBluetooth { address }
        | SystemAction::DisconnectBluetooth { address }
        | SystemAction::PairBluetooth { address }
        | SystemAction::ForgetBluetooth { address } => json!({ "address": address }),
        SystemAction::ConnectCast { sink } => json!({ "sink": sink }),
        SystemAction::DisconnectCast { session } => json!({ "session": session }),
        SystemAction::SetOutputPower { powered } => json!({ "powered": powered }),
        SystemAction::SetPowerProfile { name } => json!({ "name": name }),
    }
}

const fn cap_query() -> ConnectionCapabilities {
    ConnectionCapabilities {
        query: true,
        control: false,
        input: false,
        session: false,
        interaction_domain: false,
    }
}

const fn cap_control() -> ConnectionCapabilities {
    ConnectionCapabilities {
        query: false,
        control: true,
        input: false,
        session: false,
        interaction_domain: false,
    }
}

const fn cap_session() -> ConnectionCapabilities {
    ConnectionCapabilities {
        query: false,
        control: false,
        input: false,
        session: true,
        interaction_domain: false,
    }
}

fn empty_schema() -> Value {
    json!({
        "type": "object",
        "properties": {},
        "additionalProperties": false
    })
}

fn req_u64(params: &Value, key: &str) -> Result<u64, String> {
    params
        .get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("missing or invalid integer parameter '{key}'"))
}

fn req_u8(params: &Value, key: &str) -> Result<u8, String> {
    let v = req_u64(params, key)?;
    u8::try_from(v).map_err(|_| format!("parameter '{key}' must be in 0..=255"))
}

fn req_i8(params: &Value, key: &str) -> Result<i8, String> {
    let v = params
        .get(key)
        .and_then(Value::as_i64)
        .ok_or_else(|| format!("missing or invalid signed integer parameter '{key}'"))?;
    i8::try_from(v).map_err(|_| format!("parameter '{key}' must be in -128..=127"))
}

fn req_i32(params: &Value, key: &str) -> Result<i32, String> {
    let v = params
        .get(key)
        .and_then(Value::as_i64)
        .ok_or_else(|| format!("missing or invalid integer parameter '{key}'"))?;
    i32::try_from(v).map_err(|_| format!("parameter '{key}' out of i32 range"))
}

fn req_bool(params: &Value, key: &str) -> Result<bool, String> {
    params
        .get(key)
        .and_then(Value::as_bool)
        .ok_or_else(|| format!("missing or invalid boolean parameter '{key}'"))
}

fn req_string(params: &Value, key: &str) -> Result<String, String> {
    params
        .get(key)
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .ok_or_else(|| format!("missing or invalid string parameter '{key}'"))
}

fn opt_string(params: &Value, key: &str) -> Result<Option<String>, String> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("parameter '{key}' must be a string or null")),
    }
}

/// Decode a canonical `(entry_id, params)` pair into a strongly typed [`EntryCall`].
pub fn decode_entry(id: &str, params: Value) -> Result<EntryCall, String> {
    let call = match id {
        // Queries
        "desktop.context" => EntryCall::Query(EntryQuery::DesktopContext),
        "window.list" => EntryCall::Query(EntryQuery::Windows { all: false }),
        "window.list_all" => EntryCall::Query(EntryQuery::Windows { all: true }),
        "workspace.list" => EntryCall::Query(EntryQuery::Workspaces),
        "display.list" => EntryCall::Query(EntryQuery::Outputs),
        "notification.list" => EntryCall::Query(EntryQuery::Notifications),
        "system.status" => EntryCall::Query(EntryQuery::SystemStatus),
        "settings.get" => EntryCall::Query(EntryQuery::Settings),
        "privacy.interaction_domains" => EntryCall::Query(EntryQuery::InteractionDomains),

        // Window & workspace commands
        "window.focus" => EntryCall::Command(Command::Focus {
            id: WindowId(req_u64(&params, "id")?),
            reveal: params
                .get("reveal")
                .and_then(Value::as_bool)
                .unwrap_or(true),
        }),
        "window.minimize" => EntryCall::Command(Command::Minimize {
            id: WindowId(req_u64(&params, "id")?),
        }),
        "window.set_maximized" => EntryCall::Command(Command::SetMaximized {
            id: WindowId(req_u64(&params, "id")?),
            maximized: req_bool(&params, "maximized")?,
        }),
        "window.set_fullscreen" => EntryCall::Command(Command::SetFullscreen {
            id: WindowId(req_u64(&params, "id")?),
            fullscreen: req_bool(&params, "fullscreen")?,
        }),
        "window.set_always_on_top" => EntryCall::Command(Command::SetAlwaysOnTop {
            id: WindowId(req_u64(&params, "id")?),
            on_top: req_bool(&params, "on_top")?,
        }),
        "window.close" => EntryCall::Command(Command::Close {
            id: WindowId(req_u64(&params, "id")?),
        }),
        "window.move" => EntryCall::Command(Command::Move {
            id: WindowId(req_u64(&params, "id")?),
        }),
        "window.set_geometry" => EntryCall::Command(Command::SetWindowGeometry {
            id: WindowId(req_u64(&params, "id")?),
            rect: Rect::new(
                req_i32(&params, "x")?,
                req_i32(&params, "y")?,
                req_i32(&params, "width")?,
                req_i32(&params, "height")?,
            ),
        }),
        "window.cycle" => EntryCall::Command(Command::Cycle {
            forward: params
                .get("forward")
                .and_then(Value::as_bool)
                .unwrap_or(true),
        }),
        "window.move_to_workspace" => EntryCall::Command(Command::MoveToWorkspace {
            window: WindowId(req_u64(&params, "window")?),
            workspace: WorkspaceId(req_u64(&params, "workspace")?),
        }),
        "workspace.switch" => EntryCall::Command(Command::SwitchWorkspaceTo {
            id: WorkspaceId(req_u64(&params, "id")?),
        }),
        "workspace.switch_relative" => {
            let dir = match req_string(&params, "direction")?.as_str() {
                "prev" | "previous" | "left" => Switch::Prev,
                "next" | "right" => Switch::Next,
                other => {
                    return Err(format!(
                        "invalid direction '{other}'; expected prev or next"
                    ));
                }
            };
            EntryCall::Command(Command::SwitchWorkspace { dir })
        }
        "app.launch" => {
            let desktop_id = req_string(&params, "desktop_id")?;
            let placement: Option<LaunchPlacement> = match params.get("placement") {
                None | Some(Value::Null) => None,
                Some(v) => Some(
                    serde_json::from_value(v.clone())
                        .map_err(|e| format!("invalid placement: {e}"))?,
                ),
            };
            EntryCall::Command(Command::LaunchApp {
                desktop_id,
                placement,
            })
        }
        "notification.post" => EntryCall::Command(Command::Notify {
            summary: req_string(&params, "summary")?,
            body: params
                .get("body")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            app_id: opt_string(&params, "app_id")?,
            external_id: opt_string(&params, "external_id")?,
        }),
        "notification.dismiss" => EntryCall::Command(Command::DismissNotification {
            id: req_u64(&params, "id")?,
        }),
        "vista.toggle" => EntryCall::Command(Command::ToggleVista),
        "session.quit" => EntryCall::Command(Command::Quit),

        // Audio
        "audio.toggle_mute" => EntryCall::Command(Command::System {
            action: SystemAction::ToggleMute,
        }),
        "audio.step_volume" => EntryCall::Command(Command::System {
            action: SystemAction::StepVolume {
                delta: req_i8(&params, "delta")?,
            },
        }),
        "audio.set_volume" => EntryCall::Command(Command::System {
            action: SystemAction::SetVolume {
                level: req_u8(&params, "level")?,
            },
        }),
        "audio.set_output" => EntryCall::Command(Command::System {
            action: SystemAction::SetAudioOutput {
                name: req_string(&params, "name")?,
            },
        }),
        "audio.set_profile" => EntryCall::Command(Command::System {
            action: SystemAction::SetAudioProfile {
                device: req_string(&params, "device")?,
                profile: req_string(&params, "profile")?,
            },
        }),
        "audio.set_input" => EntryCall::Command(Command::System {
            action: SystemAction::SetAudioInput {
                name: req_string(&params, "name")?,
            },
        }),
        "audio.set_mic_volume" => EntryCall::Command(Command::System {
            action: SystemAction::SetMicrophoneVolume {
                level: req_u8(&params, "level")?,
            },
        }),
        "audio.toggle_mic_mute" => EntryCall::Command(Command::System {
            action: SystemAction::ToggleMicrophoneMute,
        }),

        // Display live controls
        "display.set_brightness" => EntryCall::Command(Command::System {
            action: SystemAction::SetBrightness {
                level: req_u8(&params, "level")?,
            },
        }),
        "display.set_keyboard_brightness" => EntryCall::Command(Command::System {
            action: SystemAction::SetKeyboardBrightness {
                level: req_u8(&params, "level")?,
            },
        }),
        "display.step_keyboard_brightness" => EntryCall::Command(Command::System {
            action: SystemAction::StepKeyboardBrightness,
        }),
        "display.set_power" => EntryCall::Command(Command::System {
            action: SystemAction::SetOutputPower {
                powered: req_bool(&params, "powered")?,
            },
        }),
        "power.set_profile" => EntryCall::Command(Command::System {
            action: SystemAction::SetPowerProfile {
                name: req_string(&params, "name")?,
            },
        }),
        "display.confirm" => EntryCall::Settings(SettingsAction::ConfirmDisplay),

        // Network
        "network.set_wifi" => EntryCall::Command(Command::System {
            action: SystemAction::SetWifi {
                enabled: req_bool(&params, "enabled")?,
            },
        }),
        "network.scan_wifi" => EntryCall::Command(Command::System {
            action: SystemAction::ScanWifi,
        }),
        "network.connect_wifi" => EntryCall::Command(Command::System {
            action: SystemAction::ConnectWifi {
                ssid: req_string(&params, "ssid")?,
                passphrase: opt_string(&params, "passphrase")?,
            },
        }),
        "network.disconnect_wifi" => EntryCall::Command(Command::System {
            action: SystemAction::DisconnectWifi,
        }),
        "network.forget_wifi" => EntryCall::Command(Command::System {
            action: SystemAction::ForgetWifi {
                ssid: req_string(&params, "ssid")?,
            },
        }),
        "network.set_wifi_auto_connect" => EntryCall::Command(Command::System {
            action: SystemAction::SetWifiAutoConnect {
                ssid: req_string(&params, "ssid")?,
                auto_connect: req_bool(&params, "auto_connect")?,
            },
        }),

        // Bluetooth
        "bluetooth.set_enabled" => EntryCall::Command(Command::System {
            action: SystemAction::SetBluetooth {
                enabled: req_bool(&params, "enabled")?,
            },
        }),
        "bluetooth.scan" => EntryCall::Command(Command::System {
            action: SystemAction::ScanBluetooth,
        }),
        "bluetooth.connect" => EntryCall::Command(Command::System {
            action: SystemAction::ConnectBluetooth {
                address: req_string(&params, "address")?,
            },
        }),
        "bluetooth.disconnect" => EntryCall::Command(Command::System {
            action: SystemAction::DisconnectBluetooth {
                address: req_string(&params, "address")?,
            },
        }),
        "bluetooth.pair" => EntryCall::Command(Command::System {
            action: SystemAction::PairBluetooth {
                address: req_string(&params, "address")?,
            },
        }),
        "bluetooth.forget" => EntryCall::Command(Command::System {
            action: SystemAction::ForgetBluetooth {
                address: req_string(&params, "address")?,
            },
        }),

        // DND & Cast
        "dnd.set" => EntryCall::Command(Command::System {
            action: SystemAction::SetDoNotDisturb {
                enabled: req_bool(&params, "enabled")?,
            },
        }),
        "cast.scan" => EntryCall::Command(Command::System {
            action: SystemAction::ScanCast,
        }),
        "cast.stop_scan" => EntryCall::Command(Command::System {
            action: SystemAction::StopCastDiscovery,
        }),
        "cast.connect" => EntryCall::Command(Command::System {
            action: SystemAction::ConnectCast {
                sink: req_string(&params, "sink")?,
            },
        }),
        "cast.disconnect" => EntryCall::Command(Command::System {
            action: SystemAction::DisconnectCast {
                session: req_u64(&params, "session")?,
            },
        }),

        // Session power transitions
        "session.suspend" => EntryCall::Command(Command::System {
            action: SystemAction::Suspend,
        }),
        "session.reboot" => EntryCall::Command(Command::System {
            action: SystemAction::Reboot,
        }),
        "session.power_off" => EntryCall::Command(Command::System {
            action: SystemAction::PowerOff,
        }),

        // Persistent settings transactions (typed JSON payloads matching SettingsAction)
        "settings.set_preferences"
        | "settings.set_input"
        | "display.set_mode"
        | "display.set_topology"
        | "settings.set_power_profiles"
        | "settings.set_hot_zones"
        | "settings.set_sounds"
        | "settings.set_dock"
        | "settings.set_wallpaper"
        | "cast.set_video" => {
            let tag = match id {
                "settings.set_preferences" => "SetDesktopPreferences",
                "settings.set_input" => "SetInput",
                "display.set_mode" => "SetDisplay",
                "display.set_topology" => "SetDisplayTopology",
                "settings.set_power_profiles" => "SetIdle",
                "settings.set_hot_zones" => "SetHotZones",
                "settings.set_sounds" => "SetSounds",
                "settings.set_dock" => "SetDock",
                "settings.set_wallpaper" => "SetWallpaper",
                "cast.set_video" => "SetCastVideo",
                other => return Err(format!("unknown settings entry '{other}'")),
            };
            let mut obj = match params {
                Value::Object(map) => map,
                _ => return Err(format!("entry '{id}' requires a JSON object payload")),
            };
            obj.entry("type".to_string())
                .or_insert_with(|| Value::String(tag.to_string()));
            let action: SettingsAction = serde_json::from_value(Value::Object(obj))
                .map_err(|e| format!("invalid settings payload for '{id}': {e}"))?;
            action.validate().map_err(str::to_owned)?;
            EntryCall::Settings(action)
        }

        other => return Err(format!("unknown desktop entry '{other}'")),
    };

    if let EntryCall::Command(ref cmd) = call {
        cmd.validate().map_err(str::to_owned)?;
    }
    Ok(call)
}

fn desc(
    id: &str,
    domain: &str,
    kind: EntryKind,
    risk: EntryRisk,
    required_caps: ConnectionCapabilities,
    summary: &str,
    input_schema: Value,
) -> EntryDescriptor {
    EntryDescriptor {
        id: id.to_string(),
        domain: domain.to_string(),
        kind,
        risk,
        required_caps,
        summary: summary.to_string(),
        input_schema,
    }
}

/// Complete, authoritative catalog of all semantic desktop entries (ADR-0340).
pub fn catalog() -> Vec<EntryDescriptor> {
    vec![
        // Queries
        desc(
            "desktop.context",
            "desktop",
            EntryKind::Query,
            EntryRisk::ReadOnly,
            cap_query(),
            "Read the unified semantic desktop context (outputs, workspaces, windows, system status, settings, notifications, interaction domains).",
            empty_schema(),
        ),
        desc(
            "window.list",
            "window",
            EntryKind::Query,
            EntryRisk::ReadOnly,
            cap_query(),
            "List visible windows on the active workspace in z-order.",
            empty_schema(),
        ),
        desc(
            "window.list_all",
            "window",
            EntryKind::Query,
            EntryRisk::ReadOnly,
            cap_query(),
            "List all mapped windows across every workspace in z-order.",
            empty_schema(),
        ),
        desc(
            "workspace.list",
            "workspace",
            EntryKind::Query,
            EntryRisk::ReadOnly,
            cap_query(),
            "Inspect outputs and dynamic workspaces.",
            empty_schema(),
        ),
        desc(
            "display.list",
            "display",
            EntryKind::Query,
            EntryRisk::ReadOnly,
            cap_query(),
            "List physical and virtual displays with modes, scale, and geometry.",
            empty_schema(),
        ),
        desc(
            "notification.list",
            "notification",
            EntryKind::Query,
            EntryRisk::ReadOnly,
            cap_query(),
            "List active desktop notifications.",
            empty_schema(),
        ),
        desc(
            "system.status",
            "system",
            EntryKind::Query,
            EntryRisk::ReadOnly,
            cap_query(),
            "Read live system status (audio, brightness, Wi-Fi, Bluetooth, DND, cast, power).",
            empty_schema(),
        ),
        desc(
            "settings.get",
            "settings",
            EntryKind::Query,
            EntryRisk::ReadOnly,
            cap_query(),
            "Read the current persistent desktop settings snapshot and revision.",
            empty_schema(),
        ),
        desc(
            "privacy.interaction_domains",
            "privacy",
            EntryKind::Query,
            EntryRisk::ReadOnly,
            cap_query(),
            "Inspect active Agent Interaction Domains and delegated window authority.",
            empty_schema(),
        ),
        // Window & workspace actions
        desc(
            "window.focus",
            "window",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Focus a window by durable id, optionally revealing its workspace.",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "integer", "minimum": 1 },
                    "reveal": { "type": "boolean", "default": true }
                },
                "required": ["id"],
                "additionalProperties": false
            }),
        ),
        desc(
            "window.minimize",
            "window",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Minimize a window by id.",
            json!({
                "type": "object",
                "properties": { "id": { "type": "integer", "minimum": 1 } },
                "required": ["id"],
                "additionalProperties": false
            }),
        ),
        desc(
            "window.set_maximized",
            "window",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Maximize or restore a window by id.",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "integer", "minimum": 1 },
                    "maximized": { "type": "boolean" }
                },
                "required": ["id", "maximized"],
                "additionalProperties": false
            }),
        ),
        desc(
            "window.set_fullscreen",
            "window",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Enter or exit fullscreen for a window by id.",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "integer", "minimum": 1 },
                    "fullscreen": { "type": "boolean" }
                },
                "required": ["id", "fullscreen"],
                "additionalProperties": false
            }),
        ),
        desc(
            "window.set_always_on_top",
            "window",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Pin or unpin a window above ordinary windows.",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "integer", "minimum": 1 },
                    "on_top": { "type": "boolean" }
                },
                "required": ["id", "on_top"],
                "additionalProperties": false
            }),
        ),
        desc(
            "window.close",
            "window",
            EntryKind::Action,
            EntryRisk::Disruptive,
            cap_control(),
            "Request a window to close by id.",
            json!({
                "type": "object",
                "properties": { "id": { "type": "integer", "minimum": 1 } },
                "required": ["id"],
                "additionalProperties": false
            }),
        ),
        desc(
            "window.move",
            "window",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Begin an interactive move on a window by id.",
            json!({
                "type": "object",
                "properties": { "id": { "type": "integer", "minimum": 1 } },
                "required": ["id"],
                "additionalProperties": false
            }),
        ),
        desc(
            "window.set_geometry",
            "window",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Set a floating window's logical position and size.",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "integer", "minimum": 1 },
                    "x": { "type": "integer" },
                    "y": { "type": "integer" },
                    "width": { "type": "integer", "minimum": 1 },
                    "height": { "type": "integer", "minimum": 1 }
                },
                "required": ["id", "x", "y", "width", "height"],
                "additionalProperties": false
            }),
        ),
        desc(
            "window.cycle",
            "window",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Cycle keyboard focus to the next or previous window.",
            json!({
                "type": "object",
                "properties": { "forward": { "type": "boolean", "default": true } },
                "additionalProperties": false
            }),
        ),
        desc(
            "window.move_to_workspace",
            "window",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Move a window to another workspace.",
            json!({
                "type": "object",
                "properties": {
                    "window": { "type": "integer", "minimum": 1 },
                    "workspace": { "type": "integer", "minimum": 1 }
                },
                "required": ["window", "workspace"],
                "additionalProperties": false
            }),
        ),
        desc(
            "workspace.switch",
            "workspace",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Switch directly to a workspace by id.",
            json!({
                "type": "object",
                "properties": { "id": { "type": "integer", "minimum": 1 } },
                "required": ["id"],
                "additionalProperties": false
            }),
        ),
        desc(
            "workspace.switch_relative",
            "workspace",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Switch to the previous or next workspace on the focused output.",
            json!({
                "type": "object",
                "properties": { "direction": { "type": "string", "enum": ["prev", "next"] } },
                "required": ["direction"],
                "additionalProperties": false
            }),
        ),
        desc(
            "app.launch",
            "app",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Launch an installed desktop application by desktop entry id.",
            json!({
                "type": "object",
                "properties": {
                    "desktop_id": { "type": "string", "minLength": 1 },
                    "placement": { "type": ["object", "null"] }
                },
                "required": ["desktop_id"],
                "additionalProperties": false
            }),
        ),
        desc(
            "notification.post",
            "notification",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Post a desktop notification.",
            json!({
                "type": "object",
                "properties": {
                    "summary": { "type": "string", "minLength": 1 },
                    "body": { "type": "string" },
                    "app_id": { "type": ["string", "null"] },
                    "external_id": { "type": ["string", "null"] }
                },
                "required": ["summary"],
                "additionalProperties": false
            }),
        ),
        desc(
            "notification.dismiss",
            "notification",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Dismiss an active notification by id.",
            json!({
                "type": "object",
                "properties": { "id": { "type": "integer", "minimum": 1 } },
                "required": ["id"],
                "additionalProperties": false
            }),
        ),
        desc(
            "vista.toggle",
            "vista",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Toggle the Vista workspace and window overview.",
            empty_schema(),
        ),
        // Audio
        desc(
            "audio.toggle_mute",
            "audio",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Toggle output audio mute.",
            empty_schema(),
        ),
        desc(
            "audio.step_volume",
            "audio",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Adjust output volume by a signed percentage delta.",
            json!({
                "type": "object",
                "properties": { "delta": { "type": "integer", "minimum": -100, "maximum": 100 } },
                "required": ["delta"],
                "additionalProperties": false
            }),
        ),
        desc(
            "audio.set_volume",
            "audio",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Set output audio volume percentage (0..=100).",
            json!({
                "type": "object",
                "properties": { "level": { "type": "integer", "minimum": 0, "maximum": 100 } },
                "required": ["level"],
                "additionalProperties": false
            }),
        ),
        desc(
            "audio.set_output",
            "audio",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Route audio playback to a named output node.",
            json!({
                "type": "object",
                "properties": { "name": { "type": "string", "minLength": 1 } },
                "required": ["name"],
                "additionalProperties": false
            }),
        ),
        desc(
            "audio.set_profile",
            "audio",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Switch the active profile of a named audio device.",
            json!({
                "type": "object",
                "properties": {
                    "device": { "type": "string", "minLength": 1 },
                    "profile": { "type": "string", "minLength": 1 }
                },
                "required": ["device", "profile"],
                "additionalProperties": false
            }),
        ),
        desc(
            "audio.set_input",
            "audio",
            EntryKind::Action,
            EntryRisk::Sensitive,
            cap_control(),
            "Route microphone capture to a named input node.",
            json!({
                "type": "object",
                "properties": { "name": { "type": "string", "minLength": 1 } },
                "required": ["name"],
                "additionalProperties": false
            }),
        ),
        desc(
            "audio.set_mic_volume",
            "audio",
            EntryKind::Action,
            EntryRisk::Sensitive,
            cap_control(),
            "Set default microphone capture volume percentage (0..=100).",
            json!({
                "type": "object",
                "properties": { "level": { "type": "integer", "minimum": 0, "maximum": 100 } },
                "required": ["level"],
                "additionalProperties": false
            }),
        ),
        desc(
            "audio.toggle_mic_mute",
            "audio",
            EntryKind::Action,
            EntryRisk::Sensitive,
            cap_control(),
            "Toggle default microphone mute (privacy-sensitive control).",
            empty_schema(),
        ),
        // Display
        desc(
            "display.set_brightness",
            "display",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Set screen backlight brightness percentage (0..=100).",
            json!({
                "type": "object",
                "properties": { "level": { "type": "integer", "minimum": 0, "maximum": 100 } },
                "required": ["level"],
                "additionalProperties": false
            }),
        ),
        desc(
            "display.set_keyboard_brightness",
            "display",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Set keyboard backlight percentage (0..=100).",
            json!({
                "type": "object",
                "properties": { "level": { "type": "integer", "minimum": 0, "maximum": 100 } },
                "required": ["level"],
                "additionalProperties": false
            }),
        ),
        desc(
            "display.step_keyboard_brightness",
            "display",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Cycle keyboard backlight through hardware tiers.",
            empty_schema(),
        ),
        desc(
            "display.set_power",
            "display",
            EntryKind::Action,
            EntryRisk::Sensitive,
            cap_control(),
            "Power physical display scanout on or off.",
            json!({
                "type": "object",
                "properties": { "powered": { "type": "boolean" } },
                "required": ["powered"],
                "additionalProperties": false
            }),
        ),
        desc(
            "power.set_profile",
            "power",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Select an active power profile by name.",
            json!({
                "type": "object",
                "properties": { "name": { "type": "string", "minLength": 1 } },
                "required": ["name"],
                "additionalProperties": false
            }),
        ),
        desc(
            "display.set_mode",
            "display",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_session(),
            "Apply and persist display mode, scale, transform, or VRR settings.",
            json!({
                "type": "object",
                "properties": { "settings": { "type": "object" } },
                "required": ["settings"]
            }),
        ),
        desc(
            "display.set_topology",
            "display",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_session(),
            "Switch multi-monitor topology (extend or mirror).",
            json!({
                "type": "object",
                "properties": { "topology": { "type": "object" } },
                "required": ["topology"]
            }),
        ),
        desc(
            "display.confirm",
            "display",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_session(),
            "Confirm the most recent tentative display change.",
            empty_schema(),
        ),
        // Network
        desc(
            "network.set_wifi",
            "network",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Enable or disable the Wi-Fi radio.",
            json!({
                "type": "object",
                "properties": { "enabled": { "type": "boolean" } },
                "required": ["enabled"],
                "additionalProperties": false
            }),
        ),
        desc(
            "network.scan_wifi",
            "network",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Trigger an active Wi-Fi scan.",
            empty_schema(),
        ),
        desc(
            "network.connect_wifi",
            "network",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Connect to a Wi-Fi network by SSID.",
            json!({
                "type": "object",
                "properties": {
                    "ssid": { "type": "string", "minLength": 1 },
                    "passphrase": { "type": ["string", "null"] }
                },
                "required": ["ssid"],
                "additionalProperties": false
            }),
        ),
        desc(
            "network.disconnect_wifi",
            "network",
            EntryKind::Action,
            EntryRisk::Disruptive,
            cap_control(),
            "Disconnect from the active Wi-Fi network.",
            empty_schema(),
        ),
        desc(
            "network.forget_wifi",
            "network",
            EntryKind::Action,
            EntryRisk::Disruptive,
            cap_control(),
            "Forget saved credentials for a Wi-Fi SSID.",
            json!({
                "type": "object",
                "properties": { "ssid": { "type": "string", "minLength": 1 } },
                "required": ["ssid"],
                "additionalProperties": false
            }),
        ),
        desc(
            "network.set_wifi_auto_connect",
            "network",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Toggle auto-connect for a saved Wi-Fi SSID.",
            json!({
                "type": "object",
                "properties": {
                    "ssid": { "type": "string", "minLength": 1 },
                    "auto_connect": { "type": "boolean" }
                },
                "required": ["ssid", "auto_connect"],
                "additionalProperties": false
            }),
        ),
        // Bluetooth
        desc(
            "bluetooth.set_enabled",
            "bluetooth",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Enable or disable the Bluetooth radio.",
            json!({
                "type": "object",
                "properties": { "enabled": { "type": "boolean" } },
                "required": ["enabled"],
                "additionalProperties": false
            }),
        ),
        desc(
            "bluetooth.scan",
            "bluetooth",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Start a Bluetooth peripheral discovery scan.",
            empty_schema(),
        ),
        desc(
            "bluetooth.connect",
            "bluetooth",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Connect to a Bluetooth peripheral by address.",
            json!({
                "type": "object",
                "properties": { "address": { "type": "string", "minLength": 1 } },
                "required": ["address"],
                "additionalProperties": false
            }),
        ),
        desc(
            "bluetooth.disconnect",
            "bluetooth",
            EntryKind::Action,
            EntryRisk::Disruptive,
            cap_control(),
            "Disconnect from a Bluetooth peripheral by address.",
            json!({
                "type": "object",
                "properties": { "address": { "type": "string", "minLength": 1 } },
                "required": ["address"],
                "additionalProperties": false
            }),
        ),
        desc(
            "bluetooth.pair",
            "bluetooth",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Pair with a discovered Bluetooth peripheral by address.",
            json!({
                "type": "object",
                "properties": { "address": { "type": "string", "minLength": 1 } },
                "required": ["address"],
                "additionalProperties": false
            }),
        ),
        desc(
            "bluetooth.forget",
            "bluetooth",
            EntryKind::Action,
            EntryRisk::Disruptive,
            cap_control(),
            "Remove host pairing keys for a Bluetooth peripheral.",
            json!({
                "type": "object",
                "properties": { "address": { "type": "string", "minLength": 1 } },
                "required": ["address"],
                "additionalProperties": false
            }),
        ),
        // DND & Cast
        desc(
            "dnd.set",
            "dnd",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Enable or disable Do Not Disturb mode.",
            json!({
                "type": "object",
                "properties": { "enabled": { "type": "boolean" } },
                "required": ["enabled"],
                "additionalProperties": false
            }),
        ),
        desc(
            "cast.scan",
            "cast",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Scan for wireless display (Miracast) sinks.",
            empty_schema(),
        ),
        desc(
            "cast.stop_scan",
            "cast",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Stop wireless display discovery.",
            empty_schema(),
        ),
        desc(
            "cast.connect",
            "cast",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_control(),
            "Start casting to a discovered wireless sink.",
            json!({
                "type": "object",
                "properties": { "sink": { "type": "string", "minLength": 1 } },
                "required": ["sink"],
                "additionalProperties": false
            }),
        ),
        desc(
            "cast.disconnect",
            "cast",
            EntryKind::Action,
            EntryRisk::Disruptive,
            cap_control(),
            "Stop an active wireless casting session.",
            json!({
                "type": "object",
                "properties": { "session": { "type": "integer", "minimum": 1 } },
                "required": ["session"],
                "additionalProperties": false
            }),
        ),
        desc(
            "cast.set_video",
            "cast",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_session(),
            "Update persistent wireless cast video preferences.",
            json!({
                "type": "object",
                "properties": { "preferences": { "type": "object" } },
                "required": ["preferences"]
            }),
        ),
        // Persistent settings
        desc(
            "settings.set_preferences",
            "settings",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_session(),
            "Update desktop preferences (color scheme, palette, accent, motion, material).",
            json!({
                "type": "object",
                "properties": { "preferences": { "type": "object" } },
                "required": ["preferences"]
            }),
        ),
        desc(
            "settings.set_input",
            "settings",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_session(),
            "Update keyboard, mouse, and touchpad input settings.",
            json!({
                "type": "object",
                "properties": { "config": { "type": "object" } },
                "required": ["config"]
            }),
        ),
        desc(
            "settings.set_power_profiles",
            "settings",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_session(),
            "Update named power and idle profiles.",
            json!({
                "type": "object",
                "properties": { "settings": { "type": "object" } },
                "required": ["settings"]
            }),
        ),
        desc(
            "settings.set_hot_zones",
            "settings",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_session(),
            "Update screen-edge hot zone bindings.",
            json!({
                "type": "object",
                "properties": { "bindings": { "type": ["array", "null"] } }
            }),
        ),
        desc(
            "settings.set_sounds",
            "settings",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_session(),
            "Update desktop sound preferences.",
            json!({
                "type": "object",
                "properties": { "settings": { "type": "object" } },
                "required": ["settings"]
            }),
        ),
        desc(
            "settings.set_dock",
            "settings",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_session(),
            "Update dock layout and behavior settings.",
            json!({
                "type": "object",
                "properties": { "settings": { "type": "object" } },
                "required": ["settings"]
            }),
        ),
        desc(
            "settings.set_wallpaper",
            "settings",
            EntryKind::Action,
            EntryRisk::Reversible,
            cap_session(),
            "Update wallpaper mode and source settings.",
            json!({
                "type": "object",
                "properties": { "settings": { "type": "object" } },
                "required": ["settings"]
            }),
        ),
        // Session lifecycle
        desc(
            "session.suspend",
            "session",
            EntryKind::Session,
            EntryRisk::Sensitive,
            cap_control(),
            "Suspend the machine.",
            empty_schema(),
        ),
        desc(
            "session.reboot",
            "session",
            EntryKind::Session,
            EntryRisk::Sensitive,
            cap_control(),
            "Reboot the machine.",
            empty_schema(),
        ),
        desc(
            "session.power_off",
            "session",
            EntryKind::Session,
            EntryRisk::Sensitive,
            cap_control(),
            "Power off the machine.",
            empty_schema(),
        ),
        desc(
            "session.quit",
            "session",
            EntryKind::Session,
            EntryRisk::Sensitive,
            cap_session(),
            "Quit the Tessera compositor session.",
            empty_schema(),
        ),
    ]
}

/// Look up one entry descriptor by canonical id.
pub fn descriptor(id: &str) -> Option<EntryDescriptor> {
    catalog().into_iter().find(|entry| entry.id == id)
}

/// Fine-grained [`ActorCapability`] required by one canonical entry id.
///
/// Returns `None` for `desktop.context` (which populates only the observation
/// classes the caller's scope permits) or unknown ids.
pub fn required_actor_capability(id: &str) -> Option<ActorCapability> {
    use ActorCapability as Cap;
    match id {
        "desktop.context" => None,
        "window.list" | "window.list_all" => Some(Cap::ObserveWindows),
        "workspace.list" => Some(Cap::ObserveWorkspaces),
        "display.list" => Some(Cap::ObserveOutputs),
        "notification.list" => Some(Cap::ObserveNotifications),
        "system.status" => Some(Cap::ObserveSystem),
        "settings.get" => Some(Cap::ObserveSettings),
        "privacy.interaction_domains" => Some(Cap::ObserveInteractionDomains),
        "window.focus" => Some(Cap::Focus),
        "window.cycle" => Some(Cap::Cycle),
        "window.minimize" => Some(Cap::Minimize),
        "window.set_maximized" => Some(Cap::SetWindowMaximized),
        "window.set_fullscreen" => Some(Cap::SetWindowFullscreen),
        "window.set_always_on_top" => Some(Cap::SetWindowAlwaysOnTop),
        "window.close" => Some(Cap::Close),
        "window.move" => Some(Cap::Move),
        "window.set_geometry" => Some(Cap::SetWindowGeometry),
        "window.move_to_workspace" => Some(Cap::MoveToWorkspace),
        "workspace.switch" | "workspace.switch_relative" => Some(Cap::SwitchWorkspace),
        "app.launch" => Some(Cap::LaunchApp),
        "notification.post" => Some(Cap::Notify),
        "notification.dismiss" => Some(Cap::DismissNotification),
        "vista.toggle" => Some(Cap::ToggleVista),
        "audio.toggle_mute" | "audio.step_volume" | "audio.set_volume" | "audio.set_output"
        | "audio.set_profile" => Some(Cap::ControlAudioOutput),
        "audio.set_input" | "audio.set_mic_volume" | "audio.toggle_mic_mute" => {
            Some(Cap::ControlAudioInput)
        }
        "display.set_brightness" | "display.set_power" => Some(Cap::ControlBacklight),
        "display.set_keyboard_brightness" | "display.step_keyboard_brightness" => {
            Some(Cap::ControlKeyboardBacklight)
        }
        "power.set_profile" => Some(Cap::ControlPowerMode),
        "display.set_mode" | "display.set_topology" | "display.confirm" | "cast.set_video" => {
            Some(Cap::WriteSettingsDisplay)
        }
        "network.set_wifi"
        | "network.scan_wifi"
        | "network.connect_wifi"
        | "network.disconnect_wifi"
        | "network.forget_wifi"
        | "network.set_wifi_auto_connect" => Some(Cap::ControlWifi),
        "bluetooth.set_enabled"
        | "bluetooth.scan"
        | "bluetooth.connect"
        | "bluetooth.disconnect"
        | "bluetooth.pair"
        | "bluetooth.forget" => Some(Cap::ControlBluetooth),
        "dnd.set" => Some(Cap::ControlDoNotDisturb),
        "cast.scan" | "cast.stop_scan" | "cast.connect" | "cast.disconnect" => {
            Some(Cap::ControlCast)
        }
        "settings.set_preferences" => Some(Cap::WriteSettingsPreferences),
        "settings.set_input" => Some(Cap::WriteSettingsInput),
        "settings.set_power_profiles" => Some(Cap::WriteSettingsIdle),
        "settings.set_hot_zones" => Some(Cap::WriteSettingsHotZones),
        "settings.set_sounds" => Some(Cap::WriteSettingsSounds),
        "settings.set_dock" => Some(Cap::WriteSettingsDock),
        "settings.set_wallpaper" => Some(Cap::WriteSettingsWallpaper),
        "session.suspend" | "session.reboot" | "session.power_off" => Some(Cap::ControlHostPower),
        "session.quit" => Some(Cap::QuitSession),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn test_inv_entry_catalog_roundtrip_and_uniqueness() {
        let entries = catalog();
        assert!(!entries.is_empty());

        let mut seen = HashSet::new();
        for entry in &entries {
            assert!(
                entry.id.contains('.'),
                "entry id '{}' must be dot-namespaced",
                entry.id
            );
            assert!(
                seen.insert(entry.id.clone()),
                "duplicate entry id '{}'",
                entry.id
            );
            assert!(
                entry.input_schema.is_object(),
                "entry '{}' input_schema must be a JSON object",
                entry.id
            );
            assert_eq!(
                entry.input_schema.get("type").and_then(Value::as_str),
                Some("object"),
                "entry '{}' schema must declare type=object",
                entry.id
            );
            if entry.kind == EntryKind::Query {
                let decoded = decode_entry(&entry.id, json!({}))
                    .unwrap_or_else(|e| panic!("query '{}' failed to decode: {e}", entry.id));
                assert_eq!(decoded.id(), entry.id);
                assert_eq!(decoded.risk(), EntryRisk::ReadOnly);
            }
        }

        // Verify exhaustive typed round-trip across EVERY non-settings Action,
        // Session, and Query entry in the catalog.
        let mut tested = HashSet::new();
        let samples = vec![
            EntryCall::Query(EntryQuery::DesktopContext),
            EntryCall::Query(EntryQuery::Windows { all: false }),
            EntryCall::Query(EntryQuery::Windows { all: true }),
            EntryCall::Query(EntryQuery::Workspaces),
            EntryCall::Query(EntryQuery::Outputs),
            EntryCall::Query(EntryQuery::Notifications),
            EntryCall::Query(EntryQuery::SystemStatus),
            EntryCall::Query(EntryQuery::Settings),
            EntryCall::Query(EntryQuery::InteractionDomains),
            EntryCall::Command(Command::Focus {
                id: WindowId(7),
                reveal: false,
            }),
            EntryCall::Command(Command::Minimize { id: WindowId(7) }),
            EntryCall::Command(Command::SetMaximized {
                id: WindowId(7),
                maximized: true,
            }),
            EntryCall::Command(Command::SetFullscreen {
                id: WindowId(7),
                fullscreen: true,
            }),
            EntryCall::Command(Command::SetAlwaysOnTop {
                id: WindowId(7),
                on_top: true,
            }),
            EntryCall::Command(Command::Close { id: WindowId(9) }),
            EntryCall::Command(Command::Move { id: WindowId(7) }),
            EntryCall::Command(Command::SetWindowGeometry {
                id: WindowId(7),
                rect: Rect::new(10, 20, 800, 600),
            }),
            EntryCall::Command(Command::Cycle { forward: true }),
            EntryCall::Command(Command::MoveToWorkspace {
                window: WindowId(7),
                workspace: WorkspaceId(2),
            }),
            EntryCall::Command(Command::SwitchWorkspaceTo { id: WorkspaceId(2) }),
            EntryCall::Command(Command::SwitchWorkspace { dir: Switch::Next }),
            EntryCall::Command(Command::LaunchApp {
                desktop_id: "org.example.App".into(),
                placement: None,
            }),
            EntryCall::Command(Command::Notify {
                summary: "Hi".into(),
                body: "Body".into(),
                app_id: Some("nora".into()),
                external_id: None,
            }),
            EntryCall::Command(Command::DismissNotification { id: 3 }),
            EntryCall::Command(Command::ToggleVista),
            EntryCall::Command(Command::System {
                action: SystemAction::ToggleMute,
            }),
            EntryCall::Command(Command::System {
                action: SystemAction::StepVolume { delta: 5 },
            }),
            EntryCall::Command(Command::System {
                action: SystemAction::SetVolume { level: 65 },
            }),
            EntryCall::Command(Command::System {
                action: SystemAction::SetAudioOutput {
                    name: "alsa_output.0".into(),
                },
            }),
            EntryCall::Command(Command::System {
                action: SystemAction::SetAudioProfile {
                    device: "bluez_card.AA_BB".into(),
                    profile: "a2dp-sink".into(),
                },
            }),
            EntryCall::Command(Command::System {
                action: SystemAction::SetAudioInput {
                    name: "alsa_input.0".into(),
                },
            }),
            EntryCall::Command(Command::System {
                action: SystemAction::SetMicrophoneVolume { level: 80 },
            }),
            EntryCall::Command(Command::System {
                action: SystemAction::ToggleMicrophoneMute,
            }),
            EntryCall::Command(Command::System {
                action: SystemAction::SetBrightness { level: 70 },
            }),
            EntryCall::Command(Command::System {
                action: SystemAction::SetKeyboardBrightness { level: 50 },
            }),
            EntryCall::Command(Command::System {
                action: SystemAction::StepKeyboardBrightness,
            }),
            EntryCall::Command(Command::System {
                action: SystemAction::SetOutputPower { powered: true },
            }),
            EntryCall::Command(Command::System {
                action: SystemAction::SetPowerProfile {
                    name: "balanced".into(),
                },
            }),
            EntryCall::Command(Command::System {
                action: SystemAction::SetWifi { enabled: true },
            }),
            EntryCall::Command(Command::System {
                action: SystemAction::ScanWifi,
            }),
            EntryCall::Command(Command::System {
                action: SystemAction::ConnectWifi {
                    ssid: "Studio".into(),
                    passphrase: None,
                },
            }),
            EntryCall::Command(Command::System {
                action: SystemAction::DisconnectWifi,
            }),
            EntryCall::Command(Command::System {
                action: SystemAction::ForgetWifi {
                    ssid: "Studio".into(),
                },
            }),
            EntryCall::Command(Command::System {
                action: SystemAction::SetWifiAutoConnect {
                    ssid: "Studio".into(),
                    auto_connect: true,
                },
            }),
            EntryCall::Command(Command::System {
                action: SystemAction::SetBluetooth { enabled: true },
            }),
            EntryCall::Command(Command::System {
                action: SystemAction::ScanBluetooth,
            }),
            EntryCall::Command(Command::System {
                action: SystemAction::ConnectBluetooth {
                    address: "AA:BB:CC:DD:EE:FF".into(),
                },
            }),
            EntryCall::Command(Command::System {
                action: SystemAction::DisconnectBluetooth {
                    address: "AA:BB:CC:DD:EE:FF".into(),
                },
            }),
            EntryCall::Command(Command::System {
                action: SystemAction::PairBluetooth {
                    address: "AA:BB:CC:DD:EE:FF".into(),
                },
            }),
            EntryCall::Command(Command::System {
                action: SystemAction::ForgetBluetooth {
                    address: "AA:BB:CC:DD:EE:FF".into(),
                },
            }),
            EntryCall::Command(Command::System {
                action: SystemAction::SetDoNotDisturb { enabled: true },
            }),
            EntryCall::Command(Command::System {
                action: SystemAction::ScanCast,
            }),
            EntryCall::Command(Command::System {
                action: SystemAction::StopCastDiscovery,
            }),
            EntryCall::Command(Command::System {
                action: SystemAction::ConnectCast {
                    sink: "living-room".into(),
                },
            }),
            EntryCall::Command(Command::System {
                action: SystemAction::DisconnectCast { session: 1 },
            }),
            EntryCall::Command(Command::System {
                action: SystemAction::Suspend,
            }),
            EntryCall::Command(Command::System {
                action: SystemAction::Reboot,
            }),
            EntryCall::Command(Command::System {
                action: SystemAction::PowerOff,
            }),
            EntryCall::Command(Command::Quit),
            EntryCall::Settings(SettingsAction::ConfirmDisplay),
        ];

        for call in samples {
            let (id, params) = call.to_wire();
            tested.insert(id.clone());
            let decoded = decode_entry(&id, params)
                .unwrap_or_else(|e| panic!("sample '{id}' failed to round-trip: {e}"));
            assert_eq!(decoded, call);
            let meta = descriptor(&id).expect("sample must exist in catalog");
            assert_eq!(meta.risk, call.risk());
            assert_eq!(meta.required_caps, call.required_caps());
            assert_eq!(
                required_actor_capability(&id),
                call.required_actor_capability(),
                "actor capability mismatch for entry '{id}'"
            );
        }

        // Every catalog entry except `desktop.context` must declare an
        // authoritative ActorCapability so scope filtering never drifts.
        for entry in &entries {
            if entry.id == "desktop.context" {
                assert_eq!(required_actor_capability(&entry.id), None);
            } else {
                assert!(
                    required_actor_capability(&entry.id).is_some(),
                    "catalog entry '{}' missing required_actor_capability mapping",
                    entry.id
                );
            }
        }

        // Every remaining catalog entry must be a structured SettingsAction variant.
        for entry in &entries {
            if !tested.contains(&entry.id) {
                assert!(
                    matches!(
                        entry.id.as_str(),
                        "settings.set_preferences"
                            | "settings.set_input"
                            | "display.set_mode"
                            | "display.set_topology"
                            | "settings.set_power_profiles"
                            | "settings.set_hot_zones"
                            | "settings.set_sounds"
                            | "settings.set_dock"
                            | "settings.set_wallpaper"
                            | "cast.set_video"
                    ),
                    "catalog entry '{}' is missing from exhaustive round-trip coverage",
                    entry.id
                );
            }
        }

        assert!(decode_entry("unknown.verb", json!({})).is_err());
    }
}
