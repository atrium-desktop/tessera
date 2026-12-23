use super::*;
use tessera_primitives::completion::ReadCompletion;

/// Per-gesture state of an in-flight compositor-owned touchpad swipe:
/// finger count, per-axis pixel accumulators, the latched axis, and the
/// bookkeeping of bindings that hold state across one gesture.
#[derive(Default)]
pub(super) struct SwipeState {
    pub(super) fingers: u8,
    pub(super) dx: f32,
    pub(super) dy: f32,
    pub(super) axis: Option<tessera_desktop::gesture::GestureAxis>,
    /// Whether this swipe opened Reel (`WindowCycle`).
    pub(super) reel: bool,
    /// Whether the Control Center binding already fired (`ControlCenter`);
    /// latches until SwipeEnd so a long swipe cannot oscillate the sheet.
    pub(super) control_center_fired: bool,
    /// Original modal state, retained across reversals and cancellation.
    pub(super) vista_origin: Option<bool>,
}

/// Baselines and carry-over owned by the output-damage pipeline.
///
/// Keeping these values together makes invalidation an explicit subsystem
/// boundary instead of a set of unrelated flags on the composition root.
#[derive(Default)]
pub(super) struct DamageTracking {
    /// Double-buffered per-surface generation baseline for the client-damage
    /// pass, owned by `tessera_composite::presentation::ClientDamageTracker` behind the
    /// `SurfaceDamageFrame` seam. The maps swap in place per frame so the
    /// generation diff never freshly heap-allocates.
    pub(super) client_damage: ClientDamageTracker,
    /// Previous workspace selection on each output. The published workspace
    /// snapshot also changes when a window merely joins the current page.
    pub(super) active_workspaces: Vec<(
        tessera_primitives::OutputId,
        Option<tessera_primitives::WorkspaceId>,
    )>,
    pub(super) isolated_window_change:
        Option<(Vec<tessera_primitives::Rect>, Vec<tessera_primitives::Rect>)>,
    pub(super) human_only_domains: bool,
    /// Output revision and clear color of the identical static background
    /// written to every slot of the single startup target.
    pub(super) startup_backdrop: Option<(u64, u32)>,
    /// (Vista, Reel, keyboard capture, Aperture,
    /// modal/exclusive active) at the last assessment — modal chrome changes
    /// outside signed paths. Shell-owned surfaces report their own damage.
    pub(super) last_chrome_mode: Option<(bool, bool, bool, bool, bool)>,
    pub(super) last_session_locked: bool,
    /// (shape, hidden) as of the last presented frame.
    pub(super) last_presented_cursor: Option<(u32, bool)>,
    /// `(surface_id, generation)` of the client cursor surface committed to
    /// the KMS hardware cursor plane at the last successful present, or `None`
    /// when a theme cursor or no hardware cursor was committed.
    pub(super) last_presented_client_cursor: Option<(usize, u64)>,
    /// Last logged client-cursor hardware-offload rejection `(surface_id, generation, reason)`
    /// so diagnostics report every distinct fallback once without per-frame log spam.
    pub(super) last_client_cursor_reject: Option<(usize, u64, cursor::ClientCursorRejectReason)>,
    pub(super) last_presented_cursor_position: Option<(i32, i32)>,
    /// Sprite identity committed to the hardware cursor plane at the last
    /// successful present: (hotspot, sprite size). The presentation path
    /// uses these to skip redundant backend cache lookups when the cursor
    /// is fully unchanged between frames. These mirror the KMS plane state
    /// and must be reset whenever the plane is reprogrammed externally
    /// (VT switch, backend reconfigure).
    pub(super) last_presented_cursor_hotspot: Option<(u32, u32)>,
    pub(super) last_presented_cursor_pixels: Option<(u32, u32)>,
    /// Assessed damage whose frame never reached gfx's submit point (acquire
    /// timeout, a pre-recording surface failure). gfx owns per-image epoch
    /// history; this is only the pre-submit transaction carry. Unioned into the
    /// next assessment and cleared by the next successful submit.
    pub(super) pending_damage: Option<FrameDamage>,
    /// Compositor-owned chrome or compositor-drawn frame/shadow mutations
    /// applied outside the signed revision paths since the last assessment.
    /// Out-of-process `tessera-shell` panels arrive as Wayland surface damage
    /// and never set this flag (ADR-0297).
    chrome_dirty: bool,
    /// Output presentation policy (e.g., `[[output]] vrr`) changed via config
    /// reload and must be re-derived without forcing a full-output repaint.
    output_policy_dirty: bool,
    /// Set when the output was resized/recreated; the next frame must render
    /// in full regardless of damage.
    pub(super) force_full_redraw: bool,
    /// Previously active window ID; focus change dirties the active border
    /// and shadow of the transitioning windows.
    pub(super) last_focused_window: Option<tessera_desktop::window::WindowId>,
}

impl DamageTracking {
    pub(super) fn mark_chrome_dirty(&mut self) {
        self.chrome_dirty = true;
    }

    pub(super) fn chrome_dirty(&self) -> bool {
        self.chrome_dirty
    }

    pub(super) fn clear_chrome_dirty(&mut self) {
        self.chrome_dirty = false;
    }

    pub(super) fn mark_output_policy_dirty(&mut self) {
        self.output_policy_dirty = true;
    }

    pub(super) fn take_output_policy_dirty(&mut self) -> bool {
        std::mem::take(&mut self.output_policy_dirty)
    }

    /// Clear all cached hardware/software cursor baselines so the next frame
    /// unconditionally reprograms the KMS cursor plane or repaints the cursor.
    pub(super) fn reset_cursor_baseline(&mut self) {
        self.last_presented_cursor = None;
        self.last_presented_client_cursor = None;
        self.last_client_cursor_reject = None;
        self.last_presented_cursor_position = None;
        self.last_presented_cursor_hotspot = None;
        self.last_presented_cursor_pixels = None;
    }
}

/// A compositor-owned presentation target for one physical output.
///
/// Field drop order is safety-critical: `last_source_export` and `source_lease`
/// hold `optics_gfx::DmabufLease` handles referencing a `optics_gfx::Surface`, and `canvas`
/// holds pass state referencing `surface`. All of them must be declared before
/// `surface` so Rust drops them first. A mirror target is blitted from its
/// source target; an extended target owns its output-local scene pass.
pub(super) struct OutputTarget {
    /// Retained descriptor of the most recently presented frame of this source
    /// target, populated only while at least one mirror consumer references it.
    /// Allows cursor-only mirror updates without re-rendering the source
    /// (ADR-0250, `[INV-ARCH-160]`).
    pub(super) last_source_export: Option<output_target::RetainedSourceExport>,
    /// Lease on the last source/union image sampled by this mirror target. It
    /// keeps the source ring slot alive until the next target frame replaces it.
    pub(super) source_lease: Option<std::rc::Rc<optics_gfx::DmabufLease>>,
    /// Bounded LRU cache of imported source DMA-BUF images for mirror/capture
    /// blits, avoiding per-frame Vulkan image import and layout transitions
    /// (ADR-0250, `[INV-ARCH-160]`).
    pub(super) import_cache: output_target::TargetImportCache,
    pub(super) gpu_timing: gpu_timing::GpuTiming,
    pub(super) canvas: optics_gfx::Canvas,
    pub(super) surface: optics_gfx::Surface,
    pub(super) mode: (u32, u32),
    /// gfx format of the target surface, shared with the union framing.
    pub(super) format: optics_gfx::Format,
    pub(super) color_pipeline: tessera_desktop::output::ColorPipeline,
    /// The source connector for a mirror, or this connector for an extended
    /// output.
    pub(super) source: String,
    /// Whether this target owes at least one presentation (newly created or
    /// invalidated by VT resume / scanout exit / overlay transition). Per-slot
    /// buffer-age damage history is owned by gfx (`begin_frame_timeout_with_damage`
    /// + `frame.repaint_scope()`).
    pub(super) needs_present: bool,
    /// Last hardware-cursor bounding rect drawn into this mirror target in
    /// mirror-local physical pixels (used to localize mirror cursor damage).
    pub(super) last_mirror_cursor_rect: Option<tessera_primitives::Rect>,
    /// Retained upright composition of a transformed output (ADR-0273).
    pub(super) upright: Option<UprightComposition>,
}

/// A transformed output's scene, composed upright and retained across
/// frames so each frame repaints only its own damage, then drawn once under
/// the output transform into the mode-sized target (ADR-0273).
pub(super) struct UprightComposition {
    pub(super) image: optics_gfx::Image,
    pub(super) size: (u32, u32),
    pub(super) transform: tessera_primitives::Transform,
    /// False until a complete pass has painted it; a reset repaints in full.
    pub(super) valid: bool,
}

/// A display edit applied as a preview with an automatic revert deadline.
pub(super) struct PendingDisplayRevert {
    pub(super) settings: tessera_desktop::settings::DisplaySettings,
    pub(super) previous: Option<tessera_config::Config>,
    pub(super) deadline: std::time::Instant,
}

/// Per-output retained completion fences (ADR-0265).
///
/// Replaces the single global `last_composited_fence` so presenting or entering
/// direct scanout on one output never clobbers another output's retained
/// completion fence on multi-output systems with independent pacing (ADR-0249).
#[derive(Debug, Default)]
pub(super) struct RetainedOutputCompletions {
    by_output: std::collections::BTreeMap<String, Vec<ReadCompletion>>,
    unscoped: Vec<ReadCompletion>,
}

impl RetainedOutputCompletions {
    pub(super) fn record(&mut self, outputs: Option<&[&str]>, fences: &[ReadCompletion]) {
        if let Some(outputs) = outputs {
            for &connector in outputs {
                let entry = self.by_output.entry(connector.to_owned()).or_default();
                entry.clear();
                entry.extend_from_slice(fences);
            }
        } else {
            self.by_output.clear();
            self.unscoped.clear();
            self.unscoped.extend_from_slice(fences);
        }
    }

    pub(super) fn completion_for_idle(
        &self,
        has_unscoped: bool,
        connectors: &[String],
    ) -> Vec<ReadCompletion> {
        let needs_unscoped = has_unscoped
            || connectors
                .iter()
                .any(|connector| !self.by_output.contains_key(connector));
        let mut collected = Vec::new();
        let mut collect = |fences: &[ReadCompletion]| {
            for completion in fences {
                if !completion.is_complete(tessera_platform::sync::sync_file_is_signaled)
                    && !collected
                        .iter()
                        .any(|other: &ReadCompletion| other.same_source(completion))
                {
                    collected.push(completion.clone());
                }
            }
        };
        if needs_unscoped {
            collect(&self.unscoped);
        }
        for (connector, fences) in &self.by_output {
            if has_unscoped || connectors.contains(connector) {
                collect(fences);
            }
        }
        collected
    }
}

#[derive(Default)]
pub(super) struct SecurePresentation {
    pub(super) epoch: Option<u64>,
    pub(super) outputs_revision: u64,
    pub(super) flips: std::collections::BTreeMap<String, tessera_platform::drm::SecureFlip>,
    pub(super) nested: Option<Vec<ReadCompletion>>,
}

/// Bounded IPC/actor control inboxes drained by the compositor event loop.
pub(super) struct IpcIngress {
    pub(super) ipc_cmd_rx: FrameInbox<IpcCommandRequest>,
    pub(super) transact_rx: FrameInbox<TransactRequest>,
    pub(super) system_control_rx: FrameInbox<SystemControlRequest>,
    pub(super) capture_rx: FrameInbox<CaptureRequest>,
    pub(super) interaction_domain_control_rx: FrameInbox<InteractionDomainControlRequest>,
    pub(super) settings_control_rx: FrameInbox<SettingsControlRequest>,
    pub(super) wallpaper_control_rx: FrameInbox<WallpaperControlRequest>,
    pub(super) interaction_domain_capture_rx: FrameInbox<InteractionDomainCaptureRequest>,
    pub(super) window_capture_rx: FrameInbox<WindowCaptureRequest>,
    pub(super) interaction_domain_observe_rx: FrameInbox<InteractionDomainObserveRequest>,
    pub(super) desktop_rx: FrameInbox<DesktopRequest>,
    pub(super) actor_action_rx: FrameInbox<InteractionDomainActorActionRequest>,
    pub(super) observation_discard_rx: FrameInbox<ObservationDiscardRequest>,
    pub(super) actor_disconnect_rx: std::sync::mpsc::Receiver<u64>,
    pub(super) stream_control_rx: FrameInbox<StreamControlRequest>,
    pub(super) idle_control_rx: FrameInbox<IdleControlRequest>,
    pub(super) pick_rx: FrameInbox<PickControlRequest>,
    pub(super) app_pick_rx: FrameInbox<AppPickControlRequest>,
    pub(super) secret_prompt_rx: FrameInbox<SecretPromptControlRequest>,
    pub(super) confirm_pick_rx: FrameInbox<ConfirmPickControlRequest>,
    pub(super) capability_pick_rx: FrameInbox<CapabilityPickControlRequest>,
}

/// Interactive modal pickers, consent prompts, and pending destructive system actions.
#[derive(Default)]
pub(super) struct PromptState {
    pub(super) pending_pick: Option<PendingPick>,
    pub(super) pending_pick_open: Option<tessera_protocol::PickKind>,
    pub(super) pending_app_pick: Option<PendingAppPick>,
    pub(super) pending_secret_prompt: Option<PendingSecretPrompt>,
    pub(super) pending_confirm_pick: Option<PendingConfirmPick>,
    pub(super) system_confirm_requests: Vec<tessera_desktop::system::SystemAction>,
    pub(super) pending_capability_pick: Option<PendingCapabilityPick>,
}

/// Hardware presentation bypass state: unified per-output plane ownership,
/// unified bounded proof cache, telemetry, and VRR throttling.
pub(super) struct BypassState {
    pub(super) scanout_telemetry: ScanoutTelemetry,
    pub(super) overlay_telemetry: tessera_composite::presentation::OverlayTelemetry,
    pub(super) presentation_policy: tessera_primitives::PresentationPolicy,
    /// Single authoritative per-output ownership table for DirectScanout,
    /// Overlay, Underlay, and Composited primary planes.
    pub(super) plane_state: tessera_composite::presentation::PerOutputPlaneState,
    /// Single bounded per-output LRU rejection cache across all bypass tiers,
    /// invalidated atomically via `bump_epoch()`.
    pub(super) proof_cache: tessera_composite::presentation::PlaneProofCache,
    pub(super) underlay_activity: tessera_composite::presentation::UnderlayActivityTracker,
    pub(super) underlay_telemetry: tessera_composite::presentation::UnderlayTelemetry,
    pub(super) vrr_cursor_throttle: tessera_composite::presentation::VrrCursorThrottle,
    pub(super) last_submission_was_cursor_only: bool,
}

impl BypassState {
    /// Reset all physical-plane ownership and rejection caches across a
    /// presentation epoch boundary (VT switch, DPMS off/on, or lost page-flip
    /// recovery). Policy configuration and VRR pacing state survive.
    pub(super) fn reset_for_new_epoch(&mut self) {
        self.plane_state.invalidate_all();
        self.proof_cache.bump_epoch();
        self.underlay_activity.clear();
    }
}

/// Background host-service handles, status probes, night-light cadence, and async host mutations.
pub(super) struct HostProbes {
    pub(super) system_status: tessera_shell::component::SystemStatus,
    pub(super) network: crate::network::NetworkHandle,
    pub(super) bluetooth: crate::bluetooth::BluetoothHandle,
    pub(super) casting: crate::casting::CastHandle,
    pub(super) pending_status:
        std::sync::Arc<std::sync::Mutex<Option<tessera_shell::component::SystemStatus>>>,
    pub(super) status_refresh_tx: super::power_uevent::StatusRefreshHandle,
    pub(super) battery_latches: tessera_desktop::system::BatteryWarningLatches,
    pub(super) power_source_tracker: super::battery::PowerSourceTracker,
    pub(super) night_light: tessera_desktop::night_light::NightLight,
    pub(super) night_light_last_eval: std::time::Instant,
    pub(super) input_status_last_probe: std::time::Instant,
    pub(super) last_network_revision: u64,
    pub(super) last_bluetooth_revision: u64,
    pub(super) host_actions: HostActions,
}

/// Screenshot freeze, one-shot capture, and live offscreen/output stream state.
pub(super) struct CaptureState {
    pub(super) aperture_freeze: ApertureFreeze,
    pub(super) pending_capture: Option<PendingCapture>,
    pub(super) capture_worker: CaptureWorker,
    pub(super) streams: OutputStreams,
    pub(super) offscreen_damage:
        std::collections::HashMap<u64, tessera_composite::presentation::ClientDamageTracker>,
    pub(super) stream_job_in_flight: bool,
    pub(super) screenshot_dir: std::path::PathBuf,
    pub(super) pending_window_capture: Option<PendingWindowCapture>,
}

/// Agent Interaction Domain supervision, offscreen render targets, and observation leases.
pub(super) struct InteractionDomainState {
    pub(super) interaction_domain_processes: InteractionDomainProcesses,
    pub(super) interaction_domain_render_targets: std::collections::BTreeMap<
        tessera_authority::interaction_domain::InteractionDomainId,
        InteractionDomainRenderTarget,
    >,
    pub(super) pending_interaction_domain_capture: Option<PendingInteractionDomainCapture>,
    pub(super) interaction_domain_damage_sequence: u64,
    pub(super) agent_activity_sequence: u64,
    pub(super) observations: ObservationRegistry,
    pub(super) previous_agent_suspended: bool,
    pub(super) automatically_paused_interaction_domains:
        std::collections::BTreeSet<tessera_authority::interaction_domain::InteractionDomainId>,
    pub(super) last_interaction_domain_revision: Option<u64>,
}

/// Installed application catalog, background scanner, and paced GPU icon upload state.
pub(super) struct AppCatalogState {
    pub(super) icon_theme: String,
    pub(super) icon_scale: u32,
    pub(super) launcher_apps: Vec<tessera_desktop::app::Entry>,
    pub(super) icon_cache: IconCache,
    pub(super) icon_upload: Option<IconUpload>,
    pub(super) pending_catalog: Option<PendingCatalog>,
    pub(super) icon_snapshot: IconSnapshot,
    pub(super) next_app_scan: std::time::Instant,
    pub(super) app_scanner: tessera_shell::catalog::Scanner,
}

/// Owns the mutable composition state used by the compositor event loop.
///
/// Startup builds this value once, after which event-loop phases borrow only
/// the state they need. Keeping ownership here makes those phases independently
/// testable and prevents the composition root from accumulating more locals.
pub(super) struct CompositorRuntime<'engine> {
    pub(super) feedback: super::feedback::Feedback,
    pub(super) notif_queue:
        std::sync::Arc<std::sync::Mutex<tessera_desktop::notify::NotificationQueue>>,
    pub(super) config_path: Option<std::path::PathBuf>,
    pub(super) config: Option<tessera_config::Config>,
    /// Deadline watchdog for the frame loop, armed when `watchdog_ms > 0`.
    /// Observes frame stalls so a starved loop is never silent.
    pub(super) sched_watchdog: Option<crate::runtime::sched::DeadlineWatchdog>,
    /// Rolling ring-buffered frame timing and slow-frame attribution telemetry.
    pub(super) frame_telemetry: tessera_composite::presentation::FrameTelemetry,
    /// In-flight per-stage profile populated during `render_and_present`.
    pub(super) active_frame_profile: tessera_composite::presentation::FrameProfile,
    pub(super) gpu_timing: gpu_timing::GpuTiming,
    // Rust drops fields in declaration order. The canvas and its Vulkan
    // surface must disappear before a nested host tears down the Wayland
    // display that owns the swapchain's wl_buffers. gfx resources retain the
    // device themselves, so keeping the explicit device handle last is safe.
    pub(super) canvas: &'engine mut optics_gfx::Canvas,
    pub(super) surface: &'engine mut optics_gfx::Surface,
    pub(super) host: &'engine mut Host,
    pub(super) device: &'engine optics_gfx::Device,
    /// The frosted / liquid-glass backdrop beneath chrome (ADR-0253). Holds
    /// no filter or target while the effective material is painted.
    pub(super) backdrop: super::backdrop::ChromeBackdrop,
    /// The same, for the Aperture freeze's capture frame: separate images
    /// and filter slots from the live one, so neither gains a second writer.
    pub(super) freeze_backdrop: super::backdrop::ChromeBackdrop,
    /// Screenshot freeze, capture worker, and live output/offscreen stream state.
    pub(super) capture: CaptureState,
    pub(super) cursor_cache: cursor::CursorCache,
    pub(super) server: &'engine mut tessera_wayland::Server,
    /// Application discovery catalog, scanner, and paced GPU icon uploads.
    pub(super) catalog: AppCatalogState,
    pub(super) shell: tessera_shell::Shell,
    pub(super) input_acc: InputAccumulator,
    /// Touchpad swipe bindings: the built-in defaults layered with the
    /// configuration's `[[gesture]]` entries, consulted when a swipe begins
    /// (ADR-0080, ADR-0082).
    pub(super) gesture_map: tessera_desktop::gesture::GestureMap,
    /// State of the in-flight compositor-owned swipe; `None` when no claimed
    /// gesture is running.
    pub(super) swipe: Option<SwipeState>,
    pub(super) renderer: &'engine mut tessera_composite::Renderer,
    /// Agent Interaction Domain processes, offscreen targets, and observation leases.
    pub(super) interaction_domains: InteractionDomainState,
    pub(super) start: std::time::Instant,
    pub(super) wallpaper: Option<wallpaper::Wallpaper>,
    pub(super) wallpaper_loader: WallpaperLoader,
    pub(super) wallpaper_reload_pending: bool,
    pub(super) clear: u32,
    pub(super) frame_count: u64,
    /// Per-output retained GPU/KMS completion fences for `NoDamage` fast-exit
    /// retired-buffer release (ADR-0250, ADR-0264, ADR-0265, `[INV-ARCH-159]`).
    pub(super) retained_output_completions: RetainedOutputCompletions,
    /// Windowed GPU completion can be unavailable on unsupported devices.
    pub(super) nested_completion: Option<Vec<ReadCompletion>>,
    pub(super) secure_presentation: SecurePresentation,
    /// Minimalist cool-white perimeter glow for active Workspace Agent
    /// Interaction Domains (ADR-0315).
    pub(super) workspace_glow: super::workspace_glow::WorkspaceGlowState,
    /// Last presented screen-annotation stroke revision and physical bounds,
    /// so stroke clear/undo/destroy always damages the exact erased region
    /// even when no `optics-ui` widgets changed (ADR-0316).
    pub(super) last_ink_revision: u64,
    pub(super) last_ink_bounds: Vec<tessera_primitives::Rect>,
    /// Hardware presentation bypass state (direct scanout, overlay, underlay, VRR).
    pub(super) bypass: BypassState,
    /// Physical outputs with a mode-sized compositor target. A mirror not in
    /// this map falls back to the union framebuffer's plane scaling; an
    /// extended output without a target falls back to the union path.
    pub(super) output_targets: std::collections::BTreeMap<String, OutputTarget>,
    /// Mode for which target creation last failed, to avoid a per-frame
    /// allocation storm. A topology/mode change clears the entry.
    pub(super) output_target_failures: std::collections::BTreeMap<String, (u32, u32)>,
    /// A tentative display edit awaiting confirmation. On deadline the
    /// compositor re-applies the previous geometry without starting a new
    /// preview (ADR-0244).
    pub(super) pending_display_revert: Option<PendingDisplayRevert>,
    /// Resolved content type per physical output (ADR-0271): the type of the
    /// fullscreen window owning it, else none. Changes are pushed to the
    /// connector; presentation policy (VRR) reads it too.
    pub(super) output_content_types:
        std::collections::BTreeMap<String, tessera_primitives::ContentType>,
    /// Whether adaptive sync is accepted as enabled per physical output
    /// (ADR-0272). Absent means "never requested", i.e. off.
    pub(super) output_vrr: std::collections::BTreeMap<String, bool>,
    /// Whether per-output render targets currently allow applying output
    /// transforms on DRM (ADR-0273). Drops to `false` with a diagnostic if
    /// target allocation fails and falls back to union scanout.
    pub(super) output_transforms_supported: bool,
    pub(super) keyboard_capture: tessera_primitives::input::KeyboardCaptureState,
    pub(super) double_super: tessera_desktop::keybind::DoubleSuperDetector,
    pub(super) keymap: tessera_desktop::keybind::Keymap,
    /// Background host-service handles, probes, night-light, and async host mutations.
    pub(super) probes: HostProbes,
    /// Handle to the serialized config-write worker. Typed edits share one
    /// path-bound store and reach the TOML file in submission order. Dock
    /// edits are fire-and-forget; settings edits wait for an accurate IPC
    /// receipt.
    pub(super) config_worker: ConfigWorker,
    pub(super) pending_settings: Option<PendingSettings>,
    /// The dock facts last applied to compositor input policy (ADR-0297).
    pub(super) last_shell_dock: Option<tessera_wayland::ShellDock>,
    /// Supervised ext-idle-notify policy client for this session.
    pub(super) idle_process: session::IdleProcess,
    /// The supervised desktop shell process (ADR-0297).
    pub(super) shell_process: shell_client::ShellProcess,
    /// The supervised Wayland input-method daemon (ADR-0307).
    pub(super) input_method_process: input_method::InputMethodProcess,
    /// The notification-history revision last announced over IPC.
    pub(super) published_notifications_revision: Option<u64>,
    pub(super) quit_requested: bool,
    /// Bounded IPC and actor control inboxes drained per event-loop iteration.
    pub(super) ingress: IpcIngress,
    /// Interactive modal pickers, consent prompts, and pending destructive actions.
    pub(super) desktop: DesktopRuntime,
    pub(super) prompts: PromptState,
    /// IPC connections currently holding a surfaceless idle inhibitor.
    pub(super) ipc_idle_inhibits: IdleInhibits,
    pub(super) journal:
        std::sync::Arc<std::sync::Mutex<tessera_audit::AuditLog<tessera_audit::journal::Entry>>>,
    pub(super) live: std::sync::Arc<LiveState>,
    pub(super) ipc: Option<tessera_ipc::Server>,
    /// This frame's observation of the visible workspace's window set, with the
    /// change it represents versus the previous frame. Every consumer of window
    /// state in this frame reads it instead of re-walking the surface table; see
    /// `tessera_wayland::Derived`.
    pub(super) windows: tessera_wayland::Derived,
    /// The same, for the workspace-global set (dock strip, window capture).
    pub(super) all_windows: tessera_wayland::Derived,
    /// Presentation ownership resolved for the current frame (ADR-0183).
    ///
    /// `Server::space_use()` is scanned exactly once per frame, at the top of
    /// `sync_shell_and_ipc_snapshots`; every consumer in that frame (chrome,
    /// the wallpaper terms, direct-scanout eligibility) reads this field rather
    /// than re-scanning the scene. `[INV-ARCH-72]` is "one resolution", not
    /// "one resolver called from anywhere".
    pub(super) space_use: tessera_desktop::window::SpaceUse,
    /// The verdict last announced to chrome and IPC subscribers, kept only so
    /// a repeated verdict does not re-broadcast.
    pub(super) published_space_use: Option<tessera_desktop::window::SpaceUse>,
    pub(super) last_ws_sig: Option<u64>,
    pub(super) last_outputs_revision: Option<u64>,
    pub(super) presentation_plan: PresentationPlan,
    /// Presentation groups whose in-flight page flips are currently gating the
    /// next redraw when multiple disjoint groups exist. Empty means wait on all
    /// groups (every group busy). For single-group sessions (1 output, mirror,
    /// or same-refresh touching outputs) the scheduler always waits on that
    /// group's hardware vblank directly.
    pub(super) vblank_wait_groups: Vec<Vec<String>>,
    /// Output damage baselines and buffer-age carry-over (runtime/damage.rs).
    pub(super) damage: DamageTracking,
    /// Explicit redraw/presentation lifecycle for the host's atomic commit
    /// domain, plus input edges accumulated while a frame is in flight.
    pub(super) presentation: PresentationScheduler,
    pub(super) pending_frame: Option<FrameState>,
    pub(super) settings_revision: u64,
    pub(super) animating: bool,
    pub(super) chrome_pointer_captured: bool,
    pub(super) synthetic_pointer_active: bool,
    pub(super) last_cursor_shape: u32,
    pub(super) last_cursor_hidden: bool,
    pub(super) previous_render_at: std::time::Instant,
    pub(super) _preview_sandbox: Option<PreviewSandbox>,
}

pub(super) struct PreviewSandbox(pub(super) std::path::PathBuf);
impl Drop for PreviewSandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Immutable groups can be held through a mutable render pass without
/// copying connector names. The period is derived from the same snapshot.
#[derive(Default)]
pub(super) struct PresentationPlan {
    pub(super) generation: Option<(u64, u64, u64)>,
    pub(super) groups: std::rc::Rc<[tessera_desktop::output::PresentationGroup]>,
    pub(super) interval: std::time::Duration,
}
