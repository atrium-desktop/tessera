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
mod group_pass;
mod plan;
#[cfg(test)]
mod tests;
mod union_present;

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
    ) -> Result<(), optics_gfx::Error> {
        if self.host.presents_through_host_swapchain() {
            if self.server.retired_buffers_pending() {
                self.release_nested_retired_buffers()?;
            }
            return Ok(());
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
        Ok(())
    }

    pub(super) fn release_retired_buffers_after_direct_scanout(
        &mut self,
        presented_outputs: &[&str],
        completion: CompletionFence,
    ) -> Result<(), optics_gfx::Error> {
        self.release_retired_buffers_after_composited_frame(Some(presented_outputs), completion)
    }

    pub(super) fn release_idle_retired_buffers(&mut self) -> Result<(), optics_gfx::Error> {
        if !self.server.retired_buffers_pending() {
            return Ok(());
        }
        if self.host.presents_through_host_swapchain() {
            return self.release_nested_retired_buffers();
        }
        let (has_unscoped, pending_outputs) = self.server.retired_buffer_pending_outputs();
        let fences = self
            .retained_output_completions
            .completion_for_idle(has_unscoped, &pending_outputs);
        self.server
            .release_retired_buffers_on_outputs(None, &fences);
        Ok(())
    }

    fn release_nested_retired_buffers(&mut self) -> Result<(), optics_gfx::Error> {
        if self.nested_completion.is_none() {
            self.wait_for_nested_submission()?;
        }
        if let Some(fences) = &self.nested_completion {
            self.server.release_retired_buffers_on_outputs(None, fences);
        }
        Ok(())
    }

    pub(super) fn wait_for_nested_submission(&mut self) -> Result<(), optics_gfx::Error> {
        let wait_start = std::time::Instant::now();
        self.active_frame_profile
            .flags
            .insert(tessera_composite::presentation::FrameFlags::HAD_WAIT_IDLE);
        self.device.wait_idle()?;
        self.active_frame_profile.stages.sync_wait_us = self
            .active_frame_profile
            .stages
            .sync_wait_us
            .saturating_add(tessera_composite::presentation::duration_to_us(
                wait_start.elapsed(),
            ));
        self.nested_completion = Some(Vec::new());
        Ok(())
    }

    /// Whether the normal frame can use the per-output target path.
    ///
    /// Capture, Aperture freeze, streams, and session lock still compose into
    /// the union surface before presenting through targets. Active KMS overlay
    /// offload runs natively on per-output targets (ADR-0268).
    pub(super) fn can_render_output_targets(&self) -> bool {
        if self.host.name() != "drm" || !self.host.is_active() {
            return false;
        }
        if self.server.session_locked()
            || self.capture.aperture_freeze.armed
            || self.capture.aperture_freeze.active()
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
        if self.host.name() != "drm" || self.bypass.plane_state.has_any_aux() {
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
        if !self.bypass.plane_state.has_any_aux() {
            return std::collections::BTreeMap::new();
        }
        let sets = self.server.desktop_frame_sets();
        let mut resolved = std::collections::BTreeMap::new();
        for (connector, active) in self.bypass.plane_state.iter_aux() {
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
        reel: Option<&tessera_shell::component::ReelPresentation>,
    ) -> Result<PresentationOutcome, Box<dyn std::error::Error>> {
        let mut active_overlays = self.active_overlay_dmabufs();
        if active_overlays.len() != self.bypass.plane_state.aux_count() {
            let missing_outputs: Vec<String> = self
                .bypass
                .plane_state
                .iter_aux()
                .filter(|(connector, _)| !active_overlays.contains_key(*connector))
                .map(|(connector, _)| (*connector).to_owned())
                .collect();
            for output in missing_outputs {
                self.bypass.plane_state.deactivate_output(&output);
                self.invalidate_output_surface_damage(&output);
            }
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
        let reveal = self.shell.vista_reveal();
        let vista_active = reveal.is_some();
        let vista_progress = reveal.unwrap_or_default();
        let vista_layout = if vista_active {
            self.shell.vista_layout()
        } else {
            None
        };
        let wallpaper_occluded = !vista_active
            && !self.server.workspace_slide_pending()
            && !self.server.transitions_pending()
            && self.space_use.client_owns_output();
        let model_active = !wallpaper_occluded
            && self
                .wallpaper
                .as_ref()
                .is_some_and(wallpaper::Wallpaper::has_model);
        let drew_preview_sources =
            vista_active || reel.is_some() || self.server.workspace_slide_pending();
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

        let targets = std::mem::take(&mut self.output_targets);
        let group_pass::GroupPassOutcome {
            targets,
            blocked_groups,
            submitted_groups,
            presented_sources,
            committed_fences,
            transient_retry,
            any_permanent_failure,
            cursor_fallback,
            reconfigured_or_inactive,
            rejected_overlay_outputs,
            began_renderer_frame,
        } = self.render_output_group_passes(
            group_pass::GroupPassCtx {
                cursor_hidden,
                cursor_shape,
                client_cursor_on_hw_plane,
                mirror_cursor_dirty,
                changed_overlay_surfaces,
                reel,
                acquire_timeout_ns,
                groups: &groups,
                primary: primary.as_deref(),
                mirrored_sources: &mirrored_sources,
                color_scheme,
                shadow_style,
                vista_active,
                vista_progress,
                vista_layout,
                wallpaper_occluded,
                model_active,
                drew_preview_sources,
                special_full,
                shell_composes,
                software_cursor,
                explicit_sync,
                cursor,
                target_primary_damage,
                startup_foreground,
                active_overlays: &active_overlays,
            },
            targets,
        )?;
        self.output_targets = targets;

        if !rejected_overlay_outputs.is_empty() {
            for (output, commit_refused) in rejected_overlay_outputs {
                if commit_refused && let Some((active, surface)) = active_overlays.get(&output) {
                    self.remember_overlay_rejection_for(active, surface);
                }
                self.bypass.plane_state.deactivate_output(&output);
                self.invalidate_output_surface_damage(&output);
            }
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
            self.release_idle_retired_buffers()?;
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
            self.release_idle_retired_buffers()?;
            self.server
                .send_frame_callbacks(self.server.monotonic_ms(), PresentedSurfaces::Nothing);
        } else {
            let mut effective_sampled: Vec<usize> = sampled_surface_ids.to_vec();
            let mut target_refs = Vec::with_capacity(presented_sources.len());
            for (output, _) in &presented_sources {
                target_refs.push(output.as_str());
                let aux = active_overlays.remove(output).map(|(active, _)| active);
                if let Some(layer) = &aux
                    && !effective_sampled.contains(&layer.surface_id)
                {
                    effective_sampled.push(layer.surface_id);
                }
                self.bypass.plane_state.commit_composited(output, aux);
            }
            self.server.acknowledge_presented_surface_damage_on_outputs(
                effective_sampled.iter(),
                drew_preview_sources,
                Some(&target_refs),
            );
            self.release_retired_buffers_after_composited_frame(
                Some(&target_refs),
                merge_completions(committed_fences),
            )?;
            self.notify_submission(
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
