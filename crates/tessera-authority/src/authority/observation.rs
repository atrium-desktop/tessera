use std::collections::BTreeMap;
use std::fmt;
use std::time::{Duration, Instant};

use crate::interaction_domain::InteractionDomainId;
use tessera_primitives::input::{ButtonState, SyntheticInputAction};
use tessera_primitives::{Point, Rect, Size, WindowId};

use super::{ActorPrincipal, ActorSessionId};

const OBSERVATION_TTL: Duration = Duration::from_secs(15);
const MAX_LIVE_OBSERVATIONS: usize = 1024;
const MAX_RETAINED_WINDOWS: usize = 4_096;
const MAX_RETAINED_SCENE_SURFACES: usize = 8_192;
const MAX_SCENE_SURFACES_PER_LEASE: usize = 512;
/// UTF-8 payload bound with room for the Wayland message header and string framing.
pub const MAX_COMMIT_TEXT_BYTES: usize = 4_000;
const DEFAULT_MAX_OBSERVATIONS_PER_ACTOR: usize = 64;

/// One authenticated Actor bound to a live broker connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActorBinding {
    pub session: ActorSessionId,
    pub connection_id: u64,
    pub principal: Option<ActorPrincipal>,
}

/// Opaque bearer reference to one compositor-owned observation lease.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub struct ObservationToken(pub String);

impl ObservationToken {
    pub fn generate() -> Result<Self, String> {
        let mut bytes = [0u8; 32];
        std::io::Read::read_exact(
            &mut std::fs::File::open("/dev/urandom")
                .map_err(|error| format!("generate observation token: {error}"))?,
            &mut bytes,
        )
        .map_err(|error| format!("generate observation token: {error}"))?;
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut encoded = String::with_capacity(bytes.len() * 2);
        for byte in bytes {
            encoded.push(HEX[(byte >> 4) as usize] as char);
            encoded.push(HEX[(byte & 0x0f) as usize] as char);
        }
        Ok(Self(encoded))
    }
}

/// Coordinate space of pointer positions in an [`ActorActionIntent`] (ADR-0300).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActorCoordinateSpace {
    /// Logical coordinates local to `target_window`.
    #[default]
    WindowLocal,
    /// Logical coordinates on the private Interaction Domain virtual output.
    /// The named window must receive the point in both directed scenes.
    WorkspaceLocal,
    /// Pixel coordinates in the delivered directed capture raster (top-left origin,
    /// half-open `[0, width) x [0, height)`), resolved through the capture's immutable
    /// scene mapping.
    CapturePixel,
}

/// One bounded Actor input action inside an [`ActorActionIntent`] (ADR-0300, Stage 4).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type")]
pub enum ActorInputAction {
    /// Move the logical pointer to `position` (in `intent.coordinate_space`).
    PointerMove { position: Point },
    /// Move to `position`, then press and release one Linux `BTN_*` code.
    Click { position: Point, button: u32 },
    /// Set the pressed/released state of one Linux `BTN_*` code, optionally moving to `position`.
    PointerButton {
        position: Option<Point>,
        button: u32,
        state: ButtonState,
    },
    /// Move to `position`, then deliver a smooth scroll delta.
    Scroll { position: Point, dx: f32, dy: f32 },
    /// Press and release one Linux evdev key code against the target toplevel.
    KeyPress { code: u32 },
    /// Set the pressed/released state of one Linux evdev key code against the target toplevel.
    Key { code: u32, state: ButtonState },
    /// Commit a bounded UTF-8 string directly via the domain seat's live `text-input-v3` session.
    CommitText { text: String },
}

impl ActorInputAction {
    pub fn pointer_position(&self) -> Option<Point> {
        match self {
            Self::PointerMove { position }
            | Self::Click { position, .. }
            | Self::Scroll { position, .. } => Some(*position),
            Self::PointerButton { position, .. } => *position,
            Self::KeyPress { .. } | Self::Key { .. } | Self::CommitText { .. } => None,
        }
    }

    /// Resolve this action for dispatch: pointer actions take
    /// `resolved_position` (the validated target-local point) when given,
    /// text commits travel through the seat's text-input session.
    pub fn resolve(&self, resolved_position: Option<Point>) -> ResolvedActorAction {
        let synthetic = match self {
            Self::CommitText { text } => {
                return ResolvedActorAction::CommitText { text: text.clone() };
            }
            Self::PointerMove { position } => SyntheticInputAction::PointerMove {
                position: resolved_position.unwrap_or(*position),
            },
            Self::Click { position, button } => SyntheticInputAction::Click {
                position: resolved_position.unwrap_or(*position),
                button: *button,
            },
            Self::PointerButton {
                position,
                button,
                state,
            } => SyntheticInputAction::PointerButton {
                position: resolved_position.or(*position),
                button: *button,
                state: *state,
            },
            Self::Scroll { position, dx, dy } => SyntheticInputAction::Scroll {
                position: resolved_position.unwrap_or(*position),
                dx: *dx,
                dy: *dy,
            },
            Self::KeyPress { code } => SyntheticInputAction::KeyPress { code: *code },
            Self::Key { code, state } => SyntheticInputAction::Key {
                code: *code,
                state: *state,
            },
        };
        ResolvedActorAction::Synthetic(synthetic)
    }
}

impl From<SyntheticInputAction> for ActorInputAction {
    fn from(action: SyntheticInputAction) -> Self {
        match action {
            SyntheticInputAction::PointerMove { position } => Self::PointerMove { position },
            SyntheticInputAction::Click { position, button } => Self::Click { position, button },
            SyntheticInputAction::PointerButton {
                position,
                button,
                state,
            } => Self::PointerButton {
                position,
                button,
                state,
            },
            SyntheticInputAction::Scroll { position, dx, dy } => Self::Scroll { position, dx, dy },
            SyntheticInputAction::KeyPress { code } => Self::KeyPress { code },
            SyntheticInputAction::Key { code, state } => Self::Key { code, state },
        }
    }
}

/// Resolved executable step produced after observation and scene validation.
#[derive(Debug, Clone, PartialEq)]
pub enum ResolvedActorAction {
    Synthetic(SyntheticInputAction),
    CommitText { text: String },
}

/// Bounded, typed refusal reasons returned when an Actor action is rejected before
/// producing any outbound input (ADR-0300, ADR-0301).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum ActorActionRefusal {
    UnknownOrConsumedObservation,
    DifferentActorConnection,
    ExpiredObservation,
    DomainMismatch,
    AuthorityChanged {
        observed_revision: u64,
        current_revision: u64,
    },
    WindowNotObserved,
    WindowGone,
    WindowOutOfScope,
    WindowStateChanged,
    WindowNotActionable,
    MissingCaptureMapping,
    OutOfBounds,
    GeometryChanged,
    ReceivingSurfaceChanged,
    OccludedOrPopupChanged,
    SessionSuspended,
    UnsupportedInput {
        detail: String,
    },
    ActionIdExhausted,
    CapacityExhausted,
}

impl fmt::Display for ActorActionRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownOrConsumedObservation => {
                write!(f, "unknown, expired, or already consumed observation")
            }
            Self::DifferentActorConnection => {
                write!(f, "observation belongs to a different Actor connection")
            }
            Self::ExpiredObservation => write!(f, "observation expired before action commit"),
            Self::DomainMismatch => write!(f, "observation domain does not match action domain"),
            Self::AuthorityChanged {
                observed_revision,
                current_revision,
            } => write!(
                f,
                "interaction-domain authority changed after observation (observed r{observed_revision}, current r{current_revision})"
            ),
            Self::WindowNotObserved => {
                write!(f, "target window was not present in the observation")
            }
            Self::WindowGone => write!(f, "target window no longer exists"),
            Self::WindowOutOfScope => write!(f, "target window is out of scope"),
            Self::WindowStateChanged => write!(f, "target window state changed after observation"),
            Self::WindowNotActionable => {
                write!(
                    f,
                    "target window is not actionable by this interaction domain"
                )
            }
            Self::MissingCaptureMapping => write!(
                f,
                "image-space input requires a directed capture observation with immutable scene mapping"
            ),
            Self::OutOfBounds => write!(f, "action position is outside the valid target bounds"),
            Self::GeometryChanged => {
                write!(
                    f,
                    "target surface geometry or input region changed after observation"
                )
            }
            Self::ReceivingSurfaceChanged => {
                write!(
                    f,
                    "receiving surface or its content changed after observation"
                )
            }
            Self::OccludedOrPopupChanged => {
                write!(
                    f,
                    "target surface was occluded or popup/grab state changed after observation"
                )
            }
            Self::SessionSuspended => {
                write!(
                    f,
                    "session is locked or inactive; fresh observation required on resume"
                )
            }
            Self::UnsupportedInput { detail } => write!(f, "unsupported input: {detail}"),
            Self::ActionIdExhausted => write!(f, "Actor action id space exhausted"),
            Self::CapacityExhausted => write!(f, "compositor receipt capacity exhausted"),
        }
    }
}

impl std::error::Error for ActorActionRefusal {}

/// Immutable mapping from a delivered directed-capture raster to directed virtual-output
/// logical coordinates (ADR-0300).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CaptureImageMapping {
    pub raster_width: u32,
    pub raster_height: u32,
    /// Rounded origin of the actual readback crop in untransformed physical pixels.
    pub physical_origin: Point,
    /// Virtual output scale in thousandths (e.g. `1000` = 1x, `1250` = 1.25x, `2000` = 2x).
    pub scale_milli: u32,
    /// Wayland `wl_output::transform` value (`0..=7`).
    #[serde(default)]
    pub output_transform: u32,
}

impl CaptureImageMapping {
    /// Map an image pixel `(px, py)` (top-left origin, half-open bounds `[0, W) x [0, H)`)
    /// by sampling its center `(px + 0.5, py + 0.5)` through the inverse output transform,
    /// scale, and crop offset into directed virtual-output logical coordinates.
    pub fn pixel_to_logical_output(
        &self,
        px: i32,
        py: i32,
    ) -> Result<(f64, f64), ActorActionRefusal> {
        if self.raster_width == 0
            || self.raster_height == 0
            || self.physical_origin.x < 0
            || self.physical_origin.y < 0
            || self.output_transform > 7
            || self.scale_milli == 0
        {
            return Err(ActorActionRefusal::MissingCaptureMapping);
        }
        if px < 0 || py < 0 || (px as u32) >= self.raster_width || (py as u32) >= self.raster_height
        {
            return Err(ActorActionRefusal::OutOfBounds);
        }
        let w = self.raster_width as f64;
        let h = self.raster_height as f64;
        let cx = px as f64 + 0.5;
        let cy = py as f64 + 0.5;

        // Undo wl_output::transform (0..=7) to recover unrotated crop-local raster coordinates.
        let (ux, uy) = match self.output_transform {
            0 => (cx, cy),         // Normal
            1 => (cy, w - cx),     // 90 CCW -> invert 90 CW
            2 => (w - cx, h - cy), // 180
            3 => (h - cy, cx),     // 270 CCW -> invert 270 CW
            4 => (w - cx, cy),     // Flipped
            5 => (h - cy, w - cx), // Flipped90
            6 => (cx, h - cy),     // Flipped180
            // 7, Flipped270: validated above.
            _ => (cy, cx),
        };

        // Invert the exact f32 scale applied to the render canvas. Interpolating
        // across the requested logical crop loses the rounded pixel offset.
        let scale = f64::from(self.scale_milli as f32 / 1000.0);
        let lx = (f64::from(self.physical_origin.x) + ux) / scale;
        let ly = (f64::from(self.physical_origin.y) + uy) / scale;
        Ok((lx, ly))
    }
}

/// Per-surface scene record captured atomically with an observation or directed capture (ADR-0300).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ObservedSurfaceRecord {
    pub surface_id: u64,
    pub root_window: WindowId,
    pub is_popup: bool,
    /// Surface bounding rectangle in directed virtual-output logical coordinates.
    pub output_rect: Rect,
    /// Surface top-left origin relative to `root_window`'s logical origin.
    pub local_origin: Point,
    /// Surface logical size.
    pub logical_size: Size,
    /// Incremented on every buffer commit (SHM or dma-buf).
    pub content_generation: u64,
    /// Incremented on every `input_region`, `window_geometry`, `viewport`,
    /// `buffer_transform`, `buffer_scale`, or subsurface offset change.
    pub state_generation: u64,
    /// `true` if `input_region_rects` restricts pointer hit-testing; `false` means
    /// the full surface logical extent accepts input.
    pub has_custom_input_region: bool,
    /// Surface-local logical rectangles accepting pointer input when `has_custom_input_region`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub input_region_rects: Vec<Rect>,
    /// Stacking index (bottom-to-top) in the directed scene.
    pub z_order: u32,
}

impl ObservedSurfaceRecord {
    /// If `(ox, oy)` in directed virtual-output logical coordinates hits this surface
    /// (respecting `output_rect` and `input_region_rects`), return the resulting
    /// `root_window`-local logical [`Point`] using consistent floor rounding.
    pub fn accepts_output_point(&self, ox: f64, oy: f64) -> Option<Point> {
        let rx = self.output_rect.origin.x as f64;
        let ry = self.output_rect.origin.y as f64;
        let rw = self.output_rect.size.w as f64;
        let rh = self.output_rect.size.h as f64;
        if rw <= 0.0 || rh <= 0.0 || self.logical_size.w <= 0 || self.logical_size.h <= 0 {
            return None;
        }
        if ox < rx || oy < ry || ox >= rx + rw || oy >= ry + rh {
            return None;
        }
        // Map output-rect-local offset to surface-local logical coordinates (handling uniform fit scaling).
        let sx_f = ((ox - rx) / rw) * self.logical_size.w as f64;
        let sy_f = ((oy - ry) / rh) * self.logical_size.h as f64;
        let sx = (sx_f.floor() as i32).clamp(0, self.logical_size.w - 1);
        let sy = (sy_f.floor() as i32).clamp(0, self.logical_size.h - 1);

        if self.has_custom_input_region {
            let in_region = self.input_region_rects.iter().any(|r| {
                sx >= r.origin.x
                    && sy >= r.origin.y
                    && sx < r.origin.x.saturating_add(r.size.w)
                    && sy < r.origin.y.saturating_add(r.size.h)
            });
            if !in_region {
                return None;
            }
        }

        Some(Point {
            x: self.local_origin.x.saturating_add(sx),
            y: self.local_origin.y.saturating_add(sy),
        })
    }
}

/// Directed-scene evidence captured at the exact moment of an observation or capture (ADR-0300).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DirectedSceneSnapshot {
    /// Present only for directed pixel captures; `None` for topology-only observations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mapping: Option<CaptureImageMapping>,
    /// Surfaces in bottom-to-top stacking order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub surfaces: Vec<ObservedSurfaceRecord>,
    /// Surface id of the topmost active popup grab on this domain's seat, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_popup_grab: Option<u64>,
}

fn rects_intersect(a: Rect, b: Rect) -> bool {
    if a.size.w <= 0 || a.size.h <= 0 || b.size.w <= 0 || b.size.h <= 0 {
        return false;
    }
    let ax2 = a.origin.x.saturating_add(a.size.w);
    let ay2 = a.origin.y.saturating_add(a.size.h);
    let bx2 = b.origin.x.saturating_add(b.size.w);
    let by2 = b.origin.y.saturating_add(b.size.h);
    a.origin.x < bx2 && ax2 > b.origin.x && a.origin.y < by2 && ay2 > b.origin.y
}

impl DirectedSceneSnapshot {
    /// Hit-test `(ox, oy)` top-to-bottom across the directed scene.
    pub fn hit_test_output_point(
        &self,
        ox: f64,
        oy: f64,
    ) -> Option<(usize, &ObservedSurfaceRecord, Point)> {
        for (idx, surface) in self.surfaces.iter().enumerate().rev() {
            if let Some(local) = surface.accepts_output_point(ox, oy) {
                return Some((idx, surface, local));
            }
        }
        None
    }

    /// Include content changes on click-through overlays, even when the
    /// receiving surface and the overlay geometry remain unchanged.
    fn covering_footprint(&self, index: usize) -> impl Iterator<Item = &ObservedSurfaceRecord> {
        let target = self.surfaces[index].output_rect;
        self.surfaces[index + 1..]
            .iter()
            .filter(move |above| rects_intersect(target, above.output_rect))
    }
}

/// An observed toplevel window in an Interaction Domain.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ObservedWindow {
    pub id: WindowId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Window placement on the Interaction Domain's virtual output.
    pub bounds: Rect,
    /// Surface local extent for bounded coordinate validation.
    pub local_size: Size,
    pub visible: bool,
    pub focused: bool,
    pub enabled: bool,
    pub minimized: bool,
    pub read_only: bool,
    pub revision: u64,
}

/// Observation snapshot captured atomically with an Interaction Domain observation.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ObservationSnapshot {
    pub interaction_domain: InteractionDomainId,
    pub authority_revision: u64,
    pub windows: Vec<ObservedWindow>,
}

impl ObservationSnapshot {
    pub fn window(&self, id: WindowId) -> Option<&ObservedWindow> {
        self.windows.iter().find(|window| window.id == id)
    }
}

/// An interaction-domain observation usable as one action transaction's
/// precondition without granting unbounded hardware access (ADR-0300, ADR-0301).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct InteractionDomainObservation {
    pub token: ObservationToken,
    /// Remaining lease time when issued. Informational only; the compositor's
    /// monotonic deadline remains authoritative.
    pub ttl_ms: u64,
    /// Pre-reserved action lookup key usable for receipt recovery after reply loss (ADR-0301).
    pub action_id: u64,
    /// Compositor process lifetime identifier; invalidates stale keys/cursors on restart (ADR-0301).
    pub compositor_lifetime: u64,
    /// Opaque Actor-scoped view cursor for wait predicates (ADR-0301).
    pub view_cursor: String,
    pub snapshot: ObservationSnapshot,
}

/// Observation-bound action intent submitted by an Actor (ADR-0300).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ActorActionIntent {
    pub interaction_domain: InteractionDomainId,
    pub target_window: WindowId,
    pub observation: ObservationToken,
    #[serde(default)]
    pub coordinate_space: ActorCoordinateSpace,
    pub actions: Vec<ActorInputAction>,
}

impl ActorActionIntent {
    pub fn validate(&self) -> Result<(), &'static str> {
        const MAX_INPUT_ACTIONS: usize = 64;
        const MAX_SCROLL_DELTA: f32 = 1_000.0;
        if !self.interaction_domain.is_valid() || self.target_window.0 == 0 {
            return Err("interaction domain or target window is invalid");
        }
        if self.observation.0.len() < 32 || self.observation.0.len() > 128 {
            return Err("observation token length is out of range");
        }
        if self.actions.is_empty() || self.actions.len() > MAX_INPUT_ACTIONS {
            return Err("input action count is out of range");
        }
        for action in &self.actions {
            match action {
                ActorInputAction::Click { button, .. }
                | ActorInputAction::PointerButton { button, .. }
                    if !(0x110..=0x117).contains(button) =>
                {
                    return Err("input button code is out of range");
                }
                ActorInputAction::Scroll { dx, dy, .. }
                    if !dx.is_finite()
                        || !dy.is_finite()
                        || dx.abs() > MAX_SCROLL_DELTA
                        || dy.abs() > MAX_SCROLL_DELTA =>
                {
                    return Err("input scroll delta is out of range");
                }
                ActorInputAction::KeyPress { code } | ActorInputAction::Key { code, .. }
                    if *code > 0x2ff =>
                {
                    return Err("input key code is out of range");
                }
                ActorInputAction::CommitText { text } => {
                    if text.is_empty() || text.len() > MAX_COMMIT_TEXT_BYTES {
                        return Err("commit text length is out of range");
                    }
                    if text.bytes().any(|b| b == 0) {
                        return Err("commit text must not contain NUL bytes");
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

/// Authoritative receipt created only after the compositor main loop has
/// revalidated and delivered the action batch (ADR-0301).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ActorActionReceipt {
    pub action_id: u64,
    pub compositor_lifetime: u64,
    pub interaction_domain: InteractionDomainId,
    pub target_window: WindowId,
    pub authority_revision: u64,
    pub actions_applied: u32,
    pub committed_mono_ms: u64,
    pub view_cursor: String,
}

struct ObservationLease {
    actor: ActorBinding,
    action_id: u64,
    view_cursor: String,
    snapshot: ObservationSnapshot,
    scene: Option<DirectedSceneSnapshot>,
    expires_at: Instant,
}

/// Bounded, main-loop-owned observation leases.
pub struct ObservationLeaseRegistry {
    leases: BTreeMap<ObservationToken, ObservationLease>,
    next_action_id: u64,
    compositor_lifetime: u64,
}

#[derive(Debug)]
pub struct ValidatedActorAction {
    pub action_id: u64,
    pub compositor_lifetime: u64,
    pub window: WindowId,
    pub authority_revision: u64,
    pub resolved_actions: Vec<ResolvedActorAction>,
}

impl ObservationLeaseRegistry {
    /// Allocate one nonzero namespace for this compositor and its receipt and wait tables.
    pub fn try_new() -> std::io::Result<Self> {
        let mut source = std::fs::File::open("/dev/urandom")?;
        let mut bytes = [0u8; 8];
        std::io::Read::read_exact(&mut source, &mut bytes)?;
        let compositor_lifetime = u64::from_le_bytes(bytes);
        if compositor_lifetime == 0 {
            return Err(std::io::Error::other("invalid compositor lifetime"));
        }
        Ok(Self {
            leases: BTreeMap::new(),
            next_action_id: 0,
            compositor_lifetime,
        })
    }

    pub fn compositor_lifetime(&self) -> u64 {
        self.compositor_lifetime
    }

    pub fn discard_all(&mut self) {
        self.leases.clear();
    }

    pub fn discard(&mut self, token: &ObservationToken) {
        self.leases.remove(token);
    }

    pub fn discard_connection(&mut self, connection_id: u64) {
        self.leases
            .retain(|_, lease| lease.actor.connection_id != connection_id);
    }

    pub fn discard_domain(&mut self, interaction_domain: InteractionDomainId) {
        self.leases
            .retain(|_, lease| lease.snapshot.interaction_domain != interaction_domain);
    }

    pub fn discard_session(&mut self, session: ActorSessionId) {
        self.leases
            .retain(|_, lease| lease.actor.session != session);
    }

    pub fn discard_for_actor(&mut self, actor: &ActorBinding, token: &ObservationToken) {
        if self
            .leases
            .get(token)
            .is_some_and(|lease| lease.actor == *actor)
        {
            self.leases.remove(token);
        }
    }

    /// Peek the pre-reserved action ID for a token owned by `actor` without consuming it.
    pub fn peek_action_id(&self, actor: &ActorBinding, token: &ObservationToken) -> Option<u64> {
        self.leases
            .get(token)
            .filter(|lease| lease.actor == *actor)
            .map(|lease| lease.action_id)
    }

    pub fn issue(
        &mut self,
        actor: ActorBinding,
        snapshot: ObservationSnapshot,
    ) -> Result<InteractionDomainObservation, String> {
        self.issue_with_scene(
            actor,
            snapshot,
            None,
            String::new(),
            DEFAULT_MAX_OBSERVATIONS_PER_ACTOR,
        )
    }

    pub fn issue_bounded(
        &mut self,
        actor: ActorBinding,
        snapshot: ObservationSnapshot,
        max_observations: usize,
    ) -> Result<InteractionDomainObservation, String> {
        self.issue_with_scene(actor, snapshot, None, String::new(), max_observations)
    }

    pub fn issue_with_scene(
        &mut self,
        actor: ActorBinding,
        snapshot: ObservationSnapshot,
        scene: Option<DirectedSceneSnapshot>,
        view_cursor: String,
        max_observations: usize,
    ) -> Result<InteractionDomainObservation, String> {
        if max_observations == 0 || max_observations > 4_096 {
            return Err("Actor observation quota is out of range".into());
        }
        let now = Instant::now();
        self.leases.retain(|_, lease| lease.expires_at > now);
        if self
            .leases
            .values()
            .filter(|lease| lease.actor.session == actor.session)
            .count()
            >= max_observations
        {
            return Err("Actor observation quota exhausted".into());
        }
        if snapshot.windows.len() > MAX_RETAINED_WINDOWS {
            return Err("observation exceeds the retained-window safety bound".into());
        }
        let scene_surface_count = scene.as_ref().map_or(0, |s| s.surfaces.len());
        if scene_surface_count > MAX_SCENE_SURFACES_PER_LEASE {
            return Err("observation exceeds the per-lease scene surface budget".into());
        }
        while self.leases.len() >= MAX_LIVE_OBSERVATIONS
            || self
                .leases
                .values()
                .map(|lease| lease.snapshot.windows.len())
                .sum::<usize>()
                .saturating_add(snapshot.windows.len())
                > MAX_RETAINED_WINDOWS
            || self
                .leases
                .values()
                .map(|lease| lease.scene.as_ref().map_or(0, |s| s.surfaces.len()))
                .sum::<usize>()
                .saturating_add(scene_surface_count)
                > MAX_RETAINED_SCENE_SURFACES
        {
            let Some(oldest) = self
                .leases
                .iter()
                .min_by_key(|(_, lease)| lease.expires_at)
                .map(|(token, _)| token.clone())
            else {
                break;
            };
            self.leases.remove(&oldest);
        }

        let action_id = self
            .next_action_id
            .checked_add(1)
            .ok_or_else(|| "Actor action id space exhausted".to_owned())?;
        self.next_action_id = action_id;

        let token = loop {
            let token = ObservationToken::generate()?;
            if !self.leases.contains_key(&token) {
                break token;
            }
        };
        let compositor_lifetime = self.compositor_lifetime;
        self.leases.insert(
            token.clone(),
            ObservationLease {
                actor,
                action_id,
                view_cursor: view_cursor.clone(),
                snapshot: snapshot.clone(),
                scene,
                expires_at: now + OBSERVATION_TTL,
            },
        );
        Ok(InteractionDomainObservation {
            token,
            ttl_ms: OBSERVATION_TTL.as_millis() as u64,
            action_id,
            compositor_lifetime,
            view_cursor,
            snapshot,
        })
    }

    pub fn refresh_for_delivery(
        &mut self,
        token: &ObservationToken,
    ) -> Result<InteractionDomainObservation, String> {
        let lease = self
            .leases
            .remove(token)
            .ok_or_else(|| "capture observation was revoked before delivery".to_owned())?;
        let now = Instant::now();
        let new_expires = now + OBSERVATION_TTL;
        let observation = InteractionDomainObservation {
            token: token.clone(),
            ttl_ms: OBSERVATION_TTL.as_millis() as u64,
            action_id: lease.action_id,
            compositor_lifetime: self.compositor_lifetime,
            view_cursor: lease.view_cursor.clone(),
            snapshot: lease.snapshot.clone(),
        };
        self.leases.insert(
            token.clone(),
            ObservationLease {
                expires_at: new_expires,
                ..lease
            },
        );
        Ok(observation)
    }

    /// Consume an observation using strict full-window validation (no scene evidence).
    pub fn consume(
        &mut self,
        actor: &ActorBinding,
        intent: &ActorActionIntent,
        current: &ObservationSnapshot,
        permits_window: impl FnOnce(WindowId) -> bool,
    ) -> Result<ValidatedActorAction, ActorActionRefusal> {
        self.consume_with_scene(actor, intent, current, None, permits_window)
    }

    /// Consume an observation with optional directed-scene evidence, enforcing ADR-0300:
    /// - `CapturePixel` input requires an immutable `CaptureImageMapping` on the lease.
    /// - Single positioned clicks with both observed and current scene evidence may use the
    ///   conservative receiving-surface continuity proof (allowing unrelated sibling repaints
    ///   wholly outside the receiving surface's visible footprint).
    /// - All other inputs (multi-action batches, drags, shortcuts, missing scene proof) use
    ///   strict full-window comparison.
    pub fn consume_with_scene(
        &mut self,
        actor: &ActorBinding,
        intent: &ActorActionIntent,
        current: &ObservationSnapshot,
        current_scene: Option<&DirectedSceneSnapshot>,
        permits_window: impl FnOnce(WindowId) -> bool,
    ) -> Result<ValidatedActorAction, ActorActionRefusal> {
        let bound_actor = &self
            .leases
            .get(&intent.observation)
            .ok_or(ActorActionRefusal::UnknownOrConsumedObservation)?
            .actor;
        if bound_actor != actor {
            return Err(ActorActionRefusal::DifferentActorConnection);
        }
        let lease = self
            .leases
            .remove(&intent.observation)
            .expect("the Actor-bound observation was present immediately before removal");
        if lease.expires_at <= Instant::now() {
            return Err(ActorActionRefusal::ExpiredObservation);
        }
        if lease.snapshot.interaction_domain != intent.interaction_domain
            || current.interaction_domain != intent.interaction_domain
        {
            return Err(ActorActionRefusal::DomainMismatch);
        }
        if lease.snapshot.authority_revision != current.authority_revision {
            return Err(ActorActionRefusal::AuthorityChanged {
                observed_revision: lease.snapshot.authority_revision,
                current_revision: current.authority_revision,
            });
        }
        let observed = lease
            .snapshot
            .window(intent.target_window)
            .ok_or(ActorActionRefusal::WindowNotObserved)?;
        let current_window = current
            .window(intent.target_window)
            .ok_or(ActorActionRefusal::WindowGone)?;
        if !permits_window(current_window.id) {
            return Err(ActorActionRefusal::WindowOutOfScope);
        }
        if !current_window.visible || !current_window.enabled || current_window.read_only {
            return Err(ActorActionRefusal::WindowNotActionable);
        }

        let single_click = match intent.actions.as_slice() {
            [ActorInputAction::Click { position, button }] => Some((*position, *button)),
            _ => None,
        };

        match intent.coordinate_space {
            ActorCoordinateSpace::CapturePixel | ActorCoordinateSpace::WorkspaceLocal => {
                let obs_scene = lease
                    .scene
                    .as_ref()
                    .ok_or(ActorActionRefusal::MissingCaptureMapping)?;
                let mapping = if intent.coordinate_space == ActorCoordinateSpace::CapturePixel {
                    Some(
                        obs_scene
                            .mapping
                            .as_ref()
                            .ok_or(ActorActionRefusal::MissingCaptureMapping)?,
                    )
                } else {
                    None
                };
                let output_point = |p: Point| match mapping {
                    Some(mapping) => mapping.pixel_to_logical_output(p.x, p.y),
                    None if p.x >= 0 && p.y >= 0 => Ok((f64::from(p.x), f64::from(p.y))),
                    None => Err(ActorActionRefusal::OutOfBounds),
                };
                let cur_scene = current_scene.ok_or(ActorActionRefusal::MissingCaptureMapping)?;

                if let Some((position, button)) = single_click {
                    let (ox, oy) = output_point(position)?;
                    let local_pos = verify_receiving_surface_continuity(
                        intent.target_window,
                        obs_scene,
                        cur_scene,
                        ox,
                        oy,
                    )?;
                    return Ok(ValidatedActorAction {
                        action_id: lease.action_id,
                        compositor_lifetime: self.compositor_lifetime,
                        window: current_window.id,
                        authority_revision: current.authority_revision,
                        resolved_actions: vec![ResolvedActorAction::Synthetic(
                            SyntheticInputAction::Click {
                                position: local_pos,
                                button,
                            },
                        )],
                    });
                }

                // Multi-action or non-click directed batch: require strict full-window match
                // AND verify every pixel target hits the expected window in both scenes.
                if observed != current_window {
                    return Err(ActorActionRefusal::WindowStateChanged);
                }
                if obs_scene.active_popup_grab != cur_scene.active_popup_grab {
                    return Err(ActorActionRefusal::OccludedOrPopupChanged);
                }
                let mut resolved_actions = Vec::with_capacity(intent.actions.len());
                for action in &intent.actions {
                    let resolved_pos = if let Some(px) = action.pointer_position() {
                        let (ox, oy) = output_point(px)?;
                        let local = verify_receiving_surface_continuity(
                            intent.target_window,
                            obs_scene,
                            cur_scene,
                            ox,
                            oy,
                        )?;
                        Some(local)
                    } else {
                        None
                    };
                    resolved_actions.push(action.resolve(resolved_pos));
                }
                Ok(ValidatedActorAction {
                    action_id: lease.action_id,
                    compositor_lifetime: self.compositor_lifetime,
                    window: current_window.id,
                    authority_revision: current.authority_revision,
                    resolved_actions,
                })
            }
            ActorCoordinateSpace::WindowLocal => {
                // Window-local path: strict full-window validation (ADR-0300 table).
                if observed != current_window {
                    return Err(ActorActionRefusal::WindowStateChanged);
                }
                if let (Some(obs_scene), Some(cur_scene)) = (lease.scene.as_ref(), current_scene)
                    && obs_scene.active_popup_grab != cur_scene.active_popup_grab
                {
                    return Err(ActorActionRefusal::OccludedOrPopupChanged);
                }
                let mut resolved_actions = Vec::with_capacity(intent.actions.len());
                for action in &intent.actions {
                    if let Some(position) = action.pointer_position()
                        && (position.x < 0
                            || position.y < 0
                            || position.x >= current_window.local_size.w
                            || position.y >= current_window.local_size.h)
                    {
                        return Err(ActorActionRefusal::OutOfBounds);
                    }
                    resolved_actions.push(action.resolve(None));
                }
                Ok(ValidatedActorAction {
                    action_id: lease.action_id,
                    compositor_lifetime: self.compositor_lifetime,
                    window: current_window.id,
                    authority_revision: current.authority_revision,
                    resolved_actions,
                })
            }
        }
    }
}

/// ADR-0300 Invariant 3: Verify receiving-surface continuity at directed output point `(ox, oy)`.
/// Allows unrelated sibling repaints wholly outside the receiving surface's visible footprint,
/// while rejecting overlapping popups, input-region/geometry changes, replaced buffers, and
/// target changes with typed refusal reasons.
fn verify_receiving_surface_continuity(
    expected_window: WindowId,
    observed_scene: &DirectedSceneSnapshot,
    current_scene: &DirectedSceneSnapshot,
    ox: f64,
    oy: f64,
) -> Result<Point, ActorActionRefusal> {
    if observed_scene.active_popup_grab != current_scene.active_popup_grab {
        return Err(ActorActionRefusal::OccludedOrPopupChanged);
    }
    let (obs_idx, obs_surface, obs_local) = observed_scene
        .hit_test_output_point(ox, oy)
        .ok_or(ActorActionRefusal::OutOfBounds)?;
    if obs_surface.root_window != expected_window {
        return Err(ActorActionRefusal::WindowOutOfScope);
    }
    let (cur_idx, cur_surface, cur_local) = current_scene
        .hit_test_output_point(ox, oy)
        .ok_or(ActorActionRefusal::GeometryChanged)?;
    if cur_surface.root_window != expected_window {
        return Err(ActorActionRefusal::OccludedOrPopupChanged);
    }
    if cur_surface.surface_id != obs_surface.surface_id {
        if cur_surface.is_popup || cur_surface.z_order > obs_surface.z_order {
            return Err(ActorActionRefusal::OccludedOrPopupChanged);
        }
        return Err(ActorActionRefusal::ReceivingSurfaceChanged);
    }
    if cur_surface.output_rect != obs_surface.output_rect
        || cur_surface.local_origin != obs_surface.local_origin
        || cur_surface.logical_size != obs_surface.logical_size
        || cur_surface.state_generation != obs_surface.state_generation
        || cur_local != obs_local
    {
        return Err(ActorActionRefusal::GeometryChanged);
    }
    if cur_surface.content_generation != obs_surface.content_generation {
        return Err(ActorActionRefusal::ReceivingSurfaceChanged);
    }
    if observed_scene
        .covering_footprint(obs_idx)
        .ne(current_scene.covering_footprint(cur_idx))
    {
        return Err(ActorActionRefusal::OccludedOrPopupChanged);
    }
    Ok(cur_local)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn actor(connection_id: u64, principal: &str) -> ActorBinding {
        ActorBinding {
            session: ActorSessionId(connection_id),
            connection_id,
            principal: Some(ActorPrincipal::new(principal).unwrap()),
        }
    }

    fn snapshot(revision: u64) -> ObservationSnapshot {
        ObservationSnapshot {
            interaction_domain: InteractionDomainId(2),
            authority_revision: revision,
            windows: vec![ObservedWindow {
                id: WindowId(7),
                app_id: Some("org.example.Editor".into()),
                title: Some("Notes".into()),
                bounds: Rect::new(0, 0, 800, 600),
                local_size: Size { w: 800, h: 600 },
                visible: true,
                focused: true,
                enabled: true,
                minimized: false,
                read_only: false,
                revision,
            }],
        }
    }

    fn two_sibling_scene(
        mapping: Option<CaptureImageMapping>,
        sibling_gen: u64,
        button_gen: u64,
        button_state_gen: u64,
        with_popup: bool,
    ) -> DirectedSceneSnapshot {
        let mut surfaces = vec![
            ObservedSurfaceRecord {
                surface_id: 100,
                root_window: WindowId(7),
                is_popup: false,
                output_rect: Rect::new(0, 0, 400, 600),
                local_origin: Point { x: 0, y: 0 },
                logical_size: Size { w: 400, h: 600 },
                content_generation: button_gen,
                state_generation: button_state_gen,
                has_custom_input_region: false,
                input_region_rects: Vec::new(),
                z_order: 0,
            },
            ObservedSurfaceRecord {
                surface_id: 101,
                root_window: WindowId(7),
                is_popup: false,
                output_rect: Rect::new(400, 0, 400, 600),
                local_origin: Point { x: 400, y: 0 },
                logical_size: Size { w: 400, h: 600 },
                content_generation: sibling_gen,
                state_generation: 1,
                has_custom_input_region: false,
                input_region_rects: Vec::new(),
                z_order: 1,
            },
        ];
        if with_popup {
            surfaces.push(ObservedSurfaceRecord {
                surface_id: 200,
                root_window: WindowId(7),
                is_popup: true,
                output_rect: Rect::new(50, 50, 200, 200),
                local_origin: Point { x: 50, y: 50 },
                logical_size: Size { w: 200, h: 200 },
                content_generation: 1,
                state_generation: 1,
                has_custom_input_region: false,
                input_region_rects: Vec::new(),
                z_order: 2,
            });
        }
        DirectedSceneSnapshot {
            mapping,
            surfaces,
            active_popup_grab: with_popup.then_some(200),
        }
    }

    #[test]
    fn observation_is_actor_bound_and_single_use() {
        let mut registry = ObservationLeaseRegistry::try_new().unwrap();
        let owner = actor(1, "agent-a");
        let other = actor(2, "agent-b");
        let snap = snapshot(4);
        let observation = registry.issue(owner.clone(), snap.clone()).unwrap();
        assert!(observation.action_id > 0);
        assert!(observation.compositor_lifetime > 0);
        let intent = ActorActionIntent {
            interaction_domain: InteractionDomainId(2),
            target_window: WindowId(7),
            observation: observation.token.clone(),
            coordinate_space: ActorCoordinateSpace::WindowLocal,
            actions: vec![ActorInputAction::Click {
                position: Point { x: 20, y: 20 },
                button: 0x110,
            }],
        };

        assert_eq!(
            registry
                .consume(&other, &intent, &snap, |_| true)
                .unwrap_err(),
            ActorActionRefusal::DifferentActorConnection
        );
        let validated = registry.consume(&owner, &intent, &snap, |_| true).unwrap();
        assert_eq!(validated.action_id, observation.action_id);
        assert_eq!(
            registry
                .consume(&owner, &intent, &snap, |_| true)
                .unwrap_err(),
            ActorActionRefusal::UnknownOrConsumedObservation
        );
    }

    #[test]
    fn cropped_pixel_centres_invert_the_physical_readback_for_every_transform() {
        // Logical x=2 at 125% rounds to a physical offset of 3. The same
        // source pixel (3,0) must hit column 5 for every raster orientation.
        for (transform, (x, y)) in [
            (3, 0),
            (2, 3),
            (6, 2),
            (0, 6),
            (6, 0),
            (2, 6),
            (3, 2),
            (0, 3),
        ]
        .into_iter()
        .enumerate()
        {
            let mapping = CaptureImageMapping {
                raster_width: if transform % 2 == 0 { 10 } else { 3 },
                raster_height: if transform % 2 == 0 { 3 } else { 10 },
                physical_origin: Point { x: 3, y: 1 },
                scale_milli: 1250,
                output_transform: transform as u32,
            };
            assert_eq!(mapping.pixel_to_logical_output(x, y), Ok((5.2, 1.2)));
        }
    }

    #[test]
    fn adr_0300_capture_pixel_round_trip_fractional_scale_and_rotated_edges() {
        // 1.25x fractional scale on a 90-degree rotated cropped capture:
        // logical crop: (100, 50, 200x100) -> unrotated raster 250x125 -> rotated 90 raster 125x250.
        let mapping = CaptureImageMapping {
            raster_width: 125,
            raster_height: 250,
            physical_origin: Point { x: 125, y: 63 },
            scale_milli: 1250,
            output_transform: 1, // 90 deg
        };
        // All 4 valid corners succeed.
        for (x, y) in [(0, 0), (124, 0), (0, 249), (124, 249)] {
            let (lx, ly) = mapping
                .pixel_to_logical_output(x, y)
                .expect("corner in bounds");
            assert_eq!(lx, if y == 0 { 100.4 } else { 299.6 });
            assert_eq!(ly, if x == 0 { 150.0 } else { 50.8 });
        }
        // Coordinates just outside all 4 edges are rejected with OutOfBounds.
        for (x, y) in [(-1, 0), (125, 0), (0, -1), (0, 250)] {
            assert_eq!(
                mapping.pixel_to_logical_output(x, y).unwrap_err(),
                ActorActionRefusal::OutOfBounds
            );
        }
    }

    #[test]
    fn workspace_coordinates_hit_only_the_observed_target_and_resolve_scaling() {
        let mut registry = ObservationLeaseRegistry::try_new().unwrap();
        let owner = actor(1, "agent-a");
        let mut snap = snapshot(4);
        let mut other = snap.windows[0].clone();
        other.id = WindowId(8);
        snap.windows.push(other);
        let mut scene = two_sibling_scene(None, 1, 1, 1, false);
        scene.surfaces[1].root_window = WindowId(8);
        scene.surfaces[1].output_rect = Rect::new(500, 20, 200, 300);
        scene.surfaces[1].logical_size = Size { w: 400, h: 600 };
        scene.surfaces[1].local_origin = Point { x: 0, y: 0 };
        let mut act = |target, points: &[i32], current: &DirectedSceneSnapshot| {
            let lease = registry
                .issue_with_scene(
                    owner.clone(),
                    snap.clone(),
                    Some(scene.clone()),
                    "c".into(),
                    64,
                )
                .unwrap();
            registry.consume_with_scene(
                &owner,
                &ActorActionIntent {
                    interaction_domain: snap.interaction_domain,
                    target_window: WindowId(target),
                    observation: lease.token,
                    coordinate_space: ActorCoordinateSpace::WorkspaceLocal,
                    actions: points
                        .iter()
                        .map(|&x| ActorInputAction::PointerMove {
                            position: Point { x, y: 70 },
                        })
                        .collect(),
                },
                &snap,
                Some(current),
                |_| true,
            )
        };
        assert_eq!(
            act(8, &[550], &scene).unwrap().resolved_actions,
            vec![ResolvedActorAction::Synthetic(
                SyntheticInputAction::PointerMove {
                    position: Point { x: 100, y: 100 }
                }
            )]
        );
        assert!(matches!(
            act(7, &[100, 550], &scene),
            Err(ActorActionRefusal::WindowOutOfScope)
        ));
        assert!(matches!(
            act(8, &[700], &scene),
            Err(ActorActionRefusal::OutOfBounds)
        ));
        let mut moved = scene.clone();
        moved.surfaces[1].output_rect.origin.x += 1;
        assert!(matches!(
            act(8, &[550], &moved),
            Err(ActorActionRefusal::GeometryChanged)
        ));
    }

    #[test]
    fn click_through_overlay_repaint_invalidates_an_observed_target() {
        let mut scene = two_sibling_scene(None, 1, 1, 1, true);
        scene.surfaces[2].has_custom_input_region = true;
        let mut repainted = scene.clone();
        repainted.surfaces[2].content_generation += 1;
        assert_eq!(
            verify_receiving_surface_continuity(WindowId(7), &scene, &scene, 70.0, 80.0),
            Ok(Point { x: 70, y: 80 })
        );
        assert_eq!(
            verify_receiving_surface_continuity(WindowId(7), &scene, &repainted, 70.0, 80.0),
            Err(ActorActionRefusal::OccludedOrPopupChanged)
        );
    }

    #[test]
    fn adr_0300_sibling_repaint_allowed_but_popup_input_region_and_buffer_change_rejected() {
        let mut registry = ObservationLeaseRegistry::try_new().unwrap();
        let owner = actor(1, "agent-a");
        let mapping = Some(CaptureImageMapping {
            raster_width: 1200,
            raster_height: 900,
            physical_origin: Point { x: 0, y: 0 },
            scale_milli: 1500,
            output_transform: 0,
        });

        let obs_snap = snapshot(4);
        let obs_scene = two_sibling_scene(mapping, 1, 10, 1, false);

        // 1. Unrelated sibling repaints (sibling_gen 1 -> 2, window revision 4 -> 5 in same authority rev 4).
        let mut cur_snap = snapshot(4);
        cur_snap.windows[0].revision = 99;
        let cur_scene_sibling_repainted = two_sibling_scene(mapping, 2, 10, 1, false);

        let obs1 = registry
            .issue_with_scene(
                owner.clone(),
                obs_snap.clone(),
                Some(obs_scene.clone()),
                "c1".into(),
                64,
            )
            .unwrap();
        let click_intent = |token| ActorActionIntent {
            interaction_domain: InteractionDomainId(2),
            target_window: WindowId(7),
            observation: token,
            coordinate_space: ActorCoordinateSpace::CapturePixel,
            actions: vec![ActorInputAction::Click {
                position: Point { x: 150, y: 150 }, // logical (100, 100) on surface 100
                button: 0x110,
            }],
        };
        let validated = registry
            .consume_with_scene(
                &owner,
                &click_intent(obs1.token),
                &cur_snap,
                Some(&cur_scene_sibling_repainted),
                |_| true,
            )
            .expect("unrelated sibling repaint must be admitted");
        assert_eq!(
            validated.resolved_actions,
            vec![ResolvedActorAction::Synthetic(
                SyntheticInputAction::Click {
                    position: Point { x: 100, y: 100 },
                    button: 0x110,
                }
            )]
        );

        // 2. Overlapping popup appears -> OccludedOrPopupChanged.
        let obs2 = registry
            .issue_with_scene(
                owner.clone(),
                obs_snap.clone(),
                Some(obs_scene.clone()),
                "c2".into(),
                64,
            )
            .unwrap();
        let cur_scene_popup = two_sibling_scene(mapping, 1, 10, 1, true);
        assert_eq!(
            registry
                .consume_with_scene(
                    &owner,
                    &click_intent(obs2.token),
                    &obs_snap,
                    Some(&cur_scene_popup),
                    |_| true
                )
                .unwrap_err(),
            ActorActionRefusal::OccludedOrPopupChanged
        );

        // 3. Input region changes without buffer change (state_generation 1 -> 2) -> GeometryChanged.
        let obs3 = registry
            .issue_with_scene(
                owner.clone(),
                obs_snap.clone(),
                Some(obs_scene.clone()),
                "c3".into(),
                64,
            )
            .unwrap();
        let cur_scene_input_region = two_sibling_scene(mapping, 1, 10, 2, false);
        assert_eq!(
            registry
                .consume_with_scene(
                    &owner,
                    &click_intent(obs3.token),
                    &obs_snap,
                    Some(&cur_scene_input_region),
                    |_| true
                )
                .unwrap_err(),
            ActorActionRefusal::GeometryChanged
        );

        // 4. Receiving surface buffer replaced (button_gen 10 -> 11) -> ReceivingSurfaceChanged.
        let obs4 = registry
            .issue_with_scene(
                owner.clone(),
                obs_snap.clone(),
                Some(obs_scene.clone()),
                "c4".into(),
                64,
            )
            .unwrap();
        let cur_scene_replaced = two_sibling_scene(mapping, 1, 11, 1, false);
        assert_eq!(
            registry
                .consume_with_scene(
                    &owner,
                    &click_intent(obs4.token),
                    &obs_snap,
                    Some(&cur_scene_replaced),
                    |_| true
                )
                .unwrap_err(),
            ActorActionRefusal::ReceivingSurfaceChanged
        );

        // 5. Topology-only observation (no capture mapping) cannot authorize CapturePixel click.
        let obs5 = registry.issue(owner.clone(), obs_snap.clone()).unwrap();
        assert_eq!(
            registry
                .consume_with_scene(
                    &owner,
                    &click_intent(obs5.token),
                    &obs_snap,
                    Some(&obs_scene),
                    |_| true
                )
                .unwrap_err(),
            ActorActionRefusal::MissingCaptureMapping
        );
    }
}
