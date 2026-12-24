use super::*;
use tessera_primitives::completion::{FlipReceipt, FlipState};

type FlipResolver<'a> = dyn FnMut(&str) -> Option<FlipReceipt> + 'a;

impl Server {
    /// Refresh interval in nanoseconds for `wp_presentation_feedback`.
    ///
    /// This must be the period the presentation domain *actually* presents at,
    /// which is the slowest output of the atomic batch
    /// ([`tessera_desktop::output::presentation_domain_period_ns`]) — the same
    /// derivation the compositor's own redraw cadence uses. Reporting the
    /// fastest panel's period instead would advertise a cadence the
    /// compositor cannot honour on a mixed-refresh desktop, so a client would
    /// over-commit and drop frames by construction (Optics ADR-0122,
    /// tessera ADR-0196, `[INV-ARCH-85]`).
    ///
    /// 0 is the protocol's "unknown", the honest answer for a nested backend
    /// that owns no vblank.
    pub(super) fn presentation_refresh_ns(&self) -> u32 {
        tessera_desktop::output::presentation_domain_period_ns(&self.state.physical_outputs)
            .map_or(0, |period| period.min(u64::from(u32::MAX)) as u32)
    }

    /// Refresh period for one output, falling back to the session-wide
    /// slowest period when the connector is unknown or rate-less.
    pub(super) fn presentation_refresh_ns_for(&self, connector: Option<&str>) -> u32 {
        let output = connector
            .and_then(|connector| {
                self.state
                    .physical_outputs
                    .iter()
                    .find(|output| output.connector == connector)
            })
            .or_else(|| self.state.physical_outputs.first());
        output
            .and_then(|output| {
                (output.geometry.mode.refresh_mhz > 0).then(|| {
                    (1_000_000_000_000_u64 / u64::from(output.geometry.mode.refresh_mhz))
                        .min(u64::from(u32::MAX)) as u32
                })
            })
            .unwrap_or_else(|| self.presentation_refresh_ns())
    }

    /// Freeze the sampled commit and output now. Frame callbacks can run
    /// immediately, even if this output's page flip is still outstanding.
    pub(super) fn submit_presentation_feedback(
        &mut self,
        visible: &std::collections::HashSet<tessera_desktop::window::WindowId>,
        occluded: &std::collections::HashSet<tessera_desktop::window::WindowId>,
        presented: PresentedSurfaces<'_>,
        outputs: Option<&[&str]>,
        output_sample: &dyn Fn(&str) -> Option<std::num::NonZeroU64>,
        mut flip: Option<&mut FlipResolver<'_>>,
    ) -> usize {
        if matches!(presented, PresentedSurfaces::Nothing) {
            return 0;
        }
        if !extensions::presentation_feedback_pending(&self.state) {
            return 0;
        }
        // Software outputs share one timestamp across the sampled frame.
        let now_ns = crate::monotonic_ns();
        let seq = self.state.presentation_seq;
        let transition_now_ms = self.now_ms();
        let session_locked = self.state.session_lock_phase.is_active();
        let sampled = presented.enumerated();
        let mut completed = 0usize;
        for &p in &self.state.surfaces {
            if p.is_null() {
                continue;
            }
            let rec = unsafe { &mut *p };
            if rec.presentation_feedback.is_empty()
                || !self.surface_in_presented_outputs(rec, outputs)
            {
                continue;
            }
            let output_visible = unsafe {
                surface_receives_output_frame_callback(
                    p,
                    visible,
                    occluded,
                    session_locked,
                    transition_now_ms,
                )
            };
            if !output_visible {
                continue;
            }
            if let Some((ids, drew_preview_sources)) = sampled
                && !drew_preview_sources
                && !ids.contains(&(rec.resource as usize))
            {
                // The submission did not sample this surface.
                continue;
            }
            let connector = self.presentation_connector(rec);
            let refresh_ns = self.presentation_refresh_ns_for(connector);
            let batch = FeedbackBatch {
                resources: std::mem::take(&mut rec.presentation_feedback),
                connector: connector.map(str::to_owned),
                refresh_ns,
                frame: connector.and_then(output_sample).map_or(0, |id| id.get()),
            };
            if let Some(resolve) = flip.as_deref_mut() {
                if let Some(receipt) = connector.and_then(resolve) {
                    rec.submitted_feedback.push((receipt, batch));
                    self.state.feedback_in_flight = true;
                } else {
                    // A missing receipt cannot certify a physical presentation.
                    unsafe { extensions::discard_feedback(p, batch.resources) };
                }
            } else {
                completed += batch.resources.len();
                self.present_batch(p, batch, now_ns, seq, 0, false);
            }
        }
        if completed > 0 {
            self.state.presentation_seq = seq.wrapping_add(1);
        }
        completed
    }

    /// Consume exact CRTC receipts after backend dispatch, without rechecking
    /// visibility, output placement or the current surface generation.
    pub fn resolve_presentation_feedback(&mut self) {
        if !std::mem::take(&mut self.state.feedback_in_flight) {
            return;
        }
        let mut sent = false;
        for &p in &self.state.surfaces {
            if p.is_null() {
                continue;
            }
            // SAFETY: live surfaces own these requests. Resource destruction
            // unlinks each request before its wl_resource is freed.
            let mut i = 0;
            loop {
                let queue = unsafe { &mut (*p).submitted_feedback };
                if i == queue.len() {
                    break;
                }
                let state = queue[i].0.state();
                if state == FlipState::Pending {
                    self.state.feedback_in_flight = true;
                    i += 1;
                    continue;
                }
                let (_, batch) = queue.remove(i);
                sent = true;
                if let FlipState::Presented(stamp) = state {
                    // wp_presentation_feedback.kind: vsync, hw_clock, hw_completion.
                    let flags = u32::from(stamp.vsync) | (u32::from(stamp.hardware_clock) << 1) | 4;
                    self.present_batch(
                        p,
                        batch,
                        stamp.monotonic_ns,
                        stamp.sequence,
                        flags,
                        stamp.variable_refresh,
                    );
                } else {
                    unsafe { extensions::discard_feedback(p, batch.resources) };
                }
            }
        }
        if sent {
            unsafe { ffi::wl_display_flush_clients(self.state.display) };
        }
    }

    fn present_batch(
        &self,
        p: *mut SurfaceRec,
        batch: FeedbackBatch,
        now_ns: u64,
        seq: u64,
        flags: u32,
        variable_refresh: bool,
    ) {
        let FeedbackBatch {
            resources,
            connector,
            refresh_ns,
            frame,
        } = batch;
        for fb in resources {
            if fb.is_null() {
                continue;
            }
            // SAFETY: the batch was detached from a live surface. Only send
            // output objects bound by the same client for the sampled output.
            unsafe {
                ffi::wl_resource_set_implementation(
                    fb,
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    None,
                );
                let client = ffi::wl_resource_get_client(fb);
                for &output in &self.state.output_resources {
                    if output.is_null() || ffi::wl_resource_get_client(output) != client {
                        continue;
                    }
                    let global = ffi::wl_resource_get_user_data(output) as *mut OutputGlobal;
                    if !global.is_null()
                        && (*global).active
                        && (*global).interaction_domain.is_none()
                        && connector.as_deref() == Some((*global).info.connector.as_str())
                    {
                        ffi::wl_resource_post_event(
                            fb,
                            ffi::WP_PRESENTATION_FEEDBACK_SYNC_OUTPUT,
                            output,
                        );
                    }
                }
                let feedback = ffi::wl_resource_get_id(fb);
                log::trace!(target: "tessera::scanout",
                    "feedback={feedback} sequence={seq} feedback_ns={now_ns} frame={frame} output={connector:?} surface={} shell_panel={}",
                    ffi::wl_resource_get_id((*p).resource), !(*p).shell_panel.is_null());
                if log::log_enabled!(target: crate::app_frame::TARGET, log::Level::Trace) {
                    crate::app_frame::event(
                        p,
                        now_ns,
                        format_args!(
                            "event=feedback feedback={feedback} sequence={seq} output={connector:?} frame={frame} sent_ns={} flags={flags}",
                            crate::monotonic_ns()
                        ),
                    );
                }
                // Version 1 requires unknown refresh while VRR is active.
                let refresh = if variable_refresh && ffi::wl_resource_get_version(fb) < 2 {
                    0
                } else {
                    refresh_ns
                };
                post_presentation_presented(fb, now_ns, refresh, seq, flags);
                ffi::wl_resource_destroy(fb);
            }
        }
    }

    /// Whether any client is waiting for an output-paced frame callback.
    pub fn frame_callbacks_pending(&self) -> bool {
        self.state
            .surfaces
            .iter()
            .copied()
            .any(|p| !p.is_null() && unsafe { !(*p).frame_callbacks.is_empty() })
    }

    /// Whether a surface belongs to one of the explicitly presented outputs.
    /// A surface with no workspace connection (cursor/IME or a transient
    /// compositor-owned surface) is always in scope.
    pub(super) fn surface_in_presented_outputs(
        &self,
        rec: &SurfaceRec,
        outputs: Option<&[&str]>,
    ) -> bool {
        let Some(outputs) = outputs else {
            return true;
        };
        self.presentation_connector(rec)
            .is_none_or(|connector| outputs.contains(&connector))
    }

    fn presentation_connector(&self, rec: &SurfaceRec) -> Option<&str> {
        // Children inherit their toplevel's output. Their own WindowId has no
        // workspace placement and would otherwise fall back to the primary.
        let root = unsafe { surface_root_toplevel(std::ptr::from_ref(rec).cast_mut()).as_ref() };
        human_output_connector_for_window(&self.state, root.unwrap_or(rec).window.id)
    }

    /// Fire pending frame callbacks for surfaces that are actually visible on
    /// the physical output. Covered, minimized, off-workspace and unmapped
    /// surfaces receive only a low-rate compatibility heartbeat.
    ///
    /// This distinction is essential for an occlusion-aware compositor: if a
    /// covered browser keeps receiving callbacks at 120 Hz, a playing video
    /// continues producing buffers and waking the compositor even though none
    /// of those pixels can reach the output. `time_ms` is a millisecond
    /// timestamp from a monotonic clock.
    pub fn send_frame_callbacks(
        &mut self,
        time_ms: u32,
        presented: PresentedSurfaces<'_>,
    ) -> usize {
        self.send_frame_callbacks_on_outputs(time_ms, presented, None)
    }

    /// Fire frame callbacks and presentation feedback only for surfaces on
    /// the outputs this frame actually presented. `None` means the whole
    /// physical desktop (nested/single-output and full-target frames).
    pub fn send_frame_callbacks_on_outputs(
        &mut self,
        time_ms: u32,
        presented: PresentedSurfaces<'_>,
        outputs: Option<&[&str]>,
    ) -> usize {
        self.send_frame_callbacks_with_output_samples(time_ms, presented, outputs, &|_| None, None)
    }

    /// As above, with a diagnostic frame ID for each accepted output-target
    /// submission. Physical outputs require a resolver for the accepted flip.
    pub fn send_frame_callbacks_with_output_samples(
        &mut self,
        time_ms: u32,
        presented: PresentedSurfaces<'_>,
        outputs: Option<&[&str]>,
        output_sample: &dyn Fn(&str) -> Option<std::num::NonZeroU64>,
        flip: Option<&mut FlipResolver<'_>>,
    ) -> usize {
        let visible = self.visible();
        let occluded = self.occluded_window_ids();
        let session_locked = self.state.session_lock_phase.is_active();
        self.submit_presentation_feedback(
            &visible,
            &occluded,
            presented,
            outputs,
            output_sample,
            flip,
        );
        let transition_now_ms = self.now_ms();
        let background_due =
            background_frame_callback_due(time_ms, self.state.last_background_frame_callback_ms);
        let mut sent = 0;
        let mut sent_background = false;
        for &p in &self.state.surfaces {
            if p.is_null() {
                continue;
            }
            let rec = unsafe { &mut *p };
            if !rec.mapped || !self.surface_in_presented_outputs(rec, outputs) {
                continue;
            }
            let physically_visible = unsafe {
                surface_receives_output_frame_callback(
                    p,
                    &visible,
                    &occluded,
                    session_locked,
                    transition_now_ms,
                )
            };
            if !physically_visible && !background_due {
                continue;
            }
            let before = sent;
            let pending_cb = std::mem::take(&mut rec.frame_callbacks);
            if !pending_cb.is_empty()
                && log::log_enabled!(target: crate::app_frame::TARGET, log::Level::Trace)
            {
                unsafe {
                    crate::app_frame::event(
                        p,
                        crate::monotonic_ns(),
                        format_args!(
                            "event=callback count={} visible={physically_visible}",
                            pending_cb.len(),
                        ),
                    );
                }
            }
            for cb in pending_cb {
                unsafe {
                    ffi::wl_resource_set_implementation(
                        cb,
                        std::ptr::null(),
                        std::ptr::null_mut(),
                        None,
                    );
                    ffi::wl_resource_post_event(cb, ffi::WL_CALLBACK_DONE, time_ms);
                    ffi::wl_resource_destroy(cb);
                }
                sent += 1;
            }
            sent_background |= !physically_visible && sent != before;
        }
        if sent_background {
            self.state.last_background_frame_callback_ms = time_ms;
        }
        unsafe { ffi::wl_display_flush_clients(self.state.display) };
        sent
    }

    /// The last submitted frame reached the presentation backend, so the
    /// accumulated damage of every surface the frame actually sampled is now
    /// represented by the renderer's retained texture and the scanout
    /// baseline, and its latched dma-buf `wl_buffer` is now owned by the
    /// active presentation epoch.
    ///
    /// `sampled` yields the surface resource ids the frame drew or scanned
    /// out, and `drew_preview_sources` reports whether the frame pulled
    /// additional surfaces outside that set (vista thumbnails, the window
    /// Reel's live cards, or the workspace rail's live miniatures).
    ///
    /// Marking a surface the frame never sampled (hidden workspace, fully
    /// occluded, minimized) would wrongly defer its `wl_buffer` to the next
    /// vblank (`[INV-ARCH-70]`), throttling a client whose commits never reach
    /// the output. Marking one the frame *did* sample is mandatory: the
    /// compositor only duplicated the client's dma-buf, so the client must not
    /// reuse that memory until the frame retires.
    ///
    /// When `drew_preview_sources` is set, or `sampled` is empty because the
    /// client damage pass was skipped, the frame owns buffers the caller cannot
    /// enumerate; the conservative fallback then marks every surface presented.
    /// Deferring a buffer one extra frame is always safe, whereas releasing a
    /// buffer the frame is reading or KMS is scanning out is not.
    pub fn acknowledge_presented_surface_damage<'a>(
        &mut self,
        sampled: impl IntoIterator<Item = &'a usize>,
        drew_preview_sources: bool,
    ) {
        self.acknowledge_presented_surface_damage_on_outputs(sampled, drew_preview_sources, None);
    }

    /// Acknowledge only surfaces sampled on the outputs that actually flipped.
    /// Untargeted outputs keep their committed damage for the frame that does
    /// present them. Each acknowledged surface records the concrete output
    /// connectors that sampled its current buffer so buffer retirement tracks
    /// per-output completion accurately (ADR-0265).
    pub fn acknowledge_presented_surface_damage_on_outputs<'a>(
        &mut self,
        sampled: impl IntoIterator<Item = &'a usize>,
        drew_preview_sources: bool,
        outputs: Option<&[&str]>,
    ) {
        if drew_preview_sources {
            self.acknowledge_all_presented_surfaces(outputs);
            return;
        }
        let scoped = outputs.is_some();
        let all_connectors: Vec<String> = if scoped {
            Vec::new()
        } else {
            self.active_presentation_connectors()
        };
        let mut marked_any = false;
        for id in sampled {
            let resource = *id as *mut ffi::wl_resource;
            if resource.is_null() {
                continue;
            }
            let rec = unsafe { ffi::wl_resource_get_user_data(resource) as *mut SurfaceRec };
            if rec.is_null() {
                continue;
            }
            let rec = unsafe { &mut *rec };
            if !self.surface_in_presented_outputs(rec, outputs) {
                continue;
            }
            marked_any = true;
            if let Some(presented) = outputs {
                if let Some(owner) = self.presentation_connector(rec)
                    && presented.contains(&owner)
                {
                    let owner = owner.to_owned();
                    Self::acknowledge_surface_presented_on(rec, &[owner.as_str()]);
                } else {
                    Self::acknowledge_surface_presented_on(rec, presented);
                }
            } else {
                let refs: Vec<&str> = all_connectors.iter().map(String::as_str).collect();
                Self::acknowledge_surface_presented_on(rec, &refs);
            }
        }
        if !marked_any && !scoped {
            self.acknowledge_all_presented_surfaces(None);
        }
    }

    pub(super) fn active_presentation_connectors(&self) -> Vec<String> {
        let primary: Vec<String> = self
            .state
            .output_infos
            .iter()
            .filter(|o| o.kind.is_physical() && !o.role.is_mirror())
            .map(|o| o.connector.clone())
            .collect();
        if !primary.is_empty() {
            return primary;
        }
        self.state
            .output_infos
            .iter()
            .map(|o| o.connector.clone())
            .collect()
    }

    pub(super) fn acknowledge_all_presented_surfaces(&mut self, outputs: Option<&[&str]>) {
        let connectors: Vec<String> = match outputs {
            Some(list) if !list.is_empty() => list.iter().map(|s| (*s).to_owned()).collect(),
            _ => self.active_presentation_connectors(),
        };
        let refs: Vec<&str> = connectors.iter().map(String::as_str).collect();
        for &p in &self.state.surfaces {
            if p.is_null() {
                continue;
            }
            Self::acknowledge_surface_presented_on(unsafe { &mut *p }, &refs);
        }
    }

    pub(super) fn acknowledge_surface_presented_on(rec: &mut SurfaceRec, connectors: &[&str]) {
        rec.committed_damage.clear();
        rec.committed_damage_full = false;
        rec.fifo_barrier_pending = false;
        rec.fifo_wait_blocked = false;
        rec.commit_timestamp_ns = None;
        let has_latched_buffer = !rec.current_buffer.is_null()
            || !rec.current_release_callbacks.is_empty()
            || rec.current_syncobj_release.is_some();
        if !has_latched_buffer {
            return;
        }
        if connectors.is_empty() {
            rec.current_buffer_presented_all = true;
        } else {
            for connector in connectors {
                rec.current_buffer_presented_outputs
                    .insert((*connector).to_owned());
            }
        }
    }

    /// Query a live surface's committed `wp_color_representation_v1` metadata.
    pub fn surface_color_representation(
        &self,
        surface_id: usize,
    ) -> Option<tessera_primitives::color::ColorRepresentation> {
        self.state.live_surfaces().find_map(|p| unsafe {
            let s = &*p;
            (s.resource as usize == surface_id).then_some(s.color_representation)
        })
    }

    /// Query the earliest pending `wp_commit_timing_v1` target timestamp (in
    /// nanoseconds on `CLOCK_MONOTONIC`) across live surfaces, if any.
    pub fn earliest_commit_timestamp_ns(&self) -> Option<u64> {
        self.state
            .live_surfaces()
            .filter_map(|p| unsafe { (*p).commit_timestamp_ns })
            .min()
    }

    /// Whether any live surface is currently holding a `wp_fifo_v1` barrier or
    /// waiting on one, signaling the presentation loop to complete the next
    /// refresh cycle promptly.
    pub fn any_surface_fifo_pending(&self) -> bool {
        self.state
            .live_surfaces()
            .any(|p| unsafe { (*p).fifo_barrier_pending || (*p).fifo_wait_blocked })
    }

    /// Query verified `wp_security_context_v1` sandbox metadata for a client,
    /// if it connected through a security-context listener.
    pub fn client_security_context(
        &self,
        client_id: tessera_authority::interaction_domain::ClientId,
    ) -> Option<&extensions::SecurityContextMetadata> {
        self.state.security_contexts.get(&client_id)
    }

    /// Poll source for completed client-buffer reads, independent of damage.
    pub fn retirement_wakeup_fd(&mut self) -> std::io::Result<std::os::fd::RawFd> {
        if let Some(poll) = &self.state.retirement_poll {
            return Ok(poll.as_raw_fd());
        }
        // SAFETY: epoll_create1 returns a fresh owned fd on success.
        let fd = unsafe { libc::epoll_create1(libc::EPOLL_CLOEXEC) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        self.state.retirement_poll = Some(unsafe { OwnedFd::from_raw_fd(fd) });
        Ok(fd)
    }

    pub fn retired_buffers_pending(&self) -> bool {
        self.retired_buffers_pending_on_outputs(None)
    }

    /// Whether retired buffers still need a presentation contribution.
    pub fn retired_buffers_pending_on_outputs(&self, outputs: Option<&[&str]>) -> bool {
        self.state
            .retired_buffer_releases
            .iter()
            .any(|entry| match &entry.pending_outputs {
                PendingReleaseOutputs::All => true,
                PendingReleaseOutputs::Outputs(set) => {
                    outputs.is_none_or(|outputs| outputs.iter().any(|output| set.contains(*output)))
                }
                PendingReleaseOutputs::Completion => false,
            })
    }

    pub fn retired_buffer_pending_outputs(&self) -> (bool, Vec<String>) {
        let mut has_unscoped = false;
        let mut connectors = std::collections::BTreeSet::new();
        for entry in &self.state.retired_buffer_releases {
            match &entry.pending_outputs {
                PendingReleaseOutputs::All => has_unscoped = true,
                PendingReleaseOutputs::Outputs(set) => connectors.extend(set.iter().cloned()),
                PendingReleaseOutputs::Completion => {}
            }
        }
        (has_unscoped, connectors.into_iter().collect())
    }

    /// Record a presentation boundary. Share fence ownership without dup(),
    /// and keep every output's contribution until the buffer can be released.
    pub fn release_retired_buffers_on_outputs(
        &mut self,
        outputs: Option<&[&str]>,
        fences: &[ReadCompletion],
    ) {
        let all_connectors = if outputs.is_some() {
            self.active_presentation_connectors()
        } else {
            Vec::new()
        };

        let poll = self.state.retirement_poll.as_ref();
        let mut released = false;
        let mut entries = std::mem::take(&mut self.state.retired_buffer_releases);
        entries.retain_mut(|entry| {
            if matches!(entry.pending_outputs, PendingReleaseOutputs::Completion) {
                return true;
            }
            if let Some(outputs) = outputs {
                if matches!(entry.pending_outputs, PendingReleaseOutputs::All) {
                    entry.pending_outputs =
                        PendingReleaseOutputs::Outputs(all_connectors.iter().cloned().collect());
                }
                if let PendingReleaseOutputs::Outputs(pending) = &mut entry.pending_outputs {
                    let before = pending.len();
                    pending.retain(|connector| !outputs.contains(&connector.as_str()));
                    if before != 0 && pending.len() == before {
                        return true;
                    }
                }
            }

            entry
                .read_completions
                .retain(|completion| !completion.is_complete(sync_file_is_signaled));
            for completion in fences {
                if !completion.is_complete(sync_file_is_signaled)
                    && !entry
                        .read_completions
                        .iter()
                        .any(|other| other.same_source(completion))
                {
                    entry.read_completions.push(completion.clone());
                }
            }
            if matches!(&entry.pending_outputs, PendingReleaseOutputs::Outputs(pending)
                if outputs.is_some() && !pending.is_empty())
            {
                return true;
            }

            if try_release_retired_buffer(entry) {
                released = true;
                return false;
            }
            entry.pending_outputs = PendingReleaseOutputs::Completion;
            if let Some(poll) = poll {
                for fd in entry
                    .read_completions
                    .iter()
                    .filter_map(ReadCompletion::sync_file)
                {
                    let mut event = libc::epoll_event {
                        events: (libc::EPOLLIN | libc::EPOLLONESHOT) as u32,
                        u64: 0,
                    };
                    // SAFETY: both descriptors and the event live through the call.
                    let result = unsafe {
                        libc::epoll_ctl(poll.as_raw_fd(), libc::EPOLL_CTL_ADD, fd, &mut event)
                    };
                    if result < 0 {
                        let error = std::io::Error::last_os_error();
                        if error.raw_os_error() != Some(libc::EEXIST) {
                            // Maintenance dispatch rechecks fences even when
                            // the kernel cannot allocate a wake registration.
                            log::warn!(
                                "wayland: buffer retirement wake registration failed: {error}"
                            );
                        }
                    }
                }
            }
            true
        });
        self.state.retired_buffer_releases = entries;
        if released {
            unsafe { ffi::wl_display_flush_clients(self.state.display) };
        }
    }

    pub(in crate::server) fn reap_retired_buffers(&mut self) {
        if !self
            .state
            .retired_buffer_releases
            .iter()
            .any(|entry| matches!(entry.pending_outputs, PendingReleaseOutputs::Completion))
        {
            return;
        }
        let poll = self.state.retirement_poll.as_ref();
        if let Some(poll) = poll {
            let mut events = [libc::epoll_event { events: 0, u64: 0 }; 32];
            // SAFETY: the event buffer has capacity for the supplied count.
            unsafe {
                libc::epoll_wait(
                    poll.as_raw_fd(),
                    events.as_mut_ptr(),
                    events.len() as i32,
                    0,
                )
            };
        }
        let mut entries = std::mem::take(&mut self.state.retired_buffer_releases);
        entries.retain_mut(|entry| {
            if !matches!(entry.pending_outputs, PendingReleaseOutputs::Completion) {
                return true;
            }
            entry.read_completions.retain(|completion| {
                if !completion.is_complete(sync_file_is_signaled) {
                    return true;
                }
                if let Some(poll) = poll
                    && let Some(fd) = completion.sync_file()
                {
                    // The descriptor can remain owned by retained output state.
                    unsafe {
                        libc::epoll_ctl(
                            poll.as_raw_fd(),
                            libc::EPOLL_CTL_DEL,
                            fd,
                            std::ptr::null_mut(),
                        )
                    };
                }
                false
            });
            // Imported completion already failed or required multiple fences.
            // Wait for positive completion from each fence before releasing.
            !entry.read_completions.is_empty() || !try_release_retired_buffer(entry)
        });
        self.state.retired_buffer_releases = entries;
    }
}

/// Release immediately when complete, or transfer one live fence to the
/// client. Resource destruction continues to invalidate entries in the same
/// server-owned queue while they wait.
fn try_release_retired_buffer(entry: &mut RetiredBufferRelease) -> bool {
    let completion = match entry.read_completions.as_slice() {
        [] => None,
        [ReadCompletion::SyncFile(fd)] => Some(fd.as_raw_fd()),
        _ => return false,
    };

    if let Some(release) = entry.syncobj_release.as_mut() {
        if !release.try_signal(completion) {
            return false;
        }
    } else if let Some(fd) = completion {
        #[repr(C)]
        struct DmaBufImportSyncFile {
            flags: u32,
            fd: i32,
        }
        const DMA_BUF_SYNC_READ: u32 = 1;
        const DMA_BUF_IOCTL_IMPORT_SYNC_FILE: c_ulong = 0x4008_6203;
        const _: () = assert!(std::mem::size_of::<DmaBufImportSyncFile>() == 8);

        // SAFETY: the buffer destructor clears the retired pointer before
        // releasing the resource. A live fence is required even without a
        // wl_buffer when explicit release callbacks still need notification.
        unsafe {
            if entry.buffer.is_null()
                || ffi::wl_resource_instance_of(
                    entry.buffer,
                    &ffi::wl_buffer_interface,
                    &WL_BUFFER_IMPL as *const _ as *const c_void,
                ) == 0
            {
                return false;
            }
            let db = ffi::wl_resource_get_user_data(entry.buffer) as *const DmabufBuffer;
            if db.is_null() || (*db).fd < 0 {
                return false;
            }
            let import = DmaBufImportSyncFile {
                flags: DMA_BUF_SYNC_READ,
                fd,
            };
            let plane_fds = std::iter::once((*db).fd)
                .chain((*db).extra_planes.iter().flatten().map(|plane| plane.fd));
            for plane_fd in plane_fds {
                if ioctl(plane_fd, DMA_BUF_IOCTL_IMPORT_SYNC_FILE, &import) != 0 {
                    return false;
                }
            }
        }
    }

    unsafe {
        if !entry.buffer.is_null() {
            ffi::wl_resource_post_event(entry.buffer, ffi::WL_BUFFER_RELEASE);
        }
        for cb in entry.release_callbacks.drain(..) {
            if !cb.is_null() {
                ffi::wl_resource_post_event(cb, ffi::WL_CALLBACK_DONE, 0u32);
                ffi::wl_resource_destroy(cb);
            }
        }
    }
    true
}

/// Post `wp_presentation_feedback.presented` for one completed frame.
///
/// Send a timestamp on the advertised CLOCK_MONOTONIC clock.
unsafe fn post_presentation_presented(
    fb: *mut ffi::wl_resource,
    now_ns: u64,
    refresh_ns: u32,
    seq: u64,
    flags: u32,
) {
    let [
        tv_sec_hi,
        tv_sec_lo,
        tv_nsec,
        refresh,
        seq_hi,
        seq_lo,
        flags,
    ] = presented_fields(now_ns, refresh_ns, seq, flags);
    unsafe {
        ffi::wl_resource_post_event(
            fb,
            ffi::WP_PRESENTATION_FEEDBACK_PRESENTED,
            tv_sec_hi,
            tv_sec_lo,
            tv_nsec,
            refresh,
            seq_hi,
            seq_lo,
            flags,
        );
    }
}

/// Wire fields for `wp_presentation_feedback.presented`: the 64-bit timestamp
/// and sequence are each split into a high and low `uint`.
pub(super) fn presented_fields(now_ns: u64, refresh_ns: u32, seq: u64, flags: u32) -> [u32; 7] {
    let secs = now_ns / 1_000_000_000;
    let nsec = (now_ns % 1_000_000_000) as u32;
    [
        (secs >> 32) as u32,
        (secs & 0xffff_ffff) as u32,
        nsec,
        refresh_ns,
        (seq >> 32) as u32,
        seq as u32,
        flags,
    ]
}

/// Whether a surface contributes pixels to the physical output whose vblank
/// paces this callback. The root toplevel owns workspace/minimize/occlusion
/// visibility for its complete popup/subsurface tree. Protocol-owned overlay
/// roles without a toplevel root are visible only while mapped. During a
/// session lock, only the lock surface is output-visible.
pub(super) unsafe fn surface_receives_output_frame_callback(
    surface: *mut SurfaceRec,
    visible: &std::collections::HashSet<tessera_desktop::window::WindowId>,
    occluded: &std::collections::HashSet<tessera_desktop::window::WindowId>,
    session_locked: bool,
    transition_now_ms: u64,
) -> bool {
    // SAFETY: callers iterate `State::surfaces`, whose non-null entries remain
    // live for the duration of this single-threaded server operation.
    let rec = unsafe { &*surface };
    if !rec.mapped {
        return false;
    }
    if !rec.session_lock_surface.is_null() {
        return session_locked;
    }
    if !rec.shell_panel.is_null() {
        // SAFETY: a role record lives until it clears this back-pointer.
        let state = unsafe { &*rec.state };
        return extensions::is_presented_shell_panel(state, rec);
    }
    if session_locked {
        return false;
    }
    // SAFETY: the live surface tree owns every parent/root pointer until its
    // destroy handler detaches children.
    let root = unsafe { surface_root_toplevel(surface) };
    if !root.is_null() {
        // SAFETY: `root` belongs to the same live surface tree as `surface`.
        let root = unsafe { &*root };
        return root.mapped
            && (!root.window.minimized
                || root
                    .window
                    .transition
                    .is_some_and(|transition| transition.is_active_at(transition_now_ms)))
            && visible.contains(&root.window.id)
            && !occluded.contains(&root.window.id);
    }
    rec.cursor_role
        || rec.drag_icon_role
        || rec.input_popup_role
        || !rec.input_popup_surface.is_null()
}

/// Flatten one xdg-role surface and its wl_subsurface descendants into Wayland
/// paint order. The server owns the tree; the renderer only receives resource
/// ids and frame payloads.
pub(super) unsafe fn append_surface_tree_frame_order(
    surface: *mut SurfaceRec,
    order: &mut Vec<usize>,
    depth: u32,
) {
    unsafe {
        if surface.is_null() || !(*surface).mapped || depth >= 32 {
            return;
        }
        for &child in &(*surface).children {
            if !child.is_null() && !(*child).subsurface_above_parent {
                append_surface_tree_frame_order(child, order, depth + 1);
            }
        }
        order.push((*surface).resource as usize);
        for &child in &(*surface).children {
            if !child.is_null() && (*child).subsurface_above_parent {
                append_surface_tree_frame_order(child, order, depth + 1);
            }
        }
    }
}
