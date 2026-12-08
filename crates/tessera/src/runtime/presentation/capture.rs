use super::*;

pub(super) struct FrameCapture {
    pub(super) crop: Option<tessera_primitives::Rect>,
    pub(super) target: CaptureTarget,
    /// Cursor state sampled when a saved screenshot was requested, or a
    /// theme-cursor state for stream readbacks serving embedded-mode
    /// streams (ADR-0127). Output one-shots and picker readbacks
    /// deliberately leave this empty.
    pub(super) cursor: Option<CaptureCursorState>,
}

impl CompositorRuntime<'_> {
    /// Drain one-shot and stream capture requests and bind at most one
    /// readback to the upcoming presentation frame. Runs before the
    /// render/skip decision so a bound capture always forces presentation.
    /// The readback copy is recorded after every scene and cursor draw, so it
    /// captures exactly the pixels submitted rather than a later re-render of
    /// mutable state.
    pub(super) fn prepare_frame_capture(
        &mut self,
        session_locked: bool,
        pending_screenshots: &mut Vec<PendingScreenshot>,
    ) -> Option<FrameCapture> {
        let mut frame_capture = None;
        for index in 0.. {
            let Some(req) = self.ingress.capture_rx.take(index) else {
                break;
            };
            if std::time::Instant::now() >= req.deadline {
                let _ = req
                    .reply
                    .send(Err("capture expired before scheduling".into()));
                continue;
            }
            if session_locked || !self.host.is_active() {
                let _ = req
                    .reply
                    .send(Err("session is locked or inactive".to_owned()));
            } else if !self.capture.capture_worker.reserve() {
                let _ = req
                    .reply
                    .send(Err("another capture is still being processed".to_owned()));
            } else {
                frame_capture = Some(FrameCapture {
                    crop: req.region,
                    target: CaptureTarget::Reply { reply: req.reply },
                    cursor: None,
                });
            }
        }
        for request in pending_screenshots.drain(..) {
            let PendingScreenshot {
                command: cmd,
                ts_mono_ms: ts,
                origin,
                cursor,
            } = request;
            let tessera_protocol::Command::Screenshot { path, region } = &cmd else {
                continue;
            };
            if session_locked || !self.host.is_active() {
                journal_effect_and_broadcast(
                    &self.journal,
                    &self.ipc,
                    ts,
                    origin,
                    cmd,
                    tessera_protocol::Effect::Refused {
                        reason: "session is locked or inactive".into(),
                    },
                );
            } else if !self.capture.capture_worker.reserve() {
                journal_effect_and_broadcast(
                    &self.journal,
                    &self.ipc,
                    ts,
                    origin,
                    cmd,
                    tessera_protocol::Effect::Refused {
                        reason: "another capture is still being processed".into(),
                    },
                );
            } else {
                frame_capture = Some(FrameCapture {
                    crop: *region,
                    target: CaptureTarget::Screenshot {
                        path: path.clone(),
                        command: cmd,
                        ts_mono_ms: ts,
                        origin,
                    },
                    cursor: Some(cursor),
                });
            }
        }
        // Stream fan-out (ADR-0052, pacing per ADR-0130): a stream readback
        // bound here FORCES this frame to present. A SHM output stream is
        // binding-worthy at its negotiated max-fps cadence — its first
        // frame, or one full frame interval without one — so an active
        // stream drives presentation even on a static screen. One-shots
        // keep priority; a locked or inactive session simply produces no
        // stream frames (the stream survives). Due dmabuf streams bind no
        // readback: their forced present is driven separately and their
        // frame is copied on the GPU (IPC protocol 25). When any live SHM
        // output stream negotiated the embedded cursor mode, the binding
        // attaches a cursor snapshot so the worker produces a composited
        // twin of the frame next to the pristine one (ADR-0127).
        if frame_capture.is_none()
            && self.capture.pending_capture.is_none()
            && !self.capture.stream_job_in_flight
            && !session_locked
            && self.host.is_active()
            && !self.capture.capture_worker.is_busy()
            && self
                .capture
                .streams
                .forcing_due_shm(std::time::Instant::now())
        {
            frame_capture = Some(FrameCapture {
                crop: None,
                target: CaptureTarget::Stream,
                cursor: self.stream_shm_cursor_state(),
            });
        }
        frame_capture
    }
}
