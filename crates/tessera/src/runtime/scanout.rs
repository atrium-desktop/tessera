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
    PrimaryPlanePlan, PrimaryPlaneState, ScanoutRejectReason, ScanoutTelemetry,
};

/// The damage pass already resolved visibility and occlusion. Keep only
/// window ownership for SHM and move the DMA-BUF descriptors into planning.
/// These facts expire at the next protocol dispatch.
pub(super) struct PlaneSurfaces {
    shm_windows: Vec<Option<tessera_primitives::WindowId>>,
    dmabuf: Vec<tessera_primitives::SurfaceDmabuf>,
    toplevel_dmabuf_count: usize,
}

impl From<tessera_wayland::DesktopFrameSets<'_>> for PlaneSurfaces {
    fn from(sets: tessera_wayland::DesktopFrameSets<'_>) -> Self {
        Self {
            shm_windows: sets.shm.iter().map(|frame| frame.window).collect(),
            dmabuf: sets.dmabuf,
            toplevel_dmabuf_count: sets.toplevel_dmabuf_count,
        }
    }
}

/// The output-layer plans evaluated for one frame.
///
/// `primary` owns the presentation decision. `overlay` is `Some` only when
/// Primary is composited and either overlay presentation is enabled or audit
/// logging needs the rejection evidence (ADR-0235, ADR-0237). Direct primary
/// scanout excludes overlay for that frame.
pub(super) struct OutputLayerPlans {
    pub(super) primary: PrimaryPlanePlan,
    /// Connector whose CRTC is the direct scanout target when `primary` is a
    /// direct plan. `None` for a composited plan.
    pub(super) scanout_target: Option<String>,
    /// Per-output direct plans when *every* physical output has its own
    /// covering opaque client for this frame. Empty for the ordinary one-target
    /// or composite path.
    pub(super) direct_targets: Vec<(String, PrimaryPlanePlan)>,
    /// Per-output overlay audits evaluated when Primary is composited
    /// (ADR-0291). Each physical output may promote its own topmost opaque
    /// single-surface candidate.
    pub(super) overlays: Vec<OverlayAudit>,
    /// Per-output video underlay audits evaluated for outputs not already
    /// assigned an accepted overlay above Primary (ADR-0277, ADR-0291).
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
        scale: f32,
        cursor_hidden: bool,
        client_cursor_on_hw_plane: bool,
        frame_capture_pending: bool,
    ) -> OutputLayerPlans {
        if !self.bypass.presentation_policy.allows_direct_scanout() {
            let primary = tessera_composite::presentation::plan_scanout(
                tessera_composite::presentation::ScanoutSceneFacts::default(),
                physical_size,
                logical_size,
                None,
                false,
            );
            return OutputLayerPlans {
                primary,
                scanout_target: None,
                direct_targets: Vec::new(),
                overlays: Vec::new(),
                underlays: Vec::new(),
            };
        }
        let shell = self
            .shell
            .composition_requirements(self.input_acc.display_size);
        let windows = &self.windows.windows;
        let shm_surface_count = sets.shm_windows.len();
        let dmabuf_surface_count = sets.dmabuf.len();
        let toplevel_dmabufs = &sets.dmabuf[..sets.toplevel_dmabuf_count];
        let candidate_matches_scene = dmabuf_surface_count == 1 && toplevel_dmabufs.len() == 1;
        let mirror_present = self
            .server
            .output_infos()
            .iter()
            .any(|output| output.role.is_mirror());
        let blockers = tessera_composite::presentation::OutputSceneBlockers {
            session_locked: self.server.session_locked(),
            capture_pending: frame_capture_pending
                || self.capture.pending_capture.is_some()
                || self
                    .interaction_domains
                    .pending_interaction_domain_capture
                    .is_some(),
            screenshot_freeze: self.capture.screenshot_freeze.armed,
            transition_pending: self.server.transitions_pending()
                || self.server.show_desktop_in_effect(),
            overview_active: self.shell.overview_reveal().is_some(),
            window_switcher_active: self.shell.window_switcher_active(),
            mirror_present,
            workspace_glow_active: self.workspace_glow.is_visible(),
            annotation_active: self.shell.annotation_active(),
        };
        let facts = tessera_composite::presentation::ScanoutSceneFacts {
            session_locked: blockers.session_locked,
            mirror_present: blockers.mirror_present,
            capture_pending: blockers.capture_pending,
            screenshot_freeze: blockers.screenshot_freeze,
            transition_pending: blockers.transition_pending,
            overview_active: blockers.overview_active,
            window_switcher_active: blockers.window_switcher_active,
            workspace_glow_active: blockers.workspace_glow_active,
            annotation_active: blockers.annotation_active,
            shell_visible_pixels: shell.visible_pixels,
            shell_blocker: shell.blocker,
            client_overlay_count: self
                .server
                .overlay_frames_with_cursor(!client_cursor_on_hw_plane)
                .len()
                + self
                    .server
                    .overlay_dmabuf_frames_with_cursor(!client_cursor_on_hw_plane)
                    .len()
                // The shell panel is client content above every window
                // (ADR-0297); while it draws, nothing beneath it scans out.
                + usize::from(self.server.shell_panel_presented()),
            software_cursor_visible: self.uses_software_cursor() && !cursor_hidden,
            shm_surface_count,
            dmabuf_surface_count,
            toplevel_dmabuf_count: toplevel_dmabufs.len(),
            candidate_matches_scene,
            // Set per target output below (ADR-0273, ADR-0274).
            output_transform: tessera_primitives::Transform::Normal,
            output_pipeline: tessera_desktop::output::ColorPipeline::Sdr,
        };
        let mut candidate = candidate_matches_scene.then(|| toplevel_dmabufs[0].clone());
        let outputs = self.server.output_infos();
        // Scanout eligibility is per output, not against the union canvas
        // (ADR-0185 §4). A candidate belongs to the output whose logical rect
        // contains its top-left; fullscreen clients are anchored at that
        // output's origin.
        let target_output = candidate
            .as_ref()
            .and_then(|candidate| {
                outputs
                    .iter()
                    .filter(|output| output.kind.is_physical())
                    .find(|output| {
                        output
                            .geometry
                            .logical_rect()
                            .contains(candidate.geometry.position)
                    })
            })
            .or_else(|| outputs.iter().find(|output| output.kind.is_physical()));
        if let (Some(candidate), Some(output)) = (candidate.as_mut(), target_output) {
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
        let (scanout_physical, scanout_logical) = target_output
            .map(|output| {
                (
                    (
                        output.geometry.mode.width.max(1) as u32,
                        output.geometry.mode.height.max(1) as u32,
                    ),
                    (
                        output.geometry.logical_size().w.max(1) as u32,
                        output.geometry.logical_size().h.max(1) as u32,
                    ),
                )
            })
            .unwrap_or((physical_size, logical_size));
        let plane_supported = candidate.as_ref().is_some_and(|candidate| {
            self.host
                .supports_scanout(candidate.drm_format, candidate.modifier)
        });
        // A transformed output scans out only a client buffer already in
        // framebuffer orientation (ADR-0273).
        let facts = tessera_composite::presentation::ScanoutSceneFacts {
            output_transform: target_output
                .map_or(tessera_primitives::Transform::Normal, |output| {
                    output.geometry.transform
                }),
            // ...and only a buffer already in its color encoding (ADR-0274).
            output_pipeline: target_output.map_or(self.host.color_pipeline(), |output| {
                self.host.output_color_pipeline(&output.connector)
            }),
            ..facts
        };
        let primary = tessera_composite::presentation::plan_scanout(
            facts,
            scanout_physical,
            scanout_logical,
            candidate,
            plane_supported,
        );
        let scanout_target = primary
            .direct_candidate()
            .and_then(|_| target_output.map(|output| output.connector.clone()));
        // Multiple simultaneous direct scanouts are only planned for the
        // all-outputs case: every physical output must be covered by its own
        // opaque client and no shell/overlay/transition may need composition.
        // Mixed direct+composite remains the single-target path above.
        let mut direct_targets = Vec::new();
        if outputs.len() > 1
            && !facts.mirror_present
            && !facts.session_locked
            && !facts.capture_pending
            && !facts.screenshot_freeze
            && !facts.transition_pending
            && !facts.overview_active
            && !facts.window_switcher_active
            && !facts.shell_visible_pixels
            && facts.client_overlay_count == 0
            && !facts.software_cursor_visible
            && sets.shm_windows.is_empty()
            && sets.dmabuf.len() == outputs.len()
            && toplevel_dmabufs.len() == outputs.len()
        {
            let mut used = std::collections::HashSet::new();
            let mut complete = true;
            for output in outputs.iter().filter(|output| output.kind.is_physical()) {
                let Some(index) = toplevel_dmabufs.iter().position(|candidate| {
                    !used.contains(&candidate.id)
                        && candidate.geometry.position == output.geometry.logical_origin
                }) else {
                    complete = false;
                    break;
                };
                let mut candidate = toplevel_dmabufs[index].clone();
                candidate.geometry.position.x = 0;
                candidate.geometry.position.y = 0;
                let physical = (
                    output.geometry.mode.width.max(1) as u32,
                    output.geometry.mode.height.max(1) as u32,
                );
                let logical = (
                    output.geometry.logical_size().w.max(1) as u32,
                    output.geometry.logical_size().h.max(1) as u32,
                );
                let supported = self
                    .host
                    .supports_scanout(candidate.drm_format, candidate.modifier);
                let mut one = facts;
                one.output_transform = output.geometry.transform;
                one.output_pipeline = self.host.output_color_pipeline(&output.connector);
                one.shm_surface_count = 0;
                one.dmabuf_surface_count = 1;
                one.toplevel_dmabuf_count = 1;
                one.candidate_matches_scene = true;
                one.shell_visible_pixels = false;
                one.client_overlay_count = 0;
                one.software_cursor_visible = false;
                let plan = tessera_composite::presentation::plan_scanout(
                    one,
                    physical,
                    logical,
                    Some(candidate),
                    supported,
                );
                if plan.direct_candidate().is_none() {
                    complete = false;
                    break;
                }
                used.insert(toplevel_dmabufs[index].id);
                direct_targets.push((output.connector.clone(), plan));
            }
            if !complete || direct_targets.len() != outputs.len() {
                direct_targets.clear();
            }
        }

        let overlays = if tessera_composite::presentation::overlay_plan_permitted(&primary)
            && self.bypass.presentation_policy.allows_overlay()
        {
            self.plan_overlay_layers(
                blockers,
                &sets,
                windows,
                physical_size,
                logical_size,
                scale,
                cursor_hidden,
                client_cursor_on_hw_plane,
            )
        } else {
            Vec::new()
        };
        let accepted_overlay_outputs: std::collections::BTreeSet<String> = overlays
            .iter()
            .filter(|audit| audit.plan.rejection().is_none())
            .filter_map(|audit| audit.output.clone())
            .collect();
        let underlays = if tessera_composite::presentation::overlay_plan_permitted(&primary)
            && self.bypass.presentation_policy.allows_underlay()
            && !blockers.mirror_present
        {
            let mut tracker = std::mem::take(&mut self.bypass.underlay_activity);
            let result = self.plan_underlay_layers(
                &mut tracker,
                blockers,
                &sets,
                windows,
                physical_size,
                scale,
                &accepted_overlay_outputs,
            );
            self.bypass.underlay_activity = tracker;
            result
        } else {
            Vec::new()
        };
        OutputLayerPlans {
            primary,
            scanout_target,
            direct_targets,
            overlays,
            underlays,
        }
    }

    /// Evaluate visible opaque dma-buf surfaces for per-output KMS underlay
    /// offload with Primary hole-punching (ADR-0277, ADR-0291, `[INV-ARCH-172]`).
    #[allow(clippy::too_many_arguments)]
    fn plan_underlay_layers(
        &self,
        underlay_activity: &mut tessera_composite::presentation::UnderlayActivityTracker,
        blockers: tessera_composite::presentation::OutputSceneBlockers,
        sets: &PlaneSurfaces,
        windows: &[tessera_desktop::window::Window],
        physical_size: (u32, u32),
        scale: f32,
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
        let backdrop_plan = backdrop::plan_desktop(&self.shell, self.server, scale, physical_size);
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
                let physical_target =
                    logical_rect_to_physical(target, scale, physical_size.0, physical_size.1);
                let output_physical =
                    logical_rect_to_physical(output_rect, scale, physical_size.0, physical_size.1);
                let local_target = tessera_primitives::Rect::new(
                    physical_target.origin.x - output_physical.origin.x,
                    physical_target.origin.y - output_physical.origin.y,
                    physical_target.size.w,
                    physical_target.size.h,
                );
                // Any glass/blur backdrop body whose sampling reach intersects
                // this candidate vetoes underlay (ADR-0277, `[INV-ARCH-172]`).
                let backdrop_overlaps_candidate = backdrop_plan.as_ref().is_some_and(|plan| {
                    plan.bodies.iter().any(|body| {
                        tessera_composite::presentation::intersects_any(local_target, &[body.reach])
                    })
                });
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
                let mut plane = underlay_plane_facts(
                    self.host
                        .aux_planes()
                        .filter(|p| p.output == output_info.connector),
                    (alpha_fourcc, target_modifier),
                    (frame.drm_format, frame.modifier),
                    frame.acquire_fence >= 0,
                );
                plane.kms_rejected = self.bypass.overlay_rejections.is_rejected(
                    &tessera_composite::presentation::OverlayProofKey::new(
                        window.id,
                        frame,
                        &output_info.connector,
                        local_target,
                        plane.underlay_zpos,
                    ),
                );
                let plan = tessera_composite::presentation::plan_underlay(
                    tessera_composite::presentation::UnderlaySceneFacts {
                        session_locked: blockers.session_locked,
                        capture_pending: blockers.capture_pending,
                        screenshot_freeze: blockers.screenshot_freeze,
                        transition_pending: blockers.transition_pending,
                        overview_active: blockers.overview_active,
                        window_switcher_active: blockers.window_switcher_active,
                        mirror_present: blockers.mirror_present,
                        workspace_glow_active: blockers.workspace_glow_active,
                        annotation_active: blockers.annotation_active,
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

    #[allow(clippy::too_many_arguments)]
    fn plan_overlay_layers(
        &self,
        blockers: tessera_composite::presentation::OutputSceneBlockers,
        sets: &PlaneSurfaces,
        windows: &[tessera_desktop::window::Window],
        physical_size: (u32, u32),
        logical_size: (u32, u32),
        scale: f32,
        cursor_hidden: bool,
        client_cursor_on_hw_plane: bool,
    ) -> Vec<OverlayAudit> {
        let output_infos = self.server.output_infos();
        let physical_outputs: Vec<_> = output_infos
            .iter()
            .filter(|info| info.kind.is_physical() && !info.role.is_mirror())
            .collect();
        if physical_outputs.is_empty() {
            return Vec::new();
        }
        let mut audits = Vec::with_capacity(physical_outputs.len());
        for info in physical_outputs {
            let output_rect = info.geometry.logical_rect();
            // Pick the topmost window wholly inside this output whose rect is
            // not intersected by any higher-stacked window.
            let candidate_window = windows.iter().enumerate().rev().find_map(|(idx, window)| {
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
                    return None;
                }
                let occluded_by_higher = windows[idx + 1..].iter().any(|higher| {
                    let higher_rect = tessera_primitives::Rect {
                        origin: higher.position,
                        size: higher.size,
                    };
                    rect.intersect(higher_rect).is_some()
                });
                (!occluded_by_higher).then_some(window)
            });
            let Some(window) = candidate_window else {
                continue;
            };
            audits.push(self.plan_overlay_for_window(
                blockers,
                sets,
                window,
                info,
                physical_size,
                logical_size,
                scale,
                cursor_hidden,
                client_cursor_on_hw_plane,
            ));
        }
        audits
    }

    #[allow(clippy::too_many_arguments)]
    fn plan_overlay_for_window(
        &self,
        blockers: tessera_composite::presentation::OutputSceneBlockers,
        sets: &PlaneSurfaces,
        window: &tessera_desktop::window::Window,
        output_info: &tessera_desktop::output::OutputInfo,
        physical_size: (u32, u32),
        logical_size: (u32, u32),
        scale: f32,
        cursor_hidden: bool,
        client_cursor_on_hw_plane: bool,
    ) -> OverlayAudit {
        let target = tessera_primitives::Rect {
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
        let candidate_is_topmost = true;
        let candidate = (dmabuf_count == 1).then_some(dmabuf).flatten();

        let physical_target =
            logical_rect_to_physical(target, scale, physical_size.0, physical_size.1);
        let output_transformed =
            output_info.geometry.transform != tessera_primitives::Transform::Normal;
        let source = candidate.filter(|_| !output_transformed).and_then(|frame| {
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
        let mut plane_facts = candidate.map_or_else(AuxPlaneFacts::default, |frame| {
            overlay_plane_facts(
                self.host.aux_planes(),
                &output_info.connector,
                frame.drm_format,
                frame.modifier,
                frame.acquire_fence >= 0,
            )
        });
        let chrome_area = optics_gfx::CanvasRenderArea {
            x: physical_target.origin.x as f32,
            y: physical_target.origin.y as f32,
            width: physical_target.size.w as f32,
            height: physical_target.size.h as f32,
        };
        let chrome_overlaps_candidate = self
            .shell
            .composition_requirements(self.input_acc.display_size)
            .visible_pixels
            && self
                .shell
                .chrome_intersects_render_area(chrome_area, scale, logical_size);
        let software_cursor_visible = self.uses_software_cursor() && !cursor_hidden;
        let output_physical =
            logical_rect_to_physical(output_rect, scale, physical_size.0, physical_size.1);
        let local_target = tessera_primitives::Rect::new(
            physical_target.origin.x - output_physical.origin.x,
            physical_target.origin.y - output_physical.origin.y,
            physical_target.size.w,
            physical_target.size.h,
        );

        plane_facts.kms_rejected = match (candidate, output_name.as_deref()) {
            (Some(frame), Some(output)) => self.bypass.overlay_rejections.is_rejected(
                &tessera_composite::presentation::OverlayProofKey::new(
                    window.id,
                    frame,
                    output,
                    local_target,
                    plane_facts.zpos,
                ),
            ),
            _ => false,
        };
        let plan = tessera_composite::presentation::plan_overlay(
            OverlaySceneFacts {
                session_locked: blockers.session_locked,
                capture_pending: blockers.capture_pending,
                screenshot_freeze: blockers.screenshot_freeze,
                transition_pending: blockers.transition_pending,
                overview_active: blockers.overview_active,
                window_switcher_active: blockers.window_switcher_active,
                workspace_glow_active: blockers.workspace_glow_active,
                annotation_active: blockers.annotation_active,
                candidate_is_topmost,
                dma_buf_surfaces_for_window: dmabuf_count,
                shm_surfaces_for_window: shm_count,
                client_overlay_count: self
                    .server
                    .overlay_frames_with_cursor(!client_cursor_on_hw_plane)
                    .len()
                    + self
                        .server
                        .overlay_dmabuf_frames_with_cursor(!client_cursor_on_hw_plane)
                        .len()
                    + usize::from(self.server.shell_panel_presented()),
                chrome_overlaps_candidate,
                software_cursor_overlaps_candidate: software_cursor_visible,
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
        OverlayAudit {
            plan,
            output: output_name,
            target: local_target,
        }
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

    /// Remember that the kernel refused a specific output's overlay/underlay
    /// configuration so the planner does not offer it again until something
    /// about it changes (ADR-0270, ADR-0291).
    pub(super) fn remember_overlay_rejection_for(
        &mut self,
        active: &tessera_composite::presentation::AuxPlanePlacement,
        surface: &tessera_primitives::SurfaceDmabuf,
    ) {
        let key = tessera_composite::presentation::OverlayProofKey::new(
            active.window,
            surface,
            &active.output,
            active.target,
            active.zpos,
        );
        self.bypass.overlay_rejections.record(key);
    }
}

/// Keep the most complete proof from a single plane. In a tie prefer the
/// first plane, matching DRM's allocation order.
fn underlay_plane_facts<'a>(
    planes: impl Iterator<Item = tessera_platform::host::AuxPlaneInfo<'a>>,
    primary: (u32, u64),
    buffer: (u32, u64),
    needs_fence: bool,
) -> UnderlayPlaneFacts {
    let mut best = UnderlayPlaneFacts::default();
    for p in planes.filter(|p| p.underlay_zpos.is_some()) {
        let facts = UnderlayPlaneFacts {
            underlay_zpos: p.underlay_zpos,
            primary_zpos: p.primary_zpos_for_underlay,
            primary_alpha_supported: p.supports_primary_alpha(primary.0, primary.1),
            format_supported: p.formats.iter().any(|f| f.fourcc == buffer.0),
            modifier_supported: p.accepts_buffer(buffer.0, buffer.1, needs_fence),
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

/// Keep evidence for rejection diagnostics, but require all constraints to
/// hold on one physical plane before accepting a format/modifier pair.
fn overlay_plane_facts<'a>(
    planes: impl Iterator<Item = tessera_platform::host::AuxPlaneInfo<'a>>,
    output: &str,
    fourcc: u32,
    modifier: u64,
    needs_fence: bool,
) -> AuxPlaneFacts {
    let mut facts = AuxPlaneFacts::default();
    for plane in planes.filter(|p| p.output == output && (!needs_fence || p.in_fence_fd)) {
        facts.available = true;
        facts.format_supported |= plane.formats.iter().any(|format| format.fourcc == fourcc);
        if plane.supports(fourcc, modifier) {
            facts.modifier_supported = true;
            break;
        }
    }
    facts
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
        let rejected = overlay_plane_facts(partial.iter().cloned(), "DP-1", 1, 9, true);
        assert!(rejected.available);
        assert!(!rejected.modifier_supported);
        assert!(
            overlay_plane_facts(partial.iter().cloned(), "DP-1", 1, 9, false).modifier_supported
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
        let facts = underlay_plane_facts(unsupported.iter().cloned(), (1, 9), (1, 9), true);
        assert!(facts.primary_alpha_supported);
        assert!(!facts.modifier_supported);
        let facts =
            underlay_plane_facts(unsupported.into_iter().chain([below]), (1, 9), (1, 9), true);
        assert!(facts.primary_alpha_supported && facts.modifier_supported);
        assert_eq!(
            (facts.underlay_zpos, facts.primary_zpos),
            (Some(0), Some(1))
        );
        let planes = partial.into_iter().chain([eligible]);
        assert!(overlay_plane_facts(planes, "DP-1", 1, 9, true).modifier_supported);
    }
}
