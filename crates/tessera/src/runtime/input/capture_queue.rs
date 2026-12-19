use super::*;

impl CompositorRuntime<'_> {
    pub(super) fn drain_queued_captures(&mut self) {
        for index in 0.. {
            let Some(request) = self.ingress.interaction_domain_capture_rx.take(index) else {
                break;
            };
            if std::time::Instant::now() >= request.deadline {
                let _ = request
                    .reply
                    .send(Err("capture expired before scheduling".into()));
                continue;
            }
            if self.server.session_locked() || !self.host.is_active() {
                let _ = request
                    .reply
                    .send(Err("session is locked or inactive".into()));
                continue;
            }
            if let Err(error) = self.live.revalidate_actor_session(&request.actor) {
                let _ = request.reply.send(Err(error));
                continue;
            }
            let reserved = self.capture.capture_worker.reserve();
            log::trace!(target: "tessera::computer_use",
                "capture_worker time_ns={} queue_us={} reserved={reserved} batch_slot={}",
                tessera_wayland::monotonic_ns(),
                (request.deadline - FRAME_REQUEST_TIMEOUT).elapsed().as_micros(), index + 1);
            if !reserved {
                let _ = request
                    .reply
                    .send(Err("another capture is still being processed".into()));
                continue;
            }
            match begin_interaction_domain_capture(
                &mut self.interaction_domains.interaction_domain_render_targets,
                self.device,
                self.renderer,
                self.server,
                request.interaction_domain,
                request.region,
                self.capture.capture_worker.security_generation(),
                self.shell.design().scheme,
            ) {
                Ok(prepared) => {
                    let mut context = prepared.context;
                    let (raster_width, raster_height) = match prepared.readback.crop {
                        Some(crop) => (crop.size.w.max(1) as u32, crop.size.h.max(1) as u32),
                        None => (prepared.readback.width, prepared.readback.height),
                    };
                    let mapping = tessera_authority::authority::CaptureImageMapping {
                        raster_width,
                        raster_height,
                        physical_origin: prepared
                            .readback
                            .crop
                            .map_or(tessera_primitives::Point { x: 0, y: 0 }, |crop| crop.origin),
                        scale_milli: context.scale_milli,
                        output_transform: 0,
                    };
                    let scene = self.server.interaction_domain_directed_scene_snapshot(
                        request.interaction_domain,
                        Some(mapping),
                    );
                    let view_cursor = self.live.actor_view_cursor(
                        request.actor.principal.as_ref(),
                        request.interaction_domain,
                    );
                    match self.interaction_domains.observations.issue_with_scene(
                        request.actor,
                        context.observation_snapshot.clone(),
                        Some(scene),
                        view_cursor,
                        request.max_observations,
                    ) {
                        Ok(observation) => {
                            context.observation = Some(observation);
                            self.interaction_domains.pending_interaction_domain_capture =
                                Some(PendingInteractionDomainCapture {
                                    readback: prepared.readback,
                                    context,
                                    reply: request.reply,
                                });
                        }
                        Err(reason) => {
                            self.capture.capture_worker.release();
                            let _ = request.reply.send(Err(reason));
                        }
                    }
                }
                Err(reason) => {
                    self.capture.capture_worker.release();
                    let _ = request.reply.send(Err(reason));
                }
            }
        }

        for index in 0.. {
            let Some(request) = self.ingress.window_capture_rx.take(index) else {
                break;
            };
            if std::time::Instant::now() >= request.deadline {
                let _ = request
                    .reply
                    .send(Err("capture expired before scheduling".into()));
                continue;
            }
            if self.server.session_locked() || !self.host.is_active() {
                let _ = request
                    .reply
                    .send(Err("session is locked or inactive".into()));
                continue;
            }
            if !self.capture.capture_worker.reserve() {
                let _ = request
                    .reply
                    .send(Err("another capture is still being processed".into()));
                continue;
            }
            match begin_window_capture(
                self.device,
                self.renderer,
                self.server,
                request.window,
                self.capture.capture_worker.security_generation(),
                self.shell.design().scheme,
            ) {
                Ok(prepared) => {
                    self.capture.pending_window_capture = Some(PendingWindowCapture {
                        surface: prepared.surface,
                        readback: prepared.readback,
                        context: prepared.context,
                        reply: request.reply,
                    });
                }
                Err(reason) => {
                    self.capture.capture_worker.release();
                    let _ = request.reply.send(Err(reason));
                }
            }
        }
    }
}
