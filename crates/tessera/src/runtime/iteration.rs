use super::*;

mod actions;
mod capture;
mod domains;
mod probes;

/// Background application rescan cadence. The full `.desktop` walk plus
/// icon-theme resolution runs on the worker thread; the interval keeps that
/// churn off the frame loop and off the disk on an otherwise idle session.
/// Catalog/icon snapshots gate the expensive decode, so an unchanged system
/// pays only the scan itself. Keep in sync with the seed interval in
/// `runtime.rs` (see CHANGELOG 0.0.41: 5s regressed to visible IO churn).
const APP_RESCAN_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);

/// Cadence for probing `Host::input_status`. The probe issues several
/// libinput config queries per device and builds a sorted `Vec<String>`;
/// the result only changes on hotplug or a settings write (both of which
/// refresh the cached status through their own paths), so per-frame probing
/// was pure device interrogation on the render thread.
const INPUT_STATUS_PROBE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(3);

pub(super) struct IterationWork {
    pub(super) events: Vec<tessera_primitives::input::InputEvent>,
    pub(super) text: Vec<tessera_primitives::input::TextInputEvent>,
    pub(super) gestures: Vec<tessera_primitives::input::PointerGestureEvent>,
    pub(super) pending_synthetic_input:
        Vec<(tessera_protocol::Command, u64, tessera_protocol::Origin)>,
}

/// A catalog whose icons are still uploading.
///
/// Held until the last texture exists, then pushed to the shell together with
/// the cache that names them. See [`IconUpload`].
pub(super) struct PendingCatalog {
    pub(super) apps: Vec<tessera_desktop::app::Entry>,
    pub(super) snapshot: IconSnapshot,
    pub(super) theme: String,
    pub(super) scale: u32,
}

/// Queue application discovery and icon preparation for the current appearance.
pub(super) fn queue_app_scan_parts(
    server: &tessera_wayland::Server,
    host: &Host,
    config: Option<&tessera_config::Config>,
    scanner: &tessera_shell::catalog::Scanner,
    next_app_scan: &mut std::time::Instant,
) {
    let scale = effective_icon_scale(
        server
            .output_infos()
            .first()
            .map(|output| output.geometry.scale.as_f32()),
        host.scale(),
    );
    let icon_theme = effective_desktop_preferences(config).icon_theme;
    scanner.request(tessera_shell::catalog::ScanRequest { icon_theme, scale });
    *next_app_scan = std::time::Instant::now() + APP_RESCAN_INTERVAL;
}

impl CompositorRuntime<'_> {
    /// Upload another slice of a pending icon set, and publish it when the last
    /// texture is resident.
    ///
    /// Called once per iteration, on the frame thread, so the cost lands where
    /// the loop can bound it. Returns `true` when this call published a new
    /// catalog (the caller marks chrome dirty).
    ///
    /// Nothing here frees a texture chrome may still name: the plan owns its
    /// own cache until the whole set exists, and the live cache is replaced
    /// only as part of the same publish that moves the catalog.
    pub(super) fn advance_icon_upload(&mut self) -> bool {
        let Some(upload) = self.catalog.icon_upload.as_mut() else {
            return false;
        };
        if !upload.advance(self.device, ICONS_PER_FRAME) {
            return false;
        }
        // The plan just reported completion, so it exists; taking it by value
        // avoids holding a `&mut self` field borrow across the publish below.
        let Some(upload) = self.catalog.icon_upload.take() else {
            return false;
        };
        let Some(pending) = self.catalog.pending_catalog.take() else {
            // Defensive: a plan without its catalog would publish textures
            // nothing names. Drop it rather than install a cache that chrome
            // will never be told about.
            log::warn!("launcher: icon upload completed without a pending catalog");
            return false;
        };
        let icons = upload.into_cache();
        self.shell
            .set_app_catalog(tessera_shell::component::AppCatalog {
                apps: pending.apps.clone(),
                pinned: Vec::new(),
                icons: icons.as_icon_set(),
                position: tessera_desktop::dock::DockPosition::default(),
            });
        // Components now point only at `icons`; replacing the live cache in the
        // same step is what keeps the old textures alive for exactly as long as
        // anything can still refer to them.
        self.catalog.icon_cache = icons;
        self.catalog.launcher_apps = pending.apps;
        self.catalog.icon_snapshot = pending.snapshot;
        self.catalog.icon_theme = pending.theme;
        self.catalog.icon_scale = pending.scale;
        log::info!(
            "launcher: published catalog with {} application icon(s) after a paced upload",
            self.catalog.icon_cache.application_count()
        );
        true
    }

    pub(super) fn queue_app_scan(&mut self) {
        queue_app_scan_parts(
            self.server,
            self.host,
            self.config.as_ref(),
            &self.catalog.app_scanner,
            &mut self.catalog.next_app_scan,
        );
    }

    pub(super) fn prepare_iteration(
        &mut self,
    ) -> Result<Option<IterationWork>, Box<dyn std::error::Error>> {
        if super::sched::take_rttime_demoted_notice() {
            log::warn!(
                "sched[frame]: frame loop exceeded soft RLIMIT_RTTIME budget and was safely demoted to SCHED_OTHER via SIGXCPU"
            );
        }
        self.reconcile_secure_presentation();
        // Drain hardware first. Revoke desktop input and pixel delivery before
        // servicing commands or readbacks from the same wake.
        let mut events = self.host.take_input();
        let text = self.host.take_text_input();
        let gestures = self.host.take_pointer_gestures();
        let physical = !events.is_empty() || !text.is_empty() || !gestures.is_empty();
        if physical {
            log::trace!(target:"tessera::pacing", "input_drain_us={} events={} gestures={}",
                tessera_wayland::monotonic_ns()/1000, events.len(), gestures.len());
        }
        let escape = self.desktop.consume_takeover_escape(&mut events);
        self.interrupt_desktop(physical, escape);
        // A transition is live state only until its animation deadline. The
        // animation scheduler wakes this terminal iteration even without a
        // client commit, so retire settled records before any scene,
        // occlusion, callback, or capture query observes them.
        self.server.settle_finished_transitions();
        // The host polls a mux containing both the Wayland event-loop fd and
        // the capture worker's completion eventfd. Drain readiness only after
        // server dispatch, then consume the completion channel below. This
        // preserves event-driven idle sleep without turning worker activity
        // into compositor animation.
        self.capture.capture_worker.drain_wakeup();
        self.idle_process.maintain();
        self.shell_process.maintain(&mut *self.server);
        self.input_method_process.maintain(&mut *self.server);
        self.execute_shell_requests();
        self.sync_shell_dock();
        self.evaluate_night_light();
        let outputs_powered = self.host.outputs_powered();
        if !self.server.session_locked() && !outputs_powered {
            self.idle_process
                .require_output_wake(session::OutputWakeReason::SessionUnlock);
        }
        if let Some(wake_reason) = self.idle_process.output_wake_due(outputs_powered) {
            match self.host.set_outputs_powered(true) {
                Ok(()) => self.idle_process.output_wake_succeeded(),
                Err(error) => {
                    self.idle_process.output_wake_failed();
                    log::warn!(
                        "session: could not wake outputs for {}: {error}",
                        wake_reason.description()
                    );
                }
            }
        }
        self.capture
            .capture_worker
            .set_allowed(!self.server.session_locked() && self.host.is_active());
        self.reconcile_agent_suspension();
        self.drain_capture_completions();
        // Reclaim streams and release slots even when the VT is inactive.
        self.drain_stream_controls();
        // Drain prompt cancellations and idle cleanup even while the VT
        // is inactive. Each prompt validates the current VT before opening.
        self.drain_idle_controls();
        self.drain_pick_controls();
        self.drain_app_pick_controls();
        self.drain_secret_prompt_controls();
        self.drain_confirm_pick_controls();
        self.drain_capability_pick_controls();
        self.interrupt_desktop(false, false);
        self.refresh_feedback();
        // libseat revokes DRM/input devices while another VT owns the seat.
        // The backend continues dispatching seat events but no rendering or
        // client input may occur until the enable event restores ownership.
        if !self.host.is_active() {
            self.advance_host_actions();
            self.publish_stream_status();
            return Ok(None);
        }
        self.reconcile_probes_and_icons();
        // Expiry is timer-driven, not request-driven. Cascade it before
        // other IPC work so idle Actors lose observations and resource grants promptly.
        self.live.expire_due_actor_sessions();
        self.drain_system_confirm_requests();
        // Offscreen streams (window ADR-0127 and virtual-output ADR-0186) produce
        // independently of physical presentation: geometry re-checks, dirty-driven
        // and liveness renders into each stream's cached offscreen target.
        self.drive_offscreen_streams();
        // The recording indicator follows the live stream set after every
        // mutation above (start, stop, disconnect) — the same frame the
        // change drained in, so it paints promptly (ADR-0128).
        let cleanup_drained = self.drain_interaction_domain_queues();
        self.drain_actor_actions(cleanup_drained);
        self.drain_settings();
        self.config_worker.probe_if_due();

        if std::mem::take(&mut self.wallpaper_reload_pending) && !wallpaper_source_overridden() {
            self.wallpaper_loader.configure(
                self.config.as_ref(),
                self.config_path.as_deref(),
                self.host.physical_size(),
            );
        }
        self.advance_wallpaper();
        self.advance_host_actions();

        self.drain_system_control_requests();
        let pending_synthetic_input = self.drain_ipc_commands_and_transactions();
        // Age out expired notifications without blocking the frame thread on
        // background IPC/notification writers (avoids priority inversion).
        let mut posted = None;
        if let Ok(mut queue) = self.notif_queue.try_lock() {
            queue.expire(self.start.elapsed().as_millis() as u64);
            // One invalidation per iteration covers every mutation path
            // (post, dismissal, expiry, do-not-disturb): history readers
            // such as the shell's Control Center re-query (ADR-0297).
            let revision = queue.revision();
            if self.published_notifications_revision != Some(revision) {
                self.published_notifications_revision = Some(revision);
                if let Some(n) = queue.recent().last()
                    && self.feedback.observe_post(n.id)
                    && !queue.do_not_disturb()
                {
                    posted = self
                        .start
                        .checked_add(std::time::Duration::from_millis(n.at_ms));
                }
                if let Some(ipc) = self.ipc.as_ref() {
                    ipc.broadcast(tessera_protocol::Event::NotificationsChanged { revision });
                }
            }
        }

        self.refresh_feedback();
        if let Some(issued) = posted {
            self.feedback_event(super::feedback::Event::NotificationPosted, issued);
        }

        Ok(Some(IterationWork {
            events,
            text,
            gestures,
            pending_synthetic_input,
        }))
    }

    /// Night light: pace a 1 Hz evaluation of the configured schedule and
    /// fade the CRTC gamma ramp toward the target temperature. This is
    /// KMS-level channel gain — the render pipeline is untouched.
    pub(super) fn evaluate_night_light(&mut self) {
        use tessera_desktop::night_light as nl;
        if self.probes.night_light_last_eval.elapsed() < std::time::Duration::from_secs(1) {
            return;
        }
        self.probes.night_light_last_eval = std::time::Instant::now();
        let config = self
            .config
            .as_ref()
            .map(|c| c.night_light.clone())
            .unwrap_or_default();
        let scheduled = match (&config.start, &config.end) {
            (Some(start), Some(end)) => {
                match (
                    nl::ClockTime::from_hhmm(start),
                    nl::ClockTime::from_hhmm(end),
                ) {
                    (Some(start), Some(end)) => nl::schedule_active(start, end, local_clock_now()),
                    _ => false,
                }
            }
            // No schedule: the enable switch alone decides.
            _ => true,
        };
        let target = (config.enable && scheduled).then_some(config.temperature as f32);
        let fade_seconds = config.fade_seconds.max(1) as f32;
        let step = ((nl::NEUTRAL_KELVIN - config.temperature as f32).abs() / fade_seconds).max(1.0);
        if let Some(gains) = self.probes.night_light.step(target, step) {
            self.host
                .set_gamma_gains(self.probes.night_light.active.then_some(gains));
        }
    }
}

fn app_scan_due(
    now: std::time::Instant,
    next_scan: std::time::Instant,
    session_locked: bool,
) -> bool {
    !session_locked && now >= next_scan
}

/// User-initiated screenshots may update the clipboard and play a save cue.
/// IPC and internal captures remain side-effect-free across the Interaction Domain boundary.
pub(super) fn is_interactive_screenshot(origin: &tessera_protocol::Origin) -> bool {
    matches!(
        origin,
        tessera_protocol::Origin::Chrome | tessera_protocol::Origin::Keybinding
    )
}

/// Local wall-clock time for the night-light schedule.
fn local_clock_now() -> tessera_desktop::night_light::ClockTime {
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        tessera_desktop::night_light::ClockTime {
            minutes: (tm.tm_hour as u32) * 60 + tm.tm_min as u32,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn periodic_app_scan_is_suppressed_while_locked() {
        let now = std::time::Instant::now();
        let due = now - APP_RESCAN_INTERVAL;
        assert!(app_scan_due(now, due, false));
        assert!(!app_scan_due(now, due, true));
        assert!(!app_scan_due(now, now + APP_RESCAN_INTERVAL, false));
    }
}
