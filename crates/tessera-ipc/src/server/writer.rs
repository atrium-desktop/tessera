use std::os::fd::AsRawFd;

use super::*;

pub(super) fn write_output_capture<H: Handler>(
    stream: &mut UnixStream,
    desktop_generation: Option<u64>,
    payload: CaptureOutputPayload,
    lease_deadline: std::time::Instant,
    handler: &H,
    scope: &LiveScopeBinding,
) -> io::Result<()> {
    match crate::blob::SealedBlob::new(&payload.png) {
        Ok(_blob) if std::time::Instant::now() >= lease_deadline => {
            audit_capability_effect(
                handler,
                scope,
                ActorCapability::CaptureOutput,
                tessera_protocol::journal::CapabilityUseAction::Capture,
                tessera_protocol::journal::Effect::Refused {
                    reason: "capture delivery refused".into(),
                },
            );
            write_msg(
                stream,
                &Response::Error {
                    message: "privileged capability lease expired before capture delivery".into(),
                },
            )
        }
        Ok(_blob)
            if !handler.capture_security_active()
                || !scope.output_authorized(handler, desktop_generation) =>
        {
            audit_capability_effect(
                handler,
                scope,
                ActorCapability::CaptureOutput,
                tessera_protocol::journal::CapabilityUseAction::Capture,
                tessera_protocol::journal::Effect::Refused {
                    reason: "capture delivery refused".into(),
                },
            );
            write_msg(
                stream,
                &Response::Error {
                    message: "capture authorization changed before final delivery".into(),
                },
            )
        }
        Ok(blob) => {
            audit_capability_effect(
                handler,
                scope,
                ActorCapability::CaptureOutput,
                tessera_protocol::journal::CapabilityUseAction::Capture,
                tessera_protocol::journal::Effect::Applied,
            );
            write_msg(
                stream,
                &Response::CaptureOutput {
                    width: payload.width,
                    height: payload.height,
                    png_bytes: blob.len(),
                },
            )?;
            blob.send(stream)
        }
        Err(error) => {
            audit_capability_effect(
                handler,
                scope,
                ActorCapability::CaptureOutput,
                tessera_protocol::journal::CapabilityUseAction::Capture,
                tessera_protocol::journal::Effect::Refused {
                    reason: "capture delivery refused".into(),
                },
            );
            write_msg(
                stream,
                &Response::Error {
                    message: format!("prepare output capture transfer: {error}"),
                },
            )
        }
    }
}

impl LiveScopeBinding {
    // Grant prompts only occur at admission. A one-shot grant leaves no
    // stored decision. Revocation also interrupts the view before a regrant.
    fn still_allowed(
        &self,
        handler: &impl Handler,
        before: AuthorizationDecision,
        now: AuthorizationDecision,
    ) -> bool {
        match (before, now) {
            (
                AuthorizationDecision::Permit | AuthorizationDecision::Ask(_),
                AuthorizationDecision::Permit,
            ) => true,
            (AuthorizationDecision::Ask(op), AuthorizationDecision::Ask(current))
                if current == op =>
            {
                self.principal
                    .as_deref()
                    .is_some_and(|p| handler.grant_for(p, op) != Some(false))
            }
            _ => false,
        }
    }

    pub(super) fn desktop_observation_response(
        &self,
        handler: &impl Handler,
        report: tessera_protocol::DesktopReport,
        generation: u64,
        deadline: std::time::Instant,
    ) -> Response {
        let response = if std::time::Instant::now() < deadline
            && self.output_authorized(handler, Some(generation))
        {
            Response::DesktopControl { report }
        } else {
            Response::Error {
                message: "desktop authorization changed before observation delivery".into(),
            }
        };
        audit_capability_response(
            handler,
            self,
            ActorCapability::ControlDesktop,
            tessera_protocol::CapabilityUseAction::Observe,
            &response,
        );
        response
    }

    fn can_deliver_observation(
        &self,
        handler: &impl Handler,
        authorized: &Scope,
        observation: &InteractionDomainObservation,
        capability: ActorCapability,
        placements: &[tessera_authority::interaction_domain::InteractionDomainWindowPlacement],
    ) -> bool {
        let Some(live) = self.resolve(handler) else {
            return false;
        };
        let snapshot = &observation.snapshot;
        let domain = snapshot.interaction_domain;
        let permitted = |id| authorized.permits_window(id) && live.permits_window(id);
        let current = handler.interaction_domains();
        current.revision == snapshot.authority_revision
            && current.interaction_domains.iter().any(|d| {
                d.id == domain
                    && d.state
                        == tessera_authority::interaction_domain::InteractionDomainState::Active
            })
            && snapshot.windows.iter().all(|w| permitted(w.id))
            && placements.iter().all(|p| permitted(p.window))
            && self.still_allowed(
                handler,
                authorized.decide_interaction_domain_capability(domain, capability),
                live.decide_interaction_domain_capability(domain, capability),
            )
            && self.can_deliver_view(handler, domain, &observation.view_cursor)
    }

    pub(super) fn observation_response(
        &self,
        handler: &impl Handler,
        authorized: &Scope,
        observation: InteractionDomainObservation,
    ) -> Response {
        let capability = ActorCapability::ObserveInteractionDomain;
        let response =
            if self.can_deliver_observation(handler, authorized, &observation, capability, &[]) {
                Response::InteractionDomainObserved { observation }
            } else {
                handler.discard_observation(
                    self.connection_id,
                    self.principal.as_deref(),
                    &observation.token,
                );
                Response::Error {
                    message:
                        "Interaction Domain observation authorization changed before final delivery"
                            .into(),
                }
            };
        audit_capability_response(
            handler,
            self,
            capability,
            tessera_protocol::journal::CapabilityUseAction::Observe,
            &response,
        );
        response
    }

    fn can_deliver_view(
        &self,
        handler: &impl Handler,
        domain: tessera_authority::interaction_domain::InteractionDomainId,
        cursor: &str,
    ) -> bool {
        handler.capture_security_active()
            && handler.authorize_actor_session(self.session).is_ok()
            && handler
                .authorize_agent_interaction_domain_capture(self.principal.as_deref(), domain)
                .is_ok()
            && handler.actor_view_current(self.principal.as_ref(), domain, cursor)
    }
}

pub(super) fn write_interaction_domain_capture<H: Handler>(
    stream: &mut UnixStream,
    mut payload: CaptureInteractionDomainPayload,
    lease_deadline: std::time::Instant,
    handler: &H,
    scope: &LiveScopeBinding,
    authorized: &Scope,
) -> io::Result<()> {
    let capture = &payload.capture;
    let blob = crate::blob::SealedBlob::new(&payload.png);
    let message = if std::time::Instant::now() >= lease_deadline {
        "privileged capability lease expired before Interaction Domain capture delivery".to_owned()
    } else if capture.interaction_domain != capture.observation.snapshot.interaction_domain
        || capture.revision != capture.observation.snapshot.authority_revision
        || !scope.can_deliver_observation(
            handler,
            authorized,
            &capture.observation,
            ActorCapability::CaptureInteractionDomain,
            &capture.placements,
        )
    {
        "Interaction Domain capture authorization changed before final delivery".to_owned()
    } else {
        match blob {
            Ok(blob) => {
                payload.capture.png_bytes = blob.len();
                audit_capability_effect(
                    handler,
                    scope,
                    ActorCapability::CaptureInteractionDomain,
                    tessera_protocol::journal::CapabilityUseAction::Capture,
                    tessera_protocol::journal::Effect::Applied,
                );
                write_msg(
                    stream,
                    &Response::CaptureInteractionDomain {
                        capture: payload.capture,
                    },
                )?;
                return blob.send(stream);
            }
            Err(error) => format!("prepare Interaction Domain capture transfer: {error}"),
        }
    };
    handler.discard_observation(
        scope.connection_id,
        scope.principal.as_deref(),
        &capture.observation.token,
    );
    let response = Response::Error { message };
    audit_capability_response(
        handler,
        scope,
        ActorCapability::CaptureInteractionDomain,
        tessera_protocol::journal::CapabilityUseAction::Capture,
        &response,
    );
    write_msg(stream, &response)
}

pub(super) fn write_window_capture<H: Handler>(
    stream: &mut UnixStream,
    desktop_generation: Option<u64>,
    mut payload: CaptureWindowPayload,
    lease_deadline: std::time::Instant,
    handler: &H,
    scope: &LiveScopeBinding,
    via_grant: bool,
) -> io::Result<()> {
    match crate::blob::SealedBlob::new(&payload.png) {
        Ok(_blob) if std::time::Instant::now() >= lease_deadline => {
            audit_capability_effect(
                handler,
                scope,
                ActorCapability::CaptureWindow,
                tessera_protocol::journal::CapabilityUseAction::Capture,
                tessera_protocol::journal::Effect::Refused {
                    reason: "window capture delivery refused".into(),
                },
            );
            write_msg(
                stream,
                &Response::Error {
                    message: "privileged capability lease expired before window capture delivery"
                        .into(),
                },
            )
        }
        Ok(blob) => {
            let before = if via_grant {
                AuthorizationDecision::Ask(ActorCapability::CaptureWindow)
            } else {
                AuthorizationDecision::Permit
            };
            let authorized = handler.capture_security_active()
                && handler.authorize_actor_session(scope.session).is_ok()
                && scope.resolve(handler).is_some_and(|live| {
                    scope.still_allowed(
                        handler,
                        before,
                        live.decide_window_capture(payload.capture.window),
                    )
                })
                && handler.window_capture_target_exists(payload.capture.window)
                && desktop_generation
                    .is_none_or(|epoch| scope.output_authorized(handler, Some(epoch)));
            if !authorized {
                audit_capability_effect(
                    handler,
                    scope,
                    ActorCapability::CaptureWindow,
                    tessera_protocol::journal::CapabilityUseAction::Capture,
                    tessera_protocol::journal::Effect::Refused {
                        reason: "window capture delivery refused".into(),
                    },
                );
                return write_msg(
                    stream,
                    &Response::Error {
                        message: "window capture authorization changed before final delivery"
                            .into(),
                    },
                );
            }
            payload.capture.png_bytes = blob.len();
            audit_capability_effect(
                handler,
                scope,
                ActorCapability::CaptureWindow,
                tessera_protocol::journal::CapabilityUseAction::Capture,
                tessera_protocol::journal::Effect::Applied,
            );
            write_msg(
                stream,
                &Response::CaptureWindow {
                    capture: payload.capture,
                },
            )?;
            blob.send(stream)
        }
        Err(error) => {
            audit_capability_effect(
                handler,
                scope,
                ActorCapability::CaptureWindow,
                tessera_protocol::journal::CapabilityUseAction::Capture,
                tessera_protocol::journal::Effect::Refused {
                    reason: "window capture delivery refused".into(),
                },
            );
            write_msg(
                stream,
                &Response::Error {
                    message: format!("prepare window capture transfer: {error}"),
                },
            )
        }
    }
}

/// Write one stream frame: the JSON [`Event::StreamFrame`] metadata,
/// followed by its sealed pixel memfd for SHM frames. Live policy is
/// re-checked per frame (ADR-0052): an expired lease or a revoked/narrowed
/// scope ends the stream (`StreamEnded`, lane unregistered, handler
/// notified); an inactive lock/VT gate drops the frame silently and the
/// stream survives. A dmabuf slot frame (protocol 25) references a
/// descriptor the consumer received at start, so only the JSON header —
/// with `slot` set and the slot's byte length — crosses the wire.
#[allow(clippy::too_many_arguments)]
pub(super) fn write_stream_frame<H: Handler>(
    stream: &mut UnixStream,
    payload: StreamFramePayload,
    handler: &H,
    scope: &LiveScopeBinding,
    target: tessera_protocol::schema::StreamTarget,
    lease_deadline: &Mutex<std::time::Instant>,
    streams: &Mutex<HashMap<u64, StreamLane>>,
) -> io::Result<()> {
    let lease_alive =
        std::time::Instant::now() < *lease_deadline.lock().unwrap_or_else(|e| e.into_inner());
    let scope_allows = scope
        .resolve(handler)
        .is_some_and(|scope| scope_permits_stream(handler, &scope, &target));
    if !lease_alive || !scope_allows {
        let reason = if !lease_alive {
            "privileged capability lease expired"
        } else {
            "stream scope was revoked or narrowed"
        };
        let lane = streams
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&payload.stream_id());
        if lane.is_some() {
            handler.stream_output_stop(payload.stream_id());
        }
        audit_capability_effect(
            handler,
            scope,
            ActorCapability::StreamOutput,
            tessera_protocol::journal::CapabilityUseAction::Stop,
            tessera_protocol::journal::Effect::Refused {
                reason: "stream authorization ended".into(),
            },
        );
        return write_msg(
            stream,
            &Event::StreamEnded {
                stream_id: payload.stream_id(),
                reason: reason.to_owned(),
            },
        );
    }
    if !handler.capture_security_active() {
        // Session locked or seat inactive: pause delivery, keep the stream.
        return Ok(());
    }
    match payload {
        StreamFramePayload::Pixels(frame) => {
            let blob = match crate::blob::SealedBlob::new(&frame.pixels) {
                Ok(blob) => blob,
                // A malformed frame (size overflow) is dropped, not fatal.
                Err(_) => return Ok(()),
            };
            write_msg(
                stream,
                &Event::StreamFrame {
                    stream_id: frame.stream_id,
                    sequence: frame.sequence,
                    width: frame.width,
                    height: frame.height,
                    stride: frame.stride,
                    format: frame.format,
                    damage: frame.damage,
                    dropped: frame.dropped,
                    byte_len: blob.len(),
                    slot: None,
                },
            )?;
            blob.send(stream)
        }
        StreamFramePayload::Slot(frame) => write_msg(
            stream,
            &Event::StreamFrame {
                stream_id: frame.stream_id,
                sequence: frame.sequence,
                width: frame.width,
                height: frame.height,
                stride: frame.stride,
                format: frame.format,
                damage: frame.damage,
                dropped: frame.dropped,
                byte_len: frame.byte_len,
                slot: Some(frame.slot),
            },
        ),
    }
}

/// Write a `StreamOutputStarted` reply for a zero-copy dmabuf stream
/// (protocol 25): the JSON response first, then one `0xfd`-marked
/// `SCM_RIGHTS` message per slot in slot order. A failed descriptor send
/// tears down the connection like any other writer error; the client then
/// drops the stream instead of running with a partial slot table.
pub(super) fn write_stream_started(
    stream: &mut UnixStream,
    response: &Response,
    table: &StreamSlotTable,
) -> io::Result<()> {
    write_msg(stream, response)?;
    for fd in &table.fds {
        crate::blob::send_fd(stream, fd.as_raw_fd())?;
    }
    Ok(())
}

/// A wait can sit in the handler and then in the outbound queue. Authorize the
/// precise fact again here, without prompting or broadening the original scope.
#[derive(Debug)]
pub(super) struct ActorWaitDelivery {
    pub(super) binding: LiveScopeBinding,
    pub(super) authorized: Scope,
    pub(super) domain: tessera_authority::interaction_domain::InteractionDomainId,
    pub(super) predicate: tessera_protocol::ActorWaitPredicate,
    pub(super) outcome: tessera_protocol::ActorWaitOutcome,
}

impl ActorWaitDelivery {
    pub(super) fn response(self, handler: &impl Handler) -> Response {
        use tessera_protocol::ActorWaitOutcome;
        let outcome = if self.allowed(handler) {
            self.outcome
        } else {
            ActorWaitOutcome::Cancelled {
                reason: "authorization changed before wait delivery".into(),
            }
        };
        Response::InteractionDomainChangeWaited { outcome }
    }

    fn allowed(&self, handler: &impl Handler) -> bool {
        use tessera_protocol::ActorWaitOutcome;
        let (cursor, fact) = match &self.outcome {
            ActorWaitOutcome::Matched { fact, view_cursor } => (view_cursor, Some(fact)),
            ActorWaitOutcome::Timeout { view_cursor } => (view_cursor, None),
            ActorWaitOutcome::Cancelled { .. } | ActorWaitOutcome::Gap { .. } => return true,
        };
        let Some(live) = self.binding.resolve(handler) else {
            return false;
        };
        let still_allowed = |op| {
            self.binding.still_allowed(
                handler,
                self.authorized
                    .decide_interaction_domain_capability(self.domain, op),
                live.decide_interaction_domain_capability(self.domain, op),
            )
        };
        still_allowed(ActorCapability::ObserveInteractionDomain)
            && (!self.predicate.requires_pixel_grant()
                || still_allowed(ActorCapability::CaptureInteractionDomain))
            && fact.is_none_or(|fact| {
                tessera_authority::authority::fact_matches_predicate(fact, &self.predicate, &|w| {
                    self.authorized.permits_window(w) && live.permits_window(w)
                })
            })
            && self.binding.can_deliver_view(handler, self.domain, cursor)
    }
}
