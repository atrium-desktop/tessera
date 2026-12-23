//! End-to-end Computer-Use ReAct integration test over the real `tessera-mcp`
//! binary (MCP `2026-07-28` JSON-RPC 2.0 stdio), real `tessera-ipc::Server`
//! Unix socket + sealed memfd PNG transfer, and the real `tessera-authority`
//! kernel (`InteractionDomainModel`, `ObservationLeaseRegistry`,
//! `ActionDispositionRegistry`, `ActorChangeLog`).
//!
//! Simulates a realistic vision-driven AI Agent interacting with a Mock Desktop
//! Window:
//! 1. Side-effect-free `server/discover` + `tools/list` (verifies v40 tools and
//!    retirement of `interaction_domain_input`).
//! 2. `interaction_domain_ensure` + `interaction_domain_transfer_window` with
//!    `expected_members` race rejection and retry (ADR-0299).
//! 3. Vision ReAct Loop #1: `interaction_domain_capture` -> AI decodes the
//!    real PNG pixels to locate the green `[Save]` button -> unrelated sibling
//!    surface repaints while AI "thinks" -> `interaction_domain_act` with
//!    `capture_pixel` succeeds and hits `[Save]` (ADR-0300).
//! 4. Vision ReAct Loop #2: modal popup occludes `[Save]` while AI "thinks" ->
//!    `interaction_domain_act` returns typed `refused(occluded_or_popup_changed)`
//!    with ZERO stale deliveries -> `interaction_domain_wait` catches the
//!    already-opened dialog immediately via `view_cursor` (ADR-0300, ADR-0301).

#![allow(clippy::unwrap_used, clippy::expect_used)]
//! 5. Chinese text input via `commit_text` over the Agent domain seat (Stage 4).
//! 6. Bridge crash/restart recovery: kill `tessera-mcp`, respawn with the same
//!    `TESSERA_MCP_INSTANCE_ID`, and call `interaction_domain_lookup(action_id)`
//!    to recover the exact dispatched receipt without double-acting (ADR-0301).
//! 7. Clean `interaction_domain_reset` returning windows to Human domain.

use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use tessera_authority::authority::{
    ActionDisposition, ActionDispositionRegistry, ActorActionIntent, ActorActionReceipt,
    ActorBinding, ActorCapability, ActorChangeFact, ActorChangeLog, ActorPrincipal, ActorSessionId,
    ActorWaitOutcome, ActorWaitPredicate, AgentIdentity, CaptureImageMapping,
    DirectedSceneSnapshot, InteractionDomainObservation, ObservationLeaseRegistry,
    ObservationSnapshot, ObservedSurfaceRecord, ObservedWindow, ResolvedActorAction,
};
use tessera_authority::interaction_domain::{
    HUMAN_INTERACTION_DOMAIN, InteractionDomainId, InteractionDomainModel,
    InteractionDomainSnapshot, InteractionDomainWindowPlacement,
};
use tessera_desktop::window::{Window, WindowId};
use tessera_desktop::workspace::{WorkspaceModel, WorkspaceSnapshot};
use tessera_ipc::{
    ActInInteractionDomainOutcome, CaptureInteractionDomainPayload, Handler, Server,
};
use tessera_primitives::input::SyntheticInputAction;
use tessera_primitives::{Point, Rect, Size};
use tessera_protocol::{
    ConnectionCapabilities, InteractionDomainAction, InteractionDomainActionResult,
    InteractionDomainCapture, Scope,
};

// ---------------------------------------------------------------------------
// Minimal spec-compliant uncompressed RGBA PNG encoder & decoder + Base64
// ---------------------------------------------------------------------------

fn crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xffff_ffff;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for &byte in data {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    (b << 16) | a
}

fn push_png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], payload: &[u8]) {
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(payload);
    let crc = crc32(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

/// Encode an RGBA8 raster into a valid PNG using uncompressed zlib stored blocks.
fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    assert_eq!(rgba.len(), (width * height * 4) as usize);
    let mut png = Vec::new();
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(8); // bit depth
    ihdr.push(6); // RGBA
    ihdr.push(0); // compression
    ihdr.push(0); // filter
    ihdr.push(0); // interlace
    push_png_chunk(&mut png, b"IHDR", &ihdr);

    // Raw scanlines with filter byte 0 per row.
    let stride = (width * 4) as usize;
    let mut raw = Vec::with_capacity((stride + 1) * height as usize);
    for y in 0..height as usize {
        raw.push(0);
        raw.extend_from_slice(&rgba[y * stride..(y + 1) * stride]);
    }

    // Wrap raw scanlines in zlib stored blocks (max 65535 bytes each).
    let mut zlib = Vec::with_capacity(raw.len() + 64);
    zlib.push(0x78);
    zlib.push(0x01);
    let mut pos = 0;
    while pos < raw.len() {
        let len = (raw.len() - pos).min(65_535);
        let is_final = pos + len == raw.len();
        zlib.push(if is_final { 0x01 } else { 0x00 });
        zlib.extend_from_slice(&(len as u16).to_le_bytes());
        zlib.extend_from_slice(&(!(len as u16)).to_le_bytes());
        zlib.extend_from_slice(&raw[pos..pos + len]);
        pos += len;
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());
    push_png_chunk(&mut png, b"IDAT", &zlib);
    push_png_chunk(&mut png, b"IEND", &[]);
    png
}

/// Decode our uncompressed RGBA8 PNG back into `(width, height, rgba)` so the
/// Mock Vision AI genuinely inspects the delivered screenshot pixels.
fn decode_uncompressed_rgba_png(png: &[u8]) -> (u32, u32, Vec<u8>) {
    assert_eq!(&png[0..8], b"\x89PNG\r\n\x1a\n");
    let mut pos = 8;
    let mut width = 0u32;
    let mut height = 0u32;
    let mut idat = Vec::new();
    while pos + 12 <= png.len() {
        let len = u32::from_be_bytes(png[pos..pos + 4].try_into().unwrap()) as usize;
        let kind = &png[pos + 4..pos + 8];
        let data = &png[pos + 8..pos + 8 + len];
        if kind == b"IHDR" {
            width = u32::from_be_bytes(data[0..4].try_into().unwrap());
            height = u32::from_be_bytes(data[4..8].try_into().unwrap());
        } else if kind == b"IDAT" {
            idat.extend_from_slice(data);
        } else if kind == b"IEND" {
            break;
        }
        pos += 12 + len;
    }
    // Parse zlib stored blocks (skip 2-byte header, stop before 4-byte adler32).
    let mut zpos = 2;
    let mut raw = Vec::new();
    while zpos + 5 <= idat.len() - 4 {
        let bfinal = idat[zpos] & 1;
        let blen = u16::from_le_bytes([idat[zpos + 1], idat[zpos + 2]]) as usize;
        zpos += 5;
        raw.extend_from_slice(&idat[zpos..zpos + blen]);
        zpos += blen;
        if bfinal != 0 {
            break;
        }
    }
    let stride = (width * 4) as usize;
    let mut rgba = Vec::with_capacity(stride * height as usize);
    for y in 0..height as usize {
        let row_start = y * (stride + 1);
        assert_eq!(raw[row_start], 0);
        rgba.extend_from_slice(&raw[row_start + 1..row_start + 1 + stride]);
    }
    (width, height, rgba)
}

fn decode_base64(input: &str) -> Vec<u8> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let bytes: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for chunk in bytes.chunks(4) {
        if chunk.len() < 4 {
            break;
        }
        let a = val(chunk[0]).unwrap();
        let b = val(chunk[1]).unwrap();
        out.push((a << 2) | (b >> 4));
        if chunk[2] != b'=' {
            let c = val(chunk[2]).unwrap();
            out.push((b << 4) | (c >> 2));
            if chunk[3] != b'=' {
                let d = val(chunk[3]).unwrap();
                out.push((c << 6) | d);
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Mock Desktop Window & Real-Authority Compositor Harness
// ---------------------------------------------------------------------------

const EDITOR_WIN: WindowId = WindowId(101);
const EDITOR_SIBLING_WIN: WindowId = WindowId(102);
const SAVE_DIALOG_WIN: WindowId = WindowId(103);

/// Logical geometry of the `[Save]` button inside `EDITOR_WIN` (800x600).
const SAVE_BUTTON_LOGICAL: Rect = Rect {
    origin: Point { x: 40, y: 40 },
    size: Size { w: 160, h: 60 },
};

#[derive(Debug, Default)]
struct MockWindowGroundTruth {
    workspace_apps: Vec<String>,
    save_button_clicks: Vec<Point>,
    other_clicks: Vec<Point>,
    committed_texts: Vec<String>,
}

struct MockCompositorState {
    model: InteractionDomainModel,
    observations: ObservationLeaseRegistry,
    dispositions: ActionDispositionRegistry,
    change_log: ActorChangeLog,
    /// Paired principal credential issued on first connect.
    paired_principal: Option<(ActorPrincipal, String, Vec<ActorCapability>)>,
    /// Scene generations for ADR-0300 testing.
    button_surface_gen: u64,
    sibling_surface_gen: u64,
    popup_visible: bool,
    ground_truth: MockWindowGroundTruth,
}

impl MockCompositorState {
    fn new() -> Self {
        let mut model = InteractionDomainModel::new();
        let client = model.register_client(None);
        model
            .create_interaction_group(
                client,
                &[EDITOR_WIN, EDITOR_SIBLING_WIN],
                HUMAN_INTERACTION_DOMAIN,
            )
            .expect("create two-toplevel editor group");
        let observations = ObservationLeaseRegistry::try_new().unwrap();
        let lifetime = observations.compositor_lifetime();
        Self {
            model,
            observations,
            dispositions: ActionDispositionRegistry::new(lifetime),
            change_log: ActorChangeLog::new(lifetime),
            paired_principal: None,
            button_surface_gen: 1,
            sibling_surface_gen: 1,
            popup_visible: false,
            ground_truth: MockWindowGroundTruth::default(),
        }
    }

    fn observation_snapshot(&self, domain: InteractionDomainId) -> ObservationSnapshot {
        let snap = self.model.snapshot();
        let mut windows = Vec::new();
        for group in &snap.interaction_groups {
            let controlled = group.control_interaction_domain == domain;
            let observed = group.observer_interaction_domains.contains(&domain);
            if !controlled && !observed {
                continue;
            }
            for &wid in &group.windows {
                // Fold both button and sibling surface gens into window revision (just like tessera-wayland).
                let rev = self
                    .button_surface_gen
                    .wrapping_mul(31)
                    .wrapping_add(self.sibling_surface_gen)
                    .wrapping_add(if self.popup_visible { 1000 } else { 0 });
                windows.push(ObservedWindow {
                    id: wid,
                    app_id: Some("org.tessera.MockEditor".into()),
                    title: Some(format!("Mock Editor #{}", wid.0)),
                    bounds: Rect::new(if wid.0 == 201 { 800 } else { 0 }, 0, 800, 600),
                    local_size: Size { w: 800, h: 600 },
                    visible: true,
                    focused: wid == EDITOR_WIN,
                    enabled: controlled,
                    minimized: false,
                    read_only: !controlled,
                    revision: rev,
                });
            }
        }
        ObservationSnapshot {
            interaction_domain: domain,
            authority_revision: snap.revision,
            windows,
        }
    }

    fn directed_scene(&self, mapping: Option<CaptureImageMapping>) -> DirectedSceneSnapshot {
        let mut surfaces = vec![
            // Left half: interactive toolbar/content surface containing [Save] button.
            ObservedSurfaceRecord {
                surface_id: 1000,
                root_window: EDITOR_WIN,
                is_popup: false,
                output_rect: Rect::new(0, 0, 400, 600),
                local_origin: Point { x: 0, y: 0 },
                logical_size: Size { w: 400, h: 600 },
                content_generation: self.button_surface_gen,
                state_generation: 1,
                has_custom_input_region: false,
                input_region_rects: Vec::new(),
                z_order: 0,
            },
            // Right half: animated sibling surface wholly outside [Save] surface footprint.
            ObservedSurfaceRecord {
                surface_id: 1001,
                root_window: EDITOR_WIN,
                is_popup: false,
                output_rect: Rect::new(400, 0, 400, 600),
                local_origin: Point { x: 400, y: 0 },
                logical_size: Size { w: 400, h: 600 },
                content_generation: self.sibling_surface_gen,
                state_generation: 1,
                has_custom_input_region: false,
                input_region_rects: Vec::new(),
                z_order: 1,
            },
        ];
        for i in 0..self.ground_truth.workspace_apps.len() {
            surfaces.push(ObservedSurfaceRecord {
                surface_id: 3000 + i as u64,
                root_window: WindowId(200 + i as u64),
                output_rect: Rect::new(800 * i as i32, 0, 800, 600),
                logical_size: Size { w: 800, h: 600 },
                z_order: 3 + i as u32,
                ..surfaces[0].clone()
            });
        }
        if self.popup_visible {
            surfaces.push(ObservedSurfaceRecord {
                surface_id: 2000,
                root_window: EDITOR_WIN,
                is_popup: true,
                output_rect: Rect::new(20, 20, 260, 140),
                local_origin: Point { x: 20, y: 20 },
                logical_size: Size { w: 260, h: 140 },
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
            active_popup_grab: self.popup_visible.then_some(2000),
        }
    }

    /// Render the Mock Editor window at 1.5x fractional scale (1200x900 raster for 800x600 logical):
    /// - Dark gray background
    /// - Bright green `[Save]` button at logical (40..200, 40..100) -> raster (60..300, 60..150)
    /// - Bright red `[Cancel]` button at logical (220..380, 40..100) -> raster (330..570, 60..150)
    /// - Blue animated sibling panel on the right half
    fn render_mock_png(&self) -> (u32, u32, Vec<u8>) {
        let w = 1200u32;
        let h = 900u32;
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                let color: [u8; 4] =
                    if self.popup_visible && (30..420).contains(&x) && (30..240).contains(&y) {
                        [240, 200, 40, 255] // Yellow modal popup occluding [Save]
                    } else if (60..300).contains(&x) && (60..150).contains(&y) {
                        [20, 220, 40, 255] // Green [Save] button
                    } else if (330..570).contains(&x) && (60..150).contains(&y) {
                        [220, 30, 30, 255] // Red [Cancel] button
                    } else if x >= 600 {
                        // Animated sibling surface changes shade on each repaint
                        let shade = ((self.sibling_surface_gen * 37) % 180 + 40) as u8;
                        [30, 60, shade, 255]
                    } else {
                        [32, 34, 40, 255]
                    };
                rgba[idx..idx + 4].copy_from_slice(&color);
            }
        }
        (w, h, encode_rgba_png(w, h, &rgba))
    }
}

struct MockCompositorHandler {
    state: Mutex<MockCompositorState>,
    desktop: Mutex<tessera_authority::authority::DesktopLease>,
}

impl MockCompositorHandler {
    fn new() -> Self {
        Self {
            state: Mutex::new(MockCompositorState::new()),
            desktop: Default::default(),
        }
    }

    fn actor_binding(conn_id: u64, subject: Option<&str>) -> ActorBinding {
        ActorBinding {
            session: ActorSessionId(conn_id.max(1)),
            connection_id: conn_id,
            principal: subject.and_then(|s| ActorPrincipal::new(s).ok()),
        }
    }
}

impl Handler for MockCompositorHandler {
    fn desktop_generation(&self, id: u64, principal: &str) -> Option<u64> {
        let now = std::time::Instant::now();
        let lease = self.desktop.lock().unwrap();
        if lease.owner(now) != Some(&Self::actor_binding(id, Some(principal))) {
            return None;
        }
        lease.generation(now)
    }

    fn desktop_control(
        &self,
        id: u64,
        principal: &str,
        deadline: std::time::Instant,
        op: tessera_protocol::DesktopAction,
    ) -> Result<tessera_protocol::DesktopReport, String> {
        use tessera_protocol::{
            DesktopAction as Op, DesktopObservation, DesktopReport, DesktopState as State,
        };
        let actor = Self::actor_binding(id, Some(principal));
        let mut lease = self.desktop.lock().unwrap();
        let now = std::time::Instant::now();
        let mut observation = None;
        let mut actions_dispatched = 0;
        match op {
            Op::Start => lease.start_confirmed(actor, deadline, now)?,
            Op::Status => {}
            _ if lease.owner(now) != Some(&actor) => return Err("unowned".into()),
            Op::Pause => lease.pause(),
            Op::End => lease.end(),
            _ if lease.generation(now).is_none() => return Err("paused".into()),
            Op::Observe => {
                observation = Some(DesktopObservation {
                    observation_token: tessera_protocol::ObservationToken::generate()?,
                    ttl_ms: 15000,
                    windows: self.windows(),
                    workspaces: self.workspaces(),
                    outputs: vec![],
                })
            }
            Op::Act { actions, .. } => {
                assert!(actions[0].pointer_position().unwrap().x < 0);
                actions_dispatched = actions.len();
            }
        }
        Ok(DesktopReport {
            state: if lease.owner(now).is_none() {
                State::Inactive
            } else if lease.generation(now).is_none() {
                State::Paused
            } else {
                State::Active
            },
            remaining_ms: lease.remaining(now).as_millis() as u64,
            observation,
            actions_dispatched,
        })
    }

    fn capture_security_active(&self) -> bool {
        true
    }

    fn capture_output(
        &self,
        _: Option<tessera_primitives::Rect>,
    ) -> Result<tessera_ipc::CaptureOutputPayload, String> {
        let (width, height, png) = self.state.lock().unwrap().render_mock_png();
        Ok(tessera_ipc::CaptureOutputPayload { width, height, png })
    }

    fn policy_caps(&self) -> ConnectionCapabilities {
        ConnectionCapabilities {
            query: true,
            control: true,
            input: true,
            session: false,
            interaction_domain: true,
        }
    }

    fn windows(&self) -> Vec<Window> {
        let st = self.state.lock().unwrap();
        let snap = st.model.snapshot();
        snap.interaction_groups
            .iter()
            .flat_map(|g| g.windows.iter().copied())
            .map(|id| Window {
                id,
                title: Some(format!("Mock Editor #{}", id.0)),
                app_id: Some("org.tessera.MockEditor".into()),
                size: Size { w: 800, h: 600 },
                position: Point { x: 0, y: 0 },
                ..Window::default()
            })
            .collect()
    }

    fn workspaces(&self) -> WorkspaceSnapshot {
        WorkspaceModel::new().snapshot()
    }

    fn notifications(&self) -> Vec<tessera_desktop::notify::Notification> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<tessera_desktop::output::OutputInfo> {
        Vec::new()
    }

    fn journal_since(&self, _since: u64) -> tessera_protocol::journal::JournalSnapshot {
        tessera_protocol::journal::JournalSnapshot {
            entries: Vec::new(),
            oldest_seq: 0,
            latest_seq: 0,
        }
    }

    fn interaction_domains(&self) -> InteractionDomainSnapshot {
        self.state.lock().unwrap().model.snapshot()
    }

    fn command(
        &self,
        _conn_id: u64,
        _subject: Option<&str>,
        cmd: tessera_protocol::Command,
    ) -> Result<(), String> {
        if let tessera_protocol::Command::LaunchInInteractionDomain {
            interaction_domain,
            desktop_id,
            background_workspace: true,
        } = cmd
        {
            let mut st = self.state.lock().unwrap();
            let client = st.model.register_client(None);
            let window = WindowId(200 + st.ground_truth.workspace_apps.len() as u64);
            let group = st
                .model
                .create_interaction_group(client, &[window], interaction_domain)
                .map_err(|err| err.to_string())?;
            st.ground_truth.workspace_apps.push(desktop_id);
            st.change_log.record(
                interaction_domain,
                ActorChangeFact::ToplevelJoinedGroup { group, window },
            );
        }
        Ok(())
    }

    fn agent_lookup(&self, credential: &str) -> Option<AgentIdentity> {
        let st = self.state.lock().unwrap();
        let (principal, cred, ops) = st.paired_principal.as_ref()?;
        (cred == credential).then(|| AgentIdentity {
            principal: principal.clone(),
            pregranted: ops
                .iter()
                .copied()
                .filter(|op| *op != ActorCapability::ControlDesktop)
                .collect(),
            gated: ops
                .iter()
                .copied()
                .filter(|op| *op == ActorCapability::ControlDesktop)
                .collect(),
        })
    }

    fn refresh_agent_identity(&self, principal: &str) -> Result<Option<AgentIdentity>, String> {
        let st = self.state.lock().unwrap();
        let Some((p, _, ops)) = st.paired_principal.as_ref() else {
            return Ok(None);
        };
        if p.as_str() == principal {
            Ok(Some(AgentIdentity {
                principal: p.clone(),
                pregranted: ops
                    .iter()
                    .copied()
                    .filter(|op| *op != ActorCapability::ControlDesktop)
                    .collect(),
                gated: ops
                    .iter()
                    .copied()
                    .filter(|op| *op == ActorCapability::ControlDesktop)
                    .collect(),
            }))
        } else {
            Err("unknown principal".into())
        }
    }

    fn pair_agent(
        &self,
        _conn_id: u64,
        _label: Option<&str>,
        requested: &[ActorCapability],
    ) -> Result<tessera_authority::authority::PairedAgent, String> {
        let mut st = self.state.lock().unwrap();
        let principal = ActorPrincipal::new("prin_e2e_ai").unwrap();
        let credential = "cred_e2e_ai_0123456789abcdef0123456789abcdef".to_owned();
        let ops = requested.to_vec();
        st.paired_principal = Some((principal.clone(), credential.clone(), ops.clone()));
        Ok(tessera_authority::authority::PairedAgent {
            principal,
            credential,
            pregranted: ops
                .iter()
                .copied()
                .filter(|op| *op != ActorCapability::ControlDesktop)
                .collect(),
            gated: ops
                .iter()
                .copied()
                .filter(|op| *op == ActorCapability::ControlDesktop)
                .collect(),
        })
    }

    fn interaction_domain_action(
        &self,
        _conn_id: u64,
        subject: Option<&str>,
        action: InteractionDomainAction,
    ) -> Result<InteractionDomainActionResult, String> {
        let mut st = self.state.lock().unwrap();
        match action {
            InteractionDomainAction::Create {
                label,
                capabilities,
                output,
            } => {
                let bundle = st.model.create_agent_interaction_domain_for_subject(
                    label,
                    capabilities,
                    subject.map(str::to_owned),
                );
                if let Some(output) = output {
                    st.model
                        .configure_virtual_output(bundle.interaction_domain, output)
                        .map_err(|e| e.to_string())?;
                }
                Ok(InteractionDomainActionResult::Created { bundle })
            }
            InteractionDomainAction::Transact {
                expected_revision,
                mutations,
            } => {
                let receipt = st
                    .model
                    .transact(expected_revision, &mutations)
                    .map_err(|e| e.to_string())?;
                st.observations.discard_all();
                Ok(InteractionDomainActionResult::TransactionCommitted { receipt })
            }
            InteractionDomainAction::Revoke {
                interaction_domain,
                fallback,
                expected_revision,
            } => {
                if expected_revision.is_some_and(|r| r != st.model.revision()) {
                    return Err("revision conflict".into());
                }
                let receipt = st
                    .model
                    .revoke_interaction_domain(interaction_domain, fallback)
                    .map_err(|e| e.to_string())?;
                st.observations.discard_all();
                Ok(InteractionDomainActionResult::Revoked { receipt })
            }
        }
    }

    fn observe_interaction_domain(
        &self,
        conn_id: u64,
        subject: Option<&str>,
        interaction_domain: InteractionDomainId,
    ) -> Result<InteractionDomainObservation, String> {
        let mut st = self.state.lock().unwrap();
        let actor = Self::actor_binding(conn_id, subject);
        let snapshot = st.observation_snapshot(interaction_domain);
        let scene = st.directed_scene(None);
        let cursor = st
            .change_log
            .current_cursor(actor.principal.as_ref(), interaction_domain);
        st.observations
            .issue_with_scene(actor, snapshot, Some(scene), cursor, 64)
    }

    fn capture_interaction_domain(
        &self,
        conn_id: u64,
        subject: Option<&str>,
        interaction_domain: InteractionDomainId,
        region: Option<Rect>,
    ) -> Result<CaptureInteractionDomainPayload, String> {
        let mut st = self.state.lock().unwrap();
        let actor = Self::actor_binding(conn_id, subject);
        let (width, height, png) = st.render_mock_png();
        let crop_rect = region.unwrap_or_else(|| Rect::new(0, 0, 800, 600));
        let mapping = CaptureImageMapping {
            raster_width: width,
            raster_height: height,
            physical_origin: Point {
                x: (crop_rect.origin.x as f32 * 1.5).round() as i32,
                y: (crop_rect.origin.y as f32 * 1.5).round() as i32,
            },
            scale_milli: 1500,
            output_transform: 0,
        };
        let snapshot = st.observation_snapshot(interaction_domain);
        let scene = st.directed_scene(Some(mapping));
        let cursor = st
            .change_log
            .current_cursor(actor.principal.as_ref(), interaction_domain);
        let observation =
            st.observations
                .issue_with_scene(actor, snapshot, Some(scene), cursor, 64)?;
        let revision = st.model.revision();
        Ok(CaptureInteractionDomainPayload {
            capture: InteractionDomainCapture {
                interaction_domain,
                width,
                height,
                scale_milli: 1500,
                region: crop_rect,
                placements: vec![InteractionDomainWindowPlacement {
                    window: EDITOR_WIN,
                    output_rect: Rect::new(0, 0, 800, 600),
                    surface_size: Size { w: 800, h: 600 },
                }],
                observation,
                png_bytes: png.len() as u64,
                revision,
            },
            png,
        })
    }

    fn act_in_interaction_domain(
        &self,
        conn_id: u64,
        subject: Option<&str>,
        _scope_name: Option<&str>,
        scope: Scope,
        intent: ActorActionIntent,
    ) -> ActInInteractionDomainOutcome {
        let mut st = self.state.lock().unwrap();
        let actor = Self::actor_binding(conn_id, subject);
        let reserved_id = st.observations.peek_action_id(&actor, &intent.observation);
        let current = st.observation_snapshot(intent.interaction_domain);
        let current_scene = st.directed_scene(None);
        let validated = match st.observations.consume_with_scene(
            &actor,
            &intent,
            &current,
            Some(&current_scene),
            |w| scope.permits_window(w),
        ) {
            Ok(v) => v,
            Err(refusal) => {
                if let Some(id) = reserved_id {
                    st.dispositions.record_refused(
                        id,
                        actor.principal.clone(),
                        intent.interaction_domain,
                        Some(intent.target_window),
                        refusal.clone(),
                    );
                }
                return ActInInteractionDomainOutcome::Refused {
                    action_id: reserved_id,
                    refusal,
                };
            }
        };

        if let Err(refusal) = st.dispositions.mark_pending(
            validated.action_id,
            actor.principal.clone(),
            intent.interaction_domain,
            validated.window,
        ) {
            return ActInInteractionDomainOutcome::Refused {
                action_id: Some(validated.action_id),
                refusal,
            };
        }

        // Apply resolved actions directly to the Mock Window ground truth.
        for step in &validated.resolved_actions {
            match step {
                ResolvedActorAction::Synthetic(SyntheticInputAction::Click {
                    position, ..
                }) => {
                    let in_save = position.x >= SAVE_BUTTON_LOGICAL.origin.x
                        && position.y >= SAVE_BUTTON_LOGICAL.origin.y
                        && position.x < SAVE_BUTTON_LOGICAL.origin.x + SAVE_BUTTON_LOGICAL.size.w
                        && position.y < SAVE_BUTTON_LOGICAL.origin.y + SAVE_BUTTON_LOGICAL.size.h;
                    if in_save {
                        st.ground_truth.save_button_clicks.push(*position);
                    } else {
                        st.ground_truth.other_clicks.push(*position);
                    }
                }
                ResolvedActorAction::CommitText { text } => {
                    st.ground_truth.committed_texts.push(text.clone());
                }
                _ => {}
            }
        }

        let cursor = st
            .change_log
            .current_cursor(actor.principal.as_ref(), intent.interaction_domain);
        let receipt = ActorActionReceipt {
            action_id: validated.action_id,
            compositor_lifetime: validated.compositor_lifetime,
            interaction_domain: intent.interaction_domain,
            target_window: validated.window,
            authority_revision: validated.authority_revision,
            actions_applied: validated.resolved_actions.len() as u32,
            committed_mono_ms: 42,
            view_cursor: cursor,
        };
        st.dispositions.record_dispatched(receipt.clone());
        ActInInteractionDomainOutcome::Committed(receipt)
    }

    fn lookup_actor_action(
        &self,
        conn_id: u64,
        subject: Option<&str>,
        _scope_name: Option<&str>,
        scope: Scope,
        interaction_domain: InteractionDomainId,
        key: tessera_protocol::ActorActionKey,
    ) -> Result<ActionDisposition, String> {
        let st = self.state.lock().unwrap();
        let actor = Self::actor_binding(conn_id, subject);
        st.dispositions
            .lookup(
                actor.principal.as_ref(),
                interaction_domain,
                key,
                |d| scope.permits_interaction_domain(d),
                |w| scope.permits_window(w),
            )
            .map_err(str::to_owned)
    }

    fn actor_view_current(
        &self,
        principal: Option<&ActorPrincipal>,
        domain: InteractionDomainId,
        cursor: &str,
    ) -> bool {
        self.state
            .lock()
            .unwrap()
            .change_log
            .validate_cursor(principal, domain, cursor)
            .is_ok()
    }

    fn wait_for_interaction_domain_change(
        &self,
        conn_id: u64,
        subject: Option<&str>,
        _scope_name: Option<&str>,
        scope: Scope,
        interaction_domain: InteractionDomainId,
        after_cursor: String,
        predicate: ActorWaitPredicate,
        _timeout_ms: u64,
    ) -> Result<ActorWaitOutcome, String> {
        let st = self.state.lock().unwrap();
        let actor = Self::actor_binding(conn_id, subject);
        match st.change_log.check_retained(
            actor.principal.as_ref(),
            interaction_domain,
            &after_cursor,
            &predicate,
            |w| scope.permits_window(w),
        ) {
            Ok(Some((fact, view_cursor))) => Ok(ActorWaitOutcome::Matched { fact, view_cursor }),
            Ok(None) => Ok(ActorWaitOutcome::Timeout {
                view_cursor: st
                    .change_log
                    .current_cursor(actor.principal.as_ref(), interaction_domain),
            }),
            Err(reason) => Ok(ActorWaitOutcome::Gap { reason }),
        }
    }
}

// ---------------------------------------------------------------------------
// Simulated AI MCP Client Driver (Real JSON-RPC 2.0 over `tessera-mcp serve`)
// ---------------------------------------------------------------------------

struct McpAiClient {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl McpAiClient {
    fn spawn(socket: &Path, runtime_dir: &Path, data_dir: &Path, instance_id: &str) -> Self {
        Self::spawn_mode(socket, runtime_dir, data_dir, instance_id, "desktop")
    }

    fn spawn_mode(
        socket: &Path,
        runtime_dir: &Path,
        data_dir: &Path,
        instance_id: &str,
        mode: &str,
    ) -> Self {
        let bin = env!("CARGO_BIN_EXE_tessera-mcp");
        let mut child = Command::new(bin)
            .arg("serve")
            .env("TESSERA_MCP_MODE", mode)
            .env("XDG_DATA_HOME", data_dir)
            .env("TESSERA_MCP_SOCKET", socket)
            .env("XDG_RUNTIME_DIR", runtime_dir)
            .env("TESSERA_MCP_DATA_DIR", data_dir)
            .env("TESSERA_MCP_INSTANCE_ID", instance_id)
            .env("TESSERA_MCP_LABEL", "E2E ReAct AI")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn tessera-mcp serve");
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            stdin,
            stdout,
            next_id: 1,
        }
    }

    fn request(&mut self, method: &str, mut params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let obj = params.as_object_mut().expect("params must be JSON object");
        obj.insert(
            "_meta".into(),
            json!({
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientCapabilities": {}
            }),
        );
        let msg = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        });
        writeln!(self.stdin, "{msg}").expect("write mcp request");
        self.stdin.flush().expect("flush mcp request");
        let mut line = String::new();
        let n = self.stdout.read_line(&mut line).expect("read mcp response");
        assert!(n > 0, "tessera-mcp closed stdout unexpectedly");
        let resp: Value = serde_json::from_str(&line).expect("parse mcp json-rpc");
        assert_eq!(resp["id"], json!(id));
        resp
    }

    fn call_tool(&mut self, name: &str, arguments: Value) -> Value {
        self.request(
            "tools/call",
            json!({
                "name": name,
                "arguments": arguments
            }),
        )
    }

    fn kill_hard(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for McpAiClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Parse the JSON text payload from an MCP `tools/call` response.
fn tool_json(resp: &Value) -> Value {
    assert!(
        resp.get("error").is_none(),
        "unexpected JSON-RPC error: {resp}"
    );
    let content = resp["result"]["content"]
        .as_array()
        .expect("result.content array");
    let text = content
        .iter()
        .find(|item| item["type"] == "text")
        .and_then(|item| item["text"].as_str())
        .expect("text content item");
    serde_json::from_str(text).expect("tool JSON text")
}

/// Vision step: locate the center pixel of the bright green `[Save]` button
/// directly from the base64 PNG image attached in MCP `tools/call` output.
fn ai_vision_find_green_save_button(resp: &Value) -> (i32, i32) {
    let content = resp["result"]["content"].as_array().unwrap();
    let img_b64 = content
        .iter()
        .find(|item| item["type"] == "image")
        .and_then(|item| item["data"].as_str())
        .expect("MCP image attachment must be present");
    let png_bytes = decode_base64(img_b64);
    let (w, h, rgba) = decode_uncompressed_rgba_png(&png_bytes);
    let (mut sum_x, mut sum_y, mut count) = (0u64, 0u64, 0u64);
    for y in 0..h {
        for x in 0..w {
            let idx = ((y * w + x) * 4) as usize;
            let (r, g, b) = (rgba[idx], rgba[idx + 1], rgba[idx + 2]);
            if g > 180 && r < 60 && b < 80 {
                sum_x += u64::from(x);
                sum_y += u64::from(y);
                count += 1;
            }
        }
    }
    assert!(count > 100, "AI vision failed to find green [Save] button");
    ((sum_x / count) as i32, (sum_y / count) as i32)
}

#[test]
fn e2e_ai_mcp_react_vision_occlusion_chinese_text_and_crash_recovery() {
    let uniq = format!(
        "tessera-e2e-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let root = std::env::temp_dir().join(uniq);
    let runtime_dir = root.join("run");
    let data_dir = root.join("data");
    std::fs::create_dir_all(&runtime_dir).unwrap();
    std::fs::create_dir_all(&data_dir).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&runtime_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::set_permissions(&data_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let socket = runtime_dir.join("tessera.sock");

    let handler = Arc::new(MockCompositorHandler::new());
    let _server = Server::start(&socket, Arc::clone(&handler)).expect("start mock IPC server");

    let mut ai = McpAiClient::spawn(&socket, &runtime_dir, &data_dir, "e2e-agent-1");

    // 1. Discovery & tool catalog (v40 clean break)
    let disc = ai.request("server/discover", json!({}));
    assert_eq!(disc["result"]["supportedVersions"], json!(["2026-07-28"]));

    let list = ai.request("tools/list", json!({}));
    let names: BTreeSet<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(names.contains("interaction_domain_act"));
    assert!(names.contains("interaction_domain_lookup"));
    assert!(names.contains("interaction_domain_wait"));
    assert!(
        !names.contains("interaction_domain_input"),
        "retired tool must not be advertised"
    );

    // Calling the retired tool name must fail immediately before any mutation.
    let retired = ai.call_tool("interaction_domain_input", json!({}));
    assert!(
        retired.get("error").is_some() || retired["result"]["isError"] == json!(true),
        "retired interaction_domain_input must fail: {retired}"
    );

    // 2. Ensure Agent Interaction Domain & delegate with expected_members (ADR-0299)
    let ensured = tool_json(&ai.call_tool("interaction_domain_ensure", json!({})));
    let domain_id = InteractionDomainId(ensured["interaction_domain_id"].as_u64().unwrap());

    let preview = tool_json(&ai.call_tool(
        "interaction_domain_preview_transfer",
        json!({"window_id": EDITOR_WIN.0}),
    ));
    let transfer = &preview["transfer"];
    assert_eq!(
        transfer["expected_members"],
        json!([EDITOR_WIN.0, EDITOR_SIBLING_WIN.0])
    );
    assert_eq!(transfer["target"], "agent");
    for (field, value) in [
        ("expected_members", json!([EDITOR_WIN.0])),
        ("expected_members", json!([EDITOR_WIN.0, EDITOR_WIN.0])),
        ("expected_revision", json!(0)),
    ] {
        let mut stale = transfer.clone();
        stale[field] = value;
        let rejected = ai.call_tool("interaction_domain_transfer_window", stale);
        assert_eq!(rejected["result"]["isError"], true, "{rejected}");
    }
    let ok_transfer =
        tool_json(&ai.call_tool("interaction_domain_transfer_window", transfer.clone()));
    assert_eq!(ok_transfer["status"], "committed");

    // 3. ReAct Loop #1: Capture -> Vision locates green [Save] -> Sibling repaints -> Click succeeds!
    let cap1_resp = ai.call_tool("interaction_domain_capture", json!({}));
    let cap1 = tool_json(&cap1_resp);
    let token1 = cap1["observation_token"].as_str().unwrap().to_owned();
    let action_id_1 = cap1["action_id"].as_u64().unwrap();
    let (save_px, save_py) = ai_vision_find_green_save_button(&cap1_resp);
    assert!((60..300).contains(&save_px) && (60..150).contains(&save_py));

    // Simulate unrelated sibling surface repainting while AI is "thinking".
    handler.state.lock().unwrap().sibling_surface_gen += 1;

    let act1 = tool_json(&ai.call_tool(
        "interaction_domain_act",
        json!({
            "target_window_id": EDITOR_WIN.0,
            "observation_token": token1,
            "coordinate_space": "capture_pixel",
            "actions": [
                {"type": "click", "x": save_px, "y": save_py, "button": "left"}
            ]
        }),
    ));
    assert_eq!(act1["disposition"], "dispatched");
    assert_eq!(act1["application_confirmed"], false);
    assert_eq!(act1["receipt"]["action_id"], action_id_1);
    assert!(
        act1.get("verified").is_none(),
        "ambiguous verified flag must be gone"
    );
    {
        let st = handler.state.lock().unwrap();
        assert_eq!(st.ground_truth.save_button_clicks.len(), 1);
        assert_eq!(st.ground_truth.other_clicks.len(), 0);
    }

    // 4. ReAct Loop #2: Popup occludes [Save] during thinking -> Refused -> Wait catches dialog!
    let cap2_resp = ai.call_tool("interaction_domain_capture", json!({}));
    let cap2 = tool_json(&cap2_resp);
    let token2 = cap2["observation_token"].as_str().unwrap().to_owned();
    let cursor2 = cap2["view_cursor"].as_str().unwrap().to_owned();
    let (save_px2, save_py2) = ai_vision_find_green_save_button(&cap2_resp);

    // Modal popup appears over [Save] AND joins the group BEFORE wait is called.
    let group_id = {
        let mut st = handler.state.lock().unwrap();
        st.popup_visible = true;
        let gid = st
            .model
            .interaction_group_for_window(EDITOR_WIN)
            .unwrap()
            .id;
        st.change_log.record(
            domain_id,
            ActorChangeFact::ToplevelJoinedGroup {
                group: gid,
                window: SAVE_DIALOG_WIN,
            },
        );
        gid
    };

    let act2 = tool_json(&ai.call_tool(
        "interaction_domain_act",
        json!({
            "target_window_id": EDITOR_WIN.0,
            "observation_token": token2,
            "coordinate_space": "capture_pixel",
            "actions": [
                {"type": "click", "x": save_px2, "y": save_py2, "button": "left"}
            ]
        }),
    ));
    assert_eq!(act2["disposition"], "refused");
    assert_eq!(act2["refusal"]["reason"], "occluded_or_popup_changed");
    assert_eq!(
        handler
            .state
            .lock()
            .unwrap()
            .ground_truth
            .save_button_clicks
            .len(),
        1,
        "stale click occluded by popup must produce ZERO deliveries"
    );

    // Wait after cursor2 immediately returns the dialog fact recorded before wait().
    let waited = tool_json(&ai.call_tool(
        "interaction_domain_wait",
        json!({
            "after_cursor": cursor2,
            "timeout_ms": 500,
            "predicate": {
                "type": "toplevel_joined_group",
                "group_id": group_id.0
            }
        }),
    ));
    assert_eq!(waited["outcome"]["status"], "matched");
    assert_eq!(waited["outcome"]["fact"]["window"], SAVE_DIALOG_WIN.0);

    // 5. Chinese text commit via text-input-v3 (Stage 4)
    handler.state.lock().unwrap().popup_visible = false;
    let obs3 = tool_json(&ai.call_tool("interaction_domain_observe", json!({})));
    let token3 = obs3["observation_token"].as_str().unwrap().to_owned();
    let act3 = tool_json(&ai.call_tool(
        "interaction_domain_act",
        json!({
            "target_window_id": EDITOR_WIN.0,
            "observation_token": token3,
            "coordinate_space": "window_local",
            "actions": [
                {"type": "commit_text", "text": "你好 Tessera"}
            ]
        }),
    ));
    assert_eq!(act3["disposition"], "dispatched");
    assert_eq!(
        handler.state.lock().unwrap().ground_truth.committed_texts,
        vec!["你好 Tessera"]
    );

    // 6. Crash/restart recovery: hard-kill `tessera-mcp`, respawn with same instance id,
    //    and recover action_id_1 via `interaction_domain_lookup`!
    ai.kill_hard();
    let mut ai_reconnected = McpAiClient::spawn(&socket, &runtime_dir, &data_dir, "e2e-agent-1");
    let wrong_lifetime = if cap1["compositor_lifetime"] == "1" {
        "2"
    } else {
        "1"
    };
    let missing = tool_json(&ai_reconnected.call_tool(
        "interaction_domain_lookup",
        json!({"action_id": action_id_1, "compositor_lifetime": wrong_lifetime}),
    ));
    assert_eq!(missing["disposition"]["status"], "unknown");
    let lookup = tool_json(&ai_reconnected.call_tool(
        "interaction_domain_lookup",
        json!({ "action_id": action_id_1, "compositor_lifetime": cap1["compositor_lifetime"] }),
    ));
    assert_eq!(lookup["disposition"]["status"], "dispatched");
    assert_eq!(lookup["disposition"]["receipt"]["action_id"], action_id_1);

    // 7. Clean reset returns windows to Human Interaction Domain.
    let reset = tool_json(&ai_reconnected.call_tool("interaction_domain_reset", json!({})));
    assert_eq!(reset["status"], "revoked");
    assert_eq!(
        handler
            .state
            .lock()
            .unwrap()
            .model
            .interaction_group_for_window(EDITOR_WIN)
            .unwrap()
            .control_interaction_domain,
        HUMAN_INTERACTION_DOMAIN
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn private_workspace_launch_events_and_targeted_input() {
    let root = std::env::temp_dir().join(format!(
        "tessera-ws-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let data = root.join("data");
    let apps = data.join("applications");
    std::fs::create_dir_all(&apps).unwrap();
    let socket = root.join("tessera.sock");
    let handler = Arc::new(MockCompositorHandler::new());
    let _server = Server::start(&socket, Arc::clone(&handler)).unwrap();
    let mut ai = McpAiClient::spawn_mode(&socket, &root, &data, "private", "workspace");
    let list = ai.request("tools/list", json!({}));
    let tools = list["result"]["tools"].as_array().unwrap();
    for forbidden in [
        "launch_app",
        "switch_workspace_to",
        "focus_window",
        "interaction_domain_transfer_window",
        "desktop_snapshot",
        "desktop_control",
        "desktop_act",
        "desktop_capture",
        "desktop_observe",
    ] {
        assert!(!tools.iter().any(|t| t["name"] == forbidden));
        let response = ai.call_tool(forbidden, json!({}));
        assert!(response.get("error").is_some() || response["result"]["isError"] == true);
    }
    tool_json(&ai.call_tool("interaction_domain_ensure", json!({})));
    for state in ["paused", "active"] {
        let response =
            tool_json(&ai.call_tool("interaction_domain_set_state", json!({"state": state})));
        assert_eq!(response["state"], state);
    }
    // Use the actual paired credential independently of MCP tool filtering.
    let (_, credential, ops) = handler
        .state
        .lock()
        .unwrap()
        .paired_principal
        .clone()
        .unwrap();
    assert!(ops.contains(&ActorCapability::ObserveOwnInteractionDomains));
    assert!(!ops.contains(&ActorCapability::ObserveInteractionDomains));
    assert!(ops.contains(&ActorCapability::SetInteractionDomainState));
    assert!(!ops.contains(&ActorCapability::TransactInteractionDomain));
    let mut native = tessera_ipc::Client::connect_agent_with_timeout(
        &socket,
        ConnectionCapabilities {
            query: true,
            control: false,
            input: false,
            session: false,
            interaction_domain: true,
        },
        None,
        tessera_protocol::AgentHello {
            label: None,
            requested: vec![ActorCapability::TransactInteractionDomain],
            credential: Some(credential),
        },
        std::time::Duration::from_secs(3),
    )
    .unwrap();
    let before = native.interaction_domains().unwrap();
    // The human editor group exists, but no ID or client metadata from it
    // may appear in either form of workspace query.
    assert_eq!(
        native.observe().unwrap().interaction_domains.as_ref(),
        Some(&before)
    );
    assert_eq!(before.interaction_domains.len(), 1);
    assert!(before.interaction_groups.is_empty());
    assert!(before.clients.is_empty());
    assert_eq!(before.principals.len(), 1);
    assert!(
        before
            .seats
            .iter()
            .all(|seat| seat.interaction_domain != HUMAN_INTERACTION_DOMAIN)
    );
    let domain = before
        .interaction_domains
        .iter()
        .find(|d| d.id != HUMAN_INTERACTION_DOMAIN)
        .unwrap()
        .id;
    let error = native
        .interaction_domain_action(InteractionDomainAction::Transact {
            expected_revision: Some(before.revision),
            mutations: vec![
                tessera_authority::interaction_domain::InteractionDomainMutation::SetState {
                    interaction_domain: domain,
                    state: tessera_authority::interaction_domain::InteractionDomainState::Paused,
                },
                tessera_authority::interaction_domain::InteractionDomainMutation::ConfigureOutput {
                    interaction_domain: domain,
                    output: tessera_authority::interaction_domain::VirtualOutput {
                        width: 800,
                        height: 600,
                        scale_milli: 1000,
                        refresh_mhz: 60000,
                    },
                },
            ],
        })
        .unwrap_err();
    assert!(error.to_string().contains("out of scope"), "{error}");
    assert_eq!(
        native.interaction_domains().unwrap().revision,
        before.revision
    );
    drop(native);
    for (idx, app) in ["TestWorkspaceEditor", "TestWorkspaceViewer"]
        .iter()
        .enumerate()
    {
        std::fs::write(
            apps.join(format!("{app}.desktop")),
            format!("[Desktop Entry]\nType=Application\nName={app}\nExec=/bin/true\n"),
        )
        .unwrap();
        let catalog = tool_json(&ai.call_tool("apps_list", json!({"query": app})));
        let before = tool_json(&ai.call_tool("interaction_domain_observe", json!({})));
        let launched = tool_json(&ai.call_tool(
            "interaction_domain_launch_app",
            json!({"desktop_id": catalog["apps"][0]["desktop_id"]}),
        ));
        assert_eq!(launched["status"], "queued");
        let event = tool_json(&ai.call_tool(
            "interaction_domain_wait",
            json!({
                "after_cursor": before["view_cursor"], "timeout_ms": 500,
                "predicate": {"type": "window_opened"}
            }),
        ));
        assert_eq!(event["outcome"]["fact"]["window"], 200 + idx);
    }
    let observed = tool_json(&ai.call_tool("interaction_domain_observe", json!({})));
    assert_eq!(observed["windows"].as_array().unwrap().len(), 2);
    let result = tool_json(&ai.call_tool(
        "interaction_domain_act",
        json!({
            "target_window_id": 201, "coordinate_space":"workspace_local",
            "observation_token":observed["observation_token"],
            "actions":[{"type":"click","button":"left","x":870,"y":60}]
        }),
    ));
    assert_eq!(result["disposition"], "dispatched");
    assert_eq!(
        handler
            .state
            .lock()
            .unwrap()
            .ground_truth
            .save_button_clicks,
        [Point { x: 70, y: 60 }]
    );
    drop(ai);
    let mut window = McpAiClient::spawn_mode(&socket, &root, &data, "private", "window:101");
    let list = window.request("tools/list", json!({}));
    let tools = list["result"]["tools"].as_array().unwrap();
    assert!(
        !tools
            .iter()
            .any(|t| t["name"] == "apps_list" || t["name"] == "interaction_domain_launch_app")
    );
    let rejected = window.call_tool(
        "interaction_domain_preview_transfer",
        json!({"window_id":102}),
    );
    assert!(rejected.get("error").is_some() || rejected["result"]["isError"] == true);
    drop(window);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn desktop_lease_authorizes_pixels_only_between_start_and_pause() {
    let root = std::env::temp_dir().join(format!(
        "tessera-desktop-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let data = root.join("data");
    std::fs::create_dir_all(&data).unwrap();
    let socket = root.join("tessera.sock");
    let handler = Arc::new(MockCompositorHandler::new());
    let _server = Server::start(&socket, handler).unwrap();
    let mut ai = McpAiClient::spawn(&socket, &root, &data, "desktop-lease");
    let list = ai.request("tools/list", json!({}));
    for name in [
        "desktop_control",
        "desktop_capture",
        "desktop_observe",
        "desktop_act",
    ] {
        assert!(
            list["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["name"] == name),
            "{name}"
        );
    }
    let control = |ai: &mut McpAiClient, action: &str| {
        tool_json(&ai.call_tool("desktop_control", json!({"action":action})))["state"].clone()
    };
    assert_eq!(control(&mut ai, "status"), "inactive");
    assert_eq!(
        ai.call_tool("desktop_capture", json!({}))["result"]["isError"],
        true
    );
    assert_eq!(control(&mut ai, "start"), "active");
    let capture = tool_json(&ai.call_tool("desktop_capture", json!({})));
    assert_eq!(capture["image_attached"], true);
    let desktop_path = std::path::Path::new(capture["image_path"].as_str().unwrap());
    assert!(desktop_path.exists());
    let view = tool_json(&ai.call_tool("desktop_observe", json!({})));
    let args = json!({"target_window_id":1,"coordinate_space":"desktop_global","observation_token":view["observation"]["observation_token"],"actions":[{"type":"pointer_move","x":-1,"y":50}]});
    assert_eq!(
        tool_json(&ai.call_tool("desktop_act", args.clone()))["actions_dispatched"],
        1
    );
    assert_eq!(control(&mut ai, "pause"), "paused");
    assert!(!desktop_path.exists());
    assert_eq!(
        ai.call_tool("desktop_capture", json!({}))["result"]["isError"],
        true
    );
    assert_eq!(ai.call_tool("desktop_act", args)["result"]["isError"], true);
    assert_eq!(control(&mut ai, "resume"), "active");
    tool_json(&ai.call_tool("desktop_capture", json!({})));
    assert!(desktop_path.exists());
    assert_eq!(control(&mut ai, "end"), "inactive");
    assert!(!desktop_path.exists());
    drop(ai);
    std::fs::remove_dir_all(root).unwrap();
}
