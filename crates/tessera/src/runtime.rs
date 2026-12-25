use crate::*;
use tessera_authority::authority::{ActorBinding, ObservationLeaseRegistry as ObservationRegistry};
use tessera_protocol::CommandScopePolicy as _;
pub(super) use tessera_wallpaper as wallpaper;

mod app_pick;
mod apps;
mod backdrop;
mod battery;
mod bootstrap;
mod capability_pick;
mod capture;
mod child_spawner;
mod chrome;
mod commands;
mod config;
mod config_worker;
mod confirm_pick;
mod damage;
mod desktop_control;
mod event_loop;
mod feedback;
mod frame_mailbox;
mod gpu_timing;
mod icon_upload;
mod idle;
mod input;
mod input_method;
mod interaction_domain;
mod ipc;
mod iteration;
mod output_target;
mod output_target_render;
mod pick;
mod power_uevent;
mod presentation;
mod rendering;
mod scanout;
pub(crate) mod sched;
mod scheme;
mod secret_prompt;
mod session;
mod settings;
mod shell_client;
mod state;
mod stream;
mod system;
mod wallpaper_loader;
mod window_capture;
mod workspace_glow;

pub(crate) use session::trusted_sibling_program;

use crate::registry::*;
use app_pick::*;
use apps::*;
use capability_pick::*;
use capture::*;
use chrome::CompositorChrome;
use commands::*;
use config::*;
use config_worker::*;
use confirm_pick::*;
use damage::*;
use desktop_control::*;
use frame_mailbox::*;
use icon_upload::*;
use idle::*;
use input::*;
use interaction_domain::*;
use ipc::*;
use iteration::*;
use pick::*;
use presentation::*;
use rendering::*;
use scanout::*;
use sched::*;
use scheme::*;
use secret_prompt::*;
use settings::PendingSettings;
use state::*;
use stream::*;
use system::*;
use tessera_composite::presentation::{
    ActivationChange, PresentationAvailability, PresentationScheduler,
};
use wallpaper_loader::*;
use window_capture::*;

const DEFAULT_WALLPAPER: &[u8] = tessera_wallpaper::DEFAULT_WALLPAPER_BYTES;

#[cfg(test)]
mod tests;

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    log::info!(
        "tessera {} — autonomous surface shell",
        env!("CARGO_PKG_VERSION")
    );
    // Launching outside the delegated systemd service (bare TTY, nested
    // development) is a documented environment limitation, not a defect: the
    // limitation is reported again if a sandboxed launch is ever requested,
    // so startup stays at info level.
    match tessera_launch_services::prepare_interaction_domain_host() {
        Ok(root) => log::info!(
            "Interaction Domain cgroup host prepared under delegated root {}",
            root.display()
        ),
        Err(error) => log::info!("{error}"),
    }

    // Notification queue (M9, over the IPC): shared between the IPC handler
    // (reads), the toast chrome component (renders), and this loop (pushes
    // on `Notify`, expires each frame). The TTL is the retention horizon for
    // Dial's notifications card and IPC history —
    // the toast strip applies its own 3-second presentation window on top.
    // Declared early so the toast component registration below can clone it.
    let notif_queue: std::sync::Arc<std::sync::Mutex<tessera_desktop::notify::NotificationQueue>> =
        std::sync::Arc::new(std::sync::Mutex::new(
            tessera_desktop::notify::NotificationQueue::new(3_600_000),
        ));

    // Declarative configuration (ADR-0026). One TOML file at
    // `$XDG_CONFIG_HOME/tessera/config.toml` is the source of truth; absence is
    // not an error (built-in defaults apply). A malformed or
    // schema-incompatible file is logged and skipped, not fatal. Loaded
    // before the backend so configured display modes are known at the very
    // first modeset (ADR-0028).
    let config_path = tessera_config::default_path();
    let (config, config_source) = load_config(config_path.as_deref());
    let desktop_preferences = effective_desktop_preferences(config.as_ref());

    // Select the presentation target before Vulkan creation: nested Wayland
    // requires WSI extensions, while DRM requires exportable offscreen images.
    // `auto` uses an outer Wayland display when present and atomic DRM on a TTY.
    let backend_kind = requested_backend()?;
    let host_bootstrap = Host::open(
        backend_kind,
        "tessera",
        1280,
        720,
        configured_output_modes(config.as_ref()),
        configured_color_policies(config.as_ref()),
        configured_icc_profiles(config.as_ref()),
        configured_display_topology(config.as_ref()),
        configured_output_policies(config.as_ref()),
    )?;
    let is_non_drm = host_bootstrap.name() != "drm";

    // Resolve the compositor scheduling plan and frame watchdog from config
    // once, before any worker thread is spawned, so every thread can adopt
    // the same frame/feeder/background split. The plan pins/elevates the
    // frame thread on bare-metal DRM and leaves nested/headless sessions
    // unpinned so they do not collide with the outer host compositor's
    // dedicated CPU core; the watchdog surfaces stalls in both modes.
    let sched_plan = plan_from_config(config.as_ref(), is_non_drm);
    let sched_watchdog = watchdog_from_config(config.as_ref());
    // Publish the process-wide plan so worker threads tagged `mark_*` in this
    // and helper crates read one coherent frame/feeder/background split.
    sched::arm_global_plan(sched_plan.clone());
    // Verify the grant before touching memory or spawning threads: a session
    // configured for realtime can still inherit `RLIMIT_RTPRIO=0` from the user
    // manager, and a compositor that only discovers that per syscall tells the
    // operator nothing actionable (ADR-0280). The check names only the limits
    // this plan actually needs, so a nested session is never told to install a
    // system-level drop-in for a privilege it never requested.
    sched::verify_delegation(&sched_plan);
    // Lock the process's resident memory so background-IO swap latency can
    // never push the frame path to disk. Best-effort, and scoped by the plan:
    // locking every future page (`MCL_FUTURE`) makes the compositor's own
    // growth unreclaimable exactly when a compile has the system short of
    // memory, which is the opposite of protecting the frame path.
    sched::lockdown_frame_memory(&sched_plan);

    let mut engine = crate::engine::Engine::new(host_bootstrap)?;
    // Elevate the frame thread's scheduling policy now (while `CAP_SYS_NICE` is
    // still held, covering both systemd-delegated sessions and bare TTY runs),
    // then permanently destroy all process capabilities BEFORE spawning any
    // worker thread, publishing sockets, or forking any child process
    // (ADR-0305). Promotion protects against inherited realtime limits.
    // The frame loop tightens the limits after startup.
    sched::arm_frame_thread_policy(&sched_plan);
    tessera_env::capabilities::drop_all_and_log("compositor")?;
    let crate::engine::EngineSession {
        canvas,
        surface,
        renderer,
        server,
        host,
        device,
    } = engine.session();
    // Unified hardware presentation bypass policy (ADR-0291): Direct Scanout,
    // Overlay (above Primary), and Video Underlay (below Primary) are all
    // enabled by default and proven per commit by atomic `TEST_ONLY`. Set
    // `TESSERA_PRESENTATION_MODE=composite` to force GPU composition.
    let presentation_policy = tessera_primitives::PresentationPolicy::parse_env_value(
        std::env::var("TESSERA_PRESENTATION_MODE").ok().as_deref(),
    );
    host.set_presentation_policy(presentation_policy);
    let mut input_status =
        host.set_input_config(config.as_ref().map(|c| c.input.clone()).unwrap_or_default());
    // The backend has no keyboard device model; the runtime owns the
    // persisted repeat profile.
    input_status.keyboard = config
        .as_ref()
        .map(|c| c.input.keyboard)
        .unwrap_or_default();
    log::info!(
        "optics_gfx: native runtime {}; device created for {} backend; dma-buf {}",
        optics_gfx::version(),
        host.name(),
        if optics_gfx::dmabuf_supported(device) {
            "supported"
        } else {
            "unavailable"
        }
    );

    // Nested mode creates a Vulkan WSI swapchain. DRM mode creates an
    // exportable offscreen ring that the backend imports into KMS.
    let (w, h) = host.physical_size();
    log::info!(
        "{}: presentation target {w}x{h} (scale {})",
        host.name(),
        host.scale()
    );

    // Frozen-frame snapshot behind Aperture: allocated lazily
    // on the first trigger, reused across later sessions.
    let aperture_freeze = ApertureFreeze::new();
    // A requested presentation frame remains in mapped readback staging until
    // the main loop copies it into an owned CPU buffer.
    let pending_capture: Option<PendingCapture> = None;
    // PNG compression and file writes run here instead of pausing the
    // compositor frame thread after GPU readback.
    let capture_worker = CaptureWorker::spawn()?;
    let mut wallpaper_loader =
        WallpaperLoader::spawn(capture_worker.wake_handle(), std::sync::Arc::clone(device))?;
    wallpaper_loader.configure(
        config.as_ref(),
        config_path.as_deref(),
        host.physical_size(),
    );
    wallpaper_loader.start(false);
    // XDG cursor theme cache for the software cursor on direct KMS.
    let mut cursor_cache = cursor::CursorCache::default();
    cursor_cache.set_preferences(
        desktop_preferences.cursor_theme.clone(),
        desktop_preferences.cursor_size,
    );
    // `config` was loaded above, before the backend, so output policy also
    // applies before icons decode.
    let screenshot_dir = config
        .as_ref()
        .map(|c| std::path::PathBuf::from(&c.screenshot.save_dir))
        .unwrap_or_else(tessera_config::default_screenshot_dir);

    // Wayland server: accept client connections on its own socket. Created
    // before the icon pass so the effective output scale (backend-reported
    // geometry plus any `[[output]]` override) is known when icons decode.
    // Environment resolution is an entry-point concern (ADR-0147 D2):
    // the runtime directory is validated here and injected into the core,
    // which never reads the environment itself. A failure is fatal —
    // interaction-domain portals cannot work without a runtime directory.
    server.set_runtime_dir(tessera_env::runtime_dir()?);
    server.set_snapshot_allocator(tessera_composite::snapshot_allocator(
        std::sync::Arc::clone(device),
    ));
    // Only per-output DRM targets compose transformed outputs (ADR-0273);
    // elsewhere `[[output]] transform` is diagnosed but not applied.
    server.set_output_transforms_supported(host.name() == "drm");
    server.set_outputs(host.output_infos());
    server.set_color_pipeline(host.color_pipeline());
    server.set_output_color_pipelines(
        host.output_infos()
            .into_iter()
            .map(|output| {
                let pipeline = host.output_color_pipeline(&output.connector);
                (output.connector, pipeline)
            })
            .collect(),
    );
    server.set_output_dmabuf_scanout(host.output_dmabuf_scanout());
    log::info!("server: listening on WAYLAND_DISPLAY={}", server.socket());
    // Client commits and capture-worker completions share one pollable wakeup
    // fd. Capture post-processing can therefore leave the compositor fully
    // idle and still deliver a freshly encoded clipboard immediately, instead
    // of posing as animation until the one-second maintenance tick.
    capture_worker.register_server_wakeup_fd(server.event_loop_fd())?;
    capture_worker.register_server_wakeup_fd(server.retirement_wakeup_fd()?)?;
    host.set_wakeup_fd(capture_worker.wakeup_fd());
    // Publish the session environment now that the socket name is known, so
    // launched clients and D-Bus-activated services can connect back.
    session::publish(server.socket(), host.name() != "drm");
    // With `Type=notify` the unit is only considered started now: the
    // environment is exported and the Wayland socket is listening.
    session::notify_ready();
    if let Some(c) = config.as_ref() {
        server.set_output_policies(c.output_policies());
    }
    server.set_display_topology(configured_display_topology(config.as_ref()));
    // The effective scale the whole frame renders at: the primary output's
    // geometry after overrides, falling back to the host's own scale
    // (nested, where the host compositor owns scaling).
    let effective_scale = server
        .output_infos()
        .first()
        .map(|o| o.geometry.scale.as_f32())
        .filter(|s| *s > 0.0)
        .unwrap_or_else(|| host.scale());

    // A login session may already enforce RLIMIT_RTTIME before run_loop.
    // Keep unbounded XDG traversal and icon decoding off the realtime thread
    // even on the first scan. Builtins cover the first frame until the paced
    // texture upload publishes the catalog and its cache together.
    let icon_theme = desktop_preferences.icon_theme.clone();
    let icon_scale = effective_icon_scale(Some(effective_scale), host.scale());
    let launcher_apps = Vec::new();
    let icon_cache = build_builtin_icon_cache(device, icon_scale);
    let icon_snapshot = IconSnapshot::new();
    let catalog_wake = capture_worker.wake_handle();
    let app_scanner = Scanner::spawn(sched::mark_background, move || {
        capture::signal_completion(&catalog_wake);
    })?;
    let mut next_app_scan = std::time::Instant::now();
    queue_app_scan_parts(
        server,
        host,
        config.as_ref(),
        &app_scanner,
        &mut next_app_scan,
    );

    let bootstrap::ShellBootstrap {
        shell,
        keymap,
        gesture_map,
        preview_sandbox,
        clear,
        input_acc,
        frame_count,
        start,
        is_preview,
        keyboard_capture,
        pending_interaction_domain_capture,
        pending_window_capture,
        interaction_domain_processes,
        interaction_domain_render_targets,
        interaction_domain_damage_sequence,
    } = bootstrap::init_shell_and_chrome(
        device,
        host,
        server,
        config.as_ref(),
        &desktop_preferences,
        &launcher_apps,
        &icon_cache,
    )?;
    let mut shell = shell;
    let bootstrap::ProbesBootstrap {
        probes,
        config_worker,
        quit_requested,
    } = bootstrap::init_host_services(
        bootstrap::HostServiceArgs {
            server,
            host,
            config: config.as_ref(),
            config_source,
            desktop_preferences: &desktop_preferences,
            notif_queue: &notif_queue,
            capture_worker: &capture_worker,
            is_preview,
            input_status,
        },
        &mut shell,
    )?;
    let bootstrap::IpcBootstrap {
        ingress,
        journal,
        live,
        ipc,
        observations,
        settings_revision,
    } = bootstrap::init_ipc_and_ingress(
        config.as_ref(),
        &desktop_preferences,
        &notif_queue,
        preview_sandbox.as_ref(),
        &mut shell,
        &probes.system_status,
        &capture_worker,
        start,
    )?;
    // Start the policy client only after both the Wayland and IPC sockets are
    // published. It is supervised for the lifetime of this runtime and
    // inherits the exact session environment advertised above.
    let idle_process = session::IdleProcess::start(
        config
            .as_ref()
            .map(|config| config.idle.clone())
            .unwrap_or_default(),
        probes.system_status.power.on_battery,
        host.name() != "drm",
        ipc.is_some(),
        child_spawner::ChildSpawner::new(capture_worker.wake_handle())?,
    );
    // The desktop shell process (ADR-0297) is supervised for the lifetime of
    // this runtime; its first generation starts on the first iteration.
    let shell_process = shell_client::ShellProcess::new(child_spawner::ChildSpawner::new(
        capture_worker.wake_handle(),
    )?);
    // The configured Wayland input-method daemon (ADR-0307) receives a
    // pre-authenticated WAYLAND_SOCKET and is supervised for the lifetime of
    // this runtime.
    let input_method_process = input_method::InputMethodProcess::new(
        config
            .as_ref()
            .and_then(|config| config.input_method.effective_command())
            .map(<[String]>::to_vec),
        child_spawner::ChildSpawner::new(capture_worker.wake_handle())?,
    );
    let space_use = tessera_desktop::window::SpaceUse::default();
    let published_space_use = None;
    let windows = tessera_wayland::Derived::default();
    let all_windows = tessera_wayland::Derived::default();
    let last_ws_sig: Option<u64> = None;
    let last_interaction_domain_revision: Option<u64> = None;
    let last_outputs_revision: Option<u64> = None;
    let vblank_wait_groups: Vec<Vec<String>> = Vec::new();
    let previous_agent_suspended = false;
    let automatically_paused_interaction_domains = std::collections::BTreeSet::new();
    // Whether chrome reported a multi-frame animation in flight last frame.
    // While true the loop pumps non-blocking dispatches and renders at the
    // output's refresh cadence so the animation advances even with the
    // pointer still; once it rests the loop goes back to blocking on the
    // host event queue.
    let animating = false;
    // Pointer ownership at the end of the previous input batch. Keeping the
    // edge lets us send exactly one wl_pointer.leave when entering chrome and
    // synthesize motion before a click that returns to client content.
    let chrome_pointer_captured = false;
    // Synthetic pointer movement is independent of the nested host's physical
    // cursor. The next physical pointer event realigns the server before a
    // human button/axis event is delivered, preventing a click at stale
    // synthetic coordinates.
    let synthetic_pointer_active = false;
    let last_cursor_shape = 0u32;
    let last_cursor_hidden = false;
    let previous_render_at = std::time::Instant::now();
    let agent_activity_sequence = 0;

    // Log what was configured so a realtime-capable setup is auditable and a
    // degraded (unprivileged) fallback is visible instead of silent.
    log::info!(
        "compositor: realtime scheduling {} (frame_pin={:?}, rt_priority={}, fallback_nice={})",
        if sched_plan.realtime_enabled() {
            "enabled"
        } else {
            "disabled"
        },
        sched_plan.frame_cpu(),
        sched_plan.rt_priority(),
        sched_plan.nice_for(sched::ThreadRole::Frame),
    );

    let output_transforms_supported = host.name() == "drm";
    CompositorRuntime {
        feedback: feedback::Feedback::new(is_preview),
        notif_queue,
        config_path,
        config,
        sched_watchdog,
        frame_telemetry: tessera_composite::presentation::FrameTelemetry::new(),
        active_frame_profile: tessera_composite::presentation::FrameProfile::default(),
        gpu_timing: gpu_timing::GpuTiming::default(),
        device,
        host,
        surface,
        canvas,
        backdrop: backdrop::ChromeBackdrop::default(),
        freeze_backdrop: backdrop::ChromeBackdrop::default(),
        capture: CaptureState {
            aperture_freeze,
            pending_capture,
            capture_worker,
            streams: OutputStreams::new(),
            offscreen_damage: std::collections::HashMap::new(),
            stream_job_in_flight: false,
            screenshot_dir,
            pending_window_capture,
        },
        cursor_cache,
        server,
        catalog: AppCatalogState {
            icon_theme,
            icon_scale,
            launcher_apps,
            icon_cache,
            icon_upload: None,
            pending_catalog: None,
            icon_snapshot,
            next_app_scan,
            app_scanner,
        },
        shell,
        input_acc,
        gesture_map,
        swipe: None,
        renderer,
        interaction_domains: InteractionDomainState {
            interaction_domain_processes,
            interaction_domain_render_targets,
            pending_interaction_domain_capture,
            interaction_domain_damage_sequence,
            agent_activity_sequence,
            observations,
            previous_agent_suspended,
            automatically_paused_interaction_domains,
            last_interaction_domain_revision,
        },
        start,
        wallpaper: None,
        wallpaper_loader,
        wallpaper_reload_pending: false,
        clear,
        frame_count,
        retained_output_completions: RetainedOutputCompletions::default(),
        nested_completion: Some(Vec::new()),
        secure_presentation: SecurePresentation::default(),
        workspace_glow: workspace_glow::WorkspaceGlowState::new(start),
        last_ink_revision: 0,
        last_ink_bounds: Vec::new(),
        bypass: BypassState {
            scanout_telemetry: ScanoutTelemetry::new(),
            overlay_telemetry: tessera_composite::presentation::OverlayTelemetry::new(),
            presentation_policy,
            plane_state: tessera_composite::presentation::PerOutputPlaneState::default(),
            proof_cache: tessera_composite::presentation::PlaneProofCache::default(),
            underlay_activity: tessera_composite::presentation::UnderlayActivityTracker::default(),
            underlay_telemetry: tessera_composite::presentation::UnderlayTelemetry::new(),
            vrr_cursor_throttle: tessera_composite::presentation::VrrCursorThrottle::default(),
            last_submission_was_cursor_only: false,
        },
        output_targets: std::collections::BTreeMap::new(),
        output_target_failures: std::collections::BTreeMap::new(),
        pending_display_revert: None,
        output_content_types: std::collections::BTreeMap::new(),
        output_vrr: std::collections::BTreeMap::new(),
        output_transforms_supported,
        keyboard_capture,
        double_super: tessera_desktop::keybind::DoubleSuperDetector::new(),
        keymap,
        probes,
        config_worker,
        pending_settings: None,
        last_shell_dock: None,
        idle_process,
        shell_process,
        input_method_process,
        published_notifications_revision: None,
        quit_requested,
        ingress,
        desktop: DesktopRuntime::default(),
        prompts: PromptState::default(),
        ipc_idle_inhibits: IdleInhibits::default(),
        journal,
        live,
        ipc,
        windows,
        all_windows,
        space_use,
        published_space_use,
        last_ws_sig,
        last_outputs_revision,
        presentation_plan: Default::default(),
        vblank_wait_groups,
        damage: DamageTracking::default(),
        presentation: PresentationScheduler::new(),
        pending_frame: None,
        settings_revision,
        animating,
        chrome_pointer_captured,
        synthetic_pointer_active,
        last_cursor_shape,
        last_cursor_hidden,
        previous_render_at,
        _preview_sandbox: preview_sandbox,
    }
    .run_loop()
}
