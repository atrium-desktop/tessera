use super::*;
use tessera_composite::presentation::OverlayPlan;
use tessera_composite::presentation::OverlayPlaneFacts;
use tessera_composite::presentation::OverlaySceneFacts;
use tessera_composite::presentation::OverlaySurfaceFacts;
use tessera_composite::presentation::logical_rect_to_physical;

// Direct-scanout policy — scene eligibility, candidate evaluation,
// plane-ownership state, and rejection telemetry — is a pure evaluation
// owned by `tessera-composite` (api tier). This module keeps only the
// composition-root observation: gathering the semantic scene facts from the
// server, shell, and host and handing them to the evaluators.
pub(super) use tessera_composite::presentation::{
    PrimaryPlanePlan, PrimaryPlaneState, ScanoutRejectReason, ScanoutTelemetry,
};

/// The two output-layer plans evaluated for one frame.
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
    /// `Some` only for a composited Primary while overlay presentation is
    /// enabled or debug audit logging is active. Production does not pay a
    /// per-frame window-clone cost for a plan it cannot present.
    pub(super) overlay: Option<OverlayAudit>,
    /// Subsurface video underlay candidate evaluated when Primary is
    /// composited and overlay above Primary was not accepted (ADR-0277).
    pub(super) underlay: Option<UnderlayAudit>,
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
        windows: &[tessera_desktop::window::Window],
        physical_size: (u32, u32),
        logical_size: (u32, u32),
        scale: f32,
        cursor_hidden: bool,
        client_cursor_on_hw_plane: bool,
        frame_capture_pending: bool,
    ) -> OutputLayerPlans {
        let shell = self
            .shell
            .composition_requirements(self.input_acc.display_size);
        // One shared visibility/occlusion snapshot for every count here: the
        // scanout planner previously rebuilt both full frame lists (each an
        // O(windows × surfaces) occlusion walk plus per-surface Vec clones of
        // damage/opaque regions) only to read `.len()` from them — and it ran
        // before the cheap SHM rejection, so a pure-SHM desktop paid the full
        // dma-buf collection every frame for a candidate that always fails.
        let sets = self.server.desktop_frame_sets();
        let visible = &sets.visible;
        let occluded = &sets.occluded;
        let shm_surface_count = sets.shm.len();
        let dmabuf_surface_count = sets.dmabuf.len();
        let mut toplevel_dmabufs = self.server.toplevel_dmabuf_frames_with(visible, occluded);
        let candidate_matches_scene = dmabuf_surface_count == 1
            && toplevel_dmabufs.len() == 1
            && sets.dmabuf[0].id == toplevel_dmabufs[0].id;
        let mirror_present = self
            .server
            .output_infos()
            .iter()
            .any(|output| output.role.is_mirror());
        let facts = tessera_composite::presentation::ScanoutSceneFacts {
            session_locked: self.server.session_locked(),
            mirror_present,
            capture_pending: frame_capture_pending
                || self.pending_capture.is_some()
                || self.pending_interaction_domain_capture.is_some(),
            screenshot_freeze: self.screenshot_freeze.armed,
            transition_pending: self.server.transitions_pending(),
            overview_active: self.shell.overview_active(),
            window_switcher_active: self.shell.window_switcher_active(),
            shell_visible_pixels: shell.visible_pixels,
            shell_blocker: shell.blocker,
            client_overlay_count: self
                .server
                .overlay_frames_with_cursor(!client_cursor_on_hw_plane)
                .len()
                + self
                    .server
                    .overlay_dmabuf_frames_with_cursor(!client_cursor_on_hw_plane)
                    .len(),
            software_cursor_visible: self.uses_software_cursor() && !cursor_hidden,
            shm_surface_count,
            dmabuf_surface_count,
            toplevel_dmabuf_count: toplevel_dmabufs.len(),
            candidate_matches_scene,
            // Set per target output below (ADR-0273, ADR-0274).
            output_transform: tessera_primitives::Transform::Normal,
            output_pipeline: tessera_desktop::output::ColorPipeline::Sdr,
        };
        let mut candidate = (candidate_matches_scene && dmabuf_surface_count == 1)
            .then(|| toplevel_dmabufs.pop())
            .flatten();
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
            && sets.shm.is_empty()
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

        let overlay = (tessera_composite::presentation::overlay_plan_permitted(&primary)
            && (self.overlay_offload_enabled || log::log_enabled!(log::Level::Debug)))
        .then(|| {
            self.plan_overlay_layer(
                &sets,
                windows,
                physical_size,
                logical_size,
                scale,
                cursor_hidden,
                client_cursor_on_hw_plane,
                frame_capture_pending,
            )
        });
        if !self.overlay_offload_enabled
            && let Some(audit) = &overlay
            && audit.plan.rejection().is_none()
        {
            let candidate = sets
                .dmabuf
                .iter()
                .find(|frame| Some(frame.id) == audit.plan.candidate_surface_id());
            if let (Some(surface), Some(output)) = (candidate, audit.output.as_deref()) {
                let layer = tessera_platform::host::OverlayLayer {
                    surface,
                    output,
                    target: audit.target,
                    zpos: audit.plan.zpos(),
                    underlay: false,
                    primary_zpos: None,
                };
                if let Err(error) = self.host.probe_overlay(&layer)
                    && let Some(window) = audit.plan.window()
                {
                    self.overlay_rejections.record(
                        tessera_composite::presentation::OverlayProofKey::new(
                            window,
                            surface,
                            output,
                            audit.target,
                            audit.plan.zpos(),
                        ),
                    );
                    self.overlay_telemetry.record_rejection(
                        self.host.name(),
                        tessera_composite::presentation::OverlayRejectReason::KmsRejected,
                        true,
                    );
                    log::debug!(
                        "{}: overlay TEST_ONLY rejected for {output}: {error}",
                        self.host.name()
                    );
                }
            }
        }
        let underlay = if tessera_composite::presentation::overlay_plan_permitted(&primary)
            && self.underlay_offload_enabled
            && !mirror_present
            && overlay
                .as_ref()
                .is_none_or(|audit| audit.plan.rejection().is_some())
        {
            let mut tracker = std::mem::take(&mut self.underlay_activity);
            let result = self.plan_underlay_layer(
                &mut tracker,
                &sets,
                windows,
                physical_size,
                scale,
                frame_capture_pending,
                mirror_present,
            );
            self.underlay_activity = tracker;
            result
        } else {
            None
        };
        OutputLayerPlans {
            primary,
            scanout_target,
            direct_targets,
            overlay,
            underlay,
        }
    }

    /// Evaluate visible opaque dma-buf subsurfaces for KMS underlay offload
    /// with Primary hole-punching (ADR-0277, `[INV-ARCH-172]`).
    #[allow(clippy::too_many_arguments)]
    fn plan_underlay_layer(
        &self,
        underlay_activity: &mut tessera_composite::presentation::UnderlayActivityTracker,
        sets: &tessera_wayland::DesktopFrameSets<'_>,
        windows: &[tessera_desktop::window::Window],
        physical_size: (u32, u32),
        scale: f32,
        frame_capture_pending: bool,
        mirror_present: bool,
    ) -> Option<UnderlayAudit> {
        let live_ids: Vec<usize> = sets.dmabuf.iter().map(|frame| frame.id).collect();
        underlay_activity.retain_surfaces(&live_ids);
        if sets.dmabuf.is_empty() {
            return None;
        }
        let outputs = self.server.output_infos();
        let planes = self.host.overlay_planes();
        let backdrop_plan = backdrop::plan(
            self.shell.design().material,
            self.shell.backdrop_bodies(),
            scale,
            physical_size,
        );
        let now = std::time::Instant::now();
        let session_locked = self.server.session_locked();
        let capture_pending = frame_capture_pending
            || self.pending_capture.is_some()
            || self.pending_interaction_domain_capture.is_some();
        let screenshot_freeze = self.screenshot_freeze.armed;
        let transition_pending = self.server.transitions_pending();
        let overview_active = self.shell.overview_active();
        let window_switcher_active = self.shell.window_switcher_active();

        // Walk windows topmost-first so the most prominent active video wins.
        for window in windows.iter().rev() {
            let window_surface_count = sets
                .dmabuf
                .iter()
                .filter(|frame| frame.window == Some(window.id))
                .count()
                + sets
                    .shm
                    .iter()
                    .filter(|frame| frame.window == Some(window.id))
                    .count();
            // Single-surface topmost windows are evaluated by overlay offload
            // above Primary only when overlay offload is enabled; when overlay
            // offload is off (the default per ADR-0286), let them fall through
            // to video underlay below Primary instead of dropping into GPU
            // composition.
            let is_topmost = windows.last().map(|w| w.id) == Some(window.id);
            if self.overlay_offload_enabled && is_topmost && window_surface_count <= 1 {
                continue;
            }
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
                    info.kind.is_physical() && !info.role.is_mirror() && {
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
                let plane = planes.iter().find(|plane| {
                    plane.output == output_info.connector && plane.supports_underlay()
                });
                let primary_alpha_supported = plane.is_some_and(|plane| {
                    let Some(output_target) = self.output_targets.get(&output_info.connector)
                    else {
                        return false;
                    };
                    let Some(target_modifier) = output_target.surface.dmabuf_modifier() else {
                        return false;
                    };
                    let alpha_fourcc = match output_target.format {
                        optics_gfx::Format::Rgb10a2Unorm => 0x3033_4241, // ABGR2101010
                        optics_gfx::Format::Rgba8Unorm => 0x3432_4241,   // ABGR8888
                        _ => 0x3432_5241,                                // ARGB8888
                    };
                    plane.supports_primary_alpha(alpha_fourcc, target_modifier)
                });
                let underlay_zpos = plane.and_then(|plane| plane.underlay_zpos);
                let primary_zpos = plane.and_then(|plane| plane.primary_zpos_for_underlay);
                let kms_rejected = self.overlay_rejections.is_rejected(
                    &tessera_composite::presentation::OverlayProofKey::new(
                        window.id,
                        frame,
                        &output_info.connector,
                        local_target,
                        underlay_zpos,
                    ),
                );
                let plan = tessera_composite::presentation::plan_underlay(
                    tessera_composite::presentation::UnderlaySceneFacts {
                        session_locked,
                        capture_pending,
                        screenshot_freeze,
                        transition_pending,
                        overview_active,
                        window_switcher_active,
                        mirror_present,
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
                    tessera_composite::presentation::UnderlayPlaneFacts {
                        underlay_zpos,
                        primary_zpos,
                        primary_alpha_supported,
                        format_supported: plane.is_some_and(|plane| {
                            plane
                                .formats
                                .iter()
                                .any(|format| format.fourcc == frame.drm_format)
                        }),
                        modifier_supported: plane
                            .is_some_and(|plane| plane.supports(frame.drm_format, frame.modifier)),
                        kms_rejected,
                    },
                );
                if plan.is_accepted() {
                    return Some(UnderlayAudit {
                        plan,
                        output: Some(output_info.connector.clone()),
                        target: local_target,
                    });
                }
            }
        }
        None
    }

    #[allow(clippy::too_many_arguments)]
    fn plan_overlay_layer(
        &self,
        sets: &tessera_wayland::DesktopFrameSets<'_>,
        windows: &[tessera_desktop::window::Window],
        physical_size: (u32, u32),
        logical_size: (u32, u32),
        scale: f32,
        cursor_hidden: bool,
        client_cursor_on_hw_plane: bool,
        frame_capture_pending: bool,
    ) -> OverlayAudit {
        let Some(window) = windows.last() else {
            return OverlayAudit {
                plan: tessera_composite::presentation::plan_overlay(
                    OverlaySceneFacts {
                        output: self.server.output_logical_rect(),
                        ..Default::default()
                    },
                    None,
                    None,
                    OverlayPlaneFacts::default(),
                ),
                output: None,
                target: tessera_primitives::Rect::new(0, 0, 0, 0),
            };
        };
        let target = tessera_primitives::Rect {
            origin: window.position,
            size: window.size,
        };
        let output_infos = self.server.output_infos();
        let (output_rect, output_name) = output_infos
            .iter()
            .find(|info| {
                let output = info.geometry.logical_rect();
                target.origin.x >= output.origin.x
                    && target.origin.y >= output.origin.y
                    && target.origin.x.saturating_add(target.size.w)
                        <= output.origin.x.saturating_add(output.size.w)
                    && target.origin.y.saturating_add(target.size.h)
                        <= output.origin.y.saturating_add(output.size.h)
            })
            .map(|info| (info.geometry.logical_rect(), Some(info.connector.clone())))
            .unwrap_or_else(|| (self.server.output_logical_rect(), None));

        let mut dmabuf = None;
        let mut dmabuf_count = 0;
        for frame in &sets.dmabuf {
            if frame.window == Some(window.id) {
                dmabuf_count += 1;
                dmabuf = Some(frame);
            }
        }
        let shm_count = sets
            .shm
            .iter()
            .filter(|frame| frame.window == Some(window.id))
            .count();
        let candidate_is_topmost = windows.last().map(|window| window.id) == Some(window.id);
        let candidate = (dmabuf_count == 1).then_some(dmabuf).flatten();

        let physical_target =
            logical_rect_to_physical(target, scale, physical_size.0, physical_size.1);
        // The plane must reproduce exactly what composition draws: the
        // surface's composited rect is the window rect, and plane SRC can
        // express its buffer mapping. Scaling between the two is accepted
        // here and proven by TEST_ONLY (ADR-0270).
        // Overlay SRC/CRTC programming does not compose with an output
        // transform yet: a transformed output composites (ADR-0273).
        let output_transformed = output_name.as_deref().is_some_and(|name| {
            output_infos.iter().any(|info| {
                info.connector == name
                    && info.geometry.transform != tessera_primitives::Transform::Normal
            })
        });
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
        let color_managed = candidate.is_some_and(|frame| frame.color.is_some());
        let mut plane_facts = self.overlay_plane_facts(output_name.as_deref(), candidate);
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
            (Some(frame), Some(output)) => self.overlay_rejections.is_rejected(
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
                session_locked: self.server.session_locked(),
                capture_pending: frame_capture_pending
                    || self.pending_capture.is_some()
                    || self.pending_interaction_domain_capture.is_some(),
                screenshot_freeze: self.screenshot_freeze.armed,
                transition_pending: self.server.transitions_pending(),
                overview_active: self.shell.overview_active(),
                window_switcher_active: self.shell.window_switcher_active(),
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
                        .len(),
                chrome_overlaps_candidate,
                software_cursor_overlaps_candidate: software_cursor_visible,
                output: output_rect,
            },
            Some(OverlaySurfaceFacts {
                window: window.id,
                target,
                opaque,
                source,
                // The outer shadow stays in Primary around the opaque overlay
                // rect (ADR-0269); only pixel-modulating feedback blocks.
                scene_feedback: tessera_composite::window_modulates_own_pixels(window),
                color_managed,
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

    fn overlay_plane_facts(
        &self,
        output: Option<&str>,
        candidate: Option<&tessera_primitives::SurfaceDmabuf>,
    ) -> OverlayPlaneFacts {
        let planes = self.host.overlay_planes();
        let plane = output.and_then(|output| planes.iter().find(|plane| plane.output == output));
        let format_supported = candidate.is_some_and(|candidate| {
            plane.is_some_and(|plane| {
                plane
                    .formats
                    .iter()
                    .any(|format| format.fourcc == candidate.drm_format)
            })
        });
        let modifier_supported = candidate.is_some_and(|candidate| {
            plane.is_some_and(|plane| plane.supports(candidate.drm_format, candidate.modifier))
        });
        OverlayPlaneFacts {
            available: plane.is_some(),
            format_supported,
            modifier_supported,
            // Driver default order keeps cursor above overlay; an explicit
            // zpos is chosen only when the cursor plane's value is known.
            // The backend still validates the range in TEST_ONLY.
            zpos: None,
            kms_rejected: false,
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

    /// Remember that the kernel refused the active overlay configuration so
    /// the planner does not offer it again until something about it changes
    /// (ADR-0270). Call before deactivating the overlay.
    pub(super) fn remember_overlay_rejection(
        &mut self,
        surface: &tessera_primitives::SurfaceDmabuf,
    ) {
        if let Some(active) = self.overlay_state.active() {
            let key = tessera_composite::presentation::OverlayProofKey::new(
                active.window,
                surface,
                &active.output,
                active.target,
                active.zpos,
            );
            self.overlay_rejections.record(key);
        }
    }
}
