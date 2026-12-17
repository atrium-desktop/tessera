use super::policy::{
    Action, DeviceClass, DomainSelector, NotificationSelector, OutputSelector, Owner, PromptKind,
    Resource, SettingNamespace, WindowSelector, WindowStateKind, WorkspaceSelector,
};

/// One independently grantable, atomic, orthogonal desktop capability.
///
/// Every variant maps 1:1 onto an `(Action, Resource)` pair evaluated by the
/// unified [`super::PolicyEngine`]. Composite operations (such as disk-writing
/// screenshots) and monolithic grab-bags (such as `SystemControl`) are
/// intentionally absent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type")]
pub enum ActorCapability {
    // Observation (read-only, strictly separated from mutation)
    ObserveWindows,
    ObserveWorkspaces,
    ObserveOutputs,
    ObserveNotifications,
    ObserveJournal,
    ObserveInteractionDomains,
    /// List only domains controlled by the authenticated subject.
    ObserveOwnInteractionDomains,
    ObserveSettings,
    ObserveSystem,

    // Window mutations (atomic per state/action)
    Focus,
    /// Focus only windows owned by the requesting principal (`Owner::SelfOwned`).
    FocusOwnWindow,
    Minimize,
    Close,
    Move,
    SetWindowGeometry,
    SetWindowMaximized,
    SetWindowFullscreen,
    SetWindowAlwaysOnTop,
    Cycle,

    // Workspace mutations
    SwitchWorkspace,
    MoveToWorkspace,

    // Input injection (unified across window/output/domain via resource scope)
    /// Request a temporary, physically confirmed desktop control session.
    ControlDesktop,
    InjectInput,
    InjectInteractionDomainInput,

    // Device controls (orthogonal hardware/system classes)
    ControlAudioOutput,
    ControlAudioInput,
    ControlBacklight,
    ControlKeyboardBacklight,
    ControlWifi,
    ControlBluetooth,
    ControlCast,
    ControlDoNotDisturb,
    ControlPowerMode,
    ControlHostPower,

    // Settings mutations (orthogonal namespaces)
    WriteSettingsInput,
    WriteSettingsDisplay,
    WriteSettingsPreferences,
    WriteSettingsIdle,
    WriteSettingsDock,
    WriteSettingsSounds,
    WriteSettingsHotZones,
    WriteSettingsWallpaper,

    // Notifications
    Notify,
    DismissNotification,

    // Pixel capture & streaming (pure pixel transport; no filesystem side effects)
    CaptureOutput,
    StreamOutput,
    CaptureWindow,
    CaptureInteractionDomain,

    // Session & interactive consent prompts
    ToggleOverview,
    /// Connection-scoped global idle inhibition.
    IdleInhibit,
    /// Background clipboard observation and mutation without window focus
    /// (`ext_data_control_manager_v1`).
    ControlClipboard,
    /// Lock or manage the session lock state.
    LockSession,
    /// Terminate the compositor session.
    QuitSession,
    /// Interactive, user-consent target picking.
    PickTarget,
    /// User-consent application picking.
    PickApp,
    /// User-consent secret prompting.
    PromptSecret,
    /// User-consent yes/no confirmation.
    PickConfirm,
    /// Desktop wallpaper mutation.
    SetWallpaper,
    /// Launch a desktop entry, optionally directing its first toplevel to a
    /// chosen or fresh workspace without switching the user's view (ADR-0118).
    LaunchApp,
    /// Create, resize, and destroy ephemeral virtual extend outputs (`VIRTUAL-*`).
    ManageVirtualOutput,
    /// Persist virtual outputs across disconnects/restarts.
    PersistVirtualOutput,

    // External OCap resource grants
    /// Read one exact filesystem resource through a user- or policy-issued handle.
    ReadFile,
    /// Write one exact filesystem resource through a user- or policy-issued handle.
    WriteFile,
    /// Reach one exact network origin through a scoped network grant.
    AccessNetworkOrigin,
    /// Ask the human to approve a bounded payment request.
    RequestPayment,

    // Interaction Domain lifecycle & authority
    CreateInteractionDomain,
    TransactInteractionDomain,
    /// Only nonempty transactions consisting entirely of SetState mutations.
    SetInteractionDomainState,
    RevokeInteractionDomain,
    /// Read window observation state without receiving framebuffer pixels.
    ObserveInteractionDomain,
    LaunchInInteractionDomain,

    // Policy & principal governance
    ReadPolicy,
    WritePolicy,
}

impl ActorCapability {
    /// Lossless projection into the unified PDP `(Action, Resource)` pair.
    pub fn to_action_resource(self) -> Option<(Action, Resource)> {
        Some(match self {
            Self::ObserveWindows => (Action::Observe, Resource::Window(WindowSelector::Any)),
            Self::ObserveWorkspaces => {
                (Action::Observe, Resource::Workspace(WorkspaceSelector::Any))
            }
            Self::ObserveOutputs => (Action::Observe, Resource::Output(OutputSelector::Any)),
            Self::ObserveNotifications => (
                Action::Observe,
                Resource::Notification(NotificationSelector::Any),
            ),
            Self::ObserveJournal => (Action::Observe, Resource::Audit),
            Self::ObserveOwnInteractionDomains => (
                Action::Observe,
                Resource::InteractionDomain(DomainSelector::OwnedBy {
                    owner: Owner::SelfOwned,
                }),
            ),
            Self::ObserveInteractionDomains => (
                Action::Observe,
                Resource::InteractionDomain(DomainSelector::Any),
            ),
            Self::ObserveSettings => (
                Action::Observe,
                Resource::Setting {
                    namespace: SettingNamespace::Any,
                },
            ),
            Self::ObserveSystem => (
                Action::Observe,
                Resource::Device {
                    class: DeviceClass::Any,
                },
            ),
            Self::Focus => (Action::WindowFocus, Resource::Window(WindowSelector::Any)),
            Self::FocusOwnWindow => (
                Action::WindowFocus,
                Resource::Window(WindowSelector::OwnedBy {
                    owner: Owner::SelfOwned,
                }),
            ),
            Self::Minimize => (
                Action::WindowMinimize,
                Resource::Window(WindowSelector::Any),
            ),
            Self::Close => (Action::WindowClose, Resource::Window(WindowSelector::Any)),
            Self::Move => (Action::WindowMove, Resource::Window(WindowSelector::Any)),
            Self::SetWindowGeometry => (
                Action::WindowSetGeometry,
                Resource::Window(WindowSelector::Any),
            ),
            Self::SetWindowMaximized => (
                Action::WindowSetState {
                    kind: WindowStateKind::Maximized,
                },
                Resource::Window(WindowSelector::Any),
            ),
            Self::SetWindowFullscreen => (
                Action::WindowSetState {
                    kind: WindowStateKind::Fullscreen,
                },
                Resource::Window(WindowSelector::Any),
            ),
            Self::SetWindowAlwaysOnTop => (
                Action::WindowSetState {
                    kind: WindowStateKind::AlwaysOnTop,
                },
                Resource::Window(WindowSelector::Any),
            ),
            Self::Cycle => (Action::WindowCycle, Resource::Window(WindowSelector::Any)),
            Self::SwitchWorkspace => (
                Action::WorkspaceSwitch,
                Resource::Workspace(WorkspaceSelector::Any),
            ),
            Self::MoveToWorkspace => (
                Action::WorkspaceAssignWindow,
                Resource::Workspace(WorkspaceSelector::Any),
            ),
            Self::ControlDesktop => (Action::InputInject, Resource::Session),
            Self::InjectInput => (Action::InputInject, Resource::Window(WindowSelector::Any)),
            Self::InjectInteractionDomainInput => (
                Action::InputInject,
                Resource::InteractionDomain(DomainSelector::Any),
            ),
            Self::ControlAudioOutput => (
                Action::DeviceControl,
                Resource::Device {
                    class: DeviceClass::AudioOutput,
                },
            ),
            Self::ControlAudioInput => (
                Action::DeviceControl,
                Resource::Device {
                    class: DeviceClass::AudioInput,
                },
            ),
            Self::ControlBacklight => (
                Action::DeviceControl,
                Resource::Device {
                    class: DeviceClass::Backlight,
                },
            ),
            Self::ControlKeyboardBacklight => (
                Action::DeviceControl,
                Resource::Device {
                    class: DeviceClass::KeyboardBacklight,
                },
            ),
            Self::ControlWifi => (
                Action::DeviceControl,
                Resource::Device {
                    class: DeviceClass::Wifi,
                },
            ),
            Self::ControlBluetooth => (
                Action::DeviceControl,
                Resource::Device {
                    class: DeviceClass::Bluetooth,
                },
            ),
            Self::ControlCast => (
                Action::DeviceControl,
                Resource::Device {
                    class: DeviceClass::Cast,
                },
            ),
            Self::ControlDoNotDisturb => (
                Action::DeviceControl,
                Resource::Device {
                    class: DeviceClass::DoNotDisturb,
                },
            ),
            Self::ControlPowerMode => (
                Action::DeviceControl,
                Resource::Device {
                    class: DeviceClass::PowerMode,
                },
            ),
            Self::ControlHostPower => (
                Action::DeviceControl,
                Resource::Device {
                    class: DeviceClass::HostPower,
                },
            ),
            Self::WriteSettingsInput => (
                Action::SettingsWrite,
                Resource::Setting {
                    namespace: SettingNamespace::Input,
                },
            ),
            Self::WriteSettingsDisplay => (
                Action::SettingsWrite,
                Resource::Setting {
                    namespace: SettingNamespace::Display,
                },
            ),
            Self::WriteSettingsPreferences => (
                Action::SettingsWrite,
                Resource::Setting {
                    namespace: SettingNamespace::Preferences,
                },
            ),
            Self::WriteSettingsIdle => (
                Action::SettingsWrite,
                Resource::Setting {
                    namespace: SettingNamespace::Idle,
                },
            ),
            Self::WriteSettingsHotZones => (
                Action::SettingsWrite,
                Resource::Setting {
                    namespace: SettingNamespace::HotZones,
                },
            ),
            Self::WriteSettingsSounds => (
                Action::SettingsWrite,
                Resource::Setting {
                    namespace: SettingNamespace::Sounds,
                },
            ),
            Self::WriteSettingsDock => (
                Action::SettingsWrite,
                Resource::Setting {
                    namespace: SettingNamespace::Dock,
                },
            ),
            Self::WriteSettingsWallpaper => (
                Action::SettingsWrite,
                Resource::Setting {
                    namespace: SettingNamespace::Wallpaper,
                },
            ),
            Self::Notify => (
                Action::NotificationPost,
                Resource::Notification(NotificationSelector::Any),
            ),
            Self::DismissNotification => (
                Action::NotificationDismiss,
                Resource::Notification(NotificationSelector::Any),
            ),
            Self::CaptureOutput => (Action::CapturePixels, Resource::Output(OutputSelector::Any)),
            Self::StreamOutput => (Action::StreamPixels, Resource::Output(OutputSelector::Any)),
            Self::CaptureWindow => (Action::CapturePixels, Resource::Window(WindowSelector::Any)),
            Self::CaptureInteractionDomain => (
                Action::CapturePixels,
                Resource::InteractionDomain(DomainSelector::Any),
            ),
            Self::ToggleOverview => (Action::SessionToggleOverview, Resource::Session),
            Self::IdleInhibit => (Action::SessionInhibitIdle, Resource::Session),
            Self::ControlClipboard => (Action::ClipboardControl, Resource::Session),
            Self::LockSession => (Action::SessionLock, Resource::Session),
            Self::QuitSession => (Action::SessionQuit, Resource::Session),
            Self::PickTarget => (
                Action::SessionPromptUser {
                    kind: PromptKind::Target,
                },
                Resource::Session,
            ),
            Self::PickApp => (
                Action::SessionPromptUser {
                    kind: PromptKind::App,
                },
                Resource::Session,
            ),
            Self::PromptSecret => (
                Action::SessionPromptUser {
                    kind: PromptKind::Secret,
                },
                Resource::Session,
            ),
            Self::PickConfirm => (
                Action::SessionPromptUser {
                    kind: PromptKind::Confirm,
                },
                Resource::Session,
            ),
            Self::SetWallpaper => (Action::SessionSetWallpaper, Resource::Session),
            Self::LaunchApp => (Action::LaunchApp, Resource::Session),
            Self::ManageVirtualOutput => (
                Action::OutputManageVirtual { persistent: false },
                Resource::Output(OutputSelector::Virtual {
                    owner: Owner::SelfOwned,
                }),
            ),
            Self::PersistVirtualOutput => (
                Action::OutputManageVirtual { persistent: true },
                Resource::Output(OutputSelector::Any),
            ),
            Self::CreateInteractionDomain => (
                Action::DomainCreate,
                Resource::InteractionDomain(DomainSelector::Any),
            ),
            Self::SetInteractionDomainState => (
                Action::DomainSetState,
                Resource::InteractionDomain(DomainSelector::Any),
            ),
            Self::TransactInteractionDomain => (
                Action::DomainTransferControl,
                Resource::InteractionDomain(DomainSelector::Any),
            ),
            Self::RevokeInteractionDomain => (
                Action::DomainRevoke,
                Resource::InteractionDomain(DomainSelector::Any),
            ),
            Self::ObserveInteractionDomain => (
                Action::Observe,
                Resource::InteractionDomain(DomainSelector::Any),
            ),
            Self::LaunchInInteractionDomain => (
                Action::LaunchApp,
                Resource::InteractionDomain(DomainSelector::Any),
            ),
            Self::ReadPolicy => (Action::PolicyRead, Resource::Session),
            Self::WritePolicy => (Action::PolicyWrite, Resource::Session),
            // External OCap resources require an exact `ActorResource` instance.
            Self::ReadFile | Self::WriteFile | Self::AccessNetworkOrigin | Self::RequestPayment => {
                return None;
            }
        })
    }

    /// All orthogonal settings-write capabilities.
    pub const ALL_SETTINGS_WRITE: [Self; 8] = [
        Self::WriteSettingsInput,
        Self::WriteSettingsDisplay,
        Self::WriteSettingsPreferences,
        Self::WriteSettingsIdle,
        Self::WriteSettingsDock,
        Self::WriteSettingsSounds,
        Self::WriteSettingsHotZones,
        Self::WriteSettingsWallpaper,
    ];

    /// All non-destructive live device-control capabilities (excludes `ControlHostPower`).
    pub const ALL_LIVE_DEVICE_CONTROLS: [Self; 9] = [
        Self::ControlAudioOutput,
        Self::ControlAudioInput,
        Self::ControlBacklight,
        Self::ControlKeyboardBacklight,
        Self::ControlWifi,
        Self::ControlBluetooth,
        Self::ControlCast,
        Self::ControlDoNotDisturb,
        Self::ControlPowerMode,
    ];

    /// All read-only observation capabilities.
    pub const ALL_OBSERVE: [Self; 9] = [
        Self::ObserveWindows,
        Self::ObserveWorkspaces,
        Self::ObserveOutputs,
        Self::ObserveNotifications,
        Self::ObserveJournal,
        Self::ObserveInteractionDomains,
        Self::ObserveOwnInteractionDomains,
        Self::ObserveSettings,
        Self::ObserveSystem,
    ];

    /// Parse one canonical capability spelling.
    pub fn from_name(name: &str) -> Option<Self> {
        let compact = name
            .trim()
            .chars()
            .filter(|character| *character != '_' && *character != '-')
            .flat_map(char::to_lowercase)
            .collect::<String>();
        Some(match compact.as_str() {
            "observewindows" => Self::ObserveWindows,
            "observeworkspaces" => Self::ObserveWorkspaces,
            "observeoutputs" => Self::ObserveOutputs,
            "observenotifications" => Self::ObserveNotifications,
            "observejournal" => Self::ObserveJournal,
            "observeowninteractiondomains" => Self::ObserveOwnInteractionDomains,
            "observeinteractiondomains" => Self::ObserveInteractionDomains,
            "observesettings" => Self::ObserveSettings,
            "observesystem" => Self::ObserveSystem,
            "focus" => Self::Focus,
            "focusownwindow" => Self::FocusOwnWindow,
            "minimize" => Self::Minimize,
            "close" => Self::Close,
            "move" => Self::Move,
            "setwindowgeometry" => Self::SetWindowGeometry,
            "setwindowmaximized" => Self::SetWindowMaximized,
            "setwindowfullscreen" => Self::SetWindowFullscreen,
            "setwindowalwaysontop" => Self::SetWindowAlwaysOnTop,
            "cycle" => Self::Cycle,
            "switchworkspace" => Self::SwitchWorkspace,
            "movetoworkspace" => Self::MoveToWorkspace,
            "controldesktop" => Self::ControlDesktop,
            "injectinput" => Self::InjectInput,
            "injectinteractiondomaininput" => Self::InjectInteractionDomainInput,
            "controlaudiooutput" => Self::ControlAudioOutput,
            "controlaudioinput" => Self::ControlAudioInput,
            "controlbacklight" => Self::ControlBacklight,
            "controlkeyboardbacklight" => Self::ControlKeyboardBacklight,
            "controlwifi" => Self::ControlWifi,
            "controlbluetooth" => Self::ControlBluetooth,
            "controlcast" => Self::ControlCast,
            "controldonotdisturb" => Self::ControlDoNotDisturb,
            "controlpowermode" => Self::ControlPowerMode,
            "controlhostpower" => Self::ControlHostPower,
            "writesettingsinput" => Self::WriteSettingsInput,
            "writesettingsdisplay" => Self::WriteSettingsDisplay,
            "writesettingspreferences" => Self::WriteSettingsPreferences,
            "writesettingsidle" => Self::WriteSettingsIdle,
            "writesettingshotzones" => Self::WriteSettingsHotZones,
            "writesettingsdock" => Self::WriteSettingsDock,
            "writesettingssounds" => Self::WriteSettingsSounds,
            "writesettingswallpaper" => Self::WriteSettingsWallpaper,
            "notify" => Self::Notify,
            "dismissnotification" => Self::DismissNotification,
            "captureoutput" => Self::CaptureOutput,
            "streamoutput" => Self::StreamOutput,
            "capturewindow" => Self::CaptureWindow,
            "captureinteractiondomain" => Self::CaptureInteractionDomain,
            "toggleoverview" => Self::ToggleOverview,
            "idleinhibit" => Self::IdleInhibit,
            "controlclipboard" => Self::ControlClipboard,
            "locksession" => Self::LockSession,
            "quitsession" => Self::QuitSession,
            "picktarget" => Self::PickTarget,
            "pickapp" => Self::PickApp,
            "promptsecret" => Self::PromptSecret,
            "pickconfirm" => Self::PickConfirm,
            "setwallpaper" => Self::SetWallpaper,
            "launchapp" => Self::LaunchApp,
            "managevirtualoutput" => Self::ManageVirtualOutput,
            "persistvirtualoutput" => Self::PersistVirtualOutput,
            "readfile" => Self::ReadFile,
            "writefile" => Self::WriteFile,
            "accessnetworkorigin" => Self::AccessNetworkOrigin,
            "requestpayment" => Self::RequestPayment,
            "createinteractiondomain" => Self::CreateInteractionDomain,
            "setinteractiondomainstate" => Self::SetInteractionDomainState,
            "transactinteractiondomain" => Self::TransactInteractionDomain,
            "revokeinteractiondomain" => Self::RevokeInteractionDomain,
            "observeinteractiondomain" => Self::ObserveInteractionDomain,
            "launchininteractiondomain" => Self::LaunchInInteractionDomain,
            "readpolicy" => Self::ReadPolicy,
            "writepolicy" => Self::WritePolicy,
            _ => return None,
        })
    }

    /// Short label for consent and permission-management surfaces.
    pub fn label(self) -> &'static str {
        match self {
            Self::ObserveWindows => "Observe window metadata",
            Self::ObserveWorkspaces => "Observe workspace state",
            Self::ObserveOutputs => "Observe display metadata",
            Self::ObserveNotifications => "Observe notifications",
            Self::ObserveJournal => "Observe desktop event history",
            Self::ObserveOwnInteractionDomains => "List own Interaction Domains",
            Self::ObserveInteractionDomains => "Observe Actor interaction authority",
            Self::ObserveSettings => "Observe desktop settings",
            Self::ObserveSystem => "Observe live system status",
            Self::Focus => "Focus windows",
            Self::FocusOwnWindow => "Focus own windows",
            Self::Minimize => "Minimize windows",
            Self::Close => "Close windows",
            Self::Move => "Move windows interactively",
            Self::SetWindowGeometry => "Resize and place windows",
            Self::SetWindowMaximized => "Maximize and unmaximize windows",
            Self::SetWindowFullscreen => "Toggle window fullscreen",
            Self::SetWindowAlwaysOnTop => "Pin windows always on top",
            Self::Cycle => "Cycle window focus",
            Self::SwitchWorkspace => "Switch workspaces",
            Self::MoveToWorkspace => "Move windows to workspaces",
            Self::ControlDesktop => "Request temporary desktop viewing and control",
            Self::InjectInput => "Inject synthetic input",
            Self::InjectInteractionDomainInput => "Act in its Interaction Domain",
            Self::ControlAudioOutput => "Control audio output and volume",
            Self::ControlAudioInput => "Control microphone input and mute",
            Self::ControlBacklight => "Control display brightness and power",
            Self::ControlKeyboardBacklight => "Control keyboard backlight",
            Self::ControlWifi => "Control Wi-Fi connections",
            Self::ControlBluetooth => "Control Bluetooth devices",
            Self::ControlCast => "Control wireless display casting",
            Self::ControlDoNotDisturb => "Toggle Do Not Disturb",
            Self::ControlPowerMode => "Change session power mode",
            Self::ControlHostPower => "Suspend, reboot, or shut down host",
            Self::WriteSettingsInput => "Modify input settings",
            Self::WriteSettingsDisplay => "Modify display settings",
            Self::WriteSettingsPreferences => "Modify desktop preferences",
            Self::WriteSettingsIdle => "Modify idle settings",
            Self::WriteSettingsDock => "Modify dock settings",
            Self::WriteSettingsSounds => "Modify sound settings",
            Self::WriteSettingsHotZones => "Modify hot zone bindings",
            Self::WriteSettingsWallpaper => "Modify wallpaper settings",
            Self::Notify => "Send notifications",
            Self::DismissNotification => "Dismiss notifications",
            Self::CaptureOutput => "Capture screen outputs",
            Self::StreamOutput => "Stream screen outputs",
            Self::CaptureWindow => "Capture window contents",
            Self::CaptureInteractionDomain => "Capture its Interaction Domain",
            Self::ToggleOverview => "Toggle the overview",
            Self::IdleInhibit => "Inhibit idle",
            Self::ControlClipboard => "Read and write clipboard in the background",
            Self::LockSession => "Lock the session",
            Self::QuitSession => "Quit the compositor session",
            Self::PickTarget => "Pick screen targets",
            Self::PickApp => "Pick applications",
            Self::PromptSecret => "Prompt for secrets",
            Self::PickConfirm => "Show confirmation dialogs",
            Self::SetWallpaper => "Set the wallpaper",
            Self::LaunchApp => "Launch applications",
            Self::ManageVirtualOutput => "Manage ephemeral virtual outputs",
            Self::PersistVirtualOutput => "Manage persistent virtual outputs",
            Self::ReadFile => "Read an approved file",
            Self::WriteFile => "Write an approved file",
            Self::AccessNetworkOrigin => "Access an approved network origin",
            Self::RequestPayment => "Request a confirmed payment",
            Self::CreateInteractionDomain => "Create Agent Interaction Domains",
            Self::SetInteractionDomainState => "Pause or resume Interaction Domains",
            Self::TransactInteractionDomain => "Transfer Interaction Domain authority",
            Self::RevokeInteractionDomain => "Revoke Agent Interaction Domains",
            Self::ObserveInteractionDomain => "Observe its window topology and state",
            Self::LaunchInInteractionDomain => "Launch apps in its Interaction Domain",
            Self::ReadPolicy => "Read principal policies and grants",
            Self::WritePolicy => "Modify principal policies and grants",
        }
    }
}

/// Three-way result of evaluating a capability and resource scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthorizationDecision {
    Permit,
    Ask(ActorCapability),
    Deny,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_only_canonical_capability_names() {
        assert_eq!(
            ActorCapability::from_name("inject_interaction_domain_input"),
            Some(ActorCapability::InjectInteractionDomainInput)
        );
        assert_eq!(
            ActorCapability::from_name("capture-window"),
            Some(ActorCapability::CaptureWindow)
        );
        assert_eq!(
            ActorCapability::from_name("control_audio_input"),
            Some(ActorCapability::ControlAudioInput)
        );
        assert_eq!(
            ActorCapability::from_name("write_settings_display"),
            Some(ActorCapability::WriteSettingsDisplay)
        );
        // Removed monolithic/composite legacy capabilities must fail closed.
        assert_eq!(ActorCapability::from_name("SystemControl"), None);
        assert_eq!(ActorCapability::from_name("Screenshot"), None);
        assert_eq!(ActorCapability::from_name("ScreenshotRegion"), None);
        assert_eq!(ActorCapability::from_name("SwitchWorkspaceTo"), None);
        assert_eq!(ActorCapability::from_name("InjectRealmInput"), None);
    }

    #[test]
    fn serde_rejects_legacy_and_writes_canonical_variants() {
        assert!(serde_json::from_str::<ActorCapability>(r#"{"type":"ObserveRealm"}"#).is_err());
        assert!(serde_json::from_str::<ActorCapability>(r#"{"type":"SystemControl"}"#).is_err());
        assert!(serde_json::from_str::<ActorCapability>(r#"{"type":"Screenshot"}"#).is_err());
        let capability = ActorCapability::ControlAudioInput;
        assert_eq!(
            serde_json::to_string(&capability).unwrap(),
            r#"{"type":"ControlAudioInput"}"#
        );
    }
}
