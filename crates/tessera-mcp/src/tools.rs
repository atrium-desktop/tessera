use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tessera_authority::interaction_domain::HUMAN_INTERACTION_DOMAIN;
use tessera_authority::interaction_domain::InteractionDomainId;
use tessera_authority::interaction_domain::InteractionDomainMutation;
use tessera_authority::interaction_domain::InteractionDomainState;
use tessera_desktop::window::WindowId;
use tessera_desktop::workspace::LaunchPlacement;
use tessera_desktop::workspace::Switch;
use tessera_desktop::workspace::WorkspaceId;
use tessera_ipc::Client;
use tessera_primitives::Point;
use tessera_primitives::Rect;
use tessera_primitives::input::SyntheticInputAction;
use tessera_protocol::{
    ActorCapability, Command, ConnectionCapabilities, Effect, InteractionDomainAction,
    InteractionDomainActionResult, JournalMutation, ObservationToken, Scope,
};

use crate::{BridgeConfig, BridgeMode};
use tessera_ipc::{InteractionDomainSession, ManagedInteractionDomain};

const MAX_JOURNAL_ENTRIES: usize = 200;
const MAX_APP_RESULTS: usize = 200;
const MAX_INPUT_ACTIONS: usize = 64;
const MAX_INLINE_MCP_IMAGE_BYTES: usize = 32 * 1024 * 1024;

/// ConnectionCapabilities, negotiated protocol revision, and resource/operation allowlists.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ToolGrant {
    pub protocol_version: u32,
    pub capabilities: ConnectionCapabilities,
    pub scope: Scope,
}

/// Evidence returned by the live, low-risk compositor smoke test.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct SmokeReport {
    pub status: &'static str,
    pub mode: &'static str,
    pub label: String,
    pub notification: SmokeNotificationReport,
    pub interaction_domain: SmokeInteractionDomainReport,
    pub visual: SmokeVisualReport,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct SmokeNotificationReport {
    pub started_id: u64,
    pub id: u64,
    pub summary: String,
    pub observed_in_compositor_state: bool,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct SmokeInteractionDomainReport {
    pub id: u64,
    pub created_by_smoke: bool,
    pub lifecycle: Vec<String>,
    pub cleanup: &'static str,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct SmokeVisualReport {
    pub status_indicator: &'static str,
    pub details_surface: &'static str,
    pub observation_millis: u128,
    pub input_probe: Option<SmokeInputReport>,
}

/// Evidence for the opt-in, non-clicking Agent input smoke probe.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct SmokeInputReport {
    pub window_id: u64,
    pub action: &'static str,
    pub local_position: Point,
    pub journal_sequence: u64,
    pub applied: bool,
    pub window_restored_to_human: bool,
}

/// One MCP-advertised tool definition.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ToolDefinition {
    pub name: &'static str,
    pub description: &'static str,
    pub input_schema: Value,
    pub read_only: bool,
    pub destructive: bool,
}

impl ToolDefinition {
    pub fn to_mcp(&self) -> Value {
        json!({
            "name": self.name,
            "description": self.description,
            "inputSchema": self.input_schema,
            "annotations": {
                "readOnlyHint": self.read_only,
                "destructiveHint": self.destructive,
                "idempotentHint": self.read_only,
                "openWorldHint": false
            }
        })
    }
}

/// Per-request bound for mutation calls that may block on an interactive
/// runtime grant (ADR-0088): the compositor's interaction timeout is 300 s,
/// plus margin.
const GRANT_TIMEOUT: Duration = Duration::from_secs(360);

/// Successful platform call plus optional MCP image content.
#[derive(Debug)]
pub(crate) struct ToolCallResult {
    pub value: Value,
    pub image_png: Option<Vec<u8>>,
}

impl ToolCallResult {
    pub(crate) fn json(value: Value) -> Self {
        Self {
            value,
            image_png: None,
        }
    }
}

/// Scoped Tessera platform service consumed by the MCP transport.
pub struct TesseraPlatform {
    config: BridgeConfig,
    grant: ToolGrant,
    interaction_domain: InteractionDomainSession,
    /// The one persistent broker connection for this platform (ADR-0125):
    /// lease renewal is lazy and a wedge re-pairs transparently, so
    /// observation tokens are always consumed on the connection that
    /// issued them and no lease map is needed.
    conn: tessera_ipc::PersistentConnection,
}

mod platform;

/// The operation families this bridge can ever request: the catalog the
/// pairing prompt shows and the compositor-approved ceiling is checked
/// against (ADR-0088).
fn catalog_ops(mode: BridgeMode) -> Vec<ActorCapability> {
    if mode != BridgeMode::Desktop {
        let mut ops = vec![
            if mode == BridgeMode::Workspace {
                ActorCapability::ObserveOwnInteractionDomains
            } else {
                ActorCapability::ObserveInteractionDomains
            },
            ActorCapability::CreateInteractionDomain,
            if mode == BridgeMode::Workspace {
                ActorCapability::SetInteractionDomainState
            } else {
                ActorCapability::TransactInteractionDomain
            },
            ActorCapability::RevokeInteractionDomain,
            ActorCapability::CaptureInteractionDomain,
            ActorCapability::ObserveInteractionDomain,
            ActorCapability::InjectInteractionDomainInput,
        ];
        if mode == BridgeMode::Workspace {
            ops.push(ActorCapability::LaunchInInteractionDomain);
        }
        return ops;
    }
    vec![
        ActorCapability::ControlDesktop,
        ActorCapability::ObserveWindows,
        ActorCapability::ObserveWorkspaces,
        ActorCapability::ObserveOutputs,
        ActorCapability::ObserveNotifications,
        ActorCapability::ObserveJournal,
        ActorCapability::ObserveInteractionDomains,
        ActorCapability::Focus,
        ActorCapability::Minimize,
        ActorCapability::Close,
        ActorCapability::MoveToWorkspace,
        ActorCapability::SwitchWorkspace,
        ActorCapability::SetWindowGeometry,
        ActorCapability::SetWindowMaximized,
        ActorCapability::SetWindowFullscreen,
        ActorCapability::SetWindowAlwaysOnTop,
        ActorCapability::ToggleVista,
        ActorCapability::Notify,
        ActorCapability::CreateInteractionDomain,
        ActorCapability::TransactInteractionDomain,
        ActorCapability::RevokeInteractionDomain,
        ActorCapability::CaptureInteractionDomain,
        ActorCapability::CaptureWindow,
        ActorCapability::ObserveInteractionDomain,
        ActorCapability::LaunchInInteractionDomain,
        ActorCapability::LaunchApp,
        ActorCapability::InjectInteractionDomainInput,
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToolKind {
    DesktopControl,
    DesktopObserve,
    DesktopCapture,
    DesktopAct,
    DesktopSnapshot,
    DesktopContext,
    DesktopEntryList,
    DesktopEntryCall,
    DesktopJournal,
    AppsList,
    LaunchApp,
    FocusWindow,
    MinimizeWindow,
    CloseWindow,
    MoveWindowToWorkspace,
    SwitchWorkspace,
    SwitchWorkspaceTo,
    SetWindowGeometry,
    ToggleVista,
    PostNotification,
    InteractionDomainStatus,
    InteractionDomainEnsure,
    InteractionDomainLaunchApp,
    InteractionDomainPreviewTransfer,
    InteractionDomainTransferWindow,
    InteractionDomainSetState,
    InteractionDomainObserve,
    InteractionDomainCapture,
    InteractionDomainAct,
    InteractionDomainLookup,
    InteractionDomainWait,
    InteractionDomainReset,
    WindowCapture,
}

pub(crate) fn known_tool(name: &str) -> bool {
    ToolKind::from_name(name).is_some()
}

impl ToolKind {
    const ALL: [Self; 33] = [
        Self::DesktopControl,
        Self::DesktopObserve,
        Self::DesktopCapture,
        Self::DesktopAct,
        Self::DesktopSnapshot,
        Self::DesktopContext,
        Self::DesktopEntryList,
        Self::DesktopEntryCall,
        Self::DesktopJournal,
        Self::AppsList,
        Self::LaunchApp,
        Self::FocusWindow,
        Self::MinimizeWindow,
        Self::CloseWindow,
        Self::MoveWindowToWorkspace,
        Self::SwitchWorkspace,
        Self::SwitchWorkspaceTo,
        Self::SetWindowGeometry,
        Self::ToggleVista,
        Self::PostNotification,
        Self::InteractionDomainStatus,
        Self::InteractionDomainEnsure,
        Self::InteractionDomainLaunchApp,
        Self::InteractionDomainPreviewTransfer,
        Self::InteractionDomainTransferWindow,
        Self::InteractionDomainSetState,
        Self::InteractionDomainObserve,
        Self::InteractionDomainCapture,
        Self::InteractionDomainAct,
        Self::InteractionDomainLookup,
        Self::InteractionDomainWait,
        Self::InteractionDomainReset,
        Self::WindowCapture,
    ];

    fn from_name(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|kind| kind.definition().name == name)
    }

    fn in_mode(self, mode: BridgeMode) -> bool {
        match self {
            Self::InteractionDomainStatus
            | Self::InteractionDomainEnsure
            | Self::InteractionDomainObserve
            | Self::InteractionDomainCapture
            | Self::InteractionDomainAct
            | Self::InteractionDomainLookup
            | Self::InteractionDomainWait
            | Self::InteractionDomainSetState
            | Self::InteractionDomainReset => true,
            Self::AppsList | Self::InteractionDomainLaunchApp => {
                !matches!(mode, BridgeMode::Window(_))
            }
            Self::InteractionDomainPreviewTransfer | Self::InteractionDomainTransferWindow => {
                mode != BridgeMode::Workspace
            }
            _ => mode == BridgeMode::Desktop,
        }
    }

    fn for_connector(self, mode: BridgeMode, version: u32) -> ToolDefinition {
        let mut tool = self.definition();
        if version >= tessera_protocol::WORKSPACE_INPUT_MIN_PROTOCOL_VERSION {
            match self {
                Self::InteractionDomainAct if !matches!(mode, BridgeMode::Window(_)) => {
                    let space = &mut tool.input_schema["properties"]["coordinate_space"];
                    space["enum"] = json!(["window_local", "workspace_local", "capture_pixel"]);
                    space["description"] = json!(
                        "Use window_local for app content, workspace_local for logical points relative to the private virtual output origin (see windows[].bounds), or capture_pixel for the returned raster. Each batch must hit one target_window_id."
                    );
                }
                Self::InteractionDomainWait => {
                    tool.input_schema = wait_schema(true);
                    tool.description = "Wait for window_opened (any new toplevel, including a new app), toplevel_joined_group, window_closed or window_region_updated after view_cursor. Observe again to verify the app and window.";
                }
                _ => {}
            }
        }
        if let BridgeMode::Window(id) = mode
            && matches!(
                self,
                Self::InteractionDomainPreviewTransfer | Self::InteractionDomainTransferWindow
            )
        {
            tool.input_schema["properties"]["window_id"]["const"] = json!(id.get());
        }
        tool
    }

    fn allowed(self, grant: &ToolGrant) -> bool {
        let observes = |op| grant.scope.permits_observation(op);
        let lists_domains = observes(ActorCapability::ObserveInteractionDomains)
            || (grant.protocol_version >= tessera_protocol::WORKSPACE_AUTHORITY_VERSION
                && observes(ActorCapability::ObserveOwnInteractionDomains));
        let (capability, op) = match self {
            Self::DesktopSnapshot => {
                return grant.capabilities.query
                    && [
                        ActorCapability::ObserveWindows,
                        ActorCapability::ObserveWorkspaces,
                        ActorCapability::ObserveOutputs,
                        ActorCapability::ObserveInteractionDomains,
                    ]
                    .into_iter()
                    .all(observes);
            }
            Self::DesktopContext | Self::DesktopEntryList => {
                return grant.protocol_version >= tessera_protocol::UNIFIED_ENTRY_VERSION
                    && grant.capabilities.query;
            }
            Self::DesktopEntryCall => {
                return grant.protocol_version >= tessera_protocol::UNIFIED_ENTRY_VERSION
                    && (grant.capabilities.query || grant.capabilities.control);
            }
            Self::DesktopJournal => {
                return grant.capabilities.query && observes(ActorCapability::ObserveJournal);
            }
            Self::InteractionDomainPreviewTransfer => {
                return grant.protocol_version
                    >= tessera_protocol::COMPUTER_USE_MIN_PROTOCOL_VERSION
                    && grant.capabilities.query
                    && observes(ActorCapability::ObserveInteractionDomains);
            }
            Self::InteractionDomainStatus => return grant.capabilities.query && lists_domains,
            Self::AppsList => return grant.capabilities.query,
            Self::DesktopControl
            | Self::DesktopObserve
            | Self::DesktopCapture
            | Self::DesktopAct => {
                return grant.protocol_version >= tessera_protocol::DESKTOP_CONTROL_VERSION
                    && grant.capabilities.input
                    && grant.capabilities.control
                    && grant.scope.can_request_desktop_control();
            }
            Self::LaunchApp => (grant.capabilities.control, ActorCapability::LaunchApp),
            Self::FocusWindow => (grant.capabilities.control, ActorCapability::Focus),
            Self::MinimizeWindow => (grant.capabilities.control, ActorCapability::Minimize),
            Self::CloseWindow => (grant.capabilities.control, ActorCapability::Close),
            Self::MoveWindowToWorkspace => {
                (grant.capabilities.control, ActorCapability::MoveToWorkspace)
            }
            Self::SwitchWorkspace | Self::SwitchWorkspaceTo => {
                (grant.capabilities.control, ActorCapability::SwitchWorkspace)
            }
            Self::SetWindowGeometry => (
                grant.capabilities.control,
                ActorCapability::SetWindowGeometry,
            ),
            Self::ToggleVista => (grant.capabilities.control, ActorCapability::ToggleVista),
            Self::PostNotification => (grant.capabilities.control, ActorCapability::Notify),
            Self::InteractionDomainEnsure => (
                grant.capabilities.interaction_domain,
                ActorCapability::CreateInteractionDomain,
            ),
            Self::InteractionDomainLaunchApp => (
                grant.capabilities.interaction_domain,
                ActorCapability::LaunchInInteractionDomain,
            ),
            Self::InteractionDomainTransferWindow | Self::InteractionDomainSetState => (
                grant.capabilities.interaction_domain,
                ActorCapability::TransactInteractionDomain,
            ),
            Self::InteractionDomainCapture => (
                grant.capabilities.interaction_domain,
                ActorCapability::CaptureInteractionDomain,
            ),
            Self::InteractionDomainObserve
            | Self::InteractionDomainLookup
            | Self::InteractionDomainWait => (
                grant.capabilities.query,
                ActorCapability::ObserveInteractionDomain,
            ),
            Self::InteractionDomainAct => (
                grant.capabilities.input,
                ActorCapability::InjectInteractionDomainInput,
            ),
            Self::InteractionDomainReset => (
                grant.capabilities.interaction_domain,
                ActorCapability::RevokeInteractionDomain,
            ),
            Self::WindowCapture => (grant.capabilities.control, ActorCapability::CaptureWindow),
        };
        // RFC-0001: v40 computer-use operations are withheld when connected to
        // an older server revision rather than degrading silently.
        if matches!(
            self,
            Self::InteractionDomainTransferWindow
                | Self::InteractionDomainObserve
                | Self::InteractionDomainCapture
                | Self::InteractionDomainAct
                | Self::InteractionDomainLookup
                | Self::InteractionDomainWait
        ) && grant.protocol_version < tessera_protocol::COMPUTER_USE_MIN_PROTOCOL_VERSION
        {
            return false;
        }
        let listed = |op| grant.scope.pregrants(op) || grant.scope.asks(op);
        let requestable = listed(op)
            || (self == Self::InteractionDomainSetState
                && grant.protocol_version >= tessera_protocol::WORKSPACE_AUTHORITY_VERSION
                && listed(ActorCapability::SetInteractionDomainState));
        capability
            && if matches!(
                self,
                Self::InteractionDomainEnsure
                    | Self::InteractionDomainLaunchApp
                    | Self::InteractionDomainTransferWindow
                    | Self::InteractionDomainSetState
                    | Self::InteractionDomainObserve
                    | Self::InteractionDomainCapture
                    | Self::InteractionDomainAct
                    | Self::InteractionDomainLookup
                    | Self::InteractionDomainWait
                    | Self::InteractionDomainReset
            ) {
                // Every managed operation resolves the connector's domain through
                // GetInteractionDomains before using its operation-specific grant.
                grant.capabilities.query && lists_domains && requestable
            } else if self == Self::WindowCapture {
                // Interaction Domain, input, and pixel-capture operations are never
                // inherited from an omitted op allowlist; mirror the compositor's
                // fail-closed rule. Runtime-gated operations stay advertised: calling
                // them asks the user first (ADR-0088).
                requestable
            } else {
                grant.scope.ops.is_none() || requestable
            }
    }

    fn definition(self) -> ToolDefinition {
        let empty = || json!({"type": "object", "properties": {}, "additionalProperties": false});
        match self {
            Self::DesktopControl => definition(
                "desktop_control",
                "Manage temporary control of the human desktop. Start and resume require fresh local confirmation. Human input pauses control. Never resume automatically.",
                json!({"type":"object","properties":{"action":{"enum":["start","resume","pause","end","status"]}},"required":["action"],"additionalProperties":false}),
                false,
                true,
            ),
            Self::DesktopObserve => definition(
                "desktop_observe",
                "Observe active desktop windows, workspaces and outputs. Use observation.observation_token once for desktop_act.",
                empty(),
                true,
                false,
            ),
            Self::DesktopCapture => definition(
                "desktop_capture",
                "Capture the focused output as PNG while control is active. Use desktop_observe for logical coordinates and input authorization.",
                empty(),
                true,
                false,
            ),
            Self::DesktopAct => definition(
                "desktop_act",
                "Send a balanced batch to one visible window using signed desktop_global logical coordinates. Keyboard requires existing focus. Observe again after each attempt.",
                act_schema(true),
                false,
                true,
            ),
            Self::DesktopSnapshot => definition(
                "desktop_snapshot",
                "Read current Tessera windows, workspaces, outputs, all Interaction Domains, and this connector's granted scope. Call before addressing desktop objects by id.",
                empty(),
                true,
                false,
            ),
            Self::DesktopContext => definition(
                "desktop_context",
                "Read the unified semantic desktop context (outputs, workspaces, windows, live system status, settings, notifications, interaction domains) in one round trip (ADR-0340).",
                empty(),
                true,
                false,
            ),
            Self::DesktopEntryList => definition(
                "desktop_entry_list",
                "List canonical self-describing desktop entries available to this connection, including parameter schemas and risk tiers (ADR-0340).",
                empty(),
                true,
                false,
            ),
            Self::DesktopEntryCall => definition(
                "desktop_entry_call",
                "Invoke any canonical desktop entry by id and JSON parameters through the unified authority-checked entry contract (ADR-0340).",
                json!({
                    "type": "object",
                    "properties": {
                        "id": { "type": "string", "minLength": 1 },
                        "params": { "type": "object" },
                        "expected_settings_revision": { "type": ["integer", "null"] }
                    },
                    "required": ["id"],
                    "additionalProperties": false
                }),
                false,
                true,
            ),
            Self::DesktopJournal => definition(
                "desktop_journal",
                "Read ordered compositor mutations after a sequence number. Use this to verify queued desktop commands.",
                json!({"type":"object","properties":{"since":{"type":"integer","minimum":0},"limit":{"type":"integer","minimum":1,"maximum":MAX_JOURNAL_ENTRIES}},"additionalProperties":false}),
                true,
                false,
            ),
            Self::AppsList => definition(
                "apps_list",
                "Search the host XDG application catalog. Use the returned desktop_id with launch_app or interaction_domain_launch_app; never invent desktop ids.",
                json!({"type":"object","properties":{"query":{"type":"string"},"limit":{"type":"integer","minimum":1,"maximum":MAX_APP_RESULTS}},"additionalProperties":false}),
                true,
                false,
            ),
            Self::LaunchApp => definition(
                "launch_app",
                "Launch one catalogued desktop application directly on the desktop (outside any Interaction Domain). Without placement the window opens on the user's current workspace and may take focus. Pass workspace_id to open it on an existing workspace, or new_workspace to open it on a fresh workspace created right after the current one; with either placement the user's view never switches and the window waits on its workspace until the user switches to it. Call apps_list first; never invent desktop ids.",
                json!({"type":"object","properties":{"desktop_id":{"type":"string","minLength":1,"maxLength":512},"workspace_id":{"type":"integer","minimum":1},"new_workspace":{"type":"boolean"},"workspace_label":{"type":"string","maxLength":128}},"required":["desktop_id"],"additionalProperties":false}),
                false,
                false,
            ),
            Self::FocusWindow => definition(
                "focus_window",
                "Focus a live window id and return the commit receipt. By default the view switches to the window's workspace; pass switch_workspace=false to avoid moving the user's view.",
                json!({"type":"object","properties":{"window_id":{"type":"integer","minimum":1},"switch_workspace":{"type":"boolean","description":"Bring the window's workspace into view before focusing; default true. Set false to activate the window without leaving the current workspace (a hidden window is only raised within its own workspace, never focused)."}},"required":["window_id"],"additionalProperties":false}),
                false,
                false,
            ),
            Self::MinimizeWindow => definition(
                "minimize_window",
                "Minimize a live window id and return the commit receipt.",
                id_schema("window_id"),
                false,
                false,
            ),
            Self::CloseWindow => definition(
                "close_window",
                "Request that a live window close. Use only when the user explicitly asks to close it.",
                id_schema("window_id"),
                false,
                true,
            ),
            Self::MoveWindowToWorkspace => definition(
                "move_window_to_workspace",
                "Move a window to a workspace by durable ids and return the commit receipt.",
                json!({"type":"object","properties":{"window_id":{"type":"integer","minimum":1},"workspace_id":{"type":"integer","minimum":1}},"required":["window_id","workspace_id"],"additionalProperties":false}),
                false,
                false,
            ),
            Self::SwitchWorkspace => definition(
                "switch_workspace",
                "Switch to the next or previous workspace and return the commit receipt.",
                json!({"type":"object","properties":{"direction":{"type":"string","enum":["next","previous"]}},"required":["direction"],"additionalProperties":false}),
                false,
                false,
            ),
            Self::SwitchWorkspaceTo => definition(
                "switch_workspace_to",
                "Switch to a workspace by durable id and return the commit receipt.",
                id_schema("workspace_id"),
                false,
                false,
            ),
            Self::SetWindowGeometry => definition(
                "set_window_geometry",
                "Set floating-window geometry in compositor logical coordinates and return the commit receipt.",
                json!({"type":"object","properties":{"window_id":{"type":"integer","minimum":1},"x":{"type":"integer"},"y":{"type":"integer"},"width":{"type":"integer","minimum":1},"height":{"type":"integer","minimum":1}},"required":["window_id","x","y","width","height"],"additionalProperties":false}),
                false,
                false,
            ),
            Self::ToggleVista => definition(
                "toggle_vista",
                "Toggle the Tessera workspace vista.",
                empty(),
                false,
                false,
            ),
            Self::PostNotification => definition(
                "post_notification",
                "Post a user-visible notification from the agent.",
                json!({"type":"object","properties":{"summary":{"type":"string","minLength":1},"body":{"type":"string"}},"required":["summary"],"additionalProperties":false}),
                false,
                false,
            ),
            Self::InteractionDomainStatus => definition(
                "interaction_domain_status",
                "Inspect only the Agent Interaction Domain managed by this bridge connector and its controlled or observed interaction groups. Does not create an Interaction Domain.",
                empty(),
                true,
                false,
            ),
            Self::InteractionDomainEnsure => definition(
                "interaction_domain_ensure",
                "Create or recover this connector's private Agent Interaction Domain. The Interaction Domain id is managed internally and is never caller-selected.",
                empty(),
                false,
                false,
            ),
            Self::InteractionDomainLaunchApp => definition(
                "interaction_domain_launch_app",
                "Launch a sandboxed app in the private workspace. Use apps_list for desktop_id. Observe before launch to save view_cursor, then wait for window_opened (v41) and observe to verify. Repeat for multiple apps. This does not switch the human workspace.",
                json!({"type":"object","properties":{"desktop_id":{"type":"string","minLength":1,"maxLength":512}},"required":["desktop_id"],"additionalProperties":false}),
                false,
                false,
            ),
            Self::InteractionDomainPreviewTransfer => definition(
                "interaction_domain_preview_transfer",
                "After interaction_domain_ensure, preview every visible member of the window's group, the destination and mirror policy. Review the entire group with the user before passing transfer arguments to interaction_domain_transfer_window.",
                id_schema("window_id"),
                true,
                false,
            ),
            Self::InteractionDomainTransferWindow => definition(
                "interaction_domain_transfer_window",
                "Transfer a reviewed group. Use the transfer object from interaction_domain_preview_transfer. On conflict preview again and obtain fresh approval.",
                json!({"type":"object","properties":{"window_id":{"type":"integer","minimum":1},"target":{"type":"string","enum":["agent","human"]},"retain_source_as_observer":{"type":"boolean"},"expected_revision":{"type":"integer","minimum":0},"expected_members":{"type":"array","uniqueItems":true,"minItems":1,"maxItems":256,"items":{"type":"integer","minimum":1}}},"required":["window_id","target","expected_revision","expected_members","retain_source_as_observer"],"additionalProperties":false}),
                false,
                false,
            ),
            Self::InteractionDomainSetState => definition(
                "interaction_domain_set_state",
                "Pause or resume the bridge-managed Interaction Domain using an optimistic Interaction Domain transaction.",
                json!({"type":"object","properties":{"state":{"type":"string","enum":["active","paused"]}},"required":["state"],"additionalProperties":false}),
                false,
                false,
            ),
            Self::InteractionDomainObserve => definition(
                "interaction_domain_observe",
                "Read compositor-owned window state and geometry for the Agent Interaction Domain without receiving pixels. Returns a short-lived, single-use observation token for interaction_domain_act.",
                empty(),
                true,
                false,
            ),
            Self::InteractionDomainCapture => definition(
                "interaction_domain_capture",
                "Capture only the Agent Interaction Domain's directed virtual output. Returns layout metadata, an owner-only PNG path, and an attached image when it is within the inline limit; never captures compositor chrome or another Interaction Domain.",
                json!({"type":"object","properties":{"region":{"type":"object","properties":{"x":{"type":"integer"},"y":{"type":"integer"},"width":{"type":"integer","minimum":1},"height":{"type":"integer","minimum":1}},"required":["x","y","width","height"],"additionalProperties":false}},"additionalProperties":false}),
                false,
                false,
            ),
            Self::InteractionDomainAct => definition(
                "interaction_domain_act",
                "Atomically validate and dispatch a bounded input batch through the Agent Interaction Domain's independent seat (protocol v40). Use the coordinate spaces listed in the schema. Supports direct text-input-v3 commit_text. Returns dispatch disposition (not application confirmation); use interaction_domain_lookup after reply loss and interaction_domain_wait to observe effects.",
                act_schema(false),
                false,
                false,
            ),
            Self::InteractionDomainLookup => definition(
                "interaction_domain_lookup",
                "Look up the compositor-retained disposition (pending, refused, dispatched, uncertain, or unknown) of a pre-reserved action_id returned by interaction_domain_observe or interaction_domain_capture within the same compositor lifetime.",
                json!({"type":"object","properties":{
                    "action_id":{"type":"integer","minimum":1},
                    "compositor_lifetime":{"type":"string","pattern":"^[1-9][0-9]{0,19}$"}
                },"required":["action_id","compositor_lifetime"],"additionalProperties":false}),
                true,
                false,
            ),
            Self::InteractionDomainWait => definition(
                "interaction_domain_wait",
                "Wait after an opaque view_cursor for a scoped compositor change (toplevel_joined_group, window_closed, or window_region_updated) with a bounded deadline (up to 30000 ms). Returns matched fact and new cursor, timeout, cancelled, or gap.",
                wait_schema(false),
                true,
                false,
            ),
            Self::InteractionDomainReset => definition(
                "interaction_domain_reset",
                "Permanently revoke the bridge-managed Interaction Domain and atomically return its controlled windows to the human Interaction Domain. Use only when the user explicitly requests reset or shutdown.",
                empty(),
                false,
                true,
            ),
            Self::WindowCapture => definition(
                "window_capture",
                "Capture one window's real content by id, on any workspace and whether visible, occluded, or minimized; popups extending past the toplevel bounds are clipped. Returns geometry metadata, an owner-only PNG path, and an attached image when it is within the inline limit. First use asks the user for a runtime grant. Get window ids from desktop_snapshot.",
                id_schema("window_id"),
                false,
                false,
            ),
        }
    }
}

fn definition(
    name: &'static str,
    description: &'static str,
    input_schema: Value,
    read_only: bool,
    destructive: bool,
) -> ToolDefinition {
    ToolDefinition {
        name,
        description,
        input_schema,
        read_only,
        destructive,
    }
}

fn id_schema(name: &str) -> Value {
    json!({
        "type": "object",
        "properties": {name: {"type": "integer", "minimum": 1}},
        "required": [name],
        "additionalProperties": false
    })
}

fn act_schema(desktop: bool) -> Value {
    let mut variants = vec![
        json!({"type":"object","properties":{"type":{"const":"pointer_move"},"x":{"type":"integer","minimum":0},"y":{"type":"integer","minimum":0}},"required":["type","x","y"],"additionalProperties":false}),
        json!({"type":"object","properties":{"type":{"const":"click"},"x":{"type":"integer","minimum":0},"y":{"type":"integer","minimum":0},"button":{"type":"string","enum":["left","right","middle","side","extra"]}},"required":["type","x","y","button"],"additionalProperties":false}),
        json!({"type":"object","properties":{"type":{"const":"pointer_button"},"x":{"type":"integer","minimum":0},"y":{"type":"integer","minimum":0},"button":{"type":"string","enum":["left","right","middle","side","extra"]},"state":{"type":"string","enum":["pressed","released"]}},"required":["type","button","state"],"additionalProperties":false}),
        json!({"type":"object","properties":{"type":{"const":"scroll"},"x":{"type":"integer","minimum":0},"y":{"type":"integer","minimum":0},"dx":{"type":"number","minimum":-1000,"maximum":1000},"dy":{"type":"number","minimum":-1000,"maximum":1000}},"required":["type","x","y","dx","dy"],"additionalProperties":false}),
        json!({"type":"object","properties":{"type":{"const":"key_press"},"code":{"type":"integer","minimum":0,"maximum":767,"description":"Linux evdev key code"}},"required":["type","code"],"additionalProperties":false}),
        json!({"type":"object","properties":{"type":{"const":"key"},"code":{"type":"integer","minimum":0,"maximum":767,"description":"Linux evdev key code"},"state":{"type":"string","enum":["pressed","released"]}},"required":["type","code","state"],"additionalProperties":false}),
        json!({"type":"object","properties":{"type":{"const":"commit_text"},"text":{"type":"string","minLength":1,"maxLength":tessera_authority::authority::MAX_COMMIT_TEXT_BYTES,"description":"Up to 4000 bytes of UTF-8 text committed via the domain seat text-input-v3 session"}},"required":["type","text"],"additionalProperties":false}),
    ];
    if desktop {
        variants.retain(|item| item["properties"]["type"]["const"] != "commit_text");
        for item in &mut variants {
            if item["properties"]["type"]["const"] == "pointer_button" {
                item["required"] = json!(["type", "button", "state", "x", "y"]);
            }
            for axis in ["x", "y"] {
                if let Some(point) = item["properties"].get_mut(axis) {
                    *point = json!({"type":"integer","minimum":i32::MIN,"maximum":i32::MAX});
                }
            }
        }
    }
    let mut schema = json!({
        "type": "object",
        "properties": {
            "target_window_id": {"type": "integer", "minimum": 1, "description": "Target window id from observation"},
            "observation_token": {"type": "string", "minLength": 32, "maxLength": 128},
            "coordinate_space": {
                "type": "string",
                "enum": ["window_local", "capture_pixel"],
                "description": "Coordinate space for pointer actions: window_local logical coordinates or capture_pixel coordinates in the bound directed capture"
            },
            "actions": {
                "type": "array",
                "minItems": 1,
                "maxItems": MAX_INPUT_ACTIONS,
                "items": {
                    "oneOf": variants
                }
            }
        },
        "required": ["target_window_id", "observation_token", "coordinate_space", "actions"],
        "additionalProperties": false
    });
    if desktop {
        schema["properties"]["coordinate_space"] = json!({"const":"desktop_global"});
    }
    schema
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DesktopControlArgs {
    action: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DesktopInputArgs {
    target_window_id: u64,
    observation_token: String,
    coordinate_space: String,
    actions: Vec<InputActionArgs>,
}

fn wait_schema(window_opened: bool) -> Value {
    let mut predicates = vec![
        json!({"type": "object", "properties": {"type": {"const": "toplevel_joined_group"}, "group_id": {"type": "integer", "minimum": 1}}, "required": ["type", "group_id"], "additionalProperties": false}),
        json!({"type": "object", "properties": {"type": {"const": "window_closed"}, "window_id": {"type": "integer", "minimum": 1}}, "required": ["type", "window_id"], "additionalProperties": false}),
        json!({"type": "object", "properties": {"type": {"const": "window_region_updated"}, "window_id": {"type": "integer", "minimum": 1}, "region": {"type": "object", "properties": {"x": {"type": "integer"}, "y": {"type": "integer"}, "width": {"type": "integer", "minimum": 1}, "height": {"type": "integer", "minimum": 1}}, "required": ["x", "y", "width", "height"], "additionalProperties": false}}, "required": ["type", "window_id", "region"], "additionalProperties": false}),
    ];
    if window_opened {
        predicates.push(json!({"type":"object","properties":{"type":{"const":"window_opened"}},"required":["type"],"additionalProperties":false}));
    }
    json!({
        "type": "object",
        "properties": {
            "after_cursor": {"type": "string", "minLength": 1, "description": "Opaque view_cursor returned by observe, capture, act, or a prior wait"},
            "timeout_ms": {"type": "integer", "minimum": 0, "maximum": 30000},
            "predicate": {
                "oneOf": predicates
            }
        },
        "required": ["after_cursor", "timeout_ms", "predicate"],
        "additionalProperties": false
    })
}

fn parse<T: DeserializeOwned>(arguments: Value) -> Result<T, PlatformError> {
    let arguments = if arguments.is_null() {
        json!({})
    } else {
        arguments
    };
    serde_json::from_value(arguments).map_err(|source| invalid(source.to_string()))
}

fn invalid(message: impl Into<String>) -> PlatformError {
    PlatformError::InvalidArguments(message.into())
}

fn window_id(id: u64) -> Result<WindowId, PlatformError> {
    (id != 0)
        .then_some(WindowId(id))
        .ok_or_else(|| invalid("window_id must be greater than zero"))
}

fn workspace_id(id: u64) -> Result<WorkspaceId, PlatformError> {
    (id != 0)
        .then_some(WorkspaceId(id))
        .ok_or_else(|| invalid("workspace_id must be greater than zero"))
}

fn rect(x: i32, y: i32, width: i32, height: i32) -> Result<Rect, PlatformError> {
    if width <= 0 || height <= 0 {
        return Err(invalid("width and height must be positive"));
    }
    Ok(Rect::new(x, y, width, height))
}

fn window_command(
    arguments: Value,
    command: impl FnOnce(WindowId) -> Command,
) -> Result<Command, PlatformError> {
    let args: WindowIdArgs = parse(arguments)?;
    Ok(command(window_id(args.window_id)?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoArgs {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JournalArgs {
    #[serde(default)]
    since: Option<u64>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AppsArgs {
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WindowIdArgs {
    window_id: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WindowArgs {
    window_id: u64,
    #[serde(default)]
    switch_workspace: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LaunchAppArgs {
    desktop_id: String,
    #[serde(default)]
    workspace_id: Option<u64>,
    #[serde(default)]
    new_workspace: Option<bool>,
    #[serde(default)]
    workspace_label: Option<String>,
}

/// Build the `focus_window` command; `switch_workspace` defaults to reveal.
fn focus_command(args: WindowArgs) -> Result<Command, PlatformError> {
    Ok(Command::Focus {
        id: window_id(args.window_id)?,
        reveal: args.switch_workspace.unwrap_or(true),
    })
}

/// Build the `launch_app` command from validated args (ADR-0118). A
/// placement never switches the user's view.
fn launch_app_command(args: LaunchAppArgs) -> Result<Command, PlatformError> {
    let desktop_id = args.desktop_id.trim();
    if desktop_id.is_empty() {
        return Err(invalid("desktop_id must not be empty"));
    }
    if desktop_id.len() > 512 {
        return Err(invalid("desktop_id must be at most 512 bytes"));
    }
    if args.workspace_id.is_some()
        && (args.new_workspace == Some(true) || args.workspace_label.is_some())
    {
        return Err(invalid(
            "workspace_id cannot be combined with new_workspace or workspace_label",
        ));
    }
    let label = match args.workspace_label {
        Some(label) => {
            if args.new_workspace != Some(true) {
                return Err(invalid("workspace_label requires new_workspace"));
            }
            let label = label.trim();
            if label.is_empty() {
                return Err(invalid("workspace_label must not be empty"));
            }
            if label.len() > 128 {
                return Err(invalid("workspace_label must be at most 128 bytes"));
            }
            if label.contains('\0') {
                return Err(invalid("workspace_label must not contain NUL bytes"));
            }
            Some(label.to_string())
        }
        None => None,
    };
    let placement = if let Some(id) = args.workspace_id {
        Some(LaunchPlacement::Workspace {
            id: workspace_id(id)?,
        })
    } else if args.new_workspace == Some(true) {
        Some(LaunchPlacement::FreshWorkspace { label })
    } else {
        None
    };
    Ok(Command::LaunchApp {
        desktop_id: desktop_id.to_string(),
        placement,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkspaceArgs {
    workspace_id: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MoveArgs {
    window_id: u64,
    workspace_id: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DirectionArgs {
    direction: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GeometryArgs {
    window_id: u64,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NotificationArgs {
    summary: String,
    #[serde(default)]
    body: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LaunchArgs {
    desktop_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TransferArgs {
    window_id: u64,
    target: String,
    retain_source_as_observer: bool,
    expected_revision: u64,
    expected_members: Vec<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StateArgs {
    state: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CaptureArgs {
    #[serde(default)]
    region: Option<RegionArgs>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RegionArgs {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

impl TryFrom<RegionArgs> for Rect {
    type Error = PlatformError;

    fn try_from(value: RegionArgs) -> Result<Self, Self::Error> {
        rect(value.x, value.y, value.width, value.height)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct InputArgs {
    pub(crate) target_window_id: u64,
    pub(crate) observation_token: String,
    pub(crate) coordinate_space: tessera_protocol::ActorCoordinateSpace,
    pub(crate) actions: Vec<InputActionArgs>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LookupArgs {
    pub(crate) action_id: u64,
    pub(crate) compositor_lifetime: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WaitArgs {
    pub(crate) after_cursor: String,
    pub(crate) timeout_ms: u64,
    pub(crate) predicate: WaitPredicateArgs,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum WaitPredicateArgs {
    WindowOpened,
    ToplevelJoinedGroup { group_id: u64 },
    WindowClosed { window_id: u64 },
    WindowRegionUpdated { window_id: u64, region: RegionArgs },
}

impl TryFrom<WaitPredicateArgs> for tessera_protocol::ActorWaitPredicate {
    type Error = PlatformError;

    fn try_from(value: WaitPredicateArgs) -> Result<Self, Self::Error> {
        match value {
            WaitPredicateArgs::WindowOpened => Ok(Self::WindowOpened),
            WaitPredicateArgs::ToplevelJoinedGroup { group_id } => {
                if group_id == 0 {
                    return Err(invalid("group_id must be at least 1"));
                }
                Ok(Self::ToplevelJoinedGroup {
                    group: tessera_authority::interaction_domain::InteractionGroupId(group_id),
                })
            }
            WaitPredicateArgs::WindowClosed { window_id: id } => Ok(Self::WindowClosed {
                window: window_id(id)?,
            }),
            WaitPredicateArgs::WindowRegionUpdated {
                window_id: id,
                region,
            } => Ok(Self::WindowRegionUpdated {
                window: window_id(id)?,
                region: region.try_into()?,
            }),
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum InputActionArgs {
    PointerMove {
        x: i32,
        y: i32,
    },
    Click {
        x: i32,
        y: i32,
        button: String,
    },
    PointerButton {
        #[serde(default)]
        x: Option<i32>,
        #[serde(default)]
        y: Option<i32>,
        button: String,
        state: String,
    },
    Scroll {
        x: i32,
        y: i32,
        dx: f32,
        dy: f32,
    },
    KeyPress {
        code: u32,
    },
    Key {
        code: u32,
        state: String,
    },
    CommitText {
        text: String,
    },
}

impl TryFrom<InputActionArgs> for tessera_protocol::ActorInputAction {
    type Error = PlatformError;

    fn try_from(value: InputActionArgs) -> Result<Self, Self::Error> {
        value.into_action(false)
    }
}

impl InputActionArgs {
    fn into_action(
        self,
        desktop: bool,
    ) -> Result<tessera_protocol::ActorInputAction, PlatformError> {
        use tessera_protocol::ActorInputAction as Action;
        let position = |x, y| {
            if !desktop && (x < 0 || y < 0) {
                Err(invalid("input coordinates must be non-negative"))
            } else {
                Ok(Point { x, y })
            }
        };
        let parse_button = |button: &str| match button {
            "left" => Ok(0x110),
            "right" => Ok(0x111),
            "middle" => Ok(0x112),
            "side" => Ok(0x113),
            "extra" => Ok(0x114),
            _ => Err(invalid(
                "button must be left, right, middle, side, or extra",
            )),
        };
        let parse_state = |state: &str| match state {
            "pressed" => Ok(tessera_primitives::input::ButtonState::Pressed),
            "released" => Ok(tessera_primitives::input::ButtonState::Released),
            _ => Err(invalid("state must be pressed or released")),
        };
        match self {
            InputActionArgs::PointerMove { x, y } => Ok(Action::PointerMove {
                position: position(x, y)?,
            }),
            InputActionArgs::Click { x, y, button } => {
                let button = parse_button(&button)?;
                Ok(Action::Click {
                    position: position(x, y)?,
                    button,
                })
            }
            InputActionArgs::PointerButton {
                x,
                y,
                button,
                state,
            } => {
                let button = parse_button(&button)?;
                let state = parse_state(&state)?;
                let position = match (x, y) {
                    (Some(x), Some(y)) => Some(position(x, y)?),
                    (None, None) if !desktop => None,
                    _ => return Err(invalid("x and y must both be provided or both omitted")),
                };
                Ok(Action::PointerButton {
                    position,
                    button,
                    state,
                })
            }
            InputActionArgs::Scroll { x, y, dx, dy } => {
                if !dx.is_finite() || !dy.is_finite() || dx.abs() > 1_000.0 || dy.abs() > 1_000.0 {
                    return Err(invalid("scroll deltas must be finite and within ±1000"));
                }
                Ok(Action::Scroll {
                    position: position(x, y)?,
                    dx,
                    dy,
                })
            }
            InputActionArgs::KeyPress { code } => {
                if code > 0x2ff {
                    return Err(invalid("evdev key code must be at most 767"));
                }
                Ok(Action::KeyPress { code })
            }
            InputActionArgs::Key { code, state } => {
                if code > 0x2ff {
                    return Err(invalid("evdev key code must be at most 767"));
                }
                let state = parse_state(&state)?;
                Ok(Action::Key { code, state })
            }
            InputActionArgs::CommitText { text } => {
                if desktop {
                    return Err(invalid("commit_text requires a private seat"));
                }
                if text.is_empty()
                    || text.len() > tessera_authority::authority::MAX_COMMIT_TEXT_BYTES
                {
                    return Err(invalid("commit_text length must be 1..=4000 UTF-8 bytes"));
                }
                if text.bytes().any(|b| b == 0) {
                    return Err(invalid("commit_text must not contain NUL bytes"));
                }
                Ok(Action::CommitText { text })
            }
        }
    }
}

#[derive(Debug)]
pub enum PlatformError {
    Connect {
        socket: PathBuf,
        label: String,
        source: std::io::Error,
    },
    Ipc(std::io::Error),
    InvalidArguments(String),
    UnknownTool(String),
    NotGranted(String),
    NoManagedInteractionDomain,
    InteractionDomainCreationNotGranted,
    InteractionDomainCleanupNotGranted,
    UnexpectedResponse,
    MissingAuthenticatedIdentity,
    Identity(String),
    SmokeVerification(String),
    Config(crate::ConfigError),
    InteractionDomain(tessera_ipc::SessionError),
}

impl std::fmt::Display for PlatformError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Connect {
                socket,
                label,
                source,
            } => write!(
                f,
                "cannot connect to Tessera IPC socket {socket:?} as agent {label:?}: {source}"
            ),
            Self::Ipc(err) => write!(f, "Tessera IPC operation failed: {err}"),
            Self::InvalidArguments(msg) => write!(f, "invalid tool arguments: {msg}"),
            Self::UnknownTool(name) => write!(f, "unknown tool {name:?}"),
            Self::NotGranted(name) => write!(
                f,
                "tool {name:?} is not present in the compositor's granted named scope"
            ),
            Self::NoManagedInteractionDomain => {
                f.write_str("the managed Agent Interaction Domain does not exist")
            }
            Self::InteractionDomainCreationNotGranted => f.write_str(
                "creating the managed Agent Interaction Domain requires CreateInteractionDomain in the named scope",
            ),
            Self::InteractionDomainCleanupNotGranted => f.write_str(
                "graceful Interaction Domain cleanup requires RevokeInteractionDomain in the named scope",
            ),
            Self::UnexpectedResponse => {
                f.write_str("Tessera returned an unexpected Interaction Domain action response")
            }
            Self::MissingAuthenticatedIdentity => {
                f.write_str("the compositor handshake did not bind an authenticated agent identity")
            }
            Self::Identity(msg) => write!(f, "agent identity continuity failed: {msg}"),
            Self::SmokeVerification(msg) => write!(f, "live smoke verification failed: {msg}"),
            Self::Config(err) => write!(f, "{err}"),
            Self::InteractionDomain(err) => {
                write!(f, "managed Interaction Domain lifecycle failed: {err}")
            }
        }
    }
}

impl std::error::Error for PlatformError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Connect { source, .. } => Some(source),
            Self::Ipc(err) => Some(err),
            Self::Config(err) => Some(err),
            Self::InteractionDomain(err) => Some(err),
            _ => None,
        }
    }
}

impl From<std::io::Error> for PlatformError {
    fn from(err: std::io::Error) -> Self {
        Self::Ipc(err)
    }
}

impl From<crate::ConfigError> for PlatformError {
    fn from(err: crate::ConfigError) -> Self {
        Self::Config(err)
    }
}

impl From<tessera_ipc::SessionError> for PlatformError {
    fn from(err: tessera_ipc::SessionError) -> Self {
        Self::InteractionDomain(err)
    }
}

impl tessera_ipc::ClassifyError for PlatformError {
    fn is_transport_failure(&self) -> bool {
        match self {
            PlatformError::Ipc(error) => tessera_ipc::is_transport_failure(error),
            PlatformError::Connect { source, .. } => tessera_ipc::is_transport_failure(source),
            PlatformError::InteractionDomain(tessera_ipc::SessionError::Io(error)) => {
                tessera_ipc::is_transport_failure(error)
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grant(ops: Option<Vec<ActorCapability>>) -> ToolGrant {
        ToolGrant {
            protocol_version: tessera_protocol::PROTOCOL_VERSION,
            capabilities: ConnectionCapabilities {
                query: true,
                control: true,
                input: true,
                session: false,
                interaction_domain: true,
            },
            scope: Scope {
                ops,
                ..Scope::default()
            },
        }
    }

    #[test]
    fn desktop_control_requires_a_current_explicit_challenge_and_both_capabilities() {
        let mut g = grant(Some(vec![ActorCapability::ControlDesktop]));
        for kind in [
            ToolKind::DesktopControl,
            ToolKind::DesktopObserve,
            ToolKind::DesktopCapture,
            ToolKind::DesktopAct,
        ] {
            g.scope.ask_ops = None;
            assert!(!kind.allowed(&g));
            g.scope.ask_ops = Some(vec![ActorCapability::ControlDesktop]);
            assert!(kind.allowed(&g));
            assert!(!kind.in_mode(BridgeMode::Workspace));
            assert!(!kind.in_mode(BridgeMode::Window(std::num::NonZeroU64::MIN)));
            g.capabilities.input = false;
            assert!(!kind.allowed(&g));
            g.capabilities.input = true;
            g.capabilities.control = false;
            assert!(!kind.allowed(&g));
            g.capabilities.control = true;
            g.protocol_version = 41;
            assert!(!kind.allowed(&g));
            g.protocol_version = tessera_protocol::PROTOCOL_VERSION;
            g.scope.windows = Some(vec![]);
            assert!(!kind.allowed(&g));
            g.scope.windows = None;
        }
    }

    #[test]
    fn interaction_domain_tools_require_explicit_high_risk_operations() {
        let unscoped = grant(None);
        assert!(ToolKind::FocusWindow.allowed(&unscoped));
        assert!(ToolKind::LaunchApp.allowed(&unscoped));
        assert!(!ToolKind::InteractionDomainObserve.allowed(&unscoped));
        assert!(!ToolKind::InteractionDomainCapture.allowed(&unscoped));
        assert!(!ToolKind::InteractionDomainAct.allowed(&unscoped));
        assert!(!ToolKind::InteractionDomainLookup.allowed(&unscoped));
        assert!(!ToolKind::InteractionDomainWait.allowed(&unscoped));
        assert!(!ToolKind::WindowCapture.allowed(&unscoped));
        assert!(
            ToolKind::from_name("interaction_domain_input").is_none(),
            "RFC-0001: retired MCP input tool name must not resolve"
        );
        assert_eq!(
            ToolKind::from_name("interaction_domain_act"),
            Some(ToolKind::InteractionDomainAct)
        );
        assert_eq!(
            ToolKind::from_name("interaction_domain_lookup"),
            Some(ToolKind::InteractionDomainLookup)
        );
        assert_eq!(
            ToolKind::from_name("interaction_domain_wait"),
            Some(ToolKind::InteractionDomainWait)
        );

        let missing_catalog = grant(Some(vec![ActorCapability::InjectInteractionDomainInput]));
        assert!(!ToolKind::InteractionDomainAct.allowed(&missing_catalog));
        let scoped = grant(Some(vec![
            ActorCapability::ObserveInteractionDomains,
            ActorCapability::TransactInteractionDomain,
            ActorCapability::ObserveInteractionDomain,
            ActorCapability::CaptureInteractionDomain,
            ActorCapability::InjectInteractionDomainInput,
        ]));
        assert!(ToolKind::InteractionDomainPreviewTransfer.allowed(&scoped));
        assert!(ToolKind::InteractionDomainTransferWindow.allowed(&scoped));
        assert!(ToolKind::InteractionDomainObserve.allowed(&scoped));
        assert!(ToolKind::InteractionDomainCapture.allowed(&scoped));
        assert!(ToolKind::InteractionDomainAct.allowed(&scoped));
        assert!(ToolKind::InteractionDomainLookup.allowed(&scoped));
        assert!(ToolKind::InteractionDomainWait.allowed(&scoped));
        assert!(!ToolKind::InteractionDomainReset.allowed(&scoped));
        assert!(!ToolKind::WindowCapture.allowed(&scoped));
        assert!(!ToolKind::LaunchApp.allowed(&scoped));

        // RFC-0001: A v40 bridge connected to an older v39 server withholds v40
        // computer-use tools while keeping unrelated IPC tools available.
        let mut old_server = scoped;
        old_server.protocol_version = tessera_protocol::COMPUTER_USE_MIN_PROTOCOL_VERSION - 1;
        assert!(!ToolKind::InteractionDomainPreviewTransfer.allowed(&old_server));
        assert!(!ToolKind::InteractionDomainTransferWindow.allowed(&old_server));
        assert!(!ToolKind::InteractionDomainObserve.allowed(&old_server));
        assert!(!ToolKind::InteractionDomainCapture.allowed(&old_server));
        assert!(!ToolKind::InteractionDomainAct.allowed(&old_server));
        assert!(!ToolKind::InteractionDomainLookup.allowed(&old_server));
        assert!(!ToolKind::InteractionDomainWait.allowed(&old_server));

        let launch = grant(Some(vec![ActorCapability::LaunchApp]));
        assert!(ToolKind::LaunchApp.allowed(&launch));

        let mut no_control = grant(None);
        no_control.capabilities.control = false;
        assert!(!ToolKind::LaunchApp.allowed(&no_control));
        assert!(!ToolKind::FocusWindow.allowed(&no_control));

        let window_capture = grant(Some(vec![ActorCapability::CaptureWindow]));
        assert!(ToolKind::WindowCapture.allowed(&window_capture));

        let askable = ToolGrant {
            scope: Scope {
                ask_ops: Some(vec![ActorCapability::CaptureWindow]),
                ..Scope::default()
            },
            ..window_capture
        };
        assert!(ToolKind::WindowCapture.allowed(&askable));
    }

    #[test]
    fn input_translation_is_bounded_and_validated() {
        use tessera_protocol::ActorInputAction;
        let text = |text: String| ActorInputAction::try_from(InputActionArgs::CommitText { text });
        assert!(text("é".repeat(2000)).is_ok());
        assert!(text("é".repeat(2001)).is_err());
        assert!(text("a\0b".into()).is_err());
        let action = InputActionArgs::Click {
            x: 10,
            y: 20,
            button: "left".into(),
        };
        assert_eq!(
            ActorInputAction::try_from(action).expect("action"),
            ActorInputAction::Click {
                position: Point { x: 10, y: 20 },
                button: 0x110
            }
        );
        let drag_start = InputActionArgs::PointerButton {
            x: Some(15),
            y: Some(25),
            button: "left".into(),
            state: "pressed".into(),
        };
        assert_eq!(
            ActorInputAction::try_from(drag_start).expect("drag start"),
            ActorInputAction::PointerButton {
                position: Some(Point { x: 15, y: 25 }),
                button: 0x110,
                state: tessera_primitives::input::ButtonState::Pressed,
            }
        );
        let drag_end = InputActionArgs::PointerButton {
            x: None,
            y: None,
            button: "left".into(),
            state: "released".into(),
        };
        assert_eq!(
            ActorInputAction::try_from(drag_end).expect("drag end"),
            ActorInputAction::PointerButton {
                position: None,
                button: 0x110,
                state: tessera_primitives::input::ButtonState::Released,
            }
        );
        let key_down = InputActionArgs::Key {
            code: 29,
            state: "pressed".into(),
        };
        assert_eq!(
            ActorInputAction::try_from(key_down).expect("key down"),
            ActorInputAction::Key {
                code: 29,
                state: tessera_primitives::input::ButtonState::Pressed,
            }
        );
        let text = InputActionArgs::CommitText {
            text: "你好 Tessera".into(),
        };
        assert_eq!(
            ActorInputAction::try_from(text).expect("commit text"),
            ActorInputAction::CommitText {
                text: "你好 Tessera".into()
            }
        );
        assert!(
            ActorInputAction::try_from(InputActionArgs::CommitText {
                text: "bad\0text".into()
            })
            .is_err()
        );
        assert!(ActorInputAction::try_from(InputActionArgs::PointerMove { x: -1, y: 0 }).is_err());
    }

    #[test]
    fn launch_app_arguments_validate_placement() {
        let args = LaunchAppArgs {
            desktop_id: "org.example.App.desktop".into(),
            workspace_id: None,
            new_workspace: None,
            workspace_label: None,
        };
        assert_eq!(
            launch_app_command(args).expect("command"),
            Command::LaunchApp {
                desktop_id: "org.example.App.desktop".into(),
                placement: None,
            }
        );

        let args = LaunchAppArgs {
            desktop_id: "org.example.App.desktop".into(),
            workspace_id: Some(3),
            new_workspace: None,
            workspace_label: None,
        };
        assert_eq!(
            launch_app_command(args).expect("command"),
            Command::LaunchApp {
                desktop_id: "org.example.App.desktop".into(),
                placement: Some(LaunchPlacement::Workspace { id: WorkspaceId(3) }),
            }
        );

        let args = LaunchAppArgs {
            desktop_id: "org.example.App.desktop".into(),
            workspace_id: None,
            new_workspace: Some(true),
            workspace_label: Some(" agent run ".into()),
        };
        assert_eq!(
            launch_app_command(args).expect("command"),
            Command::LaunchApp {
                desktop_id: "org.example.App.desktop".into(),
                placement: Some(LaunchPlacement::FreshWorkspace {
                    label: Some("agent run".into())
                }),
            }
        );

        let mut args = LaunchAppArgs {
            desktop_id: "org.example.App.desktop".into(),
            workspace_id: Some(3),
            new_workspace: Some(true),
            workspace_label: None,
        };
        assert!(launch_app_command(args).is_err());
        args = LaunchAppArgs {
            desktop_id: "org.example.App.desktop".into(),
            workspace_id: Some(3),
            new_workspace: None,
            workspace_label: Some("agent run".into()),
        };
        assert!(launch_app_command(args).is_err());
        args = LaunchAppArgs {
            desktop_id: "org.example.App.desktop".into(),
            workspace_id: None,
            new_workspace: None,
            workspace_label: Some("agent run".into()),
        };
        assert!(launch_app_command(args).is_err());
        args = LaunchAppArgs {
            desktop_id: "  ".into(),
            workspace_id: None,
            new_workspace: None,
            workspace_label: None,
        };
        assert!(launch_app_command(args).is_err());
        args = LaunchAppArgs {
            desktop_id: "org.example.App.desktop".into(),
            workspace_id: None,
            new_workspace: Some(true),
            workspace_label: Some("bad\0label".into()),
        };
        assert!(launch_app_command(args).is_err());
    }

    #[test]
    fn focus_window_switch_workspace_defaults_to_reveal() {
        let args = WindowArgs {
            window_id: 7,
            switch_workspace: None,
        };
        assert_eq!(
            focus_command(args).expect("command"),
            Command::Focus {
                id: WindowId(7),
                reveal: true,
            }
        );
        let args = WindowArgs {
            window_id: 7,
            switch_workspace: Some(false),
        };
        assert_eq!(
            focus_command(args).expect("command"),
            Command::Focus {
                id: WindowId(7),
                reveal: false,
            }
        );
    }

    #[test]
    fn workspace_schema_tracks_the_negotiated_protocol_and_profile() {
        let spaces = |mode, version| {
            ToolKind::InteractionDomainAct
                .for_connector(mode, version)
                .input_schema["properties"]["coordinate_space"]["enum"]
                .clone()
        };
        let local = json!(["window_local", "capture_pixel"]);
        assert_eq!(spaces(BridgeMode::Desktop, 40), local);
        assert_eq!(
            spaces(BridgeMode::Window(101_u64.try_into().unwrap()), 41),
            local
        );
        assert_eq!(
            spaces(BridgeMode::Workspace, 41),
            json!(["window_local", "workspace_local", "capture_pixel"])
        );
        for version in [40, 41] {
            let wait = ToolKind::InteractionDomainWait.for_connector(BridgeMode::Desktop, version);
            assert_eq!(
                wait.input_schema.to_string().contains("window_opened"),
                version >= 41
            );
        }
    }

    #[test]
    fn tool_names_are_connector_local_and_stable() {
        let names = ToolKind::ALL
            .iter()
            .map(|kind| kind.definition().name)
            .collect::<Vec<_>>();
        assert!(names.contains(&"interaction_domain_capture"));
        assert!(names.contains(&"interaction_domain_observe"));
        assert!(names.contains(&"interaction_domain_act"));
        assert!(names.contains(&"interaction_domain_lookup"));
        assert!(names.contains(&"interaction_domain_wait"));
        assert!(!names.contains(&"interaction_domain_input"));
        assert!(names.contains(&"desktop_context"));
        assert!(names.contains(&"desktop_entry_list"));
        assert!(names.contains(&"desktop_entry_call"));
        assert!(names.contains(&"window_capture"));
        assert!(names.contains(&"apps_list"));
        assert!(names.contains(&"launch_app"));
        assert_eq!(names.len(), 33);
    }

    #[test]
    fn legacy_realm_tool_names_are_rejected_and_not_advertised() {
        assert_eq!(ToolKind::from_name("realm_observe"), None);
        let names = ToolKind::ALL
            .iter()
            .map(|kind| kind.definition().name)
            .collect::<Vec<_>>();
        assert!(!names.iter().any(|name| name.starts_with("realm_")));
    }

    #[test]
    fn id_schema_uses_the_requested_property_name() {
        let schema = id_schema("window_id");
        assert!(schema["properties"].get("window_id").is_some());
        assert!(schema["properties"].get("name").is_none());
    }
}
