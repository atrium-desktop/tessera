use super::*;
use tessera_composite::presentation::AuxPlaneFacts;
use tessera_composite::presentation::OverlayPlan;
use tessera_composite::presentation::OverlaySceneFacts;
use tessera_composite::presentation::logical_rect_to_physical;
use tessera_composite::presentation::{OverlaySurfaceFacts, UnderlayPlaneFacts};

// Direct-scanout policy — scene eligibility, candidate evaluation,
// plane-ownership state, and rejection telemetry — is a pure evaluation
// owned by `tessera-composite` (api tier). This module keeps only the
// composition-root observation: gathering the semantic scene facts from the
// server, shell, and host and handing them to the evaluators.
pub(super) use tessera_composite::presentation::{
    PrimaryPlanePlan, ScanoutRejectReason, ScanoutTelemetry, SceneBlocker,
};

/// The damage pass already resolved visibility and occlusion. Keep window
/// ownership and logical bounding rects for SHM surfaces and move the DMA-BUF
/// descriptors into planning. These facts expire at the next protocol dispatch.
pub(super) struct PlaneSurfaces {
    /// Last painted client surface across both backing types, when known.
    pub(super) top_surface: Option<usize>,
    shm_windows: Vec<Option<tessera_primitives::WindowId>>,
    shm_rects: Vec<tessera_primitives::Rect>,
    dmabuf: Vec<tessera_primitives::SurfaceDmabuf>,
    toplevel_dmabuf_count: usize,
}

impl From<tessera_wayland::DesktopFrameSets<'_>> for PlaneSurfaces {
    fn from(sets: tessera_wayland::DesktopFrameSets<'_>) -> Self {
        let shm_windows = sets.shm.iter().map(|frame| frame.window).collect();
        let shm_rects = sets
            .shm
            .iter()
            .map(|frame| {
                tessera_composite::presentation::SurfacePlacement::resolve(
                    &frame.geometry,
                    frame.width,
                    frame.height,
                )
                .rect()
            })
            .collect();
        Self {
            top_surface: None,
            shm_windows,
            shm_rects,
            dmabuf: sets.dmabuf,
            toplevel_dmabuf_count: sets.toplevel_dmabuf_count,
        }
    }
}

/// Client planes observed once per scene. The shell panel belongs to the
/// primary output, whereas client surfaces may cross an output boundary.
struct ClientOverlays {
    rects: Vec<(usize, tessera_primitives::Rect)>,
    panel: Option<tessera_primitives::Rect>,
}

impl ClientOverlays {
    // Direct scanout and RGB root promotion still require a clear output.
    // Only a proven video child may share Primary with a disjoint shell panel.
    fn count(
        &self,
        output: tessera_primitives::Rect,
        primary: bool,
        video: Option<tessera_primitives::Rect>,
    ) -> usize {
        let panel_blocks = primary
            && self.panel.is_some_and(|bounds| {
                video.is_none_or(|target| bounds.intersect(target).is_some())
            });
        self.rects
            .iter()
            .filter(|(_, rect)| rect.intersect(output).is_some())
            .count()
            + usize::from(panel_blocks)
    }
}

/// The output-layer plans evaluated for one frame.
///
/// Every physical non-mirror output is evaluated independently:
/// - `direct_targets` holds every output that qualifies for direct primary
///   scanout (single-monitor, all-fullscreen multi-monitor, or mixed
///   multi-monitor where one output scans out directly while peers composite
///   or offload overlays/underlays).
/// - `overlays` and `underlays` are evaluated for outputs NOT in
///   `direct_targets` (ADR-0235, ADR-0237, ADR-0277, ADR-0291).
pub(super) struct OutputLayerPlans {
    pub(super) blocker: Option<SceneBlocker>,
    pub(super) primary: PrimaryPlanePlan,
    /// Per-output direct primary scanout plans accepted on this frame.
    pub(super) direct_targets: Vec<(String, PrimaryPlanePlan)>,
    /// Per-output overlay audits evaluated for non-direct outputs (ADR-0291).
    pub(super) overlays: Vec<OverlayAudit>,
    /// Per-output video underlay audits evaluated for non-direct outputs not
    /// already assigned an accepted overlay above Primary (ADR-0277, ADR-0291).
    pub(super) underlays: Vec<UnderlayAudit>,
}

pub(super) struct OverlayAudit {
    pub(super) plan: OverlayPlan,
    /// Connector whose CRTC would own the overlay plane.
    pub(super) output: Option<String>,
    /// Physical destination rectangle in output-local coordinates.
    pub(super) target: tessera_primitives::Rect,
}

pub(super) struct UnderlayAudit {
    pub(super) plan: tessera_composite::presentation::UnderlayPlan,
    /// Connector whose CRTC would own the underlay plane.
    pub(super) output: Option<String>,
    /// Physical destination rectangle in output-local coordinates.
    pub(super) target: tessera_primitives::Rect,
}

impl CompositorRuntime<'_> {
    /// Evaluate the physical output as a primary-plane scene.  This is based
    /// exclusively on actual surface geometry/coverage and current visible
    /// compositor output; xdg fullscreen state is intentionally irrelevant.
    pub(super) fn plan_output_layers(
        &mut self,
        sets: PlaneSurfaces,
        physical_size: (u32, u32),
        logical_size: (u32, u32),
        cursor_hidden: bool,
        client_cursor_on_hw_plane: bool,
        frame_capture_pending: bool,
    ) -> OutputLayerPlans {
        if tessera_telemetry::is_enabled(tessera_telemetry::Facet::APP_FRAME)
            && !self.server.session_locked()
        {
            let now = tessera_wayland::monotonic_ns() / 1_000;
            for (slot, frame) in sets.dmabuf.iter().enumerate() {
                if let Some(window) = frame.window {
                    tessera_telemetry::record(tessera_telemetry::FlightEvent::dmabuf_input(
                        now,
                        window.0,
                        frame.modifier,
                        slot as u64,
                        frame.drm_format,
                        slot < sets.toplevel_dmabuf_count,
                    ));
                }
            }
        }
        if !self.bypass.presentation_policy.allows_direct_scanout() {
            let primary = tessera_composite::presentation::plan_scanout(
                tessera_composite::presentation::ScanoutSceneFacts::default(),
                physical_size,
                logical_size,
                None,
                false,
            );
            return OutputLayerPlans {
                blocker: None,
                primary,
                direct_targets: Vec::new(),
                overlays: Vec::new(),
                underlays: Vec::new(),
            };
        }
        let shell = self
            .shell
            .composition_requirements(self.input_acc.display_size);
        let windows = &self.windows.windows;
        let mirror_present = self
            .server
            .output_infos()
            .iter()
            .any(|output| output.role.is_mirror());
        let blockers = tessera_composite::presentation::OutputSceneBlockers {
            session_locked: self.server.session_locked(),
            capture_pending: frame_capture_pending,
            aperture_freeze: self.capture.aperture_freeze.armed,
            transition_pending: self.server.transitions_pending()
                || self.server.show_desktop_in_effect(),
            vista_active: self.shell.vista_reveal().is_some(),
            reel_active: self.shell.reel_active(),
            mirror_present,
            workspace_glow_active: self.workspace_glow.is_visible(),
            ink_active: self.shell.ink_active(),
        };
        let blocker = blockers.first();
        let mut client_overlays = ClientOverlays {
            rects: Vec::new(),
            panel: self.server.shell_panel_paint_bounds(),
        };
        for frame in &self
            .server
            .overlay_frames_with_cursor(!client_cursor_on_hw_plane)
        {
            client_overlays.rects.push((
                frame.id,
                tessera_composite::presentation::SurfacePlacement::resolve(
                    &frame.geometry,
                    frame.width,
                    frame.height,
                )
                .rect(),
            ));
        }
        for frame in &self
            .server
            .overlay_dmabuf_frames_with_cursor(!client_cursor_on_hw_plane)
        {
            client_overlays.rects.push((
                frame.id,
                tessera_composite::presentation::SurfacePlacement::resolve(
                    &frame.geometry,
                    frame.width,
                    frame.height,
                )
                .rect(),
            ));
        }
        let dmabuf_rects: Vec<tessera_primitives::Rect> = sets
            .dmabuf
            .iter()
            .map(|frame| {
                tessera_composite::presentation::SurfacePlacement::resolve(
                    &frame.geometry,
                    frame.width,
                    frame.height,
                )
                .rect()
            })
            .collect();
        let outputs = self.server.output_infos();
        let physical_outputs: Vec<_> = outputs
            .iter()
            .filter(|output| output.kind.is_physical() && !output.role.is_mirror())
            .collect();
        let primary_connector = physical_outputs
            .first()
            .map(|output| output.connector.as_str());
        let mut primary: Option<PrimaryPlanePlan> = None;
        let mut direct_targets = Vec::new();
        for output in &physical_outputs {
            let output_rect = output.geometry.logical_rect();
            let is_primary = primary_connector == Some(output.connector.as_str());
            let shm_count = sets
                .shm_rects
                .iter()
                .filter(|rect| rect.intersect(output_rect).is_some())
                .count();
            let mut dmabuf_count = 0usize;
            let mut toplevel_count = 0usize;
            let mut only_toplevel_idx: Option<usize> = None;
            for (idx, rect) in dmabuf_rects.iter().enumerate() {
                if rect.intersect(output_rect).is_some() {
                    dmabuf_count += 1;
                    if idx < sets.toplevel_dmabuf_count {
                        toplevel_count += 1;
                        only_toplevel_idx = Some(idx);
                    }
                }
            }
            let client_overlay_count = client_overlays.count(output_rect, is_primary, None);
            let out_scale = output.geometry.scale.as_f32().max(0.01);
            let software_cursor_visible =
                self.software_cursor_intersects(cursor_hidden, out_scale, output_rect);
            let candidate_matches_scene = dmabuf_count == 1 && toplevel_count == 1;
            let mut candidate = candidate_matches_scene
                .then_some(only_toplevel_idx)
                .flatten()
                .map(|idx| sets.dmabuf[idx].clone());
            if let Some(candidate) = candidate.as_mut() {
                candidate.geometry.position.x = candidate
                    .geometry
                    .position
                    .x
                    .saturating_sub(output.geometry.logical_origin.x);
                candidate.geometry.position.y = candidate
                    .geometry
                    .position
                    .y
                    .saturating_sub(output.geometry.logical_origin.y);
            }
            let scanout_physical = (
                output.geometry.mode.width.max(1) as u32,
                output.geometry.mode.height.max(1) as u32,
            );
            let scanout_logical = (
                output.geometry.logical_size().w.max(1) as u32,
                output.geometry.logical_size().h.max(1) as u32,
            );
            let plane_supported = candidate.as_ref().is_some_and(|candidate| {
                self.host.supports_scanout_on(
                    &output.connector,
                    candidate.drm_format,
                    candidate.modifier,
                    candidate.yuv_color,
                )
            });
            let output_pipeline = self.host.output_color_pipeline(&output.connector);
            let kms_rejected = candidate.as_ref().is_some_and(|candidate| {
                self.bypass.proof_cache.is_rejected(
                    &tessera_composite::presentation::PlaneProofKey::Direct(
                        tessera_composite::presentation::DirectScanoutProofKey::new(
                            &output.connector,
                            candidate,
                            output.geometry.transform,
                            output_pipeline,
                        ),
                    ),
                )
            });
            let facts = tessera_composite::presentation::ScanoutSceneFacts {
                blocker: blocker.or_else(|| {
                    candidate
                        .as_ref()
                        .and_then(|frame| acquire_blocker(frame.acquire_fence))
                }),
                shell_visible_pixels: is_primary && shell.visible_pixels,
                shell_blocker: is_primary.then_some(shell.blocker).flatten(),
                client_overlay_count,
                software_cursor_visible,
                shm_surface_count: shm_count,
                dmabuf_surface_count: dmabuf_count,
                toplevel_dmabuf_count: toplevel_count,
                candidate_matches_scene,
                output_transform: output.geometry.transform,
                output_pipeline,
            };
            let plan = if kms_rejected {
                PrimaryPlanePlan::kms_rejected()
            } else {
                tessera_composite::presentation::plan_scanout(
                    facts,
                    scanout_physical,
                    scanout_logical,
                    candidate,
                    plane_supported,
                )
            };
            if plan.direct_candidate().is_some() {
                direct_targets.push((output.connector.clone(), plan));
            } else if primary.is_none() {
                primary = Some(plan);
            }
        }
        let primary = primary.unwrap_or_else(|| {
            tessera_composite::presentation::plan_scanout(
                tessera_composite::presentation::ScanoutSceneFacts {
                    blocker,
                    ..Default::default()
                },
                physical_size,
                logical_size,
                None,
                false,
            )
        });
        let direct_output_set: std::collections::BTreeSet<String> = direct_targets
            .iter()
            .map(|(connector, _)| connector.clone())
            .collect();
        let has_non_direct_output = physical_outputs
            .iter()
            .any(|output| !direct_output_set.contains(&output.connector));

        let overlays = if has_non_direct_output && self.bypass.presentation_policy.allows_overlay()
        {
            self.plan_overlay_layers(
                blocker,
                &sets,
                windows,
                cursor_hidden,
                &client_overlays,
                &direct_output_set,
            )
        } else {
            Vec::new()
        };
        let mut excluded_underlay_outputs = direct_output_set;
        for audit in &overlays {
            if audit.plan.rejection().is_none()
                && let Some(output) = audit.output.clone()
            {
                excluded_underlay_outputs.insert(output);
            }
        }
        let underlays = if has_non_direct_output
            && self.bypass.presentation_policy.allows_underlay()
            && !blockers.mirror_present
        {
            let mut tracker = std::mem::take(&mut self.bypass.underlay_activity);
            let result = self.plan_underlay_layers(
                &mut tracker,
                blocker,
                &sets,
                windows,
                &excluded_underlay_outputs,
            );
            self.bypass.underlay_activity = tracker;
            result
        } else {
            self.bypass.underlay_activity.clear();
            Vec::new()
        };
        OutputLayerPlans {
            blocker,
            primary,
            direct_targets,
            overlays,
            underlays,
        }
    }

    // Both auxiliary roles omit pixels from Primary. Match the renderer's
    // capture coordinates even on a heterogeneous output layout.
    fn output_backdrop(
        &self,
        info: &tessera_desktop::output::OutputInfo,
    ) -> Option<backdrop::BackdropPlan> {
        if !self.shell.design().material.samples_backdrop() {
            return None;
        }
        let mode = info.geometry.mode;
        backdrop::plan_desktop(
            &self.shell,
            self.server,
            info.geometry.scale.as_f32().max(0.01),
            (mode.width.max(1) as u32, mode.height.max(1) as u32),
        )
    }

    /// Evaluate visible opaque dma-buf surfaces for per-output KMS underlay
    /// offload with Primary hole-punching (ADR-0277, ADR-0291, `[INV-ARCH-172]`).
    fn plan_underlay_layers(
        &self,
        underlay_activity: &mut tessera_composite::presentation::UnderlayActivityTracker,
        blocker: Option<SceneBlocker>,
        sets: &PlaneSurfaces,
        windows: &[tessera_desktop::window::Window],
        excluded_outputs: &std::collections::BTreeSet<String>,
    ) -> Vec<UnderlayAudit> {
        // Fixed-z hardware cannot put a plane below Primary. Avoid building
        // the blur plan and tracking video cadence on those outputs.
        if sets.dmabuf.is_empty()
            || !self
                .host
                .aux_planes()
                .any(|plane| plane.supports_underlay() && !excluded_outputs.contains(plane.output))
        {
            underlay_activity.clear();
            return Vec::new();
        }
        let live_ids: Vec<usize> = sets.dmabuf.iter().map(|frame| frame.id).collect();
        underlay_activity.retain_surfaces(&live_ids);
        let outputs = self.server.output_infos();
        let primary_output = outputs
            .iter()
            .find(|info| info.kind.is_physical() && !info.role.is_mirror());
        let primary_backdrop_plan = primary_output.and_then(|info| self.output_backdrop(info));
        let now = std::time::Instant::now();
        let mut audits = std::collections::BTreeMap::new();
        let mut assigned_outputs = excluded_outputs.clone();

        // Walk windows topmost-first so the most prominent active video wins
        // on each physical output independently.
        for window in windows.iter().rev() {
            for frame in sets.dmabuf.iter().filter(|f| f.window == Some(window.id)) {
                let placement = tessera_composite::presentation::SurfacePlacement::resolve(
                    &frame.geometry,
                    frame.width,
                    frame.height,
                );
                let target = placement.rect();
                if target.size.w <= 0 || target.size.h <= 0 {
                    continue;
                }
                let Some(output_info) = outputs.iter().find(|info| {
                    info.kind.is_physical()
                        && !info.role.is_mirror()
                        && !assigned_outputs.contains(&info.connector)
                        && {
                            let rect = info.geometry.logical_rect();
                            target.origin.x >= rect.origin.x
                                && target.origin.y >= rect.origin.y
                                && target.origin.x.saturating_add(target.size.w)
                                    <= rect.origin.x.saturating_add(rect.size.w)
                                && target.origin.y.saturating_add(target.size.h)
                                    <= rect.origin.y.saturating_add(rect.size.h)
                        }
                }) else {
                    continue;
                };
                let output_rect = output_info.geometry.logical_rect();
                let output_transformed =
                    output_info.geometry.transform != tessera_primitives::Transform::Normal;
                let source = frame.geometry.scanout_source(frame.width, frame.height);
                let opaque = tessera_desktop::presentation::SurfacePresentation::from_dmabuf(frame)
                    .is_opaque();
                let video_active = underlay_activity.observe(
                    frame.id,
                    frame.generation,
                    target,
                    source,
                    frame.drm_format,
                    window.content_type,
                    now,
                );
                let local_target = output_local_physical_rect(target, output_info);
                // Any glass/blur backdrop body whose sampling reach intersects
                // this candidate vetoes underlay (ADR-0277, `[INV-ARCH-172]`).
                let is_primary =
                    primary_output.is_some_and(|p| p.connector == output_info.connector);
                let backdrop_overlaps_candidate = is_primary
                    && primary_backdrop_plan
                        .as_ref()
                        .is_some_and(|plan| plan.samples(local_target));
                let output_pipeline = self.host.output_color_pipeline(&output_info.connector);
                let Some(output_target) = self.output_targets.get(&output_info.connector) else {
                    continue;
                };
                let Some(target_modifier) = output_target.surface.dmabuf_modifier() else {
                    continue;
                };
                use tessera_primitives::dmabuf::{
                    DRM_FORMAT_ABGR8888, DRM_FORMAT_ABGR2101010, DRM_FORMAT_ARGB8888,
                };
                let alpha_fourcc = match output_target.format {
                    optics_gfx::Format::Rgb10a2Unorm => DRM_FORMAT_ABGR2101010,
                    optics_gfx::Format::Rgba8Unorm => DRM_FORMAT_ABGR8888,
                    optics_gfx::Format::Bgra8Unorm => DRM_FORMAT_ARGB8888,
                    _ => continue,
                };
                let pending = acquire_blocker(frame.acquire_fence);
                let mut plane = underlay_plane_facts(
                    self.host
                        .aux_planes()
                        .filter(|p| p.output == output_info.connector),
                    (alpha_fourcc, target_modifier),
                    (frame.drm_format, frame.modifier),
                    pending.is_some(),
                    tessera_primitives::dmabuf::is_yuv_fourcc(frame.drm_format)
                        .then_some(frame.yuv_color)
                        .flatten(),
                );
                plane.kms_rejected = self.bypass.proof_cache.is_rejected(
                    &tessera_composite::presentation::PlaneProofKey::Aux(
                        tessera_composite::presentation::OverlayProofKey::new(
                            window.id,
                            frame,
                            &output_info.connector,
                            local_target,
                            plane.underlay_zpos,
                            tessera_composite::presentation::AuxPlaneRole::BelowPrimary,
                            plane.primary_zpos,
                        ),
                    ),
                );
                let plan = tessera_composite::presentation::plan_underlay(
                    tessera_composite::presentation::UnderlaySceneFacts {
                        blocker: blocker.or(pending),
                        output_transformed,
                        backdrop_overlaps_candidate,
                        output: output_rect,
                        output_pipeline,
                    },
                    Some(tessera_composite::presentation::UnderlayCandidateFacts {
                        window: window.id,
                        target,
                        opaque,
                        source,
                        video_active,
                    }),
                    Some(frame),
                    plane,
                );
                // Keep a rejection for diagnostics only until an accepted
                // candidate wins. Rejected windows must never reserve a CRTC.
                let name = output_info.connector.as_str();
                if plan.is_accepted() {
                    assigned_outputs.insert(output_info.connector.clone());
                } else if audits.contains_key(name) {
                    continue;
                }
                audits.insert(
                    name,
                    UnderlayAudit {
                        plan,
                        output: Some(output_info.connector.clone()),
                        target: local_target,
                    },
                );
            }
        }
        audits.into_values().collect()
    }

    fn plan_overlay_layers(
        &self,
        blocker: Option<SceneBlocker>,
        sets: &PlaneSurfaces,
        windows: &[tessera_desktop::window::Window],
        cursor_hidden: bool,
        client_overlays: &ClientOverlays,
        excluded_outputs: &std::collections::BTreeSet<String>,
    ) -> Vec<OverlayAudit> {
        let output_infos = self.server.output_infos();
        let primary_connector = output_infos
            .iter()
            .find(|info| info.kind.is_physical() && !info.role.is_mirror())
            .map(|info| info.connector.as_str());
        let physical_outputs: Vec<_> = output_infos
            .iter()
            .filter(|info| {
                info.kind.is_physical()
                    && !info.role.is_mirror()
                    && !excluded_outputs.contains(&info.connector)
            })
            .collect();
        if physical_outputs.is_empty() {
            return Vec::new();
        }
        let mut audits = Vec::with_capacity(physical_outputs.len());
        for info in physical_outputs {
            let output_rect = info.geometry.logical_rect();
            let is_primary = primary_connector == Some(info.connector.as_str());
            let mut first_rejection: Option<OverlayAudit> = None;
            // Walk unoccluded windows topmost-first on this output: an SHM or
            // translucent topmost window must not hide an eligible opaque
            // dma-buf sibling beside it.
            for (idx, window) in windows.iter().enumerate().rev() {
                let rect = tessera_primitives::Rect {
                    origin: window.position,
                    size: window.size,
                };
                let inside_output = rect.size.w > 0
                    && rect.size.h > 0
                    && rect.origin.x >= output_rect.origin.x
                    && rect.origin.y >= output_rect.origin.y
                    && rect.origin.x.saturating_add(rect.size.w)
                        <= output_rect.origin.x.saturating_add(output_rect.size.w)
                    && rect.origin.y.saturating_add(rect.size.h)
                        <= output_rect.origin.y.saturating_add(output_rect.size.h);
                if !inside_output {
                    continue;
                }
                let occluded_by_higher = windows[idx + 1..].iter().any(|higher| {
                    let higher_rect = tessera_primitives::Rect {
                        origin: higher.position,
                        size: higher.size,
                    };
                    rect.intersect(higher_rect).is_some()
                });
                if occluded_by_higher {
                    continue;
                }
                let audit = self.plan_overlay_for_window(
                    blocker,
                    sets,
                    window,
                    info,
                    is_primary,
                    cursor_hidden,
                    client_overlays,
                );
                if audit.plan.rejection().is_none() {
                    first_rejection = Some(audit);
                    break;
                }
                if first_rejection.is_none() {
                    first_rejection = Some(audit);
                }
            }
            if let Some(audit) = first_rejection {
                audits.push(audit);
            }
        }
        audits
    }

    fn plan_overlay_for_window(
        &self,
        blocker: Option<SceneBlocker>,
        sets: &PlaneSurfaces,
        window: &tessera_desktop::window::Window,
        output_info: &tessera_desktop::output::OutputInfo,
        is_primary: bool,
        cursor_hidden: bool,
        client_overlays: &ClientOverlays,
    ) -> OverlayAudit {
        let window_rect = tessera_primitives::Rect {
            origin: window.position,
            size: window.size,
        };
        let output_rect = output_info.geometry.logical_rect();
        let output_name = Some(output_info.connector.clone());

        let mut dmabuf = None;
        let mut dmabuf_count = 0;
        for frame in &sets.dmabuf {
            if frame.window == Some(window.id) {
                dmabuf_count += 1;
                dmabuf = Some(frame);
            }
        }
        let shm_count = sets
            .shm_windows
            .iter()
            .filter(|&&id| id == Some(window.id))
            .count();
        // A separate video plane is safe only when paint order proves that
        // even the last client pixel comes from this child. A subtitle,
        // control or translucent sibling above it invalidates that proof.
        let video = sets.dmabuf[sets.toplevel_dmabuf_count..]
            .iter()
            .find(|frame| {
                frame.window == Some(window.id)
                    && Some(frame.id) == sets.top_surface
                    && tessera_primitives::dmabuf::is_yuv_fourcc(frame.drm_format)
            });
        let candidate = video.or_else(|| {
            (dmabuf_count == 1).then_some(dmabuf).flatten().filter(|f| {
                sets.dmabuf[..sets.toplevel_dmabuf_count]
                    .iter()
                    .any(|root| root.id == f.id)
            })
        });
        let target = video.map_or(window_rect, |frame| {
            tessera_composite::presentation::SurfacePlacement::resolve(
                &frame.geometry,
                frame.width,
                frame.height,
            )
            .rect()
        });
        let out_scale = output_info.geometry.scale.as_f32().max(0.01);
        let out_logical = {
            let size = output_info.geometry.logical_size();
            (size.w.max(1) as u32, size.h.max(1) as u32)
        };
        let local_target = output_local_physical_rect(target, output_info);
        let output_transformed =
            output_info.geometry.transform != tessera_primitives::Transform::Normal;
        let source = candidate
            .filter(|_| !output_transformed && (video.is_none() || out_scale.fract() == 0.0))
            .and_then(|frame| {
                let placement = tessera_composite::presentation::SurfacePlacement::resolve(
                    &frame.geometry,
                    frame.width,
                    frame.height,
                );
                (placement.rect() == target)
                    .then(|| frame.geometry.scanout_source(frame.width, frame.height))
                    .flatten()
            });
        let opaque = candidate.is_some_and(|frame| {
            tessera_desktop::presentation::SurfacePresentation::from_dmabuf(frame).is_opaque()
        });
        let pending = candidate.and_then(|frame| acquire_blocker(frame.acquire_fence));
        let mut plane_facts = candidate.map_or_else(AuxPlaneFacts::default, |frame| {
            overlay_plane_facts(
                self.host.aux_planes(),
                &output_info.connector,
                frame.drm_format,
                frame.modifier,
                pending.is_some(),
                tessera_primitives::dmabuf::is_yuv_fourcc(frame.drm_format)
                    .then_some(frame.yuv_color)
                    .flatten(),
            )
        });
        let chrome_area = optics_gfx::CanvasRenderArea {
            x: local_target.origin.x as f32,
            y: local_target.origin.y as f32,
            width: local_target.size.w as f32,
            height: local_target.size.h as f32,
        };
        // A blur or lens may read video pixels outside the panel's paint.
        // Use the renderer's physical sampling reach, including edge padding.
        let backdrop_overlap = video.is_some()
            && is_primary
            && self
                .output_backdrop(output_info)
                .is_some_and(|plan| plan.samples(local_target));
        let chrome_overlaps_candidate = backdrop_overlap
            || (is_primary
                && self
                    .shell
                    .composition_requirements(self.input_acc.display_size)
                    .visible_pixels
                && self
                    .shell
                    .chrome_intersects_render_area(chrome_area, out_scale, out_logical));
        let software_cursor_overlaps_candidate =
            self.software_cursor_intersects(cursor_hidden, out_scale, target);

        plane_facts.kms_rejected = match (candidate, output_name.as_deref()) {
            (Some(frame), Some(output)) => self.bypass.proof_cache.is_rejected(
                &tessera_composite::presentation::PlaneProofKey::Aux(
                    tessera_composite::presentation::OverlayProofKey::new(
                        window.id,
                        frame,
                        output,
                        local_target,
                        plane_facts.zpos,
                        tessera_composite::presentation::AuxPlaneRole::AbovePrimary,
                        None,
                    ),
                ),
            ),
            _ => false,
        };
        let plan = tessera_composite::presentation::plan_overlay(
            OverlaySceneFacts {
                blocker: blocker.or(pending),
                child_parent_bounds: video.map(|_| window_rect),
                candidate_is_topmost: true,
                dma_buf_surfaces_for_window: dmabuf_count,
                shm_surfaces_for_window: shm_count,
                client_overlay_count: client_overlays.count(
                    output_rect,
                    is_primary,
                    video.map(|_| target),
                ),
                chrome_overlaps_candidate,
                software_cursor_overlaps_candidate,
                output: output_rect,
                output_pipeline: self.host.output_color_pipeline(&output_info.connector),
            },
            Some(OverlaySurfaceFacts {
                window: window.id,
                target,
                opaque,
                source,
                // The outer shadow stays in Primary around the opaque overlay
                // rect (ADR-0269); only pixel-modulating feedback blocks.
                scene_feedback: tessera_composite::window_modulates_own_pixels(window)
                    || self.server.show_desktop_in_effect(),
            }),
            candidate,
            plane_facts,
        );
        if log::log_enabled!(target: "tessera::scanout", log::Level::Trace)
            && let Some(rejection) = plan.rejection()
            && rejection.reason
                == tessera_composite::presentation::OverlayRejectReason::ClientOverlay
        {
            let trace = |role: &str, bounds: tessera_primitives::Rect| {
                log::trace!(target: "tessera::scanout",
                    "overlay-blocker output={} window={} role={role} target={target:?} bounds={bounds:?} overlap={}",
                    output_info.connector, window.id.0, bounds.intersect(target).is_some());
            };
            if is_primary && let Some(panel) = client_overlays.panel {
                trace("shell-panel", panel);
            }
            for &(id, bounds) in &client_overlays.rects {
                if bounds.intersect(output_rect).is_some() {
                    trace(self.server.overlay_role(id), bounds);
                }
            }
        }
        OverlayAudit {
            plan,
            output: output_name,
            target: local_target,
        }
    }

    fn software_cursor_intersects(
        &self,
        hidden: bool,
        out_scale: f32,
        target: tessera_primitives::Rect,
    ) -> bool {
        if hidden || !self.uses_software_cursor() {
            return false;
        }
        let cursor_margin = self
            .damage
            .last_presented_cursor_pixels
            .map_or(64, |(w, h)| (w.max(h) as f32 / out_scale).ceil() as i32)
            .max(32);
        let cursor_pos = tessera_primitives::Point {
            x: self.input_acc.cursor.0.floor() as i32,
            y: self.input_acc.cursor.1.floor() as i32,
        };
        let cursor_rect = tessera_primitives::Rect::new(
            cursor_pos.x.saturating_sub(cursor_margin),
            cursor_pos.y.saturating_sub(cursor_margin),
            cursor_margin.saturating_mul(2),
            cursor_margin.saturating_mul(2),
        );
        target.intersect(cursor_rect).is_some()
    }

    /// Resolve each physical output's presentation policy from the
    /// fullscreen window owning it: the connector content type (ADR-0271)
    /// and adaptive sync (ADR-0272). Only changes reach the backend, which
    /// applies each without forcing a modeset.
    pub(super) fn update_output_presentation_policy(
        &mut self,
        windows: &[tessera_desktop::window::Window],
    ) {
        let outputs = self.server.output_infos();
        let policies = self
            .config
            .as_ref()
            .map(tessera_config::Config::output_policies)
            .unwrap_or_default();
        let mut content_types = std::collections::BTreeMap::new();
        let mut vrr = std::collections::BTreeMap::new();
        for output in outputs.iter().filter(|output| output.kind.is_physical()) {
            let owner = tessera_composite::presentation::output_fullscreen_owner(
                output.geometry.logical_rect(),
                windows,
            );
            let content_type = owner.map_or(tessera_primitives::ContentType::None, |window| {
                window.content_type
            });
            if self.output_content_types.get(&output.connector) != Some(&content_type) {
                self.host
                    .set_output_content_type(&output.connector, content_type);
            }
            content_types.insert(output.connector.clone(), content_type);

            let mode = policies
                .get(&output.connector)
                .map(|policy| policy.vrr)
                .unwrap_or_default();
            let wanted = tessera_composite::presentation::vrr_wanted(
                mode,
                output.vrr.capable,
                owner.map(|window| window.content_type),
            );
            let current = self.output_vrr.get(&output.connector).copied();
            let accepted = if current.is_none_or(|enabled| enabled != wanted) {
                self.host.set_output_vrr(&output.connector, wanted)
            } else {
                wanted
            };
            vrr.insert(output.connector.clone(), accepted);
        }
        self.output_content_types = content_types;
        if self.output_vrr != vrr {
            self.output_vrr = vrr.clone();
            self.live.set_output_vrr(vrr);
        }
    }

    /// Whether the pointer currently sits over an output with VRR engaged
    /// (ADR-0272). Used to throttle cursor-only commits without affecting
    /// fixed-refresh outputs.
    pub(super) fn pointer_on_vrr_output(&self) -> bool {
        if self.output_vrr.values().all(|engaged| !*engaged) {
            return false;
        }
        let point = tessera_primitives::Point {
            x: self.input_acc.cursor.0.round() as i32,
            y: self.input_acc.cursor.1.round() as i32,
        };
        let outputs = self.server.output_infos();
        if let Some(output) = outputs.iter().find(|output| {
            !output.role.is_mirror() && output.geometry.logical_rect().contains(point)
        }) {
            return self
                .output_vrr
                .get(&output.connector)
                .copied()
                .unwrap_or(false);
        }
        outputs
            .first()
            .and_then(|output| self.output_vrr.get(&output.connector).copied())
            .unwrap_or(false)
    }

    /// Whether the hardware cursor plane may show the pointer. Transformed
    /// outputs rotate the sprite on upload and place it per-output through
    /// `OutputGeometry::logical_point_to_physical` (ADR-0273).
    pub(super) fn hardware_cursor_available(&self) -> bool {
        self.host.supports_hardware_cursor()
    }

    /// Whether composition must draw the pointer.
    pub(super) fn uses_software_cursor(&self) -> bool {
        self.host.uses_software_cursor()
    }

    /// Remember that the kernel refused a specific output's direct-scanout
    /// configuration so steady-state frames do not retry it every vblank.
    pub(super) fn remember_direct_scanout_rejection_for(
        &mut self,
        output: &str,
        surface: &tessera_primitives::SurfaceDmabuf,
    ) {
        let output_transform = self
            .server
            .output_infos()
            .iter()
            .find(|info| info.connector == output)
            .map_or(tessera_primitives::Transform::Normal, |info| {
                info.geometry.transform
            });
        let output_pipeline = self.host.output_color_pipeline(output);
        let key = tessera_composite::presentation::PlaneProofKey::Direct(
            tessera_composite::presentation::DirectScanoutProofKey::new(
                output,
                surface,
                output_transform,
                output_pipeline,
            ),
        );
        self.bypass.proof_cache.record(key);
    }

    /// Remember that the kernel refused a specific output's overlay/underlay
    /// configuration so the planner does not offer it again until something
    /// about it changes (ADR-0270, ADR-0291).
    pub(super) fn remember_overlay_rejection_for(
        &mut self,
        active: &tessera_composite::presentation::AuxPlanePlacement,
        surface: &tessera_primitives::SurfaceDmabuf,
    ) {
        let key = tessera_composite::presentation::PlaneProofKey::Aux(
            tessera_composite::presentation::OverlayProofKey::new(
                active.window,
                surface,
                &active.output,
                active.target,
                active.zpos,
                active.role,
                active.primary_zpos,
            ),
        );
        self.bypass.proof_cache.record(key);
    }

    /// Single shared submission path for steady-state zero-GPU auxiliary plane
    /// updates (`present_overlay_only`), unifying error classification across
    /// both single-output and multi-output execution.
    pub(super) fn try_present_overlay_only(
        &mut self,
        active: &tessera_composite::presentation::AuxPlanePlacement,
        surface: &tessera_primitives::SurfaceDmabuf,
    ) -> OverlayOnlyOutcome {
        match self
            .host
            .present_overlay_only(tessera_platform::host::OverlayLayer {
                surface,
                output: &active.output,
                target: active.target,
                zpos: active.zpos,
                underlay: active.is_below_primary(),
                primary_zpos: active.primary_zpos,
            }) {
            Ok(fence) => {
                self.active_frame_profile
                    .path
                    .note_aux_commit(active.is_below_primary());
                OverlayOnlyOutcome::Submitted(fence)
            }
            Err(HostError::Drm(DrmError::Busy | DrmError::FlipTimeout)) => OverlayOnlyOutcome::Busy,
            Err(HostError::Drm(DrmError::CursorFallback)) => OverlayOnlyOutcome::CursorFallback,
            Err(HostError::Drm(DrmError::Inactive | DrmError::Reconfigured)) => {
                OverlayOnlyOutcome::ReconfiguredOrInactive
            }
            Err(error) => {
                log::warn!(
                    "{}: overlay-only commit rejected on {} ({error}); falling back to composition",
                    self.host.name(),
                    active.output
                );
                OverlayOnlyOutcome::Rejected {
                    remember: matches!(error, HostError::Drm(DrmError::ScanoutUnsupported)),
                }
            }
        }
    }
}

/// Pure classified verdict of a steady-state `present_overlay_only` commit.
pub(super) enum OverlayOnlyOutcome {
    Submitted(tessera_platform::sync::CompletionFence),
    Rejected { remember: bool },
    CursorFallback,
    ReconfiguredOrInactive,
    Busy,
}

/// Convert a global logical rectangle into output-local physical pixels using
/// that specific output's own scale and mode so heterogeneous multi-monitor
/// setups never drift onto another output's scale.
fn output_local_physical_rect(
    target: tessera_primitives::Rect,
    output_info: &tessera_desktop::output::OutputInfo,
) -> tessera_primitives::Rect {
    let output_rect = output_info.geometry.logical_rect();
    let local_logical = tessera_primitives::Rect::new(
        target.origin.x.saturating_sub(output_rect.origin.x),
        target.origin.y.saturating_sub(output_rect.origin.y),
        target.size.w,
        target.size.h,
    );
    let out_scale = output_info.geometry.scale.as_f32().max(0.01);
    let mode_w = output_info.geometry.mode.width.max(1) as u32;
    let mode_h = output_info.geometry.mode.height.max(1) as u32;
    logical_rect_to_physical(local_logical, out_scale, mode_w, mode_h)
}

/// The nonblocking commit paths refuse unsignaled fences even on planes
/// with IN_FENCE_FD. Reject this frame before building a persistent KMS memo.
fn acquire_blocker(fd: i32) -> Option<SceneBlocker> {
    (fd >= 0 && !tessera_platform::sync::sync_file_is_signaled(fd))
        .then_some(SceneBlocker::AcquirePending)
}

/// Keep the most complete proof from a single plane. In a tie prefer the
/// first plane, matching DRM's allocation order.
fn underlay_plane_facts<'a>(
    planes: impl Iterator<Item = tessera_platform::host::AuxPlaneInfo<'a>>,
    primary: (u32, u64),
    buffer: (u32, u64),
    needs_fence: bool,
    yuv_color: Option<(
        tessera_primitives::color::YuvCoefficients,
        tessera_primitives::color::ColorRange,
    )>,
) -> UnderlayPlaneFacts {
    let mut best = UnderlayPlaneFacts::default();
    for p in planes.filter(|p| p.underlay_zpos.is_some()) {
        let yuv_ok = yuv_color.is_none_or(|(coeff, range)| p.supports_yuv(coeff, range));
        let facts = UnderlayPlaneFacts {
            underlay_zpos: p.underlay_zpos,
            primary_zpos: p.primary_zpos_for_underlay,
            primary_alpha_supported: p.supports_primary_alpha(primary.0, primary.1),
            format_supported: p.formats.iter().any(|f| f.fourcc == buffer.0),
            modifier_supported: p.accepts_buffer(buffer.0, buffer.1, needs_fence) && yuv_ok,
            kms_rejected: false,
        };
        if facts.primary_alpha_supported && facts.modifier_supported {
            return facts;
        }
        if best.underlay_zpos.is_none()
            || (facts.primary_alpha_supported, facts.format_supported)
                > (best.primary_alpha_supported, best.format_supported)
        {
            best = facts;
        }
    }
    best
}

/// Keep the most complete proof from a single plane without combining
/// capabilities across different planes.
fn overlay_plane_facts<'a>(
    planes: impl Iterator<Item = tessera_platform::host::AuxPlaneInfo<'a>>,
    output: &str,
    fourcc: u32,
    modifier: u64,
    needs_fence: bool,
    yuv_color: Option<(
        tessera_primitives::color::YuvCoefficients,
        tessera_primitives::color::ColorRange,
    )>,
) -> AuxPlaneFacts {
    let mut best = AuxPlaneFacts::default();
    for plane in planes.filter(|p| p.output == output) {
        let fence_ok = !needs_fence || plane.in_fence_fd;
        if !fence_ok {
            best.available = true;
            continue;
        }
        let yuv_ok = yuv_color.is_none_or(|(coeff, range)| plane.supports_yuv(coeff, range));
        let format_ok = plane.formats.iter().any(|format| format.fourcc == fourcc);
        let modifier_ok = plane.supports(fourcc, modifier) && yuv_ok;
        let candidate = AuxPlaneFacts {
            available: true,
            format_supported: format_ok,
            modifier_supported: modifier_ok,
            zpos: None,
            kms_rejected: false,
        };
        if modifier_ok {
            return candidate;
        }
        if !best.available || (format_ok && !best.format_supported) {
            best = candidate;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessera_platform::host::{AuxPlaneFormatInfo, AuxPlaneInfo};

    #[test]
    fn overlay_checks_every_plane_without_combining_capabilities() {
        let formats = [AuxPlaneFormatInfo {
            fourcc: 1,
            modifiers: vec![9],
        }];
        let eligible = AuxPlaneInfo {
            output: "DP-1",
            formats: &formats,
            zpos: None,
            alpha: false,
            in_fence_fd: true,
            fb_damage_clips: false,
            underlay_zpos: None,
            primary_zpos_for_underlay: None,
            primary_alpha_formats: &[],
            yuv_color_encodings: &[],
            yuv_color_ranges: &[],
        };
        let partial = [
            AuxPlaneInfo {
                formats: &[],
                ..eligible
            },
            AuxPlaneInfo {
                output: "DP-2",
                ..eligible
            },
            AuxPlaneInfo {
                in_fence_fd: false,
                ..eligible
            },
        ];
        let rejected = overlay_plane_facts(partial.iter().cloned(), "DP-1", 1, 9, true, None);
        assert!(rejected.available);
        assert!(!rejected.modifier_supported);
        assert!(
            overlay_plane_facts(partial.iter().cloned(), "DP-1", 1, 9, false, None)
                .modifier_supported
        );
        let below = AuxPlaneInfo {
            underlay_zpos: Some(0),
            primary_zpos_for_underlay: Some(1),
            primary_alpha_formats: &formats,
            ..eligible
        };
        let unsupported = [
            AuxPlaneInfo {
                primary_alpha_formats: &[],
                ..below
            },
            AuxPlaneInfo {
                in_fence_fd: false,
                ..below
            },
        ];
        let facts = underlay_plane_facts(unsupported.iter().cloned(), (1, 9), (1, 9), true, None);
        assert!(facts.primary_alpha_supported);
        assert!(!facts.modifier_supported);
        let facts = underlay_plane_facts(
            unsupported.into_iter().chain([below]),
            (1, 9),
            (1, 9),
            true,
            None,
        );
        assert!(facts.primary_alpha_supported && facts.modifier_supported);
        assert_eq!(
            (facts.underlay_zpos, facts.primary_zpos),
            (Some(0), Some(1))
        );
        let planes = partial.into_iter().chain([eligible]);
        assert!(overlay_plane_facts(planes, "DP-1", 1, 9, true, None).modifier_supported);
    }

    #[test]
    fn overlay_plane_facts_does_not_leak_format_from_fence_ineligible_plane() {
        let formats = [AuxPlaneFormatInfo {
            fourcc: 1,
            modifiers: vec![9],
        }];
        let no_fence = AuxPlaneInfo {
            output: "DP-1",
            formats: &formats,
            zpos: None,
            alpha: false,
            in_fence_fd: false,
            fb_damage_clips: false,
            underlay_zpos: None,
            primary_zpos_for_underlay: None,
            primary_alpha_formats: &[],
            yuv_color_encodings: &[],
            yuv_color_ranges: &[],
        };
        let facts = overlay_plane_facts([no_fence.clone()].into_iter(), "DP-1", 1, 9, true, None);
        assert!(facts.available);
        assert!(!facts.format_supported);
        assert!(!facts.modifier_supported);
        // Once the fence is signaled (needs_fence = false), the same plane is usable.
        let signaled = overlay_plane_facts([no_fence].into_iter(), "DP-1", 1, 9, false, None);
        assert!(signaled.format_supported);
        assert!(signaled.modifier_supported);
    }

    #[test]
    fn yuv_plane_facts_require_matching_encoding_and_range() {
        use tessera_primitives::color::{ColorRange, YuvCoefficients};
        let formats = [AuxPlaneFormatInfo {
            fourcc: tessera_primitives::dmabuf::DRM_FORMAT_NV12,
            modifiers: vec![0],
        }];
        let enc = [(YuvCoefficients::Bt709, 1)];
        let rng = [(ColorRange::Limited, 0)];
        let plane = AuxPlaneInfo {
            output: "DP-1",
            formats: &formats,
            zpos: None,
            alpha: false,
            in_fence_fd: true,
            fb_damage_clips: false,
            underlay_zpos: Some(0),
            primary_zpos_for_underlay: Some(1),
            primary_alpha_formats: &formats,
            yuv_color_encodings: &enc,
            yuv_color_ranges: &rng,
        };
        assert!(
            overlay_plane_facts(
                [plane.clone()].into_iter(),
                "DP-1",
                tessera_primitives::dmabuf::DRM_FORMAT_NV12,
                0,
                false,
                Some((YuvCoefficients::Bt709, ColorRange::Limited)),
            )
            .modifier_supported
        );
        assert!(
            !overlay_plane_facts(
                [plane.clone()].into_iter(),
                "DP-1",
                tessera_primitives::dmabuf::DRM_FORMAT_NV12,
                0,
                false,
                Some((YuvCoefficients::Bt2020, ColorRange::Limited)),
            )
            .modifier_supported
        );
        assert!(
            !underlay_plane_facts(
                [plane].into_iter(),
                (tessera_primitives::dmabuf::DRM_FORMAT_NV12, 0),
                (tessera_primitives::dmabuf::DRM_FORMAT_NV12, 0),
                false,
                Some((YuvCoefficients::Bt709, ColorRange::Full)),
            )
            .modifier_supported
        );
    }

    #[test]
    fn output_local_physical_rect_uses_target_output_scale_and_mode() {
        use tessera_desktop::output::{
            OutputGeometry, OutputInfo, OutputKind, OutputMode, OutputRole, OutputRoleSource, Scale,
        };
        let make =
            |connector: &str, origin_x: i32, width: i32, height: i32, scale: f32| OutputInfo {
                connector: connector.to_owned(),
                geometry: OutputGeometry {
                    logical_origin: tessera_primitives::Point { x: origin_x, y: 0 },
                    mode: OutputMode {
                        width,
                        height,
                        refresh_mhz: 60_000,
                    },
                    scale: Scale(scale),
                    logical_size_override: None,
                    ..Default::default()
                },
                kind: OutputKind::External,
                available_modes: Vec::new(),
                color_caps: Default::default(),
                role: OutputRole::Extend,
                role_source: OutputRoleSource::Auto,
                vrr: Default::default(),
                scanout_device: Default::default(),
            };
        let dp2 = make("DP-2", 1920, 1920, 1080, 1.0);

        // Window sitting at logical (2020, 100) on 1x DP-2 must produce
        // local physical (100, 100, 640, 480) even if DP-1 is 2x 3840x2160.
        let local =
            output_local_physical_rect(tessera_primitives::Rect::new(2020, 100, 640, 480), &dp2);
        assert_eq!(local, tessera_primitives::Rect::new(100, 100, 640, 480));

        // Same test on a 2x HiDPI output at logical origin (0, 0).
        let edp = make("eDP-1", 0, 3840, 2160, 2.0);
        let local_hidpi =
            output_local_physical_rect(tessera_primitives::Rect::new(50, 60, 800, 600), &edp);
        assert_eq!(
            local_hidpi,
            tessera_primitives::Rect::new(100, 120, 1600, 1200)
        );
    }

    #[test]
    fn acquire_wait_is_transient_and_does_not_require_a_new_buffer() {
        use std::io::Write;
        use std::os::{fd::AsRawFd, unix::net::UnixStream};
        let (reader, mut writer) = UnixStream::pair().unwrap();
        assert_eq!(acquire_blocker(-1), None);
        assert_eq!(
            acquire_blocker(reader.as_raw_fd()),
            Some(SceneBlocker::AcquirePending)
        );
        writer.write_all(&[1]).unwrap();
        assert_eq!(acquire_blocker(reader.as_raw_fd()), None);
    }

    #[test]
    fn video_requires_a_disjoint_panel_and_no_protocol_overlays() {
        use tessera_primitives::Rect;
        let output = Rect::new(100, 0, 1536, 960);
        let video = Some(Rect::new(272, 152, 320, 180));
        let mut overlays = ClientOverlays {
            rects: vec![],
            panel: Some(Rect::new(300, 332, 100, 80)),
        };
        assert_eq!(overlays.count(output, true, None), 1);
        assert_eq!(overlays.count(output, true, video), 0);
        overlays.panel = Some(Rect::new(300, 331, 100, 80));
        assert_eq!(overlays.count(output, true, video), 1);
        assert_eq!(overlays.count(output, false, video), 0);
        overlays.panel = Some(output);
        assert_eq!(overlays.count(output, true, video), 1);
        overlays.panel = None;
        overlays.rects.push((1, Rect::new(100, 0, 32, 32)));
        assert_eq!(overlays.count(output, true, video), 1);
    }

    #[test]
    fn client_overlay_scope_tracks_output_intersection_and_panel_owner() {
        use tessera_primitives::Rect;
        let overlays = ClientOverlays {
            rects: vec![(1, Rect::new(8, 0, 3, 5)), (2, Rect::new(1, 0, 9, 5))],
            panel: Some(Rect::new(0, 0, 10, 1)),
        };
        assert_eq!(overlays.count(Rect::new(0, 0, 10, 10), true, None), 3);
        assert_eq!(overlays.count(Rect::new(10, 0, 10, 10), false, None), 1);
        assert_eq!(overlays.count(Rect::new(20, 0, 10, 10), false, None), 0);
    }
}
