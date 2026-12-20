use super::*;
use tessera_authority::interaction_domain::InteractionDomainId;
use tessera_desktop::window::WindowId;
use tessera_primitives::geometry::Rect;
use tessera_protocol::schema::{StreamCursorMode, StreamTarget};

pub(super) fn flight_recorder_start<H: Handler>(
    ctx: &DispatchCtx<'_, H>,
    facets: u32,
    duration_ms: u32,
    trigger: Option<tessera_telemetry::FlightTrigger>,
) -> Response {
    let scope = ctx.live_scope.resolve(ctx.handler);
    if ctx.granted.query
        && scope
            .as_ref()
            .is_some_and(|scope| scope.permits_observation(ActorCapability::ObserveSystem))
    {
        match ctx
            .handler
            .flight_recorder_start(facets, duration_ms, trigger)
        {
            Ok(lease) => Response::FlightRecorderLease { lease },
            Err(message) => Response::Error { message },
        }
    } else {
        Response::Error {
            message: "FlightRecorderStart requires the query capability".into(),
        }
    }
}

pub(super) fn flight_recorder_snapshot<H: Handler>(
    ctx: &DispatchCtx<'_, H>,
    lease_id: u64,
    stop: bool,
    metadata_only: bool,
) -> Response {
    let scope = ctx.live_scope.resolve(ctx.handler);
    if ctx.granted.query
        && scope
            .as_ref()
            .is_some_and(|scope| scope.permits_observation(ActorCapability::ObserveSystem))
    {
        match ctx
            .handler
            .flight_recorder_snapshot(lease_id, stop, metadata_only)
        {
            Ok(snapshot) => Response::FlightRecorderData { snapshot },
            Err(message) => Response::Error { message },
        }
    } else {
        Response::Error {
            message: "FlightRecorderSnapshot requires the query capability".into(),
        }
    }
}

pub(super) fn flight_recorder_stop<H: Handler>(
    ctx: &DispatchCtx<'_, H>,
    lease_id: u64,
) -> Response {
    let scope = ctx.live_scope.resolve(ctx.handler);
    if ctx.granted.query
        && scope
            .as_ref()
            .is_some_and(|scope| scope.permits_observation(ActorCapability::ObserveSystem))
    {
        let _ = ctx.handler.flight_recorder_stop(lease_id);
        Response::Ok
    } else {
        Response::Error {
            message: "FlightRecorderStop requires the query capability".into(),
        }
    }
}

pub(super) fn subscribe<H: Handler>(ctx: &mut DispatchCtx<'_, H>) -> Response {
    let scope = ctx.live_scope.resolve(ctx.handler);
    if !(ctx.granted.query
        && scope
            .as_ref()
            .is_some_and(super::scope_permits_any_coarse_event))
    {
        Response::Error {
            message: "Subscribe requires the query capability".into(),
        }
    } else {
        if ctx.sub_id.is_none() {
            let id = ctx.next_sub.fetch_add(1, Ordering::Relaxed);
            ctx.subs.lock().unwrap_or_else(|e| e.into_inner()).insert(
                id,
                SubscriptionLane {
                    tx: ctx.tx.clone(),
                    shutdown: Some(Arc::clone(ctx.shutdown)),
                    // Every subscribed lane is filtered per event
                    // against its live scope (ADR-0125, ADR-0304).
                    filter: Some(ctx.live_scope.clone()),
                    topics: None,
                    version: ctx.client_version,
                },
            );
            ctx.sub_id = Some(id);
        }
        Response::Subscribed
    }
}

pub(super) fn subscribe_journal<H: Handler>(
    ctx: &mut DispatchCtx<'_, H>,
    topics: Option<Vec<tessera_protocol::journal::EventTopic>>,
) -> Response {
    let scope = ctx.live_scope.resolve(ctx.handler);
    if !(ctx.granted.query
        && scope
            .as_ref()
            .is_some_and(|scope| scope.permits_observation(ActorCapability::ObserveJournal)))
    {
        Response::Error {
            message: "SubscribeJournal requires the query capability".into(),
        }
    } else {
        let mut map = ctx.journal_subs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(id) = ctx.journal_sub_id {
            if let Some(lane) = map.get_mut(&id) {
                lane.topics = topics;
            }
        } else {
            let id = ctx.next_sub.fetch_add(1, Ordering::Relaxed);
            map.insert(
                id,
                SubscriptionLane {
                    tx: ctx.tx.clone(),
                    shutdown: Some(Arc::clone(ctx.shutdown)),
                    // Journal entries pass through the same subject
                    // and scope filter as `GetJournal` for every
                    // lane (ADR-0125, ADR-0304).
                    filter: Some(ctx.live_scope.clone()),
                    topics,
                    version: ctx.client_version,
                },
            );
            ctx.journal_sub_id = Some(id);
        }
        Response::Subscribed
    }
}

pub(super) fn publish_event<H: Handler>(
    ctx: &DispatchCtx<'_, H>,
    state: &RequestCtx<'_>,
    topic: tessera_protocol::journal::EventTopic,
    source: String,
    kind: String,
    correlation_id: Option<u64>,
    detail: Option<serde_json::Value>,
) -> Response {
    const MAX_EVENT_DETAIL_BYTES: usize = 16 * 1024;
    let scope = ctx.live_scope.resolve(ctx.handler);
    let detail_too_large = detail.as_ref().is_some_and(|value| {
        serde_json::to_vec(value)
            .map(|bytes| bytes.len() > MAX_EVENT_DETAIL_BYTES)
            .unwrap_or(true)
    });
    if !ctx.granted.control {
        Response::Error {
            message: "PublishEvent requires the control capability".into(),
        }
    } else if !state.lease_alive {
        Response::Error {
            message: "privileged capability lease expired".into(),
        }
    } else if scope.is_none() {
        Response::Error {
            message: "PublishEvent refused: connection scope is no longer valid".into(),
        }
    } else if !bounded_identifier_text(&source, 128) || !bounded_identifier_text(&kind, 128) {
        Response::Error {
            message: "PublishEvent source and kind must be non-empty identifiers (<= 128 bytes)"
                .into(),
        }
    } else if detail_too_large {
        Response::Error {
            message: format!("PublishEvent detail exceeds {MAX_EVENT_DETAIL_BYTES} bytes"),
        }
    } else {
        match ctx.handler.publish_event(
            ctx.conn_id,
            ctx.principal.as_deref(),
            topic,
            source,
            kind,
            correlation_id,
            detail,
        ) {
            Ok(seq) => Response::EventPublished { seq },
            Err(message) => Response::Error { message },
        }
    }
}

pub(super) fn capture_output<H: Handler>(
    ctx: &DispatchCtx<'_, H>,
    state: &RequestCtx<'_>,
    region: Option<Rect>,
) -> DispatchFlow {
    // Component capture and temporary desktop control use distinct grants.
    let desktop_generation = if ctx.negotiated_version >= tessera_protocol::DESKTOP_CONTROL_VERSION
        && ctx.granted.input
        && state
            .policy_scope
            .as_ref()
            .is_some_and(|s| ctx.live_scope.desktop_permitted(s))
    {
        ctx.principal
            .as_deref()
            .and_then(|subject| ctx.handler.desktop_generation(ctx.conn_id, subject))
    } else {
        None
    };
    let op_allowed = ctx
        .live_scope
        .output_authorized(ctx.handler, desktop_generation);
    let response = if !ctx.granted.control {
        Response::Error {
            message: "CaptureOutput requires the control capability".into(),
        }
    } else if !state.lease_alive {
        Response::Error {
            message: "privileged capability lease expired".into(),
        }
    } else if !op_allowed {
        Response::Error {
            message: "out of scope".into(),
        }
    } else {
        match ctx.handler.capture_output(region) {
            Ok(payload) => {
                let scope_still_allows = ctx
                    .live_scope
                    .output_authorized(ctx.handler, desktop_generation);
                if !scope_still_allows {
                    Response::Error {
                        message: "out of scope before capture delivery".into(),
                    }
                } else if let Some((_, lease_deadline)) = ctx.active_lease.as_ref() {
                    let lease_deadline = *lease_deadline;
                    if std::time::Instant::now() >= lease_deadline {
                        Response::Error {
                            message: "privileged capability lease expired".into(),
                        }
                    } else {
                        if ctx
                            .tx
                            .send(Outbound::CaptureOutput {
                                desktop_generation,
                                payload,
                                lease_deadline,
                                scope: ctx.live_scope.clone(),
                            })
                            .is_err()
                        {
                            return DispatchFlow::Close;
                        }
                        return DispatchFlow::Sent;
                    }
                } else {
                    Response::Error {
                        message: "privileged capability lease expired".into(),
                    }
                }
            }
            Err(message) => Response::Error { message },
        }
    };
    audit_capability_response(
        ctx.handler,
        &ctx.live_scope,
        ActorCapability::CaptureOutput,
        tessera_protocol::journal::CapabilityUseAction::Capture,
        &response,
    );
    DispatchFlow::Respond(response)
}

pub(super) fn capture_interaction_domain<H: Handler>(
    ctx: &mut DispatchCtx<'_, H>,
    state: &RequestCtx<'_>,
    interaction_domain: InteractionDomainId,
    region: Option<Rect>,
) -> DispatchFlow {
    if ctx.negotiated_version < tessera_protocol::COMPUTER_USE_MIN_PROTOCOL_VERSION {
        let _ = (interaction_domain, region);
        return DispatchFlow::Respond(Response::Error {
            message: format!(
                "unsupported computer-use contract: negotiated protocol v{}, require v{}",
                ctx.negotiated_version,
                tessera_protocol::COMPUTER_USE_MIN_PROTOCOL_VERSION
            ),
        });
    }
    let current_scope = ctx.live_scope.resolve(ctx.handler);
    let authorized = current_scope.filter(|scope| {
        ctx.granted.interaction_domain
            && state.lease_alive
            && ctx.authorize(scope.decide_interaction_domain_capture(interaction_domain))
    });
    let response = if !ctx.granted.interaction_domain {
        Response::Error {
            message: "CaptureInteractionDomain requires the interaction_domain capability".into(),
        }
    } else if !state.lease_alive {
        Response::Error {
            message: "privileged capability lease expired".into(),
        }
    } else if let Some(authorized) = authorized {
        match ctx
            .handler
            .authorize_agent_interaction_domain_capture(
                ctx.principal.as_deref(),
                interaction_domain,
            )
            .and_then(|()| {
                ctx.handler.capture_interaction_domain(
                    ctx.conn_id,
                    ctx.principal.as_deref(),
                    interaction_domain,
                    region,
                )
            }) {
            Ok(payload) if payload.capture.interaction_domain == interaction_domain => {
                if let Some((_, lease_deadline)) = ctx.active_lease.as_ref() {
                    let lease_deadline = *lease_deadline;
                    if ctx
                        .tx
                        .send(Outbound::CaptureInteractionDomain {
                            payload,
                            lease_deadline,
                            scope: ctx.live_scope.clone(),
                            authorized,
                        })
                        .is_err()
                    {
                        return DispatchFlow::Close;
                    } else {
                        return DispatchFlow::Sent;
                    }
                } else {
                    ctx.handler.discard_observation(
                        ctx.conn_id,
                        ctx.principal.as_deref(),
                        &payload.capture.observation.token,
                    );
                    Response::Error {
                        message: "privileged capability lease expired".into(),
                    }
                }
            }
            Ok(payload) => {
                ctx.handler.discard_observation(
                    ctx.conn_id,
                    ctx.principal.as_deref(),
                    &payload.capture.observation.token,
                );
                Response::Error {
                    message: "capture handler returned a different InteractionDomain".into(),
                }
            }
            Err(message) => Response::Error { message },
        }
    } else {
        Response::Error {
            message: "out of scope".into(),
        }
    };
    audit_capability_response(
        ctx.handler,
        &ctx.live_scope,
        ActorCapability::CaptureInteractionDomain,
        tessera_protocol::journal::CapabilityUseAction::Capture,
        &response,
    );
    DispatchFlow::Respond(response)
}

pub(super) fn capture_window<H: Handler>(
    ctx: &DispatchCtx<'_, H>,
    state: &RequestCtx<'_>,
    window: WindowId,
) -> DispatchFlow {
    // Per-window pixel capture is fail-closed like CaptureOutput:
    // `control` plus an explicit CaptureWindow scope decision for
    // this exact window — never inherited through None-means-all.
    let current_scope = ctx.live_scope.resolve(ctx.handler);
    // A takeover principal must not read the physical desktop one
    // window at a time after the user has paused screen access.
    let takeover = current_scope
        .as_ref()
        .is_some_and(|scope| scope.asks(ActorCapability::ControlDesktop));
    let current_generation = || {
        ctx.principal
            .as_deref()
            .and_then(|p| ctx.handler.desktop_generation(ctx.conn_id, p))
    };
    let mut desktop_generation = None;
    let decision = current_scope
        .as_ref()
        .map_or(AuthorizationDecision::Deny, |scope| {
            scope.decide_window_capture(window)
        });
    let via_grant = matches!(decision, AuthorizationDecision::Ask(_));
    let response = if !ctx.granted.control {
        Response::Error {
            message: "CaptureWindow requires the control capability".into(),
        }
    } else if !state.lease_alive {
        Response::Error {
            message: "privileged capability lease expired".into(),
        }
    } else if takeover && current_generation().is_none() {
        Response::Error {
            message: "desktop capture requires active control".into(),
        }
    } else if !ctx.authorize(decision)
        || (takeover && {
            // A first-use prompt can explicitly resume control.
            // Bind the generation after consent and before reading pixels.
            desktop_generation = current_generation();
            desktop_generation.is_none()
                || !ctx
                    .live_scope
                    .output_authorized(ctx.handler, desktop_generation)
        })
    {
        Response::Error {
            message: "out of scope".into(),
        }
    } else {
        match ctx
            .handler
            .capture_window(ctx.conn_id, ctx.principal.as_deref(), window)
        {
            Ok(payload) if payload.capture.window == window => {
                if let Some((_, lease_deadline)) = ctx.active_lease.as_ref() {
                    let lease_deadline = *lease_deadline;
                    if std::time::Instant::now() >= lease_deadline {
                        Response::Error {
                            message: "privileged capability lease expired".into(),
                        }
                    } else if ctx
                        .tx
                        .send(Outbound::CaptureWindow {
                            desktop_generation,
                            payload,
                            lease_deadline,
                            scope: ctx.live_scope.clone(),
                            via_grant,
                        })
                        .is_err()
                    {
                        return DispatchFlow::Close;
                    } else {
                        return DispatchFlow::Sent;
                    }
                } else {
                    Response::Error {
                        message: "privileged capability lease expired".into(),
                    }
                }
            }
            Ok(payload) => Response::Error {
                message: format!(
                    "capture handler returned window {} for requested window {}",
                    payload.capture.window.0, window.0
                ),
            },
            Err(message) => Response::Error { message },
        }
    };
    audit_capability_response(
        ctx.handler,
        &ctx.live_scope,
        ActorCapability::CaptureWindow,
        tessera_protocol::journal::CapabilityUseAction::Capture,
        &response,
    );
    DispatchFlow::Respond(response)
}

pub(super) fn stream_output_start<H: Handler>(
    ctx: &DispatchCtx<'_, H>,
    state: &mut RequestCtx<'_>,
    max_fps: Option<u32>,
    target: StreamTarget,
    dmabuf: Option<bool>,
    cursor: Option<StreamCursorMode>,
) -> Response {
    // Fail-closed exactly like CaptureOutput: `control`, a live
    // lease, and an explicit StreamOutput op in the granted
    // scope — never inherited through None-means-all (ADR-0052).
    let current_scope = ctx.live_scope.resolve(ctx.handler);
    let op_allowed = current_scope
        .as_ref()
        .is_some_and(|scope| scope_permits_stream(ctx.handler, scope, &target));
    let response = if !ctx.granted.control {
        Response::Error {
            message: "StreamOutputStart requires the control capability".into(),
        }
    } else if !state.lease_alive {
        Response::Error {
            message: "privileged capability lease expired".into(),
        }
    } else if !op_allowed {
        Response::Error {
            message: "out of scope".into(),
        }
    } else if !ctx.handler.capture_security_active() {
        Response::Error {
            message: "session is locked or inactive".into(),
        }
    } else {
        // The zero-copy transport requires an explicit opt-in at
        // protocol 25 or later: a client that did not opt in must
        // never receive a dmabuf announcement, or its framing
        // desynchronizes.
        let allow_dmabuf = dmabuf == Some(true) && ctx.client_version >= 25;
        let cursor = cursor.unwrap_or_default();
        match ctx.handler.stream_output_start(
            ctx.conn_id,
            max_fps,
            target.clone(),
            allow_dmabuf,
            cursor,
        ) {
            Ok(info) => {
                ctx.streams
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(
                        info.stream_id,
                        StreamLane {
                            conn_id: ctx.conn_id,
                            tx: ctx.tx.clone(),
                            scope: ctx.live_scope.clone(),
                            target,
                            version: ctx.client_version,
                            lease_deadline: Arc::clone(&ctx.lease_deadline_shared),
                            queued: Arc::new(AtomicU32::new(0)),
                        },
                    );
                match info.slots {
                    Some(table) => {
                        let slots = table.fds.len() as u32;
                        let slot_stride = table.stride;
                        let slot_bytes = table.byte_len;
                        *state.stream_start_table = Some(table);
                        Response::StreamOutputStarted {
                            stream_id: info.stream_id,
                            width: info.width,
                            height: info.height,
                            format: info.format,
                            slots: Some(slots),
                            slot_stride: Some(slot_stride),
                            slot_bytes: Some(slot_bytes),
                        }
                    }
                    None => Response::StreamOutputStarted {
                        stream_id: info.stream_id,
                        width: info.width,
                        height: info.height,
                        format: info.format,
                        slots: None,
                        slot_stride: None,
                        slot_bytes: None,
                    },
                }
            }
            Err(message) => Response::Error { message },
        }
    };
    audit_capability_response(
        ctx.handler,
        &ctx.live_scope,
        ActorCapability::StreamOutput,
        tessera_protocol::journal::CapabilityUseAction::Start,
        &response,
    );
    response
}

pub(super) fn stream_buffer_release<H: Handler>(
    ctx: &DispatchCtx<'_, H>,
    stream_id: u64,
    slot: u32,
) -> Response {
    // A connection may release slots only of a stream it owns
    // (same ownership rule as StreamOutputStop). Releases arrive
    // per consumed frame, so they are deliberately not journaled.
    let owned = ctx
        .streams
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&stream_id)
        .is_some_and(|lane| lane.conn_id == ctx.conn_id);
    if owned {
        ctx.handler.stream_buffer_release(stream_id, slot);
        Response::StreamBufferReleased { stream_id, slot }
    } else {
        Response::Error {
            message: format!("unknown stream {stream_id}"),
        }
    }
}

pub(super) fn stream_output_stop<H: Handler>(ctx: &DispatchCtx<'_, H>, stream_id: u64) -> Response {
    // A connection may stop only a stream it owns.
    let owned = ctx
        .streams
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&stream_id)
        .is_some_and(|lane| lane.conn_id == ctx.conn_id);
    let response = if owned {
        ctx.streams
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&stream_id);
        ctx.handler.stream_output_stop(stream_id);
        Response::StreamOutputStopped { stream_id }
    } else {
        Response::Error {
            message: format!("unknown stream {stream_id}"),
        }
    };
    audit_capability_response(
        ctx.handler,
        &ctx.live_scope,
        ActorCapability::StreamOutput,
        tessera_protocol::journal::CapabilityUseAction::Stop,
        &response,
    );
    response
}

fn authorize_stream_change<H: Handler>(
    ctx: &DispatchCtx<'_, H>,
    state: &RequestCtx<'_>,
    stream_id: u64,
) -> Result<(), String> {
    let target = {
        let guard = ctx.streams.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .get(&stream_id)
            .filter(|lane| lane.conn_id == ctx.conn_id)
            .map(|lane| lane.target.clone())
    };
    let current_scope = ctx.live_scope.resolve(ctx.handler);
    let op_allowed = target.as_ref().is_some_and(|target| {
        current_scope
            .as_ref()
            .is_some_and(|scope| scope_permits_stream(ctx.handler, scope, target))
    });
    if !ctx.granted.control {
        Err("stream changes require the control capability".into())
    } else if !state.lease_alive {
        Err("privileged capability lease expired".into())
    } else if target.is_none() {
        Err(format!("unknown stream {stream_id}"))
    } else if !op_allowed {
        Err("out of scope".into())
    } else if !ctx.handler.capture_security_active() {
        Err("session is locked or inactive".into())
    } else {
        Ok(())
    }
}

pub(super) fn stream_output_pace<H: Handler>(
    ctx: &DispatchCtx<'_, H>,
    state: &RequestCtx<'_>,
    stream_id: u64,
    max_fps: u32,
) -> Response {
    let result = authorize_stream_change(ctx, state, stream_id).and_then(|()| {
        if ctx.client_version < 49 || max_fps > 240 {
            return Err("stream pacing requires protocol 49 and 0..=240 fps".into());
        }
        ctx.handler
            .stream_output_pace(ctx.conn_id, stream_id, max_fps)
    });
    match result {
        Ok(()) => Response::Ok,
        Err(message) => Response::Error { message },
    }
}

pub(super) fn stream_output_renegotiate<H: Handler>(
    ctx: &DispatchCtx<'_, H>,
    state: &mut RequestCtx<'_>,
    stream_id: u64,
    max_fps: Option<u32>,
    dmabuf: Option<bool>,
) -> Response {
    let response = if let Err(message) = authorize_stream_change(ctx, state, stream_id) {
        Response::Error { message }
    } else {
        let allow_dmabuf = dmabuf == Some(true) && ctx.client_version >= 25;
        match ctx
            .handler
            .stream_output_renegotiate(ctx.conn_id, stream_id, max_fps, allow_dmabuf)
        {
            Ok(info) => {
                if let Some(lane) = ctx
                    .streams
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get_mut(&stream_id)
                {
                    lane.queued.store(0, Ordering::Release);
                }
                match info.slots {
                    Some(table) => {
                        let slots = table.fds.len() as u32;
                        let slot_stride = table.stride;
                        let slot_bytes = table.byte_len;
                        *state.stream_start_table = Some(table);
                        Response::StreamOutputStarted {
                            stream_id: info.stream_id,
                            width: info.width,
                            height: info.height,
                            format: info.format,
                            slots: Some(slots),
                            slot_stride: Some(slot_stride),
                            slot_bytes: Some(slot_bytes),
                        }
                    }
                    None => Response::StreamOutputStarted {
                        stream_id: info.stream_id,
                        width: info.width,
                        height: info.height,
                        format: info.format,
                        slots: None,
                        slot_stride: None,
                        slot_bytes: None,
                    },
                }
            }
            Err(message) => Response::Error { message },
        }
    };
    audit_capability_response(
        ctx.handler,
        &ctx.live_scope,
        ActorCapability::StreamOutput,
        tessera_protocol::journal::CapabilityUseAction::Start,
        &response,
    );
    response
}
