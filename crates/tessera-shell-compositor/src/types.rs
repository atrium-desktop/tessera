//! Compositor-only chrome contract types (ADR-0297, ADR-0349).
//!
//! These DTOs cross only between `tessera` (the compositor binary) and
//! `tessera-shell-compositor`; ordinary shell-process crates never see them.

use tessera_authority::interaction_domain::InteractionDomainId;
use tessera_desktop::window::WindowId;

/// One successfully applied Agent input operation, projected onto trusted
/// compositor chrome for the physical user (ADR-0048).
#[derive(Debug, Clone, PartialEq)]
pub struct AgentActivity {
    /// Monotonic compositor-local ordering token.
    pub sequence: u64,
    /// Interaction Domain whose independent logical seat applied the operation.
    pub interaction_domain: InteractionDomainId,
    /// Human-readable Interaction Domain label captured with the operation.
    pub interaction_domain_label: String,
    /// Toplevel that received the operation.
    pub window: WindowId,
    /// Applied compositor-global pointer position, when applicable.
    pub position: Option<tessera_primitives::Point>,
    /// Privacy-preserving operation class.
    pub kind: AgentInputKind,
    /// Active `wp_cursor_shape_device_v1` cursor shape of the Agent seat.
    pub cursor_shape: Option<u32>,
}

/// Visual class of a successfully applied Agent input operation.
#[derive(Debug, Clone, PartialEq)]
pub enum AgentInputKind {
    PointerMove,
    Click {
        button: u32,
    },
    PointerButton {
        button: u32,
        state: tessera_primitives::input::ButtonState,
    },
    Scroll {
        dx: f32,
        dy: f32,
    },
    Keyboard {
        key_name: Option<String>,
    },
    Key {
        key_name: String,
        state: tessera_primitives::input::ButtonState,
    },
}

/// Parameters of one user-consent application pick.
#[derive(Debug, Clone)]
pub struct AppPickParams {
    pub choices: Vec<String>,
    pub subject: Option<String>,
    pub last_choice: Option<String>,
}

/// Parameters of one user-consent secret prompt.
#[derive(Debug, Clone)]
pub struct SecretPromptParams {
    pub title: String,
    pub reason: Option<String>,
}

/// The dialog style: a plain yes/no consent, or the four-option runtime-grant
/// consent (ADR-0088).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConfirmPickStyle {
    #[default]
    YesNo,
    Desktop,
    Grant,
}

/// The answer the user gave at the confirmation dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmAnswer {
    Confirmed,
    ConfirmedAndRemember,
    Cancelled,
    AllowOnce,
    AllowSession,
    AllowAlways,
}

/// Parameters of one user-consent confirmation.
#[derive(Debug, Clone)]
pub struct ConfirmPickParams {
    pub title: String,
    pub body: String,
    pub accept_label: Option<String>,
    pub remember_label: Option<String>,
    pub style: ConfirmPickStyle,
}

/// Parameters of one capability-borrowing checklist (ADR-0088 agent pairing).
#[derive(Debug, Clone)]
pub struct CapabilityPickParams {
    pub title: String,
    pub warning: Option<String>,
    pub families: Vec<CapabilityFamily>,
}

/// One checkable capability family row.
#[derive(Debug, Clone)]
pub struct CapabilityFamily {
    pub key: String,
    pub label: String,
    pub members: Vec<CapabilityGroup>,
}

/// One checkable operation row inside a family.
#[derive(Debug, Clone)]
pub struct CapabilityGroup {
    pub key: String,
    pub label: String,
    pub gated: bool,
    pub enabled: bool,
}

/// The user's answer: checked operation keys on Allow, or `None` on Deny/Escape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapabilityPickResult {
    pub approved: Option<Vec<String>>,
}

/// Frozen-frame pixel interaction mode for Aperture (ADR-0054).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerMode {
    Region,
    Pixel,
}

/// Live three-tier ScreenCast picking mode hosted inside Vista.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VistaPickMode {
    Window,
    Output,
    Workspace,
}

/// The mirror guard's drag on a read-only mirror became a move request.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MirrorMove {
    pub window: WindowId,
    pub cursor: (f32, f32),
}

/// Trusted Interaction Domain-management intent emitted by Vista.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InteractionDomainIntent {
    TransferWindow {
        window: WindowId,
        target: InteractionDomainId,
        retain_source_as_observer: bool,
        expected_revision: u64,
    },
}
