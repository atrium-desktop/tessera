//! Declarative configuration for tessera.
//!
//! A single TOML file at `$XDG_CONFIG_HOME/tessera/config.toml` (defaulting to
//! `~/.config/tessera/config.toml`) is the source of truth for user-tunable
//! behavior. The file carries an explicit [`SUPPORTED_SCHEMA_VERSION`]; a
//! future-incompatible change bumps it and ships a migration note in the
//! CHANGELOG. The loader never silently ignores a problem: a malformed or
//! unsupported file is reported as structured [`Diagnostic`]s.
//!
//! The crate is pure: it depends on [`tessera_desktop`] for the shared keymap model
//! and name resolvers, and on `serde`/`toml` for the schema. It has no gfx,
//! optics-ui, or Wayland dependency, so it is unit-testable in isolation. See
//! [ADR-0026](../../docs/adr/0026-configuration-system.md).
//!
//! Live reload is mtime-based and driven by the caller's event loop: the
//! compositor polls [`ReloadWatcher::changed`] each frame (cheap; one
//! `stat`) and reloads when the file's modification time moves. A
//! filesystem-watcher thread would add threading complexity for no gain at
//! the low frequency a config file changes.

use std::io::Write;
use std::path::{Path, PathBuf};

use tessera_desktop::keybind::Keybind;
use tessera_desktop::keybind::Keymap;
pub use tessera_desktop::settings::AccentColor;
pub use tessera_desktop::settings::BatterySettings;
pub use tessera_desktop::settings::ColorScheme;
pub use tessera_desktop::settings::Contrast;
pub use tessera_desktop::settings::DesktopPreferences;
pub use tessera_desktop::settings::IdleSettings;
pub use tessera_desktop::settings::{Material, MaterialPowerPolicy};
pub use tessera_primitives::accessibility::{
    AccessibilityConfig, AccessibleAction, AccessibleNode, AccessibleRole, AccessibleState,
    DaltonismMode, KeyboardAccessibilityConfig, ScreenReaderConfig, SemanticTreeUpdate,
    VisualAccessibilityConfig,
};
use tessera_primitives::input::Mods;
use tessera_primitives::input::TouchpadConfig;
use tessera_primitives::input::TouchpadScrollMethod;
use toml_edit::DocumentMut;

mod migration;
pub use migration::{ConfigMigration, MigrationOutcome, migrate_file, migrate_text};

/// The schema `schema_version` this build understands. A file whose
/// `schema_version` differs is rejected with a precise diagnostic rather
/// than guessed at; bumping this is a real event documented in the CHANGELOG.
pub const SUPPORTED_SCHEMA_VERSION: u32 = 2;

/// The top-level configuration object, deserialized from the TOML file.
///
/// Sections are flat top-level fields; new milestones add fields here rather
/// than spreading behavior across environment variables. Every field is
/// [`Default`]-able so a partially specified file still loads.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Schema major version. Required; must equal
    /// [`SUPPORTED_SCHEMA_VERSION`]. Missing or mismatched versions are
    /// reported as diagnostics, never silently accepted.
    pub schema_version: u32,
    /// Global key bindings, an array-of-tables written `[[keybind]]` in the
    /// file. The TOML key is `keybind` (the array-of-tables convention); the
    /// Rust field is `keybinds` for readability. Resolved against the
    /// built-in defaults with [`Config::keymap`].
    #[serde(default, rename = "keybind")]
    pub keybinds: Vec<KeybindEntry>,

    /// Touchpad swipe bindings, an array-of-tables written `[[gesture]]` in
    /// the file. Resolved against the built-in defaults with
    /// [`Config::gesture_map`].
    #[serde(default, rename = "gesture")]
    pub gestures: Vec<GestureEntry>,

    /// Window rules, an array-of-tables written `[[window_rule]]`. Evaluated
    /// on first map; the first match applies (move to workspace, force a
    /// layout role). See [`tessera_desktop::window_rule::WindowRule`].
    #[serde(default, rename = "window_rule")]
    pub window_rules: Vec<tessera_desktop::window_rule::WindowRule>,

    /// Display topology policy (ADR-0243), written as a `[display]` table.
    #[serde(default)]
    pub display: DisplayConfig,

    /// Tiling policy parameters (ADR-0024), written as a `[layout]` table.
    #[serde(default)]
    pub layout: LayoutConfig,

    /// Dock configuration, written as a `[dock]` table. Controls which apps
    /// are pinned to the dock and which screen edge it anchors to.
    #[serde(default)]
    pub dock: DockConfig,

    /// Eight-zone Hot Zone trigger configuration (ADR-0254), written as a
    /// `[hot_zones]` table.
    #[serde(default)]
    pub hot_zones: HotZonesConfig,

    /// Desktop-wide UI and window-presentation policy, written as a `[ui]`
    /// table.
    #[serde(default)]
    pub ui: UiConfig,

    /// Physical input-device policy, written as an `[input]` table.
    #[serde(default)]
    pub input: InputConfig,

    /// Desktop wallpaper source and presentation mode. Environment overrides
    /// are resolved by the compositor runtime and take precedence over this
    /// persistent configuration.
    #[serde(default)]
    pub wallpaper: WallpaperConfig,

    /// Lock-screen presentation and its independently selected background,
    /// written as a `[lock_screen]` table.
    #[serde(default)]
    pub lock_screen: LockScreenConfig,

    /// Accessibility policy and visual/typing assistance, written as an `[accessibility]` table (ADR-0166).
    #[serde(default)]
    pub accessibility: AccessibilityConfig,

    /// Per-output display policy (ADR-0028), written as `[[output]]`
    /// array-of-tables. Each entry overrides the backend-reported mode,
    /// scale, position, transform, or primary-output selection for one connector.
    #[serde(default, rename = "output")]
    pub outputs: Vec<OutputConfig>,

    /// Agent authorization policy (ADR-0088). Capability ceilings for
    /// borrowing agents live in the compositor-held principal registry, not
    /// in this file; the old `[[agent.scope]]` declarations were removed in
    /// protocol v18.
    #[serde(default)]
    pub agent: AgentConfig,

    /// Durable security-audit storage policy, written as an `[audit]` table.
    #[serde(default)]
    pub audit: AuditConfig,

    /// IPC built-in scope process-identity policy (ADR-0128), written as an
    /// `[ipc]` table. Additive and optional; it needs no schema-version bump.
    #[serde(default)]
    pub ipc: IpcConfig,

    /// Default-deny process sandbox policy for applications launched inside
    /// Interaction Domains. Per-desktop-entry overrides are applied only to new launches.
    #[serde(default)]
    pub interaction_domain_sandbox: InteractionDomainSandboxConfig,

    /// Screenshot tool configuration, written as `[screenshot]`.
    #[serde(default)]
    pub screenshot: ScreenshotConfig,

    /// Desktop-wide appearance preference, written as `[appearance]`.
    /// Together with `[ui]`, this is resolved by the compositor into the
    /// single effective desktop-preferences snapshot.
    #[serde(default)]
    pub appearance: AppearanceConfig,

    /// Staged inactivity, locking, display-power, and suspend policy, written
    /// as `[idle]`.
    #[serde(default)]
    pub idle: IdleSettings,

    /// Low-battery warning thresholds, written as `[battery]`.
    #[serde(default)]
    pub battery: BatterySettings,

    /// Night light (scheduled color temperature), written as `[night_light]`.
    #[serde(default)]
    pub night_light: NightLightConfig,

    /// Wireless-display casting (ADR-0188, ADR-0192), written as `[cast]`.
    #[serde(default)]
    pub cast: CastConfig,

    /// Network service backend policy (ADR-0242), written as `[network]`.
    #[serde(default)]
    pub network: NetworkConfig,

    /// Compositor scheduling and realtime policy, written as a
    /// `[compositor]` table. Controls whether the frame loop is raised above
    /// the crowd (realtime priority / CPU pinning) so a `cargo build` cannot
    /// starve the desktop.
    #[serde(default)]
    pub compositor: CompositorConfig,
}

/// The `[network]` section: which live network service owns the host's
/// station networking (ADR-0242).
///
/// `auto` prefers Kestrel, then NetworkManager, and falls through to iwd
/// **only when higher-priority services are not running**. No service is
/// D-Bus-activated. An explicit name never falls back. The compositor does not
/// open any service: it passes this choice to `tessera-networkd`, which owns
/// the system D-Bus connection.
#[derive(Debug, Clone, PartialEq, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkConfig {
    /// The selected backend.
    #[serde(default)]
    pub backend: tessera_network::BackendChoice,
}

/// The source format validated end-to-end against the reference Skyworth A3F
/// sink: CEA 720p30 (`00000020`) with the sink's native/preferred fields. It is
/// a subset of that sink's `f9cf94a0` bitmap and a safe baseline for other
/// sinks; override `[cast] video_formats` when a sink does not offer 720p30.
pub const DEFAULT_CAST_VIDEO_FORMATS: &str =
    "38 00 01 01 00000020 00000000 00000000 00 0000 0000 00 none none";

/// The `[cast]` section: Miracast discovery and session policy (ADR-0192).
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CastConfig {
    /// The `wfd_video_formats` value the source advertises. Defaults to the
    /// hardware-validated 720p30 subset; empty refuses to start a session.
    #[serde(default = "default_cast_video_formats")]
    pub video_formats: String,
    /// Which frames the service sends.
    #[serde(default)]
    pub source: CastSource,
    /// Who opens the RTSP exchange. `source` drives the exchange and puts the
    /// SETUP trigger in M5 (required by the reference Android 9 sink); `sink`
    /// is Miracast's documented direction for sinks that speak first.
    #[serde(default)]
    pub opening: CastOpening,
    /// Share audio with the sink. Off by default: capturing the desktop's
    /// audio is an explicit privacy decision.
    #[serde(default)]
    pub audio: bool,
    /// Which PipeWire node to capture when `audio` is on.
    #[serde(default)]
    pub audio_source: CastAudioSource,
    /// AAC bitrate in kbit/s (32..=512).
    #[serde(default = "default_cast_audio_bitrate_kbps")]
    pub audio_bitrate_kbps: u32,
    /// Frame rate for the encoder (1..=120).
    #[serde(default = "default_cast_fps")]
    pub fps: u32,
    /// The source's RTSP control port; the sink connects to it (1024..=65535).
    #[serde(default = "default_cast_control_port")]
    pub control_port: u16,
    /// RTP port used when the sink names none (1024..=65535).
    #[serde(default = "default_cast_rtp_port")]
    pub rtp_port: u16,
    /// Discovery settle time in seconds (0..=60).
    #[serde(default = "default_cast_settle_seconds")]
    pub settle_seconds: u64,
    /// How long to wait for the sink to connect and complete the session
    /// (1..=600 seconds).
    #[serde(default = "default_cast_session_timeout_seconds")]
    pub session_timeout_seconds: u64,
}

/// The source selection for a cast session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CastSource {
    /// Live desktop through the `ScreenCast` portal and VA-API.
    #[default]
    Desktop,
    /// The self-contained H.264 test pattern.
    Pattern,
}

impl CastSource {
    /// The wire name the service binary accepts.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Pattern => "pattern",
        }
    }
}

/// Who opens the RTSP control exchange.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CastOpening {
    /// The sink connects and sends the first `OPTIONS` (Miracast's documented
    /// direction).
    Sink,
    /// The source sends the first `OPTIONS` and drives
    /// `GET_PARAMETER`/`SET_PARAMETER` (with the SETUP trigger in M5).
    #[default]
    Source,
}

impl CastOpening {
    /// The wire name the service binary accepts.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sink => "sink",
            Self::Source => "source",
        }
    }
}

/// Which PipeWire node the caster captures for WFD audio.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CastAudioSource {
    /// The default sink's monitor: the audio the desktop is playing.
    #[default]
    System,
    /// The default source: the microphone.
    Microphone,
}

impl CastAudioSource {
    /// The wire name the service binary accepts.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Microphone => "microphone",
        }
    }
}

fn default_cast_video_formats() -> String {
    DEFAULT_CAST_VIDEO_FORMATS.to_owned()
}
fn default_cast_fps() -> u32 {
    30
}
fn default_cast_audio_bitrate_kbps() -> u32 {
    128
}
fn default_cast_control_port() -> u16 {
    7236
}
fn default_cast_rtp_port() -> u16 {
    19_000
}
fn default_cast_settle_seconds() -> u64 {
    4
}
fn default_cast_session_timeout_seconds() -> u64 {
    60
}

impl Default for CastConfig {
    fn default() -> Self {
        Self {
            video_formats: default_cast_video_formats(),
            source: CastSource::Desktop,
            opening: CastOpening::Source,
            audio: false,
            audio_source: CastAudioSource::System,
            audio_bitrate_kbps: default_cast_audio_bitrate_kbps(),
            fps: default_cast_fps(),
            control_port: default_cast_control_port(),
            rtp_port: default_cast_rtp_port(),
            settle_seconds: default_cast_settle_seconds(),
            session_timeout_seconds: default_cast_session_timeout_seconds(),
        }
    }
}

impl CastConfig {
    fn validate(&self) -> Vec<Diagnostic> {
        let mut diagnostics = Vec::new();
        if !(1..=120).contains(&self.fps) {
            diagnostics.push(Diagnostic::new(
                Some("cast.fps".into()),
                "must be between 1 and 120",
            ));
        }
        if !(32..=512).contains(&self.audio_bitrate_kbps) {
            diagnostics.push(Diagnostic::new(
                Some("cast.audio_bitrate_kbps".into()),
                "must be between 32 and 512",
            ));
        }
        for (field, port) in [
            ("cast.control_port", self.control_port),
            ("cast.rtp_port", self.rtp_port),
        ] {
            if port < 1024 {
                diagnostics.push(Diagnostic::new(
                    Some(field.into()),
                    "must be an unprivileged port (1024..=65535)",
                ));
            }
        }
        if self.settle_seconds > 60 {
            diagnostics.push(Diagnostic::new(
                Some("cast.settle_seconds".into()),
                "must be 60 or less",
            ));
        }
        if !(1..=600).contains(&self.session_timeout_seconds) {
            diagnostics.push(Diagnostic::new(
                Some("cast.session_timeout_seconds".into()),
                "must be between 1 and 600",
            ));
        }
        if self.video_formats.len() > 1024 {
            diagnostics.push(Diagnostic::new(
                Some("cast.video_formats".into()),
                "must be at most 1024 bytes",
            ));
        }
        if self
            .video_formats
            .bytes()
            .any(|byte| matches!(byte, b'\r' | b'\n' | 0) || !(0x20..=0x7e).contains(&byte))
        {
            diagnostics.push(Diagnostic::new(
                Some("cast.video_formats".into()),
                "must be printable ASCII without CR, LF, or NUL",
            ));
        }
        diagnostics
    }
}

/// The `[night_light]` section: scheduled display color temperature. When
/// active, the compositor warms the outputs by programming per-CRTC gamma
/// tables — a pixel-free adjustment independent of the render pipeline.
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NightLightConfig {
    /// Master switch. With no `start`/`end` schedule, enabling warms the
    /// outputs immediately and permanently.
    #[serde(default)]
    pub enable: bool,
    /// Color temperature in Kelvin while active (1000..=10000). Lower is
    /// warmer; 6500 is neutral daylight.
    #[serde(default = "default_night_light_temperature")]
    pub temperature: i32,
    /// Fade-in start, local `"HH:MM"`. Requires `end`.
    #[serde(default)]
    pub start: Option<String>,
    /// Fade-out start (return to neutral), local `"HH:MM"`. Requires
    /// `start`. An overnight window (start > end) is honored.
    #[serde(default)]
    pub end: Option<String>,
    /// Fade duration in seconds between neutral and `temperature`.
    #[serde(default = "default_night_light_fade")]
    pub fade_seconds: i32,
}

fn default_night_light_temperature() -> i32 {
    4000
}

fn default_night_light_fade() -> i32 {
    20 * 60
}

impl Default for NightLightConfig {
    fn default() -> NightLightConfig {
        NightLightConfig {
            enable: false,
            temperature: default_night_light_temperature(),
            start: None,
            end: None,
            fade_seconds: default_night_light_fade(),
        }
    }
}

/// The `[compositor]` section: presentation-process scheduling and frame-loop
/// protection.
///
/// The compositor's frame loop runs on a single event-loop thread. Under a
/// CPU-saturating workload (a `cargo build`, a desktop-app scan) an
/// unpinned, normal-priority thread is starved and the whole desktop
/// stutters. These knobs apply the display-server best-practice schedule:
/// raise the frame thread's priority and pin it to a dedicated CPU.
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompositorConfig {
    /// Master switch for the whole scheduling layer. `true` (the default)
    /// raises the frame loop's priority and pins it to a dedicated CPU so a
    /// CPU-saturating workload cannot starve the desktop; on kernels or
    /// sandboxes where realtime is not possible the frame loop degrades
    /// gracefully to the inherited scheduling class (logged, never fatal).
    /// Set `false` to leave the frame loop at the process's inherited
    /// scheduling class unconditionally.
    #[serde(default = "default_compositor_realtime")]
    pub realtime: bool,

    /// Real-time scheduling for the frame loop.
    #[serde(default)]
    pub scheduling: SchedulingConfig,
}

fn default_compositor_realtime() -> bool {
    true
}

impl Default for CompositorConfig {
    fn default() -> Self {
        Self {
            realtime: default_compositor_realtime(),
            scheduling: SchedulingConfig::default(),
        }
    }
}

/// The `[compositor.scheduling]` sub-table: concrete realtime and pinning
/// parameters.
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SchedulingConfig {
    /// Pin the frame loop to its own logical CPU (`pin_cpu` selects which;
    /// default: the auto-detected preferred performance core). Background
    /// threads fan out across the rest. **Off by default.**
    ///
    /// The frame loop is one serial thread whose single frame is a burst of
    /// CPU work — scene observation, layout, draw encoding — and a one-CPU
    /// affinity mask removes the scheduler's ability to give that burst a
    /// second core when it needs one. The protection the loop actually needs
    /// from a `cargo build` is its priority (`realtime`/`frame_nice`), which
    /// applies to whichever core it runs on. Pin when the loop's own worst
    /// case has been measured to fit one core and jitter matters more than
    /// throughput; leave it off otherwise.
    #[serde(default = "default_pin_frame")]
    pub pin_frame: bool,

    /// The logical CPU index to dedicate to the frame loop when `pin_frame`
    /// is on. `None` (the default) auto-selects the preferred performance
    /// core.
    #[serde(default)]
    pub pin_cpu: Option<usize>,

    /// The `SCHED_FIFO`/`SCHED_RR` priority level (1..=99). Lower than the
    /// kernel's internal CRITICAL tasks so the compositor never stacks above
    /// them. Default 10 (a modest realtime level; read the systemd unit's
    /// `LimitRTPRIO` must grant at least this).
    #[serde(default = "default_rt_priority")]
    pub rt_priority: u8,

    /// `nice` for the frame thread (`-20..=19`). Applied in **both**
    /// scheduling classes: it is the only protection a session that never
    /// gets a realtime slot has, so a nested or unprivileged session still
    /// wins against a compile. Default `-10`.
    #[serde(default = "default_frame_nice")]
    pub frame_nice: i32,

    /// How long (milliseconds) the frame loop may stall past a deadbeat before
    /// the compositor logs a scheduling-stall warning. Default `100`.
    #[serde(default = "default_watchdog_ms")]
    pub watchdog_ms: u64,

    /// How much of the process's memory to lock against swapping (ADR-0280).
    ///
    /// `"current"` (the default) locks what is resident at startup, which is
    /// the frame path's hot set. `"all"` also locks every future allocation —
    /// a process-wide commitment that removes the kernel's ability to reclaim
    /// this process's pages, which is the wrong trade while a compile is
    /// ballooning the page cache. `"off"` locks nothing.
    #[serde(default)]
    pub memory_lock: MemoryLockConfig,
}

/// The `[compositor.scheduling] memory_lock` value.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MemoryLockConfig {
    /// `mlockall(MCL_CURRENT)` — the resident hot set only.
    #[default]
    Current,
    /// `mlockall(MCL_CURRENT | MCL_FUTURE)` — every future page too.
    All,
    /// No memory locking.
    Off,
}

fn default_pin_frame() -> bool {
    false
}
fn default_rt_priority() -> u8 {
    10
}
fn default_frame_nice() -> i32 {
    -10
}
fn default_watchdog_ms() -> u64 {
    100
}

impl Default for SchedulingConfig {
    fn default() -> Self {
        Self {
            pin_frame: default_pin_frame(),
            pin_cpu: None,
            rt_priority: default_rt_priority(),
            frame_nice: default_frame_nice(),
            watchdog_ms: default_watchdog_ms(),
            memory_lock: MemoryLockConfig::default(),
        }
    }
}

/// The `[appearance]` section: desktop-wide visual and typography policy.
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppearanceConfig {
    /// Preferred color scheme. `system` (the default) advertises no
    /// preference; `dark` and `light` map to the portal `color-scheme`
    /// values 1 and 2.
    #[serde(default)]
    pub color_scheme: ColorScheme,
    /// Optional sRGB accent color in canonical `#RRGGBB` form. Omission
    /// means no accent-color preference.
    #[serde(default)]
    pub accent_color: Option<String>,
    /// Normal or high visual contrast.
    #[serde(default)]
    pub contrast: Contrast,
    /// The material chrome surfaces are drawn in: `opaque` (the default),
    /// `translucent`, `frosted` or `liquid-glass` (ADR-0252). This is a
    /// preference; the compositor may draw a cheaper material when the
    /// renderer or an accessibility setting caps it.
    #[serde(default)]
    pub material: Material,
    /// `[appearance.material_power]`: the automatic power ceilings on
    /// `material`: `on_battery`, `low_battery` (below
    /// `low_battery_percent`) and `power_saver`, each the most expensive
    /// material drawn in that state.
    #[serde(default)]
    pub material_power: MaterialPowerPolicy,
    /// GTK/Pango-style proportional interface font description.
    #[serde(default)]
    pub font_name: Option<String>,
    /// GTK/Pango-style monospace font description.
    #[serde(default)]
    pub monospace_font_name: Option<String>,
    /// UI text scaling multiplier.
    #[serde(default)]
    pub text_scale: Option<f64>,
}

/// The composition used by the first-party lock screen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LockScreenStyle {
    /// Clock and credentials share a centered, portrait-friendly column.
    Centered,
    /// Full-bleed artwork with peripheral clock and lower-right credentials.
    #[default]
    Cinematic,
    /// Nostalgic "stop-screen" lock: flat signature blue, a sad face, a
    /// percentage spinner, and a QR-free support block. The background
    /// configuration is ignored; the style always paints its own blue.
    Bsod,
}

/// Source type for the lock screen's background. This is intentionally
/// independent from [`WallpaperConfig`]: selecting a lock image must never
/// mutate or implicitly inherit the desktop wallpaper.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LockScreenBackgroundMode {
    /// The Tessera-provided lock artwork compiled into the lock client.
    #[default]
    Builtin,
    /// A flat color, useful for restrained or high-contrast installations.
    Solid,
    /// A user-selected static image decoded by the wallpaper engine.
    Image,
}

/// The `[lock_screen.background]` section.
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockScreenBackgroundConfig {
    #[serde(default)]
    pub mode: LockScreenBackgroundMode,
    /// Image path for `image` mode. Relative paths resolve beside
    /// `config.toml`.
    #[serde(default)]
    pub source: Option<String>,
    /// Solid background in `#RRGGBB` form. Omission uses the scheme-aware
    /// built-in solid.
    #[serde(default)]
    pub color: Option<String>,
    /// Strength of the legibility scrim placed over artwork.
    #[serde(default = "default_lock_screen_dim")]
    pub dim: f32,
}

const fn default_lock_screen_dim() -> f32 {
    0.28
}

impl Default for LockScreenBackgroundConfig {
    fn default() -> Self {
        Self {
            mode: LockScreenBackgroundMode::Builtin,
            source: None,
            color: None,
            dim: default_lock_screen_dim(),
        }
    }
}

/// The `[lock_screen]` section.
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockScreenConfig {
    #[serde(default)]
    pub style: LockScreenStyle,
    #[serde(default)]
    pub background: LockScreenBackgroundConfig,
}

/// The `[agent]` section (ADR-0088): runtime authorization policy for
/// capability-borrowing agents. Capability ceilings live in the
/// compositor-held principal registry, not in configuration; the named
/// `[[agent.scope]]` declarations from ADR-0034 were removed in protocol
/// v18 and are rejected here as unknown fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentConfig {
    /// Strip privileged capabilities from connections that neither present a
    /// built-in scope nor pair as an agent. Defaults to `true`; owner tools
    /// use an explicit built-in scope instead of ambient privilege.
    #[serde(default = "default_true")]
    pub lockdown: bool,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self { lockdown: true }
    }
}

/// The `[audit]` section: hard storage and checkpoint bounds for the durable
/// The `[audit]` section (ADR-0260): bounded capacity for the in-memory
/// observability event bus ring buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuditConfig {
    /// Maximum number of events retained in the in-memory FIFO ring buffer.
    #[serde(default = "default_audit_capacity")]
    pub capacity: usize,
}

fn default_audit_capacity() -> usize {
    4_096
}

impl Default for AuditConfig {
    fn default() -> Self {
        Self {
            capacity: default_audit_capacity(),
        }
    }
}

/// The `[ipc]` section (ADR-0128): process-identity policy for the built-in
/// IPC scopes. Every field defaults so a partial table still loads.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IpcConfig {
    /// Executable allowlists for the built-in IPC scopes, written
    /// `[ipc.scope_executables]`, e.g.
    ///
    /// ```toml
    /// [ipc.scope_executables]
    /// atrium-portal = ["/opt/tessera/bin/xdg-desktop-portal-atrium"]
    /// tessera-owner-admin = ["/usr/bin/tessera"]
    /// ```
    ///
    /// A scope named here REPLACES its compiled-in default allowlist: only
    /// a peer whose canonicalized `/proc/<pid>/exe` appears in the list may
    /// claim the scope. An empty list refuses every claim — the mapping is
    /// fail-closed by construction. A scope absent from the table keeps its
    /// compiled-in defaults.
    #[serde(default)]
    pub scope_executables: std::collections::HashMap<String, Vec<PathBuf>>,
}

fn default_true() -> bool {
    true
}

/// The `[interaction_domain_sandbox]` policy and `[[interaction_domain_sandbox.app]]` overrides.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InteractionDomainSandboxConfig {
    #[serde(default = "default_interaction_domain_memory_mib")]
    pub memory_max_mib: u64,
    #[serde(default = "default_interaction_domain_pids")]
    pub pids_max: u32,
    #[serde(default = "default_interaction_domain_cpu_weight")]
    pub cpu_weight: u16,
    #[serde(default, rename = "app")]
    pub apps: Vec<InteractionDomainSandboxAppConfig>,
}

impl Default for InteractionDomainSandboxConfig {
    fn default() -> Self {
        Self {
            memory_max_mib: default_interaction_domain_memory_mib(),
            pids_max: default_interaction_domain_pids(),
            cpu_weight: default_interaction_domain_cpu_weight(),
            apps: Vec::new(),
        }
    }
}

impl InteractionDomainSandboxConfig {
    pub fn policy_for(&self, desktop_id: &str) -> InteractionDomainSandboxPolicy {
        let mut memory_max_mib = self.memory_max_mib;
        let mut pids_max = self.pids_max;
        let mut cpu_weight = self.cpu_weight;

        for app in self.apps.iter().filter(|app| app.desktop_id == desktop_id) {
            if let Some(value) = app.memory_max_mib {
                memory_max_mib = value;
            }
            if let Some(value) = app.pids_max {
                pids_max = value;
            }
            if let Some(value) = app.cpu_weight {
                cpu_weight = value;
            }
        }

        InteractionDomainSandboxPolicy {
            memory_max_bytes: memory_max_mib * 1024 * 1024,
            pids_max,
            cpu_weight,
        }
    }
}

/// One exact desktop-entry override. Omitted fields inherit the enclosing
/// `[interaction_domain_sandbox]` resource-budget value.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InteractionDomainSandboxAppConfig {
    pub desktop_id: String,
    #[serde(default)]
    pub memory_max_mib: Option<u64>,
    #[serde(default)]
    pub pids_max: Option<u32>,
    #[serde(default)]
    pub cpu_weight: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InteractionDomainSandboxPolicy {
    pub memory_max_bytes: u64,
    pub pids_max: u32,
    pub cpu_weight: u16,
}

fn default_interaction_domain_memory_mib() -> u64 {
    8192
}

fn default_interaction_domain_pids() -> u32 {
    1024
}

fn default_interaction_domain_cpu_weight() -> u16 {
    100
}

/// The `[screenshot]` section. Controls where interactive and IPC screenshots
/// are saved when no explicit path is supplied.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenshotConfig {
    /// Directory to write screenshots into. Defaults to
    /// `$XDG_PICTURES_DIR/screenshots`, resolved through `user-dirs.dirs`.
    #[serde(default = "default_screenshot_save_dir")]
    pub save_dir: String,
    /// Include the physical-seat cursor in saved screenshots. This defaults
    /// to true for the desktop screenshot UX and does not change output-
    /// capture or screencast IPC policy.
    #[serde(default = "default_screenshot_include_cursor")]
    pub include_cursor: bool,
}

/// Standard XDG config directory: `$XDG_CONFIG_HOME`, falling back to `~/.config`.
pub fn xdg_config_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
}

/// The home directory, or `None` when `$HOME` is unset or empty.
fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|home| !home.as_os_str().is_empty())
}

/// Path of the XDG user-directories file: `$XDG_CONFIG_HOME/user-dirs.dirs`,
/// falling back to `~/.config/user-dirs.dirs`.
pub fn xdg_user_dirs_file() -> Option<PathBuf> {
    xdg_config_dir().map(|dir| dir.join("user-dirs.dirs"))
}

/// Resolve one XDG user directory such as `XDG_PICTURES_DIR` or
/// `XDG_DESKTOP_DIR`.
///
/// `user-dirs.dirs` is the authoritative source for the localized user
/// directories (`xdg-user-dirs-update` rewrites it whenever the locale or the
/// user's choice changes), so a user who keeps pictures in `$HOME/pictures`
/// gets that directory rather than a hard-coded `$HOME/Pictures`. The file is
/// shell syntax, so `$HOME`/`${HOME}` are expanded and an unquoted relative
/// value is taken relative to the home directory. Values referencing any other
/// variable, and entries that cannot be made absolute, yield `None`.
pub fn xdg_user_dir(key: &str) -> Option<PathBuf> {
    let contents = std::fs::read_to_string(xdg_user_dirs_file()?).ok()?;
    user_dir_from(&contents, key, home_dir().as_deref())
}

/// Pure `user-dirs.dirs` lookup used by [`xdg_user_dir`]. Later assignments
/// win, mirroring the shell sourcing of the file.
fn user_dir_from(contents: &str, key: &str, home: Option<&Path>) -> Option<PathBuf> {
    contents.lines().rev().find_map(|line| {
        let line = line.trim();
        let line = line.strip_prefix("export ").unwrap_or(line);
        let (name, value) = line.split_once('=')?;
        if name.trim() != key {
            return None;
        }
        expand_user_dir_value(value, home)
    })
}

/// Expand one `user-dirs.dirs` value into a path.
fn expand_user_dir_value(value: &str, home: Option<&Path>) -> Option<PathBuf> {
    let value = value.trim();
    // `xdg-user-dirs-update` quotes every value; take the quoted span so a
    // trailing `#` comment cannot leak into the path.
    let value = match value.strip_prefix('"') {
        Some(rest) => rest.split('"').next().unwrap_or_default(),
        None => value.split([' ', '\t', '#']).next()?,
    };
    if value.is_empty() {
        return None;
    }
    let Some(home) = home else {
        // Without `$HOME` only a literal absolute path is usable.
        if value.contains('$') {
            return None;
        }
        let path = PathBuf::from(value);
        return path.is_absolute().then_some(path);
    };
    let home_text = home.to_string_lossy();
    let expanded = value
        .replace("${HOME}", &home_text)
        .replace("$HOME", &home_text);
    if expanded.contains('$') {
        // Some other variable (`$XDG_DATA_HOME`, …): refuse to guess.
        return None;
    }
    let path = PathBuf::from(expanded);
    Some(if path.is_absolute() {
        path
    } else {
        home.join(path)
    })
}

/// Standard XDG pictures directory: `XDG_PICTURES_DIR` from `user-dirs.dirs`,
/// then the `$XDG_PICTURES_DIR` environment variable (kept for setups that
/// never wrote the file), then `~/Pictures`.
pub fn xdg_picture_dir() -> Option<PathBuf> {
    xdg_user_dir("XDG_PICTURES_DIR")
        .or_else(|| std::env::var_os("XDG_PICTURES_DIR").map(PathBuf::from))
        .or_else(|| home_dir().map(|home| home.join("Pictures")))
}

/// Default screenshot directory from the XDG user Pictures directory,
/// falling back to `~/Pictures/screenshots` and then
/// `<current-directory>/screenshots`.
pub fn default_screenshot_dir() -> PathBuf {
    xdg_picture_dir()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default())
        .join("screenshots")
}

fn default_screenshot_save_dir() -> String {
    default_screenshot_dir().to_string_lossy().into_owned()
}

const fn default_screenshot_include_cursor() -> bool {
    true
}

impl Default for ScreenshotConfig {
    fn default() -> Self {
        Self {
            save_dir: default_screenshot_save_dir(),
            include_cursor: default_screenshot_include_cursor(),
        }
    }
}

/// The `[dock]` section. `pinned` lists the apps to keep on the dock in order;
/// each value matches an enumerated `.desktop` entry by its id, desktop-file
/// stem, `StartupWMClass`, or icon name (case-insensitive). An empty list keeps
/// the dock free of persistent application tiles by default. `autopopulate`
/// remains available as an explicit opt-in for selecting the first handful of
/// apps that have usable icons. Once the user pins or unpins an app from the
/// dock's context menu, `autopopulate` is written as `false` so the persisted
/// list is the sole source of truth. `position` selects the screen edge the
/// dock anchors to (top, bottom, left, or right); it defaults to `bottom`.
/// `minimize_animation` selects the effect played when a window minimizes
/// into its dock tile (`genie`, `scale`, or `suck`); it defaults to `genie`.
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DockConfig {
    #[serde(default)]
    pub pinned: Vec<String>,
    #[serde(default)]
    pub autopopulate: bool,
    #[serde(default)]
    pub autohide: bool,
    #[serde(default = "default_dock_autohide_timeout")]
    pub autohide_timeout: f32,
    /// Deprecated and ignored since ADR-0254: the Dock's reveal dwell is now
    /// `[hot_zones] hover_dwell_ms`. Still accepted so existing files keep
    /// loading; `Some` means the key is present, and the compositor logs a
    /// deprecation warning naming its replacement.
    #[serde(default)]
    pub autohide_dwell: Option<f32>,
    #[serde(default)]
    pub position: tessera_desktop::dock::DockPosition,
    #[serde(default)]
    pub minimize_animation: tessera_desktop::dock::MinimizeAnimationStyle,
}

impl Default for DockConfig {
    fn default() -> Self {
        Self {
            pinned: Vec::new(),
            autopopulate: false,
            autohide: false,
            autohide_timeout: default_dock_autohide_timeout(),
            autohide_dwell: None,
            position: tessera_desktop::dock::DockPosition::default(),
            minimize_animation: tessera_desktop::dock::MinimizeAnimationStyle::default(),
        }
    }
}

fn default_dock_autohide_timeout() -> f32 {
    0.50
}

/// One user-configured Hot Zone binding entry under `[[hot_zones.binding]]` (ADR-0254).
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HotZoneBindingConfig {
    pub slot: tessera_desktop::hot_zone::HotZoneSlot,
    pub target: tessera_desktop::hot_zone::HotZoneTarget,
    /// Optional trigger mode override; defaults to the target component's
    /// declared `default_trigger`.
    #[serde(default)]
    pub trigger: Option<tessera_desktop::hot_zone::HotZoneTrigger>,
}

/// The `[hot_zones]` section: eight-zone screen perimeter triggers (ADR-0254).
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HotZonesConfig {
    /// Pointer proximity radius (logical pixels) within which bound Hot Zones
    /// reveal their bezel-flush affordance.
    #[serde(default = "default_hot_zone_proximity_px")]
    pub proximity_px: f32,
    /// Continuous dwell duration (ms) for `Hover`-triggered slots.
    #[serde(default = "default_hot_zone_hover_dwell_ms")]
    pub hover_dwell_ms: u32,
    /// Explicit slot-to-component bindings (`[[hot_zones.binding]]`). When
    /// `None`, the compositor uses the default four-surface mapping seeded
    /// with `[dock] position`.
    #[serde(default, rename = "binding")]
    pub bindings: Option<Vec<HotZoneBindingConfig>>,
}

impl Default for HotZonesConfig {
    fn default() -> Self {
        Self {
            proximity_px: default_hot_zone_proximity_px(),
            hover_dwell_ms: default_hot_zone_hover_dwell_ms(),
            bindings: None,
        }
    }
}

fn default_hot_zone_proximity_px() -> f32 {
    tessera_desktop::hot_zone::DEFAULT_HOT_ZONE_PROXIMITY_PX
}

fn default_hot_zone_hover_dwell_ms() -> u32 {
    tessera_desktop::hot_zone::DEFAULT_HOT_ZONE_HOVER_DWELL_MS
}

impl HotZonesConfig {
    /// Resolve into a validated runtime [`tessera_desktop::hot_zone::HotZonePolicy`].
    #[must_use]
    pub fn resolve(
        &self,
        dock_position: tessera_desktop::dock::DockPosition,
    ) -> tessera_desktop::hot_zone::HotZonePolicy {
        let mut policy = match &self.bindings {
            Some(entries) => tessera_desktop::hot_zone::HotZonePolicy {
                proximity_px: self.proximity_px,
                hover_dwell_ms: self.hover_dwell_ms,
                bindings: entries
                    .iter()
                    .map(|entry| tessera_desktop::hot_zone::HotZoneBinding {
                        slot: entry.slot,
                        target: entry.target,
                        trigger: entry
                            .trigger
                            .unwrap_or_else(|| entry.target.capability().default_trigger),
                    })
                    .collect(),
            },
            None => {
                let mut defaults =
                    tessera_desktop::hot_zone::HotZonePolicy::with_dock_position(dock_position);
                defaults.proximity_px = self.proximity_px;
                defaults.hover_dwell_ms = self.hover_dwell_ms;
                defaults
            }
        };
        policy.proximity_px = policy.proximity_px.clamp(
            tessera_desktop::hot_zone::MIN_HOT_ZONE_PROXIMITY_PX,
            tessera_desktop::hot_zone::MAX_HOT_ZONE_PROXIMITY_PX,
        );
        policy
    }

    fn validate(&self, dock_position: tessera_desktop::dock::DockPosition) -> Vec<Diagnostic> {
        let mut diagnostics = Vec::new();
        if !self.proximity_px.is_finite()
            || !(tessera_desktop::hot_zone::MIN_HOT_ZONE_PROXIMITY_PX
                ..=tessera_desktop::hot_zone::MAX_HOT_ZONE_PROXIMITY_PX)
                .contains(&self.proximity_px)
        {
            diagnostics.push(Diagnostic::new(
                Some("hot_zones.proximity_px".into()),
                "must be between 12.0 and 240.0",
            ));
        }
        if !(20..=2000).contains(&self.hover_dwell_ms) {
            diagnostics.push(Diagnostic::new(
                Some("hot_zones.hover_dwell_ms".into()),
                "must be between 20 and 2000",
            ));
        }
        if let Err(err) = self.resolve(dock_position).validate() {
            match err {
                tessera_desktop::hot_zone::HotZoneValidationError::DuplicateSlot { slot } => {
                    diagnostics.push(Diagnostic::new(
                        Some("hot_zones.binding".into()),
                        format!("duplicate hot-zone slot '{}'", slot.name()),
                    ));
                }
                tessera_desktop::hot_zone::HotZoneValidationError::UnsupportedSlot {
                    target,
                    slot,
                } => {
                    diagnostics.push(Diagnostic::new(
                        Some("hot_zones.binding".into()),
                        format!(
                            "component '{}' cannot be mounted on hot-zone slot '{}'",
                            target.name(),
                            slot.name()
                        ),
                    ));
                }
                tessera_desktop::hot_zone::HotZoneValidationError::DuplicateDockBinding => {
                    diagnostics.push(Diagnostic::new(
                        Some("hot_zones.binding".into()),
                        "only one hot-zone slot may bind the dock",
                    ));
                }
            }
        }
        diagnostics
    }
}

/// The `[ui]` section: desktop-wide UI and window-presentation policy
/// (ADR-0029 and ADR-0063).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiConfig {
    /// Accessibility reduced-motion switch. When true, every chrome and optics-ui
    /// transition resolves to its end state in at most one frame — no fades,
    /// springs, or slides (ADR-0029). Individual effects do not override it.
    #[serde(default)]
    pub reduced_motion: bool,
    /// Freedesktop application icon theme name for shell chrome such as the
    /// launcher and Dock. `$TESSERA_ICON_THEME` is an explicit startup
    /// override; no other desktop's settings database is consulted.
    #[serde(default)]
    pub icon_theme: Option<String>,
    /// XDG cursor theme name for the software cursor on direct display.
    /// `$XCURSOR_THEME` wins when set; this is the session-independent
    /// fallback (bare TTY sessions usually have no cursor env vars).
    #[serde(default)]
    pub cursor_theme: Option<String>,
    /// Cursor size in logical pixels. `$XCURSOR_SIZE` wins when set.
    #[serde(default)]
    pub cursor_size: Option<u32>,
    /// Window-decoration ownership. `borderless` keeps controls in
    /// compositor gestures and shell surfaces without per-window title bars;
    /// `client-side` asks applications to draw their own frames.
    #[serde(default)]
    pub window_decorations: tessera_desktop::window::DecorationPolicy,
    /// Compositor drop-shadow style for floating windows (ADR-0139):
    /// `none`, `resize` (the historic 4-px stroke), or `soft` (a blurred
    /// shadow through the Optics shadow operator).
    #[serde(default)]
    pub window_shadow: tessera_desktop::window::WindowShadowStyle,
}

/// The `[input]` section: keyboard, mouse, and touchpad policy, shared with
/// the settings UI and backends as [`tessera_primitives::input::InputConfig`].
pub type InputConfig = tessera_primitives::input::InputConfig;

/// The wallpaper rendering strategy selected by [`WallpaperConfig`]. Keeping
/// the four user-facing modes explicit prevents source-specific options from
/// accumulating as ambiguous combinations of booleans.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WallpaperMode {
    #[default]
    Image,
    Video,
    #[serde(rename = "3d")]
    ThreeD,
    Parallax,
}

/// One image in a parallax wallpaper, ordered from farthest to nearest.
/// `depth` is normalized: `0.0` remains fixed and `1.0` receives the full
/// configured pointer displacement.
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WallpaperLayerConfig {
    pub path: String,
    pub depth: f32,
}

/// The `[wallpaper]` section.
///
/// Image and video modes use `source`; 3D uses `source` for `builtin` or a
/// `.glb` and may place it over `background`; parallax uses two to eight
/// `[[wallpaper.layer]]` images. Relative paths are resolved beside the
/// configuration file by the compositor.
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WallpaperConfig {
    #[serde(default)]
    pub mode: WallpaperMode,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default = "default_wallpaper_max_shift")]
    pub max_shift: f32,
    #[serde(default = "default_wallpaper_transition_ms")]
    pub transition_ms: u32,
    #[serde(default, rename = "layer")]
    pub layers: Vec<WallpaperLayerConfig>,
}

const fn default_wallpaper_max_shift() -> f32 {
    32.0
}

const fn default_wallpaper_transition_ms() -> u32 {
    240
}

impl Default for WallpaperConfig {
    fn default() -> Self {
        Self {
            mode: WallpaperMode::Image,
            source: None,
            background: None,
            max_shift: default_wallpaper_max_shift(),
            transition_ms: default_wallpaper_transition_ms(),
            layers: Vec::new(),
        }
    }
}

/// One `[[output]]` entry: per-connector display policy (ADR-0028). Only
/// `connector` is required; every other field overrides one aspect of the
/// backend-reported geometry.
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputConfig {
    /// The connector name as reported by the backend (e.g. "DP-1",
    /// "HDMI-A-1", "nested"). Unmatched names are ignored with a diagnostic
    /// at load time by the caller, not by the schema.
    pub connector: String,
    /// Explicit role. Omit to let `[display] topology` decide.
    #[serde(default)]
    pub role: Option<OutputRoleConfig>,
    /// The connector this output mirrors when `role = "mirror"`.
    #[serde(default)]
    pub mirror_of: Option<String>,
    /// Output scale factor. Integer scales advertise through `wl_output`;
    /// fractional scales through `wp_fractional_scale_v1`.
    ///
    /// A fractional override is a *user* decision with a cost the compositor
    /// cannot remove: clients that do not bind `wp_fractional_scale_v1` render
    /// at `ceil(scale)` times their logical extent (1.78x the pixels at 150%)
    /// and their buffers can never match the output mode, so direct scanout is
    /// unavailable for them (ADR-0184). The automatic default never produces a
    /// fractional scale for exactly that reason.
    #[serde(default)]
    pub scale: Option<f64>,
    /// Requested display mode: `"WxH"` or `"WxH@Hz"` (e.g.
    /// `"2560x1440@144"`). Applied at modeset time (startup and hotplug).
    #[serde(default)]
    pub mode: Option<String>,
    /// Position of the output's top-left corner in the global logical
    /// layout, in logical pixels.
    #[serde(default)]
    pub position: Option<OutputPosition>,
    /// Output transform name (`normal`, `90`, `180`, `270`, `flipped`,
    /// `flipped-90`, `flipped-180`, `flipped-270`; see
    /// [`tessera_primitives::Transform::from_name`]). Applied by the DRM
    /// backend to extended outputs that no mirror copies (ADR-0273).
    #[serde(default)]
    pub transform: Option<String>,
    /// Whether this output is the primary (focused) one.
    #[serde(default)]
    pub primary: bool,
    /// Allow HDR (BT.2020 PQ) output on this connector. HDR engages only
    /// when *every* active output both opts in here and advertises ST 2084
    /// support through EDID — the compositor renders one shared framebuffer
    /// — otherwise the session stays SDR.
    #[serde(default)]
    pub hdr: bool,
    /// Allow a 10-bit deep-color framebuffer (RGB10A2-class scanout) for
    /// reduced banding in SDR. Engages when every active output opts in
    /// and every primary plane supports the format.
    #[serde(default)]
    pub deep_color: bool,
    /// Path to this output's ICC display profile. When a parametric
    /// (matrix+TRC) profile is given, the compositor's framebuffer is
    /// written in the display's actual color space — exact for the
    /// single-output session, an approximation across mixed displays.
    /// LUT-only profiles and HDR mode are out of scope and log a warning.
    #[serde(default)]
    pub icc_profile: Option<String>,
    /// Target SDR white luminance in cd/m² (nits) in HDR mode (ITU-R BT.2408
    /// default: 203.0). Valid range is 80.0 through 500.0.
    #[serde(default)]
    pub sdr_white_nits: Option<f32>,
    /// Adaptive sync (VRR): `"off"` (default), `"on"`, or `"auto"` (only while
    /// a fullscreen window owns the output). Ignored on connectors without
    /// VRR support (ADR-0272).
    #[serde(default)]
    pub vrr: tessera_desktop::output::VrrMode,
}

/// The `position` table of a `[[output]]` entry: logical-pixel coordinates
/// in the global layout, written `position = { x = 1920, y = 0 }`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputPosition {
    pub x: i32,
    pub y: i32,
}

/// The `[display]` section: how connectors without an explicit
/// `[[output]] role` join the desktop (ADR-0243).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DisplayConfig {
    /// `mirror` (default), `auto`, or `extend`. Explicit per-connector roles
    /// always win; `mirror` mirrors external displays onto the primary, while
    /// `auto` mirrors the first smaller external display and extends larger ones.
    #[serde(default)]
    pub topology: tessera_desktop::output::DisplayTopology,
}

/// The `[[output]] role` value. Absence means "use the `[display]`
/// topology"; `mirror` requires a `mirror_of` connector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputRoleConfig {
    Extend,
    Mirror,
}

/// The `[layout]` section: tiling gaps and master ratio. Defaults match the
/// built-in `tessera_desktop::layout::LayoutParams`.
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayoutConfig {
    /// Gap in logical pixels between tiles and around the work-area edge.
    #[serde(default = "default_gaps")]
    pub gaps: i32,
    /// Fraction of the work-area width for the master column (0.0..=1.0).
    #[serde(default = "default_master_ratio")]
    pub master_ratio: f32,
    /// Whether newly created workspaces start in tiled mode (ADR-0024).
    /// Window rules can still force individual windows floating or tiled.
    #[serde(default)]
    pub default_tiled: bool,
    /// Whether window positions, sizes, and workspaces are persisted across
    /// restarts (default true). Window rules can override for specific apps.
    #[serde(default = "default_remember_window_positions")]
    pub remember_window_positions: bool,
}

fn default_gaps() -> i32 {
    8
}
fn default_master_ratio() -> f32 {
    0.5
}
fn default_remember_window_positions() -> bool {
    true
}

impl Default for LayoutConfig {
    fn default() -> LayoutConfig {
        LayoutConfig {
            gaps: default_gaps(),
            master_ratio: default_master_ratio(),
            default_tiled: false,
            remember_window_positions: default_remember_window_positions(),
        }
    }
}

impl From<LayoutConfig> for tessera_desktop::layout::LayoutParams {
    fn from(c: LayoutConfig) -> tessera_desktop::layout::LayoutParams {
        tessera_desktop::layout::LayoutParams {
            gaps: c.gaps,
            master_ratio: c.master_ratio,
        }
    }
}

/// One key binding: a modifier set, a key, and the action it triggers.
///
/// Field names match the [`tessera_desktop::keybind`] name resolvers: `mods` is a
/// list so several modifiers can combine, `key` and `action` are single
/// names. Unknown names produce a per-entry diagnostic rather than aborting
/// the whole file.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeybindEntry {
    /// Modifier names: `shift`, `ctrl`/`control`, `alt`/`mod1`,
    /// `super`/`meta`/`win`/`mod4`. Combinations are OR'd together.
    #[serde(default)]
    pub mods: Vec<String>,
    /// Key name: a letter, digit, or control name (`return`, `escape`,
    /// `tab`, `f1`..`f12`, `up`/`down`/`left`/`right`, …).
    pub key: String,
    /// Action name: `launcher`, `close`, `cycle`/`next`, `prev`, `quit`.
    pub action: String,
}

/// One touchpad swipe binding: a finger count, an axis, and the action it
/// triggers.
///
/// Field names match the [`tessera_desktop::gesture`] name resolvers. Unknown
/// names produce a per-entry diagnostic rather than aborting the whole file.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GestureEntry {
    /// Number of fingers on the touchpad. Swipe gestures require at least
    /// three fingers; one- and two-finger motion is pointer movement and
    /// scrolling, not a swipe.
    pub fingers: u8,
    /// Swipe axis: `horizontal` or `vertical`.
    pub axis: String,
    /// Action name: `workspace_switch`, `window_cycle`, `control_center`, or
    /// `none` to shadow the built-in default on this axis.
    pub action: String,
}

/// One problem found while loading or resolving a configuration file.
///
/// Diagnostics are collected, not thrown: a file with one bad entry still
/// yields the good entries, with one diagnostic per problem. `line` is the
/// 1-based source line when the underlying error carries a byte span;
/// `field` names the offending field path (for example `keybind[2]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub line: Option<usize>,
    pub field: Option<String>,
    pub message: String,
}

impl Diagnostic {
    fn new(field: Option<String>, message: impl Into<String>) -> Self {
        Diagnostic {
            line: None,
            field,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (self.line, &self.field) {
            (Some(line), Some(field)) => {
                write!(f, "line {line}, {field}: {}", self.message)
            }
            (Some(line), None) => write!(f, "line {line}: {}", self.message),
            (None, Some(field)) => write!(f, "{field}: {}", self.message),
            (None, None) => write!(f, "{}", self.message),
        }
    }
}

fn validate_interaction_domain_sandbox_limits(
    prefix: &str,
    memory_max_mib: u64,
    pids_max: u32,
    cpu_weight: u16,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if !(256..=1_048_576).contains(&memory_max_mib) {
        diagnostics.push(Diagnostic::new(
            Some(format!("{prefix}.memory_max_mib")),
            "must be between 256 and 1048576",
        ));
    }
    if !(16..=65_536).contains(&pids_max) {
        diagnostics.push(Diagnostic::new(
            Some(format!("{prefix}.pids_max")),
            "must be between 16 and 65536",
        ));
    }
    if !(1..=10_000).contains(&cpu_weight) {
        diagnostics.push(Diagnostic::new(
            Some(format!("{prefix}.cpu_weight")),
            "must be between 1 and 10000",
        ));
    }
}

/// A filesystem-level failure while reading or writing the config file.
#[derive(Debug)]
pub enum LoadError {
    /// The file exists but could not be read.
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    /// The file was read but failed schema or semantic validation.
    Invalid {
        path: PathBuf,
        diagnostics: Vec<Diagnostic>,
    },
    /// The file could not be written.
    Write {
        path: PathBuf,
        source: std::io::Error,
    },
    /// The replacement is visible but its directory sync failed.
    Durability {
        path: PathBuf,
        source: std::io::Error,
    },
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Read { path, .. } => write!(f, "{}: read failed", path.display()),
            Self::Invalid { path, diagnostics } => {
                write!(f, "{}: {} error(s)", path.display(), diagnostics.len())
            }
            Self::Write { path, source } => write!(f, "{}: write failed: {source}", path.display()),
            Self::Durability { path, source } => write!(
                f,
                "{}: configuration installed but durability could not be confirmed: {source}",
                path.display()
            ),
        }
    }
}

impl std::error::Error for LoadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read { source, .. }
            | Self::Write { source, .. }
            | Self::Durability { source, .. } => Some(source),
            Self::Invalid { .. } => None,
        }
    }
}

impl Config {
    /// Parse a config file from its text. Returns the parsed [`Config`] or
    /// the diagnostics that prevented it. Parse errors carry a 1-based
    /// source line where the `toml` crate provides a byte span.
    pub fn parse(text: &str) -> Result<Config, Vec<Diagnostic>> {
        let cfg: Config = match toml::from_str(text) {
            Ok(c) => c,
            Err(e) => {
                let line = e.span().map(|span| byte_to_line(text, span.start));
                return Err(vec![Diagnostic {
                    line,
                    field: None,
                    message: format!("parse error: {e}"),
                }]);
            }
        };
        if cfg.schema_version != SUPPORTED_SCHEMA_VERSION {
            return Err(vec![Diagnostic {
                line: None,
                field: Some("schema_version".into()),
                message: format!(
                    "unsupported schema_version {} (this build supports {SUPPORTED_SCHEMA_VERSION})",
                    cfg.schema_version
                ),
            }]);
        }
        let mut diagnostics = Vec::new();
        if cfg.layout.gaps < 0 {
            diagnostics.push(Diagnostic::new(
                Some("layout.gaps".into()),
                "must be zero or greater",
            ));
        }
        if !cfg.layout.master_ratio.is_finite() || !(0.0..=1.0).contains(&cfg.layout.master_ratio) {
            diagnostics.push(Diagnostic::new(
                Some("layout.master_ratio".into()),
                "must be between 0.0 and 1.0",
            ));
        }
        validate_wallpaper(&cfg.wallpaper, &mut diagnostics);
        validate_lock_screen(&cfg.lock_screen, &mut diagnostics);
        validate_night_light(&cfg.night_light, &mut diagnostics);
        validate_scheduling(&cfg.compositor, &mut diagnostics);
        diagnostics.extend(cfg.cast.validate());
        diagnostics.extend(cfg.hot_zones.validate(cfg.dock.position));
        if !(64..=65_536).contains(&cfg.audit.capacity) {
            diagnostics.push(Diagnostic::new(
                Some("audit.capacity".into()),
                "must be between 64 and 65536",
            ));
        }
        for (index, output) in cfg.outputs.iter().enumerate() {
            if output.connector.trim().is_empty() {
                diagnostics.push(Diagnostic::new(
                    Some(format!("output.{index}.connector")),
                    "must not be empty",
                ));
            }
            match (output.role, output.mirror_of.as_deref()) {
                (Some(OutputRoleConfig::Mirror), None | Some("")) => {
                    diagnostics.push(Diagnostic::new(
                        Some(format!("output.{index}.mirror_of")),
                        "a mirror output requires the source connector",
                    ))
                }
                (Some(OutputRoleConfig::Mirror), Some(source)) if source == output.connector => {
                    diagnostics.push(Diagnostic::new(
                        Some(format!("output.{index}.mirror_of")),
                        "an output cannot mirror itself",
                    ));
                }
                (Some(OutputRoleConfig::Mirror), Some(_))
                    if output.scale.is_some() || output.position.is_some() || output.primary =>
                {
                    diagnostics.push(Diagnostic::new(
                        Some(format!("output.{index}.role")),
                        "a mirror follows its source's scale, position, and primary status",
                    ));
                }
                (Some(OutputRoleConfig::Extend), Some(_)) => diagnostics.push(Diagnostic::new(
                    Some(format!("output.{index}.mirror_of")),
                    "mirror_of is only valid with role = \"mirror\"",
                )),
                _ => {}
            }
            if let Some(scale) = output.scale
                && (!scale.is_finite() || !(0.25..=4.0).contains(&scale))
            {
                diagnostics.push(Diagnostic::new(
                    Some(format!("output.{index}.scale")),
                    "must be between 0.25 and 4.0",
                ));
            }
            if let Some(mode) = &output.mode {
                match mode.parse::<tessera_desktop::output::ModeSpec>() {
                    Ok(spec) => {
                        // Sanity caps, not hardware limits: they catch typos
                        // (a stray digit) that would otherwise fall back to the
                        // best available mode with a confusing log line.
                        if spec.width > 16384 || spec.height > 16384 {
                            diagnostics.push(Diagnostic::new(
                                Some(format!("output.{index}.mode")),
                                "resolution must not exceed 16384",
                            ));
                        }
                        if spec.refresh_hz.is_some_and(|hz| hz > 1000) {
                            diagnostics.push(Diagnostic::new(
                                Some(format!("output.{index}.mode")),
                                "refresh rate must not exceed 1000 Hz",
                            ));
                        }
                    }
                    Err(()) => diagnostics.push(Diagnostic::new(
                        Some(format!("output.{index}.mode")),
                        format!("invalid mode '{mode}'; expected \"WxH\" or \"WxH@Hz\""),
                    )),
                }
            }
            if let Some(transform) = &output.transform
                && tessera_primitives::Transform::from_name(transform).is_none()
            {
                diagnostics.push(Diagnostic::new(
                    Some(format!("output.{index}.transform")),
                    format!("unknown transform '{transform}'"),
                ));
            }
            if let Some(sdr_white) = output.sdr_white_nits
                && (!sdr_white.is_finite() || !(80.0..=500.0).contains(&sdr_white))
            {
                diagnostics.push(Diagnostic::new(
                    Some(format!("output.{index}.sdr_white_nits")),
                    "must be between 80.0 and 500.0 (nits)",
                ));
            }
            if output.role.is_none()
                && output.mirror_of.is_none()
                && output.scale.is_none()
                && output.mode.is_none()
                && output.position.is_none()
                && output.transform.is_none()
                && !output.primary
                && !output.hdr
                && !output.deep_color
                && output.sdr_white_nits.is_none()
                && output.icc_profile.is_none()
                && output.vrr == tessera_desktop::output::VrrMode::Off
            {
                diagnostics.push(Diagnostic::new(
                    Some(format!("output.{index}")),
                    "has no effect; set at least one of scale, mode, position, transform, primary, hdr, deep_color, sdr_white_nits, icc_profile",
                ));
            }
        }
        if let Some(size) = cfg.ui.cursor_size
            && !(8..=128).contains(&size)
        {
            diagnostics.push(Diagnostic::new(
                Some("ui.cursor_size".into()),
                "must be between 8 and 128",
            ));
        }
        for (field, value) in [
            ("ui.icon_theme", cfg.ui.icon_theme.as_deref()),
            ("ui.cursor_theme", cfg.ui.cursor_theme.as_deref()),
            ("appearance.font_name", cfg.appearance.font_name.as_deref()),
            (
                "appearance.monospace_font_name",
                cfg.appearance.monospace_font_name.as_deref(),
            ),
        ] {
            if value.is_some_and(|value| value.trim().is_empty() || value.len() > 256) {
                diagnostics.push(Diagnostic::new(
                    Some(field.into()),
                    "must not be empty or longer than 256 bytes",
                ));
            }
        }
        if let Some(value) = cfg.appearance.accent_color.as_deref()
            && AccentColor::parse_hex(value).is_err()
        {
            diagnostics.push(Diagnostic::new(
                Some("appearance.accent_color".into()),
                "must use #RRGGBB",
            ));
        }
        if let Some(scale) = cfg.appearance.text_scale
            && (!scale.is_finite() || !(0.5..=3.0).contains(&scale))
        {
            diagnostics.push(Diagnostic::new(
                Some("appearance.text_scale".into()),
                "must be between 0.5 and 3.0",
            ));
        }
        if let Err(message) = cfg.idle.validate() {
            diagnostics.push(Diagnostic::new(Some("idle".into()), message));
        }
        if let Err(message) = cfg.battery.validate() {
            diagnostics.push(Diagnostic::new(Some("battery".into()), message));
        }
        if let Err(message) = cfg.appearance.material_power.validate() {
            diagnostics.push(Diagnostic::new(
                Some("appearance.material_power.low_battery_percent".into()),
                message,
            ));
        }
        if !cfg.input.touchpad.pointer_speed.is_finite()
            || !(-1.0..=1.0).contains(&cfg.input.touchpad.pointer_speed)
        {
            diagnostics.push(Diagnostic::new(
                Some("input.touchpad.pointer_speed".into()),
                "must be between -1.0 and 1.0",
            ));
        }
        if !cfg.input.touchpad.scroll_speed.is_finite()
            || !tessera_primitives::input::SCROLL_SPEED_RANGE
                .contains(&cfg.input.touchpad.scroll_speed)
        {
            diagnostics.push(Diagnostic::new(
                Some("input.touchpad.scroll_speed".into()),
                "must be between 0.1 and 10.0",
            ));
        }
        if !cfg.input.mouse.pointer_speed.is_finite()
            || !(-1.0..=1.0).contains(&cfg.input.mouse.pointer_speed)
        {
            diagnostics.push(Diagnostic::new(
                Some("input.mouse.pointer_speed".into()),
                "must be between -1.0 and 1.0",
            ));
        }
        if !cfg.input.mouse.scroll_speed.is_finite()
            || !tessera_primitives::input::SCROLL_SPEED_RANGE
                .contains(&cfg.input.mouse.scroll_speed)
        {
            diagnostics.push(Diagnostic::new(
                Some("input.mouse.scroll_speed".into()),
                "must be between 0.1 and 10.0",
            ));
        }
        if cfg.input.keyboard.repeat_rate > tessera_primitives::input::MAX_REPEAT_RATE {
            diagnostics.push(Diagnostic::new(
                Some("input.keyboard.repeat_rate".into()),
                "must be at most 150",
            ));
        }
        if cfg.input.keyboard.repeat_delay_ms == 0
            || cfg.input.keyboard.repeat_delay_ms > tessera_primitives::input::MAX_REPEAT_DELAY_MS
        {
            diagnostics.push(Diagnostic::new(
                Some("input.keyboard.repeat_delay_ms".into()),
                "must be between 1 and 2000",
            ));
        }
        let mut mapped_devices = std::collections::HashSet::new();
        for (index, mapping) in cfg.input.mappings.iter().enumerate() {
            let prefix = format!("input.mapping.{index}");
            if mapping.device.trim().is_empty() || mapping.device.len() > 256 {
                diagnostics.push(Diagnostic::new(
                    Some(format!("{prefix}.device")),
                    "must name a device (1-256 bytes)",
                ));
            }
            if mapping.output.trim().is_empty() || mapping.output.len() > 128 {
                diagnostics.push(Diagnostic::new(
                    Some(format!("{prefix}.output")),
                    "must name a connector (1-128 bytes)",
                ));
            }
            if !mapped_devices.insert(mapping.device.as_str()) {
                diagnostics.push(Diagnostic::new(
                    Some(format!("{prefix}.device")),
                    "duplicate device binding",
                ));
            }
        }
        validate_interaction_domain_sandbox_limits(
            "interaction_domain_sandbox",
            cfg.interaction_domain_sandbox.memory_max_mib,
            cfg.interaction_domain_sandbox.pids_max,
            cfg.interaction_domain_sandbox.cpu_weight,
            &mut diagnostics,
        );
        for (index, app) in cfg.interaction_domain_sandbox.apps.iter().enumerate() {
            let prefix = format!("interaction_domain_sandbox.app.{index}");
            if app.desktop_id.trim().is_empty() {
                diagnostics.push(Diagnostic::new(
                    Some(format!("{prefix}.desktop_id")),
                    "must not be empty",
                ));
            }
            validate_interaction_domain_sandbox_limits(
                &prefix,
                app.memory_max_mib
                    .unwrap_or(cfg.interaction_domain_sandbox.memory_max_mib),
                app.pids_max
                    .unwrap_or(cfg.interaction_domain_sandbox.pids_max),
                app.cpu_weight
                    .unwrap_or(cfg.interaction_domain_sandbox.cpu_weight),
                &mut diagnostics,
            );
        }
        if cfg.screenshot.save_dir.trim().is_empty() {
            diagnostics.push(Diagnostic::new(
                Some("screenshot.save_dir".into()),
                "must not be empty",
            ));
        }
        if diagnostics.is_empty() {
            Ok(cfg)
        } else {
            Err(diagnostics)
        }
    }

    /// Resolve optional configuration fields against Tessera' deterministic
    /// built-in defaults. Explicit process-environment overrides are applied
    /// by the compositor runtime, not by this pure schema crate.
    pub fn desktop_preferences(&self) -> DesktopPreferences {
        let defaults = DesktopPreferences::default();
        DesktopPreferences {
            color_scheme: self.appearance.color_scheme,
            accent_color: self
                .appearance
                .accent_color
                .as_deref()
                .and_then(|value| AccentColor::parse_hex(value).ok()),
            contrast: self.appearance.contrast,
            material: self.appearance.material,
            material_power: self.appearance.material_power,
            reduced_motion: self.ui.reduced_motion,
            font_name: self
                .appearance
                .font_name
                .clone()
                .unwrap_or(defaults.font_name),
            monospace_font_name: self
                .appearance
                .monospace_font_name
                .clone()
                .unwrap_or(defaults.monospace_font_name),
            text_scale: self.appearance.text_scale.unwrap_or(defaults.text_scale),
            icon_theme: self.ui.icon_theme.clone().unwrap_or(defaults.icon_theme),
            cursor_theme: self
                .ui
                .cursor_theme
                .clone()
                .unwrap_or(defaults.cursor_theme),
            cursor_size: self.ui.cursor_size.unwrap_or(defaults.cursor_size),
            accessibility: self.accessibility,
        }
    }

    /// Resolve the configured key bindings into [`Keybind`]s. Returns the
    /// resolved bindings plus one diagnostic per entry that could not
    /// resolve (unknown modifier, key, or action). Good entries are kept so
    /// a file with one typo still yields the rest.
    pub fn resolve_keybinds(&self) -> (Vec<Keybind>, Vec<Diagnostic>) {
        let mut binds = Vec::new();
        let mut errs = Vec::new();
        for (i, entry) in self.keybinds.iter().enumerate() {
            let field = format!("keybind[{i}]");
            let mut mods = Mods::NONE;
            let mut mods_ok = true;
            for m in &entry.mods {
                match tessera_desktop::keybind::mod_from_name(m) {
                    Some(bit) => mods |= bit,
                    None => {
                        errs.push(Diagnostic::new(
                            Some(field.clone()),
                            format!("unknown modifier '{m}'"),
                        ));
                        mods_ok = false;
                    }
                }
            }
            let Some(keysym) = tessera_desktop::keybind::keysym_from_name(&entry.key) else {
                errs.push(Diagnostic::new(
                    Some(field.clone()),
                    format!("unknown key '{}'", entry.key),
                ));
                continue;
            };
            let Some(action) = tessera_desktop::keybind::action_from_name(&entry.action) else {
                errs.push(Diagnostic::new(
                    Some(field.clone()),
                    format!("unknown action '{}'", entry.action),
                ));
                continue;
            };
            if mods_ok {
                binds.push(Keybind {
                    mods,
                    keysym,
                    action,
                });
            }
        }
        (binds, errs)
    }

    /// Build the active [`Keymap`]: built-in defaults overridden by the
    /// configured entries, plus the diagnostics from resolution. Callers log
    /// the diagnostics and install the returned keymap.
    pub fn keymap(&self) -> (Keymap, Vec<Diagnostic>) {
        let (overrides, errs) = self.resolve_keybinds();
        (Keymap::defaults().with_overrides(overrides), errs)
    }

    /// Resolve the configured swipe bindings into
    /// [`tessera_desktop::gesture::GestureBinding`]s.
    /// Returns the resolved bindings plus one diagnostic per entry that
    /// could not resolve (bad finger count, unknown axis, or unknown
    /// action). Good entries are kept so a file with one typo still yields
    /// the rest.
    pub fn resolve_gestures(
        &self,
    ) -> (
        Vec<tessera_desktop::gesture::GestureBinding>,
        Vec<Diagnostic>,
    ) {
        let mut binds = Vec::new();
        let mut errs = Vec::new();
        for (i, entry) in self.gestures.iter().enumerate() {
            let field = format!("gesture[{i}]");
            if entry.fingers < 3 {
                errs.push(Diagnostic::new(
                    Some(field.clone()),
                    format!(
                        "swipe gestures need at least 3 fingers, got {}",
                        entry.fingers
                    ),
                ));
                continue;
            }
            let Some(axis) = tessera_desktop::gesture::gesture_axis_from_name(&entry.axis) else {
                errs.push(Diagnostic::new(
                    Some(field.clone()),
                    format!("unknown axis '{}'", entry.axis),
                ));
                continue;
            };
            let Some(action) = tessera_desktop::gesture::gesture_action_from_name(&entry.action)
            else {
                errs.push(Diagnostic::new(
                    Some(field.clone()),
                    format!("unknown action '{}'", entry.action),
                ));
                continue;
            };
            binds.push(tessera_desktop::gesture::GestureBinding {
                fingers: entry.fingers,
                axis,
                action,
            });
        }
        (binds, errs)
    }

    /// Build the active [`tessera_desktop::gesture::GestureMap`]: built-in defaults
    /// overridden by the configured entries, plus the diagnostics from
    /// resolution. Callers log the diagnostics and install the returned map.
    pub fn gesture_map(&self) -> (tessera_desktop::gesture::GestureMap, Vec<Diagnostic>) {
        let (overrides, errs) = self.resolve_gestures();
        (
            tessera_desktop::gesture::GestureMap::defaults().with_overrides(overrides),
            errs,
        )
    }

    /// Resolve the `[[output]]` entries into per-connector
    /// [`tessera_desktop::output::OutputPolicy`]s (ADR-0028). Mode and transform
    /// strings were validated at parse time, so unresolvable ones degrade to
    /// `None` rather than failing here. When several entries name the same
    /// connector, the later entry wins.
    pub fn output_policies(
        &self,
    ) -> std::collections::HashMap<String, tessera_desktop::output::OutputPolicy> {
        let mut policies = std::collections::HashMap::new();
        for output in &self.outputs {
            policies.insert(
                output.connector.clone(),
                tessera_desktop::output::OutputPolicy {
                    role: match output.role {
                        Some(OutputRoleConfig::Extend) => {
                            Some(tessera_desktop::output::OutputRole::Extend)
                        }
                        Some(OutputRoleConfig::Mirror) => output
                            .mirror_of
                            .clone()
                            .map(|source| tessera_desktop::output::OutputRole::Mirror { source }),
                        None => None,
                    },
                    scale: output.scale,
                    mode: output.mode.as_deref().and_then(|m| m.parse().ok()),
                    position: output
                        .position
                        .map(|p| tessera_primitives::Point { x: p.x, y: p.y }),
                    transform: output
                        .transform
                        .as_deref()
                        .and_then(tessera_primitives::Transform::from_name),
                    primary: output.primary,
                    hdr: output.hdr,
                    deep_color: output.deep_color,
                    sdr_white_nits: output.sdr_white_nits,
                    vrr: output.vrr,
                },
            );
        }
        policies
    }

    /// The session display-topology policy (`[display] topology`).
    pub fn display_topology(&self) -> tessera_desktop::output::DisplayTopology {
        self.display.topology
    }
}

fn validate_scheduling(config: &CompositorConfig, diagnostics: &mut Vec<Diagnostic>) {
    if !config.realtime {
        return;
    }
    let s = &config.scheduling;
    if s.rt_priority == 0 || s.rt_priority > 99 {
        diagnostics.push(Diagnostic::new(
            Some("compositor.scheduling.rt_priority".into()),
            "must be between 1 and 99",
        ));
    }
    if !(-20..=19).contains(&s.frame_nice) {
        diagnostics.push(Diagnostic::new(
            Some("compositor.scheduling.frame_nice".into()),
            "must be between -20 and 19",
        ));
    }
    if s.watchdog_ms == 0 {
        diagnostics.push(Diagnostic::new(
            Some("compositor.scheduling.watchdog_ms".into()),
            "must be greater than zero",
        ));
    }
}

fn validate_night_light(config: &NightLightConfig, diagnostics: &mut Vec<Diagnostic>) {
    if !(1000..=10000).contains(&config.temperature) {
        diagnostics.push(Diagnostic::new(
            Some("night_light.temperature".into()),
            "must be between 1000 and 10000 (Kelvin)",
        ));
    }
    if config.fade_seconds < 0 {
        diagnostics.push(Diagnostic::new(
            Some("night_light.fade_seconds".into()),
            "must not be negative",
        ));
    }
    match (&config.start, &config.end) {
        (Some(start), Some(end)) => {
            for (field, value) in [("start", start), ("end", end)] {
                if tessera_desktop::night_light::ClockTime::from_hhmm(value).is_none() {
                    diagnostics.push(Diagnostic::new(
                        Some(format!("night_light.{field}")),
                        "must be local \"HH:MM\" (24-hour)",
                    ));
                }
            }
        }
        (Some(_), None) | (None, Some(_)) => {
            diagnostics.push(Diagnostic::new(
                Some("night_light.start/end".into()),
                "schedule needs both `start` and `end`",
            ));
        }
        (None, None) => {}
    }
}

fn validate_wallpaper(config: &WallpaperConfig, diagnostics: &mut Vec<Diagnostic>) {
    let nonempty = |value: &Option<String>| {
        value
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty())
    };
    let reject_layers = |diagnostics: &mut Vec<Diagnostic>| {
        if !config.layers.is_empty() {
            diagnostics.push(Diagnostic::new(
                Some("wallpaper.layer".into()),
                "is only valid when wallpaper.mode is 'parallax'",
            ));
        }
    };

    match config.mode {
        WallpaperMode::Image => {
            if config
                .source
                .as_ref()
                .is_some_and(|path| path.trim().is_empty())
            {
                diagnostics.push(Diagnostic::new(
                    Some("wallpaper.source".into()),
                    "must not be empty",
                ));
            }
            if config.background.is_some() {
                diagnostics.push(Diagnostic::new(
                    Some("wallpaper.background".into()),
                    "is only valid when wallpaper.mode is '3d'",
                ));
            }
            reject_layers(diagnostics);
        }
        WallpaperMode::Video => {
            if !nonempty(&config.source) {
                diagnostics.push(Diagnostic::new(
                    Some("wallpaper.source".into()),
                    "is required when wallpaper.mode is 'video'",
                ));
            }
            if config.background.is_some() {
                diagnostics.push(Diagnostic::new(
                    Some("wallpaper.background".into()),
                    "is only valid when wallpaper.mode is '3d'",
                ));
            }
            reject_layers(diagnostics);
        }
        WallpaperMode::ThreeD => {
            if !nonempty(&config.source) {
                diagnostics.push(Diagnostic::new(
                    Some("wallpaper.source".into()),
                    "is required when wallpaper.mode is '3d'",
                ));
            }
            if config
                .background
                .as_ref()
                .is_some_and(|path| path.trim().is_empty())
            {
                diagnostics.push(Diagnostic::new(
                    Some("wallpaper.background".into()),
                    "must not be empty",
                ));
            }
            reject_layers(diagnostics);
        }
        WallpaperMode::Parallax => {
            if config.source.is_some() {
                diagnostics.push(Diagnostic::new(
                    Some("wallpaper.source".into()),
                    "is not used when wallpaper.mode is 'parallax'; use [[wallpaper.layer]]",
                ));
            }
            if config.background.is_some() {
                diagnostics.push(Diagnostic::new(
                    Some("wallpaper.background".into()),
                    "is not used when wallpaper.mode is 'parallax'; use [[wallpaper.layer]]",
                ));
            }
            if !(2..=8).contains(&config.layers.len()) {
                diagnostics.push(Diagnostic::new(
                    Some("wallpaper.layer".into()),
                    "parallax requires between 2 and 8 layers",
                ));
            }
            if !config.max_shift.is_finite() || !(1.0..=256.0).contains(&config.max_shift) {
                diagnostics.push(Diagnostic::new(
                    Some("wallpaper.max_shift".into()),
                    "must be between 1 and 256 logical pixels",
                ));
            }
            if !(80..=2_000).contains(&config.transition_ms) {
                diagnostics.push(Diagnostic::new(
                    Some("wallpaper.transition_ms".into()),
                    "must be between 80 and 2000 milliseconds",
                ));
            }
            let mut previous_depth = f32::NEG_INFINITY;
            for (index, layer) in config.layers.iter().enumerate() {
                let prefix = format!("wallpaper.layer.{index}");
                if layer.path.trim().is_empty() {
                    diagnostics.push(Diagnostic::new(
                        Some(format!("{prefix}.path")),
                        "must not be empty",
                    ));
                }
                if !layer.depth.is_finite() || !(0.0..=1.0).contains(&layer.depth) {
                    diagnostics.push(Diagnostic::new(
                        Some(format!("{prefix}.depth")),
                        "must be between 0.0 (fixed/far) and 1.0 (nearest)",
                    ));
                } else if layer.depth < previous_depth {
                    diagnostics.push(Diagnostic::new(
                        Some(format!("{prefix}.depth")),
                        "layers must be ordered from farthest to nearest (ascending depth)",
                    ));
                }
                previous_depth = previous_depth.max(layer.depth);
            }
        }
    }
}

fn validate_lock_screen(config: &LockScreenConfig, diagnostics: &mut Vec<Diagnostic>) {
    let background = &config.background;
    if !background.dim.is_finite() || !(0.0..=0.85).contains(&background.dim) {
        diagnostics.push(Diagnostic::new(
            Some("lock_screen.background.dim".into()),
            "must be between 0.0 and 0.85",
        ));
    }
    match background.mode {
        LockScreenBackgroundMode::Builtin => {
            if background.source.is_some() {
                diagnostics.push(Diagnostic::new(
                    Some("lock_screen.background.source".into()),
                    "is only valid when lock_screen.background.mode is 'image'",
                ));
            }
            if background.color.is_some() {
                diagnostics.push(Diagnostic::new(
                    Some("lock_screen.background.color".into()),
                    "is only valid when lock_screen.background.mode is 'solid'",
                ));
            }
        }
        LockScreenBackgroundMode::Solid => {
            if background.source.is_some() {
                diagnostics.push(Diagnostic::new(
                    Some("lock_screen.background.source".into()),
                    "is only valid when lock_screen.background.mode is 'image'",
                ));
            }
            if background
                .color
                .as_deref()
                .is_some_and(|value| AccentColor::parse_hex(value).is_err())
            {
                diagnostics.push(Diagnostic::new(
                    Some("lock_screen.background.color".into()),
                    "must use #RRGGBB",
                ));
            }
        }
        LockScreenBackgroundMode::Image => {
            if background
                .source
                .as_deref()
                .is_none_or(|source| source.trim().is_empty())
            {
                diagnostics.push(Diagnostic::new(
                    Some("lock_screen.background.source".into()),
                    "is required when lock_screen.background.mode is 'image'",
                ));
            }
            if background.color.is_some() {
                diagnostics.push(Diagnostic::new(
                    Some("lock_screen.background.color".into()),
                    "is only valid when lock_screen.background.mode is 'solid'",
                ));
            }
        }
    }
}

impl std::str::FromStr for Config {
    type Err = Vec<Diagnostic>;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Config::parse(text)
    }
}

fn read_config_text(path: &Path) -> std::io::Result<String> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;

    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "configuration is not a regular file",
        ));
    }
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    Ok(text)
}

/// Read and parse the config file at `path`. Returns `Ok(None)` when the
/// file does not exist (the caller falls back to defaults), an error for
/// read or validation failures.
pub fn load(path: &Path) -> Result<Option<Config>, LoadError> {
    let text = match read_config_text(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(LoadError::Read {
                path: path.into(),
                source: e,
            });
        }
    };
    match Config::parse(&text) {
        Ok(cfg) => Ok(Some(cfg)),
        Err(diagnostics) => Err(LoadError::Invalid {
            path: path.into(),
            diagnostics,
        }),
    }
}

/// One typed edit to the user-owned configuration document.
///
/// Edits are persistence operations, not application commands: the
/// compositor validates authority and applies live state before or after
/// submitting them. Keeping this enum in `tessera-config` centralizes the TOML
/// representation without exposing it to the System Settings application.
#[derive(Debug, Clone, PartialEq)]
pub enum ConfigEdit {
    /// Select the animation played when a window minimizes into the dock.
    SetDockMinimizeAnimation {
        style: tessera_desktop::dock::MinimizeAnimationStyle,
    },
    /// Replace the complete `[input]` profile: touchpad, mouse, and keyboard.
    SetInput {
        touchpad: TouchpadConfig,
        mouse: tessera_primitives::input::MouseConfig,
        keyboard: tessera_primitives::input::KeyboardConfig,
        mappings: Vec<tessera_primitives::input::InputMapping>,
    },
    /// Replace the user-editable fields for one `[[output]]` entry.
    SetOutput {
        settings: tessera_desktop::settings::DisplaySettings,
    },
    /// Replace the session default extend-or-mirror topology.
    SetDisplayTopology {
        topology: tessera_desktop::output::DisplayTopology,
    },
    /// Replace all compositor-owned desktop appearance and UI preference
    /// fields while preserving unrelated presentation policy.
    SetDesktopPreferences { preferences: DesktopPreferences },
    /// Replace the complete `[idle]` staged inactivity policy.
    SetIdle { settings: IdleSettings },
    /// Replace the desktop wallpaper presentation mode and primary source.
    SetWallpaper {
        mode: WallpaperMode,
        source: Option<String>,
    },
}

/// Path-bound access to the versioned configuration document.
///
/// [`ConfigStore::apply`] performs one complete read-modify-validate-write
/// transaction and publishes the result with an atomic same-directory
/// replacement. Callers that submit edits concurrently must serialize calls;
/// the compositor does so on its config-write worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigStore {
    path: PathBuf,
}

/// A published snapshot with its exact on-disk watcher baseline. The file
/// remains visible if the final directory sync fails.
pub struct ConfigCommit {
    pub config: Config,
    pub watcher: ReloadWatcher,
    pub durability: Result<(), LoadError>,
}

impl ConfigStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load(&self) -> Result<Option<Config>, LoadError> {
        load(&self.path)
    }

    /// Apply one typed edit while preserving comments and unrelated keys.
    ///
    /// A missing document is initialized with the current schema version. An
    /// existing document must remain valid after the edit; malformed TOML,
    /// unknown fields, unsupported schema versions, and invalid values are
    /// reported without replacing the original file.
    pub fn apply(&self, edit: ConfigEdit) -> Result<(), LoadError> {
        self.apply_snapshot(edit)?.durability
    }

    /// Commit the edit and return the validated configuration and watcher
    /// baseline for the exact file published by this transaction.
    pub fn apply_snapshot(&self, edit: ConfigEdit) -> Result<ConfigCommit, LoadError> {
        self.commit_snapshot(edit, None)
    }

    /// Commit a preview only if the file still matches its original baseline.
    pub fn confirm_snapshot(
        &self,
        edit: ConfigEdit,
        expected: &ReloadWatcher,
    ) -> Result<ConfigCommit, LoadError> {
        self.commit_snapshot(edit, Some(expected))
    }

    fn commit_snapshot(
        &self,
        edit: ConfigEdit,
        expected: Option<&ReloadWatcher>,
    ) -> Result<ConfigCommit, LoadError> {
        let (config, contents) = self.prepare_edit(edit)?;
        let (stamp, durability) = write_document_atomic(&self.path, &contents, expected)?;
        Ok(ConfigCommit {
            config,
            watcher: ReloadWatcher { last: Some(stamp) },
            durability: durability.map_err(|source| LoadError::Durability {
                path: self.path.clone(),
                source,
            }),
        })
    }

    /// Validate a candidate without changing the persistent document.
    pub fn preview(&self, edit: ConfigEdit) -> Result<Config, LoadError> {
        self.prepare_edit(edit).map(|(config, _)| config)
    }

    fn prepare_edit(&self, edit: ConfigEdit) -> Result<(Config, String), LoadError> {
        let mut document = editable_document(&self.path)?;
        match edit {
            ConfigEdit::SetDockMinimizeAnimation { style } => {
                apply_dock_minimize_animation(&mut document, style)
            }
            ConfigEdit::SetInput {
                touchpad,
                mouse,
                keyboard,
                mappings,
            } => apply_input(&mut document, &touchpad, mouse, keyboard, &mappings),
            ConfigEdit::SetOutput { settings } => apply_output(&mut document, settings),
            ConfigEdit::SetDisplayTopology { topology } => {
                apply_display_topology(&mut document, topology)
            }
            ConfigEdit::SetDesktopPreferences { preferences } => {
                apply_desktop_preferences(&mut document, &preferences)
            }
            ConfigEdit::SetIdle { settings } => apply_idle(&mut document, settings),
            ConfigEdit::SetWallpaper { mode, source } => {
                apply_wallpaper_edit(&mut document, mode, source);
            }
        }
        let contents = document.to_string();
        let config = Config::parse(&contents).map_err(|diagnostics| LoadError::Invalid {
            path: self.path.clone(),
            diagnostics,
        })?;
        Ok((config, contents))
    }
}

fn apply_idle(document: &mut DocumentMut, settings: IdleSettings) {
    if !document.get("idle").is_some_and(toml_edit::Item::is_table) {
        document["idle"] = toml_edit::Item::Table(toml_edit::Table::new());
    }
    let idle = &mut document["idle"];
    idle["enabled"] = toml_edit::value(settings.enabled);
    idle["dim_after_seconds"] = toml_edit::value(i64::from(settings.dim_after_seconds));
    idle["lock_after_seconds"] = toml_edit::value(i64::from(settings.lock_after_seconds));
    idle["display_off_after_seconds"] =
        toml_edit::value(i64::from(settings.display_off_after_seconds));
    idle["suspend_after_seconds"] = toml_edit::value(i64::from(settings.suspend_after_seconds));
    idle["dim_percent"] = toml_edit::value(i64::from(settings.dim_percent));
}

fn apply_desktop_preferences(document: &mut DocumentMut, preferences: &DesktopPreferences) {
    if !document
        .get("appearance")
        .is_some_and(toml_edit::Item::is_table)
    {
        document["appearance"] = toml_edit::Item::Table(toml_edit::Table::new());
    }
    if !document.get("ui").is_some_and(toml_edit::Item::is_table) {
        document["ui"] = toml_edit::Item::Table(toml_edit::Table::new());
    }

    let appearance = &mut document["appearance"];
    appearance["color_scheme"] = toml_edit::value(match preferences.color_scheme {
        ColorScheme::System => "system",
        ColorScheme::Dark => "dark",
        ColorScheme::Light => "light",
    });
    if let Some(accent) = preferences.accent_color {
        appearance["accent_color"] = toml_edit::value(accent.to_hex());
    } else {
        appearance
            .as_table_mut()
            .expect("appearance was normalized to a table")
            .remove("accent_color");
    }
    appearance["contrast"] = toml_edit::value(match preferences.contrast {
        Contrast::Normal => "normal",
        Contrast::High => "high",
    });
    appearance["material"] = toml_edit::value(preferences.material.as_str());
    let power = preferences.material_power;
    if power == MaterialPowerPolicy::default() {
        // The defaults are implicit: an untouched policy leaves no table.
        if let Some(table) = appearance.as_table_mut() {
            table.remove("material_power");
        }
    } else {
        let mut table = toml_edit::Table::new();
        table["on_battery"] = toml_edit::value(power.on_battery.as_str());
        table["low_battery"] = toml_edit::value(power.low_battery.as_str());
        table["low_battery_percent"] = toml_edit::value(i64::from(power.low_battery_percent));
        table["power_saver"] = toml_edit::value(power.power_saver.as_str());
        appearance["material_power"] = toml_edit::Item::Table(table);
    }
    appearance["font_name"] = toml_edit::value(preferences.font_name.as_str());
    appearance["monospace_font_name"] = toml_edit::value(preferences.monospace_font_name.as_str());
    appearance["text_scale"] = toml_edit::value(preferences.text_scale);

    let ui = &mut document["ui"];
    ui["reduced_motion"] = toml_edit::value(preferences.reduced_motion);
    ui["icon_theme"] = toml_edit::value(preferences.icon_theme.as_str());
    ui["cursor_theme"] = toml_edit::value(preferences.cursor_theme.as_str());
    ui["cursor_size"] = toml_edit::value(i64::from(preferences.cursor_size));

    if !document
        .get("accessibility")
        .is_some_and(toml_edit::Item::is_table)
    {
        document["accessibility"] = toml_edit::Item::Table(toml_edit::Table::new());
    }
    let a11y = &mut document["accessibility"];
    if !a11y.get("visual").is_some_and(toml_edit::Item::is_table) {
        a11y["visual"] = toml_edit::Item::Table(toml_edit::Table::new());
    }
    a11y["visual"]["zoom_factor"] =
        toml_edit::value(f64::from(preferences.accessibility.visual.zoom_factor));
    a11y["visual"]["invert_colors"] =
        toml_edit::value(preferences.accessibility.visual.invert_colors);
    a11y["visual"]["high_contrast"] =
        toml_edit::value(preferences.accessibility.visual.high_contrast);
    a11y["visual"]["daltonism"] =
        toml_edit::value(match preferences.accessibility.visual.daltonism {
            DaltonismMode::None => "none",
            DaltonismMode::Protanopia => "protanopia",
            DaltonismMode::Deuteranopia => "deuteranopia",
            DaltonismMode::Tritanopia => "tritanopia",
        });

    if !a11y.get("keyboard").is_some_and(toml_edit::Item::is_table) {
        a11y["keyboard"] = toml_edit::Item::Table(toml_edit::Table::new());
    }
    a11y["keyboard"]["sticky_keys"] =
        toml_edit::value(preferences.accessibility.keyboard.sticky_keys);
    a11y["keyboard"]["slow_keys_ms"] =
        toml_edit::value(i64::from(preferences.accessibility.keyboard.slow_keys_ms));
    a11y["keyboard"]["bounce_keys_ms"] =
        toml_edit::value(i64::from(preferences.accessibility.keyboard.bounce_keys_ms));

    if !a11y
        .get("screen_reader")
        .is_some_and(toml_edit::Item::is_table)
    {
        a11y["screen_reader"] = toml_edit::Item::Table(toml_edit::Table::new());
    }
    a11y["screen_reader"]["enabled"] =
        toml_edit::value(preferences.accessibility.screen_reader.enabled);
}

fn apply_dock_minimize_animation(
    document: &mut DocumentMut,
    style: tessera_desktop::dock::MinimizeAnimationStyle,
) {
    if !document.get("dock").is_some_and(toml_edit::Item::is_table) {
        document["dock"] = toml_edit::Item::Table(toml_edit::Table::new());
    }
    document["dock"]["minimize_animation"] = toml_edit::value(style.name());
}

fn apply_wallpaper_edit(document: &mut DocumentMut, mode: WallpaperMode, source: Option<String>) {
    if !document
        .get("wallpaper")
        .is_some_and(toml_edit::Item::is_table)
    {
        document["wallpaper"] = toml_edit::Item::Table(toml_edit::Table::new());
    }
    let mode_str = match mode {
        WallpaperMode::Image => "image",
        WallpaperMode::Video => "video",
        WallpaperMode::ThreeD => "3d",
        WallpaperMode::Parallax => "parallax",
    };
    document["wallpaper"]["mode"] = toml_edit::value(mode_str);
    if let Some(src) = source {
        document["wallpaper"]["source"] = toml_edit::value(src);
    } else if let Some(table) = document["wallpaper"].as_table_mut() {
        table.remove("source");
    }
}

/// Replace the complete `[input]` profile (touchpad, mouse, keyboard) while
/// preserving comments and unrelated keys.
fn apply_input(
    document: &mut DocumentMut,
    touchpad: &TouchpadConfig,
    mouse: tessera_primitives::input::MouseConfig,
    keyboard: tessera_primitives::input::KeyboardConfig,
    mappings: &[tessera_primitives::input::InputMapping],
) {
    if !document.get("input").is_some_and(toml_edit::Item::is_table) {
        document["input"] = toml_edit::Item::Table(toml_edit::Table::new());
    }
    for table in ["touchpad", "mouse", "keyboard"] {
        if !document["input"]
            .get(table)
            .is_some_and(toml_edit::Item::is_table)
        {
            document["input"][table] = toml_edit::Item::Table(toml_edit::Table::new());
        }
    }

    let touchpad_table = &mut document["input"]["touchpad"];
    touchpad_table["natural_scroll"] = toml_edit::value(touchpad.natural_scroll);
    touchpad_table["tap_to_click"] = toml_edit::value(touchpad.tap_to_click);
    touchpad_table["tap_and_drag"] = toml_edit::value(touchpad.tap_and_drag);
    touchpad_table["drag_lock"] = toml_edit::value(touchpad.drag_lock);
    touchpad_table["disable_while_typing"] = toml_edit::value(touchpad.disable_while_typing);
    touchpad_table["pointer_speed"] = toml_edit::value(f64::from(touchpad.pointer_speed));
    touchpad_table["scroll_speed"] = toml_edit::value(f64::from(touchpad.scroll_speed));
    touchpad_table["scroll_method"] = toml_edit::value(match touchpad.scroll_method {
        TouchpadScrollMethod::TwoFinger => "two-finger",
        TouchpadScrollMethod::Edge => "edge",
    });

    let mouse_table = &mut document["input"]["mouse"];
    mouse_table["natural_scroll"] = toml_edit::value(mouse.natural_scroll);
    mouse_table["pointer_speed"] = toml_edit::value(f64::from(mouse.pointer_speed));
    mouse_table["scroll_speed"] = toml_edit::value(f64::from(mouse.scroll_speed));

    let keyboard_table = &mut document["input"]["keyboard"];
    keyboard_table["repeat_rate"] = toml_edit::value(i64::from(keyboard.repeat_rate));
    keyboard_table["repeat_delay_ms"] = toml_edit::value(i64::from(keyboard.repeat_delay_ms));

    // The mapping array is part of the complete Input profile. Rebuild it in
    // place so comments on the three device tables survive while removed
    // bindings cannot linger as stale array entries.
    let mut table = toml_edit::ArrayOfTables::new();
    for mapping in mappings {
        let mut entry = toml_edit::Table::new();
        entry["device"] = toml_edit::value(mapping.device.clone());
        entry["output"] = toml_edit::value(mapping.output.clone());
        table.push(entry);
    }
    if let Some(input) = document["input"].as_table_mut() {
        if table.is_empty() {
            input.remove("mapping");
        } else {
            input["mapping"] = toml_edit::Item::ArrayOfTables(table);
        }
    }
}

fn apply_output(document: &mut DocumentMut, settings: tessera_desktop::settings::DisplaySettings) {
    let tessera_desktop::settings::DisplaySettings {
        connector,
        role,
        mode,
        scale,
        position,
        primary,
        vrr,
        tentative: _,
    } = settings;
    let mirror_source = role
        .as_ref()
        .and_then(tessera_desktop::output::OutputRole::mirror_source)
        .map(str::to_owned);
    if !document
        .get("output")
        .is_some_and(toml_edit::Item::is_array_of_tables)
    {
        document["output"] = toml_edit::Item::ArrayOfTables(toml_edit::ArrayOfTables::new());
    }
    let outputs = document["output"]
        .as_array_of_tables_mut()
        .expect("output was normalized to an array of tables");

    if primary {
        for table in outputs.iter_mut() {
            if table.get("connector").and_then(toml_edit::Item::as_str) != Some(connector.as_str())
            {
                table.remove("primary");
            }
        }
        for index in (0..outputs.len()).rev() {
            if outputs
                .get(index)
                .is_some_and(|table| !output_table_has_override(table))
            {
                outputs.remove(index);
            }
        }
    }

    let index = (0..outputs.len())
        .rev()
        .find(|index| {
            outputs.get(*index).is_some_and(|table| {
                table.get("connector").and_then(toml_edit::Item::as_str) == Some(connector.as_str())
            })
        })
        .unwrap_or_else(|| {
            let mut table = toml_edit::Table::new();
            table["connector"] = toml_edit::value(connector.as_str());
            outputs.push(table);
            outputs.len() - 1
        });
    let output = outputs
        .get_mut(index)
        .expect("selected output table must still exist");
    output["connector"] = toml_edit::value(connector);
    match mirror_source {
        Some(source) => {
            output["role"] = toml_edit::value("mirror");
            output["mirror_of"] = toml_edit::value(source);
            match mode {
                Some(mode) => output["mode"] = toml_edit::value(format_mode_spec(mode)),
                None => {
                    output.remove("mode");
                }
            }
            output.remove("scale");
            output.remove("position");
            output.remove("primary");
        }
        None => {
            match role {
                Some(tessera_desktop::output::OutputRole::Extend) => {
                    output["role"] = toml_edit::value("extend");
                }
                _ => {
                    output.remove("role");
                }
            }
            output.remove("mirror_of");
            match mode {
                Some(mode) => output["mode"] = toml_edit::value(format_mode_spec(mode)),
                None => {
                    output.remove("mode");
                }
            }
            match scale {
                Some(scale) => output["scale"] = toml_edit::value(scale),
                None => {
                    output.remove("scale");
                }
            }
            match position {
                Some(position) => {
                    let mut position_table = toml_edit::InlineTable::new();
                    position_table.insert("x", toml_edit::Value::from(i64::from(position.x)));
                    position_table.insert("y", toml_edit::Value::from(i64::from(position.y)));
                    output["position"] =
                        toml_edit::Item::Value(toml_edit::Value::InlineTable(position_table));
                }
                None => {
                    output.remove("position");
                }
            }
            if primary {
                output["primary"] = toml_edit::value(true);
            } else {
                output.remove("primary");
            }
        }
    }
    if let Some(vrr) = vrr {
        match vrr {
            tessera_desktop::output::VrrMode::Off => {
                output.remove("vrr");
            }
            tessera_desktop::output::VrrMode::On => {
                output["vrr"] = toml_edit::value("on");
            }
            tessera_desktop::output::VrrMode::Automatic => {
                output["vrr"] = toml_edit::value("auto");
            }
        }
    }
    // An Automatic edit that clears the last override must not leave an
    // entry that the schema rejects as "has no effect".
    let keep = output_table_has_override(output);
    if !keep {
        outputs.remove(index);
    }
}

fn apply_display_topology(
    document: &mut DocumentMut,
    topology: tessera_desktop::output::DisplayTopology,
) {
    if !document
        .get("display")
        .is_some_and(toml_edit::Item::is_table)
    {
        document["display"] = toml_edit::Item::Table(toml_edit::Table::new());
    }
    let name = match topology {
        tessera_desktop::output::DisplayTopology::Auto => "auto",
        tessera_desktop::output::DisplayTopology::Extend => "extend",
        tessera_desktop::output::DisplayTopology::Mirror => "mirror",
    };
    document["display"]["topology"] = toml_edit::value(name);
}

fn editable_document(path: &Path) -> Result<DocumentMut, LoadError> {
    match read_config_text(path) {
        Ok(text) => text
            .parse::<DocumentMut>()
            .map_err(|error| LoadError::Invalid {
                path: path.into(),
                diagnostics: vec![Diagnostic::new(None, format!("existing file: {error}"))],
            }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let mut document = DocumentMut::new();
            document["schema_version"] = toml_edit::value(i64::from(SUPPORTED_SCHEMA_VERSION));
            Ok(document)
        }
        Err(source) => Err(LoadError::Read {
            path: path.into(),
            source,
        }),
    }
}

fn output_table_has_override(table: &toml_edit::Table) -> bool {
    [
        "scale",
        "mode",
        "position",
        "transform",
        "role",
        "mirror_of",
        "vrr",
        "sdr_white_nits",
        "icc_profile",
    ]
    .iter()
    .any(|key| table.contains_key(key))
        || table
            .get("primary")
            .and_then(toml_edit::Item::as_bool)
            .unwrap_or(false)
        || table
            .get("hdr")
            .and_then(toml_edit::Item::as_bool)
            .unwrap_or(false)
        || table
            .get("deep_color")
            .and_then(toml_edit::Item::as_bool)
            .unwrap_or(false)
}

fn format_mode_spec(mode: tessera_desktop::output::ModeSpec) -> String {
    match mode.refresh_hz {
        Some(refresh) => format!("{}x{}@{refresh}", mode.width, mode.height),
        None => format!("{}x{}", mode.width, mode.height),
    }
}

fn write_document_atomic(
    path: &Path,
    contents: &str,
    expected: Option<&ReloadWatcher>,
) -> Result<(FileStamp, std::io::Result<()>), LoadError> {
    let Some(parent) = path.parent() else {
        return Err(LoadError::Write {
            path: path.into(),
            source: std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "configuration path has no parent directory",
            ),
        });
    };
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    std::fs::create_dir_all(parent).map_err(|source| LoadError::Write {
        path: path.into(),
        source,
    })?;
    let directory = std::fs::File::open(parent).map_err(|source| LoadError::Write {
        path: path.into(),
        source,
    })?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("config.toml");
    let mut temporary = None;
    for attempt in 0..32_u32 {
        let candidate = parent.join(format!(
            ".{file_name}.tessera-{}-{attempt}.tmp",
            std::process::id()
        ));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => {
                temporary = Some((candidate, file));
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(source) => {
                return Err(LoadError::Write {
                    path: path.into(),
                    source,
                });
            }
        }
    }
    let Some((temporary_path, mut file)) = temporary else {
        return Err(LoadError::Write {
            path: path.into(),
            source: std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "could not allocate a temporary configuration file",
            ),
        });
    };
    let write_result = (|| -> std::io::Result<FileStamp> {
        file.write_all(contents.as_bytes())?;
        file.sync_all()?;
        let stamp = FileStamp::read(file.metadata()?)?;
        drop(file);
        if expected.is_some_and(|baseline| !baseline.is_current(path)) {
            return Err(std::io::Error::other(
                "display configuration changed on disk",
            ));
        }
        std::fs::rename(&temporary_path, path)?;
        Ok(stamp)
    })();
    let stamp = write_result.map_err(|source| {
        let _ = std::fs::remove_file(&temporary_path);
        LoadError::Write {
            path: path.into(),
            source,
        }
    })?;
    Ok((stamp, directory.sync_all()))
}

/// The default config path: `$XDG_CONFIG_HOME/tessera/config.toml`, falling back
/// to `~/.config/tessera/config.toml` (ADR-0208). `None` when the home directory cannot be determined.
pub fn default_path() -> Option<PathBuf> {
    xdg_config_dir().map(|d| d.join("tessera").join("config.toml"))
}

/// Convert a byte offset into a 1-based source line by counting newlines
/// before it. Used only to enrich parse-error diagnostics; never panics.
fn byte_to_line(text: &str, offset: usize) -> usize {
    let upto = offset.min(text.len());
    1 + text[..upto].bytes().filter(|&b| b == b'\n').count()
}

#[derive(Debug, PartialEq, Eq)]
struct FileStamp {
    device: u64,
    inode: u64,
    length: u64,
    modified: std::time::SystemTime,
}

impl FileStamp {
    fn read(metadata: std::fs::Metadata) -> std::io::Result<Self> {
        use std::os::unix::fs::MetadataExt;
        Ok(Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            length: metadata.len(),
            modified: metadata.modified()?,
        })
    }

    fn at(path: &Path) -> Option<Self> {
        std::fs::metadata(path).and_then(Self::read).ok()
    }
}

/// File identity and modification tracker for a configuration worker.
#[derive(Debug)]
pub struct ReloadWatcher {
    last: Option<FileStamp>,
}

impl ReloadWatcher {
    /// Capture the file's current state. An absent file has no baseline.
    pub fn at(path: &Path) -> Self {
        Self {
            last: FileStamp::at(path),
        }
    }

    /// Check whether a prepared operation still refers to the tracked file.
    pub fn is_current(&self, path: &Path) -> bool {
        FileStamp::at(path) == self.last
    }

    /// Consume a create, modify, replace, or delete transition.
    pub fn changed(&mut self, path: &Path) -> bool {
        let current = FileStamp::at(path);
        if current == self.last {
            return false;
        }
        self.last = current;
        true
    }
}

#[cfg(test)]
mod tests;
