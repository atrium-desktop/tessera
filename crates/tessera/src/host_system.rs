//! Host system abstraction for live hardware mutations and telemetry probing.
//!
//! Separates real Linux host commands and sysfs probes from the compositor runtime,
//! enabling deterministic, zero-side-effect simulation through [`MockHostSystem`] in
//! preview and testing environments.
//!
//! Audio does **not** live here (ADR-0216). Its observation and intent contract
//! is [`crate::audio`], which this module composes: the sound server's graph is
//! a subsystem with its own parse seam, its own captured-document tests, and its
//! own mock, and folding it into the same file as `brightnessctl` and battery
//! sysfs would have made the one seam every test needs the least reviewable part
//! of the crate. What stays here is the composition: one `ForkedStatus` per full
//! probe, so a caller cannot accidentally observe two different moments of the
//! audio graph.

use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};

use crate::audio::{AudioBackend, AudioSnapshot, PipeWireBackend};
use crate::host_command::run_host_command;

pub use tessera_desktop::system::BatteryStatus;
pub use tessera_desktop::system::NetworkState;
pub use tessera_desktop::system::SystemStatus;
use tessera_desktop::system::{BatteryAggregate, BatteryCell, BatteryDirection, BatteryEstimator};

/// Everything the status poller learns from probes that fork a subprocess, as
/// one coherent record so a new field cannot be silently dropped by the cheap
/// poll between full probes.
///
/// The cheap `/sys` pass reuses these values; it must carry all of them or the
/// snapshot would forget, say, which outputs exist every second poll — the
/// panel would then flicker its output list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ForkedStatus {
    /// The whole audio observation — inventories, defaults, levels, and the
    /// live capture flag — as one value (ADR-0215, ADR-0216).
    pub audio: AudioSnapshot,
    pub wifi_enabled: Option<bool>,
    pub wifi_ssid: Option<String>,
}

/// Backend-neutral contract for host system controls and status observation.
///
/// Audio is deliberately expressed here in the same verbs the compositor needs
/// and delegated to [`crate::audio`] by both implementations, so the runtime has
/// one dependency to inject and the audio contract has one owner.
pub trait HostSystem: Send + Sync {
    /// Mutate audio output volume level (0..=100).
    fn set_volume(&self, level: u8) -> Result<(), String>;

    /// Adjust audio output volume by delta (-100..=100).
    fn step_volume(&self, delta: i8) -> Result<(), String>;

    /// Toggle audio output mute state.
    fn toggle_mute(&self) -> Result<(), String>;

    /// Route playback to the named audio output (ADR-0215), by the sound
    /// server's own node name. The server owns the routing; this is a request
    /// to it, and success means the request was accepted, not that every
    /// already-running stream moved (a stream may pin its target).
    fn set_audio_output(&self, name: &str) -> Result<(), String>;

    /// Route new capture streams to the named audio input (ADR-0216), by the
    /// sound server's own node name.
    fn set_audio_input(&self, name: &str) -> Result<(), String>;

    /// Switch the active profile of the named audio device (`device.name`) to
    /// the named profile (`EnumProfile.name`).
    fn set_audio_profile(&self, device: &str, profile: &str) -> Result<(), String>;

    /// Set the default input's capture volume percentage (ADR-0216).
    fn set_microphone_volume(&self, level: u8) -> Result<(), String>;

    /// Toggle the default input's mute (ADR-0216). Separate from
    /// [`HostSystem::toggle_mute`] on purpose: silencing the microphone is a
    /// privacy action and must not be reachable from the playback fader.
    fn toggle_microphone_mute(&self) -> Result<(), String>;

    /// Set screen backlight brightness (1..=100).
    fn set_brightness(&self, level: u8) -> Result<(), String>;

    /// Set keyboard backlight brightness in percent (0..=100) (ADR-0168).
    fn set_keyboard_brightness(&self, level: u8) -> Result<(), String>;

    /// Dispatch session suspend.
    fn suspend(&self) -> Result<(), String>;

    /// Dispatch system reboot.
    fn reboot(&self) -> Result<(), String>;

    /// Dispatch system power off.
    fn power_off(&self) -> Result<(), String>;

    /// Detect complete system status snapshot.
    fn detect_status(&self) -> SystemStatus;

    /// Detect lightweight system status (cheap /sys read without forking),
    /// reusing the forked readings it cannot observe.
    fn detect_status_lightweight(&self, last: &ForkedStatus) -> SystemStatus;

    /// Probe the forked half of the status snapshot.
    fn detect_forked_status(&self) -> ForkedStatus;
}

/// Production Linux host system backend interacting with live OS services
/// (`brightnessctl`, `rfkill`, `systemctl`) and, for audio, the sound server's
/// own CLI bridge (ADR-0216).
#[derive(Debug, Clone)]
pub struct LiveHostSystem {
    audio: Arc<dyn AudioBackend>,
    /// Smooths the battery estimate across probes (ADR-0312). Both the full
    /// and the cheap pass feed it; the probes run on one helper thread.
    battery: Arc<Mutex<BatteryEstimator>>,
    /// The estimator's monotonic clock.
    started: std::time::Instant,
}

impl Default for LiveHostSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl LiveHostSystem {
    pub fn new() -> Self {
        Self {
            audio: Arc::new(PipeWireBackend::new()),
            battery: Arc::new(Mutex::new(BatteryEstimator::default())),
            started: std::time::Instant::now(),
        }
    }

    /// Read every system battery and fold it into the smoothed estimate.
    fn battery(&self) -> Option<BatteryStatus> {
        let reading = BatteryAggregate::fold(&battery_cells(Path::new(POWER_SUPPLIES)))?;
        let mut estimator = self.battery.lock().unwrap_or_else(|e| e.into_inner());
        Some(estimator.observe(reading, self.started.elapsed()))
    }
}

impl HostSystem for LiveHostSystem {
    fn set_volume(&self, level: u8) -> Result<(), String> {
        self.audio.set_output_volume(level)
    }

    fn step_volume(&self, delta: i8) -> Result<(), String> {
        self.audio.step_output_volume(delta)
    }

    fn toggle_mute(&self) -> Result<(), String> {
        self.audio.toggle_output_mute()
    }

    fn set_audio_output(&self, name: &str) -> Result<(), String> {
        self.audio.set_output(name)
    }

    fn set_audio_input(&self, name: &str) -> Result<(), String> {
        self.audio.set_input(name)
    }

    fn set_audio_profile(&self, device: &str, profile: &str) -> Result<(), String> {
        self.audio.set_profile(device, profile)
    }

    fn set_microphone_volume(&self, level: u8) -> Result<(), String> {
        self.audio.set_input_volume(level)
    }

    fn toggle_microphone_mute(&self) -> Result<(), String> {
        self.audio.toggle_input_mute()
    }

    fn set_brightness(&self, level: u8) -> Result<(), String> {
        let amount = format!("{level}%");
        run_host_command("brightnessctl", &["--class=backlight", "set", &amount])
    }

    fn set_keyboard_brightness(&self, level: u8) -> Result<(), String> {
        let amount = format!("{level}%");
        run_host_command(
            "brightnessctl",
            &["--device=*::kbd_backlight", "set", &amount],
        )
    }

    fn suspend(&self) -> Result<(), String> {
        run_host_command("systemctl", &["--no-block", "suspend"])
    }

    fn reboot(&self) -> Result<(), String> {
        run_host_command("systemctl", &["--no-block", "reboot"])
    }

    fn power_off(&self) -> Result<(), String> {
        run_host_command("systemctl", &["--no-block", "poweroff"])
    }

    fn detect_status(&self) -> SystemStatus {
        self.detect_status_lightweight(&detect_forked_status())
    }

    fn detect_status_lightweight(&self, last: &ForkedStatus) -> SystemStatus {
        SystemStatus {
            battery: self.battery(),
            ..detect_system_status_lightweight(last)
        }
    }

    fn detect_forked_status(&self) -> ForkedStatus {
        detect_forked_status()
    }
}

/// Simulated in-memory host system state for deterministic testing and preview.
#[derive(Debug, Clone)]
pub struct MockHostState {
    pub brightness: Option<u8>,
    pub kbd_brightness: Option<u8>,
    /// Distinct illumination steps the simulated keyboard backlight exposes;
    /// `None` models fine-grained/unknown hardware (ADR-0168 amendment).
    pub kbd_brightness_levels: Option<u8>,
    pub bluetooth_enabled: Option<bool>,
    pub battery: Option<BatteryStatus>,
    pub network: NetworkState,
    pub network_interface: String,
    pub wifi_ssid: Option<String>,
    pub wifi_enabled: Option<bool>,
    pub last_power_action: Option<String>,
}

impl Default for MockHostState {
    fn default() -> Self {
        Self {
            brightness: Some(80),
            kbd_brightness: Some(66),
            // The mock models a stepped backlight, matching the four-rung
            // ladder preview shows.
            kbd_brightness_levels: Some(4),
            bluetooth_enabled: Some(true),
            battery: Some(BatteryStatus {
                percent: 88,
                charging: true,
                time: tessera_desktop::system::BatteryTime::Minutes(25),
            }),
            network: NetworkState::Wifi,
            network_interface: "wlan0".into(),
            wifi_ssid: Some("Home-WiFi-5G".into()),
            wifi_enabled: Some(true),
            last_power_action: None,
        }
    }
}

/// Headless controllable mock host system backend for testing and preview.
#[derive(Debug, Clone)]
pub struct MockHostSystem {
    state: Arc<Mutex<MockHostState>>,
    audio: Arc<crate::audio::MockAudioBackend>,
}

impl Default for MockHostSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl MockHostSystem {
    pub fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(MockHostState::default())),
            audio: Arc::new(crate::audio::MockAudioBackend::new()),
        }
    }

    /// The mock's mutable session facts, so a test can assert what the host
    /// recorded (a power action, an output blank) after driving it through the
    /// real trait surface.
    #[cfg(test)]
    pub fn state(&self) -> Arc<Mutex<MockHostState>> {
        self.state.clone()
    }

    /// The mock sound server this host delegates audio to, so a test can script
    /// capture flags, inventories, and failures directly (ADR-0216).
    #[cfg(test)]
    pub fn audio(&self) -> &crate::audio::MockAudioBackend {
        &self.audio
    }
}

impl HostSystem for MockHostSystem {
    fn set_volume(&self, level: u8) -> Result<(), String> {
        self.audio.set_output_volume(level)
    }

    fn step_volume(&self, delta: i8) -> Result<(), String> {
        self.audio.step_output_volume(delta)
    }

    fn toggle_mute(&self) -> Result<(), String> {
        self.audio.toggle_output_mute()
    }

    fn set_audio_output(&self, name: &str) -> Result<(), String> {
        self.audio.set_output(name)
    }

    fn set_audio_input(&self, name: &str) -> Result<(), String> {
        self.audio.set_input(name)
    }

    fn set_audio_profile(&self, device: &str, profile: &str) -> Result<(), String> {
        self.audio.set_profile(device, profile)
    }

    fn set_microphone_volume(&self, level: u8) -> Result<(), String> {
        self.audio.set_input_volume(level)
    }

    fn toggle_microphone_mute(&self) -> Result<(), String> {
        self.audio.toggle_input_mute()
    }

    fn set_brightness(&self, level: u8) -> Result<(), String> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.brightness = Some(level);
        Ok(())
    }

    fn set_keyboard_brightness(&self, level: u8) -> Result<(), String> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.kbd_brightness = Some(level);
        Ok(())
    }

    fn suspend(&self) -> Result<(), String> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.last_power_action = Some("suspend".into());
        Ok(())
    }

    fn reboot(&self) -> Result<(), String> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.last_power_action = Some("reboot".into());
        Ok(())
    }

    fn power_off(&self) -> Result<(), String> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.last_power_action = Some("power_off".into());
        Ok(())
    }

    fn detect_status(&self) -> SystemStatus {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut status = self.sysfs_status(&st);
        apply_audio(&mut status, &self.audio.snapshot());
        status
    }

    fn detect_status_lightweight(&self, _last: &ForkedStatus) -> SystemStatus {
        // The mock is free to observe; there is no process to fork.
        self.detect_status()
    }

    fn detect_forked_status(&self) -> ForkedStatus {
        // One lock, not one per field: `std::sync::Mutex` is not reentrant, and
        // two acquisitions in one expression self-deadlock.
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        ForkedStatus {
            audio: self.audio.snapshot(),
            wifi_enabled: state.wifi_enabled,
            wifi_ssid: state.wifi_ssid.clone(),
        }
    }
}

impl MockHostSystem {
    /// The `/sys` half of the mock snapshot: everything the mock models that
    /// does not come from the sound server.
    fn sysfs_status(&self, st: &MockHostState) -> SystemStatus {
        SystemStatus {
            network: st.network,
            network_interface: st.network_interface.clone(),
            wifi_ssid: st.wifi_ssid.clone(),
            battery: st.battery,
            wifi_enabled: st.wifi_enabled,
            wifi_state: if st.wifi_ssid.is_some() {
                tessera_desktop::system::WifiLinkState::Connected
            } else {
                tessera_desktop::system::WifiLinkState::Disconnected
            },
            wifi_networks: Vec::new(),
            bluetooth_enabled: st.bluetooth_enabled,
            // The Bluetooth subsystem (ADR-0175) overlays state/devices from
            // the mock backend each tick; the mock host only owns the boolean.
            bluetooth_state: tessera_desktop::system::BluetoothLinkState::Disabled,
            bluetooth_devices: Vec::new(),
            brightness: st.brightness,
            kbd_brightness: st.kbd_brightness,
            kbd_brightness_levels: st.kbd_brightness_levels,
            ..SystemStatus::default()
        }
    }
}

/// Overlay one audio observation onto a status snapshot.
///
/// The single place the audio fields are copied, so the full and the cheap pass
/// cannot drift: a new audio field added to [`AudioSnapshot`] is wired here once
/// and both passes gain it (`[INV-AUDIO-6]`).
fn apply_audio(status: &mut SystemStatus, audio: &AudioSnapshot) {
    status.volume = audio.output_volume;
    status.muted = audio.output_muted;
    status.audio_outputs = audio.outputs.clone();
    status.audio_inputs = audio.inputs.clone();
    status.audio_devices = audio.devices.clone();
    status.microphone_volume = audio.input_volume;
    status.microphone_muted = audio.input_muted;
    status.microphone_active = audio.capturing;
}

/// Probe every status field whose source is a cheap `/sys` read, reusing the
/// fork+exec readings it cannot observe (the sound server's graph, the radio's
/// soft-block).
fn detect_system_status_lightweight(last: &ForkedStatus) -> SystemStatus {
    let (network, network_interface) = detect_network();
    let (kbd_level, kbd_levels) = detect_keyboard_backlight();
    let wifi_state = if last.wifi_ssid.is_some() {
        tessera_desktop::system::WifiLinkState::Connected
    } else if last.wifi_enabled == Some(false) {
        tessera_desktop::system::WifiLinkState::Disabled
    } else {
        tessera_desktop::system::WifiLinkState::Disconnected
    };
    let mut status = SystemStatus {
        network,
        network_interface,
        wifi_ssid: last.wifi_ssid.clone(),
        // The battery is read by the host, which owns its estimator.
        battery: None,
        power: detect_power(),
        wifi_enabled: last.wifi_enabled,
        wifi_state,
        wifi_networks: Vec::new(),
        // Only the provider can confirm a controllable adapter (ADR-0175).
        bluetooth_enabled: None,
        bluetooth_state: tessera_desktop::system::BluetoothLinkState::Unavailable,
        bluetooth_devices: Vec::new(),
        brightness: detect_brightness(),
        kbd_brightness: kbd_level,
        kbd_brightness_levels: kbd_levels,
        ..SystemStatus::default()
    };
    apply_audio(&mut status, &last.audio);
    status
}

/// Run every forked probe: the sound server's whole audio observation and the
/// radio's soft-block.
///
/// The audio half is one call, so the inventories, the default markers, the
/// levels, and the live capture flag always describe the same moment of a graph
/// that is moving under the desktop (`[INV-AUDIO-6]`).
fn detect_forked_status() -> ForkedStatus {
    ForkedStatus {
        audio: PipeWireBackend::new().snapshot(),
        wifi_enabled: detect_wifi_radio(),
        wifi_ssid: None,
    }
}

fn detect_network() -> (NetworkState, String) {
    let Ok(entries) = fs::read_dir("/sys/class/net") else {
        return (NetworkState::Offline, String::new());
    };
    let mut wired: Option<String> = None;
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name == "lo" {
            continue;
        }
        let path = entry.path();
        let up = fs::read_to_string(path.join("operstate"))
            .map(|state| matches!(state.trim(), "up" | "unknown"))
            .unwrap_or(false);
        if !up {
            continue;
        }
        let name = name.to_string_lossy().into_owned();
        if path.join("wireless").is_dir() || name.starts_with("wl") {
            return (NetworkState::Wifi, name);
        }
        wired = wired.or(Some(name));
    }
    match wired {
        Some(name) => (NetworkState::Wired, name),
        None => (NetworkState::Offline, String::new()),
    }
}

/// Where the kernel lists power supplies.
const POWER_SUPPLIES: &str = "/sys/class/power_supply";

/// A system battery: a `Battery` supply that is not a peripheral's (a mouse
/// or headset reports `scope` = `Device`). The one classification the battery
/// reading and the power source share.
fn is_system_battery(read: &dyn Fn(&str) -> String) -> bool {
    read("type") == "Battery" && read("scope") != "Device"
}

/// Every system battery under a `power_supply` tree, normalized to energy.
///
/// Energy firmware reports `energy_*` (µWh) and `power_now` (µW); charge
/// firmware reports `charge_*` (µAh) and `current_now` (µA), converted to
/// energy through `voltage_min_design` (or `voltage_now`). Some firmware signs
/// the rate by direction; the magnitude is what moves.
fn battery_cells(supplies: &Path) -> Vec<BatteryCell> {
    let Ok(entries) = fs::read_dir(supplies) else {
        return Vec::new();
    };
    let mut cells: Vec<(String, BatteryCell)> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let read = |name: &str| {
                fs::read_to_string(path.join(name))
                    .map(|value| value.trim().to_owned())
                    .unwrap_or_default()
            };
            if !is_system_battery(&read) {
                return None;
            }
            let percent = read("capacity").parse::<u64>().ok()?.min(100) as u8;
            let direction = match read("status").to_ascii_lowercase().as_str() {
                "charging" => BatteryDirection::Charging,
                "discharging" => BatteryDirection::Discharging,
                _ => BatteryDirection::Held,
            };
            let number = |name: &str| read(name).parse::<f64>().ok().map(f64::abs);
            let volts = number("voltage_min_design")
                .or_else(|| number("voltage_now"))
                .map(|uv| uv / 1e6);
            let energy = |name: &str, charge: &str| {
                number(name)
                    .map(|uwh| uwh / 1e6)
                    .or_else(|| Some(number(charge)? / 1e6 * volts?))
            };
            let rate_w = number("power_now")
                .map(|uw| uw / 1e6)
                .or_else(|| Some(number("current_now")? / 1e6 * volts?));
            Some((
                entry.file_name().to_string_lossy().into_owned(),
                BatteryCell {
                    percent,
                    direction,
                    energy_now_wh: energy("energy_now", "charge_now"),
                    energy_full_wh: energy("energy_full", "charge_full"),
                    rate_w,
                },
            ))
        })
        .collect();
    // Directory order is arbitrary; a stable order keeps the fold stable.
    cells.sort_by(|a, b| a.0.cmp(&b.0));
    cells.into_iter().map(|(_, cell)| cell).collect()
}

/// The power source and profile the chrome material policy reads.
fn detect_power() -> tessera_desktop::system::PowerState {
    power_state_from(
        Path::new(POWER_SUPPLIES),
        Path::new("/sys/firmware/acpi/platform_profile"),
    )
}

/// On battery means a system battery is discharging and no external supply
/// (mains, USB, USB-C) reports itself online. Discharging is the signal that
/// holds on hardware that exposes no adapter node; "online" guards the
/// firmware that reports a full battery as discharging while plugged in. A
/// peripheral battery (`scope` = `Device`, a mouse or headset) is ignored.
/// Power saver is the firmware profile power-profiles-daemon writes for its
/// "power-saver" mode.
fn power_state_from(supplies: &Path, profile: &Path) -> tessera_desktop::system::PowerState {
    let mut discharging = false;
    let mut external = false;
    if let Ok(entries) = fs::read_dir(supplies) {
        for entry in entries.flatten() {
            let path = entry.path();
            let read = |name: &str| {
                fs::read_to_string(path.join(name))
                    .map(|value| value.trim().to_owned())
                    .unwrap_or_default()
            };
            if is_system_battery(&read) {
                discharging |= read("status").eq_ignore_ascii_case("discharging");
                continue;
            }
            match read("type").as_str() {
                "Mains" | "USB" | "USB_C" | "USB_PD" | "USB_PD_DRP" | "Wireless" => {
                    external |= read_u64(&path.join("online")) == Some(1);
                }
                _ => {}
            }
        }
    }
    tessera_desktop::system::PowerState {
        on_battery: discharging && !external,
        power_saver: fs::read_to_string(profile).is_ok_and(|value| value.trim() == "low-power"),
    }
}

fn detect_wifi_radio() -> Option<bool> {
    let entries = fs::read_dir("/sys/class/rfkill").ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = fs::read_to_string(path.join("type")) else {
            continue;
        };
        if kind.trim() != "wlan" {
            continue;
        }
        if let Some(state) = read_u64(&path.join("state")) {
            return Some(state != 0);
        }
    }
    None
}

fn detect_brightness() -> Option<u8> {
    let entries = fs::read_dir("/sys/class/backlight").ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(current) = read_u64(&path.join("brightness")) else {
            continue;
        };
        let Some(maximum) = read_u64(&path.join("max_brightness")) else {
            continue;
        };
        if maximum == 0 {
            continue;
        }
        return Some(((current.saturating_mul(100) + maximum / 2) / maximum).min(100) as u8);
    }
    None
}

/// Advance through the hardware's sampled brightness levels.
pub(crate) fn next_keyboard_brightness(level: Option<u8>, steps: Option<u8>) -> u8 {
    let current = level.unwrap_or(0);
    if let Some(steps) = steps.filter(|steps| *steps >= 2) {
        let last = u32::from(steps - 1);
        let percent = |rung| ((rung * 100 + last / 2) / last) as u8;
        let nearest = (0..=last)
            .min_by_key(|&rung| percent(rung).abs_diff(current))
            .unwrap_or(0);
        return percent((nearest + 1) % (last + 1));
    }
    match current {
        90.. => 0,
        60..=89 => 100,
        30..=59 => 66,
        _ => 33,
    }
}

/// Probe the keyboard backlight: `(level_percent, distinct_steps)`.
///
/// The level is normalized to 0..=100 for presentation. The step count is
/// `max_brightness + 1` — the number of *distinct* illumination levels the LED
/// class exposes including "off" — which is the honest granularity chrome needs
/// to choose between a stepped selector and a continuous control (ADR-0168
/// amendment). A `max_brightness` of `0` is treated as unknown granularity
/// (`None`) rather than a single step, since a zero-max LED cannot be set.
///
/// Returns `(None, None)` when no standard `*::kbd_backlight` node exists.
fn detect_keyboard_backlight() -> (Option<u8>, Option<u8>) {
    let Some(entries) = fs::read_dir("/sys/class/leds").ok() else {
        return (None, None);
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if !name_str.ends_with("::kbd_backlight") && !name_str.contains("kbd_backlight") {
            continue;
        }
        let path = entry.path();
        let Some(current) = read_u64(&path.join("brightness")) else {
            continue;
        };
        let Some(maximum) = read_u64(&path.join("max_brightness")) else {
            continue;
        };
        if maximum == 0 {
            // Present but unusable; report a level with unknown granularity so
            // chrome falls back to a continuous control.
            return (Some(0), None);
        }
        let level = ((current.saturating_mul(100) + maximum / 2) / maximum).min(100) as u8;
        let steps = maximum.saturating_add(1).min(u8::MAX as u64) as u8;
        return (Some(level), Some(steps));
    }
    (None, None)
}

fn read_u64(path: &Path) -> Option<u64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake `/sys/class/power_supply` tree with the given supplies.
    fn supplies(name: &str, nodes: &[(&str, &[(&str, &str)])]) -> std::path::PathBuf {
        let root =
            std::env::temp_dir().join(format!("tessera-power-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for (node, files) in nodes {
            let dir = root.join(node);
            fs::create_dir_all(&dir).unwrap();
            for (file, value) in *files {
                fs::write(dir.join(file), format!("{value}\n")).unwrap();
            }
        }
        root
    }

    #[test]
    fn power_source_follows_the_battery_and_the_external_supplies() {
        let profile = std::path::Path::new("/nonexistent/platform_profile");
        let unplugged = supplies(
            "unplugged",
            &[
                ("BAT0", &[("type", "Battery"), ("status", "Discharging")]),
                ("AC", &[("type", "Mains"), ("online", "0")]),
                // A discharging mouse does not put the laptop on battery.
                (
                    "hidpp_battery_0",
                    &[
                        ("type", "Battery"),
                        ("scope", "Device"),
                        ("status", "Discharging"),
                    ],
                ),
            ],
        );
        assert!(power_state_from(&unplugged, profile).on_battery);

        let plugged = supplies(
            "plugged",
            &[
                ("BAT0", &[("type", "Battery"), ("status", "Discharging")]),
                (
                    "ucsi-source-psy-USBC000:001",
                    &[("type", "USB"), ("online", "1")],
                ),
            ],
        );
        assert!(!power_state_from(&plugged, profile).on_battery);

        let desktop = supplies(
            "desktop",
            &[(
                "hidpp_battery_0",
                &[
                    ("type", "Battery"),
                    ("scope", "Device"),
                    ("status", "Discharging"),
                ],
            )],
        );
        assert!(!power_state_from(&desktop, profile).on_battery);
        assert_eq!(
            power_state_from(std::path::Path::new("/nonexistent"), profile),
            tessera_desktop::system::PowerState::default()
        );

        let profile_file = unplugged.join("platform_profile");
        fs::write(&profile_file, "low-power\n").unwrap();
        assert!(power_state_from(&unplugged, &profile_file).power_saver);
        fs::write(&profile_file, "balanced\n").unwrap();
        assert!(!power_state_from(&unplugged, &profile_file).power_saver);

        for root in [unplugged, plugged, desktop] {
            let _ = fs::remove_dir_all(root);
        }
    }

    #[test]
    fn every_system_battery_is_read_in_energy_and_peripherals_are_not() {
        let root = supplies(
            "bat-cells",
            &[
                (
                    "BAT0",
                    &[
                        ("type", "Battery"),
                        ("capacity", "50"),
                        ("status", "Discharging"),
                        ("energy_now", "25000000"),
                        ("energy_full", "50000000"),
                        ("power_now", "-10000000"),
                    ],
                ),
                // A charge-reporting second pack: 2 Ah at 12 V is 24 Wh.
                (
                    "BAT1",
                    &[
                        ("type", "Battery"),
                        ("capacity", "100"),
                        ("status", "Full"),
                        ("charge_now", "2000000"),
                        ("charge_full", "2000000"),
                        ("current_now", "0"),
                        ("voltage_min_design", "12000000"),
                    ],
                ),
                // Named unlike `BAT*`, still the machine's battery.
                (
                    "CMB0",
                    &[
                        ("type", "Battery"),
                        ("capacity", "10"),
                        ("status", "Not charging"),
                    ],
                ),
                (
                    "hidpp_battery_0",
                    &[
                        ("type", "Battery"),
                        ("scope", "Device"),
                        ("capacity", "5"),
                        ("status", "Discharging"),
                    ],
                ),
                ("AC", &[("type", "Mains"), ("online", "0")]),
            ],
        );
        let cells = battery_cells(&root);
        assert_eq!(
            cells.len(),
            3,
            "the mouse and the adapter are not batteries"
        );
        assert_eq!(
            cells[0],
            BatteryCell {
                percent: 50,
                direction: BatteryDirection::Discharging,
                energy_now_wh: Some(25.0),
                energy_full_wh: Some(50.0),
                rate_w: Some(10.0),
            },
            "a negative rate is a direction, not a value"
        );
        assert_eq!(cells[1].energy_now_wh, Some(24.0));
        assert_eq!(cells[1].direction, BatteryDirection::Held);
        assert_eq!(cells[2].energy_now_wh, None);
        let _ = fs::remove_dir_all(root);
        assert!(battery_cells(std::path::Path::new("/nonexistent")).is_empty());
    }

    #[test]
    fn default_status_marks_optional_devices_unavailable() {
        let status = SystemStatus::default();
        assert_eq!(status.network, NetworkState::Offline);
        // Absent audio is unknown, never silent: a fader pinned at zero would
        // claim the machine has no sound when the probe simply had not run.
        assert_eq!(status.volume, None);
        assert_eq!(status.microphone_volume, None);
        assert!(!status.microphone_muted);
        assert!(!status.microphone_active);
        assert!(status.audio_outputs.is_empty());
        assert!(status.audio_inputs.is_empty());
        assert_eq!(status.brightness, None);
        assert_eq!(status.wifi_enabled, None);
        assert_eq!(status.bluetooth_enabled, None);
        assert_eq!(
            status.input.touchpad.config,
            tessera_primitives::input::TouchpadConfig::default()
        );
        assert_eq!(
            status.input.keyboard,
            tessera_primitives::input::KeyboardConfig::default()
        );
    }

    #[test]
    fn test_inv_audio_6_one_observation_feeds_both_passes() {
        // `[INV-AUDIO-6]`: the whole audio reading comes from one observation,
        // and the cheap `/sys` pass reuses it through the single `apply_audio`
        // wiring rather than re-deriving any field. Both passes must therefore
        // report byte-identical audio, or the picker would flicker between them.
        let mock = MockHostSystem::new();
        let forked = mock.detect_forked_status();
        let full = mock.detect_status();
        let cheap = mock.detect_status_lightweight(&forked);
        assert_eq!(full.volume, cheap.volume);
        assert_eq!(full.muted, cheap.muted);
        assert_eq!(full.audio_outputs, cheap.audio_outputs);
        assert_eq!(full.audio_inputs, cheap.audio_inputs);
        assert_eq!(full.audio_devices, cheap.audio_devices);
        assert_eq!(full.microphone_volume, cheap.microphone_volume);
        assert_eq!(full.microphone_muted, cheap.microphone_muted);
        assert_eq!(full.microphone_active, cheap.microphone_active);
        // And the live probe's cheap pass agrees with the full pass for the same
        // reason, on whatever machine the suite runs on.
        let live = detect_forked_status();
        let full = detect_system_status_lightweight(&live);
        let cheap = detect_system_status_lightweight(&live);
        assert_eq!(full.audio_outputs, cheap.audio_outputs);
        assert_eq!(full.audio_inputs, cheap.audio_inputs);
        assert_eq!(full.audio_devices, cheap.audio_devices);
        assert_eq!(full.microphone_active, cheap.microphone_active);
    }

    #[test]
    fn detect_wifi_radio_safely_evaluates() {
        let _ = detect_wifi_radio();
    }

    #[test]
    fn the_live_audio_probe_reports_a_coherent_graph() {
        // Live probe, like `detect_wifi_radio_safely_evaluates`: the inventory
        // depends on the machine, so only the invariants are asserted. A host
        // with no sound server yields an empty graph, which is also valid.
        let audio = detect_forked_status().audio;
        assert!(
            audio
                .outputs
                .iter()
                .filter(|output| output.is_default)
                .count()
                <= 1,
            "at most one output can be the default: {:?}",
            audio.outputs
        );
        assert!(
            audio.inputs.iter().filter(|input| input.is_default).count() <= 1,
            "at most one input can be the default: {:?}",
            audio.inputs
        );
        let labelled = audio
            .outputs
            .iter()
            .map(|output| (&output.name, &output.description))
            .chain(
                audio
                    .inputs
                    .iter()
                    .map(|input| (&input.name, &input.description)),
            );
        for (name, description) in labelled {
            assert!(!name.is_empty());
            assert!(!description.is_empty(), "every row needs a label");
        }
        // The list is ordered by transport rank, so the pickers do not
        // reshuffle between probes.
        assert!(
            audio
                .outputs
                .windows(2)
                .all(|pair| pair[0].kind.sort_rank() <= pair[1].kind.sort_rank()),
            "outputs are grouped by transport: {:?}",
            audio.outputs
        );
        assert!(
            audio
                .inputs
                .windows(2)
                .all(|pair| pair[0].kind.sort_rank() <= pair[1].kind.sort_rank()),
            "inputs are grouped by transport: {:?}",
            audio.inputs
        );
        // The capture flag agrees with the graph it was read from: no server,
        // no capture.
        if audio.outputs.is_empty() && audio.inputs.is_empty() {
            assert!(!audio.capturing);
        }
    }

    #[test]
    fn mock_host_system_deterministic_mutations_and_telemetry() {
        let mock = MockHostSystem::new();
        let status = mock.detect_status();
        assert_eq!(status.volume, Some(65));
        assert_eq!(status.brightness, Some(80));
        assert!(!status.muted);
        assert_eq!(status.bluetooth_enabled, Some(true));
        assert_eq!(status.battery.unwrap().percent, 88);
        // The microphone half is reported alongside the playback half, from the
        // same observation.
        assert_eq!(status.microphone_volume, Some(80));
        assert!(!status.microphone_muted);
        assert!(!status.microphone_active);
        assert_eq!(status.audio_inputs.len(), 2);

        // Volume adjustments
        assert!(mock.set_volume(42).is_ok());
        assert_eq!(mock.detect_status().volume, Some(42));
        assert!(mock.step_volume(5).is_ok());
        assert_eq!(mock.detect_status().volume, Some(47));
        assert!(mock.toggle_mute().is_ok());
        assert!(mock.detect_status().muted);

        // Microphone adjustments travel the dedicated verbs, so silencing the
        // microphone can never be reached through the playback fader.
        assert!(mock.set_microphone_volume(30).is_ok());
        assert_eq!(mock.detect_status().microphone_volume, Some(30));
        assert!(mock.toggle_microphone_mute().is_ok());
        let status = mock.detect_status();
        assert!(status.microphone_muted);
        assert!(
            status.muted,
            "the output mute is untouched by the microphone toggle"
        );

        // Brightness and Bluetooth
        assert!(mock.set_brightness(95).is_ok());
        assert_eq!(mock.detect_status().brightness, Some(95));
        // Bluetooth power is owned by the subsystem (ADR-0175): the host
        // probe only reports the rfkill reading and no longer exposes a
        // `rfkill block/unblock` write path.

        // Keyboard backlight
        assert!(mock.set_keyboard_brightness(50).is_ok());
        assert_eq!(mock.detect_status().kbd_brightness, Some(50));
        let sampled = mock.detect_status();
        let next = next_keyboard_brightness(sampled.kbd_brightness, sampled.kbd_brightness_levels);
        assert!(mock.set_keyboard_brightness(next).is_ok());
        assert_eq!(mock.detect_status().kbd_brightness, Some(67));

        // Power actions
        assert!(mock.suspend().is_ok());
        assert_eq!(
            mock.state().lock().unwrap().last_power_action.as_deref(),
            Some("suspend")
        );
        assert!(mock.reboot().is_ok());
        assert_eq!(
            mock.state().lock().unwrap().last_power_action.as_deref(),
            Some("reboot")
        );
        assert!(mock.power_off().is_ok());
        assert_eq!(
            mock.state().lock().unwrap().last_power_action.as_deref(),
            Some("power_off")
        );
    }

    #[test]
    fn the_mock_reports_a_live_capture_only_when_the_sound_server_says_so() {
        // `microphone_active` is an observation of the server's link graph, so
        // preview and tests drive it explicitly rather than deriving it from
        // chrome's own bookkeeping (`[INV-AUDIO-7]`).
        let mock = MockHostSystem::new();
        assert!(!mock.detect_status().microphone_active);
        mock.audio()
            .state()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .capturing = true;
        assert!(mock.detect_status().microphone_active);
        assert!(mock.detect_forked_status().audio.capturing);
    }

    #[test]
    fn mock_audio_output_switch_moves_the_only_default() {
        let mock = MockHostSystem::new();
        assert_eq!(
            mock.detect_forked_status()
                .audio
                .outputs
                .iter()
                .filter(|output| output.is_default)
                .count(),
            1,
            "the mock starts with exactly one default"
        );
        assert!(mock.set_audio_output("mock_output_headphones").is_ok());
        let outputs = mock.detect_status().audio_outputs;
        assert_eq!(
            outputs
                .iter()
                .filter(|output| output.is_default)
                .map(|output| output.name.as_str())
                .collect::<Vec<_>>(),
            ["mock_output_headphones"]
        );
        // A name the mock does not expose is refused rather than silently
        // ignored, matching the live backend's contract.
        assert!(mock.set_audio_output("mock_output_nonexistent").is_err());
    }

    #[test]
    fn mock_audio_profile_switch_updates_device_profiles() {
        let mock = MockHostSystem::new();
        mock.audio()
            .state()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .devices
            .push(tessera_desktop::system::AudioDevice {
                name: "bluez_card.mock".into(),
                description: "Mock Headset".into(),
                kind: tessera_desktop::system::AudioOutputKind::Bluetooth,
                profiles: vec![
                    tessera_desktop::system::AudioProfile {
                        name: "a2dp-sink".into(),
                        description: "A2DP".into(),
                        is_active: true,
                    },
                    tessera_desktop::system::AudioProfile {
                        name: "headset-head-unit".into(),
                        description: "HFP".into(),
                        is_active: false,
                    },
                ],
            });
        assert!(
            mock.set_audio_profile("bluez_card.mock", "headset-head-unit")
                .is_ok()
        );
        let devices = mock.detect_status().audio_devices;
        assert_eq!(devices.len(), 1);
        assert!(!devices[0].profiles[0].is_active);
        assert!(devices[0].profiles[1].is_active);
        assert!(
            mock.set_audio_profile("bluez_card.mock", "missing")
                .is_err()
        );
    }
}
