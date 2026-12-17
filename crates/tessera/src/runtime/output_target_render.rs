//! Normal-frame rendering into one native target per physical output.
//!
//! The legacy union swapchain is still used for capture/screenshot frames and
//! as a failure fallback while those consumers migrate, but the ordinary
//! desktop no longer presents a union image. Each extended output renders its
//! own logical rectangle into a mode-sized target; a mirror target receives a
//! blit of its source target with the fitted letterbox. Every target has its
//! own gfx ring, KMS slot, and page flip.

use super::output_target::{
    RetainedSourceExport, TargetImportCache, TargetImportDesc, drm_target_commit_is_transient,
    export_target_dmabuf, frame_acquire_timeout_ns, gfx_format_for_drm,
    gfx_target_acquire_is_transient,
};
use super::*;
use std::os::fd::OwnedFd;
use tessera_platform::host::RenderTargetCommit;
use tessera_platform::sync::{CompletionFence, merge_completions};
use tessera_wayland::PresentedSurfaces;

/// Bilinear-filter pixel margin added around projected source damage on mirror
/// targets so upscaling/downscaling filter taps never sample stale border texels
/// (ADR-0250, `[INV-ARCH-160]`).
const MIRROR_DAMAGE_MARGIN_PX: i32 = 2;

mod geometry;
mod plan;
#[cfg(test)]
mod tests;

use geometry::*;
use plan::*;

impl CompositorRuntime<'_> {
    /// Retire exactly the buffer uses covered by this successful presentation.
    /// An unmerged completion set progresses through the server's wake source,
    /// including when clients stop producing frames while waiting for release.
    pub(super) fn release_retired_buffers_after_composited_frame(
        &mut self,
        presented_outputs: Option<&[&str]>,
        completion: CompletionFence,
    ) {
        if self.host.presents_through_host_swapchain() {
            if self.server.retired_buffers_pending() {
                self.release_nested_retired_buffers();
            }
            return;
        }

        let fences = completion.into_read_completions();
        if self
            .server
            .retired_buffers_pending_on_outputs(presented_outputs)
        {
            self.server
                .release_retired_buffers_on_outputs(presented_outputs, &fences);
        }
        self.retained_output_completions
            .record(presented_outputs, &fences);
    }

    pub(super) fn release_retired_buffers_after_direct_scanout(
        &mut self,
        presented_outputs: &[&str],
        completion: CompletionFence,
    ) {
        self.release_retired_buffers_after_composited_frame(Some(presented_outputs), completion);
    }

    pub(super) fn release_idle_retired_buffers(&mut self) {
        if !self.server.retired_buffers_pending() {
            return;
        }
        if self.host.presents_through_host_swapchain() {
            self.release_nested_retired_buffers();
            return;
        }
        let (has_unscoped, pending_outputs) = self.server.retired_buffer_pending_outputs();
        let fences = self
            .retained_output_completions
            .completion_for_idle(has_unscoped, &pending_outputs);
        self.server
            .release_retired_buffers_on_outputs(None, &fences);
    }

    fn release_nested_retired_buffers(&mut self) {
        if self.nested_completion.is_none() {
            let wait_start = std::time::Instant::now();
            self.active_frame_profile
                .flags
                .insert(tessera_composite::presentation::FrameFlags::HAD_WAIT_IDLE);
            self.device.wait_idle();
            self.active_frame_profile.stages.sync_wait_us = self
                .active_frame_profile
                .stages
                .sync_wait_us
                .saturating_add(tessera_composite::presentation::duration_to_us(
                    wait_start.elapsed(),
                ));
            self.nested_completion = Some(Vec::new());
        }
        if let Some(fences) = &self.nested_completion {
            self.server.release_retired_buffers_on_outputs(None, fences);
        }
    }

    /// Whether the normal frame can use the per-output target path.
    ///
    /// Capture, screenshot freeze, streams, and session lock still compose into
    /// the union surface before presenting through targets. Active KMS overlay
    /// offload runs natively on per-output targets (ADR-0268).
    pub(super) fn can_render_output_targets(&self) -> bool {
        if self.host.name() != "drm" || !self.host.is_active() {
            return false;
        }
        if self.server.session_locked()
            || self.capture.screenshot_freeze.armed
            || self.capture.screenshot_freeze.active()
            || self.capture.pending_capture.is_some()
            || self
                .interaction_domains
                .pending_interaction_domain_capture
                .is_some()
            || self.capture.pending_window_capture.is_some()
            || self.prompts.pending_pick.is_some()
            || self.capture.streams.any_output_live()
            || self.server.lock_confirmation_pending()
        {
            return false;
        }
        self.output_targets_cover_all_physical()
    }

    /// Map union-physical damage onto one output target's local pixel
    /// coordinates, or return `None` when this output has no changed pixels and
    /// does not owe an initial presentation.
    fn target_damage(
        &self,
        output: &tessera_desktop::output::OutputInfo,
        target: &OutputTarget,
        damage: &FrameDamage,
    ) -> Option<FrameDamage> {
        if target.needs_present || matches!(damage, FrameDamage::Full) {
            return Some(FrameDamage::Full);
        }
        let Some(source) = self.host.output_source_rect(&output.connector) else {
            return Some(FrameDamage::Full);
        };
        // A transformed output's damage stays in its upright drawing space;
        // the render loop rotates it for the scanout target (ADR-0273).
        target_damage_frame(damage, source, drawing_size(output, target.mode))
    }

    /// Present a composed union image through every physical output target.
    ///
    /// Capture, screenshot freeze, and active streams need one desktop-wide
    /// image as their source. This method keeps that image as a capture
    /// composition while each CRTC still presents a mode-sized target with
    /// independent flip/callback scope. It returns the non-mirror connectors
    /// that reached KMS; mirrors are presentation aliases and do not receive a
    /// second callback.
    pub(super) fn present_union_to_targets(
        &mut self,
        cursor_shape: u32,
        cursor_hidden: bool,
    ) -> Result<(Vec<String>, CompletionFence), Box<dyn std::error::Error>> {
        let Some(presented) = self.host.presented_dmabuf() else {
            return Ok((Vec::new(), CompletionFence::Signaled));
        };
        let plan = self.presentation_plan();
        let acquire_timeout_ns = frame_acquire_timeout_ns(plan.interval);
        let groups = plan.groups.clone();
        let outputs = self.server.output_infos();
        let software_cursor = self.uses_software_cursor();
        let explicit_sync = self.host.explicit_sync();
        let cursor = self.input_acc.cursor;
        let format = gfx_format_for_drm(presented.fourcc);

        let mut targets = std::mem::take(&mut self.output_targets);
        let mut presented_sources = Vec::new();
        let mut submitted_groups = Vec::new();
        let mut blocked_groups = Vec::new();
        let mut kms_fences: Vec<CompletionFence> = Vec::new();

        for group in groups.iter() {
            if group
                .outputs
                .iter()
                .any(|connector| self.host.output_presentation_pending(connector))
            {
                blocked_groups.push(group.outputs.clone());
                continue;
            }
            let mut group_targets = GroupTargets::take_from(&mut targets, &group.outputs);
            let mut permanently_failed = std::collections::BTreeSet::new();
            let mut group_ok = true;

            {
                let mut submitted_frames: Vec<(usize, optics_gfx::SubmittedFrame<'_>)> =
                    Vec::with_capacity(group.outputs.len());
                let mut commit_batch: Vec<RenderTargetCommit> =
                    Vec::with_capacity(group.outputs.len());

                for connector in &group.outputs {
                    let Some(idx) = group_targets.index_of(connector) else {
                        group_ok = false;
                        break;
                    };
                    let Some(output) = outputs.iter().find(|o| o.connector == *connector) else {
                        permanently_failed.insert(connector.clone());
                        group_ok = false;
                        break;
                    };
                    let Some(source_connector) =
                        output.role.mirror_source().or(Some(&output.connector))
                    else {
                        group_ok = false;
                        break;
                    };
                    let Some(source_rect) = self.host.output_source_rect(source_connector) else {
                        permanently_failed.insert(connector.clone());
                        group_ok = false;
                        break;
                    };
                    let mode = group_targets.meta[idx].mode;
                    let meta = &mut group_targets.meta[idx];
                    meta.import_cache.begin_frame();
                    let (image, pending_acquire_fence) = match meta.import_cache.get_or_import(
                        self.device,
                        TargetImportDesc {
                            fd: &presented.fd,
                            width: presented.width,
                            height: presented.height,
                            stride: presented.stride,
                            modifier: presented.modifier,
                            format,
                            color_pipeline: presented.color_pipeline,
                            acquire_fence: presented.acquire_fence.as_ref(),
                        },
                    ) {
                        Ok(imported) => imported,
                        Err(error) => {
                            log::warn!(
                                "{}: cannot import composed image for target {connector}: {error}",
                                self.host.name()
                            );
                            permanently_failed.insert(connector.clone());
                            group_ok = false;
                            break;
                        }
                    };
                    let (fx, fy, fw, fh) = if output.role.is_mirror() {
                        output.content_fraction()
                    } else {
                        (0.0, 0.0, 1.0, 1.0)
                    };
                    let dst_x = fx * mode.0 as f32;
                    let dst_y = fy * mode.1 as f32;
                    let dst_w = fw * mode.0 as f32;
                    let dst_h = fh * mode.1 as f32;
                    let full_w = presented.width.max(1) as f32;
                    let full_h = presented.height.max(1) as f32;
                    let acquire_start = std::time::Instant::now();
                    let acquire_res = group_targets.surfaces[idx].begin_frame_timeout_with_damage(
                        acquire_timeout_ns,
                        &optics_gfx::Damage::Full,
                    );
                    self.active_frame_profile.stages.acquire_us =
                        self.active_frame_profile.stages.acquire_us.saturating_add(
                            tessera_composite::presentation::duration_to_us(
                                acquire_start.elapsed(),
                            ),
                        );
                    let mut frame = match acquire_res {
                        Ok(frame) => frame,
                        Err(error) => {
                            log::debug!(
                                "{}: capture target frame unavailable for {connector}: {error}",
                                self.host.name()
                            );
                            if !gfx_target_acquire_is_transient(&error) {
                                permanently_failed.insert(connector.clone());
                            }
                            group_ok = false;
                            break;
                        }
                    };
                    let gpu_sample = meta.gpu_timing.begin(
                        &frame,
                        connector,
                        &FrameDamage::Full,
                        &FrameDamage::Full,
                        self.damage.client_damage.assessment_sequence(),
                        &mut self.active_frame_profile.pixels,
                    );
                    let gpu = gpu_sample.is_some();
                    let render_start = std::time::Instant::now();
                    let shell_submit_us: u32 = 0;
                    let mut submit_elapsed_us: u32 = 0;
                    let submitted = (|| -> Result<optics_gfx::SubmittedFrame<'_>, String> {
                        gpu_timing::begin(gpu, &frame, c"union-blit");
                        let session = group_targets.canvases[idx]
                            .begin_session(
                                &mut frame,
                                optics_gfx::CanvasPassOptions {
                                    clear: Some(optics_gfx::rgba(0, 0, 0, 255)),
                                    damage: Vec::new(),
                                },
                            )
                            .map_err(|error| error.to_string())?;
                        if let Some(fence) = pending_acquire_fence {
                            session
                                .wait_dmabuf_acquire(image, fence)
                                .map_err(|error| error.to_string())?;
                        }
                        // A transformed output's union slice is upright; draw it
                        // once under the transform to fill its panel (ADR-0273).
                        let union_transform = output.geometry.transform;
                        let (draw_rect, transformed) = if !output.role.is_mirror()
                            && union_transform != tessera_primitives::Transform::Normal
                        {
                            let upright = drawing_size(output, mode);
                            ((0.0, 0.0, upright.0 as f32, upright.1 as f32), true)
                        } else {
                            ((dst_x, dst_y, dst_w, dst_h), false)
                        };
                        if transformed {
                            session.save();
                            apply_output_transform(&session, union_transform, mode);
                        }
                        session.draw_image_with(
                            image,
                            draw_rect,
                            &optics_gfx::ImageDrawOpts {
                                src: Some((
                                    source_rect.origin.x as f32 / full_w,
                                    source_rect.origin.y as f32 / full_h,
                                    source_rect.size.w.max(1) as f32 / full_w,
                                    source_rect.size.h.max(1) as f32 / full_h,
                                )),
                                opaque_only: true,
                                ..Default::default()
                            },
                        );
                        if transformed {
                            session.restore();
                        }
                        if output.role.is_mirror() && !software_cursor && !cursor_hidden {
                            let source_scale = outputs
                                .iter()
                                .find(|candidate| candidate.connector == *source_connector)
                                .map_or(1.0, |source| source.geometry.scale.as_f32());
                            if let Some(cursor_sprite) =
                                self.cursor_cache
                                    .get(self.device, cursor_shape, source_scale)
                            {
                                let fit = dst_w / source_rect.size.w.max(1) as f32;
                                let origin = outputs
                                    .iter()
                                    .find(|candidate| candidate.connector == *source_connector)
                                    .map_or(tessera_primitives::Point::default(), |source| {
                                        source.geometry.logical_origin
                                    });
                                let cursor_x =
                                    dst_x + (cursor.0 - origin.x as f32) * source_scale * fit;
                                let cursor_y =
                                    dst_y + (cursor.1 - origin.y as f32) * source_scale * fit;
                                session.draw_image(
                                    &cursor_sprite.image,
                                    cursor_x - cursor_sprite.xhot * fit,
                                    cursor_y - cursor_sprite.yhot * fit,
                                    cursor_sprite.width * fit,
                                    cursor_sprite.height * fit,
                                );
                            }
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
                                "{}: capture target render failed for {connector}: {error}",
                                self.host.name()
                            );
                            permanently_failed.insert(connector.clone());
                            group_ok = false;
                            break;
                        }
                    };
                    let export_start = std::time::Instant::now();
                    let export_result =
                        export_target_dmabuf(&group_targets.surfaces[idx], explicit_sync);
                    self.active_frame_profile.stages.submit_us =
                        self.active_frame_profile.stages.submit_us.saturating_add(
                            tessera_composite::presentation::duration_to_us(export_start.elapsed()),
                        );
                    let exported = match export_result {
                        Ok(exported) => exported,
                        Err(error) => {
                            log::warn!(
                                "{}: capture target export failed for {connector}: {error}",
                                self.host.name()
                            );
                            permanently_failed.insert(connector.clone());
                            group_ok = false;
                            break;
                        }
                    };
                    submitted_frames.push((idx, submitted));
                    commit_batch.push(RenderTargetCommit {
                        gpu_sample,
                        ..RenderTargetCommit::from_exported(connector.clone(), exported)
                    });
                }

                if group_ok && !commit_batch.is_empty() {
                    let commit_start = std::time::Instant::now();
                    let commit_res = self.host.present_render_targets(commit_batch);
                    self.active_frame_profile.stages.commit_us =
                        self.active_frame_profile.stages.commit_us.saturating_add(
                            tessera_composite::presentation::duration_to_us(commit_start.elapsed()),
                        );
                    match commit_res {
                        Ok(kms_fence) => {
                            kms_fences.push(kms_fence);
                            for (idx, submitted) in submitted_frames {
                                if let Err(error) = submitted.present() {
                                    log::warn!(
                                        "{}: capture target ring advance failed for {}: {error}",
                                        self.host.name(),
                                        group_targets.meta[idx].connector
                                    );
                                    permanently_failed
                                        .insert(group_targets.meta[idx].connector.clone());
                                } else {
                                    group_targets.meta[idx].needs_present = false;
                                    group_targets.meta[idx].last_source_export = None;
                                    group_targets.meta[idx].last_mirror_cursor_rect = None;
                                }
                            }
                            submitted_groups.push(group.outputs.clone());
                            presented_sources.extend(
                                group
                                    .outputs
                                    .iter()
                                    .filter(|connector| {
                                        outputs.iter().any(|output| {
                                            output.connector == **connector
                                                && !output.role.is_mirror()
                                        })
                                    })
                                    .cloned(),
                            );
                        }
                        Err(error) => {
                            drop(submitted_frames);
                            if drm_target_commit_is_transient(&error) {
                                log::debug!(
                                    "{}: capture target group commit deferred: {error}",
                                    self.host.name()
                                );
                            } else {
                                log::warn!(
                                    "{}: capture target group commit failed: {error}",
                                    self.host.name()
                                );
                                permanently_failed.extend(group.outputs.iter().cloned());
                            }
                        }
                    }
                }
            }

            group_targets.return_to(&mut targets, &permanently_failed);
        }

        self.output_targets = targets;
        if groups.len() > 1 {
            if !submitted_groups.is_empty() {
                self.vblank_wait_groups = submitted_groups;
            } else if !blocked_groups.is_empty() {
                self.vblank_wait_groups = blocked_groups;
            }
        } else {
            self.vblank_wait_groups.clear();
        }
        Ok((presented_sources, merge_completions(kms_fences)))
    }

    /// Whether every physical output has a compositor target.
    pub(super) fn output_targets_cover_all_physical(&self) -> bool {
        let physical = self
            .server
            .output_infos()
            .iter()
            .filter(|output| output.kind.is_physical())
            .collect::<Vec<_>>();
        !physical.is_empty()
            && physical
                .iter()
                .all(|output| self.output_targets.contains_key(&output.connector))
    }

    /// Whether a union-composed frame (capture, freeze, stream, or fallback
    /// chrome state) can present through every physical output target.
    pub(super) fn can_present_union_targets(&self) -> bool {
        if self.host.name() != "drm" || !self.bypass.plane_state.is_empty() {
            return false;
        }
        self.output_targets_cover_all_physical()
    }

    /// Resolve live DMA-BUF descriptors for every active per-output KMS
    /// overlay/underlay placement (ADR-0291).
    pub(super) fn active_overlay_dmabufs(
        &self,
    ) -> std::collections::BTreeMap<
        String,
        (
            tessera_composite::presentation::AuxPlanePlacement,
            tessera_primitives::SurfaceDmabuf,
        ),
    > {
        if self.bypass.plane_state.is_empty() {
            return std::collections::BTreeMap::new();
        }
        let sets = self.server.desktop_frame_sets();
        let mut resolved = std::collections::BTreeMap::new();
        for (connector, active) in self.bypass.plane_state.iter() {
            if let Some(frame) = sets
                .dmabuf
                .iter()
                .find(|frame| frame.id == active.surface_id)
            {
                resolved.insert(connector.to_owned(), (active.clone(), frame.clone()));
            }
        }
        resolved
    }

    /// Resolve the live DMA-BUF descriptor for the first active KMS overlay
    /// placement, if its surface is still mapped and visible.
    pub(super) fn active_overlay_dmabuf(
        &self,
    ) -> Option<(
        tessera_composite::presentation::AuxPlanePlacement,
        tessera_primitives::SurfaceDmabuf,
    )> {
        let active = self.bypass.plane_state.primary_active()?.clone();
        let sets = self.server.desktop_frame_sets();
        // `sets.dmabuf` covers both toplevel surfaces (overlay above Primary)
        // and subsurfaces (video underlay below Primary, ADR-0277).
        let frame = sets
            .dmabuf
            .into_iter()
            .find(|frame| frame.id == active.surface_id)?;
        Some((active, frame))
    }

    /// Render and present the ordinary desktop through per-output targets.
    ///
    /// Processes each presentation group independently:
    /// - Groups with an in-flight KMS flip are skipped without invalidating
    ///   their damage history or tearing down their targets.
    /// - Undamaged groups (and undamaged peers inside a multi-source group)
    ///   skip rendering cleanly.
    /// - Source targets use gfx's native damage ledger (`repaint_scope()`)
    ///   and single-pass desktop rendering (`begin_desktop_output`).
    /// - `SubmittedFrame`s are held until `present_render_targets()` accepts
    ///   the atomic commit; transient KMS/acquire errors abandon the slot
    ///   without advancing the ring or destroying Vulkan surfaces.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_output_targets(
        &mut self,
        damage: &FrameDamage,
        primary_damage: &FrameDamage,
        changed_overlay_surfaces: &[usize],
        sampled_surface_ids: &[usize],
        cursor_shape: u32,
        cursor_hidden: bool,
        client_cursor_on_hw_plane: bool,
        client_cursor_key: Option<(usize, u64)>,
        last_committed_hotspot: (u32, u32),
        last_committed_sprite_size: (u32, u32),
        mirror_cursor_dirty: bool,
        window_switcher: Option<&tessera_shell::component::WindowSwitcherPresentation>,
    ) -> Result<PresentationOutcome, Box<dyn std::error::Error>> {
        let active_overlays = self.active_overlay_dmabufs();
        if active_overlays.len() != self.bypass.plane_state.len() {
            let missing_outputs: Vec<String> = self
                .bypass
                .plane_state
                .iter()
                .filter(|(connector, _)| !active_overlays.contains_key(*connector))
                .map(|(connector, _)| (*connector).to_owned())
                .collect();
            for output in missing_outputs {
                self.bypass.plane_state.deactivate_output(&output);
            }
            self.damage.force_full_redraw = true;
            self.invalidate_all_surface_damage();
            return Ok(PresentationOutcome::Retry {
                wait: RetryWait::BackendEvent,
            });
        }
        let target_primary_damage = if !active_overlays.is_empty() {
            primary_damage
        } else {
            damage
        };

        let plan = self.presentation_plan();
        let acquire_timeout_ns = frame_acquire_timeout_ns(plan.interval);
        let groups = plan.groups.clone();
        let outputs = self.server.output_infos();
        let primary = outputs
            .iter()
            .find(|output| output.kind.is_physical() && !output.role.is_mirror())
            .map(|output| output.connector.clone());
        let mirrored_sources: std::collections::BTreeSet<String> = outputs
            .iter()
            .filter_map(|output| output.role.mirror_source().map(str::to_owned))
            .collect();
        // Resolved while the output slice is borrowed: the frame's late
        // bookkeeping runs after several `&mut self` calls, and holding the
        // borrow across them would be a compile error the kind that invites a
        // gratuitous `.to_vec()`. This is the only fact it needs.
        let primary_scale = outputs
            .iter()
            .find(|output| output.kind.is_physical() && !output.role.is_mirror())
            .map_or(self.host.scale(), |output| output.geometry.scale.as_f32());
        let color_scheme = self.shell.design().scheme;
        let shadow_style = self
            .config
            .as_ref()
            .map(|config| config.ui.window_shadow)
            .unwrap_or_default();
        let reveal = self.shell.overview_reveal();
        let overview_active = reveal.is_some();
        let overview_progress = reveal.unwrap_or_default();
        let overview_layout = if overview_active {
            self.shell.overview_layout()
        } else {
            None
        };
        let wallpaper_occluded = !overview_active
            && !self.server.workspace_slide_pending()
            && !self.server.transitions_pending()
            && self.space_use.client_owns_output();
        let model_active = !wallpaper_occluded
            && self
                .wallpaper
                .as_ref()
                .is_some_and(wallpaper::Wallpaper::has_model);
        let drew_preview_sources =
            overview_active || window_switcher.is_some() || self.server.workspace_slide_pending();
        let special_full = drew_preview_sources || model_active;
        let shell_composes = self.shell.requires_composition();
        let software_cursor = self.uses_software_cursor();
        let explicit_sync = self.host.explicit_sync();
        let cursor = self.input_acc.cursor;

        // Scanout owes a complete framebuffer. The gfx ring already contains
        // the static background, so record every visible foreground pixel
        // against that baseline, even for a client mapped before the first flip.
        let startup_foreground = self
            .damage
            .startup_backdrop
            .filter(|&baseline| {
                baseline == (self.server.outputs_revision(), self.clear)
                    && self.frame_count == 0
                    && !self.server.session_locked()
                    && !special_full
                    && !wallpaper_occluded
                    && (!software_cursor || cursor_hidden)
                    && active_overlays.is_empty()
                    && self.server.closing_frame_views().is_empty()
            })
            .and_then(|_| {
                let mut regions = self.shell.painted_regions(self.input_acc.display_size)?;
                regions.extend(self.damage.client_damage.visible_bounds());
                for window in &self.windows.windows {
                    let rect = self.server.window_render_rect(window.id).unwrap_or(
                        tessera_primitives::Rect {
                            origin: window.position,
                            size: window.size,
                        },
                    );
                    regions.push(damage::decorated_window_bounds(rect, shadow_style));
                }
                Some(regions)
            });
        if self.frame_count == 0 {
            log::trace!(target: "tessera::cpu_frame",
                "stage=startup_backdrop prepared={:?} revision={} clear={} surfaces={} windows={} software_cursor={} hidden={} foreground_rects={:?}",
                self.damage.startup_backdrop, self.server.outputs_revision(), self.clear,
                sampled_surface_ids.len(), self.windows.windows.len(), software_cursor, cursor_hidden,
                startup_foreground.as_ref().map(Vec::len));
        }

        let mut blocked_groups: Vec<Vec<String>> = Vec::new();
        let mut submitted_groups: Vec<Vec<String>> = Vec::new();
        let mut presented_sources = Vec::new();
        let mut committed_fences: Vec<CompletionFence> = Vec::new();
        let mut transient_retry: Option<RetryWait> = None;
        let mut any_permanent_failure = false;
        let mut cursor_fallback = false;
        let mut reconfigured_or_inactive = false;
        // Per-output overlay/underlay rejection tracking: `(connector, commit_refused)`.
        // Only outputs whose commit actually failed are deactivated and memoized,
        // leaving healthy outputs' active bypass planes untouched (ADR-0291).
        let mut rejected_overlay_outputs: Vec<(String, bool)> = Vec::new();
        let mut began_renderer_frame = false;

        let mut targets = std::mem::take(&mut self.output_targets);

        for group in groups.iter() {
            if group
                .outputs
                .iter()
                .any(|connector| self.host.output_presentation_pending(connector))
            {
                blocked_groups.push(group.outputs.clone());
                continue;
            }

            let plan = plan_group_render(
                &group.outputs,
                outputs,
                |output| {
                    let target = targets.get(&output.connector)?;
                    if special_full {
                        Some(FrameDamage::Full)
                    } else {
                        let damage = self.target_damage(output, target, target_primary_damage)?;
                        // Chrome is composited on the primary only; its
                        // frosted / glass bodies repaint when anything they
                        // sample changed (ADR-0253).
                        if primary.as_deref() == Some(output.connector.as_str())
                            && let Some(plan) = backdrop::plan_desktop(
                                &self.shell,
                                self.server,
                                output.geometry.scale.as_f32().max(0.01),
                                target.mode,
                            )
                        {
                            Some(plan.widen(damage))
                        } else {
                            Some(damage)
                        }
                    }
                },
                |connector| {
                    targets
                        .get(connector)
                        .is_some_and(|target| target.needs_present)
                },
                mirror_cursor_dirty,
                |source| {
                    targets
                        .get(source)
                        .is_some_and(|target| target.last_source_export.is_some())
                },
            );
            if plan.sources.is_empty() && plan.mirrors.is_empty() {
                // Multi-output steady-state overlay-only update (ADR-0268): if
                // this group's Primary pixels did not change while another
                // group rendered, swap only the overlay plane here.
                if !changed_overlay_surfaces.is_empty() {
                    for (active, surface) in active_overlays.values().filter(|(active, _)| {
                        group.outputs.contains(&active.output)
                            && changed_overlay_surfaces.contains(&active.surface_id)
                    }) {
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
                            Ok(kms_fence) => {
                                committed_fences.push(kms_fence);
                                presented_sources.push((active.output.clone(), None));
                                submitted_groups.push(vec![active.output.clone()]);
                            }
                            Err(HostError::Drm(DrmError::ScanoutUnsupported)) => {
                                rejected_overlay_outputs.push((active.output.clone(), false));
                            }
                            Err(error) => match classify_target_commit_error(&error) {
                                TargetCommitFailure::CursorFallback => cursor_fallback = true,
                                TargetCommitFailure::ReconfiguredOrInactive => {
                                    reconfigured_or_inactive = true;
                                }
                                TargetCommitFailure::TransientBusy => {
                                    transient_retry = Some(RetryWait::BackendEvent);
                                }
                                TargetCommitFailure::Permanent => {
                                    rejected_overlay_outputs.push((active.output.clone(), false));
                                }
                            },
                        }
                    }
                }
                continue;
            }

            if !began_renderer_frame {
                self.bypass.direct_outputs.clear();
                self.renderer.begin_frame();
                began_renderer_frame = true;
            }

            let active_connectors: Vec<String> = plan
                .sources
                .iter()
                .map(|(connector, _)| connector.clone())
                .chain(plan.mirrors.iter().cloned())
                .collect();
            let mut group_targets = GroupTargets::take_from(&mut targets, &active_connectors);
            let mut permanently_failed = std::collections::BTreeSet::new();
            let mut group_ok = true;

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

                // 1. Extended/source targets in this group.
                for (connector, target_current_damage) in &plan.sources {
                    let Some(idx) = group_targets.index_of(connector) else {
                        group_ok = false;
                        break;
                    };
                    let Some(output) = outputs.iter().find(|o| o.connector == *connector) else {
                        permanently_failed.insert(connector.clone());
                        group_ok = false;
                        break;
                    };
                    let target_mode = group_targets.meta[idx].mode;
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
                    let upright_reset = rotated
                        && !group_targets.meta[idx]
                            .upright
                            .as_ref()
                            .is_some_and(|upright| {
                                upright.valid
                                    && upright.size == mode
                                    && upright.transform == output_transform
                            });
                    if !rotated {
                        group_targets.meta[idx].upright = None;
                    } else if upright_reset {
                        match optics_gfx::Image::render_target(
                            self.device,
                            mode.0,
                            mode.1,
                            group_targets.meta[idx].format,
                        ) {
                            Ok(image) => {
                                group_targets.meta[idx].upright =
                                    Some(super::state::UprightComposition {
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
                    let acquire_result = group_targets.surfaces[idx]
                        .begin_frame_timeout_with_damage(acquire_timeout_ns, &gfx_damage);
                    self.active_frame_profile.stages.acquire_us =
                        self.active_frame_profile.stages.acquire_us.saturating_add(
                            tessera_composite::presentation::duration_to_us(
                                acquire_start.elapsed(),
                            ),
                        );
                    let mut frame = match acquire_result {
                        Ok(frame) => frame,
                        Err(error) => {
                            log::debug!(
                                "{}: target frame unavailable for {connector}: {error}",
                                self.host.name()
                            );
                            if error.0 == optics_gfx::sys::optics_gfx_result::OPTICS_GFX_ERROR_BUSY
                            {
                                transient_retry = Some(RetryWait::BackendEvent);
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
                                self.active_frame_profile.flags.insert(
                                    tessera_composite::presentation::FrameFlags::DAMAGE_FULL,
                                );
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
                    let gpu_sample = group_targets.meta[idx].gpu_timing.begin(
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
                    let is_primary = primary.as_deref() == Some(connector.as_str());
                    // Collect the desktop frame lists once for this output so
                    // backdrop capture and main output draw share one
                    // O(windows × surfaces) occlusion pass.
                    let prepared_desktop = (!overview_active && window_switcher.is_none())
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
                    let backdrop_slab = match backdrop_plan.as_ref() {
                        Some(plan) => {
                            gpu_timing::begin(gpu, &frame, c"backdrop-capture");
                            let captured = match self.backdrop.capture_target(
                                self.device,
                                namespace,
                                frame.index() as usize,
                                plan,
                            ) {
                                Some(capture) => backdrop::capture_desktop(
                                    &mut group_targets.canvases[idx],
                                    self.device,
                                    &mut frame,
                                    capture,
                                    &mut self.wallpaper,
                                    plan,
                                    logical_size,
                                    self.clear,
                                    !wallpaper_occluded,
                                    |canvas, wallpaper| {
                                        canvas.save();
                                        canvas.translate(-(origin.x as f32), -(origin.y as f32));
                                        let drawn = draw_direct_desktop_scene(
                                            canvas,
                                            self.device,
                                            self.renderer,
                                            self.server,
                                            wallpaper,
                                            &self.windows.windows,
                                            &self.all_windows.windows,
                                            RenderGeometry {
                                                logical_size,
                                                scale,
                                            },
                                            overview_active,
                                            overview_progress,
                                            overview_layout.as_deref(),
                                            window_switcher,
                                            color_scheme,
                                            shadow_style,
                                            output_offloaded_layer,
                                            prepared_desktop.as_ref(),
                                        );
                                        canvas.restore();
                                        drawn
                                    },
                                ),
                                None => Err(optics_gfx::Error(
                                    optics_gfx::sys::optics_gfx_result::OPTICS_GFX_ERROR_OUT_OF_MEMORY,
                                )),
                            };
                            gpu_timing::end(gpu, &frame);
                            cpu.end_stage(CpuStage::Capture);
                            match captured {
                                Ok(()) => {
                                    gpu_timing::begin(gpu, &frame, c"backdrop-filter");
                                    let slab =
                                        self.backdrop.compose(self.device, &frame, namespace, plan);
                                    gpu_timing::end(gpu, &frame);
                                    slab
                                }
                                Err(error) => {
                                    self.backdrop.capture_failed(error);
                                    None
                                }
                            }
                        }
                        None => None,
                    };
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
                    let submitted = (|| -> Result<optics_gfx::SubmittedFrame<'_>, String> {
                        let mut draw_body = |session: &optics_gfx::CanvasCommands<'_>,
                                             wallpaper: Option<&wallpaper::Wallpaper>,
                                             cpu: &mut gpu_timing::CpuRecording|
                         -> Result<(), String> {
                            session.save();
                            session.translate(-(origin.x as f32), -(origin.y as f32));
                            draw_direct_desktop_scene(
                                session,
                                self.device,
                                self.renderer,
                                self.server,
                                wallpaper,
                                &self.windows.windows,
                                &self.all_windows.windows,
                                RenderGeometry {
                                    logical_size,
                                    scale,
                                },
                                overview_active,
                                overview_progress,
                                overview_layout.as_deref(),
                                window_switcher,
                                color_scheme,
                                shadow_style,
                                output_offloaded_layer,
                                prepared_desktop.as_ref(),
                            )
                            .map_err(|error| error.to_string())?;
                            session.restore();
                            cpu.end_stage(CpuStage::DrawDesktop);
                            if let Some(slab) = backdrop_slab.as_ref() {
                                slab.draw(session);
                            }
                            if is_primary && !overview_active {
                                session.save();
                                session.translate(-(origin.x as f32), -(origin.y as f32));
                                draw_shell_panel(
                                    session,
                                    self.device,
                                    self.renderer,
                                    self.server,
                                    scale,
                                );
                                session.restore();
                            }
                            if is_primary {
                                let annotation_strokes = self.shell.annotation_strokes();
                                draw_annotation_strokes(session, &annotation_strokes, scale);
                            }
                            if let Some(glow) = workspace_glow_output.as_ref() {
                                glow.draw(session);
                            }
                            if is_primary && shell_composes && chrome_in_damage_scope {
                                let shell_submit_start = std::time::Instant::now();
                                let _uploads = self.device.uploads_begin();
                                if let Err(error) =
                                    unsafe { self.shell.submit(session.as_raw() as *mut _) }
                                {
                                    log::warn!(
                                        "compositor: shell chrome render failed on {connector}: {error}"
                                    );
                                }
                                shell_submit_us = shell_submit_us.saturating_add(
                                    tessera_composite::presentation::duration_to_us(
                                        shell_submit_start.elapsed(),
                                    ),
                                );
                            }
                            cpu.end_stage(CpuStage::DrawChrome);
                            if is_primary && let Some(presentation) = window_switcher {
                                draw_window_switcher_cards(
                                    session,
                                    self.device,
                                    self.renderer,
                                    self.server,
                                    &self.windows.windows,
                                    scale,
                                    presentation,
                                );
                            }
                            session.save();
                            session.translate(-(origin.x as f32), -(origin.y as f32));
                            draw_client_overlays(
                                session,
                                self.device,
                                self.renderer,
                                self.server,
                                &self.windows.windows,
                                scale,
                                !client_cursor_on_hw_plane,
                                None,
                            );
                            if software_cursor && !cursor_hidden {
                                draw_software_cursor(
                                    session,
                                    self.device,
                                    &mut self.cursor_cache,
                                    cursor,
                                    cursor_shape,
                                    scale,
                                );
                            }
                            session.restore();
                            Ok(())
                        };
                        gpu_timing::begin(gpu, &frame, c"desktop");
                        if rotated {
                            let upright = group_targets.meta[idx]
                                .upright
                                .as_mut()
                                .ok_or_else(|| "upright composition missing".to_owned())?;
                            // A failed pass leaves the retained image unknown.
                            upright.valid = false;
                            let session = super::presentation::begin_desktop_output_into_image(
                                &mut group_targets.canvases[idx],
                                self.device,
                                optics_gfx::ImageTarget {
                                    frame: &mut frame,
                                    image: &mut upright.image,
                                },
                                &mut self.wallpaper,
                                logical_size,
                                scale,
                                self.clear,
                                canvas_damage,
                                wallpaper_occluded,
                            )
                            .map_err(|error| error.to_string())?;
                            cpu.end_stage(CpuStage::Begin);
                            draw_body(&session, self.wallpaper.as_ref(), &mut cpu)?;
                            cpu.end_stage(CpuStage::DrawOverlays);
                            session.end().map_err(|error| error.to_string())?;
                            cpu.end_stage(CpuStage::End);
                            gpu_timing::end(gpu, &frame);
                            gpu_timing::begin(gpu, &frame, c"output-transform");
                            let blit = group_targets.canvases[idx]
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
                                &mut group_targets.canvases[idx],
                                self.device,
                                &mut frame,
                                &mut self.wallpaper,
                                logical_size,
                                scale,
                                self.clear,
                                canvas_damage,
                                model_active,
                                wallpaper_occluded,
                            )
                            .map_err(|error| error.to_string())?;
                            cpu.end_stage(CpuStage::Begin);
                            draw_body(&session, self.wallpaper.as_ref(), &mut cpu)?;
                            cpu.end_stage(CpuStage::DrawOverlays);
                            session.end().map_err(|error| error.to_string())?;
                            cpu.end_stage(CpuStage::End);
                        }
                        gpu_timing::end(gpu, &frame);
                        gpu_timing::end(gpu, &frame);
                        cpu.end_stage(CpuStage::Markers);
                        let submit_start = std::time::Instant::now();
                        let res = frame.submit().map_err(|error| error.to_string());
                        submit_elapsed_us =
                            tessera_composite::presentation::duration_to_us(submit_start.elapsed());
                        group_targets.meta[idx]
                            .gpu_timing
                            .submitted(gpu_sample, submit_elapsed_us);
                        cpu.report(gpu_sample, self.damage.client_damage.assessment_sequence());
                        if let Some(frame_id) = gpu_sample {
                            log::trace!(target: "tessera::cpu_frame", "frame={frame_id} assessment={} output={connector} input_damage={} target_damage={} repaint={} needs_present={} preview={drew_preview_sources} model={model_active} upright_reset={upright_reset} backdrop={}",
                                self.damage.client_damage.assessment_sequence(), gpu_timing::damage_kind(target_primary_damage),
                                gpu_timing::damage_kind(&target_delta), gpu_timing::damage_kind(&repaint),
                                group_targets.meta[idx].needs_present, backdrop_plan.is_some());
                        }
                        res
                    })();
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
                    let export_result =
                        export_target_dmabuf(&group_targets.surfaces[idx], explicit_sync);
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
                            if error.0 == optics_gfx::sys::optics_gfx_result::OPTICS_GFX_ERROR_BUSY
                            {
                                transient_retry = Some(RetryWait::BackendEvent);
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
                        format: group_targets.meta[idx].format,
                        color_pipeline: group_targets.meta[idx].color_pipeline,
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

                // 2. Mirror targets in this group: sample cached source target
                //    with projected partial damage (ADR-0250, `[INV-ARCH-160]`).
                if group_ok {
                    for connector in &plan.mirrors {
                        let Some(idx) = group_targets.index_of(connector) else {
                            group_ok = false;
                            break;
                        };
                        let Some(output) = outputs.iter().find(|o| o.connector == *connector)
                        else {
                            permanently_failed.insert(connector.clone());
                            group_ok = false;
                            break;
                        };
                        let Some(source_connector) = output.role.mirror_source() else {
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
                        let mode = group_targets.meta[idx].mode;
                        let (fx, fy, fw, fh) = output.content_fraction();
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
                                    let bounds =
                                        mirror_cursor_bounds(draw_x, draw_y, draw_w, draw_h, mode);
                                    (cursor_sprite, draw_x, draw_y, draw_w, draw_h, bounds)
                                })
                        } else {
                            None
                        };
                        let new_mirror_cursor_rect = cursor_draw.and_then(|(_, _, _, _, _, b)| b);
                        let mirror_current_damage = compute_mirror_damage(
                            group_targets.meta[idx].needs_present,
                            source_view.source_damage,
                            source_mode,
                            (dst_x, dst_y, dst_w, dst_h),
                            mode,
                            !software_cursor,
                            mirror_cursor_dirty,
                            group_targets.meta[idx].last_mirror_cursor_rect,
                            new_mirror_cursor_rect,
                        );
                        if matches!(mirror_current_damage, FrameDamage::None) {
                            continue;
                        }
                        let source_lease = std::rc::Rc::clone(source_view.lease);
                        group_targets.meta[idx].import_cache.begin_frame();
                        let meta = &mut group_targets.meta[idx];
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
                        let mut frame = match group_targets.surfaces[idx]
                            .begin_frame_timeout_with_damage(acquire_timeout_ns, &mirror_gfx_damage)
                        {
                            Ok(frame) => frame,
                            Err(error) => {
                                log::debug!(
                                    "{}: mirror target frame unavailable for {connector}: {error}",
                                    self.host.name()
                                );
                                if error.0
                                    == optics_gfx::sys::optics_gfx_result::OPTICS_GFX_ERROR_BUSY
                                {
                                    transient_retry = Some(RetryWait::BackendEvent);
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
                            let session = group_targets.canvases[idx]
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
                            if let Some((cursor_sprite, draw_x, draw_y, draw_w, draw_h, _)) =
                                cursor_draw
                            {
                                session.draw_image(
                                    &cursor_sprite.image,
                                    draw_x,
                                    draw_y,
                                    draw_w,
                                    draw_h,
                                );
                            }
                            session.end().map_err(|error| error.to_string())?;
                            gpu_timing::end(gpu, &frame);
                            let submit_start = std::time::Instant::now();
                            let res = frame.submit().map_err(|error| error.to_string());
                            submit_elapsed_us = tessera_composite::presentation::duration_to_us(
                                submit_start.elapsed(),
                            );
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
                        self.active_frame_profile.stages.render_us =
                            self.active_frame_profile.stages.render_us.saturating_add(
                                total_render_block_us.saturating_sub(submit_elapsed_us),
                            );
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
                        let exported =
                            match export_target_dmabuf(&group_targets.surfaces[idx], explicit_sync)
                            {
                                Ok(exported) => exported,
                                Err(error) => {
                                    log::warn!(
                                        "{}: mirror target export failed for {connector}: {error}",
                                        self.host.name()
                                    );
                                    if error.0
                                        == optics_gfx::sys::optics_gfx_result::OPTICS_GFX_ERROR_BUSY
                                    {
                                        transient_retry = Some(RetryWait::BackendEvent);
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

                // 3. Atomic KMS commit for the active outputs in this group.
                if group_ok && (!rendered_sources.is_empty() || !mirror_commits.is_empty()) {
                    let mut commit_batch =
                        Vec::with_capacity(rendered_sources.len() + mirror_commits.len());
                    let mut source_connectors = Vec::with_capacity(rendered_sources.len());
                    let mut group_render_fences: Vec<OwnedFd> =
                        Vec::with_capacity(rendered_sources.len());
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

                    let group_overlays: Vec<tessera_platform::host::OverlayLayer<'_>> =
                        active_overlays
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

                    let host_entry =
                        log::log_enabled!(target: gpu_timing::CPU_TARGET, log::Level::Trace)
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
                            committed_fences.push(kms_fence);
                            committed_fences
                                .extend(group_render_fences.into_iter().map(CompletionFence::Live));
                            for (idx, submitted) in submitted_frames {
                                if let Err(error) = submitted.present() {
                                    log::warn!(
                                        "{}: target ring advance failed for {}: {error}",
                                        self.host.name(),
                                        group_targets.meta[idx].connector
                                    );
                                    permanently_failed
                                        .insert(group_targets.meta[idx].connector.clone());
                                } else {
                                    group_targets.meta[idx].needs_present = false;
                                }
                            }
                            for (idx, retained) in pending_retained {
                                if !permanently_failed.contains(&group_targets.meta[idx].connector)
                                {
                                    group_targets.meta[idx].last_source_export = Some(retained);
                                }
                            }
                            for (idx, lease, cursor_rect) in mirror_updates {
                                if !permanently_failed.contains(&group_targets.meta[idx].connector)
                                {
                                    group_targets.meta[idx].source_lease = Some(lease);
                                    group_targets.meta[idx].last_mirror_cursor_rect = cursor_rect;
                                }
                            }
                            // Keep trace writes out of the pre-commit interval.
                            for (connector, sample, times) in source_connectors {
                                if let (Some(frame), Some((begin, end)), Some(entry)) =
                                    (sample, times, host_entry)
                                {
                                    log::trace!(target: gpu_timing::CPU_TARGET,
                                        "frame={frame} export_begin_mono_us={begin} export_end_mono_us={end} host_entry_mono_us={entry} output={connector} overview={overview_progress:.4}");
                                }
                                presented_sources.push((connector, sample));
                            }
                            submitted_groups.push(committed_group_outputs);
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
                                    rejected_overlay_outputs.push((output, true));
                                }
                            } else {
                                match classify_target_commit_error(&error) {
                                    TargetCommitFailure::CursorFallback => {
                                        log::warn!(
                                            "{}: hardware cursor rejected on target commit; repainting with software cursor",
                                            self.host.name()
                                        );
                                        cursor_fallback = true;
                                    }
                                    TargetCommitFailure::ReconfiguredOrInactive => {
                                        log::warn!(
                                            "{}: transient target commit failure; retrying: {error}",
                                            self.host.name()
                                        );
                                        reconfigured_or_inactive = true;
                                    }
                                    TargetCommitFailure::TransientBusy => {
                                        log::debug!(
                                            "{}: target group commit still busy; coalescing frame",
                                            self.host.name()
                                        );
                                        transient_retry = Some(RetryWait::BackendEvent);
                                    }
                                    TargetCommitFailure::Permanent => {
                                        log::warn!(
                                            "{}: target group commit failed: {error}",
                                            self.host.name()
                                        );
                                        permanently_failed.extend(committed_group_outputs);
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if !permanently_failed.is_empty() {
                any_permanent_failure = true;
            }
            group_targets.return_to(&mut targets, &permanently_failed);
        }

        self.output_targets = targets;

        if !rejected_overlay_outputs.is_empty() {
            for (output, commit_refused) in rejected_overlay_outputs {
                if commit_refused && let Some((active, surface)) = active_overlays.get(&output) {
                    self.remember_overlay_rejection_for(active, surface);
                }
                self.bypass.plane_state.deactivate_output(&output);
            }
            self.damage.force_full_redraw = true;
            self.invalidate_all_surface_damage();
            return Ok(PresentationOutcome::Retry {
                wait: RetryWait::BackendEvent,
            });
        }
        if cursor_fallback {
            self.damage.reset_cursor_baseline();
            self.damage.force_full_redraw = true;
            self.invalidate_all_surface_damage();
            return Ok(PresentationOutcome::Retry {
                wait: RetryWait::BackendEvent,
            });
        }
        if reconfigured_or_inactive {
            self.damage.force_full_redraw = true;
            self.invalidate_all_surface_damage();
            return Ok(PresentationOutcome::Retry {
                wait: RetryWait::BackendEvent,
            });
        }

        if presented_sources.is_empty() && submitted_groups.is_empty() {
            let has_blocked = !blocked_groups.is_empty();
            if has_blocked || transient_retry.is_some() || any_permanent_failure {
                self.damage.pending_damage = Some(match self.damage.pending_damage.take() {
                    Some(pending) => union_frame_damage(pending, damage.clone()),
                    None => damage.clone(),
                });
                if groups.len() > 1 && has_blocked {
                    self.vblank_wait_groups = blocked_groups;
                }
                let wait = if has_blocked {
                    RetryWait::BackendEvent
                } else {
                    transient_retry.unwrap_or(RetryWait::BackendEvent)
                };
                return Ok(PresentationOutcome::Retry { wait });
            }
            // No output target intersected the damage rects: skip presentation,
            // and release any retired client buffers immediately using the
            // retained completion fence so swapchains never deadlock (ADR-0250,
            // `[INV-ARCH-159]`).
            self.release_idle_retired_buffers();
            let callbacks_sent = self.presentation.frame_callbacks_allowed()
                && self
                    .server
                    .send_frame_callbacks(self.server.monotonic_ms(), PresentedSurfaces::Nothing)
                    > 0;
            self.renderer.gc(self.server.live_surface_ids());
            if !began_renderer_frame {
                self.renderer.begin_frame();
            }
            return Ok(PresentationOutcome::NoDamage { callbacks_sent });
        }

        if groups.len() > 1 {
            self.vblank_wait_groups = submitted_groups;
        } else {
            self.vblank_wait_groups.clear();
        }

        if presented_sources.is_empty() {
            // Cursor-only mirror update: keep the source's hardware cursor
            // plane in lockstep when hardware cursor is active, pace clients
            // without claiming any surface was resampled, and release any
            // retired buffers that became idle.
            if mirror_cursor_dirty
                && self.hardware_cursor_available()
                && let Err(HostError::Drm(DrmError::CursorFallback)) = self.host.present_cursor()
            {
                self.damage.force_full_redraw = true;
                self.invalidate_all_surface_damage();
            }
            self.release_idle_retired_buffers();
            self.server
                .send_frame_callbacks(self.server.monotonic_ms(), PresentedSurfaces::Nothing);
        } else {
            let mut effective_sampled: Vec<usize> = sampled_surface_ids.to_vec();
            for (active, _) in active_overlays.values() {
                if presented_sources
                    .iter()
                    .any(|(output, _)| *output == active.output)
                    && !effective_sampled.contains(&active.surface_id)
                {
                    effective_sampled.push(active.surface_id);
                }
            }
            let target_refs = presented_sources
                .iter()
                .map(|(output, _)| output.as_str())
                .collect::<Vec<_>>();
            self.bypass.primary_plane_state.commit_composited();
            self.server.acknowledge_presented_surface_damage_on_outputs(
                effective_sampled.iter(),
                drew_preview_sources,
                Some(&target_refs),
            );
            self.release_retired_buffers_after_composited_frame(
                Some(&target_refs),
                merge_completions(committed_fences),
            );
            self.server.send_frame_callbacks_with_output_samples(
                self.server.monotonic_ms(),
                PresentedSurfaces::Sampled {
                    ids: &effective_sampled,
                    drew_preview_sources,
                },
                Some(&target_refs),
                &|output| {
                    presented_sources
                        .iter()
                        .find(|(name, _)| name == output)
                        .and_then(|(_, frame)| *frame)
                },
            );
        }
        self.damage.last_presented_cursor = Some((cursor_shape, cursor_hidden));
        self.damage.last_presented_client_cursor = client_cursor_key;
        self.damage.last_presented_cursor_position = Some((
            (self.input_acc.cursor.0 * primary_scale).round() as i32,
            (self.input_acc.cursor.1 * primary_scale).round() as i32,
        ));
        let hw_cursor_visible = !cursor_hidden || client_cursor_on_hw_plane;
        self.damage.last_presented_cursor_hotspot = if client_cursor_on_hw_plane {
            Some(last_committed_hotspot)
        } else {
            hw_cursor_visible.then_some(last_hotspot(
                &mut self.cursor_cache,
                self.device,
                cursor_shape,
                primary_scale,
            ))
        };
        self.damage.last_presented_cursor_pixels = if client_cursor_on_hw_plane {
            Some(last_committed_sprite_size)
        } else {
            hw_cursor_visible.then_some(last_sprite(
                &mut self.cursor_cache,
                self.device,
                cursor_shape,
                primary_scale,
            ))
        };
        self.damage.force_full_redraw = false;
        self.renderer.gc(self.server.live_surface_ids());
        self.frame_count += 1;
        if self.frame_count == 1 {
            log::info!(
                "{}: first frame presented (per-output targets)",
                self.host.name()
            );
        }
        Ok(PresentationOutcome::Submitted)
    }
}
