use super::*;

pub(super) struct GroupPassCtx<'a> {
    pub(super) cursor_hidden: bool,
    pub(super) cursor_shape: u32,
    pub(super) client_cursor_on_hw_plane: bool,
    pub(super) mirror_cursor_dirty: bool,
    pub(super) changed_overlay_surfaces: &'a [usize],
    pub(super) window_switcher: Option<&'a tessera_shell::component::WindowSwitcherPresentation>,
    pub(super) acquire_timeout_ns: u64,
    pub(super) groups: &'a [tessera_desktop::output::PresentationGroup],
    pub(super) primary: Option<&'a str>,
    pub(super) mirrored_sources: &'a std::collections::BTreeSet<String>,
    pub(super) color_scheme: tessera_desktop::settings::ColorScheme,
    pub(super) shadow_style: tessera_desktop::window::WindowShadowStyle,
    pub(super) vista_active: bool,
    pub(super) vista_progress: f32,
    pub(super) vista_layout: Option<std::sync::Arc<tessera_shell::layout::vista::VistaLayout>>,
    pub(super) wallpaper_occluded: bool,
    pub(super) model_active: bool,
    pub(super) drew_preview_sources: bool,
    pub(super) special_full: bool,
    pub(super) shell_composes: bool,
    pub(super) software_cursor: bool,
    pub(super) explicit_sync: bool,
    pub(super) cursor: (f32, f32),
    pub(super) target_primary_damage: &'a FrameDamage,
    pub(super) startup_foreground: Option<Vec<tessera_primitives::Rect>>,
    pub(super) active_overlays: &'a std::collections::BTreeMap<
        String,
        (
            tessera_composite::presentation::AuxPlanePlacement,
            tessera_primitives::SurfaceDmabuf,
        ),
    >,
}

pub(super) struct GroupPassOutcome {
    pub(super) targets: std::collections::BTreeMap<String, OutputTarget>,
    pub(super) blocked_groups: Vec<Vec<String>>,
    pub(super) submitted_groups: Vec<Vec<String>>,
    pub(super) presented_sources: Vec<(String, Option<std::num::NonZeroU64>)>,
    pub(super) committed_fences: Vec<CompletionFence>,
    pub(super) transient_retry: Option<RetryWait>,
    pub(super) any_permanent_failure: bool,
    pub(super) cursor_fallback: bool,
    pub(super) reconfigured_or_inactive: bool,
    pub(super) rejected_overlay_outputs: Vec<(String, bool)>,
    pub(super) began_renderer_frame: bool,
}

impl CompositorRuntime<'_> {
    pub(super) fn render_output_group_passes(
        &mut self,
        ctx: GroupPassCtx<'_>,
        mut targets: std::collections::BTreeMap<String, OutputTarget>,
    ) -> Result<GroupPassOutcome, Box<dyn std::error::Error>> {
        let mut outcome = GroupPassOutcome {
            targets: std::collections::BTreeMap::new(),
            blocked_groups: Vec::new(),
            submitted_groups: Vec::new(),
            presented_sources: Vec::new(),
            committed_fences: Vec::new(),
            transient_retry: None,
            any_permanent_failure: false,
            cursor_fallback: false,
            reconfigured_or_inactive: false,
            rejected_overlay_outputs: Vec::new(),
            began_renderer_frame: false,
        };

        for group in ctx.groups.iter() {
            if group
                .outputs
                .iter()
                .any(|connector| self.host.output_presentation_pending(connector))
            {
                outcome.blocked_groups.push(group.outputs.clone());
                continue;
            }

            let plan = plan_group_render(
                &group.outputs,
                self.server.output_infos(),
                |output| {
                    if self.bypass.plane_state.is_direct(&output.connector) {
                        return None;
                    }
                    let target = targets.get(&output.connector)?;
                    if ctx.special_full {
                        return Some(FrameDamage::Full);
                    }
                    let damage = if target.needs_present
                        || matches!(ctx.target_primary_damage, FrameDamage::Full)
                    {
                        Some(FrameDamage::Full)
                    } else {
                        let source = self.host.output_source_rect(&output.connector)?;
                        target_damage_frame(
                            ctx.target_primary_damage,
                            source,
                            drawing_size(output, target.mode),
                        )
                    }?;
                    // Chrome is composited on the primary only; its frosted /
                    // glass bodies repaint when anything they sample changed (ADR-0253).
                    if ctx.primary == Some(output.connector.as_str())
                        && let Some(backdrop) = backdrop::plan_desktop(
                            &self.shell,
                            self.server,
                            output.geometry.scale.as_f32().max(0.01),
                            target.mode,
                        )
                    {
                        Some(backdrop.widen(damage))
                    } else {
                        Some(damage)
                    }
                },
                |connector| {
                    targets
                        .get(connector)
                        .is_some_and(|target| target.needs_present)
                },
                ctx.mirror_cursor_dirty,
                |source| {
                    targets
                        .get(source)
                        .is_some_and(|target| target.last_source_export.is_some())
                },
            );
            if plan.sources.is_empty() && plan.mirrors.is_empty() {
                self.present_overlay_only_group(&ctx, &group.outputs, &mut outcome);
                continue;
            }
            if !outcome.began_renderer_frame {
                self.renderer.begin_frame();
                outcome.began_renderer_frame = true;
            }
            let active_connectors: Vec<String> = plan
                .sources
                .iter()
                .map(|(connector, _)| connector.clone())
                .chain(plan.mirrors.iter().cloned())
                .collect();
            let mut group_targets = GroupTargets::take_from(&mut targets, &active_connectors);
            let mut permanently_failed = std::collections::BTreeSet::new();

            {
                let mut submitted_frames: Vec<(usize, optics_gfx::SubmittedFrame<'_>)> =
                    Vec::with_capacity(active_connectors.len());
                let mut rendered_sources: Vec<RenderedSource> =
                    Vec::with_capacity(plan.sources.len());
                let mut mirror_commits: Vec<RenderTargetCommit> =
                    Vec::with_capacity(plan.mirrors.len());
                let mut mirror_updates: Vec<(
                    usize,
                    std::rc::Rc<optics_gfx::DmabufLease>,
                    Option<tessera_primitives::Rect>,
                )> = Vec::with_capacity(plan.mirrors.len());
                let GroupTargets {
                    meta,
                    canvases,
                    surfaces,
                } = &mut group_targets;

                let mut group_ok = self.render_group_sources(
                    &ctx,
                    &plan.sources,
                    meta,
                    canvases,
                    surfaces,
                    &mut submitted_frames,
                    &mut rendered_sources,
                    &mut permanently_failed,
                    &mut outcome.transient_retry,
                )?;
                if group_ok {
                    group_ok = self.render_group_mirrors(
                        &ctx,
                        &targets,
                        &plan.mirrors,
                        &rendered_sources,
                        meta,
                        canvases,
                        surfaces,
                        &mut MirrorPassAccum {
                            submitted_frames: &mut submitted_frames,
                            mirror_commits: &mut mirror_commits,
                            mirror_updates: &mut mirror_updates,
                            permanently_failed: &mut permanently_failed,
                            transient_retry: &mut outcome.transient_retry,
                        },
                    )?;
                }
                if group_ok && (!rendered_sources.is_empty() || !mirror_commits.is_empty()) {
                    self.commit_group_targets(
                        &ctx,
                        rendered_sources,
                        mirror_commits,
                        mirror_updates,
                        submitted_frames,
                        meta,
                        &mut permanently_failed,
                        &mut outcome,
                    );
                }
            }

            if !permanently_failed.is_empty() {
                outcome.any_permanent_failure = true;
            }
            group_targets.return_to(&mut targets, &permanently_failed);
        }
        outcome.targets = targets;
        Ok(outcome)
    }

    fn present_overlay_only_group(
        &mut self,
        ctx: &GroupPassCtx<'_>,
        group_outputs: &[String],
        outcome: &mut GroupPassOutcome,
    ) {
        if ctx.changed_overlay_surfaces.is_empty() {
            return;
        }
        for (active, surface) in ctx.active_overlays.values().filter(|(active, _)| {
            group_outputs.contains(&active.output)
                && ctx.changed_overlay_surfaces.contains(&active.surface_id)
        }) {
            match self.try_present_overlay_only(active, surface) {
                super::super::scanout::OverlayOnlyOutcome::Submitted(kms_fence) => {
                    outcome.committed_fences.push(kms_fence);
                    outcome
                        .presented_sources
                        .push((active.output.clone(), None));
                    outcome.submitted_groups.push(vec![active.output.clone()]);
                }
                super::super::scanout::OverlayOnlyOutcome::Rejected { remember } => {
                    outcome
                        .rejected_overlay_outputs
                        .push((active.output.clone(), remember));
                }
                super::super::scanout::OverlayOnlyOutcome::CursorFallback => {
                    outcome.cursor_fallback = true;
                }
                super::super::scanout::OverlayOnlyOutcome::ReconfiguredOrInactive => {
                    outcome.reconfigured_or_inactive = true;
                }
                super::super::scanout::OverlayOnlyOutcome::Busy => {
                    outcome.transient_retry = Some(RetryWait::BackendEvent);
                }
            }
        }
    }

    fn render_group_sources<'t>(
        &mut self,
        ctx: &GroupPassCtx<'_>,
        sources: &[(String, FrameDamage)],
        meta: &mut [TargetMeta],
        canvases: &mut [optics_gfx::Canvas],
        surfaces: &'t [optics_gfx::Surface],
        submitted_frames: &mut Vec<(usize, optics_gfx::SubmittedFrame<'t>)>,
        rendered_sources: &mut Vec<RenderedSource>,
        permanently_failed: &mut std::collections::BTreeSet<String>,
        transient_retry: &mut Option<RetryWait>,
    ) -> Result<bool, Box<dyn std::error::Error>> {
        let GroupPassCtx {
            window_switcher,
            acquire_timeout_ns,
            primary,
            color_scheme,
            shadow_style,
            vista_active,
            vista_progress,
            ref vista_layout,
            wallpaper_occluded,
            shell_composes,
            explicit_sync,
            target_primary_damage,
            ref startup_foreground,
            active_overlays,
            ..
        } = *ctx;
        let mut group_ok = true;
        // 1. Extended/source targets in this group.
        for (connector, target_current_damage) in sources {
            let Some(idx) = meta.iter().position(|m| m.connector == *connector) else {
                group_ok = false;
                break;
            };
            let target_mode = meta[idx].mode;
            let Some((output_transform, rotated, mode, logical_size, scale, origin)) = self
                .server
                .output_infos()
                .iter()
                .find(|o| o.connector == *connector)
                .map(|output| {
                    let output_transform = output.geometry.transform;
                    let rotated = output_transform != tessera_primitives::Transform::Normal;
                    // Drawing space: upright for a transformed output, whose
                    // retained composition is then drawn once under the
                    // transform into the mode-sized target (ADR-0273).
                    let mode = drawing_size(output, target_mode);
                    let logical = output.geometry.logical_size();
                    let logical_size = (logical.w.max(1) as u32, logical.h.max(1) as u32);
                    let scale = output.geometry.scale.as_f32().max(0.01);
                    let origin = output.geometry.logical_origin;
                    (output_transform, rotated, mode, logical_size, scale, origin)
                })
            else {
                permanently_failed.insert(connector.clone());
                group_ok = false;
                break;
            };
            let upright_reset = rotated
                && !meta[idx].upright.as_ref().is_some_and(|upright| {
                    upright.valid && upright.size == mode && upright.transform == output_transform
                });
            if !rotated {
                meta[idx].upright = None;
            } else if upright_reset {
                match optics_gfx::Image::render_target(
                    self.device,
                    mode.0,
                    mode.1,
                    meta[idx].format,
                ) {
                    Ok(image) => {
                        meta[idx].upright = Some(super::state::UprightComposition {
                            image,
                            size: mode,
                            transform: output_transform,
                            valid: false,
                        });
                    }
                    Err(error) => {
                        log::warn!(
                            "{}: upright composition for transformed {connector} failed: {error}",
                            self.host.name()
                        );
                        permanently_failed.insert(connector.clone());
                        group_ok = false;
                        break;
                    }
                }
            }
            let drawing_damage = if upright_reset {
                &FrameDamage::Full
            } else {
                target_current_damage
            };
            // The exact physical delta handed to the ring is also
            // the basis for telemetry. A primed startup slot can
            // require much less than the initial logical full damage.
            let target_delta = scanout_damage(
                drawing_damage,
                output_transform,
                target_mode,
                scale,
                startup_foreground.as_deref(),
            );
            let gfx_damage = target_delta.to_gfx_damage();
            let acquire_start = std::time::Instant::now();
            let acquire_result =
                surfaces[idx].begin_frame_timeout_with_damage(acquire_timeout_ns, &gfx_damage);
            self.active_frame_profile.stages.acquire_us =
                self.active_frame_profile.stages.acquire_us.saturating_add(
                    tessera_composite::presentation::duration_to_us(acquire_start.elapsed()),
                );
            let mut frame = match acquire_result {
                Ok(frame) => frame,
                Err(error) => {
                    log::debug!(
                        "{}: target frame unavailable for {connector}: {error}",
                        self.host.name()
                    );
                    if error.0 == optics_gfx::sys::optics_gfx_result::OPTICS_GFX_ERROR_BUSY {
                        *transient_retry = Some(RetryWait::BackendEvent);
                    } else if error.0
                        == optics_gfx::sys::optics_gfx_result::OPTICS_GFX_ERROR_TIMEOUT
                    {
                        transient_retry.get_or_insert(RetryWait::Deadline);
                    } else {
                        permanently_failed.insert(connector.clone());
                    }
                    group_ok = false;
                    break;
                }
            };
            // A pass may now modify the prepared slot even if the KMS
            // commit fails later. A retry must use normal damage repair.
            self.damage.startup_backdrop = None;
            let repaint = match frame.repaint_scope() {
                Ok(scope) => {
                    let dmg = FrameDamage::for_canvas_repaint(scope);
                    if matches!(dmg, FrameDamage::Full) {
                        self.active_frame_profile
                            .flags
                            .insert(tessera_composite::presentation::FrameFlags::DAMAGE_FULL);
                    }
                    dmg
                }
                Err(error) => {
                    log::warn!(
                        "{}: repaint_scope query failed for {connector}: {error}",
                        self.host.name()
                    );
                    FrameDamage::Full
                }
            };
            use gpu_timing::CpuStage;
            let mut cpu = gpu_timing::CpuRecording::start();
            let gpu_sample = meta[idx].gpu_timing.begin(
                &frame,
                connector,
                &target_delta,
                &repaint,
                self.damage.client_damage.assessment_sequence(),
                &mut self.active_frame_profile.pixels,
            );
            let gpu = gpu_sample.is_some();
            gpu_timing::begin(gpu, &frame, c"recorded");
            cpu.end_stage(CpuStage::Queries);
            // The scanout slot's own history (physical); a transformed
            // output draws only this frame's upright damage into its
            // retained composition, then copies the slot's history.
            let target_canvas_damage = frame_damage_scope(&repaint, target_mode);
            let canvas_damage = if rotated {
                frame_damage_scope(drawing_damage, mode)
            } else {
                target_canvas_damage.clone()
            };
            let chrome_in_damage_scope = if canvas_damage.is_empty() {
                true
            } else {
                canvas_damage.iter().any(|area| {
                    self.shell
                        .chrome_intersects_render_area(*area, scale, logical_size)
                })
            };
            let output_offloaded_layer = active_overlays
                .get(connector)
                .map(|(active, _)| OffloadedSceneLayer::from_placement(active));
            let is_primary = primary == Some(connector.as_str());
            // Collect the desktop frame lists once for this output so
            // backdrop capture and main output draw share one
            // O(windows × surfaces) occlusion pass.
            let prepared_desktop = (!vista_active && window_switcher.is_none())
                .then(|| PreparedDesktopFrames::collect(self.server));
            // The backdrop beneath frosted / glass chrome (ADR-0253),
            // captured and filtered at this pass boundary.
            let backdrop_plan = if is_primary
                && ((shell_composes && chrome_in_damage_scope)
                    || self.server.shell_panel_presented())
            {
                backdrop::plan_desktop(&self.shell, self.server, scale, mode)
                    .and_then(|plan| plan.restrict_to(&canvas_damage))
            } else {
                None
            };
            let namespace = target_namespace(connector);
            cpu.end_stage(CpuStage::Scene);
            let backdrop_slab = capture_source_backdrop(
                &mut self.backdrop,
                &mut frame,
                SourceBackdropEnv {
                    canvas: &mut canvases[idx],
                    device: self.device,
                    wallpaper: &mut self.wallpaper,
                    renderer: self.renderer,
                    server: self.server,
                    windows: &self.windows,
                    all_windows: &self.all_windows,
                    clear: self.clear,
                    cpu: &mut cpu,
                },
                SourceBackdropArgs {
                    namespace,
                    backdrop_plan: backdrop_plan.as_ref(),
                    prepared_desktop: prepared_desktop.as_ref(),
                    output_offloaded_layer,
                    origin,
                    logical_size,
                    color_scheme,
                    shadow_style,
                    vista_active,
                    vista_progress,
                    vista_layout: vista_layout.as_deref(),
                    window_switcher,
                    scale,
                    wallpaper_occluded,
                    gpu,
                },
            );
            let workspace_glow_output = self.workspace_glow.prepare(
                connector,
                self.device,
                &frame,
                mode.0,
                mode.1,
                scale,
                std::time::Instant::now(),
                self.config.as_ref().is_some_and(|c| c.ui.reduced_motion),
            );
            cpu.end_stage(CpuStage::Filter);
            let render_start = std::time::Instant::now();
            let mut shell_submit_us: u32 = 0;
            let mut submit_elapsed_us: u32 = 0;
            let submitted = draw_and_submit_source_target(
                SourceDrawEnv {
                    device: self.device,
                    renderer: self.renderer,
                    server: self.server,
                    all_windows: &self.all_windows,
                    wallpaper: &mut self.wallpaper,
                    shell: &mut self.shell,
                    cursor_cache: &mut self.cursor_cache,
                    clear: self.clear,
                    damage: &self.damage,
                    canvas: &mut canvases[idx],
                    meta_entry: &mut meta[idx],
                },
                frame,
                SourcePassParams {
                    connector,
                    origin,
                    logical_size,
                    target_mode,
                    mode,
                    scale,
                    output_transform,
                    rotated,
                    upright_reset,
                    canvas_damage,
                    target_canvas_damage,
                    backdrop_plan: backdrop_plan.as_ref(),
                    backdrop_slab: backdrop_slab.as_ref(),
                    workspace_glow_output: workspace_glow_output.as_ref(),
                    prepared_desktop: prepared_desktop.as_ref(),
                    output_offloaded_layer,
                    is_primary,
                    shell_composes,
                    chrome_in_damage_scope,
                    gpu,
                    gpu_sample,
                    target_primary_damage,
                    target_delta: &target_delta,
                    repaint: &repaint,
                    ctx,
                },
                SourcePassTimings {
                    cpu: &mut cpu,
                    shell_submit_us: &mut shell_submit_us,
                    submit_elapsed_us: &mut submit_elapsed_us,
                },
            );
            let total_render_block_us =
                tessera_composite::presentation::duration_to_us(render_start.elapsed());
            self.active_frame_profile.stages.shell_us = self
                .active_frame_profile
                .stages
                .shell_us
                .saturating_add(shell_submit_us);
            self.active_frame_profile.stages.submit_us = self
                .active_frame_profile
                .stages
                .submit_us
                .saturating_add(submit_elapsed_us);
            self.active_frame_profile.stages.render_us =
                self.active_frame_profile.stages.render_us.saturating_add(
                    total_render_block_us
                        .saturating_sub(shell_submit_us)
                        .saturating_sub(submit_elapsed_us),
                );
            let submitted = match submitted {
                Ok(submitted) => submitted,
                Err(error) => {
                    log::warn!(
                        "{}: target render failed for {connector}; rebuilding next frame: {error}",
                        self.host.name()
                    );
                    permanently_failed.insert(connector.clone());
                    group_ok = false;
                    break;
                }
            };
            let export_begin = gpu_sample
                .filter(|_| log::log_enabled!(target: gpu_timing::CPU_TARGET, log::Level::Trace))
                .map(|_| tessera_wayland::monotonic_ns() / 1_000);
            let export_start = std::time::Instant::now();
            let export_result = export_target_dmabuf(&surfaces[idx], explicit_sync);
            let export_times =
                export_begin.map(|begin| (begin, tessera_wayland::monotonic_ns() / 1_000));
            self.active_frame_profile.stages.submit_us =
                self.active_frame_profile.stages.submit_us.saturating_add(
                    tessera_composite::presentation::duration_to_us(export_start.elapsed()),
                );
            let exported = match export_result {
                Ok(exported) => exported,
                Err(error) => {
                    log::warn!(
                        "{}: target export failed for {connector}: {error}",
                        self.host.name()
                    );
                    if error.0 == optics_gfx::sys::optics_gfx_result::OPTICS_GFX_ERROR_BUSY {
                        *transient_retry = Some(RetryWait::BackendEvent);
                    } else {
                        permanently_failed.insert(connector.clone());
                    }
                    group_ok = false;
                    break;
                }
            };
            submitted_frames.push((idx, submitted));
            rendered_sources.push(RenderedSource {
                export_times,
                connector: connector.clone(),
                target_idx: idx,
                format: meta[idx].format,
                color_pipeline: meta[idx].color_pipeline,
                dmabuf: exported.dmabuf,
                lease: std::rc::Rc::new(exported.lease),
                origin,
                scale,
                // The exported target is mode-sized; a transformed
                // output's damage is rotated into it (ADR-0273).
                mode: target_mode,
                source_damage: if rotated {
                    rotate_frame_damage(drawing_damage, output_transform, target_mode)
                } else {
                    target_current_damage.clone()
                },
                gpu_sample,
            });
        }
        Ok(group_ok)
    }

    fn render_group_mirrors<'t>(
        &mut self,
        ctx: &GroupPassCtx<'_>,
        targets: &std::collections::BTreeMap<String, OutputTarget>,
        mirrors: &[String],
        rendered_sources: &[RenderedSource],
        meta: &mut [TargetMeta],
        canvases: &mut [optics_gfx::Canvas],
        surfaces: &'t [optics_gfx::Surface],
        accum: &mut MirrorPassAccum<'_, 't>,
    ) -> Result<bool, Box<dyn std::error::Error>> {
        let MirrorPassAccum {
            submitted_frames,
            mirror_commits,
            mirror_updates,
            permanently_failed,
            transient_retry,
        } = accum;
        let GroupPassCtx {
            cursor_hidden,
            cursor_shape,
            acquire_timeout_ns,
            software_cursor,
            explicit_sync,
            cursor,
            mirror_cursor_dirty,
            ..
        } = *ctx;
        let mut group_ok = true;
        // 2. Mirror targets in this group: sample cached source target
        //    with projected partial damage (ADR-0250, `[INV-ARCH-160]`).
        if group_ok {
            for connector in mirrors {
                let Some(idx) = meta.iter().position(|m| m.connector == *connector) else {
                    group_ok = false;
                    break;
                };
                let Some((source_connector, (fx, fy, fw, fh))) = self
                    .server
                    .output_infos()
                    .iter()
                    .find(|o| o.connector == *connector)
                    .and_then(|o| Some((o.role.mirror_source()?, o.content_fraction())))
                else {
                    if self
                        .server
                        .output_infos()
                        .iter()
                        .all(|o| o.connector != *connector)
                    {
                        permanently_failed.insert(connector.clone());
                    }
                    group_ok = false;
                    break;
                };
                let source_view = if let Some(source) = rendered_sources
                    .iter()
                    .find(|source| source.connector == source_connector)
                {
                    MirrorSourceView {
                        fd: &source.dmabuf.fd,
                        acquire_fence: source.dmabuf.acquire_fence.as_ref(),
                        width: source.dmabuf.width,
                        height: source.dmabuf.height,
                        stride: source.dmabuf.stride,
                        modifier: source.dmabuf.modifier,
                        format: source.format,
                        color_pipeline: source.color_pipeline,
                        origin: source.origin,
                        scale: source.scale,
                        mode: source.mode,
                        lease: &source.lease,
                        source_damage: Some(&source.source_damage),
                    }
                } else if let Some(retained) = targets
                    .get(source_connector)
                    .and_then(|target| target.last_source_export.as_ref())
                {
                    MirrorSourceView {
                        fd: &retained.fd,
                        acquire_fence: retained.acquire_fence.as_ref(),
                        width: retained.width,
                        height: retained.height,
                        stride: retained.stride,
                        modifier: retained.modifier,
                        format: retained.format,
                        color_pipeline: retained.color_pipeline,
                        origin: retained.origin,
                        scale: retained.scale,
                        mode: retained.mode,
                        lease: &retained.lease,
                        source_damage: None,
                    }
                } else {
                    group_ok = false;
                    break;
                };
                let mode = meta[idx].mode;
                let (dst_x, dst_y) = (fx * mode.0 as f32, fy * mode.1 as f32);
                let (dst_w, dst_h) = (fw * mode.0 as f32, fh * mode.1 as f32);
                let source_mode = source_view.mode;
                let fit = dst_w / source_mode.0.max(1) as f32;
                let cursor_draw = if !software_cursor && !cursor_hidden {
                    self.cursor_cache
                        .get(self.device, cursor_shape, source_view.scale)
                        .map(|cursor_sprite| {
                            let cursor_x = dst_x
                                + (cursor.0 - source_view.origin.x as f32)
                                    * source_view.scale
                                    * fit;
                            let cursor_y = dst_y
                                + (cursor.1 - source_view.origin.y as f32)
                                    * source_view.scale
                                    * fit;
                            let draw_x = cursor_x - cursor_sprite.xhot * fit;
                            let draw_y = cursor_y - cursor_sprite.yhot * fit;
                            let draw_w = cursor_sprite.width * fit;
                            let draw_h = cursor_sprite.height * fit;
                            let bounds = mirror_cursor_bounds(draw_x, draw_y, draw_w, draw_h, mode);
                            (cursor_sprite, draw_x, draw_y, draw_w, draw_h, bounds)
                        })
                } else {
                    None
                };
                let new_mirror_cursor_rect = cursor_draw.and_then(|(_, _, _, _, _, b)| b);
                let mirror_current_damage = compute_mirror_damage(
                    meta[idx].needs_present,
                    source_view.source_damage,
                    source_mode,
                    (dst_x, dst_y, dst_w, dst_h),
                    mode,
                    !software_cursor,
                    mirror_cursor_dirty,
                    meta[idx].last_mirror_cursor_rect,
                    new_mirror_cursor_rect,
                );
                if matches!(mirror_current_damage, FrameDamage::None) {
                    continue;
                }
                let source_lease = std::rc::Rc::clone(source_view.lease);
                meta[idx].import_cache.begin_frame();
                let meta = &mut meta[idx];
                let (image, pending_acquire_fence) = match meta.import_cache.get_or_import(
                    self.device,
                    TargetImportDesc {
                        fd: source_view.fd,
                        width: source_view.width,
                        height: source_view.height,
                        stride: source_view.stride,
                        modifier: source_view.modifier,
                        format: source_view.format,
                        color_pipeline: source_view.color_pipeline,
                        acquire_fence: source_view.acquire_fence,
                    },
                ) {
                    Ok(imported) => imported,
                    Err(error) => {
                        log::warn!(
                            "{}: cannot import source target for mirror {connector}: {error}",
                            self.host.name()
                        );
                        permanently_failed.insert(connector.clone());
                        group_ok = false;
                        break;
                    }
                };
                let mirror_gfx_damage = mirror_current_damage.to_gfx_damage();
                let mut frame = match surfaces[idx]
                    .begin_frame_timeout_with_damage(acquire_timeout_ns, &mirror_gfx_damage)
                {
                    Ok(frame) => frame,
                    Err(error) => {
                        log::debug!(
                            "{}: mirror target frame unavailable for {connector}: {error}",
                            self.host.name()
                        );
                        if error.0 == optics_gfx::sys::optics_gfx_result::OPTICS_GFX_ERROR_BUSY {
                            **transient_retry = Some(RetryWait::BackendEvent);
                        } else if error.0
                            == optics_gfx::sys::optics_gfx_result::OPTICS_GFX_ERROR_TIMEOUT
                        {
                            transient_retry.get_or_insert(RetryWait::Deadline);
                        } else {
                            permanently_failed.insert(connector.clone());
                        }
                        group_ok = false;
                        break;
                    }
                };
                let mirror_repaint = match frame.repaint_scope() {
                    Ok(scope) => FrameDamage::for_canvas_repaint(scope),
                    Err(error) => {
                        log::warn!(
                            "{}: mirror repaint_scope query failed for {connector}: {error}",
                            self.host.name()
                        );
                        FrameDamage::Full
                    }
                };
                let gpu_sample = meta.gpu_timing.begin(
                    &frame,
                    connector,
                    &mirror_current_damage,
                    &mirror_repaint,
                    self.damage.client_damage.assessment_sequence(),
                    &mut self.active_frame_profile.pixels,
                );
                let gpu = gpu_sample.is_some();
                let mirror_canvas_damage = frame_damage_scope(&mirror_repaint, mode);
                let render_start = std::time::Instant::now();
                let mut submit_elapsed_us: u32 = 0;
                let submitted = (|| -> Result<optics_gfx::SubmittedFrame<'_>, String> {
                    gpu_timing::begin(gpu, &frame, c"mirror");
                    let session = canvases[idx]
                        .begin_session(
                            &mut frame,
                            optics_gfx::CanvasPassOptions {
                                clear: Some(optics_gfx::rgba(0, 0, 0, 255)),
                                damage: mirror_canvas_damage,
                            },
                        )
                        .map_err(|error| error.to_string())?;
                    if let Some(fence) = pending_acquire_fence {
                        session
                            .wait_dmabuf_acquire(image, fence)
                            .map_err(|error| error.to_string())?;
                    }
                    session.draw_image_with(
                        image,
                        (dst_x, dst_y, dst_w, dst_h),
                        &optics_gfx::ImageDrawOpts {
                            opaque_only: true,
                            ..Default::default()
                        },
                    );
                    if let Some((cursor_sprite, draw_x, draw_y, draw_w, draw_h, _)) = cursor_draw {
                        session.draw_image(&cursor_sprite.image, draw_x, draw_y, draw_w, draw_h);
                    }
                    session.end().map_err(|error| error.to_string())?;
                    gpu_timing::end(gpu, &frame);
                    let submit_start = std::time::Instant::now();
                    let res = frame.submit().map_err(|error| error.to_string());
                    submit_elapsed_us =
                        tessera_composite::presentation::duration_to_us(submit_start.elapsed());
                    meta.gpu_timing.submitted(gpu_sample, submit_elapsed_us);
                    res
                })();
                let total_render_block_us =
                    tessera_composite::presentation::duration_to_us(render_start.elapsed());
                self.active_frame_profile.stages.submit_us = self
                    .active_frame_profile
                    .stages
                    .submit_us
                    .saturating_add(submit_elapsed_us);
                self.active_frame_profile.stages.render_us = self
                    .active_frame_profile
                    .stages
                    .render_us
                    .saturating_add(total_render_block_us.saturating_sub(submit_elapsed_us));
                let submitted = match submitted {
                    Ok(submitted) => submitted,
                    Err(error) => {
                        log::warn!(
                            "{}: mirror target render failed for {connector}; rebuilding next frame: {error}",
                            self.host.name()
                        );
                        permanently_failed.insert(connector.clone());
                        group_ok = false;
                        break;
                    }
                };
                let exported = match export_target_dmabuf(&surfaces[idx], explicit_sync) {
                    Ok(exported) => exported,
                    Err(error) => {
                        log::warn!(
                            "{}: mirror target export failed for {connector}: {error}",
                            self.host.name()
                        );
                        if error.0 == optics_gfx::sys::optics_gfx_result::OPTICS_GFX_ERROR_BUSY {
                            **transient_retry = Some(RetryWait::BackendEvent);
                        } else {
                            permanently_failed.insert(connector.clone());
                        }
                        group_ok = false;
                        break;
                    }
                };
                submitted_frames.push((idx, submitted));
                mirror_commits.push(RenderTargetCommit {
                    gpu_sample,
                    ..RenderTargetCommit::from_exported(connector.clone(), exported)
                });
                mirror_updates.push((idx, source_lease, new_mirror_cursor_rect));
            }
        }
        Ok(group_ok)
    }

    fn commit_group_targets(
        &mut self,
        ctx: &GroupPassCtx<'_>,
        rendered_sources: Vec<RenderedSource>,
        mirror_commits: Vec<RenderTargetCommit>,
        mirror_updates: Vec<(
            usize,
            std::rc::Rc<optics_gfx::DmabufLease>,
            Option<tessera_primitives::Rect>,
        )>,
        submitted_frames: Vec<(usize, optics_gfx::SubmittedFrame<'_>)>,
        meta: &mut [TargetMeta],
        permanently_failed: &mut std::collections::BTreeSet<String>,
        outcome: &mut GroupPassOutcome,
    ) {
        let GroupPassCtx {
            mirrored_sources,
            vista_progress,
            active_overlays,
            ..
        } = *ctx;
        let mut commit_batch = Vec::with_capacity(rendered_sources.len() + mirror_commits.len());
        let mut source_connectors = Vec::with_capacity(rendered_sources.len());
        let mut group_render_fences: Vec<OwnedFd> = Vec::with_capacity(rendered_sources.len());
        let mut pending_retained: Vec<(usize, RetainedSourceExport)> = Vec::new();
        for source in rendered_sources {
            if let Some(fence) = source.dmabuf.acquire_fence.as_ref()
                && let Ok(dup) = fence.try_clone()
            {
                group_render_fences.push(dup);
            }
            if mirrored_sources.contains(&source.connector)
                && let Ok(fd) = source.dmabuf.fd.try_clone()
            {
                let acquire_fence = source
                    .dmabuf
                    .acquire_fence
                    .as_ref()
                    .and_then(|fence| fence.try_clone().ok());
                pending_retained.push((
                    source.target_idx,
                    RetainedSourceExport {
                        fd,
                        acquire_fence,
                        width: source.dmabuf.width,
                        height: source.dmabuf.height,
                        stride: source.dmabuf.stride,
                        modifier: source.dmabuf.modifier,
                        format: source.format,
                        color_pipeline: source.color_pipeline,
                        origin: source.origin,
                        scale: source.scale,
                        mode: source.mode,
                        lease: std::rc::Rc::clone(&source.lease),
                    },
                ));
            }
            source_connectors.push((
                source.connector.clone(),
                source.gpu_sample,
                source.export_times,
            ));
            commit_batch.push(RenderTargetCommit {
                connector: source.connector,
                dmabuf: source.dmabuf,
                lease: source.lease,
                gpu_sample: source.gpu_sample,
            });
        }
        commit_batch.extend(mirror_commits);
        let committed_group_outputs: Vec<String> = commit_batch
            .iter()
            .map(|commit| commit.connector.clone())
            .collect();

        let group_overlays: Vec<tessera_platform::host::OverlayLayer<'_>> = active_overlays
            .values()
            .filter(|(active, _)| committed_group_outputs.contains(&active.output))
            .map(|(active, surface)| tessera_platform::host::OverlayLayer {
                surface,
                output: &active.output,
                target: active.target,
                zpos: active.zpos,
                underlay: active.is_below_primary(),
                primary_zpos: active.primary_zpos,
            })
            .collect();
        let group_overlay_outputs: Vec<String> = group_overlays
            .iter()
            .map(|layer| layer.output.to_owned())
            .collect();
        let had_group_overlay = !group_overlays.is_empty();
        let had_group_underlay = group_overlays.iter().any(|layer| layer.underlay);

        let host_entry = log::log_enabled!(target: gpu_timing::CPU_TARGET, log::Level::Trace)
            .then(|| tessera_wayland::monotonic_ns() / 1_000);
        let commit_start = std::time::Instant::now();
        let commit_result = self
            .host
            .present_render_targets_with_overlays(commit_batch, &group_overlays);
        self.active_frame_profile.stages.commit_us =
            self.active_frame_profile.stages.commit_us.saturating_add(
                tessera_composite::presentation::duration_to_us(commit_start.elapsed()),
            );
        match commit_result {
            Ok(kms_fence) => {
                if had_group_underlay {
                    self.active_frame_profile.path =
                        tessera_composite::presentation::FramePath::Underlay;
                } else if had_group_overlay {
                    self.active_frame_profile.path =
                        tessera_composite::presentation::FramePath::Overlay;
                }
                outcome.committed_fences.push(kms_fence);
                outcome
                    .committed_fences
                    .extend(group_render_fences.into_iter().map(CompletionFence::Live));
                for (idx, submitted) in submitted_frames {
                    if let Err(error) = submitted.present() {
                        log::warn!(
                            "{}: target ring advance failed for {}: {error}",
                            self.host.name(),
                            meta[idx].connector
                        );
                        permanently_failed.insert(meta[idx].connector.clone());
                    } else {
                        meta[idx].needs_present = false;
                    }
                }
                for (idx, retained) in pending_retained {
                    if !permanently_failed.contains(&meta[idx].connector) {
                        meta[idx].last_source_export = Some(retained);
                    }
                }
                for (idx, lease, cursor_rect) in mirror_updates {
                    if !permanently_failed.contains(&meta[idx].connector) {
                        meta[idx].source_lease = Some(lease);
                        meta[idx].last_mirror_cursor_rect = cursor_rect;
                    }
                }
                // Keep trace writes out of the pre-commit interval.
                for (connector, sample, times) in source_connectors {
                    if let (Some(frame), Some((begin, end)), Some(entry)) =
                        (sample, times, host_entry)
                    {
                        log::trace!(target: gpu_timing::CPU_TARGET,
                            "frame={frame} export_begin_mono_us={begin} export_end_mono_us={end} host_entry_mono_us={entry} output={connector} vista={vista_progress:.4}");
                    }
                    outcome.presented_sources.push((connector, sample));
                }
                outcome.submitted_groups.push(committed_group_outputs);
            }
            Err(error) => {
                // Drop submitted frames without advancing the gfx
                // ring so the abandoned slot is reused cleanly.
                drop(submitted_frames);
                if had_group_overlay
                    && matches!(error, HostError::Drm(DrmError::ScanoutUnsupported))
                {
                    log::warn!(
                        "{}: per-output overlay presentation rejected on {:?}; falling back to composition: {error}",
                        self.host.name(),
                        group_overlay_outputs
                    );
                    for output in group_overlay_outputs {
                        outcome.rejected_overlay_outputs.push((output, true));
                    }
                } else {
                    match classify_target_commit_error(&error) {
                        TargetCommitFailure::CursorFallback => {
                            log::warn!(
                                "{}: hardware cursor rejected on target commit; repainting with software cursor",
                                self.host.name()
                            );
                            outcome.cursor_fallback = true;
                        }
                        TargetCommitFailure::ReconfiguredOrInactive => {
                            log::warn!(
                                "{}: transient target commit failure; retrying: {error}",
                                self.host.name()
                            );
                            outcome.reconfigured_or_inactive = true;
                        }
                        TargetCommitFailure::TransientBusy => {
                            log::debug!(
                                "{}: target group commit still busy; coalescing frame",
                                self.host.name()
                            );
                            outcome.transient_retry = Some(RetryWait::BackendEvent);
                        }
                        TargetCommitFailure::Permanent => {
                            log::warn!("{}: target group commit failed: {error}", self.host.name());
                            permanently_failed.extend(committed_group_outputs);
                        }
                    }
                }
            }
        }
    }
}

struct SourcePassParams<'a> {
    connector: &'a str,
    origin: tessera_primitives::Point,
    logical_size: (u32, u32),
    target_mode: (u32, u32),
    mode: (u32, u32),
    scale: f32,
    output_transform: tessera_primitives::Transform,
    rotated: bool,
    upright_reset: bool,
    canvas_damage: Vec<optics_gfx::CanvasRenderArea>,
    target_canvas_damage: Vec<optics_gfx::CanvasRenderArea>,
    backdrop_plan: Option<&'a backdrop::BackdropPlan>,
    backdrop_slab: Option<&'a backdrop::BackdropSlab<'a>>,
    workspace_glow_output: Option<&'a tessera_material::WorkspaceGlowOutput<'a>>,
    prepared_desktop: Option<&'a PreparedDesktopFrames<'a>>,
    output_offloaded_layer: Option<OffloadedSceneLayer>,
    is_primary: bool,
    shell_composes: bool,
    chrome_in_damage_scope: bool,
    gpu: bool,
    gpu_sample: Option<std::num::NonZeroU64>,
    target_primary_damage: &'a FrameDamage,
    target_delta: &'a FrameDamage,
    repaint: &'a FrameDamage,
    ctx: &'a GroupPassCtx<'a>,
}

struct SourceBackdropEnv<'a> {
    canvas: &'a mut optics_gfx::Canvas,
    device: &'a optics_gfx::Device,
    wallpaper: &'a mut Option<wallpaper::Wallpaper>,
    renderer: &'a mut tessera_composite::Renderer,
    server: &'a tessera_wayland::Server,
    windows: &'a tessera_wayland::Derived,
    all_windows: &'a tessera_wayland::Derived,
    clear: u32,
    cpu: &'a mut gpu_timing::CpuRecording,
}

struct SourceBackdropArgs<'a> {
    namespace: u64,
    backdrop_plan: Option<&'a backdrop::BackdropPlan>,
    prepared_desktop: Option<&'a PreparedDesktopFrames<'a>>,
    output_offloaded_layer: Option<OffloadedSceneLayer>,
    origin: tessera_primitives::Point,
    logical_size: (u32, u32),
    color_scheme: tessera_desktop::settings::ColorScheme,
    shadow_style: tessera_desktop::window::WindowShadowStyle,
    vista_active: bool,
    vista_progress: f32,
    vista_layout: Option<&'a tessera_shell::layout::vista::VistaLayout>,
    window_switcher: Option<&'a tessera_shell::component::WindowSwitcherPresentation>,
    scale: f32,
    wallpaper_occluded: bool,
    gpu: bool,
}

struct SourceDrawEnv<'a> {
    device: &'a optics_gfx::Device,
    renderer: &'a mut tessera_composite::Renderer,
    server: &'a tessera_wayland::Server,
    all_windows: &'a tessera_wayland::Derived,
    wallpaper: &'a mut Option<wallpaper::Wallpaper>,
    shell: &'a mut tessera_shell::Shell,
    cursor_cache: &'a mut cursor::CursorCache,
    clear: u32,
    damage: &'a DamageTracking,
    canvas: &'a mut optics_gfx::Canvas,
    meta_entry: &'a mut TargetMeta,
}

struct SourcePassTimings<'a> {
    cpu: &'a mut gpu_timing::CpuRecording,
    shell_submit_us: &'a mut u32,
    submit_elapsed_us: &'a mut u32,
}

struct MirrorPassAccum<'a, 't> {
    submitted_frames: &'a mut Vec<(usize, optics_gfx::SubmittedFrame<'t>)>,
    mirror_commits: &'a mut Vec<RenderTargetCommit>,
    mirror_updates: &'a mut Vec<(
        usize,
        std::rc::Rc<optics_gfx::DmabufLease>,
        Option<tessera_primitives::Rect>,
    )>,
    permanently_failed: &'a mut std::collections::BTreeSet<String>,
    transient_retry: &'a mut Option<RetryWait>,
}

fn capture_source_backdrop<'b>(
    backdrop: &'b mut super::super::backdrop::ChromeBackdrop,
    frame: &mut optics_gfx::Frame<'_>,
    env: SourceBackdropEnv<'_>,
    args: SourceBackdropArgs<'_>,
) -> Option<backdrop::BackdropSlab<'b>> {
    use gpu_timing::CpuStage;
    let SourceBackdropEnv {
        canvas,
        device,
        wallpaper,
        renderer,
        server,
        windows,
        all_windows,
        clear,
        cpu,
    } = env;
    let SourceBackdropArgs {
        namespace,
        backdrop_plan,
        prepared_desktop,
        output_offloaded_layer,
        origin,
        logical_size,
        color_scheme,
        shadow_style,
        vista_active,
        vista_progress,
        vista_layout,
        window_switcher,
        scale,
        wallpaper_occluded,
        gpu,
    } = args;
    match backdrop_plan.as_ref() {
        Some(plan) => {
            gpu_timing::begin(gpu, frame, c"backdrop-capture");
            let captured =
                match backdrop.capture_target(device, namespace, frame.index() as usize, plan) {
                    Some(capture) => backdrop::capture_desktop(
                        canvas,
                        device,
                        frame,
                        capture,
                        wallpaper,
                        plan,
                        logical_size,
                        clear,
                        !wallpaper_occluded,
                        |canvas, wallpaper| {
                            canvas.save();
                            canvas.translate(-(origin.x as f32), -(origin.y as f32));
                            let drawn = draw_direct_desktop_scene(
                                canvas,
                                device,
                                renderer,
                                server,
                                wallpaper,
                                &windows.windows,
                                &all_windows.windows,
                                RenderGeometry {
                                    logical_size,
                                    scale,
                                },
                                vista_active,
                                vista_progress,
                                vista_layout,
                                window_switcher,
                                color_scheme,
                                shadow_style,
                                output_offloaded_layer,
                                prepared_desktop,
                            );
                            canvas.restore();
                            drawn
                        },
                    ),
                    None => Err(optics_gfx::Error(
                        optics_gfx::sys::optics_gfx_result::OPTICS_GFX_ERROR_OUT_OF_MEMORY,
                    )),
                };
            gpu_timing::end(gpu, frame);
            cpu.end_stage(CpuStage::Capture);
            match captured {
                Ok(()) => {
                    gpu_timing::begin(gpu, frame, c"backdrop-filter");
                    let slab = backdrop.compose(device, frame, namespace, plan);
                    gpu_timing::end(gpu, frame);
                    slab
                }
                Err(error) => {
                    backdrop.capture_failed(error);
                    None
                }
            }
        }
        None => None,
    }
}

fn draw_and_submit_source_target<'t>(
    env: SourceDrawEnv<'_>,
    mut frame: optics_gfx::Frame<'t>,
    params: SourcePassParams<'_>,
    timings: SourcePassTimings<'_>,
) -> Result<optics_gfx::SubmittedFrame<'t>, String> {
    use gpu_timing::CpuStage;
    let SourceDrawEnv {
        device,
        renderer,
        server,
        all_windows,
        wallpaper,
        shell,
        cursor_cache,
        clear,
        damage,
        canvas,
        meta_entry,
    } = env;
    let SourcePassTimings {
        cpu,
        shell_submit_us,
        submit_elapsed_us,
    } = timings;
    let SourcePassParams {
        connector,
        origin,
        logical_size,
        target_mode,
        mode,
        scale,
        output_transform,
        rotated,
        upright_reset,
        canvas_damage,
        target_canvas_damage,
        backdrop_plan,
        backdrop_slab,
        workspace_glow_output,
        prepared_desktop,
        output_offloaded_layer,
        is_primary,
        shell_composes,
        chrome_in_damage_scope,
        gpu,
        gpu_sample,
        target_primary_damage,
        target_delta,
        repaint,
        ctx,
    } = params;
    let GroupPassCtx {
        cursor_hidden,
        cursor_shape,
        client_cursor_on_hw_plane,
        window_switcher,
        color_scheme,
        shadow_style,
        vista_active,
        vista_progress,
        ref vista_layout,
        wallpaper_occluded,
        model_active,
        drew_preview_sources,
        software_cursor,
        cursor,
        ..
    } = *ctx;
    let mut draw_body = |session: &optics_gfx::CanvasCommands<'_>,
                         wallpaper: Option<&wallpaper::Wallpaper>,
                         cpu: &mut gpu_timing::CpuRecording|
     -> Result<(), String> {
        session.save();
        session.translate(-(origin.x as f32), -(origin.y as f32));
        draw_direct_desktop_scene(
            session,
            device,
            renderer,
            server,
            wallpaper,
            &all_windows.windows,
            &all_windows.windows,
            RenderGeometry {
                logical_size,
                scale,
            },
            vista_active,
            vista_progress,
            vista_layout.as_deref(),
            window_switcher,
            color_scheme,
            shadow_style,
            output_offloaded_layer,
            prepared_desktop,
        )
        .map_err(|error| error.to_string())?;
        session.restore();
        cpu.end_stage(CpuStage::DrawDesktop);
        if let Some(slab) = backdrop_slab.as_ref() {
            slab.draw(session);
        }
        if is_primary && !vista_active {
            session.save();
            session.translate(-(origin.x as f32), -(origin.y as f32));
            draw_shell_panel(session, device, renderer, server, scale);
            session.restore();
        }
        if is_primary {
            let annotation_strokes = shell.annotation_strokes();
            draw_annotation_strokes(session, &annotation_strokes, scale);
        }
        if let Some(glow) = workspace_glow_output.as_ref() {
            glow.draw(session);
        }
        if is_primary && shell_composes && chrome_in_damage_scope {
            let shell_submit_start = std::time::Instant::now();
            let _uploads = device.uploads_begin();
            if let Err(error) = unsafe { shell.submit(session.as_raw() as *mut _) } {
                log::warn!("compositor: shell chrome render failed on {connector}: {error}");
            }
            *shell_submit_us = (*shell_submit_us).saturating_add(
                tessera_composite::presentation::duration_to_us(shell_submit_start.elapsed()),
            );
        }
        cpu.end_stage(CpuStage::DrawChrome);
        if is_primary && let Some(presentation) = window_switcher {
            draw_window_switcher_cards(
                session,
                device,
                renderer,
                server,
                &all_windows.windows,
                scale,
                presentation,
            );
        }
        session.save();
        session.translate(-(origin.x as f32), -(origin.y as f32));
        draw_client_overlays(
            session,
            device,
            renderer,
            server,
            &all_windows.windows,
            scale,
            !client_cursor_on_hw_plane,
            None,
        );
        if software_cursor && !cursor_hidden {
            draw_software_cursor(session, device, cursor_cache, cursor, cursor_shape, scale);
        }
        session.restore();
        Ok(())
    };
    gpu_timing::begin(gpu, &frame, c"desktop");
    if rotated {
        let upright = meta_entry
            .upright
            .as_mut()
            .ok_or_else(|| "upright composition missing".to_owned())?;
        // A failed pass leaves the retained image unknown.
        upright.valid = false;
        let session = super::presentation::begin_desktop_output_into_image(
            canvas,
            device,
            optics_gfx::ImageTarget {
                frame: &mut frame,
                image: &mut upright.image,
            },
            wallpaper,
            logical_size,
            scale,
            clear,
            canvas_damage,
            wallpaper_occluded,
        )
        .map_err(|error| error.to_string())?;
        cpu.end_stage(CpuStage::Begin);
        draw_body(&session, wallpaper.as_ref(), cpu)?;
        cpu.end_stage(CpuStage::DrawOverlays);
        session.end().map_err(|error| error.to_string())?;
        cpu.end_stage(CpuStage::End);
        gpu_timing::end(gpu, &frame);
        gpu_timing::begin(gpu, &frame, c"output-transform");
        let blit = canvas
            .begin_session(
                &mut frame,
                optics_gfx::CanvasPassOptions {
                    clear: Some(optics_gfx::rgba(0, 0, 0, 255)),
                    damage: target_canvas_damage,
                },
            )
            .map_err(|error| error.to_string())?;
        blit.save();
        apply_output_transform(&blit, output_transform, target_mode);
        blit.draw_image_with(
            &upright.image,
            (0.0, 0.0, mode.0 as f32, mode.1 as f32),
            &optics_gfx::ImageDrawOpts {
                opaque_only: true,
                ..Default::default()
            },
        );
        blit.restore();
        blit.end().map_err(|error| error.to_string())?;
        upright.valid = true;
        cpu.end_stage(CpuStage::Transform);
    } else {
        let session = super::presentation::begin_desktop_output(
            canvas,
            device,
            &mut frame,
            wallpaper,
            logical_size,
            scale,
            clear,
            canvas_damage,
            model_active,
            wallpaper_occluded,
        )
        .map_err(|error| error.to_string())?;
        cpu.end_stage(CpuStage::Begin);
        draw_body(&session, wallpaper.as_ref(), cpu)?;
        cpu.end_stage(CpuStage::DrawOverlays);
        session.end().map_err(|error| error.to_string())?;
        cpu.end_stage(CpuStage::End);
    }
    gpu_timing::end(gpu, &frame);
    gpu_timing::end(gpu, &frame);
    cpu.end_stage(CpuStage::Markers);
    let submit_start = std::time::Instant::now();
    let res = frame.submit().map_err(|error| error.to_string());
    *submit_elapsed_us = tessera_composite::presentation::duration_to_us(submit_start.elapsed());
    meta_entry
        .gpu_timing
        .submitted(gpu_sample, *submit_elapsed_us);
    cpu.report(gpu_sample, damage.client_damage.assessment_sequence());
    if let Some(frame_id) = gpu_sample {
        log::trace!(target: "tessera::cpu_frame", "frame={frame_id} assessment={} output={connector} input_damage={} target_damage={} repaint={} needs_present={} preview={drew_preview_sources} model={model_active} upright_reset={upright_reset} backdrop={}",
                damage.client_damage.assessment_sequence(), gpu_timing::damage_kind(target_primary_damage),
                gpu_timing::damage_kind(target_delta), gpu_timing::damage_kind(repaint),
                meta_entry.needs_present, backdrop_plan.is_some());
    }
    res
}
