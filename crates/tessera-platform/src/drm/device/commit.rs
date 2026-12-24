use super::*;

impl DrmBackend {
    pub(in crate::drm) fn import_scanout(
        &mut self,
        dmabuf: optics_gfx::SurfaceDmabuf,
    ) -> Result<PrimaryScanout, DrmError> {
        self.import_scanout_with_epoch(dmabuf, self.composite_fb_epoch)
    }

    /// Import a composited scanout image under an explicit cache epoch.
    ///
    /// Composer-owned mirror targets are separate gfx rings whose slot
    /// numbers overlap the union surface's slots. A distinct epoch keeps
    /// their framebuffer cache entries from invalidating the union image.
    fn import_scanout_with_epoch(
        &mut self,
        dmabuf: optics_gfx::SurfaceDmabuf,
        epoch: u64,
    ) -> Result<PrimaryScanout, DrmError> {
        self.import_scanout_with_epoch_and_format(dmabuf, epoch, None)
    }

    pub(super) fn import_scanout_with_epoch_and_format(
        &mut self,
        dmabuf: optics_gfx::SurfaceDmabuf,
        epoch: u64,
        format_override: Option<DrmFourcc>,
    ) -> Result<PrimaryScanout, DrmError> {
        let modifier = DrmModifier::from(dmabuf.modifier);
        let format = format_override.unwrap_or(self.displays.format);
        let identity = match dmabuf_identity(dmabuf.fd.as_fd()) {
            Ok(identity) => Some(identity),
            Err(error) => {
                // Identity is an optimization prerequisite, not a presentation
                // prerequisite. Fall back to one-shot ownership instead of
                // rejecting an otherwise valid frame.
                log::warn!(
                    "drm: cannot identify compositor dma-buf; disabling framebuffer reuse for this frame: {error}"
                );
                None
            }
        };

        let key = identity.map(|identity| CompositeFbKey {
            epoch,
            slot: dmabuf.slot,
            identity,
            width: dmabuf.width,
            height: dmabuf.height,
            stride: dmabuf.stride,
            fourcc: format as u32,
            modifier: dmabuf.modifier,
        });

        if let Some(key) = key {
            // A slot is expected to keep one backing object for the life of a
            // gfx surface. If it changes, retire the former entry rather than
            // trusting slot alone; current/retiring references defer cleanup.
            for (cached_key, entry) in &mut self.composite_fb_cache {
                if composite_fb_slot_conflicts(*cached_key, key) {
                    entry.reusable = false;
                }
            }
            self.reap_composite_fb_cache();

            if let Some(entry) = self.composite_fb_cache.get_mut(&key) {
                entry.reusable = true;
                entry.users = entry.users.checked_add(1).ok_or_else(|| {
                    DrmError::Io(std::io::Error::other("scanout cache user overflow"))
                })?;
                return Ok(PrimaryScanout {
                    framebuffer: entry.framebuffer,
                    gem: entry.gem,
                    extra_gems: [None; 3],
                    slot: dmabuf.slot,
                    layout: (format, modifier, (dmabuf.width, dmabuf.height)),
                    acquire_fence: dmabuf.acquire_fence,
                    ownership: PrimaryScanoutOwnership::Cached(key),
                    lease: None,
                    yuv_color: None,
                });
            }

            let (framebuffer, gem) = self.import_composite_framebuffer(
                dmabuf.fd.as_fd(),
                dmabuf.width,
                dmabuf.height,
                dmabuf.stride,
                modifier,
                format,
            )?;
            self.composite_fb_cache.insert(
                key,
                CachedCompositeFb {
                    framebuffer,
                    gem,
                    users: 1,
                    reusable: true,
                },
            );
            Ok(PrimaryScanout {
                framebuffer,
                gem,
                extra_gems: [None; 3],
                slot: dmabuf.slot,
                layout: (format, modifier, (dmabuf.width, dmabuf.height)),
                acquire_fence: dmabuf.acquire_fence,
                ownership: PrimaryScanoutOwnership::Cached(key),
                lease: None,
                yuv_color: None,
            })
        } else {
            let (framebuffer, gem) = self.import_composite_framebuffer(
                dmabuf.fd.as_fd(),
                dmabuf.width,
                dmabuf.height,
                dmabuf.stride,
                modifier,
                format,
            )?;
            Ok(PrimaryScanout {
                framebuffer,
                gem,
                extra_gems: [None; 3],
                slot: dmabuf.slot,
                layout: (format, modifier, (dmabuf.width, dmabuf.height)),
                acquire_fence: dmabuf.acquire_fence,
                ownership: PrimaryScanoutOwnership::TransientCompositor,
                lease: None,
                yuv_color: None,
            })
        }
    }

    /// CTA-861.3 static metadata type 1 for an HDR BT.2020 PQ output, as
    /// `struct hdr_output_metadata` (linux/hdmi.h): metadata_type 1, EOTF
    /// ST 2084, BT.2020 primaries, D65 white, and per-output mastering/CLL/FALL
    /// luminances derived from the panel's EDID capabilities and configured
    /// `sdr_white_nits` (falling back to 1000 / 0.005 / 400 cd/m²).
    pub(in crate::drm) fn hdr_output_metadata_bytes(
        color_caps: &tessera_primitives::edid::EdidColorCapabilities,
        sdr_white_nits: Option<f32>,
    ) -> [u8; 32] {
        hdr_output_metadata_bytes_for(color_caps, sdr_white_nits)
    }

    pub(in crate::drm) fn commit_scanout(
        &mut self,
        scanouts: &mut [Option<PrimaryScanout>],
        targets: &[usize],
        damage: Option<&[tessera_primitives::Rect]>,
        source: PrimaryPlaneSource,
        geometry: PrimaryScanoutGeometry,
        allow_async: bool,
        overlays: &[crate::host::OverlayLayer<'_>],
    ) -> Result<CompletionFence, DrmError> {
        let mut overlay_indices = Vec::with_capacity(overlays.len());
        for layer in overlays {
            let Some(index) = self.slot_index_for_connector(layer.output) else {
                self.release_scanout_options(scanouts);
                return Err(DrmError::ScanoutUnsupported);
            };
            overlay_indices.push(index);
        }
        if !overlays_commit_allowed(source, &overlay_indices, targets) {
            self.release_scanout_options(scanouts);
            return Err(DrmError::ScanoutUnsupported);
        }
        let all_planes_support_in_fence = targets.iter().all(|&index| {
            self.displays.outputs[index]
                .planes
                .primary
                .props
                .in_fence_fd
                .is_some()
        });
        for &index in targets {
            let Some(scanout) = scanouts[index].as_ref() else {
                self.release_scanout_options(scanouts);
                return Err(DrmError::ScanoutUnsupported);
            };
            if !scanout.ownership.matches_source(source) {
                // Source and lifetime are one contract. Reject a mismatched
                // future caller before it can request client release fences for
                // a compositor image or omit them for a client buffer.
                self.release_scanout_options(scanouts);
                return Err(DrmError::ScanoutUnsupported);
            }
            if !scanout_acquire_fence_supported(
                scanout.acquire_fence.is_some(),
                all_planes_support_in_fence,
            ) {
                self.release_scanout_options(scanouts);
                return Err(DrmError::ScanoutUnsupported);
            }
        }
        let mut overlay_scanouts: Vec<Option<OverlayScanout>> =
            (0..self.displays.outputs.len()).map(|_| None).collect();
        for (&index, layer) in overlay_indices.iter().zip(overlays) {
            match self.import_overlay_scanout(layer) {
                Ok(imported) => {
                    overlay_scanouts[index] = Some(imported);
                }
                Err(error) => {
                    for imported in overlay_scanouts.into_iter().flatten() {
                        self.release_overlay_scanout(imported);
                    }
                    self.release_scanout_options(scanouts);
                    return Err(error);
                }
            }
        }
        let overlay_transition = targets.iter().any(|&index| {
            overlay_scanouts[index].is_some() || self.slots[index].current_overlay.is_some()
        });
        let mut request = atomic::AtomicModeReq::new();
        // Per-commit FB_DAMAGE_CLIPS blobs, destroyed once the commit ioctl
        // has run (the kernel references the blob, it does not borrow ours).
        let mut damage_blobs: Vec<u64> = Vec::new();
        let leaving_direct_client = targets.iter().any(|&index| {
            self.slots[index].current.as_ref().is_some_and(|scanout| {
                scanout
                    .ownership
                    .matches_source(PrimaryPlaneSource::DirectClient)
            })
        });
        let needs_kms_fence =
            source.needs_kms_completion_fence() || overlay_transition || leaving_direct_client;
        let needs_modeset = targets_need_modeset(&self.slots, targets);
        let mut desired_props: Vec<(usize, CommittedOutputProps)> =
            Vec::with_capacity(targets.len());
        let mut all_sticky_unchanged = true;
        for &output_index in targets {
            let output = &self.displays.outputs[output_index];
            let Some(scanout) = scanouts[output_index].as_ref() else {
                self.release_scanout_options(scanouts);
                return Err(DrmError::ScanoutUnsupported);
            };
            let acquire_fd = scanout
                .acquire_fence
                .as_ref()
                .map(AsRawFd::as_raw_fd)
                .unwrap_or(-1);
            let props = output.props;
            let primary = &output.planes.primary;
            let plane_props = primary.props;
            let (mode_w, mode_h) = output.mode.size();
            let PrimaryPlaneGeometry {
                src: (source_x, source_y, source_width, source_height),
                dst: (destination_x, destination_y, destination_width, destination_height),
            } = primary_plane_geometry(
                (u32::from(mode_w), u32::from(mode_h)),
                (output.x, output.y),
                output.source_size,
                output.destination,
                geometry,
            );
            add_cursor_plane_to_commit(
                &mut request,
                output,
                self.cursor_state.as_ref(),
                &self.cursor_buffers,
            );
            let slot_modeset_done = self.slots[output_index].modeset_done;
            let prev_props = self.slots[output_index].committed_props;
            if !slot_modeset_done {
                request.add_property(
                    output.connector,
                    props.connector_crtc_id,
                    property::Value::CRTC(Some(output.crtc)),
                );
                if let Some(link_status) = props.connector_link_status {
                    // DRM_MODE_LINK_STATUS_GOOD (0): required on the modeset
                    // commit that retrains a connector after a `Bad` link uevent.
                    request.add_property(
                        output.connector,
                        link_status,
                        property::Value::UnsignedRange(0),
                    );
                }
                request.add_property(output.crtc, props.crtc_mode_id, output.mode_blob);
                request.add_property(
                    output.crtc,
                    props.crtc_active,
                    property::Value::Boolean(true),
                );
            }
            // Color pipeline, content type, and VRR signaling are sticky
            // connector/CRTC properties. Emit them on modeset or whenever the
            // desired value differs from the last committed snapshot; omitting
            // unchanged sticky properties on steady-state vblanks avoids
            // redundant kernel property checks and PSR2/async-flip interference
            // (ADR-0271, ADR-0272, ADR-0274).
            let signaled_mode = if geometry == PrimaryScanoutGeometry::ModeSizedTarget
                || source == PrimaryPlaneSource::DirectClient
            {
                output.color_mode
            } else {
                self.displays.color_mode
            };
            let content_type_val = output.content_type.commit_value(needs_modeset);
            let vrr_val = output.vrr.commit_value();
            let desired = CommittedOutputProps {
                signaled_mode,
                content_type: content_type_val,
                vrr_enabled: vrr_val,
            };
            desired_props.push((output_index, desired));
            let sticky_diff = diff_sticky_output_props(slot_modeset_done, prev_props, desired);
            if !sticky_diff.all_unchanged {
                all_sticky_unchanged = false;
            }
            if sticky_diff.write_color {
                if let Some((colorspace, default_value, bt2020_value)) =
                    output.props.connector_colorspace
                {
                    let value = match signaled_mode {
                        DisplayColorMode::Hdr => bt2020_value,
                        DisplayColorMode::Sdr | DisplayColorMode::SdrDeepColor => default_value,
                    };
                    // The harvested enum value travels as a raw u64; the kernel
                    // compares values, not the drm-rs variant.
                    request.add_property(
                        output.connector,
                        colorspace,
                        property::Value::UnsignedRange(value),
                    );
                }
                if let Some(hdr_metadata) = output.props.connector_hdr_metadata {
                    let value = match signaled_mode {
                        DisplayColorMode::Hdr => output
                            .hdr_metadata_blob
                            .as_ref()
                            .map(|(value, _)| *value)
                            .unwrap_or(property::Value::Blob(0)),
                        DisplayColorMode::Sdr | DisplayColorMode::SdrDeepColor => {
                            property::Value::Blob(0)
                        }
                    };
                    request.add_property(output.connector, hdr_metadata, value);
                }
                if let Some(max_bpc) = output.props.connector_max_bpc {
                    let bpc = match signaled_mode {
                        DisplayColorMode::Sdr => 8,
                        DisplayColorMode::SdrDeepColor | DisplayColorMode::Hdr => 10,
                    };
                    request.add_property(
                        output.connector,
                        max_bpc,
                        property::Value::UnsignedRange(bpc),
                    );
                }
            }
            if let Some(content_type) = output.props.connector_content_type
                && sticky_diff.write_content_type
            {
                // Restate the accepted value; only a modeset commit may carry
                // a value no TEST_ONLY has proven (ADR-0271).
                request.add_property(
                    output.connector,
                    content_type.handle,
                    property::Value::UnsignedRange(content_type_val),
                );
            }
            if let Some(vrr_enabled) = output.props.crtc_vrr_enabled
                && sticky_diff.write_vrr
            {
                // Only a TEST_ONLY-proven value is ever committed (ADR-0272).
                request.add_property(
                    output.crtc,
                    vrr_enabled,
                    property::Value::UnsignedRange(vrr_val),
                );
            }
            request.add_property(
                primary.handle,
                plane_props.fb_id,
                property::Value::Framebuffer(Some(scanout.framebuffer)),
            );
            request.add_property(
                primary.handle,
                plane_props.crtc_id,
                property::Value::CRTC(Some(output.crtc)),
            );
            request.add_property(
                primary.handle,
                plane_props.src_x,
                property::Value::UnsignedRange((source_x as u64) << 16),
            );
            request.add_property(
                primary.handle,
                plane_props.src_y,
                property::Value::UnsignedRange((source_y as u64) << 16),
            );
            request.add_property(
                primary.handle,
                plane_props.src_w,
                property::Value::UnsignedRange((source_width as u64) << 16),
            );
            request.add_property(
                primary.handle,
                plane_props.src_h,
                property::Value::UnsignedRange((source_height as u64) << 16),
            );
            request.add_property(
                primary.handle,
                plane_props.crtc_x,
                property::Value::SignedRange(i64::from(destination_x)),
            );
            request.add_property(
                primary.handle,
                plane_props.crtc_y,
                property::Value::SignedRange(i64::from(destination_y)),
            );
            request.add_property(
                primary.handle,
                plane_props.crtc_w,
                property::Value::UnsignedRange(u64::from(destination_width)),
            );
            request.add_property(
                primary.handle,
                plane_props.crtc_h,
                property::Value::UnsignedRange(u64::from(destination_height)),
            );
            if let Some(in_fence) = plane_props.in_fence_fd {
                request.add_property(
                    primary.handle,
                    in_fence,
                    property::Value::SignedRange(acquire_fd as i64),
                );
            }
            if let (Some(yuv_color), Some(yuv)) = (scanout.yuv_color, primary.yuv_color.as_ref()) {
                yuv.add_to_commit(&mut request, primary.handle, yuv_color);
            }
            let output_underlay = overlay_scanouts[output_index]
                .as_ref()
                .filter(|overlay| overlay.underlay);
            if let Some((blend_prop, premultiplied, none)) = plane_props.pixel_blend_mode {
                // Enable premultiplied alpha blending on Primary only while a
                // proven underlay sits beneath it; otherwise restore opaque
                // ("None") blending (ADR-0277, `[INV-ARCH-172]`).
                let value = if output_underlay.is_some() {
                    premultiplied
                } else {
                    none
                };
                request.add_property(
                    primary.handle,
                    blend_prop,
                    property::Value::UnsignedRange(value),
                );
            }
            if let Some(zpos_prop) = plane_props.zpos {
                let target_zpos = output_underlay
                    .and_then(|overlay| overlay.primary_zpos.map(u64::from))
                    .or(primary.default_zpos);
                if let Some(zpos) = target_zpos {
                    request.add_property(
                        primary.handle,
                        zpos_prop,
                        property::Value::UnsignedRange(zpos),
                    );
                }
            }
            // Damage hint for PSR-style scanout: every commit sets the
            // property explicitly so no stale clip can linger regardless of
            // kernel stickiness. An untouched output gets blob 0 (NULL: "no
            // damage information", which drivers must read as full damage),
            // never an empty clip list.
            if let Some(clips_prop) = plane_props.fb_damage_clips {
                let (w32, h32) = (source_width, source_height);
                let clips = damage_clip_for_output(damage, source_x, source_y, w32, h32);
                let full = [
                    source_x as i32,
                    source_y as i32,
                    (source_x + w32) as i32,
                    (source_y + h32) as i32,
                ];
                let full_blob = primary.full_damage_blob.as_ref().map(|(value, _)| *value);
                // An empty clip list means the output is untouched: a NULL
                // (zero) hint, which KMS reads as "no damage information".
                // A single clip equal to the whole output reuses the
                // pre-allocated full-damage blob. Otherwise build a blob from
                // every clip so disjoint regions stay separate for PSR2.
                let value = if clips.is_empty() {
                    property::Value::Blob(0)
                } else if clips.len() == 1
                    && clips[0] == full
                    && let Some(value) = full_blob
                {
                    value
                } else {
                    match self
                        .card
                        .as_ref()
                        .ok_or(DrmError::Inactive)
                        .and_then(|card| {
                            card.create_property_blob(&clips[..])
                                .map_err(DrmError::from)
                        }) {
                        Ok(value @ property::Value::Blob(id)) => {
                            damage_blobs.push(id);
                            value
                        }
                        // Fall back to "no damage information"
                        // (conservative full) if the blob cannot be
                        // allocated: a missing or NULL hint is always
                        // safe, a wrong one is not.
                        _ => full_blob.unwrap_or(property::Value::Blob(0)),
                    }
                };
                request.add_property(primary.handle, clips_prop, value);
            }
            let slot_has_overlay = self.slots[output_index].current_overlay.is_some();
            let slot_gets_overlay = overlay_scanouts[output_index].is_some();
            if slot_has_overlay || slot_gets_overlay {
                for overlay_plane in &output.planes.overlay.discovered {
                    let overlay = overlay_scanouts[output_index]
                        .as_ref()
                        .filter(|overlay| overlay.plane == overlay_plane.handle);
                    if let Some(overlay) = overlay {
                        add_overlay_plane_to_commit(
                            &mut request,
                            output,
                            overlay_plane,
                            overlay.framebuffer,
                            overlay.acquire_fence.as_ref(),
                            overlay.source,
                            overlay.target,
                            overlay.zpos,
                            overlay.yuv_color,
                        );
                    } else {
                        request.add_property(
                            overlay_plane.handle,
                            overlay_plane.props.fb_id,
                            property::Value::Framebuffer(None),
                        );
                        request.add_property(
                            overlay_plane.handle,
                            overlay_plane.props.crtc_id,
                            property::Value::CRTC(None),
                        );
                    }
                }
            }
        }
        let mut flags = AtomicCommitFlags::NONBLOCK | AtomicCommitFlags::PAGE_FLIP_EVENT;
        if needs_modeset {
            flags |= AtomicCommitFlags::ALLOW_MODESET;
        }
        if needs_modeset || overlay_transition {
            // The kernel rejects TEST_ONLY | PAGE_FLIP_EVENT with EINVAL, so
            // this preflight cannot be merged with the real commit below.
            let mut test_flags = AtomicCommitFlags::TEST_ONLY;
            if needs_modeset {
                test_flags |= AtomicCommitFlags::ALLOW_MODESET;
            }
            let Some(card) = self.card.as_ref() else {
                for overlay in overlay_scanouts.into_iter().flatten() {
                    self.release_overlay_scanout(overlay);
                }
                self.release_scanout_options(scanouts);
                return Err(DrmError::Inactive);
            };
            if let Err(error) = card.atomic_commit(test_flags, request.clone()) {
                for blob in damage_blobs {
                    let _ = card.destroy_property_blob(blob);
                }
                for overlay in overlay_scanouts.into_iter().flatten() {
                    self.release_overlay_scanout(overlay);
                }
                if overlay_transition && !needs_modeset {
                    // An overlay-transition preflight rejection belongs to the
                    // overlay plane configuration, not the hardware cursor or
                    // the output target. Map non-transient errors to
                    // `ScanoutUnsupported` (matching `present_overlay_only`) so
                    // the runtime falls back to composition without tearing
                    // down the output target or disabling the cursor plane.
                    log::debug!(
                        "drm: overlay-transition TEST_ONLY rejected ({error}); falling back to composition"
                    );
                    self.release_scanout_options(scanouts);
                    return Err(map_overlay_transition_test_error(self.commit_error(error)));
                }
                let cursor_rejected = !commit_error_is_transient(&error)
                    && (self.cursor_state.is_some() || self.cursor_plane_active);
                if cursor_rejected {
                    log::warn!(
                        "drm: cursor-plane TEST_ONLY commit rejected ({error}); disabling hardware cursor"
                    );
                    self.disable_hardware_cursor();
                    self.release_scanout_options(scanouts);
                    return Err(DrmError::CursorFallback);
                }
                self.release_scanout_options(scanouts);
                return Err(self.commit_error(error));
            }
        }
        let async_target_index = (targets.len() == 1).then_some(targets[0]);
        let can_async = async_target_index.is_some_and(|index| {
            let slot = &self.slots[index];
            let steady_primary = slot.source == Some(source)
                && slot.geometry == geometry
                && slot
                    .current
                    .as_ref()
                    .zip(scanouts[index].as_ref())
                    .is_some_and(|(cur, next)| {
                        cur.layout == next.layout && cur.yuv_color == next.yuv_color
                    });
            can_attempt_atomic_async_flip(
                allow_async,
                self.atomic_async_page_flip,
                needs_modeset,
                overlay_transition,
                self.cursor_dirty,
                slot.async_flip_unsupported,
                slot.modeset_done,
                steady_primary,
                all_sticky_unchanged,
                scanouts[index]
                    .as_ref()
                    .is_some_and(|s| s.acquire_fence.is_none()),
            )
        });
        let Some(card) = self.card.as_ref() else {
            for overlay in overlay_scanouts.into_iter().flatten() {
                self.release_overlay_scanout(overlay);
            }
            self.release_scanout_options(scanouts);
            return Err(DrmError::Inactive);
        };
        let commit_started = card.commit_timestamp();
        let mut asynchronous = false;
        let commit_result = if let Some(index) = async_target_index
            && can_async
            && let Some(scanout) = scanouts[index].as_ref()
        {
            // Linux DRM atomic async page flips only accept a primary-plane
            // `FB_ID` swap (no connector/CRTC/cursor/geometry/IN_FENCE_FD/
            // FB_DAMAGE_CLIPS properties). Send a minimal request and cache
            // permanent per-output rejections (e.g. eDP PSR2) until modeset.
            let output = &self.displays.outputs[index];
            let primary = &output.planes.primary;
            let fb = scanout.framebuffer;
            let mut async_request = atomic::AtomicModeReq::new();
            async_request.add_property(
                primary.handle,
                primary.props.fb_id,
                property::Value::Framebuffer(Some(fb)),
            );
            let async_flags = flags | AtomicCommitFlags::PAGE_FLIP_ASYNC;
            match card.atomic_commit(async_flags, async_request) {
                Ok(()) => {
                    asynchronous = true;
                    Ok(())
                }
                Err(error) => {
                    if !commit_error_is_transient(&error) {
                        self.slots[index].async_flip_unsupported = true;
                        log::info!(
                            "drm: atomic async page flip unsupported on {} ({error}); using synchronized flips until next modeset",
                            output.name
                        );
                    }
                    card.atomic_commit(flags, request)
                }
            }
        } else {
            card.atomic_commit(flags, request)
        };
        if let Err(error) = commit_result {
            if let Some(card) = self.card.as_ref() {
                for blob in damage_blobs {
                    let _ = card.destroy_property_blob(blob);
                }
            }
            for overlay in overlay_scanouts.into_iter().flatten() {
                self.release_overlay_scanout(overlay);
            }
            if overlay_transition && !needs_modeset {
                self.release_scanout_options(scanouts);
                return Err(map_overlay_transition_test_error(self.commit_error(error)));
            }
            let cursor_rejected = !commit_error_is_transient(&error)
                && (self.cursor_state.is_some() || self.cursor_plane_active);
            if cursor_rejected {
                log::warn!(
                    "drm: cursor-plane atomic commit rejected ({error}); disabling hardware cursor"
                );
                self.disable_hardware_cursor();
                self.release_scanout_options(scanouts);
                return Err(DrmError::CursorFallback);
            }
            self.release_scanout_options(scanouts);
            return Err(self.commit_error(error));
        }
        let commit_returned = crate::drm::FlipTiming::trace_return();
        if let Some(card) = self.card.as_ref() {
            for blob in damage_blobs {
                let _ = card.destroy_property_blob(blob);
            }
        }
        self.cursor_plane_active = self.cursor_state.is_some();
        self.cursor_dirty = false;
        if self.cursor_plane_active {
            // A cursor-active commit landed: the plane is healthy again.
            self.hardware_cursor_failures = 0;
        }

        for &index in targets {
            let Some(mut scanout) = scanouts[index].take() else {
                continue;
            };
            let slot = &mut self.slots[index];
            if let Some(unretired) = slot.retiring.take() {
                // Only reachable after recover_lost_presentation: the buffer
                // may still be scanned out, so its handles are deliberately
                // leaked rather than freed under live scanout.
                log::warn!(
                    "drm: leaking scanout slot {} framebuffer; its page-flip event was lost",
                    unretired.slot
                );
            }
            slot.flip_timing.asynchronous = asynchronous;
            slot.flip_timing.submitted(
                commit_started,
                commit_returned,
                None,
                scanout.acquire_fence.take(),
            );
            slot.retiring = slot.current.take();
            slot.current = Some(scanout);
            slot.source = Some(source);
            slot.geometry = geometry;
            slot.pending = true;
            slot.submission_serial = slot.submission_serial.wrapping_add(1);
        }
        for &index in targets {
            let mut next_overlay = overlay_scanouts[index].take();
            if let Some(overlay) = next_overlay.as_mut() {
                overlay.acquire_fence = None;
            }
            let slot = &mut self.slots[index];
            if slot.current_overlay.is_some() || next_overlay.is_some() {
                if let Some(unretired) = slot.retiring_overlay.take() {
                    // Mirror the primary-scanout rule: a lost page-flip event leaves
                    // the buffer possibly on screen, so leak it rather than freeing
                    // memory KMS may still scan.
                    log::warn!(
                        "drm: leaking retired overlay scanout on {} (plane {:?}) after a lost page-flip event",
                        unretired.output,
                        unretired.plane
                    );
                }
                slot.retiring_overlay = slot.current_overlay.take();
                slot.current_overlay = next_overlay;
            }
        }
        self.pending_flips.extend(
            targets
                .iter()
                .map(|&index| self.displays.outputs[index].crtc),
        );
        for (index, desired) in desired_props {
            self.slots[index].modeset_done = true;
            self.slots[index].committed_props = Some(desired);
            self.displays.outputs[index].link_bad = false;
            if needs_modeset {
                let state = &mut self.displays.outputs[index].content_type;
                state.written = state.wanted;
            }
        }
        // Track KMS scanout retirement via `PAGE_FLIP_EVENT` receipts rather
        // than exporting `CRTC OUT_FENCE_PTR` (`drm_crtc_fence`) sync_files to
        // clients: every commit already delivers `DRM_EVENT_FLIP_COMPLETE` in
        // the exact same vblank IRQ handler, avoids per-frame sync_file/syncobj
        // churn, and never exposes kernel `drm_crtc_fence` objects to client
        // `SYNC_IOC_FILE_INFO` queries.
        if needs_kms_fence {
            return Ok(CompletionFence::Display {
                flips: targets
                    .iter()
                    .map(|&index| self.slots[index].track_pending_flip())
                    .collect(),
                fences: Vec::new(),
            });
        }
        Ok(CompletionFence::Signaled)
    }

    pub(in crate::drm) fn wait_for_flip(&mut self, timeout: Duration) -> Result<(), DrmError> {
        let alive = self.pump(Some(timeout), true);
        if !alive {
            return Err(DrmError::FlipTimeout);
        }
        if !self.pending_flips.is_empty() {
            return Err(DrmError::FlipTimeout);
        }
        Ok(())
    }
}

const DEFAULT_SDR_WHITE_NITS: f32 = 203.0;

/// Which sticky connector/CRTC property groups must be emitted on this commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::drm) struct StickyOutputPropDiff {
    pub(in crate::drm) write_color: bool,
    pub(in crate::drm) write_content_type: bool,
    pub(in crate::drm) write_vrr: bool,
    pub(in crate::drm) all_unchanged: bool,
}

/// Compare the desired sticky connector/CRTC properties against the slot's
/// last committed snapshot. A modeset or unknown baseline writes every group;
/// steady-state commits emit only groups whose value actually changed.
pub(in crate::drm) fn diff_sticky_output_props(
    modeset_done: bool,
    prev: Option<CommittedOutputProps>,
    desired: CommittedOutputProps,
) -> StickyOutputPropDiff {
    let write_color =
        !modeset_done || prev.is_none_or(|p| p.signaled_mode != desired.signaled_mode);
    let write_content_type =
        !modeset_done || prev.is_none_or(|p| p.content_type != desired.content_type);
    let write_vrr = !modeset_done || prev.is_none_or(|p| p.vrr_enabled != desired.vrr_enabled);
    StickyOutputPropDiff {
        write_color,
        write_content_type,
        write_vrr,
        all_unchanged: modeset_done && prev == Some(desired),
    }
}

/// Whether a single-output commit satisfies Linux DRM's strict contract for a
/// minimal `DRM_MODE_PAGE_FLIP_ASYNC` (`FB_ID`-only) atomic commit.
pub(in crate::drm) fn can_attempt_atomic_async_flip(
    allow_async: bool,
    cap_supported: bool,
    needs_modeset: bool,
    overlay_transition: bool,
    cursor_dirty: bool,
    async_flip_unsupported: bool,
    modeset_done: bool,
    steady_primary_plane: bool,
    sticky_props_unchanged: bool,
    no_acquire_fence: bool,
) -> bool {
    allow_async
        && cap_supported
        && !needs_modeset
        && !overlay_transition
        && !cursor_dirty
        && !async_flip_unsupported
        && modeset_done
        && steady_primary_plane
        && sticky_props_unchanged
        && no_acquire_fence
}

/// Classify a `TEST_ONLY` failure during a non-modeset overlay transition.
/// Transient errors keep their retry semantics; permanent rejections (such as
/// `EINVAL` from plane/bandwidth constraints) map to `ScanoutUnsupported` so
/// the runtime falls back to compositing without recreating the output target.
pub(in crate::drm) fn map_overlay_transition_test_error(mapped: DrmError) -> DrmError {
    match mapped {
        DrmError::Busy | DrmError::Inactive | DrmError::FlipTimeout => mapped,
        _ => DrmError::ScanoutUnsupported,
    }
}
const DEFAULT_HDR_MAX_LUMINANCE_NITS: u16 = 1000;
const DEFAULT_HDR_MIN_LUMINANCE_0001_NITS: u16 = 50; // 0.005 cd/m²
const DEFAULT_HDR_MAX_FALL_NITS: u16 = 400;

pub(in crate::drm) fn sdr_white_nits_for_output(
    configured_color: &HashMap<String, ColorPolicy>,
    output: Option<&str>,
) -> f32 {
    let explicit = match output {
        Some(name) => configured_color
            .get(name)
            .and_then(|policy| policy.sdr_white_nits),
        None => configured_color
            .values()
            .find_map(|policy| policy.sdr_white_nits),
    };
    explicit
        .filter(|nits| nits.is_finite() && *nits > 0.0)
        .unwrap_or(DEFAULT_SDR_WHITE_NITS)
}

/// Build the 32-byte `struct hdr_output_metadata` (CTA-861.3 static metadata
/// type 1, ST 2084 PQ, BT.2020 primaries, D65 white) for a single HDR output
/// from its EDID luminance capabilities and optional `sdr_white_nits`.
pub(in crate::drm) fn hdr_output_metadata_bytes_for(
    color_caps: &tessera_primitives::edid::EdidColorCapabilities,
    sdr_white_nits: Option<f32>,
) -> [u8; 32] {
    #[repr(C)]
    struct HdrMetadataInfoframe {
        eotf: u8,
        metadata_type: u8,
        display_primaries: [[u16; 2]; 3],
        white_point: [u16; 2],
        max_display_mastering_luminance: u16,
        min_display_mastering_luminance: u16,
        max_cll: u16,
        max_fall: u16,
    }
    #[repr(C)]
    struct HdrOutputMetadata {
        metadata_type: u32,
        hdmi_metadata_type1: HdrMetadataInfoframe,
        _pad: [u8; 2],
    }
    const _: () = assert!(std::mem::size_of::<HdrOutputMetadata>() == 32);
    const fn xy(v_millionths: u32) -> u16 {
        // 0.00002 units => divide millionths by 20 with rounding.
        ((v_millionths + 10) / 20) as u16
    }

    let max_lum = color_caps
        .max_luminance_nits
        .filter(|&nits| nits > 0)
        .unwrap_or(DEFAULT_HDR_MAX_LUMINANCE_NITS);
    let min_lum = color_caps
        .min_luminance_0001_nits
        .unwrap_or(DEFAULT_HDR_MIN_LUMINANCE_0001_NITS);
    let base_fall = color_caps
        .max_fall_nits
        .filter(|&nits| nits > 0)
        .unwrap_or(DEFAULT_HDR_MAX_FALL_NITS)
        .min(max_lum);
    let sdr_white_u16 = sdr_white_nits
        .filter(|nits| nits.is_finite() && *nits > 0.0)
        .map(|nits| nits.round().clamp(1.0, f32::from(u16::MAX)) as u16)
        .unwrap_or(0);
    let max_fall = base_fall.max(sdr_white_u16).min(max_lum);

    let metadata = HdrOutputMetadata {
        metadata_type: 1, // HDMI static metadata type 1
        hdmi_metadata_type1: HdrMetadataInfoframe {
            eotf: 2,          // ST 2084 (PQ)
            metadata_type: 0, // static metadata type 1
            display_primaries: [
                [xy(708_000), xy(292_000)], // BT.2020 R
                [xy(170_000), xy(797_000)], // BT.2020 G
                [xy(131_000), xy(46_000)],  // BT.2020 B
            ],
            white_point: [xy(312_700), xy(329_000)], // D65
            max_display_mastering_luminance: max_lum,
            min_display_mastering_luminance: min_lum,
            max_cll: max_lum,
            max_fall,
        },
        _pad: [0; 2],
    };
    // SAFETY: `HdrOutputMetadata` is `#[repr(C)]`, 32 bytes, all fields
    // initialized (no uninitialized padding: u32 at 0..4, u8+u8 at 4..6,
    // twelve u16 at 6..30, [u8; 2] at 30..32).
    unsafe { std::mem::transmute::<HdrOutputMetadata, [u8; 32]>(metadata) }
}
