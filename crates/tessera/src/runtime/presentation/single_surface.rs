use super::*;

pub(super) struct SingleSurfaceFrameCtx<'a> {
    pub(super) session_locked: bool,
    pub(super) cursor_hidden: bool,
    pub(super) cursor_shape: u32,
    pub(super) cursor_position: (i32, i32),
    pub(super) scale: f32,
    pub(super) logical_size: (u32, u32),
    pub(super) physical_size: (u32, u32),
    pub(super) color_scheme: tessera_desktop::settings::ColorScheme,
    pub(super) acquire_timeout_ns: u64,
    pub(super) current_damage: optics_gfx::Damage,
    pub(super) damage: FrameDamage,
    pub(super) hw_cursor_visible: bool,
    pub(super) client_cursor_on_hw_plane: bool,
    pub(super) client_cursor_key: Option<(usize, u64)>,
    pub(super) last_committed_hotspot: (u32, u32),
    pub(super) last_committed_sprite_size: (u32, u32),
    pub(super) screenshot_include_cursor: bool,
    pub(super) bound_saved_screenshot: bool,
    pub(super) bound_screenshot_cursor: Option<CaptureCursorState>,
    pub(super) human_screenshot_session: bool,
    pub(super) frozen_trigger_cursor: Option<CaptureCursorState>,
    pub(super) failed_human_freeze: bool,
    pub(super) capturing_frozen_screenshot: bool,
    pub(super) dmabuf_stream_capture_due: bool,
    pub(super) glow_now: std::time::Instant,
    pub(super) reduced_motion: bool,
    pub(super) sampled_surface_ids: &'a mut Vec<usize>,
    pub(super) window_switcher: Option<tessera_shell::WindowSwitcherPresentation>,
    pub(super) frame_capture: Option<FrameCapture>,
}

impl CompositorRuntime<'_> {
    pub(super) fn render_single_surface(
        &mut self,
        ctx: SingleSurfaceFrameCtx<'_>,
    ) -> Result<PresentationOutcome, Box<dyn std::error::Error>> {
        let SingleSurfaceFrameCtx {
            session_locked,
            cursor_hidden,
            cursor_shape,
            cursor_position,
            scale,
            logical_size,
            physical_size,
            color_scheme,
            acquire_timeout_ns,
            current_damage,
            damage,
            hw_cursor_visible,
            client_cursor_on_hw_plane,
            client_cursor_key,
            last_committed_hotspot,
            last_committed_sprite_size,
            screenshot_include_cursor,
            bound_saved_screenshot,
            bound_screenshot_cursor,
            human_screenshot_session,
            frozen_trigger_cursor,
            failed_human_freeze,
            mut capturing_frozen_screenshot,
            dmabuf_stream_capture_due,
            glow_now,
            reduced_motion,
            sampled_surface_ids,
            window_switcher,
            mut frame_capture,
        } = ctx;
        // Read before the surface/canvas borrows below (ADR-0273).
        let composited_cursor = self.uses_software_cursor();
        let acquire_start = std::time::Instant::now();
        let acquire_result = self
            .surface
            .begin_frame_timeout_with_damage(acquire_timeout_ns, &current_damage);
        self.active_frame_profile.stages.acquire_us =
            self.active_frame_profile.stages.acquire_us.saturating_add(
                tessera_composite::presentation::duration_to_us(acquire_start.elapsed()),
            );
        let render_stage_start = std::time::Instant::now();
        let mut single_surface_shell_us: u32 = 0;
        let mut frame = match acquire_result {
            Ok(frame) => frame,
            Err(error) => {
                return self.handle_single_surface_acquire_error(
                    error,
                    &mut frame_capture,
                    &damage,
                );
            }
        };
        use gpu_timing::CpuStage;
        let mut cpu = gpu_timing::CpuRecording::start();
        let frame_slot = frame.index() as usize;
        // Damage belongs to the swapchain image the presentation
        // engine handed us, not to the GPU frame slot. gfx owns that
        // ledger and answers with the exact scope this image must
        // repaint; the compositor no longer maintains a parallel
        // per-image history.
        let image_index = frame.image_index() as usize;
        let repaint = FrameDamage::for_canvas_repaint(frame.repaint_scope()?);
        let gpu_sample = self.gpu_timing.begin(
            &frame,
            "union",
            &damage,
            &repaint,
            self.damage.client_damage.assessment_sequence(),
            &mut self.active_frame_profile.pixels,
        );
        let gpu = gpu_sample.is_some();
        cpu.end_stage(CpuStage::Queries);
        gpu_timing::begin(gpu, &frame, c"recorded");
        self.renderer.begin_frame();
        let render_geometry = RenderGeometry {
            logical_size,
            scale,
        };
        // When an unoccluded fullscreen surface owns the output with
        // no active transition, workspace slide, or vista, the
        // wallpaper (both 2D background and 3D model) cannot reach any
        // output pixel and is elided.
        let wallpaper_occluded = {
            self.shell.vista_reveal().is_none()
                && !session_locked
                && !self.capture.screenshot_freeze.active()
                && !self.server.workspace_slide_pending()
                && !self.server.transitions_pending()
                && self.space_use.client_owns_output()
        };
        let model_active = !wallpaper_occluded
            && self
                .wallpaper
                .as_ref()
                .is_some_and(wallpaper::Wallpaper::has_model);
        // Vista mode (M9) swaps the whole client scene for the
        // thumbnail grid and skips the backdrop graph capture path.
        // The grid stays up while the reveal animation runs in
        // either direction: keying the swap on `open` alone would
        // pop the desktop back the instant the close fade starts,
        // stranding the chrome's cell frames mid-flight.
        let reveal = self.shell.vista_reveal();
        let vista_active = reveal.is_some();
        let vista_progress = reveal.unwrap_or_default();
        let vista_layout = if vista_active {
            self.shell.vista_layout()
        } else {
            None
        };
        // A screenshot freeze session replaces the whole frame with
        // the trigger-frame snapshot: the capture frame renders the
        // desktop scene *and* the chrome into an offscreen target
        // below; later frames blit that snapshot and draw only the
        // selector on top. The backdrop graph stays off for the
        // whole session.
        let freeze_capturing = self.capture.screenshot_freeze.needs_capture();
        // Compositor blurred shadows (ADR-0139): render masks and
        // record the shadow passes at this pass boundary, before any
        // output pass opens. The borrowed filter outputs are placed
        // by `tessera-composite` inside the client-scene pass below.
        // Exclude occluded windows so floating windows covered by a
        // fullscreen or maximized surface never record offscreen masks
        // or Gaussian blur compute dispatches. Vista replaces the
        // client scene with a thumbnail grid that draws every window
        // (occluded ones included), and it does not consume this layer
        // at all, so the occlusion filter applies only outside it.
        let shadow_style = self
            .config
            .as_ref()
            .map(|c| c.ui.window_shadow)
            .unwrap_or_default();
        // Exact physical render area of the currently open output
        // pass. Full-output and offscreen-target passes leave it empty.
        // The merged desktop-and-chrome pass uses this scope to decide
        // whether visible optics-ui chrome intersects the repaint.
        let output_damage_scope = frame_damage_scope(&repaint, physical_size);

        // [INV-ARCH-70]: the frame sampled client dma-bufs beyond the
        // visible desktop set whenever it drew vista thumbnails,
        // the window switcher's live cards, the workspace rail's live
        // miniatures, or a workspace-slide source page. Those buffers
        // are owned by this frame too, so the acknowledgement cannot be
        // restricted to the damage pass's own set (see
        // `Server::acknowledge_presented_surface_damage`).
        let drew_preview_sources =
            vista_active || window_switcher.is_some() || self.server.workspace_slide_pending();

        let shell_requires_composition = self.shell.requires_composition();

        let scene_args = UnionSceneArgs {
            frame_slot,
            physical_size,
            logical_size,
            scale,
            color_scheme,
            shadow_style,
            render_geometry,
            shell_requires_composition,
            vista_active,
            vista_progress,
            vista_layout: vista_layout.as_deref(),
            window_switcher: window_switcher.as_ref(),
            model_active,
            session_locked,
        };
        if freeze_capturing && !self.capture.screenshot_freeze.failed {
            capture_screenshot_freeze_frame(
                FreezeCaptureEnv {
                    capture: &mut self.capture,
                    device: self.device,
                    surface: self.surface,
                    canvas: self.canvas,
                    wallpaper: &mut self.wallpaper,
                    renderer: self.renderer,
                    server: self.server,
                    windows: &self.windows,
                    all_windows: &self.all_windows,
                    shell: &mut self.shell,
                    cursor_cache: &mut self.cursor_cache,
                    clear: self.clear,
                    freeze_backdrop: &mut self.freeze_backdrop,
                    single_surface_shell_us: &mut single_surface_shell_us,
                },
                &mut frame,
                scene_args,
                screenshot_include_cursor,
                human_screenshot_session,
                frozen_trigger_cursor,
            );
        }

        // When a participating full-screen surface (e.g. an open
        // Control Center at full reveal opacity) completely occludes
        // the desktop and no consumer of the desktop scene is live,
        // skip the redundant base desktop pass and render the shell
        // directly into a single clearing pass.
        //
        // The consumer list below is exhaustive and load-bearing: every
        // surface that draws scene-derived content (vista thumbnails, the interactive
        // screenshot picker's scrim, the window switcher, live window
        // previews) must appear here, or it renders over the clear
        // colour instead of the desktop (ADR-0181, [INV-ARCH-65]).
        let desktop_occluded = shell_requires_composition
            && self.shell.occludes_desktop()
            && !vista_active
            && !self.shell.screenshot_active()
            && !self.capture.screenshot_freeze.active()
            && !session_locked
            && window_switcher.is_none();

        let overlay_session = draw_union_desktop_pass(
            UnionDrawEnv {
                canvas: self.canvas,
                device: self.device,
                wallpaper: &mut self.wallpaper,
                renderer: self.renderer,
                server: self.server,
                windows: &self.windows,
                all_windows: &self.all_windows,
                shell: &mut self.shell,
                capture: &self.capture,
                bypass: &self.bypass,
                clear: self.clear,
                backdrop: &mut self.backdrop,
                workspace_glow: &mut self.workspace_glow,
                cpu: &mut cpu,
                single_surface_shell_us: &mut single_surface_shell_us,
            },
            &mut frame,
            scene_args,
            UnionDrawOptions {
                desktop_occluded,
                output_damage_scope,
                wallpaper_occluded,
                gpu,
                reduced_motion,
                glow_now,
            },
        )?;

        // Protocol overlays sit above ordinary shell chrome. A modal
        // screenshot/picker owns the whole frame and suppresses live
        // client overlays without changing Wayland keyboard focus.
        if !session_locked
            && !self.shell.screenshot_active()
            && !self.capture.screenshot_freeze.active()
        {
            let captured_cursor = if freeze_capturing || failed_human_freeze {
                frozen_trigger_cursor
            } else if bound_saved_screenshot {
                bound_screenshot_cursor
            } else {
                None
            };
            let (include_live_cursor, cursor_position) =
                if freeze_capturing && !human_screenshot_session {
                    // Portal pick sessions are cursor-free.
                    (false, None)
                } else if freeze_capturing || failed_human_freeze || bound_saved_screenshot {
                    let client_cursor = screenshot_include_cursor
                        && captured_cursor.is_some_and(|cursor| cursor.client_surface);
                    (
                        client_cursor,
                        client_cursor
                            .then(|| captured_cursor.map(|cursor| cursor.position))
                            .flatten(),
                    )
                } else {
                    (!client_cursor_on_hw_plane, None)
                };
            draw_client_overlays(
                &overlay_session,
                self.device,
                self.renderer,
                self.server,
                &self.windows.windows,
                scale,
                include_live_cursor,
                cursor_position,
            );
        }
        resolve_screenshot_freeze_and_pickers(
            PickerResolveEnv {
                capture: &mut self.capture,
                prompts: &mut self.prompts,
                shell: &mut self.shell,
                all_windows: &self.all_windows,
                server: self.server,
                journal: &self.journal,
                ipc: &self.ipc,
                start: self.start,
            },
            &mut frame_capture,
            &mut capturing_frozen_screenshot,
        );
        // Defer disarming until after the frame is submitted and
        // `submitted` is dropped so the next frame forces a full live
        // repaint across the swapchain ring.
        let disarm_freeze_after_present = self
            .capture
            .screenshot_freeze
            .should_disarm(self.shell.screenshot_active());
        if session_locked {
            draw_lock_scene(
                &overlay_session,
                self.device,
                self.renderer,
                self.server,
                &self.windows.windows,
                physical_size,
                scale,
            );
        }
        drain_shell_chrome_events_parts(ShellChromeDrainParts {
            shell: &mut self.shell,
            server: self.server,
            start: self.start,
            notif_queue: &self.notif_queue,
            quit_requested: &mut self.quit_requested,
            ipc: &self.ipc,
            journal: &self.journal,
            live: &self.live,
            pending_app_pick: &mut self.prompts.pending_app_pick,
            pending_secret_prompt: &mut self.prompts.pending_secret_prompt,
            desktop: &mut self.desktop,
            pending_confirm_pick: &mut self.prompts.pending_confirm_pick,
            pending_capability_pick: &mut self.prompts.pending_capability_pick,
            host_actions: &mut self.probes.host_actions,
            status_refresh_tx: &self.probes.status_refresh_tx,
            damage: &mut self.damage,
            automatically_paused_interaction_domains: &mut self
                .interaction_domains
                .automatically_paused_interaction_domains,
            capture_worker: &self.capture.capture_worker,
            pending_interaction_domain_capture: &mut self
                .interaction_domains
                .pending_interaction_domain_capture,
            interaction_domain_render_targets: &mut self
                .interaction_domains
                .interaction_domain_render_targets,
            interaction_domain_processes: &mut self
                .interaction_domains
                .interaction_domain_processes,
            last_interaction_domain_revision: &mut self
                .interaction_domains
                .last_interaction_domain_revision,
            observations: &mut self.interaction_domains.observations,
        });
        if composited_cursor && !capturing_frozen_screenshot {
            let saved_cursor = frame_capture
                .as_ref()
                .filter(|capture| matches!(&capture.target, CaptureTarget::Screenshot { .. }))
                .and_then(|capture| capture.cursor);
            if let Some(cursor) = saved_cursor {
                if screenshot_include_cursor && !cursor.hidden && !cursor.client_surface {
                    draw_software_cursor(
                        &overlay_session,
                        self.device,
                        &mut self.cursor_cache,
                        cursor.position,
                        cursor.shape,
                        scale,
                    );
                }
            } else if !cursor_hidden {
                draw_software_cursor(
                    &overlay_session,
                    self.device,
                    &mut self.cursor_cache,
                    self.input_acc.cursor,
                    cursor_shape,
                    scale,
                );
            }
        }
        cpu.end_stage(CpuStage::DrawOverlays);
        overlay_session.end()?;
        cpu.end_stage(CpuStage::End);
        gpu_timing::end(gpu, &frame);
        let mut capture_for_present = frame_capture.take().and_then(|capture| {
            let FrameCapture {
                crop,
                target,
                cursor: trigger_cursor,
            } = capture;
            let cursor = if matches!(&target, CaptureTarget::Stream) {
                // Embedded cursor streams (ADR-0127): the binding
                // carried a filtered cursor state; rasterize the
                // theme sprite so the worker can blend a composited
                // twin of this frame next to the pristine one.
                trigger_cursor.and_then(|cursor| {
                    capture_cursor_snapshot(
                        self.device,
                        &mut self.cursor_cache,
                        cursor.position,
                        cursor.shape,
                        scale,
                    )
                })
            } else if screenshot_include_cursor
                && matches!(&target, CaptureTarget::Screenshot { .. })
            {
                if capturing_frozen_screenshot {
                    // The trigger-time cursor is already part of the
                    // frozen image. Adding a readback overlay here
                    // would duplicate it in the saved PNG.
                    None
                } else if !composited_cursor {
                    trigger_cursor
                        .filter(|cursor| !cursor.hidden && !cursor.client_surface)
                        .and_then(|cursor| {
                            capture_cursor_snapshot(
                                self.device,
                                &mut self.cursor_cache,
                                cursor.position,
                                cursor.shape,
                                scale,
                            )
                        })
                } else {
                    None
                }
            } else {
                None
            };
            let physical_crop = crop.map(|rect| {
                logical_rect_to_physical(
                    rect,
                    render_geometry.scale,
                    physical_size.0,
                    physical_size.1,
                )
            });
            match request_frame_readback(
                &mut frame,
                physical_size,
                physical_crop,
                cursor,
                self.capture.capture_worker.security_generation(),
            ) {
                Ok(readback) => Some(PendingCapture { readback, target }),
                Err(reason) => {
                    refuse_capture_target(
                        &self.capture.capture_worker,
                        target,
                        reason,
                        &self.journal,
                        &self.ipc,
                    );
                    None
                }
            }
        });
        let overlay_frame = self.active_overlay_dmabuf().map(|(_, frame)| frame);
        if self.bypass.plane_state.has_any_aux() && overlay_frame.is_none() {
            self.bypass.plane_state.deactivate_aux_all();
            self.damage.force_full_redraw = true;
            self.surface.invalidate_damage();
            log::warn!(
                "{}: overlay candidate disappeared before present; falling back to composition",
                self.host.name()
            );
            return Ok(PresentationOutcome::Retry {
                wait: RetryWait::BackendEvent,
            });
        }
        let render_elapsed_us =
            tessera_composite::presentation::duration_to_us(render_stage_start.elapsed());
        self.active_frame_profile.stages.shell_us = self
            .active_frame_profile
            .stages
            .shell_us
            .saturating_add(single_surface_shell_us);
        self.active_frame_profile.stages.render_us = self
            .active_frame_profile
            .stages
            .render_us
            .saturating_add(render_elapsed_us.saturating_sub(single_surface_shell_us));
        cpu.end_stage(CpuStage::Markers);
        let submit_start = std::time::Instant::now();
        gpu_timing::end(gpu, &frame);
        let submitted = match self.host.submit_frame(frame) {
            Ok((submitted, completion)) => {
                if self.host.presents_through_host_swapchain() {
                    self.nested_completion = completion
                        .map(tessera_platform::sync::CompletionFence::into_read_completions);
                }
                let elapsed =
                    tessera_composite::presentation::duration_to_us(submit_start.elapsed());
                self.active_frame_profile.stages.submit_us = self
                    .active_frame_profile
                    .stages
                    .submit_us
                    .saturating_add(elapsed);
                self.gpu_timing.submitted(gpu_sample, elapsed);
                cpu.report(gpu_sample, self.damage.client_damage.assessment_sequence());
                submitted
            }
            Err(error) => {
                if let Some(capture) = capture_for_present.take() {
                    refuse_capture_target(
                        &self.capture.capture_worker,
                        capture.target,
                        format!("captured frame submission failed: {error}"),
                        &self.journal,
                        &self.ipc,
                    );
                }
                return Err(error.into());
            }
        };
        // The KMS hint is relative to the frame that is actually on
        // screen, not to this image's own last use. gfx's scanout
        // ledger includes every submitted-but-abandoned frame, so a
        // Busy retry cannot under-report changed pixels.
        let scanout_damage = FrameDamage::from_gfx_damage(self.surface.scanout_damage()?);
        let damage_rects = scanout_damage.area_rects();
        let render_scale = self
            .server
            .output_infos()
            .first()
            .map(|output| output.geometry.scale.as_f32())
            .filter(|scale| *scale > 0.0)
            .unwrap_or(1.0);
        let frame_size = self.surface.size();
        let direct_outputs: Vec<String> = self
            .bypass
            .plane_state
            .direct_outputs()
            .into_iter()
            .map(str::to_owned)
            .collect();
        let direct_damaged = matches!(scanout_damage, FrameDamage::Full)
            || direct_outputs.iter().any(|connector| {
                self.server
                    .output_infos()
                    .iter()
                    .find(|output| output.connector == *connector)
                    .is_some_and(|output| {
                        let rect = tessera_composite::presentation::logical_rect_to_physical(
                            output.geometry.logical_rect(),
                            render_scale,
                            frame_size.0,
                            frame_size.1,
                        );
                        damage_rects
                            .unwrap_or(&[])
                            .iter()
                            .any(|damage| damage.intersect(rect).is_some())
                    })
            });
        let present_targets = if direct_outputs.is_empty() || direct_damaged {
            None
        } else {
            let targets = self
                .server
                .output_infos()
                .iter()
                .filter(|output| {
                    output.kind.is_physical()
                        && !direct_outputs.contains(&output.connector)
                        && !(output.role.is_mirror()
                            && self.output_targets.contains_key(&output.connector))
                        && !self.host.output_presentation_pending(&output.connector)
                })
                .map(|output| output.connector.clone())
                .collect::<Vec<_>>();
            (!targets.is_empty()).then_some(targets)
        };
        let target_presentation = self.can_present_union_targets();
        let commit_start = std::time::Instant::now();
        let present_result = if target_presentation {
            self.host
                .compose_only(self.surface, submitted, damage_rects)
        } else if let (Some(active), Some(overlay_surface), None) = (
            self.bypass.plane_state.primary_active(),
            overlay_frame.as_ref(),
            present_targets.as_deref(),
        ) {
            let is_underlay = active.is_below_primary();
            let res = self.host.present_with_overlay(
                self.surface,
                submitted,
                damage_rects,
                tessera_platform::host::OverlayLayer {
                    surface: overlay_surface,
                    output: &active.output,
                    target: active.target,
                    zpos: active.zpos,
                    underlay: active.is_below_primary(),
                    primary_zpos: active.primary_zpos,
                },
            );
            if res.is_ok() {
                self.active_frame_profile.path = if is_underlay {
                    tessera_composite::presentation::FramePath::Underlay
                } else {
                    tessera_composite::presentation::FramePath::Overlay
                };
            }
            res
        } else if let Some(targets) = present_targets.as_deref() {
            let target_refs = targets.iter().map(String::as_str).collect::<Vec<_>>();
            self.host
                .present_to(self.surface, submitted, damage_rects, &target_refs)
        } else {
            self.host.present(self.surface, submitted, damage_rects)
        };
        self.active_frame_profile.stages.commit_us =
            self.active_frame_profile.stages.commit_us.saturating_add(
                tessera_composite::presentation::duration_to_us(commit_start.elapsed()),
            );
        let completion_fence = match present_result {
            Ok(fence) => fence,
            Err(error) => {
                if self.bypass.plane_state.has_any_aux()
                    && matches!(&error, HostError::Drm(DrmError::ScanoutUnsupported))
                {
                    if let (Some(active), Some(surface)) = (
                        self.bypass.plane_state.primary_active().cloned(),
                        overlay_frame.as_ref(),
                    ) {
                        self.remember_overlay_rejection_for(&active, surface);
                    }
                    self.bypass.plane_state.deactivate_aux_all();
                    self.damage.force_full_redraw = true;
                    self.invalidate_all_surface_damage();
                    log::warn!(
                        "{}: overlay presentation rejected; falling back to composition: {error}",
                        self.host.name()
                    );
                    return Ok(PresentationOutcome::Retry {
                        wait: RetryWait::BackendEvent,
                    });
                }
                if let Some(capture) = capture_for_present.take() {
                    refuse_capture_target(
                        &self.capture.capture_worker,
                        capture.target,
                        format!("captured frame was not presented: {error}"),
                        &self.journal,
                        &self.ipc,
                    );
                }
                // Transient direct-display conditions (VT switch,
                // hotplug reconfigure, flip timeout): drop this frame
                // and keep the session alive instead of exiting.
                if matches!(
                    error,
                    HostError::Drm(
                        DrmError::Busy
                            | DrmError::FlipTimeout
                            | DrmError::Inactive
                            | DrmError::Reconfigured
                            | DrmError::CursorFallback
                    )
                ) {
                    if matches!(&error, HostError::Drm(DrmError::Busy)) {
                        log::debug!(
                            "{}: previous atomic commit still busy; coalescing frame",
                            self.host.name()
                        );
                    } else {
                        log::warn!(
                            "{}: transient present failure; skipping frame: {error}",
                            self.host.name()
                        );
                    }
                    // Submission already committed this frame's
                    // pixels and history. Busy/timeout retries need no
                    // full repaint: the abandoned image is complete and
                    // the next scope is computed from its new epoch.
                    // Only a backend epoch/geometry/cursor change
                    // invalidates the framebuffer contract.
                    if matches!(
                        &error,
                        HostError::Drm(
                            DrmError::Inactive | DrmError::Reconfigured | DrmError::CursorFallback
                        )
                    ) {
                        self.damage.force_full_redraw = true;
                    }
                    return Ok(PresentationOutcome::Retry {
                        wait: RetryWait::BackendEvent,
                    });
                }
                return Err(error.into());
            }
        };
        self.finish_union_present(
            UnionPresentArgs {
                completion_fence,
                present_targets: present_targets.as_deref(),
                target_presentation,
                frame_slot,
                image_index,
                repaint: &repaint,
                scanout_damage: &scanout_damage,
                cursor_shape,
                cursor_hidden,
                cursor_position,
                hw_cursor_visible,
                client_cursor_key,
                last_committed_hotspot,
                last_committed_sprite_size,
                drew_preview_sources,
                dmabuf_stream_capture_due,
                session_locked,
                capture_for_present,
                disarm_freeze_after_present,
            },
            sampled_surface_ids,
        )
    }

    fn finish_union_present(
        &mut self,
        args: UnionPresentArgs<'_>,
        sampled_surface_ids: &mut Vec<usize>,
    ) -> Result<PresentationOutcome, Box<dyn std::error::Error>> {
        let UnionPresentArgs {
            completion_fence,
            present_targets,
            target_presentation,
            frame_slot,
            image_index,
            repaint,
            scanout_damage,
            cursor_shape,
            cursor_hidden,
            cursor_position,
            hw_cursor_visible,
            client_cursor_key,
            last_committed_hotspot,
            last_committed_sprite_size,
            drew_preview_sources,
            dmabuf_stream_capture_due,
            session_locked,
            capture_for_present,
            disarm_freeze_after_present,
        } = args;
        let mut left_scanout = false;
        if let Some(targets) = present_targets {
            for target in targets {
                left_scanout |= self.bypass.plane_state.commit_composited(target)
                    == tessera_composite::presentation::OutputPlaneTransition::LeftDirect;
            }
        } else if !target_presentation {
            let connectors: Vec<String> = self
                .server
                .output_infos()
                .iter()
                .filter(|output| output.kind.is_physical())
                .map(|output| output.connector.clone())
                .collect();
            for connector in connectors {
                left_scanout |= self.bypass.plane_state.commit_composited(&connector)
                    == tessera_composite::presentation::OutputPlaneTransition::LeftDirect;
            }
        }
        if left_scanout {
            log::info!(
                "{}: compositor reclaimed the primary plane",
                self.host.name()
            );
        }
        // Fold the changes the display actually had not seen into
        // every stream's accumulator before any stream-facing sampling
        // below, so a frame captured from this composite carries
        // exactly the damage that produced it (ADR-0127). This is the
        // scanout ledger, not this image's repaint scope: a retried
        // frame's pixels are part of the next captured delta.
        self.capture.streams.accumulate_damage(scanout_damage);
        if capture_for_present
            .as_ref()
            .is_some_and(|capture| matches!(capture.target, CaptureTarget::Stream))
        {
            // A stream readback is bound to this frame: sample each
            // due SHM stream's damage for its delivery.
            self.stash_shm_stream_damage();
        }
        let repaint_label = match &repaint {
            FrameDamage::Full => "full".to_owned(),
            FrameDamage::None => "none".to_owned(),
            FrameDamage::Area(rects) => format!("{} rect(s)", rects.len()),
        };
        let scanout_label = match &scanout_damage {
            FrameDamage::Full => "full".to_owned(),
            FrameDamage::None => "none".to_owned(),
            FrameDamage::Area(rects) => format!("{} rect(s)", rects.len()),
        };
        log::trace!(
            "present: slot={frame_slot} image={image_index} damage={repaint_label} scanout={scanout_label}"
        );
        if let Some(capture) = capture_for_present {
            debug_assert!(self.capture.pending_capture.is_none());
            self.capture.pending_capture = Some(capture);
        }
        // The frame is on its way to scanout: copy it into every due
        // dmabuf stream's capture-surface slot (IPC protocol 25). The
        // frame events go out once each slot's acquire fence signals.
        // Due-ness alone only rides this already-happening composite
        // (ADR-0126); it never caused the frame.
        if dmabuf_stream_capture_due {
            self.blit_dmabuf_stream_frames(&completion_fence);
        }
        if let Some(overlay) = self.bypass.plane_state.primary_active()
            && !sampled_surface_ids.contains(&overlay.surface_id)
        {
            // The overlay surface bypassed the composite pass, but it
            // is still owned by this presented frame until its page
            // flip retires.
            sampled_surface_ids.push(overlay.surface_id);
        }
        let (target_outputs, target_kms_fence) = if target_presentation {
            let (outputs, kms_fence) =
                self.present_union_to_targets(cursor_shape, cursor_hidden)?;
            if outputs.is_empty() {
                self.damage.pending_damage = Some(FrameDamage::Full);
                return Ok(PresentationOutcome::Retry {
                    wait: RetryWait::BackendEvent,
                });
            }
            (Some(outputs), kms_fence)
        } else {
            (None, tessera_platform::sync::CompletionFence::Signaled)
        };
        let presented_outputs = target_outputs
            .as_ref()
            .map(|targets| targets.iter().map(String::as_str).collect::<Vec<_>>())
            .or_else(|| {
                present_targets
                    .as_ref()
                    .map(|targets| targets.iter().map(String::as_str).collect::<Vec<_>>())
            });
        self.server.acknowledge_presented_surface_damage_on_outputs(
            sampled_surface_ids.iter(),
            drew_preview_sources,
            presented_outputs.as_deref(),
        );
        if session_locked
            && self.server.lock_confirmation_pending()
            && self.host.presents_through_host_swapchain()
            && self.secure_presentation.nested.is_none()
        {
            if let Some(completions) = self.nested_completion.clone() {
                for fd in completions
                    .iter()
                    .filter_map(tessera_primitives::completion::ReadCompletion::sync_file)
                {
                    if let Err(error) = self.capture.capture_worker.watch_completion(fd) {
                        // The normal maintenance wake can still see this fd.
                        log::debug!(
                            "nested: secure frame completion wake registration failed: {error}"
                        );
                    }
                }
                self.secure_presentation.nested = Some(completions);
                self.reconcile_secure_presentation();
            } else {
                // The released Optics ABI and some GPUs cannot
                // provide a window submission sync_file.
                self.device.wait_idle();
                self.server.presentation_complete();
            }
        }
        let merged_completion_fence =
            tessera_platform::sync::merge_completions([completion_fence, target_kms_fence]);
        self.release_retired_buffers_after_composited_frame(
            presented_outputs.as_deref(),
            merged_completion_fence,
        );

        // Pace clients: fire frame callbacks for this presentation and
        // complete `wp_presentation_feedback` for exactly the surfaces
        // this frame sampled (ADR-0122, `[INV-ARCH-84]`).
        self.server.send_frame_callbacks_on_outputs(
            self.server.monotonic_ms(),
            PresentedSurfaces::Sampled {
                ids: sampled_surface_ids,
                drew_preview_sources,
            },
            presented_outputs.as_deref(),
        );

        // The frame landed: re-anchor the present-side damage
        // baselines (cursor, post-resize full redraw).
        self.damage.last_presented_cursor = Some((cursor_shape, cursor_hidden));
        self.damage.last_presented_client_cursor = client_cursor_key;
        self.damage.last_presented_cursor_position = Some(cursor_position);
        self.damage.last_presented_cursor_hotspot =
            hw_cursor_visible.then_some(last_committed_hotspot);
        self.damage.last_presented_cursor_pixels =
            hw_cursor_visible.then_some(last_committed_sprite_size);
        self.damage.force_full_redraw = false;

        // When `target_presentation` ran, `present_union_to_targets`
        // already blitted and committed every output target (including
        // mirrors). Running `present_output_targets` again on the same
        // frame would hit `DrmError::Busy` and evict the mirror target.
        if !target_presentation {
            self.present_output_targets(cursor_shape, cursor_hidden);
        }
        self.frame_count += 1;
        if self.frame_count == 1 {
            log::info!(
                "{}: first frame presented (with shell chrome)",
                self.host.name()
            );
        }
        if disarm_freeze_after_present {
            self.capture.screenshot_freeze.disarm();
            self.shell.set_screenshot_freeze(false);
            self.damage.force_full_redraw = true;
            self.invalidate_all_surface_damage();
        }
        Ok(PresentationOutcome::Submitted)
    }

    fn handle_single_surface_acquire_error(
        &mut self,
        error: optics_gfx::Error,
        frame_capture: &mut Option<FrameCapture>,
        damage: &FrameDamage,
    ) -> Result<PresentationOutcome, Box<dyn std::error::Error>> {
        match error {
            error if error.0 == optics_gfx::sys::optics_gfx_result::OPTICS_GFX_ERROR_BUSY => {
                log::trace!("frame acquire deferred: image lease still held: {error}");
                if let Some(capture) = frame_capture.take() {
                    refuse_capture_target(
                        &self.capture.capture_worker,
                        capture.target,
                        "image lease pending before capture".to_owned(),
                        &self.journal,
                        &self.ipc,
                    );
                }
                self.damage.pending_damage = Some(match self.damage.pending_damage.take() {
                    Some(pending) => union_frame_damage(pending, damage.clone()),
                    None => damage.clone(),
                });
                Ok(PresentationOutcome::Retry {
                    wait: RetryWait::BackendEvent,
                })
            }
            error if error.0 == optics_gfx::sys::optics_gfx_result::OPTICS_GFX_ERROR_TIMEOUT => {
                // A capture bound by the pre-pass never got its frame; refuse
                // it so the worker lane is released for the next iteration.
                log::debug!("frame acquire timed out: {error}");
                if let Some(capture) = frame_capture.take() {
                    refuse_capture_target(
                        &self.capture.capture_worker,
                        capture.target,
                        "output frame timed out before capture".to_owned(),
                        &self.journal,
                        &self.ipc,
                    );
                }
                // The previous frame's GPU work did not retire inside the
                // frame timeout (or the presentation engine released no
                // swapchain image): transient. No gfx frame exists, so this
                // damage has no epoch entry yet. Carry it forward verbatim;
                // collapsing to Full here is what turned a transient acquire
                // miss into three full-output repaints.
                self.damage.pending_damage = Some(match self.damage.pending_damage.take() {
                    Some(pending) => union_frame_damage(pending, damage.clone()),
                    None => damage.clone(),
                });
                Ok(PresentationOutcome::Retry {
                    wait: RetryWait::Deadline,
                })
            }
            _ => {
                if let Some(capture) = frame_capture.take() {
                    refuse_capture_target(
                        &self.capture.capture_worker,
                        capture.target,
                        "output changed before capture".to_owned(),
                        &self.journal,
                        &self.ipc,
                    );
                }
                let (nw, nh) = self.host.physical_size();
                match self.surface.resize(nw, nh) {
                    Ok(()) => {}
                    Err(error)
                        if error.0 == optics_gfx::sys::optics_gfx_result::OPTICS_GFX_ERROR_BUSY =>
                    {
                        // A scanout lease still owns the old ring image. Keep
                        // the pending damage and retry once the corresponding
                        // page flip releases it.
                        self.damage.pending_damage =
                            Some(match self.damage.pending_damage.take() {
                                Some(pending) => union_frame_damage(pending, damage.clone()),
                                None => damage.clone(),
                            });
                        return Ok(PresentationOutcome::Retry {
                            wait: RetryWait::BackendEvent,
                        });
                    }
                    Err(error) => return Err(error.into()),
                }
                // The frame size a stream negotiated at start no longer
                // matches the output: freeze each affected stream with
                // `StreamGeometryChanged` so consumers renegotiate at the
                // new geometry instead of compositing mismatched frames
                // (ADR-0126). Runs after the resize so the new surface size
                // is the geometry streams are compared against.
                self.handle_output_geometry_change();
                // Out-of-date / lost: rebuild the swapchain at the current
                // physical size.
                if let Some(capture) = self.capture.pending_capture.take() {
                    refuse_capture_target(
                        &self.capture.capture_worker,
                        capture.target,
                        "output changed before the captured frame became readable".to_owned(),
                        &self.journal,
                        &self.ipc,
                    );
                }
                // The frozen snapshot no longer matches the output geometry;
                // end the session and close the selector rather than
                // presenting a stretched frame or cropping stale pixels.
                if self.capture.screenshot_freeze.armed {
                    self.capture.screenshot_freeze.release_targets();
                    self.shell.set_screenshot_freeze(false);
                    if self.shell.screenshot_active() {
                        self.shell.start_screenshot();
                    }
                }
                self.invalidate_all_surface_damage();
                // Damage tracked against the old framebuffer does not
                // describe the rebuilt one; render the next frame in full.
                self.damage.force_full_redraw = true;
                if let Err(error) = self.surface.prepare_readback() {
                    log::warn!("capture: could not preallocate resized readback staging: {error}");
                }
                // The surface was rebuilt; no backend event exists for it.
                Ok(PresentationOutcome::Retry {
                    wait: RetryWait::Deadline,
                })
            }
        }
    }
}

fn resolve_screenshot_freeze_and_pickers(
    env: PickerResolveEnv<'_>,
    frame_capture: &mut Option<FrameCapture>,
    capturing_frozen_screenshot: &mut bool,
) {
    let PickerResolveEnv {
        capture,
        prompts,
        shell,
        all_windows,
        server,
        journal,
        ipc,
        start,
    } = env;
    // Finish the freeze snapshot pass: the chrome above rendered
    // into the target as well; protocol overlays are included
    // above it. Resolve that whole trigger frame into the
    // on-screen blit, then open the selector over the frozen
    // screen. On failure the selector opens right away over the
    if capture.screenshot_freeze.pending_open
        && (capture.screenshot_freeze.captured || capture.screenshot_freeze.failed)
    {
        // A pending IPC pick opens the selector in its picker
        // mode (ADR-0054); otherwise this is the Print key.
        match prompts.pending_pick_open.take() {
            Some(kind) => {
                if let Some(mode) = screenshot_picker_mode(kind) {
                    shell.start_pick(mode);
                }
            }
            None => shell.start_screenshot(),
        }
        shell.set_screenshot_freeze(capture.screenshot_freeze.captured);
        capture.screenshot_freeze.mark_opened();
    }
    // Confirmation resets the selector before it draws, so this
    // same presentation frame contains the frozen desktop
    // without the selection overlay. Bind that exact frame to
    // the request: the saved pixels are the trigger frame's.
    //
    // A picker-mode confirm (ADR-0054) answers the waiting IPC
    // request instead of the Print-key file path below.
    let screenshot_region = shell.take_screenshot_region();
    let pick_consumed_region = if let Some(region) = screenshot_region
        && let Some(pick) = prompts.pending_pick.take()
    {
        let _ = pick
            .reply
            .send(Ok(tessera_protocol::PickResult::Region { rect: region }));
        true
    } else {
        false
    };
    if let Some(region) = screenshot_region.filter(|_| !pick_consumed_region) {
        *capturing_frozen_screenshot = capture.screenshot_freeze.active();
        let path = screenshot_path(&capture.screenshot_dir);
        let ts = start.elapsed().as_millis() as u64;
        let mutation = tessera_protocol::JournalMutation::Screenshot { region: true };
        if capture.capture_worker.reserve() {
            *frame_capture = Some(FrameCapture {
                crop: Some(region),
                target: CaptureTarget::Screenshot {
                    path,
                    mutation,
                    ts_mono_ms: ts,
                    origin: tessera_protocol::Origin::Chrome,
                },
                cursor: capture.screenshot_freeze.trigger_cursor(),
            });
        } else {
            journal_mutation_effect_and_broadcast(
                journal,
                ipc,
                ts,
                tessera_protocol::Origin::Chrome,
                mutation,
                tessera_protocol::Effect::Refused {
                    reason: "another capture is still being processed".into(),
                },
            );
        }
    }
    // The remaining picker results (ADR-0054): a pixel click
    // binds a 1x1 readback of this exact frame; window, whole-
    // output, and cancellation answer immediately.
    if let Some(point) = shell.take_picked_point()
        && let Some(pick) = prompts.pending_pick.take()
    {
        if pick.kind == tessera_protocol::PickKind::Pixel && capture.capture_worker.reserve() {
            *frame_capture = Some(FrameCapture {
                crop: Some(tessera_primitives::Rect::new(point.x, point.y, 1, 1)),
                target: CaptureTarget::Pixel {
                    point,
                    reply: pick.reply,
                },
                cursor: None,
            });
        } else {
            let _ = pick
                .reply
                .send(Err("another capture is still being processed".into()));
        }
    }
    if let Some(id) = shell.take_picked_window()
        && let Some(pick) = prompts.pending_pick.take()
    {
        let result = if all_windows.windows.iter().any(|w| w.id == id) {
            Ok(tessera_protocol::PickResult::Window { id })
        } else {
            Err("the picked window is gone".to_owned())
        };
        let _ = pick.reply.send(result);
    }
    if let Some(id) = shell.take_picked_workspace()
        && let Some(pick) = prompts.pending_pick.take()
    {
        let result = if server.workspace_output_connector(id).is_some() {
            Ok(tessera_protocol::PickResult::Workspace { id })
        } else {
            Err("the picked workspace is gone".to_owned())
        };
        let _ = pick.reply.send(result);
    }
    if shell.take_pick_output()
        && let Some(pick) = prompts.pending_pick.take()
    {
        // The window-mode whole-output answer keeps the legacy
        // bare shape (no connector) for wire compatibility
        // (ADR-0128).
        let _ = pick
            .reply
            .send(Ok(tessera_protocol::PickResult::Output { connector: None }));
    }
    if let Some(connector) = shell.take_picked_output()
        && let Some(pick) = prompts.pending_pick.take()
    {
        let result = if server
            .output_infos()
            .iter()
            .any(|output| output.connector == connector)
        {
            Ok(tessera_protocol::PickResult::Output {
                connector: Some(connector),
            })
        } else {
            Err("the picked output is gone".to_owned())
        };
        let _ = pick.reply.send(result);
    }
    if shell.take_pick_cancelled()
        && let Some(pick) = prompts.pending_pick.take()
    {
        let _ = pick.reply.send(Ok(tessera_protocol::PickResult::Cancelled));
    }
    // Safety net: a picker overlay that closed without emitting
    // any event still answers its request (ADR-0054).
    let frozen_pick_closed = capture.screenshot_freeze.opened && !shell.screenshot_active();
    let vista_pick_closed = prompts
        .pending_pick
        .as_ref()
        .is_some_and(|pick| vista_pick_mode(pick.kind).is_some())
        && !shell.vista_active();
    if prompts.pending_pick.is_some()
        && (frozen_pick_closed || vista_pick_closed)
        && let Some(pick) = prompts.pending_pick.take()
    {
        let _ = pick.reply.send(Ok(tessera_protocol::PickResult::Cancelled));
    }
}

fn capture_screenshot_freeze_frame(
    env: FreezeCaptureEnv<'_>,
    frame: &mut optics_gfx::Frame<'_>,
    scene: UnionSceneArgs<'_>,
    screenshot_include_cursor: bool,
    human_screenshot_session: bool,
    frozen_trigger_cursor: Option<CaptureCursorState>,
) {
    let FreezeCaptureEnv {
        capture,
        device,
        surface,
        canvas,
        wallpaper,
        renderer,
        server,
        windows,
        all_windows,
        shell,
        cursor_cache,
        clear,
        freeze_backdrop,
        single_surface_shell_us,
    } = env;
    let UnionSceneArgs {
        frame_slot,
        physical_size,
        logical_size,
        scale,
        color_scheme,
        shadow_style,
        render_geometry,
        shell_requires_composition,
        vista_active,
        vista_progress,
        vista_layout,
        window_switcher,
        model_active,
        session_locked,
    } = scene;
    if !capture
        .screenshot_freeze
        .ensure_target(device, surface, frame_slot, physical_size)
    {
        capture.screenshot_freeze.failed = true;
    } else if let Some(target) = capture.screenshot_freeze.target_mut(frame_slot) {
        // The frozen frame shows chrome in its material too
        // (ADR-0253). Its own executor: sharing the live
        // backdrop's capture or filter slots in one frame would
        // give their images a second writer.
        let freeze_plan = if shell_requires_composition || server.shell_panel_presented() {
            backdrop::plan_desktop(shell, server, scale, physical_size)
        } else {
            None
        };
        let freeze_prepared_desktop = (!vista_active && window_switcher.is_none())
            .then(|| PreparedDesktopFrames::collect(server));
        let freeze_slab = match freeze_plan.as_ref() {
            Some(plan) => {
                let captured = match freeze_backdrop.capture_target(device, 0, frame_slot, plan) {
                    Some(capture) => backdrop::capture_desktop(
                        canvas,
                        device,
                        frame,
                        capture,
                        wallpaper,
                        plan,
                        logical_size,
                        clear,
                        true,
                        |canvas, wallpaper| {
                            draw_direct_desktop_scene(
                                canvas,
                                device,
                                renderer,
                                server,
                                wallpaper,
                                &windows.windows,
                                &all_windows.windows,
                                render_geometry,
                                vista_active,
                                vista_progress,
                                vista_layout,
                                window_switcher,
                                color_scheme,
                                shadow_style,
                                None,
                                freeze_prepared_desktop.as_ref(),
                            )
                        },
                    ),
                    None => Err(optics_gfx::Error(
                        optics_gfx::sys::optics_gfx_result::OPTICS_GFX_ERROR_OUT_OF_MEMORY,
                    )),
                };
                match captured {
                    Ok(()) => freeze_backdrop.compose(device, frame, 0, plan),
                    Err(error) => {
                        freeze_backdrop.capture_failed(error);
                        None
                    }
                }
            }
            None => None,
        };
        let capture_ok = (|| -> Result<(), optics_gfx::Error> {
            let s1 = canvas.begin_session(
                optics_gfx::ImageTarget {
                    frame,
                    image: target,
                },
                optics_gfx::CanvasPassOptions {
                    clear: Some(clear),
                    damage: Vec::new(),
                },
            )?;
            draw_wallpaper_background(&s1, device, wallpaper, logical_size, scale);
            s1.end()?;

            if model_active && let Some(wallpaper) = wallpaper.as_mut() {
                wallpaper.draw_model_to(device, frame, target);
            }

            let s2 = canvas.begin_session(
                optics_gfx::ImageTarget {
                    frame,
                    image: target,
                },
                optics_gfx::CanvasPassOptions {
                    clear: None,
                    damage: Vec::new(),
                },
            )?;
            draw_direct_desktop_scene(
                &s2,
                device,
                renderer,
                server,
                wallpaper.as_ref(),
                &windows.windows,
                &all_windows.windows,
                render_geometry,
                vista_active,
                vista_progress,
                vista_layout,
                window_switcher,
                color_scheme,
                shadow_style,
                None,
                freeze_prepared_desktop.as_ref(),
            )?;
            if let Some(slab) = freeze_slab.as_ref() {
                slab.draw(&s2);
            }
            if !vista_active {
                draw_shell_panel(&s2, device, renderer, server, scale);
            }
            let freeze_annotation_strokes = shell.annotation_strokes();
            draw_annotation_strokes(&s2, &freeze_annotation_strokes, scale);

            let (include_live_cursor, cursor_position) = if !human_screenshot_session {
                (false, None)
            } else {
                let client_cursor = screenshot_include_cursor
                    && frozen_trigger_cursor.is_some_and(|cursor| cursor.client_surface);
                (
                    client_cursor,
                    client_cursor
                        .then(|| frozen_trigger_cursor.map(|cursor| cursor.position))
                        .flatten(),
                )
            };
            if shell_requires_composition {
                let _uploads = device.uploads_begin();
                let shell_submit_start = std::time::Instant::now();
                if let Err(error) = unsafe { shell.submit(s2.as_raw() as *mut _) } {
                    log::warn!("compositor: shell chrome render failed: {error}");
                }
                *single_surface_shell_us = single_surface_shell_us.saturating_add(
                    tessera_composite::presentation::duration_to_us(shell_submit_start.elapsed()),
                );
            }
            // Draw window-switcher and Dock live-preview thumbnails AFTER
            // `shell.submit` so their client-surface miniatures sit on
            // top of the opaque FloatingPanel background (`#111622`, alpha=242)
            // inside `card.geometry.preview` (above the disjoint bottom label
            // strip `card.geometry.label`).
            if !session_locked {
                if let Some(presentation) = window_switcher.as_ref() {
                    draw_window_switcher_cards(
                        &s2,
                        device,
                        renderer,
                        server,
                        &windows.windows,
                        scale,
                        presentation,
                    );
                }
                draw_client_overlays(
                    &s2,
                    device,
                    renderer,
                    server,
                    &windows.windows,
                    scale,
                    include_live_cursor,
                    cursor_position,
                );
            }
            if human_screenshot_session
                && screenshot_include_cursor
                && let Some(cursor) = frozen_trigger_cursor
                && !cursor.hidden
                && !cursor.client_surface
            {
                draw_software_cursor(
                    &s2,
                    device,
                    cursor_cache,
                    cursor.position,
                    cursor.shape,
                    scale,
                );
            }
            s2.end()?;
            Ok(())
        })();
        if capture_ok.is_ok() {
            capture.screenshot_freeze.mark_captured(frame_slot);
        } else {
            capture.screenshot_freeze.failed = true;
        }
    }
}

fn draw_union_desktop_pass<'a, 'e, 'f>(
    env: UnionDrawEnv<'a, 'e>,
    frame: &'a mut optics_gfx::Frame<'f>,
    scene: UnionSceneArgs<'_>,
    opts: UnionDrawOptions,
) -> Result<optics_gfx::CanvasSession<'a, &'a mut optics_gfx::Frame<'f>>, Box<dyn std::error::Error>>
{
    let UnionDrawEnv {
        canvas,
        device,
        wallpaper,
        renderer,
        server,
        windows,
        all_windows,
        shell,
        capture,
        bypass,
        clear,
        backdrop,
        workspace_glow,
        cpu,
        single_surface_shell_us,
    } = env;
    let UnionSceneArgs {
        frame_slot,
        physical_size,
        logical_size,
        scale,
        color_scheme,
        shadow_style,
        render_geometry,
        shell_requires_composition,
        vista_active,
        vista_progress,
        vista_layout,
        window_switcher,
        model_active,
        session_locked,
    } = scene;
    let UnionDrawOptions {
        desktop_occluded,
        output_damage_scope,
        wallpaper_occluded,
        gpu,
        reduced_motion,
        glow_now,
    } = opts;
    use gpu_timing::CpuStage;
    if desktop_occluded {
        gpu_timing::begin(gpu, frame, c"desktop");
        let s = canvas.begin_session(
            frame,
            optics_gfx::CanvasPassOptions {
                clear: Some(clear),
                /* Moved, not cloned: this branch is the mutually
                 * exclusive alternative to the overlay pass below,
                 * so the scope has exactly one consumer on each
                 * path. */
                damage: output_damage_scope,
            },
        )?;
        let _uploads = device.uploads_begin();
        // A shell draw failure must not abort the frame: the canvas
        // session is still open and the compositor can still present
        // the desktop scene, exactly as the screenshot path below
        // degrades. Propagating here would drop a live
        // `CanvasSession` mid-pass and forfeit the whole frame.
        let shell_submit_start = std::time::Instant::now();
        if let Err(error) = unsafe { shell.submit(s.as_raw() as *mut _) } {
            log::warn!("compositor: shell chrome render failed: {error}");
        }
        *single_surface_shell_us = (*single_surface_shell_us).saturating_add(
            tessera_composite::presentation::duration_to_us(shell_submit_start.elapsed()),
        );
        Ok(s)
    } else {
        // Determine upfront whether shell chrome participates in this
        // pass so desktop surfaces and shell chrome share a single
        // Canvas pass, eliminating the redundant base-session end
        // and overlay reopen LOAD round-trip across the 8-bit
        // surface.
        let chrome_in_damage_scope = if output_damage_scope.is_empty() {
            true
        } else {
            output_damage_scope
                .iter()
                .any(|area| shell.chrome_intersects_render_area(*area, scale, logical_size))
        };
        let draw_chrome = shell_requires_composition
            && chrome_in_damage_scope
            && (!capture.screenshot_freeze.active() || capture.screenshot_freeze.opened);

        // The backdrop beneath frosted / glass chrome (ADR-0253):
        // captured and filtered at this pass boundary, drawn
        // between the desktop and the chrome below.
        let backdrop_plan = if (draw_chrome || server.shell_panel_presented())
            && !capture.screenshot_freeze.active()
        {
            backdrop::plan_desktop(shell, server, scale, physical_size)
                .and_then(|plan| plan.restrict_to(&output_damage_scope))
        } else {
            None
        };
        let union_prepared_desktop =
            (!vista_active && window_switcher.is_none() && !capture.screenshot_freeze.active())
                .then(|| PreparedDesktopFrames::collect(server));
        let backdrop_slab = match backdrop_plan.as_ref() {
            Some(plan) => {
                gpu_timing::begin(gpu, frame, c"backdrop-capture");
                let captured = match backdrop.capture_target(device, 0, frame_slot, plan) {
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
                            draw_direct_desktop_scene(
                                canvas,
                                device,
                                renderer,
                                server,
                                wallpaper,
                                &windows.windows,
                                &all_windows.windows,
                                render_geometry,
                                vista_active,
                                vista_progress,
                                vista_layout,
                                window_switcher,
                                color_scheme,
                                shadow_style,
                                bypass
                                    .plane_state
                                    .primary_active()
                                    .map(OffloadedSceneLayer::from_placement),
                                union_prepared_desktop.as_ref(),
                            )
                        },
                    ),
                    None => Err(optics_gfx::Error(
                        optics_gfx::sys::optics_gfx_result::OPTICS_GFX_ERROR_OUT_OF_MEMORY,
                    )),
                };
                gpu_timing::end(gpu, frame);
                match captured {
                    Ok(()) => {
                        gpu_timing::begin(gpu, frame, c"backdrop-filter");
                        let slab = backdrop.compose(device, frame, 0, plan);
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
        };

        let workspace_glow_output = if !session_locked && !capture.screenshot_freeze.active() {
            workspace_glow.prepare(
                "__union__",
                device,
                frame,
                physical_size.0,
                physical_size.1,
                scale,
                glow_now,
                reduced_motion,
            )
        } else {
            None
        };

        gpu_timing::begin(gpu, frame, c"desktop");
        cpu.end_stage(CpuStage::Scene);
        let active = begin_desktop_output(
            canvas,
            device,
            frame,
            wallpaper,
            logical_size,
            scale,
            clear,
            output_damage_scope,
            model_active && !capture.screenshot_freeze.active(),
            wallpaper_occluded,
        )?;
        cpu.end_stage(CpuStage::Begin);
        if capture.screenshot_freeze.active() {
            if let Some(image) = capture.screenshot_freeze.image() {
                active.draw_image(
                    image,
                    0.0,
                    0.0,
                    physical_size.0 as f32,
                    physical_size.1 as f32,
                );
            }
        } else {
            // A local capture has no pixels for the rest of the
            // output (or the effect failed), so draw the normal
            // desktop base once before overlaying the effect.
            draw_direct_desktop_scene(
                &active,
                device,
                renderer,
                server,
                wallpaper.as_ref(),
                &windows.windows,
                &all_windows.windows,
                render_geometry,
                vista_active,
                vista_progress,
                vista_layout,
                window_switcher,
                color_scheme,
                shadow_style,
                bypass
                    .plane_state
                    .primary_active()
                    .map(OffloadedSceneLayer::from_placement),
                union_prepared_desktop.as_ref(),
            )?;
        }

        cpu.end_stage(CpuStage::DrawDesktop);
        if let Some(slab) = backdrop_slab.as_ref() {
            slab.draw(&active);
        }

        if !vista_active {
            draw_shell_panel(&active, device, renderer, server, scale);
        }

        if !session_locked && !capture.screenshot_freeze.active() {
            let annotation_strokes = shell.annotation_strokes();
            draw_annotation_strokes(&active, &annotation_strokes, scale);
        }

        if let Some(glow) = workspace_glow_output.as_ref() {
            glow.draw(&active);
        }

        if draw_chrome {
            let _uploads = device.uploads_begin();
            // See the occluded branch above: a shell chrome draw
            // failure degrades to a chrome-less frame instead of
            // dropping the still-open session.
            let shell_submit_start = std::time::Instant::now();
            if let Err(error) = unsafe { shell.submit(active.as_raw() as *mut _) } {
                log::warn!("compositor: shell chrome render failed: {error}");
            }
            *single_surface_shell_us = (*single_surface_shell_us).saturating_add(
                tessera_composite::presentation::duration_to_us(shell_submit_start.elapsed()),
            );
        }

        cpu.end_stage(CpuStage::DrawChrome);
        // Draw window-switcher and Dock live-preview thumbnails AFTER
        // `shell.submit` so their client-surface miniatures sit on
        // top of the opaque FloatingPanel background (`#111622`, alpha=242)
        // inside `card.geometry.preview` (above the disjoint bottom label
        // strip `card.geometry.label`).
        if !session_locked
            && !capture.screenshot_freeze.active()
            && let Some(presentation) = window_switcher.as_ref()
        {
            draw_window_switcher_cards(
                &active,
                device,
                renderer,
                server,
                &windows.windows,
                scale,
                presentation,
            );
        }

        Ok(active)
    }
}

#[derive(Clone, Copy)]
struct UnionSceneArgs<'a> {
    frame_slot: usize,
    physical_size: (u32, u32),
    logical_size: (u32, u32),
    scale: f32,
    color_scheme: tessera_desktop::settings::ColorScheme,
    shadow_style: tessera_desktop::window::WindowShadowStyle,
    render_geometry: RenderGeometry,
    shell_requires_composition: bool,
    vista_active: bool,
    vista_progress: f32,
    vista_layout: Option<&'a tessera_shell::layout::vista::VistaLayout>,
    window_switcher: Option<&'a tessera_shell::component::WindowSwitcherPresentation>,
    model_active: bool,
    session_locked: bool,
}

struct FreezeCaptureEnv<'a> {
    capture: &'a mut super::super::state::CaptureState,
    device: &'a optics_gfx::Device,
    surface: &'a optics_gfx::Surface,
    canvas: &'a mut optics_gfx::Canvas,
    wallpaper: &'a mut Option<wallpaper::Wallpaper>,
    renderer: &'a mut tessera_composite::Renderer,
    server: &'a tessera_wayland::Server,
    windows: &'a tessera_wayland::Derived,
    all_windows: &'a tessera_wayland::Derived,
    shell: &'a mut tessera_shell::Shell,
    cursor_cache: &'a mut cursor::CursorCache,
    clear: u32,
    freeze_backdrop: &'a mut super::super::backdrop::ChromeBackdrop,
    single_surface_shell_us: &'a mut u32,
}

struct UnionDrawEnv<'a, 'e> {
    canvas: &'a mut optics_gfx::Canvas,
    device: &'e optics_gfx::Device,
    wallpaper: &'e mut Option<wallpaper::Wallpaper>,
    renderer: &'e mut tessera_composite::Renderer,
    server: &'e tessera_wayland::Server,
    windows: &'e tessera_wayland::Derived,
    all_windows: &'e tessera_wayland::Derived,
    shell: &'e mut tessera_shell::Shell,
    capture: &'e super::super::state::CaptureState,
    bypass: &'e BypassState,
    clear: u32,
    backdrop: &'e mut super::super::backdrop::ChromeBackdrop,
    workspace_glow: &'e mut super::super::workspace_glow::WorkspaceGlowState,
    cpu: &'e mut gpu_timing::CpuRecording,
    single_surface_shell_us: &'e mut u32,
}

struct UnionDrawOptions {
    desktop_occluded: bool,
    output_damage_scope: Vec<optics_gfx::CanvasRenderArea>,
    wallpaper_occluded: bool,
    gpu: bool,
    reduced_motion: bool,
    glow_now: std::time::Instant,
}

struct PickerResolveEnv<'a> {
    capture: &'a mut super::super::state::CaptureState,
    prompts: &'a mut super::super::state::PromptState,
    shell: &'a mut tessera_shell::Shell,
    all_windows: &'a tessera_wayland::Derived,
    server: &'a tessera_wayland::Server,
    journal: &'a std::sync::Arc<
        std::sync::Mutex<tessera_audit::AuditLog<tessera_audit::journal::Entry>>,
    >,
    ipc: &'a Option<tessera_ipc::Server>,
    start: std::time::Instant,
}

struct UnionPresentArgs<'a> {
    completion_fence: tessera_platform::sync::CompletionFence,
    present_targets: Option<&'a [String]>,
    target_presentation: bool,
    frame_slot: usize,
    image_index: usize,
    repaint: &'a FrameDamage,
    scanout_damage: &'a FrameDamage,
    cursor_shape: u32,
    cursor_hidden: bool,
    cursor_position: (i32, i32),
    hw_cursor_visible: bool,
    client_cursor_key: Option<(usize, u64)>,
    last_committed_hotspot: (u32, u32),
    last_committed_sprite_size: (u32, u32),
    drew_preview_sources: bool,
    dmabuf_stream_capture_due: bool,
    session_locked: bool,
    capture_for_present: Option<PendingCapture>,
    disarm_freeze_after_present: bool,
}
