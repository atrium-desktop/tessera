//! Declarative configuration for tessera.
//!
//! The main TOML file at `$XDG_CONFIG_HOME/tessera/config.toml` (defaulting to
//! `~/.config/tessera/config.toml`) is the source of truth for user-tunable
//! behavior. The file carries an explicit [`SUPPORTED_SCHEMA_VERSION`]; a
//! future-incompatible change bumps it and ships a migration note in the
//! CHANGELOG. The loader never silently ignores a problem: a malformed or
//! unsupported file is reported as structured [`Diagnostic`]s.
//!
//! The loader uses [`tessera_desktop`] for shared preferences and keymaps,
//! and [`tessera_theme`] for palette validation. It has no gfx,
//! optics-ui, or Wayland dependency, so it is unit-testable in isolation. See
//! [ADR-0026](../../docs/adr/0026-configuration-system.md).
//!
//! The worker checks the baseline from [`ReloadWatcher::load`] for changes
//! to the document and its optional named theme. Only the I/O boundary
//! resolves files. [`Config::parse`] validates a standalone document.

use std::io::Write;
use std::path::{Path, PathBuf};

use tessera_desktop::keybind::Keybind;
use tessera_desktop::keybind::Keymap;
use tessera_desktop::power::PowerProfiles;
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
mod theme;
pub use migration::{ConfigMigration, MigrationOutcome, migrate_file, migrate_text};

/// The schema `schema_version` this build understands. A file whose
/// `schema_version` differs is rejected with a precise diagnostic rather
/// than guessed at; bumping this is a real event documented in the CHANGELOG.
pub const SUPPORTED_SCHEMA_VERSION: u32 = 2;

pub use tessera_desktop::settings::{SoundConfig, SoundTheme};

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
    #[serde(default, deserialize_with = "profiles::read_profiles")]
    pub idle: PowerProfiles,

    /// Session sound feedback, independent of the system volume.
    #[serde(default)]
    pub sounds: SoundConfig,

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

    /// Supervised Wayland input-method daemon configuration (ADR-0307),
    /// written as `[input_method]`.
    #[serde(default)]
    pub input_method: InputMethodConfig,
}

/// The `[input_method]` section (ADR-0307): supervised Wayland input-method
/// daemon launched with a pre-authenticated `WAYLAND_SOCKET`.
///
/// The compositor grants `Action::InputInject` (`zwp_input_method_manager_v2`
/// and `zwp_virtual_keyboard_manager_v1`) exclusively to this supervised
/// endpoint while keeping the public `WAYLAND_DISPLAY` socket fail-closed.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputMethodConfig {
    /// Enable or disable the supervised input-method daemon without clearing
    /// `command`. Defaults to `true`; an empty `command` disables launch.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Executable and arguments (`argv`) of the Wayland input-method daemon,
    /// e.g. `["typio"]` or `["/usr/bin/typio", "-v"]`. Empty disables launch.
    #[serde(default)]
    pub command: Vec<String>,
}

impl Default for InputMethodConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            command: Vec::new(),
        }
    }
}

impl InputMethodConfig {
    /// Returns the configured argv when supervised input-method launch is
    /// enabled and non-empty.
    pub fn effective_command(&self) -> Option<&[String]> {
        (self.enabled && !self.command.is_empty()).then_some(self.command.as_slice())
    }
}

/// The `[network]` section: which live network service owns the host's
/// station networking (ADR-0242).
///
/// `auto` prefers Kestrel and tries NetworkManager only when Kestrel is
/// absent. Selection leaves stopped services alone. Explicit names never
/// fall back. The compositor does not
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
/// sinks when the receiver omits video capabilities.
pub const DEFAULT_CAST_VIDEO_FORMATS: &str =
    "38 00 01 01 00000020 00000000 00000000 00 0000 0000 00 none none";

/// The `[cast]` section: Miracast discovery and session policy (ADR-0192).
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CastConfig {
    #[serde(default)]
    pub video: tessera_desktop::cast::CastPreferences,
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
            video: Default::default(),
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
        if let Err(error) = self.video.validate() {
            diagnostics.push(Diagnostic::new(Some("cast.video".into()), error));
        }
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

    /// The `SCHED_RR` priority level (1..=99) for the compositor frame thread.
    /// Lower than the kernel's internal CRITICAL tasks so the compositor never
    /// stacks above them. Default 10 (a modest realtime level; the user
    /// manager's `LimitRTPRIO` drop-in must grant at least this).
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
    /// Stem of `themes/<name>.toml` next to `config.toml`.
    pub theme: Option<String>,
    #[serde(skip)]
    pub resolved_theme: Option<tessera_theme::ColorTheme>,
    /// A failed optional asset must not invalidate unrelated desktop settings.
    #[serde(skip)]
    pub theme_error: Option<String>,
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
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DockConfig {
    #[serde(default)]
    pub pinned: Vec<String>,
    #[serde(default)]
    pub autopopulate: bool,
    #[serde(default)]
    pub position: tessera_desktop::dock::DockPosition,
    #[serde(default)]
    pub minimize_animation: tessera_desktop::dock::MinimizeAnimationStyle,
}

/// One user-configured Hot Zone binding entry under `[[hot_zones.binding]]`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HotZoneBindingConfig {
    /// Edge to mount on (`top`, `bottom`, `left`, `right`). Mutually exclusive with `corner`.
    #[serde(default)]
    pub edge: Option<tessera_desktop::dock::DockPosition>,
    /// Normalized position along the edge (`0.0..=1.0`, default `0.5`). Valid only with `edge`.
    #[serde(default)]
    pub at: Option<tessera_desktop::hot_zone::EdgeOffset>,
    /// Corner to mount on (`top-left`, `top-right`, `bottom-left`, `bottom-right`).
    /// Mutually exclusive with `edge`.
    #[serde(default)]
    pub corner: Option<tessera_desktop::hot_zone::Corner>,
    #[serde(default)]
    pub secondary: Option<tessera_desktop::hot_zone::HotZoneTarget>,
    pub target: tessera_desktop::hot_zone::HotZoneTarget,
    /// Optional trigger mode override; defaults to the target component's
    /// declared `default_trigger`.
    #[serde(default)]
    pub trigger: Option<tessera_desktop::hot_zone::HotZoneTrigger>,
}

impl HotZoneBindingConfig {
    /// Resolve the configured `edge`/`at` or `corner` fields into a [`tessera_desktop::hot_zone::HotZonePlace`].
    pub fn place(&self) -> Result<tessera_desktop::hot_zone::HotZonePlace, &'static str> {
        match (self.edge, self.corner) {
            (Some(edge), None) => Ok(tessera_desktop::hot_zone::HotZonePlace::edge(
                edge,
                self.at.unwrap_or_default(),
            )),
            (None, Some(corner)) => {
                if self.at.is_some() {
                    Err("only edge bindings accept 'at'")
                } else {
                    Ok(tessera_desktop::hot_zone::HotZonePlace::corner(corner))
                }
            }
            (Some(_), Some(_)) => Err("specify either 'edge' or 'corner', not both"),
            (None, None) => Err("specify either 'edge' or 'corner'"),
        }
    }
}

/// The `[hot_zones]` section: flexible screen perimeter triggers.
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HotZonesConfig {
    /// Pointer proximity radius (logical pixels) within which bound Hot Zones
    /// reveal their bezel-flush affordance.
    #[serde(default = "default_hot_zone_proximity_px")]
    pub proximity_px: f32,
    /// Continuous dwell duration (ms) for `Hover`-triggered zones.
    #[serde(default = "default_hot_zone_hover_dwell_ms")]
    pub hover_dwell_ms: u32,
    /// Explicit perimeter bindings (`[[hot_zones.binding]]`). When `None`, the
    /// compositor uses the default perimeter mapping seeded with `[dock] position`.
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
                    .filter_map(|entry| {
                        let place = entry.place().ok()?;
                        Some(tessera_desktop::hot_zone::HotZoneBinding {
                            place,
                            secondary: entry.secondary,
                            target: entry.target,
                            trigger: entry
                                .trigger
                                .unwrap_or_else(|| entry.target.capability().default_trigger),
                        })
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
        if let Some(entries) = &self.bindings {
            let mut place_error = false;
            for entry in entries {
                if let Err(msg) = entry.place() {
                    diagnostics.push(Diagnostic::new(Some("hot_zones.binding".into()), msg));
                    place_error = true;
                }
            }
            if place_error {
                return diagnostics;
            }
        }
        if let Err(err) = self.resolve(dock_position).validate() {
            match err {
                tessera_desktop::hot_zone::HotZoneValidationError::DuplicateCorner { corner } => {
                    diagnostics.push(Diagnostic::new(
                        Some("hot_zones.binding".into()),
                        format!("duplicate hot-zone corner '{}'", corner.name()),
                    ));
                }
                tessera_desktop::hot_zone::HotZoneValidationError::OverlappingEdge { edge } => {
                    diagnostics.push(Diagnostic::new(
                        Some("hot_zones.binding".into()),
                        format!(
                            "hot-zone bindings on '{}' edge are too close together",
                            edge.name()
                        ),
                    ));
                }
                tessera_desktop::hot_zone::HotZoneValidationError::UnsupportedPlace {
                    target,
                    place,
                } => {
                    let place_name = match place {
                        tessera_desktop::hot_zone::HotZonePlace::Edge { edge, .. } => edge.name(),
                        tessera_desktop::hot_zone::HotZonePlace::Corner { corner } => corner.name(),
                    };
                    diagnostics.push(Diagnostic::new(
                        Some("hot_zones.binding".into()),
                        format!(
                            "component '{}' cannot be mounted on hot-zone '{}'",
                            target.name(),
                            place_name
                        ),
                    ));
                }
                tessera_desktop::hot_zone::HotZoneValidationError::InvalidSecondary => diagnostics
                    .push(Diagnostic::new(
                        Some("hot_zones.binding.secondary".into()),
                        "secondary requires a click binding with a different primary target",
                    )),
                tessera_desktop::hot_zone::HotZoneValidationError::DuplicateDockBinding => {
                    diagnostics.push(Diagnostic::new(
                        Some("hot_zones.binding".into()),
                        "only one hot-zone binding may mount the dock",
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

/// The wallpaper rendering strategy selected by [`WallpaperConfig`].
pub use tessera_desktop::settings::WallpaperMode;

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
    #[serde(default = "default_wallpaper_pause_on_battery")]
    pub pause_on_battery: bool,
}

const fn default_wallpaper_max_shift() -> f32 {
    32.0
}

const fn default_wallpaper_transition_ms() -> u32 {
    240
}

const fn default_wallpaper_pause_on_battery() -> bool {
    true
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
            pause_on_battery: default_wallpaper_pause_on_battery(),
        }
    }
}

impl From<&WallpaperConfig> for tessera_desktop::settings::WallpaperSettings {
    fn from(config: &WallpaperConfig) -> Self {
        Self {
            mode: config.mode,
            source: config.source.clone(),
            background: config.background.clone(),
            max_shift: config.max_shift,
            transition_ms: config.transition_ms,
            layers: config
                .layers
                .iter()
                .map(|layer| tessera_desktop::settings::WallpaperLayer {
                    path: layer.path.clone(),
                    depth: layer.depth,
                })
                .collect(),
            pause_on_battery: config.pause_on_battery,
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

mod parse;
mod profiles;
mod store;

pub use parse::load;
use parse::read_config_text;
pub use store::{ConfigCommit, ConfigEdit, ConfigStore, ReloadWatcher, default_path};
use store::{byte_to_line, write_document_atomic};

#[cfg(test)]
mod tests;
