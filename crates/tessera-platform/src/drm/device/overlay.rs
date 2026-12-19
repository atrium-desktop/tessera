use super::*;

impl DrmBackend {
    /// Request a connector `content type` for one output (ADR-0271). The new
    /// value is proven with a connector-only `TEST_ONLY` that does not allow a
    /// modeset; if the driver accepts it, the next commit carries it.
    /// Otherwise it waits for the next modeset that happens for another
    /// reason: switching a TV into game mode must never blank the screen.
    pub fn set_output_content_type(
        &mut self,
        output: &str,
        content_type: tessera_primitives::ContentType,
    ) {
        let Some(index) = self
            .displays
            .outputs
            .iter()
            .position(|candidate| candidate.name == output)
        else {
            return;
        };
        let Some(property) = self.displays.outputs[index].props.connector_content_type else {
            return;
        };
        let value = property.value_for(content_type);
        let connector = self.displays.outputs[index].connector;
        let state = &mut self.displays.outputs[index].content_type;
        state.wanted = value;
        if state.written == value
            || !self.active
            || !self.slots.get(index).is_some_and(|slot| slot.modeset_done)
        {
            return;
        }
        let mut request = atomic::AtomicModeReq::new();
        request.add_property(
            connector,
            property.handle,
            property::Value::UnsignedRange(value),
        );
        let Some(card) = self.card.as_ref() else {
            return;
        };
        match card.atomic_commit(AtomicCommitFlags::TEST_ONLY, request) {
            Ok(()) => {
                self.displays.outputs[index].content_type.written = value;
                log::info!("drm: {output} content type -> {content_type:?}");
            }
            Err(error) => log::info!(
                "drm: {output} content type {content_type:?} needs a modeset ({error}); deferred to the next modeset"
            ),
        }
    }

    /// Record the transform the compositor applies to each output
    /// (ADR-0273). Outputs absent from `transforms` keep `Normal`.
    pub fn set_output_transforms(
        &mut self,
        transforms: &std::collections::HashMap<String, tessera_primitives::Transform>,
    ) {
        for output in &mut self.displays.outputs {
            output.transform = transforms
                .get(&output.name)
                .copied()
                .unwrap_or(tessera_primitives::Transform::Normal);
        }
    }

    /// Request adaptive sync on or off for one output (ADR-0272). A change is
    /// proven with a CRTC-only `TEST_ONLY` before any commit carries it; a
    /// refusal leaves the accepted value in place. Returns whether VRR is
    /// now accepted as enabled.
    pub fn set_output_vrr(&mut self, output: &str, enabled: bool) -> bool {
        let Some(index) = self
            .displays
            .outputs
            .iter()
            .position(|candidate| candidate.name == output)
        else {
            return false;
        };
        let Some(vrr_enabled) = self.displays.outputs[index].props.crtc_vrr_enabled else {
            return false;
        };
        let crtc = self.displays.outputs[index].crtc;
        if !self.displays.outputs[index].vrr.request(enabled) || !self.active {
            return self.displays.outputs[index].vrr.written;
        }
        let mut request = atomic::AtomicModeReq::new();
        request.add_property(
            crtc,
            vrr_enabled,
            property::Value::UnsignedRange(u64::from(enabled)),
        );
        let Some(card) = self.card.as_ref() else {
            return self.displays.outputs[index].vrr.written;
        };
        match card.atomic_commit(AtomicCommitFlags::TEST_ONLY, request) {
            Ok(()) => {
                self.displays.outputs[index].vrr.written = enabled;
                log::info!(
                    "drm: {output} adaptive sync {}",
                    if enabled { "enabled" } else { "disabled" }
                );
            }
            Err(error) => {
                log::warn!("drm: {output} refused adaptive sync change to {enabled}: {error}");
            }
        }
        self.displays.outputs[index].vrr.written
    }

    /// Validate one overlay output layer against the complete current plane
    /// set with a single atomic `TEST_ONLY` request. No pixels change and no
    /// page flip is armed; the imported client buffer is released before
    /// returning.
    pub fn probe_overlay(&mut self, layer: &crate::host::OverlayLayer<'_>) -> Result<(), DrmError> {
        if !self.active || !self.render_ready || !self.outputs_powered {
            return Err(DrmError::Inactive);
        }
        if self.pending_resize.is_some() {
            return Err(DrmError::Reconfigured);
        }
        if !self.slots.iter().all(|slot| {
            matches!(slot.source, Some(PrimaryPlaneSource::Composited)) && slot.current.is_some()
        }) {
            return Err(DrmError::ScanoutUnsupported);
        }
        let format = DrmFourcc::try_from(layer.surface.drm_format)
            .map_err(|_| DrmError::ScanoutUnsupported)?;
        let modifier = DrmModifier::from(layer.surface.modifier);
        let output_index = self
            .displays
            .outputs
            .iter()
            .position(|output| output.name == layer.output)
            .ok_or(DrmError::ScanoutUnsupported)?;
        let (width, height) = self.displays.outputs[output_index].mode.size();
        let (sw, sh) = (layer.surface.width, layer.surface.height);
        if sw <= 0
            || sh <= 0
            || layer.target.size.w <= 0
            || layer.target.size.h <= 0
            || layer.target.origin.x < 0
            || layer.target.origin.y < 0
            || layer.target.origin.x.saturating_add(layer.target.size.w) > width as i32
            || layer.target.origin.y.saturating_add(layer.target.size.h) > height as i32
        {
            return Err(DrmError::ScanoutUnsupported);
        }
        // The plane samples this buffer rectangle onto `target`, scaling when
        // their sizes differ (ADR-0270). An inexpressible mapping is refused
        // before any import.
        let source = layer
            .surface
            .geometry
            .scanout_source(sw, sh)
            .ok_or(DrmError::ScanoutUnsupported)?;
        let plane_index = self.displays.outputs[output_index]
            .planes
            .overlay
            .discovered
            .iter()
            .position(|plane| {
                plane.supports(layer.surface.drm_format, layer.surface.modifier)
                    && plane.supports_zpos(layer.zpos)
                    && (layer.surface.acquire_fence < 0 || plane.props.in_fence_fd.is_some())
            })
            .ok_or(DrmError::ScanoutUnsupported)?;
        let yuv_color = if tessera_primitives::dmabuf::is_yuv_fourcc(layer.surface.drm_format) {
            let (coeff, range) = layer
                .surface
                .yuv_color
                .ok_or(DrmError::ScanoutUnsupported)?;
            let yuv_props = self.displays.outputs[output_index]
                .planes
                .overlay
                .discovered[plane_index]
                .yuv_color
                .as_ref()
                .ok_or(DrmError::ScanoutUnsupported)?;
            Some(
                yuv_props
                    .values_for(coeff, range)
                    .ok_or(DrmError::ScanoutUnsupported)?,
            )
        } else {
            None
        };
        if layer.surface.fd < 0 {
            return Err(DrmError::ScanoutUnsupported);
        }
        let borrowed_fd = unsafe { BorrowedFd::borrow_raw(layer.surface.fd) };
        let dup_fence = if layer.surface.acquire_fence >= 0 {
            unsafe { BorrowedFd::borrow_raw(layer.surface.acquire_fence) }
                .try_clone_to_owned()
                .map(Some)
                .map_err(|_| DrmError::ScanoutUnsupported)?
        } else {
            None
        };
        let scanout = self.import_scanout_client(
            borrowed_fd,
            ClientScanoutDesc {
                width: sw as u32,
                height: sh as u32,
                stride: layer.surface.stride,
                offset: layer.surface.offset,
                extra_planes: layer.surface.extra_planes,
                format,
                modifier,
            },
            dup_fence,
        )?;
        let result = (|| {
            let output = &self.displays.outputs[output_index];
            let primary = &output.planes.primary;
            let current = self.slots[output_index]
                .current
                .as_ref()
                .ok_or(DrmError::ScanoutUnsupported)?;
            let plane = &output.planes.overlay.discovered[plane_index];
            let mut request = atomic::AtomicModeReq::new();
            add_cursor_plane_to_commit(
                &mut request,
                output,
                self.cursor_state.as_ref(),
                &self.cursor_buffers,
            );
            request.add_property(
                primary.handle,
                primary.props.fb_id,
                property::Value::Framebuffer(Some(current.framebuffer)),
            );
            request.add_property(
                primary.handle,
                primary.props.crtc_id,
                property::Value::CRTC(Some(output.crtc)),
            );
            let PrimaryPlaneGeometry {
                src: (source_x, source_y, source_width, source_height),
                dst: (destination_x, destination_y, destination_width, destination_height),
            } = primary_plane_geometry(
                (u32::from(width), u32::from(height)),
                (output.x, output.y),
                output.source_size,
                output.destination,
                self.slots[output_index].geometry,
            );
            request.add_property(
                primary.handle,
                primary.props.src_x,
                property::Value::UnsignedRange((source_x as u64) << 16),
            );
            request.add_property(
                primary.handle,
                primary.props.src_y,
                property::Value::UnsignedRange((source_y as u64) << 16),
            );
            request.add_property(
                primary.handle,
                primary.props.src_w,
                property::Value::UnsignedRange((source_width as u64) << 16),
            );
            request.add_property(
                primary.handle,
                primary.props.src_h,
                property::Value::UnsignedRange((source_height as u64) << 16),
            );
            request.add_property(
                primary.handle,
                primary.props.crtc_x,
                property::Value::SignedRange(i64::from(destination_x)),
            );
            request.add_property(
                primary.handle,
                primary.props.crtc_y,
                property::Value::SignedRange(i64::from(destination_y)),
            );
            request.add_property(
                primary.handle,
                primary.props.crtc_w,
                property::Value::UnsignedRange(u64::from(destination_width)),
            );
            request.add_property(
                primary.handle,
                primary.props.crtc_h,
                property::Value::UnsignedRange(u64::from(destination_height)),
            );
            if let Some(clips) = primary.props.fb_damage_clips {
                request.add_property(primary.handle, clips, property::Value::Blob(0));
            }
            add_overlay_plane_to_commit(
                &mut request,
                output,
                plane,
                scanout.framebuffer,
                scanout.acquire_fence.as_ref(),
                source,
                layer.target,
                layer.zpos,
                yuv_color,
            );
            let mut flags = AtomicCommitFlags::TEST_ONLY;
            if !self.slots[output_index].modeset_done {
                flags |= AtomicCommitFlags::ALLOW_MODESET;
            }
            self.try_card()?
                .atomic_commit(flags, request)
                .map_err(commit_error)
        })();
        self.release_scanout(scanout);
        result
    }

    pub(super) fn import_overlay_scanout(
        &mut self,
        layer: &crate::host::OverlayLayer<'_>,
    ) -> Result<OverlayScanout, DrmError> {
        if self
            .displays
            .outputs
            .iter()
            .any(|output| output.role.is_mirror())
        {
            // Overlay content bypasses the shared composite, so a mirror
            // would not contain it. Mirrors disable overlay offload.
            return Err(DrmError::ScanoutUnsupported);
        }
        let format = DrmFourcc::try_from(layer.surface.drm_format)
            .map_err(|_| DrmError::ScanoutUnsupported)?;
        let modifier = DrmModifier::from(layer.surface.modifier);
        let output_index = self
            .displays
            .outputs
            .iter()
            .position(|output| output.name == layer.output)
            .ok_or(DrmError::ScanoutUnsupported)?;
        // The two bypasses are gated separately (ADR-0286): an overlay goes
        // *above* Primary and changes what the desktop looks like, so it stays
        // behind the hardware-validation policy; an underlay goes *below*
        // Primary behind a hole and leaves every composited pixel intact, so it
        // is admitted by its own policy. Checking only the overlay policy here
        // made an enabled underlay policy unreachable — the planner would offer
        // a hole-punched plane and every commit would be refused.
        if !self.displays.outputs[output_index]
            .planes
            .overlay
            .admits(layer.underlay)
        {
            log::debug!(
                "drm: {} import on {} rejected by plane policy",
                if layer.underlay {
                    "underlay"
                } else {
                    "overlay"
                },
                layer.output
            );
            return Err(DrmError::ScanoutUnsupported);
        }
        let (width, height) = self.displays.outputs[output_index].mode.size();
        let (sw, sh) = (layer.surface.width, layer.surface.height);
        if sw <= 0
            || sh <= 0
            || layer.target.size.w <= 0
            || layer.target.size.h <= 0
            || layer.target.origin.x < 0
            || layer.target.origin.y < 0
            || layer.target.origin.x.saturating_add(layer.target.size.w) > width as i32
            || layer.target.origin.y.saturating_add(layer.target.size.h) > height as i32
        {
            return Err(DrmError::ScanoutUnsupported);
        }
        // The plane samples this buffer rectangle onto `target`, scaling when
        // their sizes differ (ADR-0270). An inexpressible mapping is refused
        // before any import.
        let source = layer
            .surface
            .geometry
            .scanout_source(sw, sh)
            .ok_or(DrmError::ScanoutUnsupported)?;
        if layer.underlay && layer.zpos.is_none() {
            return Err(DrmError::ScanoutUnsupported);
        }
        let Some(plane) = self.displays.outputs[output_index]
            .planes
            .overlay
            .discovered
            .iter()
            .find(|plane| {
                plane.supports(layer.surface.drm_format, layer.surface.modifier)
                    && plane.supports_zpos(layer.zpos)
            })
        else {
            log::debug!(
                "drm: {} import on {} rejected: no plane supports {format:?} modifier={modifier:?} zpos={:?}",
                if layer.underlay {
                    "underlay"
                } else {
                    "overlay"
                },
                layer.output,
                layer.zpos
            );
            return Err(DrmError::ScanoutUnsupported);
        };
        let yuv_color = if tessera_primitives::dmabuf::is_yuv_fourcc(layer.surface.drm_format) {
            let Some((coeff, range)) = layer.surface.yuv_color else {
                log::debug!(
                    "drm: {} import on {} rejected: YUV {format:?} missing color metadata",
                    if layer.underlay {
                        "underlay"
                    } else {
                        "overlay"
                    },
                    layer.output
                );
                return Err(DrmError::ScanoutUnsupported);
            };
            let Some(yuv_props) = plane.yuv_color.as_ref() else {
                log::debug!(
                    "drm: {} import on {} rejected: plane {:?} lacks YUV color props for {format:?}",
                    if layer.underlay {
                        "underlay"
                    } else {
                        "overlay"
                    },
                    layer.output,
                    plane.handle
                );
                return Err(DrmError::ScanoutUnsupported);
            };
            let Some(values) = yuv_props.values_for(coeff, range) else {
                log::debug!(
                    "drm: {} import on {} rejected: plane {:?} cannot represent {coeff:?}/{range:?}",
                    if layer.underlay {
                        "underlay"
                    } else {
                        "overlay"
                    },
                    layer.output,
                    plane.handle
                );
                return Err(DrmError::ScanoutUnsupported);
            };
            Some(values)
        } else {
            None
        };
        if layer.surface.fd < 0 {
            return Err(DrmError::ScanoutUnsupported);
        }
        // Match `present_scanout`: never hand an unsignaled client acquire
        // fence to KMS `atomic_commit(NONBLOCK)` (where `i915` can stall the
        // compositor's realtime main thread); fall back to Vulkan compositing
        // which awaits the fence asynchronously on the GPU queue. Omit
        // `IN_FENCE_FD` once the fence is already signaled.
        if layer.surface.acquire_fence >= 0
            && !crate::sync::sync_file_is_signaled(layer.surface.acquire_fence)
        {
            log::debug!(
                "drm: {} import on {} skipped (unsignaled client acquire fence)",
                if layer.underlay {
                    "underlay"
                } else {
                    "overlay"
                },
                layer.output
            );
            return Err(DrmError::ScanoutUnsupported);
        }
        let plane_handle = plane.handle;
        let borrowed_fd = unsafe { BorrowedFd::borrow_raw(layer.surface.fd) };
        let dup_fence = None;
        let scanout = self.import_scanout_client(
            borrowed_fd,
            ClientScanoutDesc {
                width: sw as u32,
                height: sh as u32,
                stride: layer.surface.stride,
                offset: layer.surface.offset,
                extra_planes: layer.surface.extra_planes,
                format,
                modifier,
            },
            dup_fence,
        )?;
        Ok(OverlayScanout {
            framebuffer: scanout.framebuffer,
            gem: scanout.gem,
            extra_gems: scanout.extra_gems,
            acquire_fence: scanout.acquire_fence,
            ownership: scanout.ownership,
            output: layer.output.to_owned(),
            plane: plane_handle,
            source,
            target: layer.target,
            zpos: layer.zpos,
            underlay: layer.underlay,
            primary_zpos: layer.primary_zpos,
            yuv_color,
        })
    }
}
