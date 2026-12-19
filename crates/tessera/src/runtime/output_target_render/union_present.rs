use super::*;

impl CompositorRuntime<'_> {
    /// Present a composed union image through every physical output target.
    ///
    /// Capture, screenshot freeze, and active streams need one desktop-wide
    /// image as their source. This method keeps that image as a capture
    /// composition while each CRTC still presents a mode-sized target with
    /// independent flip/callback scope. It returns the non-mirror connectors
    /// that reached KMS; mirrors are presentation aliases and do not receive a
    /// second callback.
    pub(in crate::runtime) fn present_union_to_targets(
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
}
