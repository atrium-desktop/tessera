use super::*;

pub(super) struct BypassFrameState<'a> {
    pub(super) session_locked: bool,
    pub(super) cursor_hidden: bool,
    pub(super) cursor_shape: u32,
    pub(super) cursor_position: (i32, i32),
    pub(super) logical_size: (u32, u32),
    pub(super) physical_size: (u32, u32),
    pub(super) plane_surfaces: super::super::scanout::PlaneSurfaces,
    pub(super) mirror_present: bool,
    pub(super) mirror_cursor_dirty: bool,
    pub(super) cursor_plane_changed: bool,
    pub(super) overlay_buffer_changed: bool,
    pub(super) stream_forcing_due: bool,
    pub(super) hw_cursor_visible: bool,
    pub(super) last_committed_hotspot: (u32, u32),
    pub(super) last_committed_sprite_size: (u32, u32),
    pub(super) frame_capture: &'a Option<FrameCapture>,
    pub(super) client_cursor_on_hw_plane: &'a mut bool,
    pub(super) client_cursor_key: &'a mut Option<(usize, u64)>,
    pub(super) damage: &'a mut FrameDamage,
    pub(super) primary_damage: &'a mut FrameDamage,
}

impl CompositorRuntime<'_> {
    /// Direct-scanout and auxiliary-plane bypass fast paths (ADR-0268).
    /// Returns `Ok(Some(outcome))` when the frame finished on a bypass plane.
    pub(super) fn reconcile_plane_bypass_and_scanout(
        &mut self,
        state: BypassFrameState<'_>,
    ) -> Result<Option<PresentationOutcome>, Box<dyn std::error::Error>> {
        let BypassFrameState {
            session_locked,
            cursor_hidden,
            cursor_shape,
            cursor_position,
            logical_size,
            physical_size,
            plane_surfaces,
            mirror_present,
            mirror_cursor_dirty,
            cursor_plane_changed,
            overlay_buffer_changed,
            stream_forcing_due,
            hw_cursor_visible,
            last_committed_hotspot,
            last_committed_sprite_size,
            frame_capture,
            client_cursor_on_hw_plane,
            client_cursor_key,
            damage,
            primary_damage,
        } = state;
        // Direct-scanout fast path: a single opaque dma-buf client whose actual
        // geometry covers the whole output (and nothing else needing
        // compositing) can
        // be page-flipped directly onto the primary plane, skipping the Vulkan
        // composite. This is the primary-plane zero-GPU-cost path for games,
        // maximized video, and semantic fullscreen alike. A miss or
        // a kernel rejection falls through to the normal composite below.
        // Scanout stays disqualified while any output stream lives
        // (ADR-0130): a page-flipped frame never passes through the
        // compositor, so streams could not capture it.
        //
        // While scanout is active the renderer never composites, so the damage
        // tracker's per-surface generation baselines go stale: a client that
        // committed frames entirely through the scanout path looks "unchanged"
        // to it. Leaving scanout must therefore force a full redraw the next
        // composite, or the fallback frame could skip rendering and show a
        // frozen image.
        let was_scanout = self.bypass.plane_state.any_direct();
        let output_layer_plans = self.plan_output_layers(
            plane_surfaces,
            physical_size,
            logical_size,
            cursor_hidden,
            *client_cursor_on_hw_plane,
            frame_capture.is_some() || self.capture.streams.any_output_live(),
        );
        for overlay in &output_layer_plans.overlays {
            self.bypass
                .overlay_telemetry
                .record(self.host.name(), &overlay.plan);
        }
        for underlay in &output_layer_plans.underlays {
            self.bypass
                .underlay_telemetry
                .record(self.host.name(), &underlay.plan);
        }
        let outputs_snapshot = self.server.output_infos();
        let primary_connector = outputs_snapshot
            .iter()
            .find(|output| output.kind.is_physical() && !output.role.is_mirror())
            .map(|output| output.connector.clone());
        let physical_non_mirror_count = outputs_snapshot
            .iter()
            .filter(|output| output.kind.is_physical() && !output.role.is_mirror())
            .count();
        let prev_direct_outputs: std::collections::BTreeSet<String> = self
            .bypass
            .plane_state
            .direct_outputs()
            .into_iter()
            .map(str::to_owned)
            .collect();
        let mut retained_direct_outputs = std::collections::BTreeSet::new();
        let mut direct_committed: Vec<(String, usize, tessera_platform::sync::CompletionFence)> =
            Vec::new();
        let mut direct_retry = false;
        let mut direct_cursor_fallback = false;
        let mut direct_kms_rejected = false;

        // Rank direct-scanout candidates deterministically (primary output and
        // larger pixel area win shared card bandwidth / display FIFO slots).
        let mut direct_order: Vec<usize> = (0..output_layer_plans.direct_targets.len()).collect();
        direct_order.sort_by(|&a, &b| {
            let (out_a, plan_a) = &output_layer_plans.direct_targets[a];
            let (out_b, plan_b) = &output_layer_plans.direct_targets[b];
            let prio = |name: &str, plan: &PrimaryPlanePlan| {
                let (w, h) = plan
                    .direct_candidate()
                    .map_or((0, 0), |c| (c.width, c.height));
                tessera_composite::presentation::BypassPriority::new(
                    3,
                    primary_connector.as_deref() == Some(name),
                    w,
                    h,
                )
            };
            prio(out_a, plan_a).cmp_descending(out_a, prio(out_b, plan_b), out_b)
        });

        for idx in direct_order {
            let (target, plan) = &output_layer_plans.direct_targets[idx];
            let Some(candidate) = plan.direct_candidate() else {
                continue;
            };
            let already_same = !self.damage.force_full_redraw
                && self.bypass.plane_state.direct_matches(
                    target,
                    candidate.id,
                    candidate.generation,
                );
            if already_same {
                retained_direct_outputs.insert(target.clone());
                continue;
            }
            if self.host.output_presentation_pending(target) {
                if prev_direct_outputs.contains(target) {
                    retained_direct_outputs.insert(target.clone());
                }
                direct_retry = true;
                continue;
            }
            let scanout_commit_start = std::time::Instant::now();
            let scanout_result = self.host.present_scanout(candidate, target);
            self.active_frame_profile.stages.commit_us =
                self.active_frame_profile.stages.commit_us.saturating_add(
                    tessera_composite::presentation::duration_to_us(scanout_commit_start.elapsed()),
                );
            match scanout_result {
                Ok(completion_fence) => {
                    let transition = self.bypass.plane_state.commit_direct(
                        target,
                        candidate.id,
                        candidate.generation,
                    );
                    if matches!(
                        transition,
                        tessera_composite::presentation::OutputPlaneTransition::EnteredDirect
                    ) {
                        log::debug!(
                            "{}: direct scanout active on {target} for {:#x} (mod {:#x}); composite bypassed",
                            self.host.name(),
                            candidate.drm_format,
                            candidate.modifier,
                        );
                    }
                    retained_direct_outputs.insert(target.clone());
                    direct_committed.push((target.clone(), candidate.id, completion_fence));
                }
                Err(error) => {
                    if matches!(error, HostError::Drm(DrmError::ScanoutUnsupported)) {
                        direct_kms_rejected = true;
                        self.remember_direct_scanout_rejection_for(target, candidate);
                        self.bypass.scanout_telemetry.record_rejection(
                            self.host.name(),
                            tessera_composite::presentation::ScanoutRejection::new(
                                ScanoutRejectReason::KmsRejected,
                                true,
                            ),
                        );
                    } else if matches!(error, HostError::Drm(DrmError::CursorFallback)) {
                        direct_cursor_fallback = true;
                    } else if matches!(
                        error,
                        HostError::Drm(
                            DrmError::Busy
                                | DrmError::FlipTimeout
                                | DrmError::Inactive
                                | DrmError::Reconfigured
                        )
                    ) {
                        if matches!(
                            &error,
                            HostError::Drm(DrmError::Busy | DrmError::FlipTimeout)
                        ) {
                            if prev_direct_outputs.contains(target) {
                                retained_direct_outputs.insert(target.clone());
                            }
                            self.damage.pending_damage =
                                Some(match self.damage.pending_damage.take() {
                                    Some(pending) => union_frame_damage(pending, damage.clone()),
                                    None => damage.clone(),
                                });
                        } else {
                            self.damage.force_full_redraw = true;
                        }
                        direct_retry = true;
                    } else {
                        log::warn!(
                            "{}: direct scanout on {target} failed; compositing instead: {error}",
                            self.host.name()
                        );
                    }
                }
            }
        }

        if direct_cursor_fallback {
            // The DRM backend disabled the hardware cursor globally; reclaim
            // every direct-scanned output so all monitors draw the software
            // cursor on the fallback composite.
            retained_direct_outputs.clear();
            *client_cursor_on_hw_plane = false;
            *client_cursor_key = None;
            *damage = FrameDamage::Full;
            *primary_damage = FrameDamage::Full;
            self.damage.reset_cursor_baseline();
        }

        // Outputs that left direct scanout must repaint their Primary ring
        // cleanly before resuming composition.
        let reclaimed_direct_outputs: Vec<String> = prev_direct_outputs
            .difference(&retained_direct_outputs)
            .cloned()
            .collect();
        for output in &reclaimed_direct_outputs {
            self.bypass.plane_state.reclaim_output(output);
            self.invalidate_output_surface_damage(output);
        }
        // Any direct output that failed permanently without being retained
        // must also be reclaimed from the ledger so it enters composition.
        if !reclaimed_direct_outputs.is_empty() {
            self.bypass.proof_cache.bump_epoch();
        }

        // Acknowledge, release retired buffers, and pace clients strictly for
        // the outputs that flipped via direct scanout this frame.
        if !direct_committed.is_empty() {
            self.active_frame_profile.path =
                tessera_composite::presentation::FramePath::DirectScanout;
            self.bypass
                .scanout_telemetry
                .record_success(self.host.name());
            self.capture.streams.accumulate_damage(damage);
            let now_ms = self.server.monotonic_ms();
            for (target, surface_id, fence) in direct_committed {
                let target_refs = [target.as_str()];
                let ids = [surface_id];
                self.server.acknowledge_presented_surface_damage_on_outputs(
                    ids.iter(),
                    false,
                    Some(&target_refs),
                );
                self.release_retired_buffers_after_direct_scanout(&target_refs, fence);
                self.server.send_frame_callbacks_on_outputs(
                    now_ms,
                    PresentedSurfaces::Sampled {
                        ids: &ids,
                        drew_preview_sources: false,
                    },
                    Some(&target_refs),
                );
            }
        }

        let all_physical_direct = physical_non_mirror_count > 0
            && self.bypass.plane_state.direct_count() == physical_non_mirror_count;
        if all_physical_direct && !direct_cursor_fallback {
            if direct_retry {
                self.drain_shell_chrome_events();
                return Ok(Some(PresentationOutcome::Retry {
                    wait: RetryWait::BackendEvent,
                }));
            }
            self.damage.last_presented_cursor = Some((cursor_shape, cursor_hidden));
            self.damage.last_presented_client_cursor = *client_cursor_key;
            self.damage.last_presented_cursor_position = Some(cursor_position);
            self.damage.last_presented_cursor_hotspot =
                hw_cursor_visible.then_some(last_committed_hotspot);
            self.damage.last_presented_cursor_pixels =
                hw_cursor_visible.then_some(last_committed_sprite_size);
            self.damage.force_full_redraw = false;
            self.renderer.gc(self.server.live_surface_ids());
            self.renderer.begin_frame();
            self.frame_count += 1;
            self.drain_shell_chrome_events();
            return Ok(Some(PresentationOutcome::Submitted));
        }

        if direct_retry
            && self.bypass.plane_state.direct_count() == output_layer_plans.direct_targets.len()
            && !direct_cursor_fallback
            && reclaimed_direct_outputs.is_empty()
            && !direct_kms_rejected
            && output_layer_plans.direct_targets.len() == physical_non_mirror_count
        {
            self.drain_shell_chrome_events();
            return Ok(Some(PresentationOutcome::Retry {
                wait: RetryWait::BackendEvent,
            }));
        }

        if output_layer_plans.direct_targets.is_empty()
            && !direct_kms_rejected
            && let Some(rejection) = output_layer_plans.primary.rejection()
        {
            self.bypass
                .scanout_telemetry
                .record_rejection(self.host.name(), *rejection);
        }

        // Reconcile per-output auxiliary plane state for every non-direct
        // output. Clean DirectScanout transitions cleared their prior
        // overlay/underlay atomically above without invalidating peers.
        let mut wanted_overlays = std::collections::BTreeMap::new();
        if !mirror_present {
            let mut candidate_outputs = std::collections::BTreeSet::new();
            for audit in &output_layer_plans.overlays {
                if let Some(output) = audit.output.as_deref()
                    && !self.bypass.plane_state.is_direct(output)
                {
                    candidate_outputs.insert(output);
                }
            }
            for audit in &output_layer_plans.underlays {
                if let Some(output) = audit.output.as_deref()
                    && !self.bypass.plane_state.is_direct(output)
                {
                    candidate_outputs.insert(output);
                }
            }
            for output in candidate_outputs {
                if let Some(placement) =
                    tessera_composite::presentation::OutputPlaneAssignment::resolve(
                        self.bypass.presentation_policy,
                        output,
                        &output_layer_plans.primary,
                        output_layer_plans
                            .overlays
                            .iter()
                            .find(|audit| audit.output.as_deref() == Some(output))
                            .map(|audit| (&audit.plan, audit.target)),
                        output_layer_plans
                            .underlays
                            .iter()
                            .find(|audit| audit.output.as_deref() == Some(output))
                            .map(|audit| (&audit.plan, audit.target)),
                        self.output_targets.contains_key(output),
                    )
                    .into_bypass_placement()
                {
                    wanted_overlays.insert(output.to_owned(), placement);
                }
            }
        }
        let overlay_changes = self.bypass.plane_state.reconcile_outputs(wanted_overlays);
        let any_overlay_primary_repaint = overlay_changes
            .values()
            .any(|change| change.requires_primary_repaint());
        let any_overlay_deactivated = overlay_changes.values().any(|change| {
            matches!(
                change,
                tessera_composite::presentation::AuxPlaneChange::Deactivated
            )
        });
        let overlay_steady_updated = self.bypass.plane_state.has_any_aux()
            && !any_overlay_primary_repaint
            && overlay_changes.values().all(|change| {
                matches!(
                    change,
                    tessera_composite::presentation::AuxPlaneChange::Updated
                )
            });
        if any_overlay_deactivated {
            // Releasing a bypass plane can free shared display bandwidth/FIFO
            // slots; advance the proof epoch so peers get one fresh probe.
            self.bypass.proof_cache.bump_epoch();
        }
        if any_overlay_primary_repaint {
            let changed_outputs: Vec<String> = overlay_changes
                .iter()
                .filter(|(_, change)| change.requires_primary_repaint())
                .map(|(output, _)| output.clone())
                .collect();
            for output in &changed_outputs {
                self.invalidate_output_surface_damage(output);
            }
            if !self.can_render_output_targets() {
                self.damage.force_full_redraw = true;
                *damage = FrameDamage::Full;
                *primary_damage = FrameDamage::Full;
            }
            if !self.bypass.plane_state.has_any_aux() {
                log::info!("{}: plane bypass inactive; compositing", self.host.name());
            } else {
                for output in &changed_outputs {
                    if let Some(overlay) = self.bypass.plane_state.active_for(output) {
                        log::info!(
                            "{}: {} active for window {:?} on {} at {:?}",
                            self.host.name(),
                            if overlay.is_below_primary() {
                                "aux-plane below primary (underlay)"
                            } else {
                                "aux-plane above primary (overlay)"
                            },
                            overlay.window,
                            overlay.output,
                            overlay.target
                        );
                    }
                }
            }
        }
        // When direct scanout stopped completely, force a full composite so
        // resumed rendering does not trust stale gfx epochs. On mixed
        // multi-monitor frames where one output remains direct, only the
        // reclaimed output(s) were invalidated above.
        if was_scanout && !self.bypass.plane_state.any_direct() {
            self.damage.force_full_redraw = true;
            self.invalidate_all_surface_damage();
            *damage = FrameDamage::Full;
            *primary_damage = FrameDamage::Full;
        } else if !reclaimed_direct_outputs.is_empty() && !self.can_render_output_targets() {
            self.damage.force_full_redraw = true;
            *damage = FrameDamage::Full;
            *primary_damage = FrameDamage::Full;
        }
        // Zero-GPU overlay-only fast path (ADR-0268): when an active overlay
        // window only swaps its buffer in place and Primary has zero damage,
        // update only the KMS overlay plane without acquiring a Vulkan frame or
        // rewriting Primary.
        let single_physical_output = physical_non_mirror_count <= 1;
        let active_overlay_output_not_direct = self
            .bypass
            .plane_state
            .primary_active()
            .is_some_and(|active| !self.bypass.plane_state.is_direct(&active.output));
        let overlay_only_eligible = overlay_steady_updated
            && self.bypass.plane_state.aux_count() == 1
            && active_overlay_output_not_direct
            && matches!(*primary_damage, FrameDamage::None)
            && overlay_buffer_changed
            && !mirror_present
            && !mirror_cursor_dirty
            && (!cursor_plane_changed || single_physical_output)
            && frame_capture.is_none()
            && self.capture.pending_capture.is_none()
            && self
                .interaction_domains
                .pending_interaction_domain_capture
                .is_none()
            && self.capture.pending_window_capture.is_none()
            && self.prompts.pending_pick.is_none()
            && !session_locked
            && !self.capture.screenshot_freeze.armed
            && !stream_forcing_due
            && !self.capture.streams.any_output_live()
            && !self.server.lock_confirmation_pending();
        if overlay_only_eligible
            && let Some((active, overlay_surface)) = self.active_overlay_dmabuf()
        {
            match self.try_present_overlay_only(&active, &overlay_surface) {
                super::super::scanout::OverlayOnlyOutcome::Submitted(completion_fence) => {
                    let overlay_outputs = [active.output.as_str()];
                    let overlay_ids = [active.surface_id];
                    self.capture.streams.accumulate_damage(damage);
                    self.server.acknowledge_presented_surface_damage_on_outputs(
                        overlay_ids.iter(),
                        false,
                        Some(&overlay_outputs),
                    );
                    self.release_retired_buffers_after_direct_scanout(
                        &overlay_outputs,
                        completion_fence,
                    );
                    self.server.send_frame_callbacks_on_outputs(
                        self.server.monotonic_ms(),
                        PresentedSurfaces::Sampled {
                            ids: &overlay_ids,
                            drew_preview_sources: false,
                        },
                        Some(&overlay_outputs),
                    );
                    self.damage.last_presented_cursor = Some((cursor_shape, cursor_hidden));
                    self.damage.last_presented_client_cursor = *client_cursor_key;
                    self.damage.last_presented_cursor_position = Some(cursor_position);
                    self.damage.last_presented_cursor_hotspot =
                        hw_cursor_visible.then_some(last_committed_hotspot);
                    self.damage.last_presented_cursor_pixels =
                        hw_cursor_visible.then_some(last_committed_sprite_size);
                    self.damage.force_full_redraw = false;
                    self.renderer.gc(self.server.live_surface_ids());
                    self.renderer.begin_frame();
                    self.frame_count += 1;
                    self.drain_shell_chrome_events();
                    return Ok(Some(PresentationOutcome::Submitted));
                }
                super::super::scanout::OverlayOnlyOutcome::Busy => {
                    self.damage.pending_damage = Some(match self.damage.pending_damage.take() {
                        Some(pending) => union_frame_damage(pending, damage.clone()),
                        None => damage.clone(),
                    });
                    self.drain_shell_chrome_events();
                    return Ok(Some(PresentationOutcome::Retry {
                        wait: RetryWait::BackendEvent,
                    }));
                }
                super::super::scanout::OverlayOnlyOutcome::ReconfiguredOrInactive => {
                    self.damage.force_full_redraw = true;
                    self.invalidate_all_surface_damage();
                    self.drain_shell_chrome_events();
                    return Ok(Some(PresentationOutcome::Retry {
                        wait: RetryWait::BackendEvent,
                    }));
                }
                super::super::scanout::OverlayOnlyOutcome::CursorFallback => {
                    (*client_cursor_on_hw_plane) = false;
                    (*client_cursor_key) = None;
                    *damage = FrameDamage::Full;
                    *primary_damage = FrameDamage::Full;
                    self.damage.reset_cursor_baseline();
                }
                super::super::scanout::OverlayOnlyOutcome::Rejected { remember } => {
                    if remember {
                        self.remember_overlay_rejection_for(&active, &overlay_surface);
                    }
                    self.bypass.plane_state.deactivate_output(&active.output);
                    self.invalidate_output_surface_damage(&active.output);
                    if !self.can_render_output_targets() {
                        self.damage.force_full_redraw = true;
                        *damage = FrameDamage::Full;
                        *primary_damage = FrameDamage::Full;
                    }
                }
            }
        }
        Ok(None)
    }
}
